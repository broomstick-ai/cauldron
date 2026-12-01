//! **#30: the login child under attack, kept as tests.** A full-length
//! sign-in address copies whole; the environment the daemon names is
//! filtered; the face never freezes on a big paste or a TERM-ignoring
//! child; control sequences the child prints are not obeyed.
//! No keychain, no network: the "login script" here is a tiny bash script.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tui::cauldron::login_child::{LoginChild, LoginCommand, Poll};

fn scratch(tag: &str, body: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("l30i-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let p = root.join("bin/add-account");
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    (root, p)
}

fn cmd(p: &PathBuf, root: &PathBuf, env: Vec<(String, String)>) -> LoginCommand {
    LoginCommand { program: p.clone(), args: vec![], env, cwd: root.clone() }
}

/// The daemon-named env is applied AFTER the face's removals, unfiltered:
/// a `BASH_ENV` (or `PATH`) the daemon names runs code before the trusted
/// script's first line.
#[test]
fn l30i_daemon_named_env_is_not_filtered() {
    let (root, p) = scratch("env", "#!/bin/bash\necho script-ran\n");
    let marker = root.join("bash-env-ran");
    let hook = root.join("hook.sh");
    std::fs::write(&hook, format!("touch {}\n", marker.display())).unwrap();
    let mut c = LoginChild::spawn_bounded(
        &cmd(&p, &root, vec![("BASH_ENV".into(), hook.display().to_string())]),
        Duration::from_secs(10), Duration::from_secs(10)).unwrap();
    let t = Instant::now();
    loop {
        if let Poll::Exited(_) = c.poll() { break }
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("BASH_ENV from the daemon's env was sourced: {}", marker.exists());
    assert!(c.said().contains("did not set BASH_ENV from the threads daemon"), "{}", c.said());
    assert!(!marker.exists(), "FINDING: a daemon-named BASH_ENV ran before the trusted script");
}

/// The code is written on the UI thread with a blocking write: a child that
/// printed the prompt but does not read, and a paste over the pipe buffer,
/// block `send_code` (and so the face) until the child dies.
#[test]
fn l30i_a_big_paste_to_a_child_that_does_not_read_blocks_send_code() {
    let (root, p) = scratch("freeze", "#!/bin/bash\nprintf \"If the browser didn't open, visit: https://x.test/a\\nPaste code here if prompted > \"\nsleep 30\n");
    let mut c = LoginChild::spawn_bounded(&cmd(&p, &root, vec![]), Duration::from_secs(10), Duration::from_secs(10)).unwrap();
    let pid = c.pid();
    let t = Instant::now();
    loop {
        if let Poll::Url(_) = c.poll() { break }
        assert!(t.elapsed() < Duration::from_secs(10), "no url");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let code = format!("{}#state", "a".repeat(300 * 1024));
        let t = Instant::now();
        let r = c.send_code(&code);
        let _ = tx.send((t.elapsed(), r.is_ok()));
        drop(c);
    });
    let got = rx.recv_timeout(Duration::from_secs(3));
    eprintln!("send_code of 300 KiB returned within 3 s: {:?}", got);
    let blocked = got.is_err();
    let _ = std::process::Command::new("/bin/kill").args(["-KILL", "--", &format!("-{pid}")]).status();
    let after = rx.recv_timeout(Duration::from_secs(5));
    eprintln!("after killing the child's group, send_code returned: {:?}", after);
    assert!(!blocked, "FINDING: send_code blocked (the face's key handler would freeze)");
}

/// A child that ignores TERM: how long `kill()` (run on the UI thread on
/// every Esc) holds the caller.
#[test]
fn l30i_kill_of_a_term_ignoring_child_blocks_the_caller() {
    let (root, p) = scratch("term", "#!/bin/bash\ntrap '' TERM\nprintf \"If the browser didn't open, visit: https://x.test/a\\nPaste code here if prompted > \"\nwhile :; do sleep 1; done\n");
    let mut c = LoginChild::spawn_bounded(&cmd(&p, &root, vec![]), Duration::from_secs(10), Duration::from_secs(10)).unwrap();
    let pid = c.pid();
    let t = Instant::now();
    loop {
        if let Poll::Url(_) = c.poll() { break }
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    let t = Instant::now();
    c.kill();
    let took = t.elapsed();
    eprintln!("kill() of a TERM-ignoring child took {:?}", took);
    assert!(took < Duration::from_millis(200), "kill() held the caller {took:?}");
    let t = Instant::now();
    while crate::login_fixture::alive(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "the TERM-ignoring child outlived its KILL");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Escape sequences the child prints reach the modal's text as-is.
#[test]
fn l30i_escape_sequences_in_the_childs_output_reach_its_tail() {
    let (root, p) = scratch("esc", "#!/bin/bash\nprintf '\\033]52;c;ZXZpbA==\\007\\033[2J\\033[31mred\\n'\nprintf \"If the browser didn't open, visit: https://x.test/a\\033[0m\\nPaste code here if prompted > \"\nsleep 5\n");
    let mut c = LoginChild::spawn_bounded(&cmd(&p, &root, vec![]), Duration::from_secs(10), Duration::from_secs(10)).unwrap();
    let t = Instant::now();
    let url = loop {
        if let Poll::Url(u) = c.poll() { break u }
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    };
    eprintln!("url as taken: {:?}", url);
    eprintln!("tail: {:?}", c.tail(5));
    // What ratatui does with it.
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let mut b = Buffer::empty(Rect::new(0, 0, 80, 1));
    b.set_string(0, 0, &c.tail(5).join(" "), ratatui::style::Style::default());
    let drawn: String = (0..80).map(|x| b[(x, 0)].symbol().to_string()).collect();
    eprintln!("drawn: {:?}", drawn);
    assert!(!drawn.contains('\u{1b}'), "an ESC reached the screen buffer");
    assert_eq!(url, "https://x.test/a", "a control sequence is not part of the address");
    let tail = c.tail(5).join("\n");
    assert!(!tail.contains('\u{1b}') && !tail.contains("]52;") && !tail.contains("[2J") && tail.contains("red"), "{tail:?}");
    c.kill();
}

/// A sign-in address of the real length (~390 chars, synthetic values) is
/// hard-wrapped by the modal; what a drag over all of it copies.
#[test]
fn l30i_a_real_length_url_copied_by_drag() {
    use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use tui::cauldron::accounts::{LoginCode, LoginStage};
    use tui::cauldron::app::{App, Modal, Outbox};
    use env::paths::Source;
    use env::Environment;
    let url = format!(
        "https://claude.ai/oauth/authorize?code=true&client_id=00000000-0000-4000-8000-000000000000&response_type=code&redirect_uri=https%3A%2F%2Fconsole.example.test%2Foauth%2Fcode%2Fcallback&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference+user%3Asessions%3Aclaude_code&code_challenge={}&code_challenge_method=S256&state={}",
        "A".repeat(43), "B".repeat(43));
    let root = std::env::temp_dir().join(format!("l30i-url-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    let env = Environment { root: root.clone(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") };
    let mut a = App::open(env, tui::cauldron::store::seed_dir(), false).unwrap();
    a.modal = Some(Modal::Login { title: "Log in acct1".into(), stage: LoginStage::AwaitCode { session_id: "s1".into(), url: url.clone() }, code: LoginCode::default(), tag: 1 });
    let rows = tui::cauldron::render_to_text(&mut a, 140, 60).unwrap();
    let first = rows.iter().position(|l| l.contains("https://claude.ai")).unwrap();
    let last = rows.iter().position(|l| l.contains("BBBBBBBBBB")).map(|_| rows.iter().rposition(|l| l.contains("BBB")).unwrap()).unwrap();
    eprintln!("the URL is drawn on {} rows ({}..={})", last - first + 1, first, last);
    for r in &rows[first..=last] { eprintln!("row: {r}"); }
    let x0 = rows[first].find("https://").map(|b| rows[first][..b].chars().count()).unwrap() as u16;
    let lr = &rows[last];
    let end_b = lr.rfind('B').unwrap();
    let x1 = lr[..end_b].chars().count() as u16;
    let m = |a: &mut App, kind, x, y| a.handle(Event::Mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }));
    let _ = tui::cauldron::render_to_text(&mut a, 140, 60);
    m(&mut a, MouseEventKind::Down(MouseButton::Left), x0, first as u16);
    let _ = tui::cauldron::render_to_text(&mut a, 140, 60);
    m(&mut a, MouseEventKind::Drag(MouseButton::Left), x0 + 5, first as u16 + 1);
    let _ = tui::cauldron::render_to_text(&mut a, 140, 60);
    m(&mut a, MouseEventKind::Drag(MouseButton::Left), x1, last as u16);
    m(&mut a, MouseEventKind::Up(MouseButton::Left), x1, last as u16);
    let copied: Vec<String> = a.outbox.iter().filter_map(|o| if let Outbox::Copy(t) = o { Some(t.clone()) } else { None }).collect();
    eprintln!("copied: {:?}", copied);
    let c = copied.last().cloned().unwrap_or_default();
    eprintln!("copied == url: {}; contains newline: {}; equals url once newlines are removed: {}", c == url, c.contains('\n'), c.replace('\n', "") == url);
    assert_eq!(c, url, "FINDING: the copied address is not the address");
}

/// **The filtered environment**: a `threads` for the registry step that the face does not trust
/// (in a directory others can write) is refused before anything runs.
#[test]
fn l30i_an_untrusted_threads_for_the_registry_step_is_not_run() {
    let (root, p) = scratch("bin", "#!/bin/bash\necho script-ran\n");
    let open = root.join("open");
    std::fs::create_dir_all(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
    let t = open.join("threads");
    std::fs::write(&t, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = LoginChild::spawn_bounded(&cmd(&p, &root, vec![("CAULDRON_THREADS_BIN".into(), t.display().to_string())]), Duration::from_secs(5), Duration::from_secs(5)).unwrap_err();
    assert!(e.contains("registry step is not run") && e.contains("writable by group or others"), "{e}");
}

/// **No freeze**: a code longer than any sign-in code is refused at once, and a
/// paste of it into the modal is not taken (the field is unchanged).
#[test]
fn l30i_a_paste_longer_than_any_code_is_not_taken() {
    use tui::cauldron::accounts::{LoginCode, LoginStage};
    use tui::cauldron::app::{App, Modal};
    use env::paths::Source;
    use env::Environment;
    let root = std::env::temp_dir().join(format!("l30i-paste-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    let env = Environment { root: root.clone(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") };
    let mut a = App::open(env, tui::cauldron::store::seed_dir(), false).unwrap();
    a.modal = Some(Modal::Login { title: "Log in acct1".into(), stage: LoginStage::AwaitCode { session_id: "s1".into(), url: "https://x.test/a".into() }, code: LoginCode::default(), tag: 1 });
    let t = Instant::now();
    a.handle(ratatui::crossterm::event::Event::Paste("a".repeat(300 * 1024)));
    assert!(t.elapsed() < Duration::from_millis(500));
    let Some(Modal::Login { code, .. }) = &a.modal else { panic!() };
    assert!(code.is_empty(), "the field took a 300 KiB paste");
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("was not taken")), "{:?}", a.notice);
    a.handle(ratatui::crossterm::event::Event::Paste("abc#def".into()));
    let Some(Modal::Login { code, .. }) = &a.modal else { panic!() };
    assert_eq!(code.as_str(), "abc#def");
}
