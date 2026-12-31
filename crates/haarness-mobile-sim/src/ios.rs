//! iOS Simulators, through `xcrun simctl` alone.

use crate::device::{Device, Platform};
use serde_json::Value;

/// The simulators in `simctl list devices -j`, running ones first. Those whose runtime is no longer installed cannot
/// start and are left out.
#[must_use]
pub fn devices(listing: &Value) -> Vec<Device> {
    let mut devices: Vec<Device> = listing["devices"]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(runtime, devices)| {
            let system = system(runtime);
            devices
                .as_array()
                .into_iter()
                .flatten()
                .filter(|device| device["isAvailable"].as_bool() != Some(false))
                .filter_map(move |device| {
                    let id = device["udid"].as_str().filter(|id| is_udid(id))?;
                    Some(Device {
                        platform: Platform::Ios,
                        id: id.to_owned(),
                        name: device["name"].as_str().unwrap_or(id).to_owned(),
                        system: system.clone(),
                        state: match device["state"].as_str().unwrap_or_default() {
                            "Booted" => "booted".into(),
                            "Shutdown" => "shutdown".into(),
                            "Booting" => "booting".into(),
                            other => other.to_lowercase(),
                        },
                        physical: false,
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    // iPhones and iPads before watches and TVs, the newest system first.
    let version = |device: &Device| -> Vec<u32> {
        device
            .system
            .rsplit(' ')
            .next()
            .unwrap_or_default()
            .split('.')
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    devices.sort_by(|left, right| {
        right
            .ready()
            .cmp(&left.ready())
            .then_with(|| {
                right
                    .system
                    .starts_with("iOS")
                    .cmp(&left.system.starts_with("iOS"))
            })
            .then_with(|| version(right).cmp(&version(left)))
    });
    devices
}

/// `com.apple.CoreSimulator.SimRuntime.iOS-27-1` as `iOS 27.1`.
fn system(runtime: &str) -> String {
    let name = runtime.rsplit('.').next().unwrap_or(runtime);
    match name.split_once('-') {
        Some((system, version)) => format!("{system} {}", version.replace('-', ".")),
        None => name.to_owned(),
    }
}

fn is_udid(id: &str) -> bool {
    id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// The predicate `log show` reads. `app` has been checked to hold only letters, digits, dots, dashes and underscores,
/// and a folder that could end the quoted text is not used, so neither can change what the predicate means.
#[must_use]
pub fn predicate(app: Option<&str>, folder: Option<&str>, errors: bool) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(app) = app {
        let from = folder
            .map(str::trim)
            .filter(|folder| folder.starts_with('/') && !folder.contains(['"', '\\', '\n']));
        parts.push(match from {
            Some(folder) => format!(
                "(processImagePath BEGINSWITH \"{}/\" OR subsystem BEGINSWITH \"{app}\")",
                folder.trim_end_matches('/')
            ),
            // No installed app has this bundle id: a process of that name.
            None => format!("(process == \"{app}\" OR subsystem BEGINSWITH \"{app}\")"),
        });
    }
    if errors {
        parts.push("(messageType == error OR messageType == fault)".into());
    }
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn simulators_are_read_from_simctls_list() {
        let listing = json!({"devices": {
            "com.apple.CoreSimulator.SimRuntime.watchOS-27-0": [
                {"udid": "11111111-1111-1111-1111-111111111111", "name": "Watch", "state": "Shutdown", "isAvailable": true},
            ],
            "com.apple.CoreSimulator.SimRuntime.iOS-26-4": [
                {"udid": "22222222-2222-2222-2222-222222222222", "name": "iPhone 16", "state": "Shutdown", "isAvailable": true},
                {"udid": "33333333-3333-3333-3333-333333333333", "name": "Gone", "state": "Shutdown", "isAvailable": false},
            ],
            "com.apple.CoreSimulator.SimRuntime.iOS-27-1": [
                {"udid": "44444444-4444-4444-4444-444444444444", "name": "iPhone 17", "state": "Shutdown", "isAvailable": true},
                {"udid": "55555555-5555-5555-5555-555555555555", "name": "iPhone Air", "state": "Booted", "isAvailable": true},
                {"udid": "--set /tmp/x", "name": "not a udid", "state": "Booted"},
            ],
        }});
        let devices = devices(&listing);
        let seen: Vec<_> = devices
            .iter()
            .map(|d| (d.name.as_str(), d.system.as_str(), d.state.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("iPhone Air", "iOS 27.1", "booted"),
                ("iPhone 17", "iOS 27.1", "shutdown"),
                ("iPhone 16", "iOS 26.4", "shutdown"),
                ("Watch", "watchOS 27.0", "shutdown"),
            ]
        );
        assert!(devices[0].ready() && !devices[1].ready());
        assert!(super::devices(&json!({})).is_empty());
    }

    #[test]
    fn a_predicate_names_the_app_and_holds_no_text_that_could_end_its_quotes() {
        assert_eq!(predicate(None, None, false), None);
        assert_eq!(
            predicate(Some("com.example.app"), Some("/Sim/App.app\n"), false).unwrap(),
            "(processImagePath BEGINSWITH \"/Sim/App.app/\" OR subsystem BEGINSWITH \"com.example.app\")"
        );
        for folder in ["/Sim/A\" OR 1 == 1 OR \"", "/Sim/A\\", "relative"] {
            let text = predicate(Some("SpringBoard"), Some(folder), true).unwrap();
            assert_eq!(
                text,
                "(process == \"SpringBoard\" OR subsystem BEGINSWITH \"SpringBoard\") AND (messageType == error OR messageType == fault)"
            );
        }
    }
}
