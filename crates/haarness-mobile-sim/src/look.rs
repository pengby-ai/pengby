//! Pictures of a device's screen, and the end of its log. Neither changes anything on the device.

use crate::{
    action::is_app,
    android,
    device::{Device, Platform},
    fleet::{args, succeeded},
    ios,
    run::{Keep, clip, run},
    toolchain::{Program, Toolchain},
};
use haarness_core::{CoreError, CoreResult};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use std::{collections::BTreeSet, io::Cursor, time::Duration};
use tokio_util::sync::CancellationToken;

/// The longest side of a screenshot as the model gets it. A tap's pixels are of this picture, so it is part of what
/// the two tools agree on.
pub const SCREEN_SIDE: u32 = 1456;

const PICTURE: usize = 64 * 1024 * 1024;
const CAPTURE: Duration = Duration::from_secs(30);

/// How much of a log is read before it is filtered, and how much of it is returned.
const READ: usize = 8 * 1024 * 1024;
const READ_LINES: usize = 20_000;
const LINE: usize = 600;
const LOG: usize = 24_000;
pub const LINES: u64 = 200;
pub const MOST_LINES: u64 = 1000;
pub const SECONDS: u64 = 60;
pub const MOST_SECONDS: u64 = 3600;

fn wrong(message: impl Into<String>) -> CoreError {
    CoreError::Tool(message.into())
}

pub struct Picture {
    pub image: haarness_core::images::Prepared,
    /// The screen's own size, before the picture was shrunk.
    pub screen: (u32, u32),
}

/// What `device` shows now.
///
/// # Errors
/// When it gives no picture, as some apps make it do.
pub async fn screenshot(
    device: &Device,
    toolchain: &Toolchain,
    cancel: &CancellationToken,
) -> CoreResult<Picture> {
    let bytes = match (device.platform, &toolchain.simctl, &toolchain.adb) {
        (Platform::Ios, Some(simctl), _) => {
            let folder = tempfile::tempdir().map_err(|error| wrong(error.to_string()))?;
            let file = folder.path().join("screen.png");
            let mut words = args(&["io", &device.id, "screenshot", "--type=png"]);
            words.push(file.to_string_lossy().into_owned());
            let printed = Keep::Tail(16 * 1024);
            succeeded(run(simctl, &words, CAPTURE, printed, cancel).await?)?;
            let size = tokio::fs::metadata(&file)
                .await
                .map_or(0, |metadata| metadata.len());
            if size > PICTURE as u64 {
                return Err(wrong("The screenshot is too large to read."));
            }
            tokio::fs::read(&file)
                .await
                .map_err(|_| wrong("The simulator gave no picture."))?
        }
        (Platform::Android, _, Some(adb)) => {
            let words = args(&["-s", &device.id, "exec-out", "screencap", "-p"]);
            let output = succeeded(run(adb, &words, CAPTURE, Keep::Head(PICTURE), cancel).await?)?;
            if output.cut {
                return Err(wrong("The screenshot is too large to read."));
            }
            // With several displays, screencap prints a warning ahead of the picture.
            let start = output
                .stdout
                .windows(8)
                .position(|bytes| bytes == b"\x89PNG\r\n\x1a\n")
                .ok_or_else(|| {
                    wrong("The device gave no picture. An app can forbid pictures of its screen.")
                })?;
            output.stdout[start..].to_vec()
        }
        _ => {
            return Err(wrong(
                "The program that takes this picture is no longer here.",
            ));
        }
    };
    tokio::task::spawn_blocking(move || shrink(bytes))
        .await
        .map_err(|error| wrong(error.to_string()))?
}

fn shrink(bytes: Vec<u8>) -> CoreResult<Picture> {
    let unreadable =
        |error: image::ImageError| wrong(format!("The screenshot could not be read: {error}."));
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    reader.limits(limits);
    let picture = reader.decode().map_err(unreadable)?;
    let screen = (picture.width(), picture.height());
    let bytes = if screen.0.max(screen.1) > SCREEN_SIDE {
        let small = picture.resize(SCREEN_SIDE, SCREEN_SIDE, FilterType::CatmullRom);
        let mut bytes = Cursor::new(Vec::new());
        small
            .write_to(&mut bytes, ImageFormat::Png)
            .map_err(unreadable)?;
        bytes.into_inner()
    } else {
        bytes
    };
    let image = haarness_core::images::prepare(bytes)
        .map_err(|refusal| wrong(refusal.message("The screenshot")))?;
    Ok(Picture { image, screen })
}

/// Which part of a log is wanted.
#[derive(Debug, Default)]
pub struct Wanted {
    pub app: Option<String>,
    pub contains: Option<String>,
    pub errors: bool,
    pub seconds: u64,
    pub lines: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    pub shown: usize,
    /// Lines that matched but are left out, all older than those shown.
    pub left: usize,
}

/// The newest lines of `device`'s log that match, oldest first.
///
/// # Errors
/// When the log could not be read.
pub async fn logs(
    device: &Device,
    wanted: &Wanted,
    toolchain: &Toolchain,
    cancel: &CancellationToken,
) -> CoreResult<Excerpt> {
    if let Some(app) = wanted.app.as_deref().filter(|app| !is_app(app)) {
        return Err(wrong(format!(
            "{} is not an app's identifier. Give its bundle id or package name, such as com.example.app; contains finds other text.",
            clip(app, 100)
        )));
    }
    let app = wanted.app.as_deref();
    let text = match (device.platform, &toolchain.simctl, &toolchain.adb) {
        (Platform::Ios, Some(simctl), _) => unified(device, wanted, simctl, cancel).await?,
        (Platform::Android, _, Some(adb)) => logcat(device, wanted, adb, cancel).await?,
        _ => {
            return Err(wrong("The program that reads this log is no longer here."));
        }
    };
    let mut lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    if device.platform == Platform::Android {
        if let (Some(app), Some(adb)) = (app, &toolchain.adb) {
            let pids = pids(adb, &device.id, app, cancel).await?;
            lines = android::about(&lines, app, &pids);
        }
        if wanted.errors {
            lines.retain(|line| android::is_error(line));
        }
        lines.retain(|line| !line.starts_with("--------- "));
    } else {
        lines.retain(|line| !line.starts_with("Timestamp  "));
    }
    if let Some(contains) = &wanted.contains {
        let contains = contains.to_lowercase();
        lines.retain(|line| line.to_lowercase().contains(&contains));
    }
    Ok(excerpt(&lines, wanted.lines))
}

/// The last `most` lines, as many of them as fit.
fn excerpt(lines: &[&str], most: usize) -> Excerpt {
    let mut room = LOG;
    let mut kept: Vec<String> = Vec::new();
    for line in lines.iter().rev().take(most) {
        let line = clip(line, LINE);
        let size = line.chars().count() + 1;
        if size > room {
            break;
        }
        room -= size;
        kept.push(line);
    }
    kept.reverse();
    Excerpt {
        shown: kept.len(),
        left: lines.len() - kept.len(),
        text: kept.join("\n"),
    }
}

async fn unified(
    device: &Device,
    wanted: &Wanted,
    simctl: &Program,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    let mut folder = None;
    if let Some(app) = &wanted.app {
        // Fails for an app that is not installed; its name is then looked for among the processes.
        let words = args(&["get_app_container", &device.id, app, "app"]);
        let output = run(simctl, &words, CAPTURE, Keep::Head(4096), cancel).await?;
        folder = output.success.then(|| output.text());
    }
    let last = format!("{}s", wanted.seconds);
    let mut words = args(&[
        "spawn", &device.id, "log", "show", "--style", "compact", "--last", &last,
    ]);
    if wanted.app.is_some() {
        // An app's own messages are few enough to have those of the info level too.
        words.push("--info".into());
    }
    if let Some(predicate) = ios::predicate(wanted.app.as_deref(), folder.as_deref(), wanted.errors)
    {
        words.extend(["--predicate".into(), predicate]);
    }
    let deadline = Duration::from_secs(90);
    let output = run(simctl, &words, deadline, Keep::Tail(READ), cancel).await?;
    Ok(succeeded(output)?.text())
}

async fn logcat(
    device: &Device,
    wanted: &Wanted,
    adb: &Program,
    cancel: &CancellationToken,
) -> CoreResult<String> {
    let filtered = wanted.app.is_some() || wanted.contains.is_some() || wanted.errors;
    let lines = if filtered { READ_LINES } else { wanted.lines };
    let words = args(&[
        "-s",
        &device.id,
        "logcat",
        "-d",
        "-v",
        "threadtime",
        "-t",
        &lines.to_string(),
    ]);
    let output = run(adb, &words, CAPTURE, Keep::Tail(READ), cancel).await?;
    Ok(succeeded(output)?.text())
}

/// The processes `app` runs now. `pidof` fails when there is none.
async fn pids(
    adb: &Program,
    serial: &str,
    app: &str,
    cancel: &CancellationToken,
) -> CoreResult<BTreeSet<String>> {
    let words = android::shell(serial, &["pidof", app]);
    let output = run(adb, &words, CAPTURE, Keep::Head(4096), cancel).await?;
    Ok(output
        .text()
        .split_whitespace()
        .filter(|pid| pid.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_large_screen_is_shrunk_and_a_small_one_is_left_alone() {
        let picture = shrink(png(1080, 2400)).unwrap();
        assert_eq!(picture.screen, (1080, 2400));
        assert_eq!((picture.image.width, picture.image.height), (655, 1456));
        let small = png(368, 448);
        let picture = shrink(small.clone()).unwrap();
        assert_eq!((picture.image.width, picture.image.height), (368, 448));
        assert_eq!(picture.image.bytes, small);
        assert!(shrink(b"\x89PNG\r\n\x1a\nbroken".to_vec()).is_err());
    }

    #[test]
    fn a_log_keeps_its_newest_lines_and_says_how_many_went() {
        let lines: Vec<String> = (0..500).map(|index| format!("line {index}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let kept = excerpt(&lines, 3);
        assert_eq!(kept.text, "line 497\nline 498\nline 499");
        assert_eq!((kept.shown, kept.left), (3, 497));
        let long = "é".repeat(5000);
        let kept = excerpt(&vec![long.as_str(); 100], 100);
        assert!(kept.text.chars().count() <= LOG, "{}", kept.text.len());
        assert_eq!(kept.shown + kept.left, 100);
        assert!(
            kept.text
                .lines()
                .all(|line| line.chars().count() <= LINE + 1)
        );
        assert_eq!(excerpt(&[], 10).shown, 0);
    }
}
