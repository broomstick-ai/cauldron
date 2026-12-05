//! **ISSUE #29, ITEMS 2 AND 3 — PERMISSIONS UNDER SETTINGS, AND THE
//! SETTINGS BAR ONLY INSIDE SETTINGS.**
//!
//! Item 2: *"Permissions is nested under Settings, not a top-level menu
//! item"*, and *"Permissions follow the global > cauldron inheritance
//! pattern: a global value, and each cauldron can override it (the cauldron
//! value wins where set)."* Item 3: *"the sub-menu tab bar sits within the
//! Settings view (below the main bar), and shows only while Settings is
//! open."*

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use env::paths::Source;
use env::Environment;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use tui::cauldron::app::{App, CTab, Hit};
use tui::cauldron::menu::{Bound, CfgTab, Entry, CAULDRON_PERMISSION_KEYS, PERMISSION_KEYS};
use tui::cauldron::render_to_text;
use tui::cauldron::settings::{self, Ctx, Val};
use tui::cauldron::store::seed_dir;

fn scratch_root() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "settings-29-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn env_in(root: &Path, name: &str) -> Environment {
    Environment { root: root.to_path_buf(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") }
        .for_name(name)
        .unwrap()
}

fn open_in(root: &Path, name: &str) -> App {
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    std::fs::create_dir_all(root.join("data").join(name)).unwrap();
    App::open(env_in(root, name), seed_dir(), true).expect("the face opens")
}

fn key(a: &mut App, code: KeyCode, m: KeyModifiers) {
    a.handle(Event::Key(KeyEvent::new(code, m)));
}

fn rows(a: &mut App) -> Vec<String> {
    render_to_text(a, 120, 40).unwrap()
}

fn mode(a: &App, k: &'static str) -> Val {
    a.sget(&Bound::new(k, Ctx::default())).val
}

/// **ITEM 2, THE INHERITANCE.** A global value set in one cauldron is what
/// every cauldron's own value reads until that cauldron sets one; a
/// cauldron's value wins there and only there; clearing it returns to the
/// global value. Each is kept where it belongs: the global value once,
/// beside every cauldron's, and the override in that cauldron's own file.
#[test]
fn a_cauldron_inherits_the_global_permission_and_its_own_value_wins_where_set() {
    let root = scratch_root();
    let mut prod = open_in(&root, "prod");
    // Every permission key is global, and its override is this cauldron's.
    for (g, c) in PERMISSION_KEYS.iter().zip(CAULDRON_PERMISSION_KEYS) {
        assert!(settings::is_global(g) && !settings::is_global(c), "{g} / {c}");
        assert_eq!(settings::def(c).inherits, Some(*g), "{c} does not inherit {g}");
    }
    // Nothing set: both read the global default.
    assert_eq!(mode(&prod, "cauldron.permissions.mode"), mode(&prod, "permissions.mode"));
    prod.sset(&Bound::new("permissions.mode", Ctx::default()), Val::Str("plan".into())).unwrap();
    assert_eq!(mode(&prod, "cauldron.permissions.mode"), Val::Str("plan".into()), "prod does not inherit the global value");
    let mut dev = open_in(&root, "dev");
    assert_eq!(mode(&dev, "cauldron.permissions.mode"), Val::Str("plan".into()), "dev does not inherit the global value");
    // dev overrides: its value wins in dev, prod still inherits.
    dev.sset(&Bound::new("cauldron.permissions.mode", Ctx::default()), Val::Str("accept_edits".into())).unwrap();
    assert_eq!(mode(&dev, "cauldron.permissions.mode"), Val::Str("accept_edits".into()));
    assert_eq!(mode(&dev, "permissions.mode"), Val::Str("plan".into()), "the override changed the global value");
    let prod = open_in(&root, "prod");
    assert_eq!(mode(&prod, "cauldron.permissions.mode"), Val::Str("plan".into()), "dev's override reached prod");
    // On disk: the global value in the shared file, the override in dev's.
    let shared = std::fs::read_to_string(root.join("data/shared/tui/settings.toml")).unwrap();
    let dev_file = std::fs::read_to_string(tui::cauldron::store::soup_dir(&env_in(&root, "dev")).unwrap().join("settings.toml")).unwrap();
    assert!(shared.contains("plan") && !shared.contains("accept_edits"), "{shared}");
    assert!(dev_file.contains("accept_edits") && !dev_file.contains("\"plan\""), "{dev_file}");
    // Clearing the override returns dev to the global value.
    dev.sclear(&Bound::new("cauldron.permissions.mode", Ctx::default())).unwrap();
    assert_eq!(mode(&dev, "cauldron.permissions.mode"), Val::Str("plan".into()));
    // A list follows the same rule.
    dev.sset(&Bound::new("permissions.allowed_tools", Ctx::default()), Val::List(vec!["Read".into()])).unwrap();
    assert_eq!(mode(&dev, "cauldron.permissions.allowed_tools"), Val::List(vec!["Read".into()]));
}

/// **ITEM 2, THE PAGE.** Permissions shows the global values, then this
/// cauldron's (named), which say how many are set here; a value set here
/// changes that count.
#[test]
fn the_permissions_page_shows_the_global_values_then_this_cauldrons() {
    let root = scratch_root();
    let mut a = open_in(&root, "prod");
    let entries = a.page_entries(&CfgTab::Permissions.root());
    let heads: Vec<(String, String)> = entries.iter().filter_map(|e| if let Entry::Head(t, m) = e { Some((t.clone(), m.clone())) } else { None }).collect();
    assert_eq!(heads.len(), 2, "{heads:?}");
    assert_eq!(heads[0].0, "Global");
    assert_eq!(heads[1], ("This cauldron · prod".to_string(), "every value from global".to_string()));
    let keys: Vec<String> = entries.iter().filter_map(|e| if let Entry::Set(b) = e { Some(b.key.to_string()) } else { None }).collect();
    let g = keys.iter().position(|k| k == "permissions.mode").expect("the global mode");
    let c = keys.iter().position(|k| k == "cauldron.permissions.mode").expect("this cauldron's mode");
    assert!(g < c, "{keys:?}");
    a.sset(&Bound::new("cauldron.permissions.repos", Ctx::default()), Val::List(vec!["one".into()])).unwrap();
    let entries = a.page_entries(&CfgTab::Permissions.root());
    assert!(entries.iter().any(|e| matches!(e, Entry::Head(t, m) if t.starts_with("This cauldron") && m == "1 of 7 set here, the rest from global")), "{entries:?}");
    a.set_ctab(CTab::Permissions);
    let s = rows(&mut a).join("\n");
    assert!(s.contains("Global") && s.contains("This cauldron · prod"), "{s}");
}

/// **ITEMS 2 AND 3, BY KEY AND CLICK.** Shift-Tab and F1 … F9 go the main bar's
/// way and then the Settings bar's: F4 is Settings (this cauldron's page),
/// F5 Permissions; a click on the main bar's Settings opens the Settings bar,
/// a click on its Permissions shows Permissions, and a click on Threads
/// leaves Settings and its bar.
#[test]
fn keys_and_clicks_reach_permissions_through_settings() {
    let root = scratch_root();
    let mut a = open_in(&root, "prod");
    a.set_ctab(CTab::Cauldron);
    // F1 … F10: the main bar, the Settings bar, then Summary (issue #11).
    let order: Vec<CTab> = (1..=10).map(|n| {
        key(&mut a, KeyCode::F(n), KeyModifiers::NONE);
        a.ctab
    }).collect();
    assert_eq!(order, CTab::ALL.to_vec());
    assert_eq!(&order[..5], &[CTab::Cauldron, CTab::Threads, CTab::Status, CTab::Settings, CTab::Permissions]);
    a.set_ctab(CTab::Status);
    key(&mut a, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(a.ctab, CTab::Settings, "Shift-Tab from Status");
    key(&mut a, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(a.ctab, CTab::Permissions, "Shift-Tab from Settings");
    // Clicks.
    let click = |a: &mut App, want: CTab, y: u16| {
        rows(a);
        let r = a.hits.iter().find(|(r, h)| *h == Hit::CTab(want) && r.y == y).map(|(r, _)| *r).unwrap_or_else(|| panic!("no {want:?} at row {y}"));
        a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE }));
        a.handle(Event::Mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: r.x, row: r.y, modifiers: KeyModifiers::NONE }));
    };
    a.set_ctab(CTab::Status);
    click(&mut a, CTab::Settings, 0);
    assert_eq!(a.ctab, CTab::Settings);
    assert!(rows(&mut a)[1].contains("Permissions"), "the Settings bar did not open");
    click(&mut a, CTab::Permissions, 1);
    assert_eq!(a.ctab, CTab::Permissions);
    click(&mut a, CTab::Threads, 0);
    assert_eq!(a.ctab, CTab::Threads);
    assert!(!rows(&mut a)[1].contains("Permissions"), "the Settings bar stayed off Settings");
}


/// **N3i B1: THE PAGE SAYS WHAT IT DOES.** The Permissions page says, at its
/// top, that its values are applied to the threads this interface starts
/// (when they start) and that `repos` is not; `repos` is labelled not
/// applied on both of its rows; each applied setting's ⓘ says it is applied,
/// and `repos`' says nothing reads it.
#[test]
fn n3i_b1_the_permissions_page_says_what_is_applied_and_what_is_not() {
    let root = scratch_root();
    let mut a = open_in(&root, "prod");
    a.set_ctab(CTab::Permissions);
    let s = render_to_text(&mut a, 110, 40).unwrap().join("\n");
    assert!(s.contains("Applied to each thread started from this interface's Threads") && s.contains("repos is not applied"), "{s}");
    assert_eq!(s.matches("repos, not applied").count(), 2, "{s}");
    for k in PERMISSION_KEYS.iter().chain(CAULDRON_PERMISSION_KEYS) {
        let help = settings::help(settings::def(k));
        if k.ends_with("repos") {
            assert!(help.contains("nothing reads it"), "{k}: {help}");
        } else {
            assert!(help.contains("Applied to each thread started from the Threads tab"), "{k}: {help}");
        }
    }
}

// ── 0.1.18's rules on the Settings bar and the Permissions page ─────────────

fn mouse_at(a: &mut App, kind: MouseEventKind, x: u16, y: u16) {
    // The live face draws a frame before every event.
    rows(a);
    a.handle(Event::Mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }));
}

/// Press at `x0`, drag along row `y` to `x1`, release there.
fn drag_row(a: &mut App, y: u16, x0: u16, x1: u16) {
    mouse_at(a, MouseEventKind::Down(MouseButton::Left), x0, y);
    mouse_at(a, MouseEventKind::Drag(MouseButton::Left), (x0 + x1) / 2, y);
    mouse_at(a, MouseEventKind::Drag(MouseButton::Left), x1, y);
    mouse_at(a, MouseEventKind::Up(MouseButton::Left), x1, y);
}

fn click_at(a: &mut App, x: u16, y: u16) {
    mouse_at(a, MouseEventKind::Down(MouseButton::Left), x, y);
    mouse_at(a, MouseEventKind::Up(MouseButton::Left), x, y);
}

fn copies(a: &App) -> Vec<String> {
    a.outbox.iter().filter_map(|o| if let tui::cauldron::app::Outbox::Copy(t) = o { Some(t.clone()) } else { None }).collect()
}

fn at(rows: &[String], needle: &str) -> (u16, u16) {
    for (y, l) in rows.iter().enumerate() {
        if let Some(b) = l.find(needle) {
            return (l[..b].chars().count() as u16, y as u16);
        }
    }
    panic!("`{needle}` is not drawn:\n{}", rows.join("\n"));
}

/// **Dragging across the Settings bar or a Permissions row selects and never
/// acts** (0.1.18, #34). Dragged across the Settings bar's `Permissions`,
/// the press is a selection: the tab stays, its text is sent with 0.1.18's
/// notice. Dragged across the `This cauldron` band's head, the band stays
/// open and no value changes; a click on each still acts (the tab switches,
/// the band closes).
#[test]
fn a_drag_on_the_settings_bar_or_a_permissions_row_selects_and_never_acts() {
    let root = scratch_root();
    let mut a = open_in(&root, "prod");
    a.set_ctab(CTab::Settings);
    rows(&mut a);
    let tab = a.hits.iter().find(|(r, h)| *h == Hit::CTab(CTab::Permissions) && r.y == 1).map(|(r, _)| *r).expect("the Settings bar's Permissions");
    drag_row(&mut a, tab.y, tab.x, tab.x + tab.width - 1);
    assert_eq!(a.ctab, CTab::Settings, "a drag over the Settings bar switched the tab");
    let c = copies(&a);
    assert_eq!(c.len(), 1, "{:?}", a.outbox);
    assert!(c[0].contains("Permissions"), "{:?}", c[0]);
    assert_eq!(a.notice.as_deref(), Some(format!("sending {} characters to the terminal's clipboard (OSC 52)", c[0].chars().count()).as_str()));
    a.outbox.clear();
    click_at(&mut a, tab.x + 1, tab.y);
    assert_eq!(a.ctab, CTab::Permissions, "a click on the Settings bar did not switch");
    assert!(copies(&a).is_empty(), "a click copied: {:?}", a.outbox);

    // The Permissions page: the `This cauldron` band's head.
    let before: Vec<Val> = CAULDRON_PERMISSION_KEYS.iter().chain(PERMISSION_KEYS).map(|k| mode(&a, k)).collect();
    let r = rows(&mut a);
    let (x, y) = at(&r, "This cauldron \u{b7} prod");
    let open_below = |r: &[String]| r.get(y as usize + 1).is_some_and(|l| l.contains("permission mode"));
    assert!(open_below(&r), "the band is not open:\n{}", r.join("\n"));
    drag_row(&mut a, y, x, x + 20);
    assert!(a.modal.is_none(), "a drag raised {:?}", a.modal);
    assert!(open_below(&rows(&mut a)), "a drag over the band's head closed it");
    // And across a value: the cauldron's permission mode row.
    let (vx, vy) = at(&rows(&mut a)[y as usize + 1..], "bypass");
    drag_row(&mut a, y + 1 + vy, vx, vx + 30);
    assert!(a.modal.is_none(), "a drag over a value raised {:?}", a.modal);
    let after: Vec<Val> = CAULDRON_PERMISSION_KEYS.iter().chain(PERMISSION_KEYS).map(|k| mode(&a, k)).collect();
    assert_eq!(before, after, "a drag changed a permission");
    assert_eq!(copies(&a).len(), 2, "{:?}", a.outbox);
    a.outbox.clear();
    click_at(&mut a, x + 2, y);
    assert!(!open_below(&rows(&mut a)), "a click on the band's head did not close it");
}

/// **A ROLE'S MODEL LIST HOLDS ONE SOURCE'S MODELS**: with the
/// source `auto` it offers Claude Code's models and no local one beside
/// them; with the source local inference, its models and no Claude one.
#[test]
fn a_roles_model_list_never_puts_local_models_beside_claudes() {
    // This build greys the Local inference page (Claude Code is the only
    // inference source the page offers), so the values are the file's, as a
    // later build or a hand edit leaves them.
    let with = |pool: Option<&str>| {
        let root = scratch_root();
        let env = env_in(&root, "prod");
        let dir = tui::cauldron::store::soup_dir(&env).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = String::from("[local]\nenabled = true\nmodels = [\"qwen\"]\n");
        if let Some(p) = pool {
            t.push_str(&format!("\n[roles.coordinator]\npool = \"{p}\"\n"));
        }
        std::fs::write(dir.join("settings.toml"), t).unwrap();
        // The models registered for local inference (the daemon's source).
        let inf = env.data_root.join("inference");
        std::fs::create_dir_all(&inf).unwrap();
        std::fs::write(inf.join("models.json"), r#"{"models":[{"name":"qwen","path":"/models/qwen.gguf"}]}"#).unwrap();
        std::env::remove_var("TUI_LOCAL_MODELS");
        let a = open_in(&root, "prod");
        let role = Ctx { role: "coordinator".into(), ..Ctx::default() };
        a.choices(&Bound::new("roles.{role}.model", role))
    };
    let auto = with(None);
    assert!(auto.iter().any(|m| m == "opus"), "{auto:?}");
    assert!(!auto.iter().any(|m| m == "qwen"), "a local model beside Claude's: {auto:?}");
    let local = with(Some("local"));
    assert!(local.iter().any(|m| m == "qwen"), "{local:?}");
    assert!(!local.iter().any(|m| m == "opus"), "a Claude model under local inference: {local:?}");
}
