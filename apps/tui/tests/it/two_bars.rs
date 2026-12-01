//! The face's tab bars. V1.1 drew two, a global bar over the environment
//! bar; issue #29 (*"the sub-menu tab bar sits within the Settings view
//! (below the main bar), and shows only while Settings is open"*;
//! *"Permissions is nested under Settings, not a top-level menu item"*)
//! makes it ONE main bar — the dropdown, then Cauldron · Threads · Status ·
//! Settings — with the SETTINGS bar under it only while a settings page is
//! shown: This cauldron · Permissions · TUI · Devices · Providers ·
//! Accounts. Each guard reads the bars from what the frame RECORDS (the
//! click targets `draw` pushes) and the colours from the rendered buffer,
//! never from the screen's text alone, and each carries its opposition.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};

use env::paths::Source;
use env::Environment;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use tui::cauldron::app::{App, Bar, CTab, Hit};
use tui::cauldron::menu::{CfgTab, SPage};
use tui::cauldron::store::seed_dir;
use tui::cauldron::{render_bg_at, render_fg_at, render_to_text};

fn scratch_root() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "two-bars-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn env_in(root: &Path, name: &str) -> Environment {
    Environment { root: root.to_path_buf(), root_source: Source::CauldronHome, name: name.into(), name_source: Source::Default, data_root: root.join("data").join(name) }
}

fn open(root: &Path) -> App {
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    App::open(env_in(root, "prod"), seed_dir(), true).expect("opens")
}

fn app() -> App {
    open(&scratch_root())
}

const W: u16 = 120;
const H: u16 = 40;

/// The root tabs drawn on row `y` at width `w`, left to right, with their
/// click targets: parsed from the hits the frame recorded.
fn bar(a: &mut App, w: u16, y: u16) -> Vec<(CTab, Rect)> {
    render_to_text(a, w, H).unwrap();
    let mut v: Vec<(CTab, Rect)> = a.hits.iter().filter_map(|(r, h)| match h {
        Hit::CTab(t) if r.y == y => Some((*t, *r)),
        _ => None,
    }).collect();
    v.sort_by_key(|(_, r)| r.x);
    v
}

fn labels(v: &[(CTab, Rect)]) -> Vec<&'static str> {
    v.iter().map(|(t, r)| if r.y == 0 { t.label() } else { t.sub_label() }).collect()
}

/// The tabs lit on row `y`: a lit tab is drawn in ink, every other one muted
/// (`view::draw_tabs`). Read from the buffer at each tab's first cell.
fn lit(a: &mut App, y: u16) -> Vec<CTab> {
    let tabs = bar(a, W, y);
    let ink = tui_render::palette::c().ink;
    tabs.into_iter().filter(|(_, r)| render_fg_at(a, W, H, r.x, r.y).unwrap() == ink).map(|(t, _)| t).collect()
}

// ── G1: the main bar, and the Settings bar only on a settings page ──────────

#[test]
fn g1_row_0_is_the_main_bar_and_row_1_the_settings_bar_only_on_a_settings_page() {
    let mut a = app();
    a.set_ctab(CTab::Status);
    let main = bar(&mut a, W, 0);
    assert_eq!(labels(&main), ["Cauldron", "Threads", "Status", "Settings", "Summary"], "row 0");
    assert!(bar(&mut a, W, 1).is_empty(), "off Settings there is no second bar");
    // The dropdown leads row 0, before its first tab.
    let drop = a.hits.iter().find(|(_, h)| *h == Hit::Env).map(|(r, _)| *r).expect("the dropdown is drawn");
    assert_eq!(drop.y, 0, "the dropdown is on the main bar");
    assert!(drop.right() <= main[0].1.x, "the dropdown is at its left: {drop:?} {:?}", main[0].1);
    let rows = render_to_text(&mut a, W, H).unwrap();
    assert!(rows[0].trim_start().starts_with("prod  ▾"), "{:?}", rows[0]);
    // On a settings page, the Settings bar is row 1, and the main bar stays.
    a.set_ctab(CTab::Tui);
    assert_eq!(labels(&bar(&mut a, W, 0)), ["Cauldron", "Threads", "Status", "Settings", "Summary"], "row 0 on a page");
    assert_eq!(labels(&bar(&mut a, W, 1)), ["This cauldron", "Permissions", "TUI", "Devices", "Providers", "Accounts"], "row 1 on a page");
    // Every tab is on the bar CTab::bar says (Settings on both: the main
    // bar's opens the Settings bar on this cauldron's page).
    for t in CTab::ALL {
        let mut ys: Vec<u16> = a.hits.iter().filter(|(_, h)| *h == Hit::CTab(t)).map(|(r, _)| r.y).collect();
        ys.sort();
        let want = match (t, t.bar()) {
            (CTab::Settings, _) => vec![0, 1],
            (_, Bar::Main) => vec![0],
            (_, Bar::Settings) => vec![1],
        };
        assert_eq!(ys, want, "{t:?}");
    }
    let rows = render_to_text(&mut a, W, H).unwrap();
    assert!(!rows[0].contains("Config") && !rows[1].contains("Config") && !rows[1].contains("Global"), "{:?}\n{:?}", rows[0], rows[1]);
    // A click on each tab shows it.
    for t in CTab::ALL {
        if t == CTab::Threads {
            continue; // its page dials the daemon; its hit is checked above
        }
        a.set_ctab(CTab::Tui);
        render_to_text(&mut a, W, H).unwrap();
        let r = a.hits.iter().find(|(_, h)| *h == Hit::CTab(t)).map(|(r, _)| *r).unwrap();
        for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)] {
            a.handle(Event::Mouse(MouseEvent { kind, column: r.x, row: r.y, modifiers: KeyModifiers::NONE }));
        }
        assert_eq!(a.ctab, t, "a click on {}", t.label());
    }
}

// ── G2: the bars are two colours ────────────────────────────────────────────

#[test]
fn g2_the_two_bars_are_on_different_grounds() {
    let mut a = app();
    a.set_ctab(CTab::Accounts);
    let main = bar(&mut a, W, 0);
    let sub = bar(&mut a, W, 1);
    let bg = |a: &mut App, x: u16, y: u16| render_bg_at(a, W, H, x, y).unwrap();
    let (s_tab, s_left) = (bg(&mut a, sub[1].1.x, 1), bg(&mut a, 0, 1));
    let (m_tab, m_gap) = (bg(&mut a, main[1].1.x, 0), bg(&mut a, main[0].1.x - 2, 0));
    assert_ne!(s_tab, m_tab, "the Settings bar and the main bar differ");
    assert_eq!(s_tab, s_left, "row 1 is one ground");
    assert_eq!(m_tab, m_gap, "row 0 is one ground (outside the dropdown)");
    assert_eq!(s_tab, tui::cauldron::look::global_bar_bg());
    assert_eq!(m_tab, tui::cauldron::look::env_bar_bg());
    assert_ne!(s_tab, tui_render::palette::c().surface, "the bar is not the page's ground");
}

// ── G3: what is lit ─────────────────────────────────────────────────────────

/// Off Settings exactly one tab is lit, the one shown; on a settings page
/// the main bar's Settings and the page's own tab on the Settings bar.
#[test]
fn g3_the_tab_shown_is_lit_and_settings_with_any_page() {
    let mut a = app();
    a.set_ctab(CTab::Accounts);
    assert_eq!(lit(&mut a, 0), [CTab::Settings], "on Accounts, the main bar's Settings is lit");
    assert_eq!(lit(&mut a, 1), [CTab::Accounts], "and Accounts alone on the Settings bar");
    a.set_ctab(CTab::Status);
    assert_eq!(lit(&mut a, 0), [CTab::Status], "Status alone is lit");
    for t in CTab::ALL.into_iter().filter(|t| *t != CTab::Threads) {
        a.set_ctab(t);
        if t.is_page() {
            assert_eq!(lit(&mut a, 0), [CTab::Settings], "{t:?}");
            assert_eq!(lit(&mut a, 1), [t], "{t:?}");
        } else {
            assert_eq!(lit(&mut a, 0), [t], "{t:?}");
            assert!(bar(&mut a, W, 1).is_empty(), "{t:?}");
        }
    }
}

// ── G4: switching environment keeps the tab and its bands ──────────────────

#[test]
fn g4_an_environment_switch_keeps_a_global_tab_and_its_open_band() {
    let mut a = app();
    a.set_ctab(CTab::Accounts);
    let band = SPage::Pool("claude_code".into());
    assert!(!a.snav.is_open(&band), "sentinel: shut by default");
    a.snav.set_open(band.clone(), true);
    a.switch_env("dev").unwrap();
    // Opposition: the switch happened — the dropdown names the other one.
    let rows = render_to_text(&mut a, W, H).unwrap();
    assert!(rows[0].trim_start().starts_with("dev  ▾"), "{:?}", rows[0]);
    assert_eq!(a.env.name, "dev");
    assert_eq!((a.ctab, a.cfg_tab), (CTab::Accounts, CfgTab::Accounts), "the tab stayed");
    assert!(a.snav.is_open(&band), "the band stayed open");
    assert_eq!(lit(&mut a, 1), [CTab::Accounts]);
    // An environment tab is kept as well.
    a.set_ctab(CTab::Status);
    a.switch_env("prod").unwrap();
    assert_eq!(a.ctab, CTab::Status);
}

// ── G5: the flags ───────────────────────────────────────────────────────────

/// The BUILT face's one frame, `--cauldron --dump` plus `args`, in `root`.
fn dump(root: &Path, args: &[&str]) -> (i32, String, String) {
    let mut c = crate::face::Face::new(&root.with_extension("face"));
    c.arg("--cauldron")
        .arg("--dump")
        .args(["--env", "prod", "--seeds"])
        .arg(seed_dir())
        .args(["--size", "120x40"])
        .args(args)
        .env("HOME", root)
        .env("CAULDRON_HOME", root)
        .env_remove("CAULDRON_ENV")
        .env_remove("CAULDRON_ENV_SOURCE")
        .env_remove("ENV")
        .stdin(Stdio::null());
    let o = c.output().expect("spawn tui");
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
}

#[test]
fn g5_tab_names_every_tab_config_tab_still_maps_and_config_is_refused() {
    let root = scratch_root();
    drop(open(&root)); // prod exists
    // --tab accounts: the accounts' sources, and none of Providers' own.
    let (rc, acc, err) = dump(&root, &["--tab", "accounts"]);
    assert_eq!(rc, 0, "{err}");
    assert!(acc.contains("Claude Code") && !acc.contains("Inference endpoints"), "{acc}");
    // --config-tab providers (deprecated, one release): Providers' page.
    let (rc, prov, err) = dump(&root, &["--config-tab", "providers"]);
    assert_eq!(rc, 0, "{err}");
    assert!(prov.contains("Inference endpoints") && !prov.contains("▸ Claude Code"), "{prov}");
    // --config-tab cauldron: this cauldron's page, which is Settings now.
    let (rc, set, err) = dump(&root, &["--config-tab", "cauldron"]);
    assert_eq!(rc, 0, "{err}");
    assert!(set.contains("cauldron enabled"), "{set}");
    let (_, set2, _) = dump(&root, &["--tab", "settings"]);
    assert_eq!(set, set2, "--config-tab cauldron is --tab settings");
    // --tab config is refused, naming the new tabs.
    let (rc, _, err) = dump(&root, &["--tab", "config"]);
    assert_ne!(rc, 0);
    for t in ["tui", "devices", "providers", "accounts", "settings"] {
        assert!(err.contains(t), "`--tab config` names {t}: {err}");
    }
    // Opposition: an unknown tab is refused too, and a known one is not.
    let (rc, _, err) = dump(&root, &["--tab", "foo"]);
    assert!(rc != 0 && err.contains("no tab `foo`"), "{rc} {err}");
    let (rc, _, err) = dump(&root, &["--tab", "tui"]);
    assert_eq!(rc, 0, "{err}");
    // USAGE lists --config-tab as deprecated.
    let (_, out, err) = {
        let mut c = crate::face::Face::new(&root.with_extension("face-help"));
        c.args(["--cauldron", "--help"]).env("HOME", &root).env("CAULDRON_HOME", &root).stdin(Stdio::null());
        let o = c.output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    let help = format!("{out}{err}");
    assert!(help.contains("--config-tab   DEPRECATED"), "{help}");
    // Stored names keep resolving: `config` was Config's first page.
    assert_eq!(CTab::stored("config"), Some(CTab::Settings));
    assert_eq!(CTab::parse("config"), None);
}

// ── G6: both bars fit, one line each ────────────────────────────────────────

#[test]
fn g6_each_bar_is_one_line_within_the_width_at_120_80_and_60() {
    let mut a = app();
    a.set_ctab(CTab::Accounts);
    for w in [120u16, 80, 60] {
        let rows = render_to_text(&mut a, w, H).unwrap();
        for (y, want) in [(0u16, CTab::ENV.to_vec()), (1, CTab::SETTINGS.to_vec())] {
            let tabs = bar(&mut a, w, y);
            assert_eq!(tabs.iter().map(|(t, _)| *t).collect::<Vec<_>>(), want, "{w}: row {y}");
            for (t, r) in &tabs {
                let label = if y == 0 { t.label() } else { t.sub_label() };
                assert_eq!(r.width as usize, label.chars().count(), "{w}: {t:?} is whole: {:?}", rows[y as usize]);
                assert!(r.right() <= w, "{w}: {t:?} is inside the width");
                // Under each tab's click target is that tab's whole label.
                let drawn: String = rows[y as usize].chars().skip(r.x as usize).take(r.width as usize).collect();
                assert_eq!(drawn, label, "{w}: {t:?}'s target is over its label: {:?}", rows[y as usize]);
            }
        }
        let stray: Vec<_> = a.hits.iter().filter(|(r, h)| matches!(h, Hit::CTab(_)) && r.y > 1).collect();
        assert!(stray.is_empty(), "{w}: a root tab spilled off its bar: {stray:?}");
        assert!(!rows[2].contains("Accounts") && !rows[2].contains("Permissions"), "{w}: {:?}", rows[2]);
    }
    let rows = render_to_text(&mut a, 120, H).unwrap();
    assert!(rows[0].ends_with("Cauldron | Threads | Status | Settings | Summary"), "{:?}", rows[0]);
    assert!(rows[1].ends_with("This cauldron | Permissions | TUI | Devices | Providers | Accounts"), "{:?}", rows[1]);
    let rows = render_to_text(&mut a, 60, H).unwrap();
    assert!(rows[1].ends_with("This cauldron|Permissions|TUI|Devices|Providers|Accounts"), "{:?}", rows[1]);
    // Off Settings: one bar, and the page starts on row 1.
    a.set_ctab(CTab::Status);
    render_to_text(&mut a, 120, H).unwrap();
    assert!(!a.hits.iter().any(|(r, h)| matches!(h, Hit::CTab(_)) && r.y > 0), "a tab below the main bar off Settings");
}

// ── G7: no numbers on the root tabs ─────────────────────────────────────────

#[test]
fn g7_no_root_tab_carries_a_number() {
    let mut a = app();
    a.set_ctab(CTab::Tui);
    let tabs: Vec<(CTab, Rect)> = [bar(&mut a, W, 0), bar(&mut a, W, 1)].concat();
    assert_eq!(tabs.len(), 11, "five on the main bar, six on the Settings bar");
    let rows = render_to_text(&mut a, W, H).unwrap();
    for (t, r) in &tabs {
        let drawn: String = rows[r.y as usize].chars().skip(r.x as usize).take(r.width as usize).collect();
        assert_eq!(drawn, if r.y == 0 { t.label() } else { t.sub_label() }, "{t:?}");
        assert!(!drawn.chars().any(|c| c.is_ascii_digit()), "{t:?}: {drawn:?}");
    }
    // Opposition: the cluster tab bar under the main bar still carries its
    // count.
    a.set_ctab(CTab::Cauldron);
    let x1 = a.forest.find("X-1").unwrap();
    a.select(x1);
    let n = a.active_questions();
    assert!(n > 0, "sentinel: the seed waits on him");
    let rows = render_to_text(&mut a, W, H).unwrap();
    assert!(rows.iter().skip(1).any(|l| l.contains(&format!("Questions {n}"))), "{}", rows.join("\n"));
}

// ── navigation ──────────────────────────────────────────────────────────────

#[test]
fn shift_tab_cycles_the_main_bar_then_the_settings_bar_and_opt_shift_tab_crosses() {
    let mut a = app();
    let key = |c: KeyCode, m: KeyModifiers| Event::Key(KeyEvent::new(c, m));
    // From Status, so the walk never shows Threads (it dials the daemon).
    a.set_ctab(CTab::Status);
    let mut seen = vec![a.ctab];
    for _ in 0..7 {
        a.handle(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        seen.push(a.ctab);
    }
    assert_eq!(seen, [CTab::Status, CTab::Settings, CTab::Permissions, CTab::Tui, CTab::Devices, CTab::Providers, CTab::Accounts, CTab::Summary]);
    a.handle(key(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(a.ctab, CTab::Cauldron, "wraps to the main bar's first");
    // F1 … F9 in the same order.
    a.handle(key(KeyCode::F(9), KeyModifiers::NONE));
    assert_eq!(a.ctab, CTab::Accounts);
    a.handle(key(KeyCode::F(5), KeyModifiers::NONE));
    assert_eq!(a.ctab, CTab::Permissions);
    // ⌥⇧Tab: to the other bar, the tab last shown there — and back.
    a.handle(key(KeyCode::BackTab, KeyModifiers::SHIFT | KeyModifiers::ALT));
    assert_eq!(a.ctab, CTab::Cauldron, "the main bar's tab last shown");
    a.handle(key(KeyCode::BackTab, KeyModifiers::SHIFT | KeyModifiers::ALT));
    assert_eq!(a.ctab, CTab::Permissions, "and back");
    a.set_ctab(CTab::Devices);
    a.handle(key(KeyCode::BackTab, KeyModifiers::SHIFT | KeyModifiers::ALT));
    assert_eq!(a.ctab, CTab::Cauldron);
}

/// Moving between two settings pages is not leaving them (it was one tab,
/// Config); leaving for Status resets them, as leaving Config did.
#[test]
fn bands_survive_a_move_between_pages_and_reset_on_leaving_them() {
    let mut a = app();
    a.set_ctab(CTab::Accounts);
    let band = SPage::Pool("claude_code".into());
    a.snav.set_open(band.clone(), true);
    a.set_ctab(CTab::Tui);
    a.set_ctab(CTab::Accounts);
    assert!(a.snav.is_open(&band), "kept across settings pages");
    a.set_ctab(CTab::Status);
    a.set_ctab(CTab::Accounts);
    assert!(!a.snav.is_open(&band), "reset on leaving them (ui.preserve.config is off)");
}

/// Accounts holds the sources' tables Providers held; Providers keeps its
/// defaults and its endpoints.
#[test]
fn accounts_holds_the_sources_and_providers_the_endpoints() {
    let a = app();
    let bands = |p: CfgTab| a.page_entries(&p.root()).into_iter().filter_map(|e| e.band()).collect::<Vec<_>>();
    let acc = bands(CfgTab::Accounts);
    let prov = bands(CfgTab::Providers);
    assert!(acc.contains(&SPage::Pool("claude_code".into())), "{acc:?}");
    assert!(!prov.iter().any(|p| matches!(p, SPage::Pool(_))), "{prov:?}");
    assert!(prov.contains(&SPage::Endpoints) && !acc.contains(&SPage::Endpoints));
}
