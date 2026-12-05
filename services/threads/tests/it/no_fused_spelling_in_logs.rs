//! **L17i F6: THE DAEMON'S LOG SAYS THE RESOURCE AND THE MODEL, NEVER THE
//! INTERNAL `local:<name>` ID.** A live run logged `model=local:qwen` in
//! `threads.log` ("killed processes the local turn left running"): a log line
//! formatted the lane's internal id (`model_id`). A source guard, because
//! the lines in question fire only from a real local turn's sweep: no
//! `tracing::` invocation in the daemon's source may format a field from the
//! internal id (`model_id`, `lane_id()`, `lane_of`), and none may log the
//! store's `local` account token as an account.

use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push((p.display().to_string(), std::fs::read_to_string(&p).unwrap()));
        }
    }
}

/// Each `tracing::<level>!( … )` invocation's text, with its file and line.
fn invocations(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("tracing::") {
        let start = from + i;
        let Some(open) = text[start..].find("!(").map(|o| start + o + 2) else { break };
        let mut depth = 1;
        let mut end = open;
        for (k, c) in text[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + k;
                        break;
                    }
                }
                _ => {}
            }
        }
        let line = text[..start].matches('\n').count() + 1;
        out.push((line, text[start..end].to_string()));
        from = end.max(start + 1);
    }
    out
}

#[test]
fn no_log_line_formats_the_internal_lane_id_or_local_as_an_account() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut bad = Vec::new();
    for (path, text) in &files {
        // Test modules are not the daemon's log.
        let text = text.split("#[cfg(test)]\nmod tests").next().unwrap_or(text);
        for (line, inv) in invocations(text) {
            let flat = inv.split_whitespace().collect::<Vec<_>>().join(" ");
            let internal = ["model_id", "lane_id()", "lane_of("].iter().any(|k| flat.contains(k));
            // `local` logged AS an account (a field's value), not a message
            // that names the reserved word to say it is ignored.
            let local_account = flat.contains("= %crate::local::LOCAL_ACCOUNT")
                || flat.contains("= crate::local::LOCAL_ACCOUNT")
                || flat.contains("account = %LOCAL_ACCOUNT")
                || flat.contains("account's name");
            if internal || local_account {
                bad.push(format!("{path}:{line}: {flat}"));
            }
        }
    }
    assert!(bad.is_empty(), "log lines that would show the internal id or `local` as an account:\n{}", bad.join("\n"));
}
