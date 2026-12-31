//! Lists what there is to work on, asking each platform's program at the same time.

use crate::{
    android,
    device::{Device, Platform},
    ios,
    run::{Keep, Output, run},
    toolchain::{Program, Toolchain},
};
use futures::future::join_all;
use haarness_core::{CoreError, CoreResult};
use serde_json::Value;
use std::{collections::HashSet, path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

/// The first call after a start wakes Apple's simulator service, or adb's own server, which takes several seconds.
const LISTING: Duration = Duration::from_secs(30);
const PROPERTIES: Duration = Duration::from_secs(10);

/// What was found, and why a platform's part is missing.
#[derive(Debug, Default)]
pub struct Fleet {
    pub devices: Vec<Device>,
    pub problems: Vec<String>,
}

pub fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// Every device of `platform`, or of both.
///
/// # Errors
/// Only when the turn was stopped; a program that fails is told in [`Fleet::problems`].
pub async fn list(
    toolchain: &Toolchain,
    platform: Option<Platform>,
    cancel: &CancellationToken,
) -> CoreResult<Fleet> {
    let wants = |one: Platform| platform.is_none_or(|platform| platform == one);
    let (simulators, connected, avds) = tokio::join!(
        async {
            match &toolchain.simctl {
                Some(simctl) if wants(Platform::Ios) => simulators(simctl, cancel).await,
                _ => Ok(Vec::new()),
            }
        },
        async {
            match &toolchain.adb {
                Some(adb) if wants(Platform::Android) => connected(adb, cancel).await,
                _ => Ok(Vec::new()),
            }
        },
        async {
            match &toolchain.emulator {
                Some(emulator) if wants(Platform::Android) => avds(emulator, cancel).await,
                _ => Ok(Vec::new()),
            }
        },
    );
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let mut fleet = Fleet::default();
    for (platform, found) in [
        ("iOS Simulators", simulators),
        ("Android devices", connected),
        ("Android emulators", avds),
    ] {
        match found {
            Ok(devices) => fleet.devices.extend(devices),
            Err(error) => fleet
                .problems
                .push(format!("{platform} could not be listed: {error}")),
        }
    }
    // An AVD that runs is in adb's list, under the serial it is used by.
    let running: HashSet<String> = fleet
        .devices
        .iter()
        .filter(|device| {
            device.platform == Platform::Android && device.state != "shutdown" && !device.physical
        })
        .map(|device| device.name.clone())
        .collect();
    fleet
        .devices
        .retain(|device| device.state != "shutdown" || !running.contains(&device.name));
    // What can be used now comes first; each platform's own order stays otherwise.
    fleet.devices.sort_by_key(|device| !device.ready());
    Ok(fleet)
}

/// `output` when the program succeeded, else what it said.
pub fn succeeded(output: Output) -> CoreResult<Output> {
    if output.success {
        Ok(output)
    } else {
        Err(CoreError::Tool(output.complaint()))
    }
}

async fn simulators(simctl: &Program, cancel: &CancellationToken) -> CoreResult<Vec<Device>> {
    let output = run(
        simctl,
        &args(&["list", "devices", "-j"]),
        LISTING,
        Keep::Head(8 * 1024 * 1024),
        cancel,
    )
    .await?;
    let output = succeeded(output)?;
    let listing: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| CoreError::Tool("simctl's answer could not be read.".into()))?;
    Ok(ios::devices(&listing))
}

async fn connected(adb: &Program, cancel: &CancellationToken) -> CoreResult<Vec<Device>> {
    let output = run(
        adb,
        &args(&["devices", "-l"]),
        LISTING,
        Keep::Head(256 * 1024),
        cancel,
    )
    .await?;
    let listed = android::connected(&succeeded(output)?.text());
    Ok(join_all(
        listed
            .into_iter()
            .take(32)
            .map(|(serial, state, model)| describe(adb, serial, state, model, cancel)),
    )
    .await)
}

async fn describe(
    adb: &Program,
    serial: String,
    state: String,
    model: Option<String>,
    cancel: &CancellationToken,
) -> Device {
    let said = if state == "device" {
        let output = run(
            adb,
            &android::shell(&serial, &["getprop"]),
            PROPERTIES,
            Keep::Head(1024 * 1024),
            cancel,
        )
        .await;
        output.ok().filter(|output| output.success)
    } else {
        None
    };
    let said = said.map(|output| output.text());
    let properties = said.as_deref().map(android::properties);
    let mut device = android::device(serial, state, model, properties.as_ref());
    // One that is only just starting answers no shell yet, but its console knows its name.
    if device.id.starts_with("emulator-") && device.name == device.id {
        let output = run(
            adb,
            &args(&["-s", &device.id, "emu", "avd", "name"]),
            PROPERTIES,
            Keep::Head(4096),
            cancel,
        )
        .await;
        if let Some(name) = output
            .ok()
            .filter(|output| output.success)
            .and_then(|output| android::avds(&output.text()).into_iter().next())
            .filter(|name| name != "OK")
        {
            device.name = name;
        }
    }
    device
}

/// The device behind `serial` as it is now, or `None` once it is gone.
pub async fn android_now(
    adb: &Program,
    serial: &str,
    cancel: &CancellationToken,
) -> CoreResult<Option<Device>> {
    let output = run(
        adb,
        &args(&["devices", "-l"]),
        LISTING,
        Keep::Head(256 * 1024),
        cancel,
    )
    .await?;
    let listed = android::connected(&succeeded(output)?.text())
        .into_iter()
        .find(|(found, _, _)| found == serial);
    Ok(match listed {
        Some((serial, state, model)) => Some(describe(adb, serial, state, model, cancel).await),
        None => None,
    })
}

async fn avds(emulator: &Program, cancel: &CancellationToken) -> CoreResult<Vec<Device>> {
    let output = run(
        emulator,
        &args(&["-list-avds"]),
        LISTING,
        Keep::Head(256 * 1024),
        cancel,
    )
    .await?;
    let folder = avd_folder();
    let mut devices = Vec::new();
    for name in android::avds(&succeeded(output)?.text()) {
        let system = match &folder {
            Some(folder) => tokio::fs::read_to_string(folder.join(format!("{name}.ini")))
                .await
                .ok()
                .and_then(|ini| android::avd_system(&ini)),
            None => None,
        };
        devices.push(Device {
            platform: Platform::Android,
            id: name.clone(),
            name,
            system: system.unwrap_or_default(),
            state: "shutdown".into(),
            physical: false,
        });
    }
    Ok(devices)
}

fn avd_folder() -> Option<PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    variable("ANDROID_AVD_HOME")
        .or_else(|| variable("ANDROID_USER_HOME").map(|home| home.join("avd")))
        .or_else(|| haarness_protocol::home_dir().map(|home| home.join(".android/avd")))
}
