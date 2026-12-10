//! Turn-scoped shadow-git checkpoint hooks and Architect diff preview notices.

use crate::session::Session;
use crate::turn::Backend;
use magi_proto::Entry;

/// Snapshot before a turn begins and record the hash on the session.
pub(crate) async fn before_turn(
    session: &tokio::sync::Mutex<Session>,
    backend: &Backend,
) -> Option<String> {
    if backend.tooling.program.is_empty() {
        return None;
    }
    let tree = crate::checkpoints::snapshot(&backend.tooling.program, &backend.cwd).await?;
    let mut held = session.lock().await;
    let index = held.entries().len();
    held.checkpoints.record(index, tree.clone());
    Some(tree)
}

/// In Architect mode, emit a concise end-of-turn cumulative diff summary when files changed.
pub(crate) async fn review_architect(
    session: &tokio::sync::Mutex<Session>,
    backend: &Backend,
    before_tree: Option<&str>,
) {
    let Some(tree) = before_tree else {
        return;
    };
    let is_architect = session.lock().await.judging.mode == magi_proto::judging::Mode::Architect;
    if !is_architect || backend.tooling.program.is_empty() {
        return;
    }
    let Ok(patch) = crate::checkpoints::diff(&backend.tooling.program, &backend.cwd, tree).await
    else {
        return;
    };
    if patch.trim().is_empty() {
        return;
    }
    let summary: String = patch.lines().take(24).collect::<Vec<_>>().join("\n");
    let more = patch.lines().count().saturating_sub(24);
    let tail = if more > 0 {
        format!("\n… ({more} more diff lines)")
    } else {
        String::new()
    };
    let notice = format!(
        "Architect diff preview:\n{summary}{tail}\nRun `:diff` for full diff or `:rewind files` to revert."
    );
    let _ = session.lock().await.commit(Entry::Notice { text: notice });
}
