//! `mobile_action`: what a call asks for, checked before anyone is asked to approve it, and how each platform does it.

use crate::{
    android::{self, Typed},
    device::{Device, Platform},
    fleet::{self, args, succeeded},
    look::SCREEN_SIDE,
    run::{Keep, Output, clip, command, run},
    toolchain::{Program, Toolchain},
};
use haarness_core::{CoreError, CoreResult};
use serde_json::Value;
use std::{
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const TEXT: usize = 1000;
/// `input text` runs once for each line and each `%s` in a text, at up to a second a run.
const TYPED: usize = 60;
const URL: usize = 4096;
const QUICK: Duration = Duration::from_secs(30);
const START: Duration = Duration::from_secs(90);
const INSTALL: Duration = Duration::from_secs(300);
/// A first boot migrates data and compiles caches.
const BOOT: Duration = Duration::from_secs(300);
const PRINTED: Keep = Keep::Tail(64 * 1024);

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Boot {
        headless: bool,
    },
    Shutdown,
    Install {
        path: String,
    },
    Launch {
        app: String,
    },
    Terminate {
        app: String,
    },
    OpenUrl {
        url: String,
    },
    Tap {
        x: f64,
        y: f64,
    },
    Swipe {
        from: (f64, f64),
        to: (f64, f64),
        ms: u64,
    },
    Type {
        text: String,
    },
    Key {
        key: String,
        code: String,
    },
}

pub const NAMES: [&str; 10] = [
    "boot",
    "shutdown",
    "install",
    "launch",
    "terminate",
    "open_url",
    "tap",
    "type",
    "key",
    "swipe",
];

fn wrong(message: impl Into<String>) -> CoreError {
    CoreError::Tool(message.into())
}

/// A bundle identifier or package name: letters, digits, dots, dashes and underscores, so it cannot read as an option
/// or as anything but a name.
pub fn is_app(app: &str) -> bool {
    app.len() <= 255
        && app
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && app
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `com.example/.Main` or `com.example/com.example.Main`.
fn is_component(app: &str) -> bool {
    app.split_once('/').is_some_and(|(package, activity)| {
        is_app(package)
            && !activity.is_empty()
            && activity.len() <= 255
            && activity
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._$".contains(&b))
    })
}

impl Action {
    /// The action in a call's arguments.
    ///
    /// # Errors
    /// Says which argument is missing or wrong.
    pub fn read(arguments: &Value) -> CoreResult<Self> {
        let name = arguments["action"].as_str().unwrap_or_default();
        let word = |key: &str| {
            arguments[key]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| wrong(format!("The action {name} needs {key}.")))
        };
        let point = |key: &str| {
            arguments[key]
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or_else(|| {
                    wrong(format!(
                        "The action {name} needs {key}, a pixel of the latest mobile_screenshot."
                    ))
                })
        };
        Ok(match name {
            "boot" => Self::Boot {
                headless: arguments["headless"].as_bool().unwrap_or(false),
            },
            "shutdown" => Self::Shutdown,
            "install" => {
                let path = word("path")?;
                if path.chars().any(char::is_control) {
                    return Err(wrong("The path holds a control character."));
                }
                Self::Install {
                    path: path.to_owned(),
                }
            }
            "launch" => Self::Launch {
                app: word("app")?.trim().to_owned(),
            },
            "terminate" => Self::Terminate {
                app: word("app")?.trim().to_owned(),
            },
            "open_url" => {
                let url = word("url")?.trim();
                if url.len() > URL {
                    return Err(wrong(format!("The URL is longer than {URL} characters.")));
                }
                if url.chars().any(|c| c.is_control() || c.is_whitespace())
                    || url::Url::parse(url).is_err()
                {
                    return Err(wrong(format!(
                        "{} is not a full URL. Write it with its scheme, such as https://example.com or myapp://page.",
                        clip(url, 200)
                    )));
                }
                Self::OpenUrl {
                    url: url.to_owned(),
                }
            }
            "tap" => Self::Tap {
                x: point("x")?,
                y: point("y")?,
            },
            "swipe" => Self::Swipe {
                from: (point("x")?, point("y")?),
                to: (point("to_x")?, point("to_y")?),
                ms: arguments["duration_ms"]
                    .as_u64()
                    .unwrap_or(300)
                    .clamp(50, 5000),
            },
            "type" => {
                let text = arguments["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| wrong("The action type needs text."))?;
                if text.chars().count() > TEXT {
                    return Err(wrong(format!(
                        "The text is longer than {TEXT} characters. Type it in parts."
                    )));
                }
                Self::Type {
                    text: text.to_owned(),
                }
            }
            "key" => {
                let key = word("key")?;
                Self::Key {
                    key: key.to_owned(),
                    code: android::keycode(key).ok_or_else(|| {
                        wrong(format!(
                            "{} is not a key. Use a name such as back, home, enter, tab, volume_up or an Android KEYCODE_ name.",
                            clip(key, 40)
                        ))
                    })?,
                }
            }
            other => {
                return Err(wrong(format!(
                    "There is no action {}. Use one of {}.",
                    clip(other, 40),
                    NAMES.join(", ")
                )));
            }
        })
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Boot { .. } => "boot",
            Self::Shutdown => "shutdown",
            Self::Install { .. } => "install",
            Self::Launch { .. } => "launch",
            Self::Terminate { .. } => "terminate",
            Self::OpenUrl { .. } => "open_url",
            Self::Tap { .. } => "tap",
            Self::Swipe { .. } => "swipe",
            Self::Type { .. } => "type",
            Self::Key { .. } => "key",
        }
    }

    /// What a permission rule can tell apart beyond the action and the device.
    #[must_use]
    pub fn subject(&self) -> Option<&str> {
        match self {
            Self::Install { path } => Some(path),
            Self::Launch { app } | Self::Terminate { app } => Some(app),
            Self::OpenUrl { url } => Some(url),
            Self::Key { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The action as an approval shows it, in one line and whole: nothing hides in a part left out.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Boot { .. } | Self::Shutdown => self.name().to_owned(),
            Self::Install { path } => format!("install {path}"),
            Self::Launch { app } => format!("launch {app}"),
            Self::Terminate { app } => format!("terminate {app}"),
            Self::OpenUrl { url } => format!("open {url}"),
            Self::Tap { x, y } => format!("tap {}, {}", pixel(*x), pixel(*y)),
            Self::Swipe { from, to, .. } => format!(
                "swipe {}, {} → {}, {}",
                pixel(from.0),
                pixel(from.1),
                pixel(to.0),
                pixel(to.1)
            ),
            Self::Type { text } => format!("type {text:?}"),
            Self::Key { key, .. } => format!("key {key}"),
        }
    }

    /// Whether `device` can be asked for this now.
    ///
    /// # Errors
    /// Says why not, and what to do instead.
    pub fn check(&self, device: &Device, toolchain: &Toolchain) -> CoreResult<()> {
        let label = device.label();
        match self {
            Self::Boot { .. } => {
                if device.ready() {
                    return Err(wrong(format!("{label} is already running; go on with it.")));
                }
                if device.state != "shutdown" {
                    return Err(wrong(device.unready()));
                }
                if device.platform == Platform::Android && toolchain.adb.is_none() {
                    return Err(wrong(
                        "The Android SDK here has no adb, so a started emulator could not be used. Install the SDK's platform-tools.",
                    ));
                }
                return Ok(());
            }
            Self::Shutdown if device.state == "shutdown" => {
                return Err(wrong(format!("{label} is not running.")));
            }
            Self::Shutdown if device.physical => {
                return Err(wrong(format!(
                    "{label} is a person's own device, not an emulator: it is not switched off from here."
                )));
            }
            Self::Shutdown => return Ok(()),
            _ if !device.ready() => return Err(wrong(device.unready())),
            _ => {}
        }
        match (self, device.platform) {
            (
                Self::Tap { .. } | Self::Swipe { .. } | Self::Type { .. } | Self::Key { .. },
                Platform::Ios,
            ) => Err(wrong(format!(
                "Apple's simctl sends no touches or keys to an iOS Simulator, so {} works on Android only. On iOS: open the screen you need with launch or open_url, drive the interface with an XCUITest run through xcodebuild test, or, where computer use is on, work in the Simulator window with the mac_* tools.",
                self.name()
            ))),
            (Self::Install { path }, Platform::Ios) if !has_extension(path, "app") => Err(wrong(
                "A simulator installs an .app folder built for the simulator, such as DerivedData/…/Build/Products/Debug-iphonesimulator/Name.app.",
            )),
            (Self::Install { path }, Platform::Android) if !has_extension(path, "apk") => {
                Err(wrong(
                    "An Android device installs an .apk file. Build one from a bundle (.aab) first, for example with gradlew assembleDebug.",
                ))
            }
            (Self::Launch { app }, platform) => {
                if is_app(app) || (platform == Platform::Android && is_component(app)) {
                    Ok(())
                } else {
                    Err(not_an_app(app))
                }
            }
            (Self::Terminate { app }, _) if !is_app(app) => Err(not_an_app(app)),
            (Self::Type { text }, Platform::Android) => typed(text).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// Does it, and says what was done. `install` is the resolved path of the app to install.
    ///
    /// # Errors
    /// What the platform's program said went wrong.
    pub async fn perform(
        &self,
        device: &Device,
        toolchain: &Toolchain,
        install: Option<&Path>,
        cancel: &CancellationToken,
    ) -> CoreResult<String> {
        let done = match device.platform {
            Platform::Ios => {
                let simctl = toolchain
                    .simctl
                    .as_ref()
                    .ok_or_else(|| wrong("Xcode's simctl is no longer here."))?;
                self.on_ios(device, simctl, install, cancel).await
            }
            Platform::Android => {
                let adb = toolchain
                    .adb
                    .as_ref()
                    .ok_or_else(|| wrong("The Android SDK's adb is no longer here."))?;
                match self {
                    Self::Boot { headless } => {
                        let emulator = toolchain.emulator.as_ref().ok_or_else(|| {
                            wrong("The Android SDK's emulator is no longer here.")
                        })?;
                        boot_android(&device.name, *headless, emulator, adb, cancel).await
                    }
                    _ => self.on_android(device, adb, install, cancel).await,
                }
            }
        };
        done.map_err(|error| match error {
            CoreError::Tool(message) => CoreError::Tool(format!(
                "{} did not work on {}: {message}",
                self.name(),
                device.label()
            )),
            other => other,
        })
    }

    async fn on_ios(
        &self,
        device: &Device,
        simctl: &Program,
        install: Option<&Path>,
        cancel: &CancellationToken,
    ) -> CoreResult<String> {
        let id = device.id.as_str();
        let label = device.label();
        let call = |words: Vec<String>, deadline: Duration| async move {
            succeeded(run(simctl, &words, deadline, PRINTED, cancel).await?)
        };
        Ok(match self {
            Self::Boot { .. } => {
                call(args(&["bootstatus", id, "-b"]), BOOT).await?;
                format!(
                    "{label} has started. It runs without a window; the command `open -a Simulator` shows it."
                )
            }
            Self::Shutdown => {
                call(args(&["shutdown", id]), START).await?;
                format!("{label} is shut down.")
            }
            Self::Install { .. } => {
                let path = install.ok_or_else(|| wrong("The app's path was not resolved."))?;
                let mut words = args(&["install", id]);
                words.push(utf8(path)?);
                call(words, INSTALL).await?;
                format!("Installed {} on {label}.", path.display())
            }
            Self::Launch { app } => {
                let output = call(args(&["launch", id, app]), START).await?;
                let process = output
                    .text()
                    .trim()
                    .rsplit(": ")
                    .next()
                    .filter(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
                    .map(|pid| format!(" as process {pid}"))
                    .unwrap_or_default();
                format!("Started {app} on {label}{process}.")
            }
            Self::Terminate { app } => {
                let words = args(&["terminate", id, app]);
                let output = run(simctl, &words, QUICK, PRINTED, cancel).await?;
                // iOS ends apps in the background by itself: the app is as it was asked to be.
                if !output.success && output.complaint().contains("found nothing to terminate") {
                    return Ok(format!("{app} was not running on {label}."));
                }
                succeeded(output)?;
                format!("Ended {app} on {label}.")
            }
            Self::OpenUrl { url } => {
                call(args(&["openurl", id, url]), START).await?;
                format!("Opened {} on {label}.", clip(url, 200))
            }
            Self::Tap { .. } | Self::Swipe { .. } | Self::Type { .. } | Self::Key { .. } => {
                return Err(wrong("simctl has no such command."));
            }
        })
    }

    async fn on_android(
        &self,
        device: &Device,
        adb: &Program,
        install: Option<&Path>,
        cancel: &CancellationToken,
    ) -> CoreResult<String> {
        let id = device.id.as_str();
        let label = device.label();
        let shell = |words: Vec<String>, deadline: Duration| async move {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            said_well(run(adb, &android::shell(id, &words), deadline, PRINTED, cancel).await?)
        };
        Ok(match self {
            Self::Boot { .. } => return Err(wrong("Only an emulator can be started.")),
            Self::Shutdown => {
                shut_android(device, adb, cancel).await?;
                format!("{label} is shut down.")
            }
            Self::Install { .. } => {
                let path = install.ok_or_else(|| wrong("The app's path was not resolved."))?;
                let mut words = args(&["-s", id, "install", "-r", "-t"]);
                words.push(utf8(path)?);
                let output = run(adb, &words, INSTALL, PRINTED, cancel).await?;
                let refused = output
                    .text()
                    .lines()
                    .any(|line| line.trim_start().starts_with("Failure"));
                if refused {
                    return Err(wrong(output.complaint()));
                }
                succeeded(output)?;
                format!("Installed {} on {label}.", path.display())
            }
            Self::Launch { app } => {
                let component = match app.split_once('/') {
                    Some(_) => Some(app.clone()),
                    None => launcher(adb, id, app, cancel).await?,
                };
                match component {
                    Some(component) => {
                        shell(args(&["am", "start", "-W", "-n", &component]), START).await?;
                    }
                    // Versions before Android 7 cannot be asked which activity that is.
                    None => {
                        shell(
                            args(&[
                                "monkey",
                                "-p",
                                app,
                                "-c",
                                "android.intent.category.LAUNCHER",
                                "1",
                            ]),
                            START,
                        )
                        .await
                        .map_err(|_| {
                            wrong(format!(
                                "{app} has no screen to open, or it is not installed there"
                            ))
                        })?;
                    }
                }
                format!("Started {app} on {label}.")
            }
            Self::Terminate { app } => {
                shell(args(&["am", "force-stop", app]), QUICK).await?;
                format!("Ended {app} on {label}.")
            }
            Self::OpenUrl { url } => {
                shell(
                    args(&[
                        "am",
                        "start",
                        "-W",
                        "-a",
                        "android.intent.action.VIEW",
                        "-d",
                        url,
                    ]),
                    START,
                )
                .await?;
                format!("Opened {} on {label}.", clip(url, 200))
            }
            Self::Tap { x, y } => {
                let screen = screen(adb, id, cancel).await?;
                let (x, y) = scaled((*x, *y), screen)?;
                shell(args(&["input", "tap", &x, &y]), QUICK).await?;
                format!(
                    "Tapped {} on {label}.",
                    self.summary().replacen("tap ", "", 1)
                )
            }
            Self::Swipe { from, to, ms } => {
                let screen = screen(adb, id, cancel).await?;
                let (from, to) = (scaled(*from, screen)?, scaled(*to, screen)?);
                shell(
                    args(&[
                        "input",
                        "swipe",
                        &from.0,
                        &from.1,
                        &to.0,
                        &to.1,
                        &ms.to_string(),
                    ]),
                    QUICK,
                )
                .await?;
                format!(
                    "Swiped {} on {label}.",
                    self.summary().replacen("swipe ", "", 1)
                )
            }
            Self::Type { text } => {
                for step in typed(text)? {
                    let words = match &step {
                        Typed::Text(text) => ["input", "text", text],
                        Typed::Enter => ["input", "keyevent", "66"],
                    };
                    shell(args(&words), QUICK).await?;
                }
                format!("Typed {} characters on {label}.", text.chars().count())
            }
            Self::Key { key, code } => {
                shell(args(&["input", "keyevent", code]), QUICK).await?;
                format!("Pressed {key} on {label}.")
            }
        })
    }
}

fn not_an_app(app: &str) -> CoreError {
    wrong(format!(
        "{} is not an app's identifier. Give its bundle id or package name, such as com.example.app.",
        clip(app, 100)
    ))
}

fn has_extension(path: &str, extension: &str) -> bool {
    Path::new(path.trim_end_matches(['/', '\\']))
        .extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

fn utf8(path: &Path) -> CoreResult<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| wrong("The path is not valid text."))
}

fn pixel(value: f64) -> String {
    format!("{}", value.round())
}

fn typed(text: &str) -> CoreResult<Vec<Typed>> {
    let steps = android::typing(text).map_err(|character| {
        wrong(format!(
            "Android's input command types plain ASCII only, and the text holds {character:?}. Leave it out, or fill the field another way, such as with open_url or a test."
        ))
    })?;
    if steps.len() > TYPED {
        return Err(wrong(
            "The text has too many lines to type at once. Type it in parts.",
        ));
    }
    Ok(steps)
}

/// `output` when the command on the device did what it was told.
fn said_well(output: Output) -> CoreResult<Output> {
    let output = succeeded(output)?;
    let text = output.text();
    if android::failed(&text) || android::failed(&String::from_utf8_lossy(&output.stderr)) {
        return Err(wrong(output.complaint()));
    }
    Ok(output)
}

/// The activity a launcher would open for `package`, or `None` when the device cannot say.
async fn launcher(
    adb: &Program,
    serial: &str,
    package: &str,
    cancel: &CancellationToken,
) -> CoreResult<Option<String>> {
    let words = [
        "cmd",
        "package",
        "resolve-activity",
        "--brief",
        "-a",
        "android.intent.action.MAIN",
        "-c",
        "android.intent.category.LAUNCHER",
        package,
    ];
    let output = run(adb, &android::shell(serial, &words), QUICK, PRINTED, cancel).await?;
    let text = output.text();
    Ok(android::activity(&text)
        .filter(|activity| output.success && is_component(activity))
        .map(str::to_owned))
}

async fn screen(adb: &Program, serial: &str, cancel: &CancellationToken) -> CoreResult<(u32, u32)> {
    let output = run(
        adb,
        &android::shell(serial, &["wm", "size"]),
        QUICK,
        PRINTED,
        cancel,
    )
    .await?;
    android::screen(&succeeded(output)?.text())
        .ok_or_else(|| wrong("The device did not say how large its screen is."))
}

/// A pixel of a screenshot as the device counts them. Screenshots are shrunk to [`SCREEN_SIDE`] on their longest side,
/// whichever way the device is held, so the screen's size is all it takes.
fn scaled((x, y): (f64, f64), (width, height): (u32, u32)) -> CoreResult<(String, String)> {
    let longest = f64::from(width.max(height));
    let ratio = (longest / f64::from(SCREEN_SIDE)).max(1.0);
    let (left, top) = ((x * ratio).round(), (y * ratio).round());
    let (width, height) = (f64::from(width), f64::from(height));
    let inside = (left < width && top < height) || (left < height && top < width);
    if !inside {
        return Err(wrong(format!(
            "{}, {} lies outside the screen, which is {}x{} in a screenshot held upright. Take a mobile_screenshot and use its pixels.",
            pixel(x),
            pixel(y),
            pixel((width / ratio).floor()),
            pixel((height / ratio).floor())
        )));
    }
    Ok((format!("{left}"), format!("{top}")))
}

/// Starts an AVD and waits until Android on it has come up. The emulator belongs to no process group of ours, so it
/// goes on after this call, the turn and the server, as one started from Android Studio does.
async fn boot_android(
    name: &str,
    headless: bool,
    emulator: &Program,
    adb: &Program,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    let mut words = args(&["-avd", name]);
    if headless || no_display() {
        words.extend(args(&["-no-window", "-no-audio"]));
    }
    // A file rather than a pipe: nobody reads it once this call is over, and a full pipe would stop the emulator.
    let mut printed = tempfile::tempfile()
        .map_err(|error| wrong(format!("the emulator could not be started: {error}")))?;
    let copy = |file: &std::fs::File| {
        file.try_clone()
            .map(Stdio::from)
            .map_err(|error| wrong(format!("the emulator could not be started: {error}")))
    };
    let mut start = command(emulator, &words);
    start.stdout(copy(&printed)?).stderr(copy(&printed)?);
    #[cfg(unix)]
    start.process_group(0);
    let mut child = start
        .spawn()
        .map_err(|error| wrong(format!("the emulator could not be started: {error}")))?;
    let end = Instant::now() + BOOT;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| wrong(format!("the emulator could not be watched: {error}")))?
        {
            return Err(wrong(format!(
                "the emulator ended ({status}): {}",
                last_words(&mut printed)
            )));
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(CoreError::Cancelled);
            }
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        // A listing that fails while adb's server settles is asked again.
        let running = Toolchain {
            adb: Some(adb.clone()),
            ..Toolchain::default()
        };
        let fleet = match fleet::list(&running, Some(Platform::Android), cancel).await {
            Err(CoreError::Cancelled) => continue,
            other => other?,
        };
        if let Some(device) = fleet
            .devices
            .iter()
            .find(|device| device.name == name && !device.physical && device.ready())
        {
            // The child is let go: it is not waited for again, and dropping it leaves it running.
            return Ok(format!("{} has started.", device.label()));
        }
        if Instant::now() > end {
            return Err(wrong(format!(
                "Android has not come up within {} seconds. The emulator is still running; mobile_devices shows when it is booted",
                BOOT.as_secs()
            )));
        }
    }
}

fn no_display() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
}

/// The end of what the emulator printed.
fn last_words(printed: &mut std::fs::File) -> String {
    let mut bytes = Vec::new();
    let length = printed.metadata().map_or(0, |metadata| metadata.len());
    let _ = printed.seek(SeekFrom::Start(length.saturating_sub(8 * 1024)));
    let _ = printed.read_to_end(&mut bytes);
    Output {
        success: false,
        stdout: bytes,
        stderr: Vec::new(),
        cut: false,
    }
    .complaint()
}

async fn shut_android(
    device: &Device,
    adb: &Program,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let output = run(
        adb,
        &args(&["-s", &device.id, "emu", "kill"]),
        QUICK,
        PRINTED,
        cancel,
    )
    .await?;
    succeeded(output)?;
    // It saves its state first, and only then leaves adb's list.
    let end = Instant::now() + START;
    while fleet::android_now(adb, &device.id, cancel).await?.is_some() {
        if Instant::now() > end {
            return Err(wrong("it was told to stop but is still running"));
        }
        tokio::select! {
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
    Ok(())
}

/// The app at `raw`, which has to be there and be what the device installs. `allowed` answers for a resolved path
/// outside the project.
///
/// # Errors
/// When it is missing, of the wrong kind, or outside what the call may read.
pub fn installable(
    raw: &str,
    workspace: &Path,
    allowed: &[PathBuf],
    platform: Platform,
) -> CoreResult<PathBuf> {
    let path = haarness_core::resolve_permission_path(workspace, raw);
    let root = haarness_core::resolve_permission_path(workspace, ".");
    if !path.starts_with(&root)
        && !allowed
            .iter()
            .any(|allowed| path == *allowed || path.starts_with(allowed))
    {
        return Err(CoreError::PermissionDenied(format!(
            "{} is outside the project and was not approved.",
            path.display()
        )));
    }
    let metadata = std::fs::metadata(&path)
        .map_err(|_| wrong(format!("There is nothing at {}.", path.display())))?;
    match platform {
        Platform::Ios if !metadata.is_dir() || !path.join("Info.plist").is_file() => {
            Err(wrong(format!(
                "{} is not an app: an .app folder with an Info.plist is needed.",
                path.display()
            )))
        }
        Platform::Android if !metadata.is_file() => {
            Err(wrong(format!("{} is not a file.", path.display())))
        }
        _ => Ok(path),
    }
}
