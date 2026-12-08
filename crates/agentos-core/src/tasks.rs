use crate::error::{AgentOsError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Pending,
    Ready,
    Running,
    Verifying,
    Completed,
    Failed,
    Blocked,
    Cancelled,
    Interrupted,
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskContract {
    pub id: String,
    pub objective: String,
    pub role: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub owned_paths: Vec<String>,
    pub scope: String,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub forbidden_operations: Vec<String>,
    pub max_retries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    pub status: TaskStatus,
    pub files_modified: Vec<String>,
    pub summary: String,
    pub evidence: Vec<String>,
    pub tests_run: Vec<String>,
    pub errors: Vec<String>,
    pub session_id: Option<String>,
}

/// Validates that concurrent running tasks respect the WIP limit and have disjoint file ownership.
pub fn validate_parallel_batch(tasks: &[TaskContract], max_parallel_workers: u32) -> Result<()> {
    if tasks.len() > max_parallel_workers as usize {
        return Err(AgentOsError::Validation(format!(
            "batch size {} exceeds max_parallel_workers ({max_parallel_workers})",
            tasks.len()
        )));
    }
    let mut seen_paths = HashSet::new();
    for task in tasks {
        for path in &task.owned_paths {
            if !seen_paths.insert(path.clone()) {
                return Err(AgentOsError::Validation(format!(
                    "overlapping file ownership on '{path}' in parallel batch"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_overlapping_file_ownership() {
        let t1 = TaskContract {
            id: "t1".into(),
            objective: "a".into(),
            role: "builder".into(),
            dependencies: vec![],
            owned_paths: vec!["src/lib.rs".into()],
            scope: "core".into(),
            acceptance_criteria: vec![],
            forbidden_operations: vec![],
            max_retries: 2,
        };
        let t2 = TaskContract {
            id: "t2".into(),
            owned_paths: vec!["src/lib.rs".into()],
            ..t1.clone()
        };
        assert!(validate_parallel_batch(&[t1, t2], 2).is_err());
    }
}
