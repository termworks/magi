//! Shadow-git working-tree snapshots, diffs, and restores using a private temporary index.
//! Never modifies `.git/HEAD`, `.git/index`, branches, or user stashes.

use crate::scratch::{Scratch, ScratchFile};
use crate::wire::Reply;
use serde_json::json;
use std::path::{Path, PathBuf};

fn temp_index() -> ScratchFile {
    Scratch::file("casper-shadow", "idx", "index")
}

/// Validate a 40-character hexadecimal git object hash.
#[must_use]
pub fn valid_tree(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Capture the current working tree into a git tree object via a private index.
pub fn snapshot(cwd: &Path) -> Result<String, String> {
    ensure_git_repo(cwd)?;
    let idx = temp_index();
    let _ = git_with_index(cwd, &idx, &["read-tree", "HEAD"]);
    git_with_index(cwd, &idx, &["add", "-A"])?;
    let tree = git_with_index(cwd, &idx, &["write-tree"])?;
    let hash = tree.trim().to_owned();
    if !valid_tree(&hash) {
        return Err(format!("unexpected tree hash: {hash}"));
    }
    Ok(hash)
}

/// Produce a unified diff between a saved shadow tree and the current working tree.
pub fn diff(cwd: &Path, from_tree: &str) -> Result<String, String> {
    if !valid_tree(from_tree) {
        return Err("invalid checkpoint tree hash".into());
    }
    let current = snapshot(cwd)?;
    if current == from_tree {
        return Ok(String::new());
    }
    git_plain(cwd, &["diff-tree", "-p", "--stat", from_tree, &current])
}

/// Restore the working tree to match `tree` without modifying `.git/HEAD` or `.git/index`.
pub fn restore(cwd: &Path, tree: &str) -> Result<(), String> {
    if !valid_tree(tree) {
        return Err("invalid checkpoint tree hash".into());
    }
    ensure_git_repo(cwd)?;
    let before_idx = temp_index();
    let _ = git_with_index(cwd, &before_idx, &["read-tree", "HEAD"]);
    git_with_index(cwd, &before_idx, &["add", "-A"])?;
    let current = git_with_index(cwd, &before_idx, &["write-tree"])?;
    let current = current.trim();

    if current == tree {
        return Ok(());
    }

    let added = git_plain(
        cwd,
        &[
            "diff-tree",
            "-r",
            "--name-only",
            "--diff-filter=A",
            tree,
            current,
        ],
    )?;

    let restore_idx = temp_index();
    git_with_index(cwd, &restore_idx, &["read-tree", tree])?;
    let extra: Vec<&str> = added.lines().filter(|line| !line.is_empty()).collect();
    if !extra.is_empty() {
        let mut clean_args = vec!["clean", "-f", "-d", "--"];
        clean_args.extend(extra);
        let _ = git_with_index(cwd, &restore_idx, &clean_args);
    }
    git_with_index(cwd, &restore_idx, &["checkout-index", "-a", "-f"])?;
    Ok(())
}

/// CLI entrypoint for `casper checkpoint snapshot|diff|restore`.
#[must_use]
pub fn verb(args: &[String]) -> Reply {
    let sub = args.get(1).map(String::as_str).unwrap_or_default();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match sub {
        "snapshot" => {
            let dir = args.get(2).map(PathBuf::from).unwrap_or(cwd);
            match snapshot(&dir) {
                Ok(tree) => Reply::of(json!({ "tree": tree })),
                Err(why) => Reply::refused(why),
            }
        }
        "diff" => {
            let Some(tree) = args.get(2) else {
                return Reply::refused("checkpoint diff requires a tree hash");
            };
            let dir = args.get(3).map(PathBuf::from).unwrap_or(cwd);
            match diff(&dir, tree) {
                Ok(patch) => Reply::of(json!({ "diff": patch })),
                Err(why) => Reply::refused(why),
            }
        }
        "restore" => {
            let Some(tree) = args.get(2) else {
                return Reply::refused("checkpoint restore requires a tree hash");
            };
            let dir = args.get(3).map(PathBuf::from).unwrap_or(cwd);
            match restore(&dir, tree) {
                Ok(()) => Reply::of(json!({ "restored": tree })),
                Err(why) => Reply::refused(why),
            }
        }
        _ => Reply::refused(
            "checkpoint expects: snapshot [dir] | diff <tree> [dir] | restore <tree> [dir]",
        ),
    }
}

fn ensure_git_repo(cwd: &Path) -> Result<(), String> {
    let out = git_plain(cwd, &["rev-parse", "--is-inside-work-tree"])?;
    if out.trim() != "true" {
        return Err("not inside a git working tree".into());
    }
    Ok(())
}

fn git_plain(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = crate::jail::run_tied("git", args, Some(cwd), &[])
        .map_err(|e| format!("git {}: {e}", args.first().copied().unwrap_or_default()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("git exited {}", out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_with_index(cwd: &Path, index: &Path, args: &[&str]) -> Result<String, String> {
    let out = crate::jail::run_tied(
        "git",
        args,
        Some(cwd),
        &[("GIT_INDEX_FILE", index.as_os_str())],
    )
    .map_err(|e| format!("git {}: {e}", args.first().copied().unwrap_or_default()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("git exited {}", out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_diff_and_restore_leave_git_head_untouched() {
        let dir = Scratch::new("casper-checkpoint", "test");

        let _ = git_plain(&dir, &["init", "-q"]);
        let _ = git_plain(&dir, &["config", "user.email", "test@example.com"]);
        let _ = git_plain(&dir, &["config", "user.name", "Test"]);
        let _ = std::fs::write(dir.join("a.txt"), "one\n");
        let _ = git_plain(&dir, &["add", "a.txt"]);
        let _ = git_plain(&dir, &["commit", "-q", "-m", "init"]);

        let head_before = git_plain(&dir, &["rev-parse", "HEAD"]).unwrap_or_default();
        let snap = snapshot(&dir).expect("snapshot");
        assert!(valid_tree(&snap));

        std::fs::write(dir.join("a.txt"), "two\n").expect("mutate");
        std::fs::write(dir.join("extra.txt"), "new\n").expect("create");
        let patch = diff(&dir, &snap).expect("diff");
        assert!(patch.contains("-one") && patch.contains("+two"));

        restore(&dir, &snap).expect("restore");
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap_or_default(),
            "one\n"
        );
        assert!(!dir.join("extra.txt").exists());
        let head_after = git_plain(&dir, &["rev-parse", "HEAD"]).unwrap_or_default();
        assert_eq!(head_before, head_after);
    }
}
