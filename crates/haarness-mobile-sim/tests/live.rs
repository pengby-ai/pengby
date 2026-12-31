//! The mobile tools on this computer's own simulators and emulators. Ignored: they need Xcode or an Android SDK and
//! take minutes. Run one with
//!
//! ```sh
//! cargo test -p haarness-mobile-sim --test live -- --ignored --nocapture devices
//! PENGBY_LIVE_DEVICE="iPhone 17" cargo test -p haarness-mobile-sim --test live -- --ignored --nocapture one_device
//! ```
//!
//! `one_device` starts the device it is given, which must not be running, and shuts it down again even when a step
//! fails.

use haarness_core::{CoreResult, ExecutionSettings, Tool, ToolContext, ToolOutput};
use haarness_mobile_sim::MobileSim;
use haarness_protocol::{ThreadId, TurnId};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Instant};
use tokio_util::sync::CancellationToken;

struct Phone {
    tools: Vec<Arc<dyn Tool>>,
    folder: tempfile::TempDir,
}

impl Phone {
    fn new() -> Self {
        Self {
            tools: MobileSim::new(false).tools(),
            folder: tempfile::tempdir().unwrap(),
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> CoreResult<ToolOutput> {
        let started = Instant::now();
        let tool = self
            .tools
            .iter()
            .find(|tool| tool.definition().name == name)
            .unwrap();
        assert!(tool.offered(), "no SDK was found");
        tool.validate_arguments(&arguments)?;
        let thread = ThreadId::new();
        let cancel = CancellationToken::new();
        let output = match tool
            .prepare_arguments(arguments.clone(), thread, cancel.clone())
            .await
        {
            Ok(prepared) => {
                tool.execute(
                    prepared,
                    ToolContext {
                        execution: ExecutionSettings::default(),
                        thread_id: thread,
                        turn_id: TurnId::new(),
                        workspace: self.folder.path().to_path_buf(),
                        authorized_external_paths: Vec::new(),
                        yolo: true,
                        cancel,
                        invoker: None,
                    },
                )
                .await
            }
            Err(error) => Err(error),
        };
        let said = match &output {
            Ok(output) => output.text.clone(),
            Err(error) => format!("ERROR {error}"),
        };
        println!(
            "\n> {name} {arguments}  ({:.1} s)\n{said}",
            started.elapsed().as_secs_f32()
        );
        output
    }
}

#[tokio::test]
#[ignore = "needs Xcode or an Android SDK"]
async fn devices() {
    let output = Phone::new()
        .call("mobile_devices", json!({}))
        .await
        .unwrap();
    assert!(!output.metadata["devices"].as_array().unwrap().is_empty());
}

async fn steps(phone: &Phone, device: &str) -> CoreResult<()> {
    let android = phone
        .call("mobile_devices", json!({"platform": "android"}))
        .await?
        .metadata["devices"]
        .as_array()
        .is_some_and(|devices| devices.iter().any(|found| found["name"] == device));
    let settings = if android {
        "com.android.settings"
    } else {
        "com.apple.Preferences"
    };
    let act = |mut arguments: Value| {
        arguments["device"] = json!(device);
        phone.call("mobile_action", arguments)
    };
    act(json!({"action": "launch", "app": settings})).await?;
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    let shot = phone
        .call("mobile_screenshot", json!({"device": device}))
        .await?;
    let picture = shot.metadata["attachments"][0].as_str().unwrap();
    let (width, height) = image::image_dimensions(picture).unwrap();
    assert!(width.max(height) <= 1456);
    if let Some(folder) = std::env::var_os("PENGBY_LIVE_PICTURES") {
        let name = if android { "android" } else { "ios" };
        std::fs::copy(picture, Path::new(&folder).join(format!("{name}-1.png"))).unwrap();
    }
    if android {
        act(json!({"action": "swipe", "x": width / 2, "y": height * 3 / 4, "to_x": width / 2, "to_y": height / 4})).await?;
        act(json!({"action": "tap", "x": width / 2, "y": height / 2})).await?;
        act(json!({"action": "key", "key": "back"})).await?;
        act(json!({"action": "type", "text": "it's 100% $(id) ok"})).await?;
    } else {
        let error = act(json!({"action": "tap", "x": 10, "y": 10})).await;
        assert!(error.is_err());
    }
    act(json!({"action": "open_url", "url": "https://example.com/?a=1&b=2"})).await?;
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    let shot = phone
        .call("mobile_screenshot", json!({"device": device}))
        .await?;
    if let Some(folder) = std::env::var_os("PENGBY_LIVE_PICTURES") {
        let name = if android { "android" } else { "ios" };
        let picture = shot.metadata["attachments"][0].as_str().unwrap();
        std::fs::copy(picture, Path::new(&folder).join(format!("{name}-2.png"))).unwrap();
    }
    let logs = phone
        .call(
            "mobile_logs",
            json!({"device": device, "app": settings, "lines": 5, "seconds": 120}),
        )
        .await?;
    assert!(logs.metadata["lines"].as_u64().unwrap() <= 5);
    phone
        .call("mobile_logs", json!({"device": device, "lines": 3}))
        .await?;
    act(json!({"action": "terminate", "app": settings})).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "starts the device named in PENGBY_LIVE_DEVICE"]
async fn one_device() {
    let device = std::env::var("PENGBY_LIVE_DEVICE").expect("PENGBY_LIVE_DEVICE names a device");
    let phone = Phone::new();
    // Fails for a device that runs already, which is someone's and is left alone.
    phone
        .call(
            "mobile_action",
            json!({"action": "boot", "device": device, "headless": true}),
        )
        .await
        .unwrap();
    let done = steps(&phone, &device).await;
    phone
        .call(
            "mobile_action",
            json!({"action": "shutdown", "device": device}),
        )
        .await
        .unwrap();
    done.unwrap();
}
