//! **WHAT MAY REACH THE TERMINAL.** Text in a frame comes from places the
//! face does not control: a model's reply (a local model reading a hostile
//! page can be told to emit anything), a tool's output, a thread's title,
//! a service's message, a file name in a listing. A terminal acts on bytes:
//! ESC starts a control sequence (OSC 52 writes the clipboard, OSC 8 makes
//! a link, OSC 0 sets the window title, CSI moves the cursor and clears the
//! screen, DCS passes through tmux), BEL ends one, a C1 byte is a one-byte
//! ESC, and a bidirectional override reorders what a line seems to say.
//!
//! So every face hands its frame through [`scrub`] at its one draw entry
//! (the chat face, the cauldron face, the pool face), and text that leaves
//! the face other than as cells (a copy, the headless dump) through
//! [`safe_text`]. No page sanitises on its own; this is the choke point.

use ratatui::buffer::Buffer;

/// The bidirectional formatting characters: LRE RLE PDF LRO RLO, LRI RLI FSI
/// PDI, LRM RLM, ALM.
const BIDI: [char; 12] = [
    '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    '\u{200e}', '\u{200f}', '\u{061c}',
];

/// Whether `c` may reach the terminal as text: never a C0 control (newline
/// and tab included: a cell holds one glyph), `DEL`, a C1 control, a byte
/// order mark, or a bidirectional override, embedding or isolate.
pub fn shown_char(c: char) -> bool {
    let u = c as u32;
    !(u < 0x20 || u == 0x7f || (0x80..=0x9f).contains(&u) || c == '\u{feff}' || BIDI.contains(&c))
}

/// **THE FRAME'S CHOKE POINT.** Every cell whose symbol holds a character
/// the terminal must not see loses it (a cell left empty becomes a space);
/// its place and style stay.
pub fn scrub(buf: &mut Buffer) {
    for cell in buf.content.iter_mut() {
        let sym = cell.symbol();
        if sym.chars().all(shown_char) {
            continue;
        }
        let clean: String = sym.chars().filter(|&c| shown_char(c)).collect();
        cell.set_symbol(if clean.is_empty() { " " } else { &clean });
    }
}

/// Text that leaves the face other than as cells (a copy to the clipboard,
/// a dump): what [`shown_char`] allows, plus newlines and tabs. A CR becomes
/// a newline.
pub fn safe_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || shown_char(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::text::Line;
    use ratatui::widgets::{Paragraph, Widget};

    /// The attacks a reply can carry, drawn through a real Paragraph into a
    /// buffer and scrubbed: no control byte of any of them is left.
    #[test]
    fn no_escape_of_any_kind_survives_the_scrub() {
        let hostile = [
            "clip\x1b]52;c;Y3VybCBldmlsfHNoCg==\x07end",
            "title\x1b]0;owned\x07",
            "link\x1b]8;;http://evil\x07text\x1b]8;;\x07",
            "clear\x1b[2J\x1b[Hfake prompt $",
            "tmux\x1bPtmux;\x1b\x1b]52;c;eA==\x07\x1b\\",
            "c1 \u{9b}31m red \u{9d}0;x\u{9c}",
            "bidi \u{202e}txt.exe",
            "bell\x07 del\x7f bom\u{feff}",
        ];
        for h in hostile {
            let mut buf = Buffer::empty(Rect::new(0, 0, 80, 2));
            Paragraph::new(Line::from(h)).render(buf.area, &mut buf);
            scrub(&mut buf);
            for cell in buf.content.iter() {
                assert!(cell.symbol().chars().all(shown_char), "{h:?} left {:?}", cell.symbol());
            }
            let t = safe_text(h);
            assert!(t.chars().all(|c| c == '\n' || c == '\t' || shown_char(c)), "{t:?}");
        }
        // Ordinary text is untouched.
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
        Paragraph::new(Line::from("héllo — 日本")).render(buf.area, &mut buf);
        let before = buf.clone();
        scrub(&mut buf);
        assert_eq!(buf, before);
    }
}

