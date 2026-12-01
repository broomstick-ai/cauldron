//! **THE LOGIN, AS THE DAEMON HOLDS IT** (#30, 0.1.22).
//!
//! The daemon no longer runs `add-account` (and through it the interactive
//! `claude auth login`) on pipes from a headless process. The terminal
//! interface runs it in the person's own session; the daemon prepares (the
//! snapshot, the command to run) and settles (the identity guard). The pipe
//! protocol — URL line, a paste prompt with no newline, the code written only
//! after the prompt, EOF ignored — is the interface's now and is proved in
//! `apps/tui` (`cauldron::login_child`, `tests/it/login_in_face.rs`).
//!
//! These cases drive [`LoginSessions`] directly, with the on-disk fakes (no
//! keychain, no network); the WS arms and the guard's crossed / unreadable
//! cases are in `daemon_login_guard.rs`. `tests/fixtures/fake-add-account`
//! stands in for the script: it reproduces the protocol, not the credentials.

use std::path::PathBuf;

use threads::login::{LoginOptions, LoginSessions};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-add-account")
}

#[path = "support/fake_login.rs"]
mod fake_login;

fn sessions(home: &std::path::Path) -> LoginSessions {
    fake_login::install_identity_seam();
    let s = LoginSessions::default();
    s.set_keychain_for_test(fake_login::keychain_at(home));
    s
}

/// **Prepare, run as the interface would, settle**: the whole flow on a
/// fresh slot. The fixture lands `aa-owned@x.test`, the fake server reads it
/// back, and the verdict is `ok`.
#[tokio::test]
async fn a_prepared_login_run_by_the_interface_settles_verified() {
    let tmp = tempfile::tempdir().unwrap();
    let s = sessions(tmp.path());
    let p = s.prepare(&fixture(), tmp.path(), "aa-owned", LoginOptions::default()).await.expect("prepare");
    assert_eq!(p.command.program, fixture());
    assert_eq!(p.command.args, vec!["--login", "aa-owned", "--no-browser"]);
    assert_eq!(s.list().await, vec![(p.session_id.clone(), "aa-owned".to_string())]);
    let cmd = fake_login::command_json(&p.command);
    let (exit, said) = fake_login::run_as_interface(&cmd, Some("abc123#SPIKEaa-owned"));
    assert!(said.contains("If the browser didn't open, visit: https://claude.com/cai/oauth/authorize"), "{said}");
    assert_eq!(exit, Some(0), "{said}");
    let done = s.settle(&p.session_id, exit).await.expect("settle");
    assert!(done.ok, "{done:?}");
    assert_eq!(done.guard, threads::login::GuardVerdict::Verified { email: "aa-owned@x.test".into() });
    assert!(done.output.contains("signed in as aa-owned@x.test"), "{}", done.output);
    assert!(s.list().await.is_empty());
    let again = s.settle(&p.session_id, Some(0)).await.expect("a settled login is answered again");
    assert!(!again.ok && again.output.contains("had already ended"), "{}", again.output);
    let never = s.settle("never-prepared", Some(0)).await.unwrap_err().to_string();
    assert!(never.contains("no record of preparing it"), "{never}");
}

/// A bad code: the script exits 1 and nothing lands. Not ok, and the
/// verdict says nothing changed.
#[tokio::test]
async fn a_bad_code_settles_as_nothing_landed() {
    let tmp = tempfile::tempdir().unwrap();
    let s = sessions(tmp.path());
    let p = s.prepare(&fixture(), tmp.path(), "aa-owned", LoginOptions::default()).await.unwrap();
    let (exit, said) = fake_login::run_as_interface(&fake_login::command_json(&p.command), Some("not-a-real-code"));
    assert_eq!(exit, Some(1), "{said}");
    let done = s.settle(&p.session_id, exit).await.unwrap();
    assert!(!done.ok);
    assert_eq!(done.guard, threads::login::GuardVerdict::NothingLanded);
    assert!(done.output.contains("nothing changed"), "{}", done.output);
}

/// **One live login per account.** A second prepare for the same
/// account is REFUSED while the first is live, naming that it runs in
/// another interface and when it ends by itself — unless it names the
/// first as the one it replaces (the same interface starting over). Two
/// accounts may be in flight at once.
#[tokio::test]
async fn a_second_prepare_is_refused_unless_it_replaces_its_own_and_two_accounts_may_run_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let s = sessions(tmp.path());
    let a = s.prepare(&fixture(), tmp.path(), "aa-owned", LoginOptions::default()).await.unwrap();
    let err = s.prepare(&fixture(), tmp.path(), "aa-owned", LoginOptions::default()).await.unwrap_err().to_string();
    assert!(err.contains("already running in another interface") && err.contains("ends by itself"), "{err}");
    let a2 = s
        .prepare(&fixture(), tmp.path(), "aa-owned", LoginOptions { supersedes: Some(a.session_id.clone()), ..Default::default() })
        .await
        .expect("an interface replaces its own login");
    assert_ne!(a.session_id, a2.session_id);
    let b = s.prepare(&fixture(), tmp.path(), "zz-second", LoginOptions::default()).await.unwrap();
    let mut live = s.list().await;
    live.sort();
    let mut want = vec![(a2.session_id.clone(), "aa-owned".to_string()), (b.session_id.clone(), "zz-second".to_string())];
    want.sort();
    assert_eq!(live, want);
    assert!(s.cancel(&a2.session_id).await.is_some());
    assert!(s.cancel(&b.session_id).await.is_some());
    assert!(s.list().await.is_empty());
    assert!(s.cancel("no-such-session").await.is_none());
}

/// A missing script is refused before any snapshot, naming the install.
#[tokio::test]
async fn a_missing_script_is_refused_clearly() {
    let tmp = tempfile::tempdir().unwrap();
    let s = sessions(tmp.path());
    let err = s
        .prepare(&tmp.path().join("no-such-add-account"), tmp.path(), "aa-owned", LoginOptions::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("login script is not at") && err.contains("--replace-running"), "{err}");
    assert!(s.list().await.is_empty());
}

// ════════════════════════════════════════════════════════════════════════════
// ROTATION: progress is a frame, and the verdict is the JSON
// ════════════════════════════════════════════════════════════════════════════

/// **A rotation pass emits structured progress and returns a structured
/// verdict.**
///
/// The interface used to get its progress by TAILING `accounts/rotation.log`:
/// capture a byte offset, seek, read every 150ms, regex-parse another
/// program's sentences into outcomes, then classify by string prefix and decide
/// which accounts needed a manual login with `"needs" in status`.
///
/// Two things were wrong and only one was the parsing. `rotation.log` is a
/// SHARED append-only file, so a pass the operator started from the CLI a
/// second earlier interleaved into the same tail and was attributed to the
/// client's own run.
///
/// **THE MUTATIONS**, each red here:
///
/// 1. Don't set `CLAUDE_ACCOUNTS_LOG` — the fixture exits non-zero because the
///    seam is unset, which is the assertion that the log really is run-private
///    rather than the shared one.
/// 2. Return `Ok` with `Value::Null` when stdout has no parseable JSON. A pass
///    that printed nothing rotated nothing, and an empty result reads as
///    "nothing needed doing" — the phases assertion still passes, so the
///    verdict assertion is what catches it.
/// 3. Forward every log line as one opaque `note` phase. The `needs_login` and
///    `rotated` assertions go red, and the client is back to grepping prose.
#[tokio::test]
async fn a_rotation_pass_streams_phases_and_returns_the_json_verdict() {
    let tmp = tempfile::tempdir().unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-rotate");

    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let sink = seen.clone();
    let (ok, result, _errs) = threads::login::rotate(
        &script,
        tmp.path(),
        "run-1",
        false,
        |phase, detail| sink.lock().unwrap().push((phase.to_string(), detail)),
    )
    .await
    .expect("the pass should run");

    assert!(ok);

    // ── the PHASES, machine-readable ──
    let frames = seen.lock().unwrap().clone();
    let phases: Vec<&str> = frames.iter().map(|(p, _)| p.as_str()).collect();
    assert!(
        phases.contains(&"started"),
        "the pass announces itself: {phases:?}"
    );
    assert!(
        phases.contains(&"rotated"),
        "a rolled credential is `rotated`, not a line beginning with the word ROLLED that \
         a client has to recognise: {phases:?}"
    );
    assert!(phases.contains(&"skipped"), "{phases:?}");
    assert!(
        phases.contains(&"needs_login"),
        "the one outcome that needs the OPERATOR is named, rather than being found by \
         testing whether the status string contains 'needs': {phases:?}"
    );
    assert!(phases.contains(&"finished"), "{phases:?}");

    // The prose is still carried — it is the DETAIL, not the outcome.
    let rotated = frames.iter().find(|(p, _)| p == "rotated").unwrap();
    assert!(rotated.1.contains("aa-owned"), "{:?}", rotated);
    assert!(rotated.1.contains("30d"), "{:?}", rotated);

    // ── the VERDICT, from --json and not from the log ──
    assert_eq!(result["live_login"], "aa-owned");
    let slots = result["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 3);
    assert_eq!(slots[0]["outcome"], "rotated");
    assert_eq!(slots[0]["days_left"], 30.0);
    assert_eq!(
        slots[2]["days_left"],
        serde_json::Value::Null,
        "an unknown days-left is null, never 0 — the same rule the pressure view follows"
    );

    // ── the log was RUN-PRIVATE, and is cleaned up on success ──
    let shared = tmp.path().join("accounts").join("rotation.log");
    assert!(
        !shared.exists(),
        "the pass must not have written to the SHARED log — that file is what let a \
         concurrent CLI rotation interleave into the client's tail"
    );
    assert!(
        !tmp.path()
            .join("accounts/.rotate-runs/run-1.log")
            .exists(),
        "a successful pass leaves no stale progress log to become a second source of truth"
    );
}

/// **A pass whose output is unparseable is a FAILURE, not an empty success.**
#[tokio::test]
async fn a_rotation_that_produces_no_json_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    // The login fixture is not a rotate script: it prints a URL and blocks, so
    // its stdout is prose rather than JSON. That is exactly the shape being
    // guarded against.
    let err = threads::login::rotate(&fixture(), tmp.path(), "run-2", false, |_, _| {})
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("no parseable JSON"),
        "a pass that printed nothing usable rotated nothing, and reporting an empty \
         result would read as 'nothing needed doing': {err}"
    );
}

/// **The login names the INSTALLED script** (issue #30). On an install there
/// is no `<data dir>/scripts/`: the helpers are laid down under the cauldron
/// root, `share/cauldron/scripts/threads/`. The daemon finds `add-account`
/// there and names it to the interface; with no copy anywhere it is refused,
/// naming the install that lays it down; and a copy another user could
/// replace is never named at all.
#[tokio::test]
async fn a_login_on_an_install_names_the_installed_script() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (root, data) = (tmp.path().join("root"), tmp.path().join("data/prod/threads/store"));
    std::fs::create_dir_all(&data).unwrap();
    let sessions = sessions(&data);

    let missing = threads::helpers::locate_in(Some(&root), &data, "add-account");
    let err = sessions.prepare(&missing, &data, "aa-owned", LoginOptions::default()).await.unwrap_err().to_string();
    assert!(err.contains("login script is not at") && err.contains("--replace-running"), "{err}");

    let at = root.join(threads::helpers::INSTALLED_DIR).join("add-account");
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::copy(fixture(), &at).unwrap();
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = threads::helpers::locate_in(Some(&root), &data, "add-account");
    assert_eq!(script, at, "the installed copy, not <data dir>/scripts");
    assert!(!data.join("scripts").exists());
    let p = sessions.prepare(&script, &data, "aa-owned", LoginOptions::default()).await.expect("prepare names it");
    assert_eq!(p.command.program, at);
    let (_, said) = fake_login::run_as_interface(&fake_login::command_json(&p.command), None);
    assert!(said.contains("https://claude.com/cai/oauth/authorize"), "{said}");
    assert!(sessions.cancel(&p.session_id).await.is_some());

    std::fs::set_permissions(at.parent().unwrap(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let err = sessions.prepare(&script, &data, "aa-owned", LoginOptions::default()).await.unwrap_err().to_string();
    assert!(err.contains("is not run") && err.contains("writable by group or others"), "{err}");
    std::fs::set_permissions(at.parent().unwrap(), std::fs::Permissions::from_mode(0o755)).unwrap();
}
