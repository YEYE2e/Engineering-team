pub mod codex;
pub mod commandcode;
pub mod frame;
pub mod omp;
pub mod process;

use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelAccessState {
    Advertised,
    Discovered,
    ProviderAuthenticated,
    Authorized,
    Verified,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub provider: String,
    pub id: String,
    pub selector: String,
    pub name: String,
    pub context_window: Option<u64>,
    pub access_state: ModelAccessState,
}

#[derive(Debug, Clone)]
pub enum RunEvent {
    TextDelta(String),
    ToolStart(String),
    ToolEnd { name: String, is_error: bool },
    Notice(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub status: String,
    pub assistant_text: String,
}
