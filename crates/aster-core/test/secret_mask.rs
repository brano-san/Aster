use super::*;
use aster_vt::{Options, Size, Terminal};
use std::sync::Arc;

#[test]
fn token_families_require_their_prefix_and_minimum_length() {
    let (patterns, invalid) = Patterns::compile(&[]);
    assert!(invalid.is_empty());
    for (prefix, length) in [("AKIA",16), ("ASIA",16), ("ghp_",36), ("gho_",36), ("ghu_",36), ("ghs_",36), ("ghr_",36),
        ("github_pat_",60), ("glpat-",20), ("xoxa-",10), ("xoxb-",10), ("xoxp-",10), ("xoxr-",10), ("xoxs-",10),
        ("sk_live_",20), ("rk_test_",20), ("sk-",20), ("sk-ant-",20), ("AIza",35)] {
        let value = format!("{prefix}{}", "X".repeat(length));
        assert_eq!(patterns.redact_line(&value, &mut PemState::default()), "[redacted]", "{prefix}");
        let short = if prefix == "sk-ant-" { &value[..22] } else { &value[..value.len()-1] };
        assert!(patterns.spans(short, &mut PemState::default()).is_empty(), "{prefix}");
    }
    assert_eq!(patterns.redact_line("eyJabc.def.ghi eyJabc.def.", &mut PemState::default()), "[redacted] eyJabc.def.");
}

#[test]
fn assignments_keep_names_delimiters_and_quotes() {
    let (patterns, _) = Patterns::compile(&[]);
    let line = r#"url?token=sample&n=42 DB_PASSWORD="two words" secret='λ' passwordless=safe"#;
    assert_eq!(patterns.redact_line(line, &mut PemState::default()), r#"url?token=[redacted]&n=42 DB_PASSWORD="[redacted]" secret='[redacted]' passwordless=safe"#);
}

#[test]
fn pem_body_and_boundaries_are_redacted_across_lines() {
    let (patterns, _) = Patterns::compile(&[]);
    let mut pem = PemState::default();
    for line in ["-----BEGIN RSA PRIVATE KEY-----", "YWJjZA==", "-----END RSA PRIVATE KEY-----"] {
        assert_eq!(patterns.redact_line(line, &mut pem), "[redacted]");
    }
    for line in ["YWJjZA==", "-----BEGIN CERTIFICATE-----"] { assert_eq!(patterns.redact_line(line, &mut pem), line); }
}

#[test]
fn user_patterns_merge_overlaps_and_ignore_invalid_rules() {
    let (patterns, invalid) = Patterns::compile(&["foo.*bar".into(), "bar!".into(), "(".into(), "^".into()]);
    assert_eq!(invalid, [2]);
    assert_eq!(patterns.redact_line("a fooλbar! b", &mut PemState::default()), "a [redacted] b");
}

#[test]
fn soft_wrapped_tokens_map_to_wide_and_combining_cells() {
    let (patterns, _) = Patterns::compile(&[]);
    let mut vt = Terminal::new(Size::new(8, 4), Options::default(), Arc::new(|_| {}));
    vt.feed("界 token=界e\u{301}xyz".as_bytes());
    let line = vt.logical_line_at(1).unwrap();
    assert_eq!((line.first, line.last), (0, 1));
    let spans = patterns.spans(&line.text, &mut PemState::default());
    assert_eq!(&line.text[spans[0].clone()], "界e\u{301}xyz");
    let cells: Vec<_> = line.cells.iter().filter(|c| c.bytes.start < spans[0].end && spans[0].start < c.bytes.end).collect();
    assert_eq!((cells[0].row, cells[0].columns.clone()), (1, 1..3));
    assert_eq!(&line.text[cells[1].bytes.clone()], "e\u{301}");
}

#[test]
fn copy_redacts_selected_fragments_of_wrapped_tokens_in_plain_text_and_html() {
    let mut vt = Terminal::new(Size::new(8, 4), Options::default(), Arc::new(|_| {}));
    vt.feed(b"token=abcdefghij OK");
    vt.start_selection(aster_vt::SelectionType::Simple, vt.viewport_point(1, 3), aster_vt::Side::Left);
    vt.update_selection(vt.viewport_point(2, 2), aster_vt::Side::Right);
    let mask = Patterns::compile(&[]).0.selection(&vt);
    assert_eq!(mask.text(&vt).as_deref(), Some("[redacted] OK"));
    let html = crate::clipboard::selection_html(&vt, &aster_vt::Palette::LIGHT, &mask);
    assert!(html.contains("[redacted] OK"));
    assert!(!html.contains("fghij"));
    assert_eq!(SelectionMask::default().text(&vt).as_deref(), Some("fghij OK"));
}

#[test]
fn text_export_matches_across_archive_boundary_and_preserves_line_endings() {
    use std::io::Read;
    let archive = b"token=sample\r\n-----BEGIN PRIVATE KEY-----\r\nYWJ";
    let buffer = b"jZA==\n-----END PRIVATE KEY-----\nplain";
    let mut output = Vec::new();
    Patterns::compile(&[]).0.write_redacted(std::io::BufReader::new(archive.as_slice().chain(buffer.as_slice())), &mut output).unwrap();
    assert_eq!(output, b"token=[redacted]\r\n[redacted]\r\n[redacted]\n[redacted]\nplain");
}

#[test]
fn screen_updates_wrapped_neighbours_and_pem_state_after_scrolling() {
    let mut vt = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    let patterns = Patterns::compile(&[]).0;
    let mut screen = Screen::default();
    let refresh = |s: &mut Screen, v: &mut Terminal| { s.refresh(v, &patterns); };
    vt.feed(b"token=abcdefgh");
    refresh(&mut screen, &mut vt);
    assert_eq!(&*screen.row(0)[0].value, "abcdefgh");
    vt.feed(b"ij");
    refresh(&mut screen, &mut vt);
    assert_eq!(&*screen.row(0)[0].value, "abcdefghij");
    assert_eq!(screen.row(1)[0].columns, 0..4);
    vt.feed(b"\r\n-----BEGIN PRIVATE KEY-----\r\naaaa\r\nbbbb\r\ncccc\r\ndddd");
    refresh(&mut screen, &mut vt);
    assert_eq!(&*screen.row(0)[0].value, "aaaa");
    vt.feed(b"\r\n-----END PRIVATE KEY-----\r\nnormal");
    refresh(&mut screen, &mut vt);
    assert!(screen.row(3).is_empty());
}

#[test]
fn masked_recordings_preserve_binary_boundaries_and_verify_after_replay() {
    let mask = Patterns::compile(&[]).0;
    let mut raw = b"\xff TOKEN=sample\r\nok".to_vec();
    mask.mask_bytes(&mut raw);
    assert_eq!(raw, b"\xff TOKEN=******\r\nok");
    let mut vt = Terminal::new(Size::new(40, 4), Options::default(), Arc::new(|_| {}));
    assert!(vt.enable_fixture_recording());
    vt.feed(b"TOKEN=sa");
    vt.feed(b"mple\r\nnormal");
    let mut fixture = vt.capture_fixture().unwrap();
    fixture.mask_output(|data| mask.mask_bytes(data));
    for chunking in aster_vt::fixture::Chunking::ALL {
        let replay = fixture.verify_and_replay(chunking).unwrap();
        assert_eq!(replay.screen_text(), "TOKEN=******\nnormal");
    }
}

#[test]
fn masked_urls_hide_only_sensitive_query_values() {
    let mask = Patterns::compile(&[]).0;
    for key in ["token", "key", "secret", "Password", "sig", "signature", "access_token"] {
        let url = format!("https://example.test/?q=ok&{key}=sample%20data&visible=yes");
        assert_eq!(mask.redact(&url), format!("https://example.test/?q=ok&{key}=[redacted]&visible=yes"));
    }
}

#[test]
fn pem_checkpoints_bound_cold_frames_reflow_alt_and_copy() {
    let mut vt = Terminal::new(Size::new(40, 5), Options { scrollback: 20_000, ..Default::default() }, Arc::new(|_| {}));
    vt.feed("normal line with wrapping text\r\n".repeat(6100).as_bytes());
    vt.feed(b"-----BEGIN PRIVATE KEY-----\r\n");
    vt.feed("YWJjZA==\r\n".repeat(260).as_bytes());
    let patterns = Patterns::compile(&[]).0;
    let mut screen = Screen::default();
    let mut refresh = |v: &mut Terminal, limit: usize| {
        VISITS.set(0);
        screen.refresh(v, &patterns);
        assert!(VISITS.get() <= limit, "{} visits", VISITS.get());
        !screen.row(0).is_empty()
    };
    for _ in 0..3 { refresh(&mut vt, 2000); }
    assert!(refresh(&mut vt, 2000));
    vt.resize(Size::new(20, 6));
    assert!(refresh(&mut vt, 160));
    vt.feed(b"\x1b[?1049hplain");
    assert!(!refresh(&mut vt, 160));
    vt.feed(b"\x1b[?1049l");
    assert!(refresh(&mut vt, 160));
    vt.start_selection(aster_vt::SelectionType::Simple, vt.viewport_point(0, 0), aster_vt::Side::Left);
    vt.update_selection(vt.viewport_point(0, 5), aster_vt::Side::Right);
    VISITS.set(0);
    assert_eq!(patterns.selection(&vt).text(&vt).as_deref(), Some("[redacted]"));
    assert!(VISITS.get() < 160);
    VISITS.set(0);
    assert_eq!(patterns.fragment(&vt, 0, 1, "WJj"), "[redacted]");
    assert!(VISITS.get() < 160);
    vt.clear_history();
    refresh(&mut vt, 160);
}

#[test]
fn cold_screen_never_exposes_the_middle_of_a_private_key() {
    let mut vt = Terminal::new(Size::new(40, 5), Options { scrollback: 10_000, ..Default::default() }, Arc::new(|_| {}));
    vt.feed(b"-----BEGIN PRIVATE KEY-----\r\n");
    vt.feed("YWJjZA==\r\n".repeat(4500).as_bytes());
    let mut screen = Screen::default();
    let patterns = Patterns::compile(&[]).0;
    for _ in 0..4 {
        screen.refresh(&mut vt, &patterns);
        assert!(!screen.row(0).is_empty());
    }
    assert!(!screen.pending);
}

#[test]
fn preview_cache_discards_changed_text_epoch_and_scroll_coordinates() {
    use crate::search_previews::{Cache, CAPTURED};
    let mut vt = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    vt.feed(b"abcdefghijklmneedle");
    let mut regex = aster_vt::search::compile("needle", Default::default()).unwrap();
    let hits = vt.buffer_matches(&mut regex, 0, 3, 10, None);
    assert_eq!(hits.len(), 1);
    let mut cache = Cache::default();
    CAPTURED.set((0, 0));
    for (coords, expected) in [((0, 0), 1), ((0, 0), 1), ((0, 1), 2), ((1, 1), 3)] {
        assert_eq!(cache.capture(&vt, coords, &hits, || false).unwrap().len(), 1);
        assert_eq!(CAPTURED.get().0, expected);
    }
    vt.feed(b"more");
    assert!(cache.capture(&vt, (1, 1), &hits, || true).is_none());
    assert_eq!(cache.capture(&vt, (1, 1), &hits, || false).unwrap().len(), 1);
    assert_eq!(CAPTURED.get().0, 4);
}

#[test]
fn masked_search_visits_prefix_once_and_reuses_wrapped_lines() {
    let mask = Arc::new(Patterns::compile(&[]).0);
    for command in [false, true] {
        let mut vt = Terminal::new(Size::new(80, 102), Options { scrollback: 26_000, ..Default::default() }, Arc::new(|_| {}));
        let (query, count) = if command {
            vt.feed(format!("{}password={}", " ".repeat(76), "a".repeat(12_000)).as_bytes());
            ("aa", 160)
        } else {
            vt.feed(b"normal\r\n".repeat(24_898).as_slice());
            vt.feed("YWJjZA==\r\n".repeat(101).as_bytes());
            vt.feed(b"YWJjZA==");
            ("YWJj", 102)
        };
        let mut regex = aster_vt::search::compile(query, Default::default()).unwrap();
        let top = if command { -(vt.history() as i32) } else { 0 };
        let scope = command.then(|| (aster_vt::Point::new(aster_vt::Line(top), aster_vt::Column(0)), vt.viewport_point(101, 79)));
        let mut hits = vt.buffer_matches(&mut regex, top, 101, count, scope);
        assert_eq!(hits.len(), count);
        VISITS.set(0);
        let mut cache = crate::search_previews::Cache::default();
        let coords = vt.history_coordinates();
        let batch = cache.capture(&vt, coords, &hits, || false).unwrap();
        assert_eq!(batch.len(), if command { 1 } else { count });
        crate::search_previews::apply(batch, &mask, &mut hits, None, || false).unwrap();
        assert_eq!(VISITS.get(), if command { 1 } else { 2000 + count });
        assert!(cache.capture(&vt, coords, &hits, || true).is_none());
        for hit in hits {
            let preview = hit.preview.unwrap();
            if command {
                assert!(!preview.text.contains("aaaa"));
                assert!(preview.highlight.is_some());
            } else {
                assert_eq!(preview.text, "••••••••");
            }
        }
    }
}

#[test]
fn saved_line_mask_keeps_storage_and_matches_continuous_stream() {
    let mask = Patterns::compile(&["界".into()]).0;
    let lines: Vec<String> = ["", "界", "-----BEGIN PRIVATE KEY-----", "\x1b[31mAA==\x1b[0m", "-----END PRIVATE KEY-----", "ok", ""].into_iter().map(str::to_owned).collect();
    let pointer = lines[1].as_ptr();
    let mut expected = lines.join("\n").into_bytes();
    mask.mask_bytes(&mut expected);
    let actual = mask.mask_saved_lines(lines);
    assert_eq!(actual[1].as_ptr(), pointer);
    assert_eq!(actual.join("\n").as_bytes(), expected);
    assert!(mask.mask_saved_lines(Vec::new()).is_empty());
    assert_eq!(mask.mask_saved_lines(vec!["one\n界\n".into()]), ["one", "***", ""]);
}

#[test]
fn masked_tail_matches_full_redaction_for_blank_ends_and_multiline_secrets() {
    for patterns in [Patterns::compile(&[]).0, Patterns::compile(&[r"^\s+$".to_owned()]).0] {
        for text in ["", "\n", "a\r\nb\r\n", "a\n \n \n", "start\n-----BEGIN PRIVATE KEY-----\nYWJjZA==\n  \n", "x\nTOKEN=abc\nz   \n\n", "界\n\n\n🍀"] {
            let full = patterns.redact(text);
            for count in [0, 1, 2, 4, usize::MAX] {
                let mut lines: Vec<_> = full.trim_end().lines().rev().take(count).collect();
                lines.reverse();
                assert_eq!(patterns.redact_tail(text, count, PemState::default()), lines.join("\n"));
            }
        }
    }
}

#[test]
fn wrapped_screen_maps_only_the_window_and_refreshes_when_it_moves() {
    let mut vt = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    let patterns = Patterns::compile(&["界e\\p{M}+".to_owned()]).0;
    vt.feed(("界e\u{301}".repeat(4000) + " end").as_bytes());
    let mut screen = Screen::default();
    for scroll in [aster_vt::Scroll::Bottom, aster_vt::Scroll::Delta(40), aster_vt::Scroll::Top, aster_vt::Scroll::Bottom] {
        vt.scroll(scroll);
        let top = -(vt.display_offset() as i32);
        let full = vt.logical_line_at(top).unwrap();
        let mut capture = Capture { next: top, ..Capture::default() };
        while !capture.collect(&mut vt, top..top + 4, true) {}
        let visible = &capture.visible[0];
        assert_eq!(visible.text, full.text);
        assert!(visible.cells.len() <= 48);
        let expected = full.cells.iter().filter(|c| (top..top + 4).contains(&c.row));
        let coords = |c: &aster_vt::buffer_text::LogicalCell| (c.row, c.bytes.clone(), c.columns.clone());
        assert!(visible.cells.iter().map(coords).eq(expected.map(coords)));
        screen.refresh(&mut vt, &patterns);
        assert!(screen.lines.values().all(|line| line.cells.len() <= 4));
        assert!(!screen.row(0).is_empty());
    }
}

#[test]
fn archive_masks_dense_and_overlapping_rules_with_bounded_writes() {
    #[derive(Default)]
    struct Sink { bytes: usize, peak: usize }
    impl std::io::Write for Sink {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.peak = self.peak.max(data.len());
            self.bytes += data.len();
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut peaks = Vec::new();
    for (input, rules, hits) in [("x".repeat(262144), vec!["x".into()], 262144), ("xyx".repeat(65536), vec!["xy".into(), "yx".into()], 65536)] {
        let patterns = Patterns::compile(&rules).0;
        let mut output = Sink::default();
        patterns.write_redacted(input.as_bytes(), &mut output).unwrap();
        assert_eq!(output.bytes, hits * "[redacted]".len());
        peaks.push(output.peak);
    }
    assert!(peaks.iter().all(|&peak| peak <= 8192), "writes {peaks:?}");
}

#[test]
fn archive_mask_merge_keeps_adjacent_ranges_and_multiline_state() {
    let patterns = Patterns::compile(&["xy".into(), "yx".into(), "é".into(), "^ ".into(), "^".into()]).0;
    let input = "xyxéé?token=sample\r\n-----BEGIN PRIVATE KEY-----\r\n  xyx\r\n-----END PRIVATE KEY-----\npassword=\"abc\" end";
    let mut out = Vec::new();
    patterns.write_redacted(input.as_bytes(), &mut out).unwrap();
    let mut state = PemState::default();
    let expected = input.split('\n').map(|s| {
        let body = s.trim_end_matches('\r');
        patterns.redact_line(body, &mut state) + &s[body.len()..]
    }).collect::<Vec<_>>().join("\n");
    assert_eq!(String::from_utf8(out).unwrap(), expected);
}

#[test]
fn dense_mask_keeps_only_intersecting_spans_across_scroll_and_reflow() {
    let patterns = Patterns::compile(&["x".into()]).0;
    let mut vt = Terminal::new(Size::new(80, 4), Options::default(), Arc::new(|_| {}));
    vt.feed(&vec![b'x'; 80000]);
    let mut screen = Screen::default();
    for scroll in [aster_vt::Scroll::Bottom, aster_vt::Scroll::Top, aster_vt::Scroll::Bottom] {
        vt.scroll(scroll);
        screen.refresh(&mut vt, &patterns);
        let spans = &screen.lines.values().next().unwrap().spans;
        assert_eq!(spans.len() * size_of::<Range<usize>>(), 5120);
        assert_eq!(screen.row(0).len(), 80);
        assert_eq!(screen.row(3).len(), 80);
    }
    vt.resize(Size::new(40, 4));
    screen.refresh(&mut vt, &patterns);
    assert_eq!(screen.row(0).len(), 40);
    assert!(screen.lines.values().all(|l| l.spans.len() <= 160));
}

#[test]
fn reverse_preview_rows_mask_every_wrapped_fragment_in_order() {
    let patterns = Patterns::compile(&["x+".into()]).0;
    let mut vt = Terminal::new(Size::new(40, 4), Options::default(), Arc::new(|_| {}));
    vt.feed(&[b'x'; 120]);
    let coordinates = vt.history_coordinates();
    let mut regex = aster_vt::search::compile("x", Default::default()).unwrap();
    let mut hits = vt.buffer_matches(&mut regex, 0, 2, 20, None);
    hits.reverse();
    let batch = crate::search_previews::Cache::default().capture(&vt, coordinates, &hits, || false).unwrap();
    crate::search_previews::apply(batch, &Arc::new(patterns), &mut hits, None, || false).unwrap();
    assert_eq!(hits.len(), 3);
    for hit in hits { assert_eq!(hit.preview.unwrap().text, "•".repeat(40)); }
}

#[test]
fn copy_runs_span_multiple_pages_and_split_adjacent_matches() {
    let mut vt = Terminal::new(Size::new(100, 8), Options::default(), Arc::new(|_| {}));
    vt.feed(format!("{}yz", "x".repeat(24000)).as_bytes());
    vt.select_all();
    let patterns = Patterns::compile(&["x+".into(), "y".into()]).0;
    let mask = patterns.selection(&vt);
    assert_eq!(mask.0.iter().map(|r| r.start..r.end).collect::<Vec<_>>(), [0..24000,24000..24001]);
    assert_eq!(mask.text(&vt).unwrap(), "[redacted][redacted]z");
    let html = crate::clipboard::selection_html(&vt, &aster_vt::Palette::LIGHT, &mask);
    assert!(html.contains("[redacted][redacted]z"));
    vt.clear_selection();
    assert!(patterns.selection(&vt).0.is_empty());
}

#[test]
fn shared_screen_value_survives_refresh_and_releases_with_last_reference() {
    let mut vt = Terminal::new(Size::new(8, 4), Options::default(), Arc::new(|_| {}));
    let patterns = Patterns::compile(&["x+".into()]).0;
    let mut screen = Screen::default();
    vt.feed(&[b'x'; 30]);
    screen.refresh(&mut vt, &patterns);
    let value = screen.row(0)[0].value.clone();
    assert!(Arc::ptr_eq(&value.text, &screen.row(3)[0].value.text));
    assert_eq!(std::mem::size_of::<Range<usize>>(), 2 * std::mem::size_of::<usize>());
    let ptr = screen.generations.as_ptr();
    screen.refresh(&mut vt, &patterns);
    assert_eq!(ptr, screen.generations.as_ptr());
    vt.feed(b"\x1b[2J\x1b[Hplain");
    screen.refresh(&mut vt, &patterns);
    assert!(screen.row(0).is_empty());
    assert_eq!(Arc::strong_count(&value.text), 1);
    assert_eq!(&*value, "x".repeat(30));
}

#[test]
fn stream_ranges_preserve_adjacent_edges_across_escapes_and_invalid_utf8() {
    let patterns = Patterns::compile(&["x".into(), "αβ".into(), "z".into()]).0;
    let input = "x\x1b[0mxxα\x1b[2mβ\x1b[0mz";
    let parts: Vec<_> = patterns.stream_spans(input, &mut PemState::default()).into_iter().map(|r| &input[r]).collect();
    assert_eq!(parts, ["x","x","x","α\x1b[2mβ","z"]);
    let mut bytes = *b"xxax\xffzzbxx\xe2\x82xx";
    patterns.mask_bytes(&mut bytes);
    assert_eq!(&bytes, b"**a*\xff**b**\xe2\x82**");
    let patterns = Patterns::compile(&["x�x".into()]).0;
    let mut invalid = *b"ax\xe2\x82xb";
    patterns.mask_bytes(&mut invalid);
    assert_eq!(&invalid, b"a****b");
}

#[test]
fn dense_mask_bytes_coalesces_only_the_final_write() {
    let patterns = Patterns::compile(&["x".into()]).0;
    let text = "x".repeat(65536);
    assert_eq!(patterns.stream_spans(&text, &mut PemState::default()).len(), text.len());
    let merged = patterns.write_ranges(&text, &mut PemState::default());
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0], 0..text.len());
    let mut bytes = text.into_bytes();
    patterns.mask_bytes(&mut bytes);
    assert!(bytes.iter().all(|&b| b == b'*'));
}

#[test]
fn prepared_chain_start_follows_output_resize_scroll_and_alternate_screen() {
    let mut vt = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    let mut screen = Screen::default();
    let check = |vt: &mut Terminal, screen: &mut Screen| {
        let start = vt.logical_start(-(vt.display_offset() as i32));
        assert_eq!(screen.prepare(vt).0, start);
        assert_eq!(screen.prepare(vt).0, start);
    };
    vt.feed(&[b'x'; 8000]);
    check(&mut vt, &mut screen);
    vt.scroll(aster_vt::Scroll::Delta(24));
    check(&mut vt, &mut screen);
    vt.resize(Size::new(17, 7));
    check(&mut vt, &mut screen);
    vt.feed(b"\x1b[?1049hother");
    check(&mut vt, &mut screen);
    vt.feed(b"\x1b[?1049l\r\nnext");
    check(&mut vt, &mut screen);
}

#[test]
fn selection_mask_keeps_offsets_after_private_run_crosses_page() {
    let patterns = Patterns::compile(&[]).0;
    for pages in [1, 2] {
        let row = pages * 128;
        let mut vt = Terminal::new(Size::new(64, row + 2), Options::default(), Arc::new(|_| {}));
        vt.feed(&vec![b'x'; row * 64 - 1]);
        vt.protect_input(b"AB");
        let _ = vt.feed_session_output(format!("AB\r\n\x1b]133;A\x07\x1b[{};2H token=ABCD", row + 1).as_bytes());
        assert!(vt.logical_line_at(0).unwrap().text.ends_with("<secret> token=ABCD"));
        vt.select_all();
        for suffix in [false, true] {
            if suffix {
                vt.start_selection(aster_vt::SelectionType::Simple, vt.viewport_point(row, 8), aster_vt::Side::Left);
                vt.update_selection(vt.viewport_point(row, 11), aster_vt::Side::Right);
            }
            let mask = patterns.selection(&vt);
            let text = mask.text(&vt).unwrap();
            let html = crate::clipboard::selection_html(&vt, &aster_vt::Palette::LIGHT, &mask);
            assert!(!text.contains("ABCD") && !html.contains("ABCD"));
            assert!(text.contains("[redacted]") && html.contains("[redacted]"));
            if suffix { assert_eq!(text, "[redacted]"); }
        }
    }
}

#[test]
fn prepared_chain_forgets_evicted_start_without_output() {
    let mut vt = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    let mut screen = Screen::default();
    vt.feed(&[b'x'; 8000]);
    assert!(screen.prepare(&mut vt).0 < 0);
    vt.set_options(Options { scrollback: 0, ..Default::default() });
    assert_eq!(screen.prepare(&mut vt).0, 0);
}

#[test]
fn dense_replacements_reject_overflow_without_partial_copy() {
    let mut vt = Terminal::new(Size::new(64, 129), Options::default(), Arc::new(|_| {}));
    vt.feed(&[b'x'; 8200]);
    vt.select_all();
    for (pattern, size) in [("x", 82000), ("x+", 10)] {
        let mask = Patterns::compile(&[pattern.into()]).0.selection(&vt);
        assert!(mask.0.len() <= 2);
        assert_eq!(mask.bounded_text(&vt, size - 1), Err(()));
        assert_eq!(mask.bounded_text(&vt, size).unwrap().unwrap().len(), size);
    }
}

impl Screen {
    fn prepare(&mut self, vt: &mut Terminal) -> (i32, PemState) {
        self.capture(vt, false);
        (self.capture.first.unwrap(), self.capture.pem)
    }

    fn refresh(&mut self, vt: &mut Terminal, patterns: &Patterns) {
        if self.capture(vt, true) { self.resolve(patterns); }
    }
}

#[test]
fn growing_chain_is_bounded_hidden_and_revalidated() {
    let patterns = Patterns::compile(&["x+".into()]).0;
    let mut vt = Terminal::new(Size::new(80, 5), Options { scrollback: 30_000, ..Default::default() }, Arc::new(|_| {}));
    vt.feed(&vec![b'x'; 25_000 * 80]);
    let mut screen = Screen::default();
    for _ in 0..120 {
        vt.feed(b"x");
        screen.refresh(&mut vt, &patterns);
        assert!(screen.pending);
        assert_eq!(screen.row(0)[0].columns, 0..80);
        assert!(screen.capture.rows * 80 <= SCREEN_CELLS);
    }
    for _ in 0..60 {
        screen.refresh(&mut vt, &patterns);
        assert!(screen.capture.rows * 80 <= SCREEN_CELLS);
        if !screen.pending { break; }
    }
    assert!(!screen.pending);
    assert_eq!(screen.row(0)[0].value.len(), 25_000 * 80 + 120);
    vt.feed(b"z");
    screen.validate(&mut vt);
    assert!(screen.pending);
    assert!(screen.row(0)[0].value.is_empty());
    vt.feed(b"\x1b[?1049hplain");
    screen.refresh(&mut vt, &patterns);
    assert!(!screen.pending);
    assert!(screen.row(0).is_empty());
}

#[test]
fn streamed_log_merges_escape_hits_and_preserves_neighbors() {
    let patterns = Patterns::compile(&["xy".into(), "x".into(), "z".into()]).0;
    for (line, expected) in [("", vec![]), ("xz", vec![0..1, 1..2]), ("x\x1b[0myz", vec![0..6, 6..7])] {
        let mut seen = Vec::new();
        patterns.visit_stream_spans(line, &mut PemState::default(), |range| seen.push(range));
        assert_eq!(seen, expected);
        assert_eq!(seen, patterns.stream_spans(line, &mut PemState::default()));
    }
}

#[test]
fn saved_metadata_cleaner_runs_unlocked_and_rejects_changed_prefix() {
    let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 8), Options::default(), Arc::new(|_| {}))));
    terminal.lock().feed(b"previous\r\n\x1b]133;A\x07$ \x1b]133;B\x07print\r\n\x1b]133;C\x07result\r\n\x1b]133;D;0\x07");
    let calls = std::cell::Cell::new(0);
    let (lines, state) = saved_with_prefix(&terminal, 3, |label| {
        let mut vt = terminal.try_lock_unfair().unwrap();
        vt.feed(b"later");
        calls.set(calls.get() + 1);
        std::borrow::Cow::Borrowed(label)
    });
    assert!(calls.get() > 0);
    assert_eq!(lines.len(), 3);
    assert!(state == PemState::unknown());
    assert!(!lines.join("").contains("later"));
}

#[path = "../../aster-vt/test/random.rs"]
mod random;

fn masked_cells(screen: &Screen, vt: &Terminal) -> Vec<String> {
    let size = vt.size();
    (0..size.rows).map(|line| {
        let mut row = vec!['.'; size.cols];
        for hit in screen.row(line) { for col in hit.columns.clone() { row[col] = '#'; } }
        row.into_iter().collect()
    }).collect()
}

fn logical_lines(vt: &Terminal) -> Vec<String> {
    let (mut row, last) = vt.buffer_lines();
    let mut lines = Vec::new();
    while row <= last {
        let mut text = String::new();
        row = vt.read_logical_text(row, &mut text);
        lines.push(text);
    }
    lines
}

fn full_pass(vt: &Terminal, patterns: &Patterns) -> Vec<String> {
    let size = vt.size();
    let top = -(vt.display_offset() as i32);
    let mut rows = vec![vec!['.'; size.cols]; size.rows];
    let (mut row, last) = vt.buffer_lines();
    let mut pem = PemState::default();
    while row <= last {
        let line = vt.logical_line_at(row).unwrap();
        for span in patterns.spans(&line.text, &mut pem) {
            for cell in line.cells.iter().filter(|c| c.bytes.start < span.end && span.start < c.bytes.end) {
                if let Some(target) = usize::try_from(cell.row - top).ok().and_then(|r| rows.get_mut(r)) { for col in cell.columns.clone() { target[col] = '#'; } }
            }
        }
        row = line.last + 1;
    }
    rows.into_iter().map(|r| r.into_iter().collect()).collect()
}

fn secret_output(random: &mut random::Random, size: Size) -> String {
    let words = ["-----BEGIN PRIVATE KEY-----\r\n", "-----BEGIN PRIVATE KEY-----\r\n", "-----END PRIVATE KEY-----\r\n", "YWJj\r\n", "YWJjZA==\r\n", "YWJjYWJjYWJjYWJjYWJjYWJj\r\n", "MIIEvQIBADANBgkqhkiG9w0B\r\n", "MIIEvQIBADANBgkqhkiG9w0B\r\n", "AQEFAASCBKcwggSjAgEAAoIB\r\n", "-----END CERTIFICATE-----\r\n", "token=abcdef", "token=界b", "token=", "xoxb-abcdefghijk ", "plain text", " ", "\r\n", "\r\n", "-----BEGIN ", "PRIVATE KEY-----", "a", "e\u{301}"];
    let controls = ["\x1b[2J", "\x1b[J", "\x1b[K", "\x1b[1K", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049l", "\x1bM", "\x1b[L", "\x1b[M", "\x1b[S", "\x1b[T", "\x1b[P", "\x1b[@", "\x1b[r", "\x1b[3J", "\x1b[2;4r", "\r", "\x08", "\x1b[?2026h", "\x1b[?2026l"];
    match random.below(10) {
        0..=6 => (0..1 + random.below(4)).map(|_| *random.pick(&words)).collect(),
        7 => format!("\x1b[{};{}H", 1 + random.below(size.rows), 1 + random.below(size.cols)),
        _ => (*random.pick(&controls)).into(),
    }
}

#[test]
fn random_screens_hide_the_same_cells_as_a_full_pass() {
    let patterns = Patterns::compile(&[]).0;
    random::rounds(300, |random| {
        let size = |random: &mut random::Random| Size::new(6 + random.below(40), 1 + random.below(8));
        let scrollback = *random.pick(&[0, 3, 5000, 5000]);
        let mut whole = scrollback == 5000;
        let mut vt = Terminal::new(size(random), Options { scrollback, ..Options::default() }, Arc::new(|_| {}));
        let mut screen = Screen::default();
        let mut log = Vec::new();
        for _ in 0..40 {
            let note = match random.below(12) {
                0 => { let s = size(random); vt.resize(s); format!("{s:?}") }
                1 | 2 => { let d = random.below(9) as i32 - 3; vt.scroll(aster_vt::Scroll::Delta(d)); format!("scroll {d}") }
                3 if random.below(4) == 0 => { vt.finish_sync(); "finish".into() }
                _ => { let text = secret_output(random, vt.size()); whole &= text != "\x1b[3J"; vt.feed(text.as_bytes()); format!("{text:?}") }
            };
            log.push(note);
            if random.below(3) == 0 { continue; }
            screen.refresh(&mut vt, &patterns);
            log.push("frame".into());
            for _ in 0..50 { if !screen.pending { break; } screen.refresh(&mut vt, &patterns); }
            assert!(!screen.pending);
            let shown = masked_cells(&screen, &vt);
            let mut fresh = Screen::default();
            fresh.refresh(&mut vt, &patterns);
            assert_eq!(shown, masked_cells(&fresh, &vt), "fresh after {log:#?}\n{}", vt.debug_dump());
            let start = PemState::opening(logical_lines(&vt));
            if whole && start == PemState::default() { assert_eq!(shown, full_pass(&vt, &patterns), "full after {log:#?}\n{}", vt.debug_dump()); }
        }
    });
}

fn key_screen(scrollback: usize) -> (Terminal, Patterns, Screen) {
    let mut vt = Terminal::new(Size::new(40, 6), Options { scrollback, ..Options::default() }, Arc::new(|_| {}));
    let patterns = Patterns::compile(&[]).0;
    let mut screen = Screen::default();
    vt.feed(b"$ cat key\r\n-----BEGIN PRIVATE KEY-----\r\n");
    for i in 0..12 { vt.feed(format!("MIIEvQIBADANBgkqhkiG9w0BAQ{i:02}\r\n").as_bytes()); }
    screen.refresh(&mut vt, &patterns);
    (vt, patterns, screen)
}

#[test]
fn a_key_on_the_screen_stays_hidden_after_the_history_is_cleared() {
    let mut lost = false;
    for clear in [None, Some(&b"\x1b[3J"[..])] {
        let (mut vt, patterns, mut screen) = key_screen(5000);
        let before = masked_cells(&screen, &vt);
        assert!(before[0].starts_with("####"), "{before:?}");
        match clear { Some(bytes) => vt.feed(bytes), None => vt.clear_history() }
        screen.refresh(&mut vt, &patterns);
        lost |= !masked_cells(&screen, &vt)[0].starts_with("####");
    }
    assert!(!lost);
}

#[test]
fn a_key_stays_hidden_after_its_first_line_leaves_the_history() {
    let mut lost = false;
    for scrollback in [0, 4] {
        let (mut vt, patterns, mut screen) = key_screen(scrollback);
        vt.scroll(aster_vt::Scroll::Top);
        screen.refresh(&mut vt, &patterns);
        lost |= !masked_cells(&screen, &vt)[0].starts_with("####");
    }
    assert!(!lost);
}

fn key_line(index: usize, width: usize) -> String {
    format!("{index:03}MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKjMzEfYyjiWA4R4ybRR7K0").chars().take(width).collect()
}

fn hidden_rows(cols: usize, rows: usize, scrollback: usize, output: &str) -> Vec<(String, bool)> {
    let mut vt = Terminal::new(Size::new(cols, rows), Options { scrollback, ..Options::default() }, Arc::new(|_| {}));
    let patterns = Patterns::compile(&[]).0;
    vt.feed(output.as_bytes());
    vt.scroll(aster_vt::Scroll::Top);
    let mut screen = Screen::default();
    screen.refresh(&mut vt, &patterns);
    assert!(!screen.pending);
    vt.screen_text().lines().zip(masked_cells(&screen, &vt)).filter(|(text, _)| !text.trim().is_empty()).map(|(text, cells)| (text.trim_end().to_owned(), cells.contains('#'))).collect()
}

#[test]
fn a_key_without_its_first_line_is_hidden_up_to_the_first_other_line() {
    for (cols, width) in [(80, 64), (40, 64), (80, 70), (30, 70)] {
        let body: String = (0..20).map(|i| key_line(i, width) + "\r\n").collect();
        for (lead, tail) in [("", ""), ("", "Kc8=\r\n-----END PRIVATE KEY-----\r\n"), ("Proc-Type: 4,ENCRYPTED\r\nDEK-Info: AES-128-CBC,00\r\n\r\n", ""), ("KEY-----\r\n", "")] {
            let shown = hidden_rows(cols, 100, 0, &format!("{lead}{body}{tail}$ ls\r\nREADME\r\nsrc\r\n"));
            let prompt = shown.iter().position(|(text, _)| text == "$ ls").unwrap();
            let first = shown.iter().position(|(text, _)| text.starts_with("000MII")).unwrap();
            assert!(shown[first..prompt].iter().all(|(_, hidden)| *hidden), "{shown:#?}");
            assert!(shown[..first].iter().chain(&shown[prompt..]).all(|(_, hidden)| !hidden), "{shown:#?}");
        }
    }
    let short = hidden_rows(80, 8, 0, "YWJjZA==\r\nYWJj\r\n-----END PRIVATE KEY-----\r\nREADME\r\n");
    assert_eq!(short.iter().map(|(_, hidden)| *hidden).collect::<Vec<_>>(), [true, true, true, false]);
}

#[test]
fn output_whose_first_lines_left_the_history_stays_readable() {
    let dump = |width: usize| (0..700).map(|i| key_line(i, width) + "\r\n").collect::<String>();
    let hashes: String = (0..700).map(|i| format!("{i:03}9f86d081884c7d659a2feaa0c55ad015a3bf4\r\n")).collect();
    let words: String = (0..700).map(|i| format!("{}{i}\r\n", ["README", "src", "Module", "Components/Button"][i % 4])).collect();
    let prose = "one ordinary line\r\nREADME\r\n".repeat(350);
    for output in [dump(76), dump(64), hashes, words, prose] {
        for scrollback in [300, 400] {
            assert!(hidden_rows(80, 24, scrollback, &output).iter().all(|(_, hidden)| !hidden), "{:?}", &output[..80]);
        }
    }
}

#[test]
fn copies_and_tails_hide_a_key_without_its_first_line() {
    let (mut vt, patterns, _) = key_screen(4);
    assert_eq!(patterns.fragment(&vt, 0, 0, "MIIEvQ"), "[redacted]");
    vt.select_all();
    assert!(!patterns.selection(&vt).text(&vt).unwrap().contains("MIIEvQ"));
    let terminal = Arc::new(aster_vt::FairMutex::new(vt));
    for count in [2, usize::MAX] { assert!(!patterns.terminal_tail(&terminal, count).contains("MIIEvQ")); }
}

#[test]
fn the_whole_text_and_an_archive_hide_a_key_without_its_first_line() {
    let patterns = Patterns::compile(&[]).0;
    let body: String = (0..20).map(|i| key_line(i, 64) + "\r\n").collect();
    let text = format!("{body}-----END PRIVATE KEY-----\r\ntoken=sample\r\nplain\r\n");
    let mut exported = Vec::new();
    patterns.write_redacted(text.as_bytes(), &mut exported).unwrap();
    let hidden = "[redacted]\r\n".repeat(21) + "token=[redacted]\r\nplain\r\n";
    assert_eq!(String::from_utf8(exported).unwrap(), hidden);
    assert_eq!(patterns.redact_buffer(&text.replace("\r\n", "\n")), hidden.replace("\r\n", "\n"));
}

#[test]
fn a_long_archive_is_exported_whole() {
    let text: String = (0..3000).map(|i| format!("{i} строка вывода\n")).collect();
    let mut exported = Vec::new();
    Patterns::compile(&[]).0.write_redacted(text.as_bytes(), &mut exported).unwrap();
    assert!(exported == text.as_bytes());
}

fn in_terminal(size: Size, output: &str) -> crate::app::Shared {
    let mut vt = Terminal::new(size, Options { scrollback: 20000, ..Options::default() }, Arc::new(|_| {}));
    vt.feed(output.as_bytes());
    Arc::new(aster_vt::FairMutex::new(vt))
}

fn every_text(patterns: &Patterns, text: &str) -> Vec<(&'static str, String)> {
    let raw = |text: String| {
        let mut bytes = text.into_bytes();
        patterns.mask_bytes(&mut bytes);
        String::from_utf8(bytes).unwrap()
    };
    let mut exported = Vec::new();
    patterns.write_redacted(text.as_bytes(), &mut exported).unwrap();
    let lines: Vec<String> = text.split_terminator('\n').map(str::to_owned).collect();
    let main = in_terminal(Size::new(80, 24), &text.replace('\n', "\r\n"));
    let alternate = in_terminal(Size::new(80, 24), &format!("\x1b[?1049h{}", text.replace('\n', "\r\n")));
    vec![
        ("export", String::from_utf8(exported).unwrap()),
        ("text", patterns.redact_buffer(text)),
        ("tail", patterns.terminal_tail(&main, usize::MAX)),
        ("raw", raw(text.replace('\n', "\r\n"))),
        ("styled raw", raw(text.lines().map(|line| format!("\x1b[1m{line}\x1b[0m\r\n")).collect())),
        ("saved", patterns.saved_tail(&main, 5000).join("\n")),
        ("saved again", patterns.mask_saved_lines(lines).join("\n")),
        ("saved from the alternate screen", patterns.saved_tail(&alternate, 5000).join("\n")),
    ]
}

#[test]
fn every_text_hides_a_key_without_its_first_line() {
    let patterns = Patterns::compile(&[]).0;
    let body: String = (0..10).map(|i| key_line(i, 64) + "\n").collect();
    let shown: Vec<_> = every_text(&patterns, &format!("{body}-----END PRIVATE KEY-----\nREADME\n")).into_iter()
        .filter(|(_, text)| text.contains("MIIEvQ") || !text.contains("README")).collect();
    assert!(shown.is_empty(), "{shown:#?}");
}

#[test]
fn every_text_keeps_long_output_of_any_width() {
    let patterns = Patterns::compile(&[]).0;
    let mut hidden = Vec::new();
    for width in [64, 76, 127, 128, 130, 200, 1000, 4000] {
        let text: String = (0..(80 * 1024 / width).max(300)).map(|i| key_line(i, 80).repeat(50)[..width].to_owned() + "\n").collect();
        hidden.extend(every_text(&patterns, &text).into_iter().filter(|(name, text)| !name.contains("alternate") && (text.contains("redacted") || text.contains("***"))).map(|(name, _)| (width, name)));
    }
    assert!(hidden.is_empty(), "{hidden:?}");
}

#[test]
fn every_text_keeps_the_end_of_a_certificate() {
    let patterns = Patterns::compile(&[]).0;
    let body: String = (0..10).map(|i| key_line(i, 64) + "\n").collect();
    let mut hidden = Vec::new();
    for label in ["CERTIFICATE", "PUBLIC KEY", "CERTIFICATE REQUEST"] {
        let text = format!("{body}Kc8=\n-----END {label}-----\n$ ls\n");
        hidden.extend(every_text(&patterns, &text).into_iter().filter(|(_, text)| text.matches("MIIEvQ").count() != 10 || !text.contains("Kc8=")).map(|(name, _)| (label, name)));
        if hidden_rows(80, 24, 100, &text.replace('\n', "\r\n")).iter().any(|(_, hidden)| *hidden) { hidden.push((label, "screen")); }
    }
    assert!(hidden.is_empty(), "{hidden:?}");
    let keys = format!("{body}-----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\n{body}-----END PRIVATE KEY-----\n");
    assert!(every_text(&patterns, &keys).iter().all(|(_, text)| text.matches("MIIEvQ").count() == 10));
}

#[test]
fn a_key_drawn_in_a_narrow_column_is_hidden() {
    let column = |lines: &[String]| lines.iter().enumerate().map(|(i, line)| format!("\x1b[{};41H{line}", i + 1)).collect::<String>();
    let split = |text: &str| [text[..40].to_owned(), text[40..].to_owned()];
    let key: Vec<String> = (0..10).flat_map(|i| split(&key_line(i, 64))).collect();
    let shown = hidden_rows(80, 20, 0, &column(&key));
    assert_eq!(shown.len(), 20);
    assert!(shown.iter().all(|(_, hidden)| *hidden), "{shown:#?}");
    let records: Vec<String> = (0..10).flat_map(|i| [key_line(i, 28), "passed".into()]).collect();
    let names: Vec<String> = (0..20).map(|i| format!("ConvertFromBase64StringTest{}", "a".repeat(i % 3))).collect();
    for ordinary in [records, names] { assert!(hidden_rows(80, 20, 0, &column(&ordinary)).iter().all(|(_, hidden)| !hidden), "{ordinary:#?}"); }
}

#[test]
fn a_terminal_state_hides_a_key_whose_first_line_is_not_in_it() {
    let patterns = Patterns::compile(&[]).0;
    let body: String = (0..300).map(|i| key_line(i, 64) + "\r\n").collect();
    for output in [format!("$ cat key\r\n-----BEGIN PRIVATE KEY-----\r\n{body}"), body[66 * 290..].to_owned(), format!("{}{}-----END PRIVATE KEY-----\r\n", "\r\n".repeat(30), &body[66 * 280..])] {
        let terminal = in_terminal(Size::new(80, 6), &output);
        assert!(terminal.lock().debug_dump().contains("MIIEvQ"));
        let text = patterns.terminal_dump(&terminal);
        assert!(!text.contains("MIIEvQ"), "{text}");
    }
    let long: String = (0..2500).map(|i| key_line(i, 64) + "\r\n").collect();
    for ordinary in ["one\r\ntwo words\r\n".repeat(20), long, format!("{}-----END CERTIFICATE-----\r\n", &body[66 * 280..])] {
        let terminal = in_terminal(Size::new(80, 6), &ordinary);
        assert_eq!(patterns.terminal_dump(&terminal), terminal.lock().debug_dump());
    }
}

fn key_shown(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word.len() > 16)
}

#[test]
fn a_terminal_state_hides_a_key_whose_first_line_is_wrapped() {
    let patterns = Patterns::compile(&[]).0;
    let body: String = (0..10).map(|i| key_line(i, 64) + "\r\n").collect();
    let mut shown = Vec::new();
    for label in ["PRIVATE KEY", "OPENSSH PRIVATE KEY", "ENCRYPTED PRIVATE KEY"] { for cols in 20..=40 {
        let output = format!("$ cat key\r\n-----BEGIN {label}-----\r\n{body}-----END {label}-----\r\n$ token=example-value-in-a-row\r\nREADME\r\n");
        for rows in [60, 5] {
            let text = patterns.terminal_dump(&in_terminal(Size::new(cols, rows), &output));
            if key_shown(&text) || text.contains("example") || !text.contains("$ cat key") || !text.contains("README") { shown.push((label, cols, rows)); }
        }
    } }
    assert!(shown.is_empty(), "{shown:?}");
}

#[test]
fn a_terminal_state_masks_the_history_and_the_scrolled_screen_apart() {
    let patterns = Patterns::compile(&[]).0;
    let key = format!("-----BEGIN PRIVATE KEY-----\r\n{}", (0..10).map(|i| key_line(i, 64) + "\r\n").collect::<String>());
    let names = "README\r\nsrc\r\nMakefile\r\n";
    let terminal = in_terminal(Size::new(80, 6), &format!("{names}\r\n\r\n\r\n{key}"));
    terminal.lock().scroll(aster_vt::Scroll::Top);
    let text = patterns.terminal_dump(&terminal);
    assert!(text.ends_with("Screen:\nREADME\nsrc\nMakefile"), "{text}");
    assert!(!key_shown(&text), "{text}");
    let printed = in_terminal(Size::new(80, 6), &format!("{key}Screen:\r\n{}", &key[29..]));
    let text = patterns.terminal_dump(&printed);
    assert!(!key_shown(&text), "{text}");
}

#[test]
fn a_state_under_the_lock_reads_a_bounded_part_of_long_lines() {
    let patterns = Patterns::compile(&[]).0;
    let long = in_terminal(Size::new(100, 6), &"word ".repeat(300_000));
    let text = patterns.terminal_dump(&long);
    assert!(!text.contains("word") && text.contains("[redacted]"));
    let lines = in_terminal(Size::new(100, 6), &("word ".repeat(1000) + "\r\n").repeat(300));
    CELLS.set(0);
    let (mut pem, begun) = PemState::at_cursor(&lines.lock());
    assert!(CELLS.get() <= 3 * SCAN_CELLS, "{}", CELLS.get());
    assert_eq!((pem.observe("README"), begun.as_str()), (None, ""));
    CELLS.set(0);
    let text = patterns.terminal_dump(&lines);
    assert!(CELLS.get() <= 6 * SCAN_CELLS && text.contains("word"), "{}", CELLS.get());
}

#[test]
fn a_key_drawn_in_a_column_narrower_than_its_last_line_is_hidden() {
    let mut shown = Vec::new();
    for label in ["PRIVATE KEY", "OPENSSH PRIVATE KEY", "ENCRYPTED PRIVATE KEY"] { for width in 24..=29 {
        let pieces = |line: String| line.as_bytes().chunks(width).map(|piece| String::from_utf8(piece.to_vec()).unwrap()).collect::<Vec<_>>();
        let text = key_line(0, 64);
        let body: Vec<String> = (0..5).flat_map(|i| pieces(text[i * 7..].to_owned() + &text[..i * 7])).collect();
        let lines = [body.clone(), pieces(format!("-----END {label}-----"))].concat();
        let drawn: String = lines.iter().enumerate().map(|(i, line)| format!("\x1b[{};41H{line}", i + 1)).collect();
        if hidden_rows(80, 30, 0, &drawn)[..body.len()].iter().any(|(_, hidden)| !hidden) { shown.push((label, width)); }
    } }
    assert!(shown.is_empty(), "{shown:?}");
}

#[test]
fn raw_output_cut_inside_a_control_sequence_hides_a_key() {
    let patterns = Patterns::compile(&[]).0;
    for style in ["\x1b[1m", "\x1b[38;5;1m"] {
        let body: String = (0..10).map(|i| format!("{style}{}\x1b[0m\r\n", key_line(i, 64))).collect();
        let text = format!("{body}{style}-----END PRIVATE KEY-----\x1b[0m\r\nREADME\r\n");
        let mut shown = Vec::new();
        for cut in 0..90 {
            let mut bytes = text.as_bytes()[cut..].to_vec();
            patterns.mask_bytes(&mut bytes);
            let masked = String::from_utf8(bytes).unwrap();
            if key_shown(&masked) || !masked.contains("README") { shown.push(cut); }
            let lines: Vec<&str> = text[cut..text.find("009MII").unwrap()].split('\n').collect();
            if PemState::after(&lines[..lines.len() - 1]).observe("README").is_none() { shown.push(1000 + cut); }
        }
        assert!(shown.is_empty(), "{style:?} {shown:?}");
    }
    for text in ["[token=example]\nnext\n", "[1;token=example\n", "1;2 token=example\n"] {
        let mut bytes = text.as_bytes().to_vec();
        patterns.mask_bytes(&mut bytes);
        assert!(!String::from_utf8(bytes).unwrap().contains("example"), "{text}");
    }
}
