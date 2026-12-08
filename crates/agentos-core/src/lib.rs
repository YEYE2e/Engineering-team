pub mod adapters;
pub mod agents;
pub mod config;
pub mod error;
pub mod init;
pub mod paths;
pub mod policy;
pub mod profiles;
pub mod redact;
pub mod routing;
pub mod skills;
pub mod state;
pub mod sync;
pub mod tasks;
pub mod tools;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
