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
    let refresh = |s: &mut Screen, v: &mut Terminal| { let gens = v.row_generations().to_vec(); s.update(v, &patterns, &gens); };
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
        let gens = v.row_generations().to_vec();
        screen.update(v, &patterns, &gens);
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
        let gens = vt.row_generations().to_vec();
        screen.update(&mut vt, &patterns, &gens);
        assert!(!screen.row(0).is_empty());
    }
    assert!(!screen.pending);
}
