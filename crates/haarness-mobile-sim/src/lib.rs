//! Mobile tools for Pengby agents: the four `mobile_*` tools let them see iOS Simulators, Android emulators and
//! connected Android phones, look at a screen or a log, and start apps and use them. Everything goes through the
//! command-line tools Apple and Google publish for this: `xcrun simctl`, `adb` and `emulator`. No private framework is
//! linked or loaded.
//!
//! The tools are listed only on a computer that has one of these ([`toolchain`]). Looking changes nothing and runs like
//! a read; every `mobile_action` is a `mobile_action:<action>:<device>[:<what>]` operation for the permission rules.
//!
//! Modules: [`toolchain`] finds the programs, [`run`] runs one of them with a deadline and bounded output, [`device`]
//! says what there is to work on, [`ios`] and [`android`] read and write what each platform's tools speak, `fleet` lists
//! the devices, `look` takes pictures and reads logs, `action` does the rest, and `tools` holds what the model calls.

mod action;
pub mod android;
pub mod device;
mod fleet;
pub mod ios;
mod look;
pub mod run;
pub mod toolchain;
mod tools;

use crate::toolchain::Toolchain;
use haarness_core::Tool;
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// The names of the tools here, as the configuration's `tools` map switches them on or off.
pub const TOOLS: [&str; 4] = [
    "mobile_action",
    "mobile_devices",
    "mobile_logs",
    "mobile_screenshot",
];

/// How long what was found is believed: an SDK installed while the server runs shows up after this.
const BELIEVED: Duration = Duration::from_secs(60);

static FOUND: Mutex<Option<(Instant, Arc<Toolchain>)>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// The mobile tools of one project's registry.
pub struct MobileSim {
    /// Listed even where no SDK was found, so the model can say what is missing.
    always: bool,
    /// A toolchain to use instead of this computer's.
    given: Option<Arc<Toolchain>>,
}

impl MobileSim {
    /// `always` lists the tools whether or not this computer has an SDK.
    #[must_use]
    pub fn new(always: bool) -> Arc<Self> {
        Arc::new(Self {
            always,
            given: None,
        })
    }

    /// The tools over programs named here, such as stand-ins in a test.
    #[must_use]
    pub fn with_toolchain(toolchain: Toolchain) -> Arc<Self> {
        Arc::new(Self {
            always: false,
            given: Some(Arc::new(toolchain)),
        })
    }

    #[must_use]
    pub fn tools(self: &Arc<Self>) -> Vec<Arc<dyn Tool>> {
        tools::all(self)
    }

    /// Whether the tools are listed now. Asked every time a list is built, so an old answer is given again while a
    /// thread looks for a newer one.
    fn offered(&self) -> bool {
        self.always || self.toolchain().usable()
    }

    fn toolchain(&self) -> Arc<Toolchain> {
        if let Some(given) = &self.given {
            return given.clone();
        }
        let mut found = FOUND.lock();
        if let Some((at, toolchain)) = found.as_ref() {
            if at.elapsed() > BELIEVED && !LOOKING.swap(true, Ordering::AcqRel) {
                std::thread::spawn(|| {
                    let toolchain = Arc::new(Toolchain::detect());
                    *FOUND.lock() = Some((Instant::now(), toolchain));
                    LOOKING.store(false, Ordering::Release);
                });
            }
            return toolchain.clone();
        }
        let toolchain = Arc::new(Toolchain::detect());
        *found = Some((Instant::now(), toolchain.clone()));
        toolchain
    }
}
