//! What the mobile tools work on: an iOS Simulator, an Android emulator (running, or an AVD that could be), or an
//! Android phone connected through adb.

use haarness_core::{CoreError, CoreResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub platform: Platform,
    /// A simulator's UDID, a running Android device's adb serial, or the name of an AVD that is not running.
    pub id: String,
    pub name: String,
    /// `iOS 27.1`, `Android 16 (API 36)`; empty when it cannot be told.
    pub system: String,
    /// `booted`, `booting`, `shutdown`, `device` for a phone, or what adb says keeps it from being used.
    pub state: String,
    /// A person's own phone or tablet rather than a simulator.
    pub physical: bool,
}

impl Device {
    /// Whether it can be looked at and worked with now.
    #[must_use]
    pub fn ready(&self) -> bool {
        matches!(self.state.as_str(), "booted" | "device")
    }

    /// Its name, with its id where that says something else.
    #[must_use]
    pub fn label(&self) -> String {
        if self.name == self.id {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.id)
        }
    }

    #[must_use]
    pub fn line(&self) -> String {
        let mut parts = vec![self.name.as_str()];
        if !self.system.is_empty() {
            parts.push(&self.system);
        }
        parts.push(&self.state);
        if self.physical {
            parts.push("physical");
        }
        format!("- {} | id: {}", parts.join(" | "), self.id)
    }

    /// Why it cannot be used now, with what helps.
    #[must_use]
    pub fn unready(&self) -> String {
        let label = self.label();
        match self.state.as_str() {
            "shutdown" => {
                format!("{label} is not running. Start it with mobile_action, action boot.")
            }
            "booting" => format!("{label} is still starting. Try again in a few seconds."),
            "unauthorized" => format!(
                "{label} has not allowed this computer yet: the person has to accept the USB debugging question on its screen."
            ),
            state => format!("{label} cannot be used now: its state is {state}."),
        }
    }
}

/// The device a call means: the one `asked` names by id or name, or without one the only one running.
///
/// # Errors
/// When none or several fit; the message names what there is to choose from.
pub fn pick<'a>(devices: &'a [Device], asked: Option<&str>) -> CoreResult<&'a Device> {
    let some = |devices: &[&Device]| {
        let mut names: Vec<String> = devices.iter().take(12).map(|d| d.label()).collect();
        if devices.len() > names.len() {
            names.push(format!("{} more", devices.len() - names.len()));
        }
        names.join(", ")
    };
    // `booted` is simctl's own word for whichever simulator runs.
    let Some(asked) = asked
        .map(str::trim)
        .filter(|asked| !asked.is_empty() && !asked.eq_ignore_ascii_case("booted"))
    else {
        let running: Vec<&Device> = devices.iter().filter(|device| device.ready()).collect();
        return match running.as_slice() {
            [only] => Ok(only),
            [] => Err(CoreError::Tool(
                "No simulator, emulator or phone is running. mobile_devices lists what can be started, and mobile_action with action boot starts one.".into(),
            )),
            several => Err(CoreError::Tool(format!(
                "Several devices are running; name one in device: {}.",
                some(several)
            ))),
        };
    };
    if let Some(device) = devices
        .iter()
        .find(|device| device.id.eq_ignore_ascii_case(asked))
    {
        return Ok(device);
    }
    let named: Vec<&Device> = devices
        .iter()
        .filter(|device| device.name.eq_ignore_ascii_case(asked))
        .collect();
    let running: Vec<&Device> = named
        .iter()
        .copied()
        .filter(|device| device.ready())
        .collect();
    match (named.as_slice(), running.as_slice()) {
        ([only], _) | (_, [only]) => Ok(only),
        ([], _) if devices.is_empty() => Err(CoreError::Tool(format!(
            "There is no device {asked}: this computer has no simulators or emulators set up, and no phone is connected."
        ))),
        ([], _) => Err(CoreError::Tool(format!(
            "There is no device {asked}. There are: {}.",
            some(&devices.iter().collect::<Vec<_>>())
        ))),
        (several, _) => Err(CoreError::Tool(format!(
            "Several devices are called {asked}; give the id of one: {}.",
            some(several)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, state: &str) -> Device {
        Device {
            platform: Platform::Ios,
            id: id.into(),
            name: name.into(),
            system: "iOS 27.1".into(),
            state: state.into(),
            physical: false,
        }
    }

    #[test]
    fn the_only_running_device_needs_no_name() {
        let devices = [
            device("A1", "iPhone 17", "shutdown"),
            device("B2", "iPhone Air", "booted"),
        ];
        assert_eq!(pick(&devices, None).unwrap().id, "B2");
        assert_eq!(pick(&devices, Some("booted")).unwrap().id, "B2");
        assert_eq!(pick(&devices, Some(" ")).unwrap().id, "B2");
        let error = pick(&devices[..1], None).unwrap_err().to_string();
        assert!(error.contains("action boot"), "{error}");
    }

    #[test]
    fn several_running_devices_have_to_be_told_apart() {
        let devices = [
            device("A1", "iPhone 17", "booted"),
            device("B2", "iPhone Air", "booted"),
        ];
        let error = pick(&devices, None).unwrap_err().to_string();
        assert!(error.contains("iPhone 17 (A1), iPhone Air (B2)"), "{error}");
    }

    #[test]
    fn a_device_is_named_by_id_or_name_in_any_case() {
        let devices = [
            device("A1", "iPhone 17", "shutdown"),
            device("B2", "iPhone 17", "booted"),
            device("C3", "iPad", "shutdown"),
            device("D4", "Watch", "shutdown"),
            device("E5", "Watch", "shutdown"),
        ];
        assert_eq!(pick(&devices, Some("a1")).unwrap().id, "A1");
        assert_eq!(pick(&devices, Some("IPAD")).unwrap().id, "C3");
        // Of two with one name, the one that runs.
        assert_eq!(pick(&devices, Some("iPhone 17")).unwrap().id, "B2");
        let error = pick(&devices, Some("watch")).unwrap_err().to_string();
        assert!(error.contains("Watch (D4), Watch (E5)"), "{error}");
        let error = pick(&devices, Some("Pixel")).unwrap_err().to_string();
        assert!(error.contains("no device Pixel"), "{error}");
        assert!(pick(&[], Some("Pixel")).is_err());
    }

    #[test]
    fn what_keeps_a_device_from_being_used_is_said() {
        assert!(
            device("A", "Pixel", "unauthorized")
                .unready()
                .contains("USB debugging")
        );
        assert!(
            device("A", "Pixel", "offline")
                .unready()
                .contains("state is offline")
        );
        assert_eq!(device("avd", "avd", "shutdown").label(), "avd");
    }
}
