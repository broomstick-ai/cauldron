//! **A writer label the caller gave itself.**
//!
//! The command line's soup writes (`cauldron soup import | claim | link |
//! unlink | cite`) take `--agent <label>` and store it as the `thread` of the
//! write's `agent` initiator. Nothing checks it: any caller can write
//! `--agent ripple`. The provenance that IS checked comes from elsewhere: a
//! ripple's writes carry the `ripple` initiator class (`meta.ripple` is read
//! from that, never from a label), the `mcp` service writes as
//! `mcp:<client>[:<session>]`, `ripples` and `owner` from inside the service,
//! and the command line's dumps as `cli`.
//!
//! So two rules, neither of which changes what is stored:
//! - [`refuse_reserved`]: a label may not take one of those names
//!   ([`RESERVED`]), alone or as the first part of a longer one
//!   (`ripple:run-7`, `mcp.cli`, `Owner`).
//! - [`declared_by_caller`]: wherever a stored `thread` is shown (the change
//!   feed's `by`), a label the command line wrote is marked as declared by
//!   the caller. It is recognised by the `dispatch` text the command line
//!   itself writes beside it, which every release since these verbs exist
//!   has written the same way, so rows written by an older release are
//!   marked too.

use serde_json::Value;

/// The names real provenance uses: initiator classes and the labels the
/// services and the command line write themselves.
pub const RESERVED: &[&str] = &["ripple", "ripples", "owner", "mcp", "cli", "tty", "core_mechanical", "external"];

/// The start of the `dispatch` text of each command-line write whose
/// `thread` is the caller's `--agent` label. `cauldron soup import` is
/// followed by the file's name.
pub const LABELLED_DISPATCH: &[&str] =
    &["cauldron soup import", "cauldron soup claim", "cauldron soup link", "cauldron soup unlink", "cauldron soup cite"];

/// The key the change feed adds beside `by` for a caller-declared label.
pub const DECLARED_KEY: &str = "by_declared_by_caller";

/// `Err(why)` when `label` takes a reserved name: alone, or as its first
/// part, up to the first character that is not a letter, a digit, `-` or
/// `_` (`ripple:run-7`, `mcp.cli`, `owner agent`). Case and surrounding
/// space are ignored, and `-` counts as `_`. A longer word that only begins
/// with one (`ripple-watcher`, `owners`) is another name and is allowed.
pub fn refuse_reserved(label: &str) -> Result<(), String> {
    let trimmed = label.trim();
    match reserved_taken(label) {
        None => Ok(()),
        Some(r) => Err(format!(
            "--agent `{}` is refused: `{r}` is a name the provenance cauldron writes itself uses (a ripple's \
             writes carry the ripple class, the mcp service writes as `mcp:<client>`, and `ripples`, `owner` and `cli` \
             are its own labels), and --agent is a label the caller gives itself, which nothing checks. Give another \
             label (`my-script`, say), or none for `outside-agent`. Nothing was written.",
            escaped(trimmed)
        )),
    }
}

/// **The reserved name `label` imitates, if any.**
///
/// The rule, in one sentence: a label is refused when its first word, read
/// as it is seen and with look-alike letters folded, is a reserved name AND
/// that word holds at least one Latin-script letter or the label holds an
/// invisible character; a word with no Latin letter, in a label with no
/// invisible character, is never refused, whatever its letters fold to.
///
/// Why that line: mixing a Latin letter into a word of look-alikes, or
/// hiding a character, is how an imitation is made; a word wholly in another
/// script (`мир`, Russian "world", folds to `mcp`) cannot be told from a real
/// word by a program, so it is allowed, and the change feed's
/// `by_declared_by_caller` is what keeps it from passing for provenance.
///
/// How the word is read:
/// 1. Unicode compatibility decomposition (NFKD): fullwidth, mathematical
///    and ligature forms become their plain letters, and an accented letter
///    becomes the letter and its mark.
/// 2. Invisible characters are dropped, and noted: controls, format
///    characters (zero-width space and joiners, the byte-order mark, the
///    word joiner, soft hyphen) and every other Default_Ignorable_Code_Point
///    (variation selectors, tag characters). Combining and enclosing marks
///    are dropped too, but are not invisible: `ripplé` reads as `ripple`.
/// 3. Surrounding space is trimmed, and the first word is taken: letters
///    and digits of any script, `-` and `_`, up to anything else.
/// 4. It is lowercased, `-` counts as `_`, and each letter of another script
///    that looks like a Latin one, and the digits `0` and `1`, are folded to
///    that letter ([`fold`]).
fn reserved_taken(label: &str) -> Option<&'static str> {
    use icu_properties::props::{DefaultIgnorableCodePoint, GeneralCategory, Script};
    use icu_properties::{CodePointMapData, CodePointSetData};
    let ignorable = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    let category = CodePointMapData::<GeneralCategory>::new();
    let script = CodePointMapData::<Script>::new();
    let decomposed = icu_normalizer::DecomposingNormalizerBorrowed::new_nfkd().normalize(label);
    let mut invisible = false;
    let seen: String = decomposed
        .chars()
        .filter(|c| {
            let hidden = c.is_control() || ignorable.contains(*c) || category.get(*c) == GeneralCategory::Format;
            invisible |= hidden;
            !hidden && !matches!(category.get(*c), GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark)
        })
        .collect();
    let word: Vec<char> = seen
        .trim()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .flat_map(char::to_lowercase)
        .collect();
    let latin = word.iter().any(|c| c.is_alphabetic() && script.get(*c) == Script::Latin);
    if !latin && !invisible {
        return None;
    }
    let folded: String = word.into_iter().map(fold).collect();
    RESERVED.iter().copied().find(|r| folded == *r)
}

/// A lowercase letter (or digit) that looks like a Latin one, as that
/// letter: Cyrillic, Greek and Armenian look-alikes, Latin small capitals
/// and IPA letters, and `0` and `1`. `-` is `_`. Anything else is itself.
fn fold(c: char) -> char {
    match c {
        '-' => '_',
        '0' => 'o',
        '1' => 'l',
        // Cyrillic
        'а' => 'a', 'в' => 'b', 'г' => 'r', 'ԁ' => 'd', 'е' => 'e', 'һ' => 'h', 'і' => 'i', 'ј' => 'j', 'к' => 'k',
        'ӏ' => 'l', 'м' => 'm', 'п' => 'n', 'о' => 'o', 'р' => 'p', 'ԛ' => 'q', 'ѕ' => 's', 'т' => 't', 'с' => 'c',
        'у' => 'y', 'ԝ' => 'w', 'х' => 'x', 'ь' => 'b', 'ү' => 'y', 'н' => 'h',
        // Greek
        'α' => 'a', 'β' => 'b', 'ε' => 'e', 'η' => 'n', 'ι' => 'i', 'κ' => 'k', 'ν' => 'v', 'ο' => 'o', 'ρ' => 'p',
        'τ' => 't', 'υ' => 'u', 'χ' => 'x', 'ω' => 'w', 'γ' => 'y', 'μ' => 'u',
        // Armenian
        'օ' => 'o', 'ս' => 'u', 'հ' => 'h', 'ո' => 'n', 'ց' => 'g', 'զ' => 'q', 'ւ' => 'l',
        // Latin small capitals, IPA and dotless letters
        'ı' => 'i', 'ȷ' => 'j', 'ɑ' => 'a', 'ɡ' => 'g', 'ɩ' => 'i', 'ɪ' => 'i', 'ʀ' => 'r', 'ᴄ' => 'c', 'ᴅ' => 'd',
        'ᴇ' => 'e', 'ʜ' => 'h', 'ᴋ' => 'k', 'ʟ' => 'l', 'ᴍ' => 'm', 'ɴ' => 'n', 'ᴏ' => 'o', 'ᴘ' => 'p', 'ᴛ' => 't',
        'ᴜ' => 'u', 'ᴠ' => 'v', 'ᴡ' => 'w', 'ʏ' => 'y', 'ᴢ' => 'z', 'ꜱ' => 's',
        other => other,
    }
}

/// `s` with every character outside printable ASCII written `\u{…}`, so a
/// refusal never prints a look-alike or an invisible character raw.
fn escaped(s: &str) -> String {
    s.chars().map(|c| if c == ' ' || c.is_ascii_graphic() { c.to_string() } else { c.escape_unicode().to_string() }).collect()
}

/// [`refuse_reserved`] for the `_ctx.client` of a call through the `mcp`
/// door, which becomes the `mcp:<client>…` label of every write it makes.
/// `cli` is allowed: it is what a forwarded `cauldron soup` write sends.
pub fn refuse_reserved_client(client: &str) -> Result<(), String> {
    if client == "cli" {
        return Ok(());
    }
    match reserved_taken(client) {
        None => Ok(()),
        Some(r) => Err(format!(
            "`_ctx.client` `{}` is refused: `{r}` is a name the provenance cauldron writes itself uses, and the \
             client is the `mcp:<client>` label of every write this call makes. Use the program's own name \
             (the stdio bridge sends `claude-code`). Nothing was written.",
            escaped(client.trim())
        )),
    }
}

/// Whether a stored initiator's `thread` is a label the caller declared: an
/// `agent` initiator whose `dispatch` is one the command line writes for a
/// `--agent` verb ([`LABELLED_DISPATCH`]), exactly or followed by a space.
pub fn declared_by_caller(initiator: &Value) -> bool {
    if initiator.get("class").and_then(Value::as_str) != Some("agent") {
        return false;
    }
    let Some(dispatch) = initiator.get("dispatch").and_then(Value::as_str) else {
        return false;
    };
    LABELLED_DISPATCH.iter().any(|d| dispatch == *d || dispatch.strip_prefix(d).is_some_and(|rest| rest.starts_with(' ')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_names_real_provenance_uses_are_refused_alone_or_leading() {
        for bad in [
            "ripple", "RIPPLE", " ripple ", "ripple:run-7", "ripple run 7", "ripple/7", "ripples", "owner", "owner:agent",
            "mcp", "mcp:claude-code:s1", "mcp.cli", "cli", "tty", "core_mechanical", "core-mechanical", "external",
        ] {
            let e = refuse_reserved(bad).expect_err(bad);
            assert!(e.contains("--agent") && e.contains("Nothing was written"), "{bad}: {e}");
        }
        for good in ["outside-agent", "my-script", "ripple-watcher", "bot [batch sha256:x, 2 records]", "mcpx", "owners", "curator"] {
            refuse_reserved(good).unwrap_or_else(|e| panic!("{good} refused: {e}"));
        }
    }

    /// Spellings that LOOK like a reserved name: invisible characters
    /// (zero-width space, joiners, the byte-order mark, the word joiner, soft
    /// hyphen, a variation selector, a tag character), controls, combining
    /// marks, compatibility forms (fullwidth, mathematical, ligature) and
    /// letters of another script that look like Latin ones (Cyrillic, Greek,
    /// Armenian), alone or mixed.
    #[test]
    fn look_alike_spellings_of_a_reserved_name_are_refused() {
        for bad in [
            "\u{200B}ripple", "ripple\u{200B}", "rip\u{200B}ple", "\u{FEFF}owner", "\u{2060}mcp", "o\u{200D}wner", "o\u{200C}wner",
            "ri\u{00AD}pple", "ripple\u{FE0F}", "\u{E0072}ripple", "\u{0007}owner", "own\u{0000}er", "r\u{0336}ipple",
            "r\u{0456}pple", "\u{043E}wner", "\u{043E}wn\u{0435}r", "\u{0433}\u{0456}\u{0440}\u{0440}l\u{0435}", "\u{0441}li", "m\u{0441}\u{0440}",
            "\u{03BF}wner", "\u{0585}wner", "ripp\u{04CF}e", "\u{FF52}\u{FF49}\u{FF50}\u{FF50}\u{FF4C}\u{FF45}", "\u{1D42B}ipple",
            "\u{0280}ipple", "t\u{0442}y", "\u{0435}xternal", "core_m\u{0435}chanical", "\u{0433}ipple",
            "rippl\u{00E9}:run-1", "\u{043E}wner:agent", "0wner", "ripp1e", "r\u{0131}pple",
        ] {
            let shown = bad.escape_unicode().to_string();
            let e = refuse_reserved(bad).expect_err(&shown);
            assert!(e.contains("--agent") && e.contains("Nothing was written"), "{shown}: {e}");
            assert!(e.is_ascii(), "the refusal quotes the label escaped, never raw: {e}");
        }
        // Other scripts' own words, and Latin words that are not reserved.
        for good in ["\u{043F}\u{0440}\u{0438}\u{0432}\u{0435}\u{0442}", "\u{65E5}\u{672C}\u{8A9E}", "caf\u{00E9}-bot", "ripple\u{0436}\u{0436}\u{0436}-fan", "na\u{00EF}ve"] {
            refuse_reserved(good).unwrap_or_else(|e| panic!("{} refused: {e}", good.escape_unicode()));
        }
    }

    /// The other side of the rule: a word with no Latin-script letter, in a
    /// label with no invisible character, is never refused, even when its
    /// letters fold to a reserved name (`мир` is Russian for "world"; `МСР`,
    /// `тту` and an all-Cyrillic `ripple` are allowed too: a program cannot
    /// tell such a word from a real one, so the change feed's
    /// `by_declared_by_caller` is what keeps them from passing for provenance).
    #[test]
    fn a_word_wholly_outside_the_latin_script_is_never_refused() {
        for good in [
            "\u{043C}\u{0438}\u{0440}", "\u{041C}\u{0438}\u{0440}", "\u{043C}\u{044D}\u{0440}", "\u{041C}\u{0421}\u{0420}", "\u{0422}\u{0422}\u{0423}",
            "\u{0442}\u{0442}\u{0443}", "\u{0433}\u{0456}\u{0440}\u{0440}\u{04CF}\u{0435}", "\u{043E}\u{051D}\u{043F}\u{0435}\u{0433}", "\u{03C4}\u{03C4}\u{03B3}",
            "\u{043C}\u{043E}\u{0440}", "\u{043C}\u{0438}\u{043B}", "\u{043A}\u{043E}\u{0442}", "\u{043C}\u{0438}\u{0440}\u{043D}\u{044B}\u{0439}",
            "\u{0432}\u{043B}\u{0430}\u{0434}\u{0435}\u{043B}\u{0435}\u{0446}", "\u{6240}\u{6709}\u{8005}", "\u{0442}\u{0443}\u{0440}", "\u{043A}\u{043B}\u{0438}",
            "\u{0435}\u{0445}\u{0442}\u{0435}\u{0440}\u{043D}\u{0430}\u{043B}", "\u{043C}\u{0438}\u{0440}:run-1", "\u{043C}\u{0438}\u{0440}\u{200B}",
        ] {
            refuse_reserved(good).unwrap_or_else(|e| panic!("{} refused: {e}", good.escape_unicode()));
        }
        // The same folded words, with one Latin letter in them or an
        // invisible character in the label: refused.
        for bad in [
            "\u{043C}c\u{0440}", "\u{041C}\u{0421}P", "\u{0422}T\u{0423}", "\u{0433}\u{0456}\u{0440}\u{0440}l\u{0435}", "\u{200B}\u{041C}\u{0421}\u{0420}",
            "\u{0442}\u{0442}\u{0443}\u{2060}", "\u{FEFF}\u{0433}\u{0456}\u{0440}\u{0440}\u{04CF}\u{0435}",
        ] {
            assert!(refuse_reserved(bad).is_err(), "{} passed", bad.escape_unicode());
        }
    }

    #[test]
    fn a_door_client_may_not_take_a_reserved_name_but_cli_is_the_forward() {
        for bad in ["owner", "ripple", "ripples", "mcp", "tty", "Owner"] {
            assert!(refuse_reserved_client(bad).is_err(), "{bad}");
        }
        for good in ["cli", "claude-code", "test", "my-agent"] {
            refuse_reserved_client(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
    }

    #[test]
    fn a_label_the_command_line_wrote_is_declared_whatever_release_wrote_it() {
        let cli = |thread: &str, dispatch: &str| json!({"class": "agent", "thread": thread, "dispatch": dispatch});
        // This release's and older releases' rows: the same dispatch text.
        assert!(declared_by_caller(&cli("ripple", "cauldron soup import a.json [batch sha256:ab, 2 records]")));
        assert!(declared_by_caller(&cli("outside-agent", "cauldron soup import records")));
        for verb in ["claim", "link", "unlink", "cite"] {
            assert!(declared_by_caller(&cli("bot", &format!("cauldron soup {verb}"))), "{verb}");
        }
        // Labels the writer set itself, never the caller.
        assert!(!declared_by_caller(&cli("mcp:claude-code:s1", "mcp soup_put")));
        assert!(!declared_by_caller(&cli("mcp:cli", "mcp soup_put")));
        assert!(!declared_by_caller(&cli("owner", "cauldron soup approve")));
        assert!(!declared_by_caller(&cli("cli", "cauldron soup dump")));
        assert!(!declared_by_caller(&cli("cli", "cauldron soup dump-remove")));
        // A verb that only starts like a labelled one.
        assert!(!declared_by_caller(&cli("x", "cauldron soup importer")));
        // Not an agent initiator at all.
        assert!(!declared_by_caller(&json!({"class": "ripple", "kind": "type_two", "run_id": "r", "step_id": "s", "scope": []})));
        assert!(!declared_by_caller(&json!("not an object")));
    }
}
