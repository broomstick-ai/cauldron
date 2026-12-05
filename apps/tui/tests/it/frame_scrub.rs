//! **U1**: what a turn writes reaches the terminal only as text.


    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::Rect;
    use ratatui::text::Line;
    use ratatui::widgets::Paragraph;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What reaches a terminal for one line of `text`, with or without the scrub.
    fn bytes(text: &str, scrub: bool) -> Vec<u8> {
        let out = Shared::default();
        let mut t = Terminal::with_options(
            CrosstermBackend::new(out.clone()),
            TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, 80, 1)) },
        )
        .unwrap();
        t.draw(|f| {
            f.render_widget(Paragraph::new(Line::raw(text.to_string())), f.area());
            if scrub {
                tui_render::scrub::scrub(f.buffer_mut());
            }
        })
        .unwrap();
        drop(t);
        let b = out.0.lock().unwrap().clone();
        b
    }

    /// **REPRODUCED, THEN REFUSED**: a reply ending in an OSC 52 clipboard
    /// write reaches the terminal byte for byte through the real crossterm
    /// backend without the scrub, and not with it; the printable rest stays.
    #[test]
    fn an_osc52_in_a_reply_reaches_the_terminal_only_without_the_scrub() {
        let evil = "ok\u{1b}]52;c;Y3VybCBldmlsfHNo\u{7} \u{1b}]0;TITLE\u{7} \u{9b}31m";
        let hit = |b: &[u8], n: &[u8]| b.windows(n.len()).any(|w| w == n);
        let raw = bytes(evil, false);
        assert!(hit(&raw, b"\x1b]52;c;") || hit(&raw, b"\x07"), "the leak this guards against: {:?}", String::from_utf8_lossy(&raw));
        let clean = bytes(evil, true);
        assert!(!hit(&clean, b"\x1b]") && !hit(&clean, b"\x07") && !hit(&clean, b"\xc2\x9b"), "{:?}", String::from_utf8_lossy(&clean));
        assert!(hit(&clean, b"TITLE") && hit(&clean, b"Y3VybCBldmlsfHNo"), "printable text kept");
    }

