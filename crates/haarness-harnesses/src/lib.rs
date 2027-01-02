//! Runs other coding agents that are installed on this machine.
//!
//! Each one is a program Pengby starts in a process group of its own and
//! talks to over the protocol the program publishes, on its standard input
//! and output. Nothing here reads another program's databases or keys (only
//! whether a sign-in is there), and nothing here needs Node.js: an engine
//! that does brings its own.
//!
//! - [`catalog`] knows the engines and what each can do.
//! - [`choice`] reads which model and effort a person means.
//! - [`instance`] turns the person's settings into engines to run.
//! - [`detect`] finds their programs, and asks them for models and limits.
//! - [`registry`] installs engines from the public ACP registry.
//! - [`driver`] opens sessions and runs turns; [`normalize`] is what every
//!   driver reports.
//! - [`supervisor`] owns the processes and keeps idle sessions warm.

pub mod catalog;
pub mod choice;
pub mod detect;
pub mod diff;
pub mod driver;
pub mod env;
mod error;
pub mod instance;
pub mod normalize;
pub mod policy;
mod probe_sessions;
pub mod registry;
mod rpc;
pub mod supervisor;
mod turn;

pub use driver::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, HarnessDriver, HarnessHost, HarnessSession,
    HostMcp, ImageInput, Question, QuestionOption, QuestionReply, QuestionRequest, Resume,
    SessionOptions, TurnEvents, TurnInput, driver_for, open_session,
};
pub use error::{HarnessError, HarnessResult};
pub use instance::EngineInstance;
pub use normalize::{HarnessEvent, HarnessUsage};
