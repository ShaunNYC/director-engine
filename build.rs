//! Build script (loop 11, Team T): bake the git commit into the binary
//! so every render manifest can bind the exact engine build that produced
//! it (`DIRECTOR_GIT_COMMIT`). Falls back to `"unknown"` when git is
//! unavailable (e.g. a source tarball without `.git`); the manifest
//! records the fallback honestly rather than inventing a commit.
fn main() {
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=DIRECTOR_GIT_COMMIT={commit}");
    // Re-bake when the branch moves. In a linked worktree `.git` is a
    // file, so this path is best-effort; a stale commit after a bare
    // `git commit` without a rebuild is a known, documented limit
    // (the manifest's commit is "the commit at build time").
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git");
}
