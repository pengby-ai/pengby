//! Android emulators and phones, through `adb` and `emulator` alone.
//!
//! `adb shell` joins its arguments with spaces and hands the line to the shell on the device, so a list of arguments
//! on this side is not enough: [`shell`] quotes each one for that shell too.

use crate::device::{Device, Platform};
use std::collections::{BTreeMap, BTreeSet};

/// `adb shell`'s arguments for `words`, each reaching the program on the device as one argument whatever it holds.
#[must_use]
pub fn shell(serial: &str, words: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = ["-s", serial, "shell"].map(str::to_owned).into();
    args.extend(words.iter().map(|word| quote(word)));
    args
}

/// `word` as a POSIX shell reads it back unchanged.
fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:=,@%+".contains(&b));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The devices of `adb devices -l`: serial, state and model.
#[must_use]
pub fn connected(listing: &str) -> Vec<(String, String, Option<String>)> {
    listing
        .lines()
        .filter(|line| !line.starts_with("List of devices") && !line.starts_with('*'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?;
            let state = words.next()?;
            if !is_serial(serial) {
                return None;
            }
            let model = words
                .find_map(|word| word.strip_prefix("model:"))
                .map(|model| model.replace('_', " "));
            Some((serial.to_owned(), state.to_owned(), model))
        })
        .collect()
}

/// A serial goes into permission rules and `-s`: one that reads as an option, or as a wildcard, names nothing.
fn is_serial(serial: &str) -> bool {
    !serial.starts_with('-')
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

/// `getprop`'s `[name]: [value]` lines.
#[must_use]
pub fn properties(output: &str) -> BTreeMap<&str, &str> {
    output
        .lines()
        .filter_map(|line| {
            let (name, value) = line.trim().split_once("]: [")?;
            Some((name.strip_prefix('[')?, value.strip_suffix(']')?))
        })
        .collect()
}

/// A device adb lists, with what its properties say; `None` when they could not be read.
#[must_use]
pub fn device(
    serial: String,
    state: String,
    model: Option<String>,
    properties: Option<&BTreeMap<&str, &str>>,
) -> Device {
    let get = |name: &str| {
        properties
            .and_then(|all| all.get(name).copied())
            .filter(|value| !value.is_empty())
    };
    let emulator = serial.starts_with("emulator-")
        || get("ro.kernel.qemu") == Some("1")
        || get("ro.boot.qemu") == Some("1");
    let name = get("ro.boot.qemu.avd_name")
        .or_else(|| get("ro.kernel.qemu.avd_name"))
        .filter(|_| emulator)
        .or_else(|| get("ro.product.model"))
        .map(str::to_owned)
        .or(model)
        .unwrap_or_else(|| serial.clone());
    let system = match (get("ro.build.version.release"), get("ro.build.version.sdk")) {
        (Some(release), Some(api)) => format!("Android {release} (API {api})"),
        (None, Some(api)) => format!("Android (API {api})"),
        _ => String::new(),
    };
    let state = match state.as_str() {
        "device" if get("sys.boot_completed") != Some("1") && properties.is_some() => {
            "booting".into()
        }
        "device" if emulator => "booted".into(),
        _ => state,
    };
    Device {
        platform: Platform::Android,
        id: serial,
        name,
        system,
        state,
        physical: !emulator,
    }
}

/// The AVD names `emulator -list-avds` prints, without the notices some versions print among them.
#[must_use]
pub fn avds(listing: &str) -> Vec<String> {
    listing
        .lines()
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .map(str::to_owned)
        .collect()
}

/// The API level in an AVD's `.ini` file (`target=android-36`).
#[must_use]
pub fn avd_system(ini: &str) -> Option<String> {
    let target = ini
        .lines()
        .find_map(|line| line.trim().strip_prefix("target="))?
        .trim()
        .strip_prefix("android-")?;
    Some(format!("Android (API {target})"))
}

/// The screen in `wm size`: the size apps are given when it was overridden, else the panel's own.
#[must_use]
pub fn screen(output: &str) -> Option<(u32, u32)> {
    let size = |label: &str| {
        let (width, height) = output
            .lines()
            .find_map(|line| line.trim().strip_prefix(label))?
            .trim()
            .split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    };
    size("Override size:").or_else(|| size("Physical size:"))
}

/// The key a `key` action names: `back`, `KEYCODE_BACK` or `4`.
#[must_use]
pub fn keycode(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() || key.len() > 40 {
        return None;
    }
    if key.bytes().all(|b| b.is_ascii_digit()) {
        return (key.len() <= 4).then(|| key.to_owned());
    }
    let name = key.to_ascii_uppercase().replace([' ', '-'], "_");
    let name = name.strip_prefix("KEYCODE_").unwrap_or(&name);
    if !name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    let name = match name {
        "RETURN" => "ENTER",
        "BACKSPACE" | "DELETE" => "DEL",
        "RECENTS" | "OVERVIEW" => "APP_SWITCH",
        "UP" | "ARROWUP" | "ARROW_UP" => "DPAD_UP",
        "DOWN" | "ARROWDOWN" | "ARROW_DOWN" => "DPAD_DOWN",
        "LEFT" | "ARROWLEFT" | "ARROW_LEFT" => "DPAD_LEFT",
        "RIGHT" | "ARROWRIGHT" | "ARROW_RIGHT" => "DPAD_RIGHT",
        other => other,
    };
    Some(format!("KEYCODE_{name}"))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    Text(String),
    Enter,
}

/// What `input text` has to be given to type `text`, in order. It types a space for `%s`, so spaces are written so,
/// and a `%s` that is meant as such is split over two calls; a line break is the Enter key.
///
/// # Errors
/// Names the first character `input text` has no key for.
pub fn typing(text: &str) -> Result<Vec<Typed>, char> {
    let mut steps = Vec::new();
    for (index, line) in text.replace("\r\n", "\n").split('\n').enumerate() {
        if index > 0 {
            steps.push(Typed::Enter);
        }
        let mut piece = String::new();
        for character in line.chars() {
            match character {
                ' ' => piece.push_str("%s"),
                's' if piece.ends_with('%') => {
                    steps.push(Typed::Text(std::mem::take(&mut piece)));
                    piece.push('s');
                }
                '!'..='~' => piece.push(character),
                other => return Err(other),
            }
        }
        if !piece.is_empty() {
            steps.push(Typed::Text(piece));
        }
    }
    Ok(steps)
}

/// Whether `am`, `monkey` or `cmd` said it failed: many versions report an error and still exit with success.
#[must_use]
pub fn failed(output: &str) -> bool {
    output.lines().map(str::trim).any(|line| {
        line.starts_with("Error")
            || line.starts_with("Exception")
            || line.starts_with("java.lang.")
            || line.contains("monkey aborted")
            || line.contains("No activities found to run")
    })
}

/// The activity in `cmd package resolve-activity --brief`'s answer, `com.example/.Main`.
#[must_use]
pub fn activity(output: &str) -> Option<&str> {
    output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.contains('/') && !line.contains([' ', '=']))
}

/// The lines of `logcat -v threadtime` that are about `app`: from its processes that run (`pids`), from those the log
/// says were its (a crashed app has no process left), or naming it.
#[must_use]
pub fn about<'a>(lines: &[&'a str], app: &str, pids: &BTreeSet<String>) -> Vec<&'a str> {
    let mut pids = pids.clone();
    for line in lines {
        // `ActivityManager: Start proc 4321:com.example/u0a123 for …`
        if let Some((_, rest)) = line.split_once("Start proc ")
            && let Some((pid, name)) = rest.split_once(':')
            && names(name, app)
        {
            pids.insert(pid.to_owned());
        }
        // `AndroidRuntime: Process: com.example, PID: 4321`
        if let Some((_, rest)) = line.split_once("Process: ")
            && let Some((name, pid)) = rest.split_once(", PID: ")
            && names(name, app)
        {
            pids.insert(pid.trim().to_owned());
        }
    }
    lines
        .iter()
        .copied()
        .filter(|line| {
            line.split_whitespace()
                .nth(2)
                .is_some_and(|pid| pids.contains(pid))
                || line.contains(app)
        })
        .collect()
}

/// Whether a process name is `app`'s: the app itself, or one of its own processes (`com.example:sync`).
fn names(process: &str, app: &str) -> bool {
    process.strip_prefix(app).is_some_and(|rest| {
        rest.chars()
            .next()
            .is_none_or(|next| !(next.is_ascii_alphanumeric() || matches!(next, '.' | '_')))
    })
}

/// Whether a `threadtime` line is an error or worse.
#[must_use]
pub fn is_error(line: &str) -> bool {
    matches!(line.split_whitespace().nth(4), Some("E" | "F"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_an_argument_reaches_the_devices_shell_as_code() {
        for (word, quoted) in [
            ("com.example.app/.Main", "com.example.app/.Main"),
            ("a b", "'a b'"),
            ("$(reboot)", "'$(reboot)'"),
            ("x; rm -rf /sdcard", "'x; rm -rf /sdcard'"),
            ("it's `id`", r"'it'\''s `id`'"),
            ("https://a.example/?q=1&b=2", "'https://a.example/?q=1&b=2'"),
            ("com.example/.Outer$Inner", "'com.example/.Outer$Inner'"),
            ("", "''"),
            ("~", "'~'"),
            ("*", "'*'"),
        ] {
            assert_eq!(quote(word), quoted, "{word}");
        }
        assert_eq!(
            shell("emulator-5554", &["input", "text", "a&b"]),
            ["-s", "emulator-5554", "shell", "input", "text", "'a&b'"]
        );
    }

    /// The device's shell is POSIX, and so is this one: what it hands on is what was quoted.
    #[cfg(unix)]
    #[test]
    fn a_real_shell_reads_every_quoted_word_back_unchanged() {
        for word in [
            "plain",
            "two words",
            "'",
            "''\"\"",
            "$HOME `id` $(id) \\ \\n",
            "a;b|c&d>e<f",
            "* ? [a] {b,c} ~ #! %s",
            "-n",
        ] {
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", &format!("printf '[%s]' {}", quote(word))])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("[{word}]")
            );
        }
    }

    #[test]
    fn devices_are_read_from_adbs_list() {
        let listing = "* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\nemulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a transport_id:1\n8A2X0      unauthorized usb:1-1 transport_id:2\n192.168.1.20:5555 device product:oriole model:Pixel_6 device:oriole\n--help device model:x\nbad*serial device\n\n";
        let devices = connected(listing);
        assert_eq!(
            devices,
            [
                (
                    "emulator-5554".into(),
                    "device".into(),
                    Some("sdk gphone64 arm64".into())
                ),
                ("8A2X0".into(), "unauthorized".into(), None),
                (
                    "192.168.1.20:5555".into(),
                    "device".into(),
                    Some("Pixel 6".into())
                ),
            ]
        );
    }

    #[test]
    fn properties_tell_an_emulator_from_a_phone_and_whether_it_has_started() {
        let output = "[ro.boot.qemu.avd_name]: [haarness-api36]\n[ro.build.version.release]: [16]\n[ro.build.version.sdk]: [36]\n[sys.boot_completed]: [1]\n[multi]: [a\nb]\n";
        let read = properties(output);
        let emulator = device("emulator-5554".into(), "device".into(), None, Some(&read));
        assert_eq!(
            (
                emulator.name.as_str(),
                emulator.system.as_str(),
                emulator.state.as_str(),
                emulator.physical
            ),
            ("haarness-api36", "Android 16 (API 36)", "booted", false)
        );
        let started = properties("[ro.product.model]: [Pixel 6]\n[sys.boot_completed]: [1]\n");
        let phone = device("8A2X0".into(), "device".into(), None, Some(&started));
        assert_eq!(
            (phone.name.as_str(), phone.state.as_str(), phone.physical),
            ("Pixel 6", "device", true)
        );
        let starting = properties("[ro.build.version.sdk]: [36]\n");
        let emulator = device(
            "emulator-5556".into(),
            "device".into(),
            None,
            Some(&starting),
        );
        assert_eq!(emulator.state, "booting");
        let locked = device("8A2X0".into(), "unauthorized".into(), None, None);
        assert_eq!(
            (locked.name.as_str(), locked.state.as_str()),
            ("8A2X0", "unauthorized")
        );
    }

    #[test]
    fn avd_names_are_told_from_notices() {
        assert_eq!(
            avds("INFO    | Storing crashdata in: /tmp/x\nhaarness-api36\n\nPixel_9\n-wipe-data\n"),
            ["haarness-api36", "Pixel_9"]
        );
        assert_eq!(
            avd_system("avd.ini.encoding=UTF-8\npath=/x\ntarget=android-36\n").as_deref(),
            Some("Android (API 36)")
        );
        assert_eq!(avd_system("path=/x\n"), None);
    }

    #[test]
    fn the_screen_apps_see_is_the_one_measured() {
        assert_eq!(screen("Physical size: 1080x2400\n"), Some((1080, 2400)));
        assert_eq!(
            screen("Physical size: 1080x2400\nOverride size: 720x1600\n"),
            Some((720, 1600))
        );
        assert_eq!(screen("error"), None);
    }

    #[test]
    fn keys_are_named_plainly_and_nothing_else_passes() {
        for (key, code) in [
            ("back", "KEYCODE_BACK"),
            ("KEYCODE_HOME", "KEYCODE_HOME"),
            ("Enter", "KEYCODE_ENTER"),
            ("backspace", "KEYCODE_DEL"),
            ("arrow-up", "KEYCODE_DPAD_UP"),
            ("volume up", "KEYCODE_VOLUME_UP"),
            ("66", "66"),
        ] {
            assert_eq!(keycode(key).as_deref(), Some(code), "{key}");
        }
        for key in ["", "4; reboot", "$(id)", "--longpress", "99999", "戻る"] {
            let code = keycode(key);
            assert!(
                code.as_deref()
                    .is_none_or(|code| code.starts_with("KEYCODE_")
                        && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
                "{key}: {code:?}"
            );
        }
        assert_eq!(keycode("4; reboot"), None);
    }

    #[test]
    fn text_is_typed_as_written() {
        let text = |value: &str| Typed::Text(value.into());
        assert_eq!(typing("hello world").unwrap(), [text("hello%sworld")]);
        // A literal %s would be typed as a space.
        assert_eq!(typing("100%sure").unwrap(), [text("100%"), text("sure")]);
        assert_eq!(typing("%%s").unwrap(), [text("%%"), text("s")]);
        // A space after a percent sign is one too.
        assert_eq!(typing("5% off").unwrap(), [text("5%%soff")]);
        assert_eq!(
            typing("a\r\n\nb").unwrap(),
            [text("a"), Typed::Enter, Typed::Enter, text("b")]
        );
        assert_eq!(typing("café"), Err('é'));
        assert_eq!(typing("a\tb"), Err('\t'));
    }

    #[test]
    fn a_failure_that_exits_with_success_is_seen() {
        assert!(failed(
            "Starting: Intent { }\nError type 3\nError: Activity class {x/.Y} does not exist."
        ));
        assert!(failed("** No activities found to run, monkey aborted."));
        assert!(!failed("Starting: Intent { }\nStatus: ok\nComplete\n"));
        assert_eq!(
            activity(
                "priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\ncom.android.settings/.Settings\n"
            ),
            Some("com.android.settings/.Settings")
        );
        assert_eq!(activity("No activity found\n"), None);
    }

    #[test]
    fn a_crashed_apps_lines_are_found_without_its_process() {
        let log = [
            "12-31 10:00:00.000   600   700 I ActivityManager: Start proc 4321:com.example.shop/u0a123 for next-top-activity",
            "12-31 10:00:00.100   600   700 I ActivityManager: Start proc 5000:com.example.shopping/u0a9 for service",
            "12-31 10:00:01.000  4321  4321 D Shop    : opening the cart",
            "12-31 10:00:01.200  5000  5000 D Other   : unrelated",
            "12-31 10:00:02.000  4400  4400 E AndroidRuntime: Process: com.example.shop, PID: 4400",
            "12-31 10:00:02.001  4400  4400 E AndroidRuntime: java.lang.NullPointerException",
        ];
        let kept = about(&log, "com.example.shop", &BTreeSet::new());
        assert_eq!(
            kept.iter()
                .filter(|line| line.contains("cart") || line.contains("NullPointer"))
                .count(),
            2
        );
        assert!(!kept.iter().any(|line| line.contains("unrelated")));
        assert_eq!(log.iter().filter(|line| is_error(line)).count(), 2);
        let running = BTreeSet::from(["5000".to_owned()]);
        assert!(about(&log, "nothing", &running).contains(&log[3]));
    }
}
