//! REST and SSE adapter with optional password authentication. Managed local
//! composition retains bearer authentication; every mode validates Host/Origin.

pub mod api;
pub mod auth;
pub mod bounded_glob;
mod branches;
pub mod browser;
pub mod browser_policy;
mod cloud_tools;
mod command;
mod data_folder;
pub mod engines;
mod file_lock;
pub mod files;
mod followups;
pub mod front;
pub mod hooks;
mod host_mcp;
mod lookups;
mod mcp_resources;
pub mod models;
pub mod plugins;
pub mod preview;
mod profiles;
mod prs;
pub mod remote;
mod remote_scope;
pub mod request_origin;
pub mod runner;
pub mod sharing;
pub mod skills;
mod surface;
pub mod teams;
pub mod tools;
pub mod vcs;
mod webfetch;
pub mod workflow;

pub use api::{ServerHandle, ServerState, serve};
pub use data_folder::{
    data_folder, keep_data_folder_private, private_data_folder, use_data_folder,
};
pub use hooks::{ConfiguredHooks, HookEntry};
pub use plugins::PluginRegistry;
pub use skills::FilesystemSkillRegistry;
pub use tools::{ManagementRegistry, NativeToolRegistry};
pub use workflow::WorkflowRuntimeAdapter;

mod shell;
