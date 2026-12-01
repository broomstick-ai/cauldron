//! **A README never states a release that is not this one.** Any "This is
//! **<x.y.z>**" (or "this is <x.y.z>") in the top README or the plugin's
//! README must name the workspace version, so a statement left behind by an
//! earlier release fails here instead of going stale.

use std::path::Path;

/// Every `x.y.z` that follows "this is" (any case, optional `**`) in `text`.
fn stated(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = lower[at..].find("this is ") {
        let rest = lower[at + i + 8..].trim_start_matches('*').trim_start_matches('v');
        let v: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if v.matches('.').count() == 2 && v.split('.').all(|p| !p.is_empty()) {
            out.push(v);
        }
        at += i + 8;
    }
    out
}

#[test]
fn every_readme_version_statement_names_the_workspace_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let version = env!("CARGO_PKG_VERSION");
    for f in ["README.md", "claude-code/cauldron/README.md"] {
        let text = std::fs::read_to_string(root.join(f)).unwrap();
        for v in stated(&text) {
            assert_eq!(v, version, "{f} says \"this is {v}\", but the workspace version is {version}");
        }
    }
}

/// Opposition: the scan finds a stale statement.
#[test]
fn a_stale_statement_is_found() {
    assert_eq!(stated("Intro. This is **0.1.8**. More; this is v2.3.4 and this is a test."), vec!["0.1.8", "2.3.4"]);
}

/// **The README's Linux note says only what the code does.** Off macOS the
/// image report answers "only readable on macOS" for the running image's
/// signature, so the note may say that one "says so". File flags have no
/// reader at all off macOS (`clear_file_flags` is a no-op there), so the
/// note must call them skipped, never say they "say so".
#[test]
fn the_linux_note_says_only_what_the_code_does() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    let at = readme.find("**Development platforms.**").expect("README has the development platforms note");
    let note: String = readme[at..].split("\n\n").next().unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
    let image = std::fs::read_to_string(root.join("services/threads/src/image.rs")).unwrap();
    let update = std::fs::read_to_string(root.join("services/threads/src/update.rs")).unwrap();
    assert!(image.contains("only readable on macOS"), "the image report no longer says so off macOS");
    assert!(
        update.contains("#[cfg(not(target_os = \"macos\"))]\nfn clear_file_flags(_p: &Path) -> std::io::Result<()> {\n    Ok(())\n}"),
        "clear_file_flags off macOS is no longer the no-op the note describes"
    );
    for part in note.split(';') {
        if part.contains("say so") || part.contains("says so") {
            assert!(!part.contains("file flags"), "the note says file flags say so, and nothing reads them off macOS: {part}");
            assert!(part.contains("signature"), "a \"says so\" the code does not back: {part}");
        }
    }
    assert!(note.contains("file flags do not exist on Linux and are skipped"), "the note does not say file flags are skipped: {note}");
}
