//! The mobile tools through the real runtime: a scripted model calls them, shell scripts stand in for `simctl`, `adb`
//! and `emulator`, and the tests read what the runtime asked, refused and ran. Every argument a stand-in gets is
//! written to a log, one call a line, so a test sees exactly what reached the program.
#![cfg(unix)]

use async_trait::async_trait;
use futures::stream;
use haarness_core::{
    AgentRuntime, CoreResult, EventBus, ModelProvider, PermissionDecision, PermissionRule,
    ProviderEvent, ProviderRequest, ProviderStream, RuntimeConfig, StaticProviderRegistry,
};
use haarness_mobile_sim::{
    MobileSim,
    toolchain::{Program, Toolchain},
};
use haarness_protocol::{
    ApprovalMode, CreateThreadRequest, Item, ItemData, PendingPermissionInfo, PermissionReply,
    PermissionReplyDecision, ProviderInfo, RequestId, StartTurnRequest, ThreadId,
};
use haarness_server::NativeToolRegistry;
use haarness_store::SqliteStore;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const PHONE: &str = "44444444-4444-4444-4444-444444444444";
const OFF: &str = "55555555-5555-5555-5555-555555555555";

/// The chat's model, and Auto's reviewer when a request carries the verdict schema.
#[derive(Default)]
struct Scripted {
    rounds: Mutex<VecDeque<Vec<ProviderEvent>>>,
    requests: Mutex<Vec<ProviderRequest>>,
    verdicts: Mutex<VecDeque<Value>>,
    reviews: Mutex<Vec<ProviderRequest>>,
}

#[async_trait]
impl ModelProvider for Scripted {
    fn id(&self) -> &str {
        "fixture"
    }
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "fixture".into(),
            name: "Mobile fixture".into(),
            authenticated: true,
            models: vec![],
        }
    }
    async fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> CoreResult<ProviderStream> {
        let review = request
            .output_schema
            .as_ref()
            .and_then(|schema| schema["description"].as_str())
            == Some(haarness_core::auto_review::VERDICT_SCHEMA_DESCRIPTION);
        let mut events = if review {
            self.reviews.lock().unwrap().push(request);
            let verdict = self.verdicts.lock().unwrap().pop_front().unwrap_or_else(
                || json!({"risk": "low", "authorization": "high", "outcome": "allow"}),
            );
            vec![ProviderEvent::StructuredOutput(verdict)]
        } else {
            self.requests.lock().unwrap().push(request);
            self.rounds
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| vec![ProviderEvent::TextDelta("Done".into())])
        };
        events.push(ProviderEvent::Finished {
            reason: "done".into(),
        });
        Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
    }
}

fn call(id: &str, name: &str, arguments: Value) -> Vec<ProviderEvent> {
    vec![ProviderEvent::ToolCall {
        call_id: id.into(),
        name: name.into(),
        arguments,
        provider_metadata: Value::Null,
    }]
}

struct Lab {
    root: tempfile::TempDir,
    runtime: Arc<AgentRuntime>,
    provider: Arc<Scripted>,
}

fn script(path: &Path, body: &str) -> Program {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    Program::new(path)
}

fn toolchain(root: &Path) -> Toolchain {
    let picture = root.join("picture.png");
    image::DynamicImage::new_rgb8(1080, 2400)
        .save(&picture)
        .unwrap();
    std::fs::write(
        root.join("simulators.json"),
        json!({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-27-1": [
            {"udid": PHONE, "name": "iPhone 17", "state": "Booted", "isAvailable": true},
            {"udid": OFF, "name": "iPhone Air", "state": "Shutdown", "isAvailable": true},
        ]}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(root.join("avd"), "pixel-9").unwrap();
    std::fs::write(
        root.join("logcat"),
        (0..3000).fold(String::new(), |mut log, index| {
            use std::fmt::Write as _;
            let pid = if index % 2 == 0 { 4321 } else { 99 };
            let _ = writeln!(
                log,
                "12-31 10:00:00.000  {pid}  {pid} D Tag     : line {index}"
            );
            log
        }),
    )
    .unwrap();
    // Each argument in brackets, so one that was split or run by a shell looks different.
    let head = format!(
        "#!/bin/sh\ncd '{}' || exit 9\nline=\"$(basename \"$0\")\"\nfor a in \"$@\"; do line=\"$line [$a]\"; done\nprintf '%s\\n' \"$line\" >> calls.log\n",
        root.display()
    );
    Toolchain {
        simctl: Some(script(
            &root.join("simctl"),
            &format!(
                "{head}case \"$1\" in\nlist) cat simulators.json ;;\nio) cp picture.png \"$5\" ;;\nlaunch) echo \"$3: 777\" ;;\nget_app_container) exit 1 ;;\nterminate) case \"$3\" in *closed) echo 'found nothing to terminate' >&2; exit 3 ;; *broken) echo 'no answer' >&2; exit 4 ;; esac ;;\nspawn) echo 'Timestamp  Ty Process'; echo '2026-12-31 10:00:00 E Shop: broke' ;;\nesac\n"
            ),
        )),
        // `adb shell` really hands its line to a shell, so what the device's programs get is what a shell made of it.
        adb: Some(script(
            &root.join("adb"),
            &format!(
                "{head}case \"$1\" in devices) printf 'List of devices attached\\nemulator-5554 device\\n8A2X0 device model:Pixel_6\\n'; exit ;; esac\nserial=$2; shift 2\ncase \"$1\" in\nexec-out) echo 'a warning'; cat picture.png ;;\nlogcat) cat logcat ;;\nshell) shift; PATH=\"$PWD/device:$PATH\" SERIAL=$serial sh -c \"$*\" ;;\nesac\n"
            ),
        )),
        emulator: Some(script(
            &root.join("emulator"),
            &format!("{head}printf 'INFO    | hello\\npixel-9\\ntablet\\n'\n"),
        )),
    }
}

/// The programs on the stand-in Android device.
fn device_programs(root: &Path) {
    let folder = root.join("device");
    std::fs::create_dir(&folder).unwrap();
    let head = format!(
        "#!/bin/sh\nline=\"device $(basename \"$0\")\"\nfor a in \"$@\"; do line=\"$line [$a]\"; done\nprintf '%s\\n' \"$line\" >> '{0}/calls.log'\ncd '{0}'\n",
        root.display()
    );
    script(
        &folder.join("getprop"),
        &format!(
            "{head}echo '[sys.boot_completed]: [1]'; echo '[ro.build.version.release]: [16]'; echo '[ro.build.version.sdk]: [36]'\nif [ \"$SERIAL\" = emulator-5554 ]; then echo '[ro.boot.qemu]: [1]'; echo \"[ro.boot.qemu.avd_name]: [$(cat avd)]\"; else echo '[ro.product.model]: [Pixel 6]'; fi\n"
        ),
    );
    script(
        &folder.join("wm"),
        &format!("{head}echo 'Physical size: 1080x2400'\n"),
    );
    script(
        &folder.join("cmd"),
        &format!("{head}echo 'priority=0'; echo 'com.example.shop/.Main'\n"),
    );
    script(
        &folder.join("am"),
        &format!(
            "{head}case \"$*\" in *missing*) echo 'Error: Activity class does not exist.' ;; *) echo 'Status: ok' ;; esac\n"
        ),
    );
    script(&folder.join("pidof"), &format!("{head}echo 4321\n"));
    script(&folder.join("input"), &head);
}

impl Lab {
    fn new(mode: ApprovalMode) -> Self {
        Self::with(mode, |_| {})
    }

    fn with(mode: ApprovalMode, configure: impl FnOnce(&mut RuntimeConfig)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let toolchain = toolchain(root.path());
        device_programs(root.path());
        let provider = Arc::new(Scripted::default());
        let mut config = RuntimeConfig {
            approval_mode: mode,
            ..RuntimeConfig::default()
        };
        // The tests look at what is listed, not at what waits behind the loader.
        config.lazy_tools.mode = haarness_protocol::LazyToolMode::Off;
        configure(&mut config);
        let runtime = AgentRuntime::with_config(
            Arc::new(SqliteStore::in_memory().unwrap()),
            Arc::new(StaticProviderRegistry::new(vec![
                provider.clone() as Arc<dyn ModelProvider>
            ])),
            Arc::new(
                NativeToolRegistry::new(workspace.clone())
                    .with_tools(MobileSim::with_toolchain(toolchain).tools()),
            ),
            EventBus::new(256),
            workspace,
            String::new(),
            config,
        );
        Self {
            root,
            runtime: Arc::new(runtime),
            provider,
        }
    }

    fn workspace(&self) -> PathBuf {
        self.root.path().join("workspace")
    }

    /// What the stand-ins were called with, without the looks every call takes first.
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("calls.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| {
                ![
                    "simctl [list]",
                    "adb [devices]",
                    "emulator [-list-avds]",
                    "device getprop",
                ]
                .iter()
                .any(|look| line.starts_with(look))
                    && !line.contains("[getprop]")
            })
            .map(str::to_owned)
            .collect()
    }

    async fn thread(&self, agent: Option<&str>) -> ThreadId {
        self.runtime
            .create_thread(CreateThreadRequest {
                title: Some("Mobile".into()),
                provider: Some("fixture".into()),
                model: Some("fixture".into()),
                agent: agent.map(str::to_owned),
                ..Default::default()
            })
            .await
            .unwrap()
            .id
    }

    async fn start(&self, thread: ThreadId, rounds: Vec<Vec<ProviderEvent>>) {
        self.provider.rounds.lock().unwrap().extend(rounds);
        self.runtime
            .start_turn(
                thread,
                StartTurnRequest {
                    request_id: RequestId::new(),
                    text: "Try the app on a simulator".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    async fn permission(&self) -> PendingPermissionInfo {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(pending) = self.runtime.pending_permissions().into_iter().next() {
                    return pending;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("an approval is asked")
    }

    async fn answer(&self, pending: &PendingPermissionInfo, decision: PermissionReplyDecision) {
        self.runtime
            .reply_permission(
                &pending.permission_id,
                PermissionReply {
                    decision,
                    feedback: None,
                    option_id: None,
                },
            )
            .await
            .unwrap();
    }

    /// The turn's items once it is over; it must ask nothing more.
    async fn finish(&self, thread: ThreadId) -> Vec<Item> {
        tokio::time::timeout(Duration::from_secs(40), async {
            while self.runtime.active_turn(thread).await.unwrap().is_some() {
                let asked = self.runtime.pending_permissions();
                assert!(asked.is_empty(), "an approval nobody expected: {asked:?}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn finishes");
        self.runtime.items(thread, None).await.unwrap()
    }

    /// One call in a new chat that must not ask.
    async fn once(&self, name: &str, arguments: Value) -> (String, bool, Value) {
        let thread = self.thread(None).await;
        self.start(thread, vec![call("c1", name, arguments)]).await;
        result(&self.finish(thread).await, "c1")
    }
}

fn result(items: &[Item], id: &str) -> (String, bool, Value) {
    items
        .iter()
        .find_map(|item| match &item.data {
            ItemData::ToolResult {
                call_id,
                output,
                is_error,
                metadata,
                ..
            } if call_id == id => Some((output.clone(), *is_error, metadata.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no result for {id}"))
}

#[tokio::test]
async fn looking_asks_nothing_even_in_review() {
    let lab = Lab::new(ApprovalMode::Review);
    let (text, failed, _) = lab.once("mobile_devices", json!({})).await;
    assert!(!failed, "{text}");
    for line in [
        "5 devices, 3 running:",
        &format!("- iPhone 17 | iOS 27.1 | booted | id: {PHONE}"),
        "- pixel-9 | Android 16 (API 36) | booted | id: emulator-5554",
        "- Pixel 6 | Android 16 (API 36) | device | physical | id: 8A2X0",
        &format!("- iPhone Air | iOS 27.1 | shutdown | id: {OFF}"),
        "- tablet | shutdown | id: tablet",
    ] {
        assert!(text.contains(line), "{line} in:\n{text}");
    }

    for device in ["iPhone 17", "pixel-9"] {
        let (text, failed, metadata) = lab
            .once("mobile_screenshot", json!({"device": device}))
            .await;
        assert!(!failed, "{text}");
        assert!(
            text.contains("655x1456 pixels, shrunk from the screen's 1080x2400"),
            "{text}"
        );
        let picture = metadata["attachments"][0].as_str().unwrap();
        assert_eq!(image::image_dimensions(picture).unwrap(), (655, 1456));
    }

    let (text, failed, _) = lab
        .once(
            "mobile_logs",
            json!({"device": "pixel-9", "app": "com.example.shop", "lines": 5}),
        )
        .await;
    assert!(!failed, "{text}");
    assert_eq!(text.lines().count(), 6, "{text}");
    assert!(
        text.ends_with("line 2998") && !text.contains("line 2997"),
        "{text}"
    );
    assert!(text.contains("1495 older ones"), "{text}");

    let (text, _, _) = lab
        .once(
            "mobile_logs",
            json!({"device": "iPhone 17", "app": "com.example.shop", "seconds": 30, "errors_only": true}),
        )
        .await;
    assert!(
        text.contains("Shop: broke") && !text.contains("Timestamp"),
        "{text}"
    );
    let spawned = lab
        .calls()
        .into_iter()
        .find(|line| line.starts_with("simctl [spawn]"))
        .unwrap();
    assert!(
        spawned.contains("[--last] [30s]") && spawned.contains("process == \"com.example.shop\""),
        "{spawned}"
    );
}

#[tokio::test]
async fn review_asks_with_the_resolved_device_and_always_holds_for_that_action_there() {
    let lab = Lab::new(ApprovalMode::Review);
    let thread = lab.thread(None).await;
    let launch = |id: &str, app: &str| {
        call(
            id,
            "mobile_action",
            json!({"action": "launch", "device": "PIXEL-9", "app": app}),
        )
    };
    lab.start(
        thread,
        vec![
            launch("c1", "com.example.shop"),
            launch("c2", "com.example.other"),
        ],
    )
    .await;
    let pending = lab.permission().await;
    assert_eq!(pending.permission, "mobile_action");
    assert_eq!(pending.patterns, ["launch:pixel-9:com.example.shop"]);
    assert_eq!(
        pending.detail["__mobile"]["summary"],
        "launch com.example.shop · pixel-9"
    );
    assert!(lab.calls().is_empty(), "nothing ran yet: {:?}", lab.calls());
    lab.answer(&pending, PermissionReplyDecision::Always).await;
    let items = lab.finish(thread).await;
    for id in ["c1", "c2"] {
        let (text, failed, _) = result(&items, id);
        assert!(!failed, "{text}");
    }
    assert!(
        lab.calls()
            .contains(&"device am [start] [-W] [-n] [com.example.shop/.Main]".to_owned()),
        "{:?}",
        lab.calls()
    );

    // Another action on the same device is asked about on its own, and No runs nothing.
    let before = lab.calls().len();
    lab.start(
        thread,
        vec![call(
            "c3",
            "mobile_action",
            json!({"action": "shutdown", "device": "pixel-9"}),
        )],
    )
    .await;
    let pending = lab.permission().await;
    assert_eq!(pending.patterns, ["shutdown:pixel-9"]);
    lab.answer(&pending, PermissionReplyDecision::Refuse).await;
    let (_, failed, _) = result(&lab.finish(thread).await, "c3");
    assert!(failed);
    assert_eq!(lab.calls().len(), before);
}

#[tokio::test]
async fn auto_asks_its_reviewer_who_sees_the_device() {
    let lab = Lab::new(ApprovalMode::Auto);
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "launch", "device": "iPhone 17", "app": "com.example.shop"}),
        )
        .await;
    assert!(!failed, "{text}");
    assert_eq!(
        text,
        format!("Started com.example.shop on iPhone 17 ({PHONE}) as process 777.")
    );
    {
        let reviews = lab.provider.reviews.lock().unwrap();
        assert_eq!(reviews.len(), 1);
        let shown = format!("{:?}", reviews[0].messages);
        assert!(shown.contains("iPhone 17") && !shown.contains("__mobile"));
    }
    lab.provider.verdicts.lock().unwrap().push_back(
        json!({"risk": "high", "authorization": "low", "outcome": "deny", "rationale": "not asked for"}),
    );
    let before = lab.calls().len();
    let (_, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "shutdown", "device": "iPhone 17"}),
        )
        .await;
    assert!(failed);
    assert_eq!(lab.calls().len(), before, "a refused action runs nothing");
}

#[tokio::test]
async fn yolo_asks_nobody_and_a_deny_holds_all_the_same() {
    let lab = Lab::with(ApprovalMode::Yolo, |config| {
        for pattern in ["mobile_action:open_url:*", "mobile_screenshot:phone:*"] {
            config.base_rules.push(PermissionRule {
                pattern: pattern.into(),
                decision: PermissionDecision::Deny,
            });
        }
    });
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "tap", "device": "pixel-9", "x": 327.5, "y": 728}),
        )
        .await;
    assert!(!failed, "{text}");
    assert!(
        lab.calls()
            .contains(&"device input [tap] [540] [1200]".to_owned()),
        "a tap in the middle of the picture is one in the middle of the screen: {:?}",
        lab.calls()
    );
    assert!(lab.provider.reviews.lock().unwrap().is_empty());
    let before = lab.calls().len();
    for (name, arguments) in [
        (
            "mobile_action",
            json!({"action": "open_url", "device": "pixel-9", "url": "https://example.com"}),
        ),
        ("mobile_screenshot", json!({"device": "Pixel 6"})),
    ] {
        let (text, failed, _) = lab.once(name, arguments).await;
        assert!(failed, "{name}: {text}");
    }
    assert_eq!(lab.calls().len(), before);
}

#[tokio::test]
async fn the_plan_agent_can_look_but_is_not_given_the_actions() {
    let lab = Lab::new(ApprovalMode::Yolo);
    let thread = lab.thread(Some("plan")).await;
    lab.start(
        thread,
        vec![call(
            "c1",
            "mobile_action",
            json!({"action": "shutdown", "device": "pixel-9"}),
        )],
    )
    .await;
    let (_, failed, _) = result(&lab.finish(thread).await, "c1");
    assert!(failed);
    assert!(lab.calls().is_empty(), "{:?}", lab.calls());
    let requests = lab.provider.requests.lock().unwrap();
    let names: Vec<&str> = requests[0]
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert!(names.contains(&"mobile_screenshot"), "{names:?}");
    assert!(!names.contains(&"mobile_action"), "{names:?}");
}

#[tokio::test]
async fn text_and_urls_reach_the_device_as_they_were_written() {
    let lab = Lab::new(ApprovalMode::Yolo);
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "type", "device": "pixel-9", "text": "it's $(touch pwned); `id` & 100%s\n>x"}),
        )
        .await;
    assert!(!failed, "{text}");
    let typed: Vec<String> = lab
        .calls()
        .into_iter()
        .filter(|line| line.starts_with("device input"))
        .collect();
    assert_eq!(
        typed,
        [
            "device input [text] [it's%s$(touch%spwned);%s`id`%s&%s100%]",
            "device input [text] [s]",
            "device input [keyevent] [66]",
            "device input [text] [>x]",
        ]
    );
    let url = "https://example.com/?a=1&b=$(touch%20pwned);reboot'";
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "open_url", "device": "pixel-9", "url": url}),
        )
        .await;
    assert!(!failed, "{text}");
    let opened = lab
        .calls()
        .into_iter()
        .find(|line| line.starts_with("device am"))
        .unwrap();
    assert!(opened.ends_with(&format!("[-d] [{url}]")), "{opened}");
    assert!(!lab.root.path().join("pwned").exists());
    assert!(!lab.workspace().join("pwned").exists());
}

#[tokio::test]
async fn a_call_that_cannot_work_is_refused_before_anyone_is_asked() {
    let lab = Lab::new(ApprovalMode::Review);
    for (arguments, says) in [
        (
            json!({"action": "tap", "device": "iPhone 17", "x": 1, "y": 1}),
            "XCUITest",
        ),
        (
            json!({"action": "type", "device": "iPhone 17", "text": "x"}),
            "XCUITest",
        ),
        (
            json!({"action": "launch", "device": "pixel-9", "app": "a; reboot"}),
            "not an app's identifier",
        ),
        (
            json!({"action": "launch", "device": "iPhone 17", "app": "--console"}),
            "not an app's identifier",
        ),
        (
            json!({"action": "terminate", "device": "pixel-9", "app": "$(id)"}),
            "not an app's identifier",
        ),
        (
            json!({"action": "open_url", "device": "pixel-9", "url": "example"}),
            "not a full URL",
        ),
        (
            json!({"action": "key", "device": "pixel-9", "key": "4;reboot"}),
            "not a key",
        ),
        (
            json!({"action": "type", "device": "pixel-9", "text": "café"}),
            "plain ASCII",
        ),
        (json!({"action": "tap", "device": "pixel-9"}), "needs x"),
        (
            json!({"action": "launch", "device": "iPhone Air", "app": "com.example.shop"}),
            "not running",
        ),
        (
            json!({"action": "boot", "device": "iPhone 17"}),
            "already running",
        ),
        (json!({"action": "boot"}), "needs device"),
        (
            json!({"action": "shutdown", "device": "Pixel 6"}),
            "person's own device",
        ),
        (
            json!({"action": "launch", "device": "-s", "app": "com.example.shop"}),
            "no device -s",
        ),
        (
            json!({"action": "install", "device": "pixel-9", "path": "shop.aab"}),
            ".apk",
        ),
        (
            json!({"action": "install", "device": "iPhone 17", "path": "shop.ipa"}),
            ".app folder",
        ),
        (
            json!({"action": "launch", "app": "com.example.shop"}),
            "Several devices are running",
        ),
        (
            json!({"action": "tap", "device": "pixel-9", "x": 1, "y": 1, "__mobile": {"id": "x"}}),
            "__mobile",
        ),
    ] {
        let (text, failed, _) = lab.once("mobile_action", arguments.clone()).await;
        assert!(failed && text.contains(says), "{arguments}: {text}");
    }
    assert!(lab.calls().is_empty(), "{:?}", lab.calls());
}

#[tokio::test]
async fn an_install_reads_the_app_under_the_file_rules() {
    let lab = Lab::new(ApprovalMode::Review);
    std::fs::write(lab.workspace().join("shop.apk"), "apk").unwrap();
    let outside = lab.root.path().join("other.apk");
    std::fs::write(&outside, "apk").unwrap();
    let thread = lab.thread(None).await;
    let install = |id: &str, path: &str| {
        call(
            id,
            "mobile_action",
            json!({"action": "install", "device": "pixel-9", "path": path}),
        )
    };
    lab.start(
        thread,
        vec![
            install("c1", "shop.apk"),
            install("c2", outside.to_str().unwrap()),
            install("c3", "missing.apk"),
        ],
    )
    .await;
    let mut asked = Vec::new();
    loop {
        let pending = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(pending) = lab.runtime.pending_permissions().into_iter().next() {
                    return Some(pending);
                }
                lab.runtime.active_turn(thread).await.unwrap()?;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn goes on");
        let Some(pending) = pending else { break };
        asked.push(pending.permission.clone());
        lab.answer(&pending, PermissionReplyDecision::Once).await;
    }
    assert_eq!(
        asked,
        [
            "mobile_action",
            "mobile_action",
            "external_directory",
            "mobile_action"
        ]
    );
    let items = lab.runtime.items(thread, None).await.unwrap();
    assert!(!result(&items, "c1").1, "{:?}", result(&items, "c1"));
    assert!(!result(&items, "c2").1, "{:?}", result(&items, "c2"));
    let (text, failed, _) = result(&items, "c3");
    assert!(failed && text.contains("There is nothing at"), "{text}");
    let installed: Vec<String> = lab
        .calls()
        .into_iter()
        .filter(|line| line.contains("[install]"))
        .collect();
    assert_eq!(installed.len(), 2, "{installed:?}");
    assert!(installed[0].starts_with("adb [-s] [emulator-5554] [install] [-r] [-t] [/"));
}

/// A serial goes to whichever emulator starts next, and an approval can wait for hours.
#[tokio::test]
async fn an_approval_does_not_carry_over_to_another_emulator() {
    let lab = Lab::new(ApprovalMode::Review);
    let thread = lab.thread(None).await;
    lab.start(
        thread,
        vec![call(
            "c1",
            "mobile_action",
            json!({"action": "terminate", "device": "emulator-5554", "app": "com.example.shop"}),
        )],
    )
    .await;
    let pending = lab.permission().await;
    std::fs::write(lab.root.path().join("avd"), "somebody-elses").unwrap();
    lab.answer(&pending, PermissionReplyDecision::Once).await;
    let (text, failed, _) = result(&lab.finish(thread).await, "c1");
    assert!(failed && text.contains("no longer connected"), "{text}");
    assert!(lab.calls().is_empty(), "{:?}", lab.calls());
}

#[tokio::test]
async fn a_failure_the_device_reports_is_not_told_as_success() {
    let lab = Lab::new(ApprovalMode::Yolo);
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "launch", "device": "pixel-9", "app": "com.example.missing/.Main"}),
        )
        .await;
    assert!(failed && text.contains("does not exist"), "{text}");
    let (text, failed, _) = lab
        .once(
            "mobile_action",
            json!({"action": "tap", "device": "pixel-9", "x": 2000, "y": 10}),
        )
        .await;
    assert!(failed && text.contains("outside the screen"), "{text}");
}

#[tokio::test]
async fn ending_an_app_that_ios_ended_already_is_no_failure() {
    let lab = Lab::new(ApprovalMode::Yolo);
    let end = |app: &str| {
        lab.once(
            "mobile_action",
            json!({"action": "terminate", "device": PHONE, "app": app}),
        )
    };
    let (text, failed, _) = end("com.example.closed").await;
    assert!(!failed && text.contains("was not running"), "{text}");
    let (text, failed, _) = end("com.example.broken").await;
    assert!(failed && text.contains("no answer"), "{text}");
    let (text, failed, _) = end("com.example.shop").await;
    assert!(!failed && text.contains("Ended com.example.shop"), "{text}");
}

/// The viewers of a published chat see its transcript.
#[tokio::test]
async fn a_persons_phone_stays_out_of_a_published_chat() {
    let lab = Lab::new(ApprovalMode::Yolo);
    let thread = lab.thread(None).await;
    haarness_core::shared_chats::mark(thread);
    lab.start(
        thread,
        vec![
            call("c1", "mobile_devices", json!({})),
            call("c2", "mobile_screenshot", json!({"device": "8A2X0"})),
            call("c3", "mobile_screenshot", json!({"device": "pixel-9"})),
        ],
    )
    .await;
    let items = lab.finish(thread).await;
    assert!(!result(&items, "c1").0.contains("Pixel 6"));
    let (text, failed, _) = result(&items, "c2");
    assert!(failed && text.contains("no device 8A2X0"), "{text}");
    let (text, failed, _) = result(&items, "c3");
    assert!(!failed, "{text}");
}

#[tokio::test]
async fn a_computer_without_an_sdk_is_not_offered_the_tools() {
    for tool in MobileSim::with_toolchain(Toolchain::default()).tools() {
        assert!(!tool.offered(), "{}", tool.definition().name);
        assert!(haarness_mobile_sim::TOOLS.contains(&tool.definition().name.as_str()));
        assert_eq!(
            tool.definition().input_schema["additionalProperties"],
            json!(false)
        );
    }
}
