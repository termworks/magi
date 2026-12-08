//! Stamp the checkout into the binary, for evaluation artifacts.
//!
//! Best effort: a build with no repository stamps `unknown` rather than failing.

fn main() {
    for head in ["../../../../.git/HEAD", "../../.git/HEAD"] {
        if std::path::Path::new(head).exists() {
            println!("cargo:rerun-if-changed={head}");
            break;
        }
    }
    println!("cargo:rerun-if-env-changed=MAGI_BALTHASAR_GIT_REV");

    if std::env::var_os("MAGI_BALTHASAR_GIT_REV").is_some() {
        return;
    }
    let revision = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());

    if let Some(revision) = revision {
        println!("cargo:rustc-env=MAGI_BALTHASAR_GIT_REV={revision}");
    }
}
