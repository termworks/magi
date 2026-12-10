//! `balthasar mirror` — git-syncable Markdown view over the authoritative SQLite witness store.
//! Hand-edits imported from Markdown land with an explicit local `Manual` user witness.

use crate::{Which, now, open};
use balthasar_model::{
    Body, Channel, Memory, NoteKind, Provenance, ScopeId, SessionId, Tier, Witness, WitnessId,
    WitnessKind,
};
use balthasar_store::mint;
use clap::Parser;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Export or import a git-diffable Markdown mirror of asserted memories.
#[derive(Debug, Parser)]
pub struct Args {
    /// Sub-action: `export` or `import`.
    action: String,
    /// Target directory to export into or import from.
    dir: PathBuf,
    /// Report what would change without writing to the store (`import` only).
    #[arg(long)]
    dry_run: bool,
    #[command(flatten)]
    how: crate::render::How,
}

/// Dispatch `balthasar mirror export|import`.
pub fn run(
    store_path: Option<&Path>,
    scope: &ScopeId,
    tool: &Which,
    args: &Args,
    floor: f64,
) -> anyhow::Result<()> {
    match args.action.as_str() {
        "export" => export(store_path, scope, tool, &args.dir, floor, args.how),
        "import" => import(store_path, scope, tool, &args.dir, args.dry_run, args.how),
        other => anyhow::bail!("unknown mirror action `{other}` (expected `export` or `import`)"),
    }
}

fn export(
    store_path: Option<&Path>,
    scope: &ScopeId,
    tool: &Which,
    dir: &Path,
    floor: f64,
    how: crate::render::How,
) -> anyhow::Result<()> {
    let at = now();
    let store = open(store_path, scope, tool)?;
    balthasar_model::runtime::private_dir(dir)?;

    let mut fact_lines = Vec::new();
    let mut habit_lines = Vec::new();
    for memory in store.all()? {
        if !memory.is_assertable(floor, at, false) {
            continue;
        }
        let witnesses = store.witnesses_of(&memory.id)?;
        let kinds: Vec<&str> = witnesses.iter().map(|w| w.kind.as_str()).collect();
        let meta = format!(
            "<!-- id:{} conf:{:.2} witnesses:{} -->",
            memory.id,
            memory.confidence,
            if kinds.is_empty() {
                "none".to_owned()
            } else {
                kinds.join(",")
            }
        );
        let body = memory.body.text().replace('\n', " ");
        let block = format!("{meta}\n- {body}\n");
        if matches!(memory.tier, Tier::Habit) {
            habit_lines.push(block);
        } else {
            fact_lines.push(block);
        }
    }

    let mut files = 0usize;
    let total = fact_lines.len() + habit_lines.len();
    if !fact_lines.is_empty() || habit_lines.is_empty() {
        let content = format!("# Facts ({scope})\n\n{}\n", fact_lines.join("\n"));
        std::fs::write(dir.join("facts.md"), content)?;
        files += 1;
    }
    if !habit_lines.is_empty() {
        let content = format!("# Habits ({scope})\n\n{}\n", habit_lines.join("\n"));
        std::fs::write(dir.join("habits.md"), content)?;
        files += 1;
    }

    if how.framed() {
        how.one(serde_json::json!({
            "dir": dir.display().to_string(),
            "files": files,
            "exported": total,
        }));
        return Ok(());
    }
    crate::say!(
        "mirrored {total} memories into {} ({files} file(s))",
        dir.display()
    );
    Ok(())
}

fn import(
    store_path: Option<&Path>,
    scope: &ScopeId,
    tool: &Which,
    dir: &Path,
    dry_run: bool,
    how: crate::render::How,
) -> anyhow::Result<()> {
    let at = now();
    let mut store = open(store_path, scope, tool)?;
    let existing: BTreeSet<String> = store
        .all()?
        .into_iter()
        .map(|m| balthasar_model::content_hash(&m.body.text()))
        .collect();

    let mut added = 0usize;
    let mut skipped = 0usize;
    for (filename, tier) in [("facts.md", Tier::Fact), ("habits.md", Tier::Habit)] {
        let path = dir.join(filename);
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let Some(item) = line.trim().strip_prefix("- ") else {
                continue;
            };
            let text = item.trim();
            if text.is_empty() {
                continue;
            }
            let hash = balthasar_model::content_hash(text);
            if existing.contains(&hash) {
                skipped += 1;
                continue;
            }
            if dry_run {
                added += 1;
                continue;
            }
            let mut memory = Memory::new(
                mint(at),
                tier,
                scope.clone(),
                Body::note(text, NoteKind::Claim),
                at,
            );
            memory.provenance = Provenance::local();
            let witness = Witness::new(
                WitnessId::new(format!(
                    "mirror-{at}-{}",
                    memory.content_hash.get(..8).unwrap_or("0")
                )),
                WitnessKind::Manual,
                SessionId::new("mirror"),
                scope.clone(),
                at,
            )
            .through(Channel::ManualWrite, None)
            .noted("mirror import");
            let _ = store.remember(memory, witness, at)?;
            added += 1;
        }
    }

    if how.framed() {
        how.one(serde_json::json!({
            "dry_run": dry_run,
            "added": added,
            "skipped": skipped,
        }));
        return Ok(());
    }
    let verb = if dry_run { "would import" } else { "imported" };
    crate::say!("{verb} {added} new/edited memories, skipped {skipped} unchanged");
    Ok(())
}
