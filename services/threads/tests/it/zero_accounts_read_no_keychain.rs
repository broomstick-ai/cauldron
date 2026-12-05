//! **LM4: A DAEMON WITH NO CLAUDE ACCOUNT NEVER READS THE MACHINE LOGIN.**
//!
//! The `accounts` hydrate (a face subscribing, even the Threads tab of a
//! zero-account install), `health --json` and the sampler all go through the
//! slot inventory, which added the machine default's keychain item
//! (`Claude Code-credentials`) to every read so its identity could be matched
//! against the pool's accounts. With no account and no slot there is nothing
//! to match it against, and the read was the owner's login keychain for
//! nothing (I20 round 3: a production scratch daemon ran the real
//! `/usr/bin/security` that way). The inventory now reads the machine default
//! only beside at least one account or slot.

use std::path::Path;
use std::sync::{Arc, Mutex};

use threads::accounts::{collect_slot_reports, set_keychain_reader_for_test, CredentialFacts, Registry, DEFAULT_ACCOUNT};

fn reads() -> Arc<Mutex<Vec<String>>> {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s = seen.clone();
    set_keychain_reader_for_test(Some(Arc::new(move |service: &str, _account: &str| {
        s.lock().unwrap().push(service.to_string());
        CredentialFacts::default()
    })));
    seen
}

fn inventory(data: &Path, home: &Path) -> Vec<String> {
    let mut registry = Registry::load(&data.join("accounts.toml")).unwrap();
    // What the `accounts` hydrate does before it reads (in memory only).
    registry.ensure_default();
    collect_slot_reports(&registry, data, home, chrono::Utc::now().timestamp_millis(), 7.0)
        .into_iter()
        .map(|r| r.label)
        .collect()
}

#[test]
fn with_no_account_the_inventory_reads_no_keychain_item_and_lists_no_machine_login() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let seen = reads();
    let labels = inventory(&data, &home);
    assert!(seen.lock().unwrap().is_empty(), "the keychain was read with no account: {:?}", seen.lock().unwrap());
    assert!(!labels.iter().any(|l| l == DEFAULT_ACCOUNT), "{labels:?}");

    // The other side of the rule: beside one slot the machine default is read
    // again (its identity is matched against the slot's), so the zero above
    // is the rule's and not a path that reads nothing.
    std::fs::create_dir_all(data.join("accounts").join("aa")).unwrap();
    std::fs::write(data.join("accounts").join("aa").join(".claude.json"), "{}").unwrap();
    let seen = reads();
    let labels = inventory(&data, &home);
    assert!(labels.iter().any(|l| l == DEFAULT_ACCOUNT), "{labels:?}");
    assert!(!seen.lock().unwrap().is_empty(), "the slot and the machine default were not read");
    set_keychain_reader_for_test(None);
}
