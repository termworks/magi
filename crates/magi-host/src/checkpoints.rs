//! Shadow-git working-tree checkpoint coordination via the configured `tools` role (`casper`).
//! Magi never invokes `git` directly; all tree snapshots, diffs, and restores cross the tool seam.

use std::path::Path;
use std::time::Duration;

const MAX_CHECKPOINTS: usize = 128;
const TIMEOUT: Duration = Duration::from_secs(10);

/// Per-session ring of `(entry_index, git_tree_hash)` checkpoints.
#[derive(Debug, Default, Clone)]
pub(crate) struct Store {
    entries: Vec<(usize, String)>,
}

impl Store {
    /// Record a checkpoint tree hash captured at `entry_index`.
    pub(crate) fn record(&mut self, entry_index: usize, tree: String) {
        if self
            .entries
            .last()
            .is_some_and(|(at, _)| *at == entry_index)
        {
            if let Some((_, last)) = self.entries.last_mut() {
                *last = tree;
            }
            return;
        }
        if self.entries.len() >= MAX_CHECKPOINTS {
            self.entries.remove(0);
        }
        self.entries.push((entry_index, tree));
    }

    /// Find the closest checkpoint tree at or before `keeps`, or the most recent checkpoint.
    #[must_use]
    pub(crate) fn for_keep(&self, keeps: usize) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(at, _)| *at <= keeps)
            .or_else(|| self.entries.last())
            .map(|(_, tree)| tree.as_str())
    }

    /// Most recently recorded checkpoint tree hash.
    #[must_use]
    pub(crate) fn latest(&self) -> Option<&str> {
        self.entries.last().map(|(_, tree)| tree.as_str())
    }

    /// Clear all stored checkpoints (for example on session resume/reset).
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Capture a shadow-git working-tree snapshot through the tools role program.
pub(crate) async fn snapshot(program: &str, cwd: &Path) -> Option<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args([
        "checkpoint",
        "snapshot",
        &cwd.display().to_string(),
        "--json",
    ]);
    let out = crate::driving::ran(cmd, None, TIMEOUT).await.ok()?;
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    reply
        .get("result")
        .and_then(serde_json::Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("tree"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// Compute a unified diff from `tree` to the current working tree via the tools role program.
pub(crate) async fn diff(program: &str, cwd: &Path, tree: &str) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args([
        "checkpoint",
        "diff",
        tree,
        &cwd.display().to_string(),
        "--json",
    ]);
    let out = crate::driving::ran(cmd, None, TIMEOUT)
        .await
        .map_err(|e| format!("{program} checkpoint diff: {e}"))?;
    let reply: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("{program}: {e}"))?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let err = reply
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("checkpoint diff refused");
        return Err(err.to_owned());
    }
    Ok(reply
        .get("result")
        .and_then(serde_json::Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("diff"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned())
}

/// Restore the working tree to `tree` via the tools role program.
pub(crate) async fn restore(program: &str, cwd: &Path, tree: &str) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args([
        "checkpoint",
        "restore",
        tree,
        &cwd.display().to_string(),
        "--json",
    ]);
    let out = crate::driving::ran(cmd, None, TIMEOUT)
        .await
        .map_err(|e| format!("{program} checkpoint restore: {e}"))?;
    let reply: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("{program}: {e}"))?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let err = reply
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("checkpoint restore refused");
        return Err(err.to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Store;

    #[test]
    fn store_resolves_closest_checkpoint_at_or_before_keep() {
        let mut store = Store::default();
        store.record(0, "a".repeat(40));
        store.record(4, "b".repeat(40));
        store.record(9, "c".repeat(40));
        assert_eq!(store.for_keep(6), Some("b".repeat(40).as_str()));
        assert_eq!(store.for_keep(0), Some("a".repeat(40).as_str()));
        assert_eq!(store.latest(), Some("c".repeat(40).as_str()));
    }
}
