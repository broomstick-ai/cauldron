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
