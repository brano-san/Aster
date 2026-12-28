use super::*;
use std::sync::Mutex;

#[path = "grid.rs"]
pub mod grid;

fn term(cols: usize, rows: usize) -> (Terminal, Arc<Mutex<Vec<VtEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink_events = events.clone();
    let sink: Sink = Arc::new(move |e| sink_events.lock().unwrap().push(e));
    (Terminal::new(Size::new(cols, rows), Options::default(), sink), events)
}

#[test]
fn user_vars_span_chunks_and_limit_decoded_bytes_and_new_names() {
    let (mut t, _) = term(20, 4);
    let send = |t: &mut Terminal, name: &str, value: &str| {
        let payload = format!("\x1b]1337;SetUserVar={name}={value}\x1b\\");
        for chunk in payload.as_bytes().chunks(97) { t.feed(chunk); }
    };
    let max = "YWFh".repeat(1365) + "YQ==";
    send(&mut t, "full", &max);
    assert_eq!(t.user_vars()["full"], "a".repeat(4096));
    let generation = t.context_generation();
    send(&mut t, "full", &max);
    send(&mut t, "large", &"YWFh".repeat(1366));
    send(&mut t, "invalid", "!!!");
    assert_eq!(t.context_generation(), generation);
    for i in 1..=64 { send(&mut t, &format!("v{i}"), "YQ=="); }
    assert_eq!(t.user_vars().len(), 64);
    assert!(!t.user_vars().contains_key("v64"));
    send(&mut t, "full", "Yg==");
    assert_eq!(t.user_vars()["full"], "b");
}

#[test]
fn piped_output_is_fed_whole_and_preserves_the_producer_tail() {
    use std::io::{Read, Write};
    const CHUNK: usize = 64 * 1024;
    const COUNT: usize = 32;
    let (mut read, mut write) = std::io::pipe().unwrap();
    let producer = std::thread::spawn(move || {
        let mut block = vec![b'x'; CHUNK];
        for line in block.as_chunks_mut::<128>().0 { line[126..].copy_from_slice(b"\r\n"); }
        for _ in 0..COUNT - 1 { write.write_all(&block).unwrap(); }
        let tail = b"\r\nproducer completed\r\n";
        block[CHUNK - tail.len()..].copy_from_slice(tail);
        write.write_all(&block).unwrap();
    });
    let (mut terminal, _) = term(200, 60);
    let mut block = vec![0; CHUNK];
    for _ in 0..COUNT {
        read.read_exact(&mut block).unwrap();
        terminal.feed(&block);
    }
    producer.join().unwrap();
    assert_eq!(read.read(&mut block).unwrap(), 0);
    assert!(terminal.buffer_text().trim_end().ends_with("producer completed"));
}

#[test]
fn keyboard_flags_can_be_pushed_modified_queried_and_popped() {
    let (mut t, received) = term(20, 2);
    t.feed(b"\x1b[>1u\x1b[=10;2u\x1b[?u");
    assert!(t.mode().contains(TermMode::REPORT_ALL_KEYS_AS_ESC | TermMode::REPORT_EVENT_TYPES | TermMode::DISAMBIGUATE_ESC_CODES));
    assert!(received.lock().unwrap().iter().any(|e| matches!(e, VtEvent::Write(b) if b == b"\x1b[?11u")));
    t.feed(b"\x1b[?1049h\x1b[>4u\x1b[?1049l");
    assert!(t.mode().contains(TermMode::REPORT_ALL_KEYS_AS_ESC));
    for _ in 0..50 { t.feed(b"\x1b[>2u"); }
    t.feed(b"\x1b[<32u");
    assert!(!t.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL));
}

#[test]
fn generated_cube_uses_scheme_primaries_and_keeps_the_first_sixteen_colors() {
    let base = Palette::DARK;
    let generated = base.with_extended_colors(false);
    for i in 0..16 {
        assert_eq!(generated.indexed(i), base.indexed(i));
    }
    for (index, ansi) in [(21, 4), (46, 2), (51, 6), (196, 1), (201, 5), (226, 3)] {
        assert_eq!(generated.indexed(index), base.ansi[ansi]);
    }
    assert_ne!(generated.indexed(102), base.indexed(102));
    assert_eq!(base.indexed(16), Rgb { r: 0, g: 0, b: 0 });
}

#[test]
fn generated_ramp_runs_between_scheme_colors_and_reverses_for_light_harmony() {
    let light = Palette::LIGHT;
    let normal = light.with_extended_colors(false);
    let inverted = light.with_extended_colors(true);
    assert!(normal.indexed(232).r > normal.indexed(255).r);
    assert_eq!(normal.indexed(232), inverted.indexed(255));
    assert_eq!(normal.indexed(255), inverted.indexed(232));
    assert_ne!(normal.indexed(196), inverted.indexed(196));
    assert_eq!(Palette::DARK.with_extended_colors(false), Palette::DARK.with_extended_colors(true));
}

#[test]
fn prints_text_and_wraps_lines() {
    let (mut t, _) = term(5, 3);
    t.feed(b"hello world");
    assert_eq!(t.screen_text(), "hello\n worl\nd");
}

#[test]
fn command_marks_use_the_cursor_at_each_osc_and_survive_partial_sequences() {
    let (mut terminal, events) = term(20, 2);
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07printf test\r\n\x1b]13");
    terminal.feed(b"3;C\x1b");
    terminal.feed(b"\\first\r\nsecond\r\n\x1b]133;D;7\x07\x1b]133;A\x07$ ");
    assert_eq!(terminal.latest_command_output().as_deref(), Some("first\nsecond\n"));
    assert!(events.lock().unwrap().iter().any(|event| matches!(event, VtEvent::CommandFinished { code: Some(7), .. })));
    assert!(terminal.jump_prompt(true));
    assert_eq!(terminal.screen_text(), "$ printf test\nfirst");
    assert!(terminal.jump_prompt(false));
    assert_eq!(terminal.screen_text(), "second\n$");
}

#[test]
fn command_output_keeps_character_boundaries_after_reflow() {
    let (mut terminal, _) = term(12, 3);
    terminal.feed("prefix \x1b]133;C\x07wide界 characters\x1b]133;D;0\x07 suffix".as_bytes());
    for cols in [12, 7, 20, 5] {
        terminal.resize(Size::new(cols, 3));
        assert_eq!(terminal.latest_command_output().as_deref(), Some("wide界 characters"));
    }
}

#[test]
fn evicted_output_is_unavailable_at_the_scrollback_limit() {
    let mut terminal = Terminal::new(Size::new(20, 2), Options { scrollback: 2, ..Options::default() }, Arc::new(|_| {}));
    terminal.feed(b"\x1b]133;A\x07$ prompt\r\n\x1b]133;C\x07old output\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    assert_eq!(terminal.latest_command_output().as_deref(), Some("old output\n"));
    terminal.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n");
    assert!(terminal.latest_command_output().is_none());
    assert!(!terminal.jump_prompt(true));
}

#[test]
fn prompt_click_offsets_count_wide_wrapped_and_hard_lines() {
    let (mut t, _) = term(8, 6);
    t.feed("\x1b]133;A\x07$ \x1b]133;B\x07ab界cdxy".as_bytes());
    let pos = |row, col| Point::new(Line(row), Column(col));
    assert_eq!(t.input_cursor_delta(pos(0, 0), Side::Left), None);
    assert_eq!(t.input_cursor_delta(pos(0, 4), Side::Left), Some(-5));
    assert_eq!(t.input_cursor_delta(pos(0, 5), Side::Right), Some(-4));
    assert_eq!(t.input_cursor_delta(pos(1, 0), Side::Left), Some(-2));
    t.feed(b"\r\n$ next");
    t.feed(b"\x1b[1A\r");
    assert_eq!(t.input_cursor_delta(pos(2, 6), Side::Left), Some(7));
    assert_eq!(t.input_cursor_delta(pos(2, 7), Side::Left), Some(7));
    t.feed(b"\x1b[?1000h");
    assert_eq!(t.input_cursor_delta(pos(2, 1), Side::Left), None);
    t.feed(b"\x1b[?1000l\x1b[?1049h");
    assert_eq!(t.input_cursor_delta(pos(0, 3), Side::Left), None);
    t.feed(b"\x1b[?1049l\x1b]133;C\x07");
    assert_eq!(t.input_cursor_delta(pos(2, 1), Side::Left), None);
    t.feed(b"\x1b]133;D;0\x07\x1b]133;B\x07more");
    assert_eq!(t.input_cursor_delta(pos(1, 0), Side::Left), None);
}

#[test]
fn command_menu_after_cursor_returns_above_previous_end() {
    let (mut t, _) = term(20, 8);
    t.feed(b"\x1b[5;1H\x1b]133;A\x07$ \x1b]133;B\x07old\r\n\x1b]133;C\x07one\r\n\x1b]133;D;0\x07");
    t.feed(b"\x1b[2;1H\x1b]133;A\x07$ \x1b]133;B\x07new\r\n\x1b]133;C\x07two\r\n");
    for finish in [b"".as_slice(), b"\x1b]133;D;0\x07"] {
        t.feed(finish);
        assert_eq!(t.command_block_at(Point::new(Line(1), Column(0))), Some(2));
        assert_eq!(t.command_block_at(Point::new(Line(4), Column(0))), Some(1));
        assert_eq!(t.command_block_at(Point::new(Line(0), Column(0))), None);
        assert_eq!(t.command_block_output(2).as_deref(), Some("two\n"));
    }
}

#[test]
fn command_blocks_map_visible_rows_sticky_edges_and_new_output() {
    let (mut t, _) = term(24, 6);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07check\r\n\x1b]133;C\x071\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ ");
    t.scroll(Scroll::Top);
    let blocks = t.visible_command_blocks();
    assert_eq!(blocks[0].rows, 0..6);
    assert_eq!(blocks[0].status, Some(2));
    assert!(blocks[0].sticky.is_none());
    t.scroll(Scroll::Delta(-1));
    assert_eq!(t.visible_command_blocks()[0].sticky.as_ref().unwrap().command, "check");
    assert_eq!(t.failed_command_rows(), [1]);
    assert!(!t.has_new_output());
    t.feed(b"more");
    assert!(t.has_new_output());
    t.scroll(Scroll::Bottom);
    assert!(!t.has_new_output());
    assert!(t.visible_command_blocks()[0].sticky.is_none());
}

#[test]
fn sticky_command_hides_in_short_panes_and_for_long_input() {
    for (rows, length, sticky) in [(5, 3, false), (6, 3, true), (6, 25, false)] {
        let (mut t, _) = term(10, rows);
        let bytes = format!("\x1b]133;A\x07$ \x1b]133;B\x07{}\r\n\x1b]133;C\x07{}", "x".repeat(length), "a\r\n".repeat(20));
        t.feed(bytes.as_bytes());
        t.scroll(Scroll::Delta(3));
        assert_eq!(t.visible_command_blocks()[0].sticky.is_some(), sticky);
    }
}

#[test]
fn overlong_hex_colors_leave_valid_neighbors_and_following_text_intact() {
    let (mut t, _) = term(20, 3);
    let invalid = format!("#{}", "0".repeat(54));
    let commands = format!("\x1b]\x014;1;{invalid};2;#123456789abc\x07\x1b]10;#112233;\x02{invalid}\x1b\\ok");
    for chunk in commands.as_bytes().chunks(3) { t.feed(chunk); }
    assert_eq!(t.colors()[1], None);
    assert_eq!(t.colors()[2], Some(Rgb { r: 0x12, g: 0x56, b: 0x9a }));
    assert_eq!(t.colors()[NamedColor::Foreground], Some(Rgb { r: 0x11, g: 0x22, b: 0x33 }));
    assert_eq!(t.colors()[NamedColor::Background], None);
    assert!(t.screen_text().starts_with("ok"));
}

#[test]
fn color_queries_use_the_active_scheme_and_overrides_in_wire_order() {
    let (mut term, events) = term(20, 3);
    term.set_palette(Palette::LIGHT);
    term.feed(b"\x1b]10;?\x07\x1b]11;?\x1b\\\x1b]4;1;#123456\x07\x1b]4;1;?\x07\x1b]12;#123456\x07\x1b]12;?\x07\x1b]104;1\x07\x1b]4;1;?\x07");
    let replies: Vec<_> = events.lock().unwrap().iter().filter_map(|e| if let VtEvent::Write(b) = e { Some(b.clone()) } else { None }).collect();
    assert_eq!(replies, [b"\x1b]10;rgb:4d4d/4d4d/4c4c\x07".as_slice(), b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\", b"\x1b]4;1;rgb:1212/3434/5656\x07", b"\x1b]12;rgb:1212/3434/5656\x07", b"\x1b]4;1;rgb:c8c8/2828/2929\x07"]);
}

#[test]
fn scheme_queries_subscription_reset_and_replay_are_stream_safe() {
    let (mut term, events) = term(20, 3);
    for byte in b"\x1b[?996n\x1b[?2031h" { term.feed(&[*byte]); }
    term.set_palette(Palette::LIGHT);
    term.set_palette(Palette::LIGHT);
    term.feed(b"\x1b[?1049h\x1b[?1049l");
    term.set_palette(Palette::DARK);
    term.feed(b"\x1b[?2031l");
    term.set_palette(Palette::LIGHT);
    term.feed_replay(b"\x1b[?996n\x1b]10;?\x07");
    term.feed(b"\x1b[?2031h\x1bc");
    term.set_palette(Palette::DARK);
    let replies: Vec<_> = events.lock().unwrap().iter().filter_map(|e| if let VtEvent::Write(b) = e { Some(b.clone()) } else { None }).collect();
    assert_eq!(replies, [b"\x1b[?997;1n", b"\x1b[?997;2n", b"\x1b[?997;1n"]);
}

#[test]
fn program_status_follows_explicit_marks_progress_and_prompt() {
    let (mut term, events) = term(20, 3);
    for (record, expected) in [
        ("9;4;3", Some(ProgramState::Working)), ("9;4;0", None),
        ("777;aster-status;working", Some(ProgramState::Working)),
        ("777;aster-status;waiting;Review; now", Some(ProgramState::Waiting)),
        ("777;aster-status;error", Some(ProgramState::Error)),
        ("777;aster-status;done", Some(ProgramState::Done)), ("133;A", None),
        ("777;aster-status;working", Some(ProgramState::Working)), ("777;aster-status;idle", None),
    ] {
        term.feed(format!("\x1b]{record}\x07").as_bytes());
        assert_eq!(term.program_state(), expected);
    }
    let events = events.lock().unwrap();
    assert_eq!(events.iter().filter(|e| matches!(e, VtEvent::ProgramWaiting(_))).count(), 1);
    assert!(events.contains(&VtEvent::ProgramWaiting("Review; now".into())));
}

#[test]
fn program_notifications_observe_chunk_boundaries_size_limit_and_replay() {
    let (mut terminal, events) = term(20, 3);
    let message = format!("\x1b]9;{}\x07", "🙂".repeat(1026));
    for chunk in message.as_bytes().chunks(31) { terminal.feed(chunk); }
    let expected = format!("{}…", "🙂".repeat(1023));
    assert!(matches!(&events.lock().unwrap()[..], [VtEvent::Notify { body, .. }] if body == &expected));
    events.lock().unwrap().clear();
    terminal.feed_saved_output(message.as_bytes());
    let mut replay = terminal.blank_for_replay(Size::new(20, 3));
    replay.feed_replay(message.as_bytes());
    assert!(events.lock().unwrap().is_empty());
}

#[test]
fn replay_restores_marks_and_suppresses_command_notifications() {
    let (mut terminal, events) = term(12, 3);
    let mut replay = terminal.blank_for_replay(Size::new(20, 3));
    replay.feed_replay(b"\x1b]133;A\x07$ echo text\r\n\x1b]133;C\x07text\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    terminal.replace_with_replay(replay);
    assert_eq!(terminal.latest_command_output().as_deref(), Some("text\n"));
    assert!(events.lock().unwrap().is_empty());
}

#[test]
fn saved_plain_text_restores_output_ranges_at_a_different_width() {
    let (mut terminal, _) = term(20, 3);
    terminal.feed("old line\r\n\x1b]133;A\x07$ echo\r\n\x1b]133;C\x07one long word with 界\r\n\x1b]133;D;9\x07\x1b]133;A\x07$ ".as_bytes());
    let saved = terminal.saved_tail(3).join("\r\n");
    let (mut restored, events) = term(8, 3);
    restored.feed_saved_output(saved.as_bytes());
    assert_eq!(restored.latest_command_output().as_deref(), Some("one long word with 界\n"));
    assert!(restored.jump_prompt(true));
    assert!(!restored.shell_integrated());
    assert!(events.lock().unwrap().is_empty());
}

#[test]
fn alternate_screen_output_and_resize_leave_primary_marks_and_text_intact() {
    let (mut terminal, _) = term(12, 3);
    terminal.feed(b"\x1b]133;A\x07$ command\r\n\x1b]133;C\x07command output\x1b]133;D;0\x07\x1b[?1049h\x1b[Heditor\x1b]133;A\x07");
    terminal.resize(Size::new(8, 3));
    assert_eq!(terminal.screen_text(), "editor");
    assert!(terminal.latest_command_output().is_none());
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.latest_command_output().as_deref(), Some("command output"));
}

#[test]
fn reducing_history_on_the_alternate_screen_prunes_primary_marks() {
    let (mut terminal, _) = term(20, 2);
    terminal.feed(b"\x1b]133;A\x07$ cmd\r\n\x1b]133;C\x07old output\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \r\nnew\r\nlatest");
    assert!(terminal.latest_command_output().is_some());
    terminal.feed(b"\x1b[?1049h");
    terminal.set_options(Options { scrollback: 0, ..Options::default() });
    terminal.resize(Size::new(10, 3));
    terminal.feed(b"\x1b[?1049l");
    assert!(terminal.latest_command_output().is_none());
    assert!(!terminal.jump_prompt(true));
}

#[test]
fn marks_inside_a_synchronized_update_use_the_painted_grid() {
    let (mut terminal, events) = term(20, 3);
    terminal.feed(b"\x1b[?2026h\x1b]133;A\x07$ command\r\n\x1b]133;C\x07result\r\n\x1b]133;D;7\x07");
    assert!(events.lock().unwrap().is_empty());
    assert!(terminal.latest_command_output().is_none());
    terminal.feed(b"\x1b[?2026l");
    assert_eq!(terminal.latest_command_output().as_deref(), Some("result\n"));
    assert!(events.lock().unwrap().iter().any(|event| matches!(event, VtEvent::CommandFinished { code: Some(7), .. })));
}

#[test]
fn command_history_keeps_status_labels_and_empty_output() {
    let (mut terminal, _) = term(20, 3);
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo first\r\n\x1b]133;C\x07first\r\n\x1b]133;D;7\x07\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    let commands = terminal.command_history();
    assert_eq!(commands.len(), 2);
    assert_eq!((&*commands[0].command, &*commands[0].preview, commands[0].status), ("true", "", Some(0)));
    assert_eq!((&*commands[1].command, &*commands[1].preview, commands[1].status), ("echo first", "first", Some(7)));
    assert_eq!(terminal.command_output(commands[0].id).as_deref(), Some(""));
    assert_eq!(terminal.command_output(commands[1].id).as_deref(), Some("first\n"));
    assert!(terminal.latest_command_output().is_none());
    assert!(terminal.reveal_command(commands[1].id));
    assert!(terminal.screen_text().starts_with("first\n"));
}

#[test]
fn command_start_is_emitted_once_for_live_output() {
    let (mut terminal, events) = term(20, 3);
    terminal.feed_replay(b"\x1b]133;C\x07saved\x1b]133;D;0\x07");
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07");
    let started = terminal.output_seq();
    terminal.feed(b"\x1b]133;C\x07result\x1b]133;D;7\x07");
    assert_eq!(*events.lock().unwrap(), [
        VtEvent::CommandStarted { output_seq: started },
        VtEvent::CommandFinished { code: Some(7), output_seq: terminal.output_seq() },
    ]);
}

#[test]
fn saved_commands_keep_identity_when_the_input_line_is_cut_off() {
    let (mut terminal, _) = term(28, 3);
    terminal.feed(b"\x1b]133;C\x07obsolete\r\n\x1b]133;D\x07\x1b]133;A\x07$ \x1b]133;B\x07echo hello\r\n\x1b]133;C\x07hello\r\n\x1b]133;D;9\x07\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    let expected = terminal.command_history().into_iter().take(2).collect::<Vec<_>>();
    let saved = terminal.saved_tail(3).join("\r\n");
    let (mut restored, events) = term(7, 3);
    restored.feed_saved_output(saved.as_bytes());
    assert_eq!(restored.command_history(), expected);
    assert_eq!(restored.command_output(expected[1].id).as_deref(), Some("hello\n"));
    assert_eq!(restored.command_output(expected[0].id).as_deref(), Some(""));
    assert!(events.lock().unwrap().is_empty());
}

#[test]
fn command_filter_context_crosses_chunks_and_stops_at_command_boundaries() {
    use crate::buffer_text::OutputFilter;
    let (mut terminal, _) = term(30, 12);
    terminal.feed(b"\x1b]133;B\x07secret \x1b]133;C\x07zero\r\none\r\ntwo\r\nmatch\r\nfour\r\nfive\r\nsix\x1b]133;D;0\x07 private");
    let scope = terminal.command_bounds(1).unwrap();
    let mut regex = crate::search::compile("match", Default::default()).unwrap();
    let mut find = |invert, context, rows| terminal.filtered_command_matches(&mut regex, rows, 100, scope, OutputFilter { invert, context })
        .into_iter().map(|m| m.preview.unwrap().text).collect::<Vec<_>>();
    assert_eq!(find(true, 0, 0..=6), ["zero", "one", "two", "four", "five", "six"]);
    assert_eq!(find(false, 2, 0..=2), ["one", "two"]);
    assert_eq!(find(false, 5, 0..=6), ["zero", "one", "two", "match", "four", "five", "six"]);
}

#[test]
fn command_start_folder_and_timing_survive_a_saved_buffer() {
    let (mut original, _) = term(30, 4);
    original.feed(b"\x1b]7;file:///first\x07\x1b]133;B\x07echo test\r\n\x1b]133;C\x07ok\r\n\x1b]7;file:///second\x07\x1b]133;D;0\x07");
    let meta = original.command_timing(1).unwrap().clone();
    assert_eq!(meta.cwd.as_deref(), Some("/first"));
    assert!(meta.started > 0);
    let (mut restored, _) = term(30, 4);
    restored.feed_saved_output(original.saved_tail(4).join("\r\n").as_bytes());
    assert_eq!(restored.command_timing(1), Some(&meta));
}

#[test]
fn historical_command_ids_survive_reflow_alt_screen_and_the_next_shell() {
    let (mut terminal, _) = term(12, 3);
    terminal.feed("\x1b]133;A\x07$ \x1b]133;B\x07first\r\n\x1b]133;C\x07wide界 output\x1b]133;D;0\x07\r\n\x1b]133;A\x07$ \x1b]133;B\x07second\r\n\x1b]133;C\x07another\r\n\x1b]133;D;3\x07".as_bytes());
    let expected = terminal.command_history();
    assert_eq!(expected.len(), 2);
    terminal.feed(b"\x1b[?1049h\x1b]133;C\x07editor\x1b]133;D;0\x07");
    terminal.resize(Size::new(5, 4));
    terminal.feed(b"\x1b[?1049l");
    let mut next = terminal.next_session(Options::default(), Arc::new(|_| {}), None);
    assert_eq!(next.command_history(), expected);
    assert_eq!(next.command_output(expected[1].id).as_deref(), Some("wide界 output"));
    next.feed(b"\x1b]133;C\x07next\x1b]133;D;0\x07");
    assert!(next.command_history()[0].id > expected[0].id);
}

#[test]
fn a_pruned_output_cannot_reveal_newer_rows() {
    let mut terminal = Terminal::new(Size::new(20, 2), Options { scrollback: 2, ..Options::default() }, Arc::new(|_| {}));
    terminal.feed(b"\x1b]133;C\x07old output\r\n\x1b]133;D;0\x07");
    let old = terminal.command_history()[0].id;
    terminal.feed(b"one\r\ntwo\r\nthree\r\n\x1b]133;C\x07new\x1b]133;D;0\x07");
    assert_eq!(terminal.command_history().len(), 1);
    assert!(terminal.command_output(old).is_none());
    assert!(!terminal.reveal_command(old));
}

#[test]
fn the_next_shell_prunes_command_history_to_its_smaller_scrollback() {
    let (mut terminal, _) = term(20, 2);
    terminal.feed(b"\x1b]133;C\x07old output\r\n\x1b]133;D;0\x07one\r\ntwo");
    assert_eq!(terminal.command_history().len(), 1);
    let next = terminal.next_session(Options { scrollback: 0, ..Options::default() }, Arc::new(|_| {}), None);
    assert!(next.command_history().is_empty());
}

#[test]
fn commands_in_large_scrollback_are_still_selectable_after_hundreds_of_runs() {
    let (mut terminal, _) = term(24, 3);
    for i in 0..300 {
        terminal.feed(format!("\x1b]133;C\x07output {i}\r\n\x1b]133;D;0\x07").as_bytes());
    }
    let commands = terminal.command_history();
    assert_eq!(commands.len(), 300);
    let oldest = commands.last().unwrap();
    assert_eq!(terminal.command_output(oldest.id).as_deref(), Some("output 0\n"));
    assert!(terminal.reveal_command(oldest.id));
}

#[test]
fn repeated_marks_at_the_same_cursor_position_have_a_small_retention_limit() {
    let (mut terminal, _) = term(24, 3);
    for _ in 0..300 {
        terminal.feed(b"\x1b]133;C\x07\x1b]133;D;0\x07");
    }
    let commands = terminal.command_history();
    assert!(commands.len() <= 64);
    assert_eq!(terminal.command_output(commands[0].id).as_deref(), Some(""));
}

#[test]
fn replay_replaces_the_grid_without_emitting_historical_side_effects() {
    let (mut terminal, events) = term(40, 5);
    terminal.feed(b"stale saved text");
    let mut replay = terminal.blank_for_replay(Size::new(20, 5));
    replay.feed_replay(b"\x1b]2;Shell\x07\x1b[?1049hnew output\x07\x1b[6n\x1b]52;c;dGV4dA==\x07");
    terminal.replace_with_replay(replay);
    assert!(terminal.mode().contains(TermMode::ALT_SCREEN));
    assert_eq!(terminal.screen_text(), "new output");
    assert_eq!(*events.lock().unwrap(), [VtEvent::Title("Shell".into())]);
    terminal.feed(b"\x07\x1b[6n");
    let events = events.lock().unwrap();
    assert!(events.contains(&VtEvent::Bell));
    assert!(events.iter().any(|event| matches!(event, VtEvent::Write(_))));
}

#[test]
fn debug_dump_reports_cursor_modes_viewport_and_last_200_history_rows() {
    let (mut t, _) = term(12, 2);
    for i in 0..205 {
        t.feed(format!("row{i:03}\r\n").as_bytes());
    }
    t.feed(b"end\x1b[?1h");
    t.scroll(Scroll::Delta(2));
    let dump = t.debug_dump();
    assert!(dump.starts_with("Grid: 12x2\nCursor (row, column; 1-based): 2, 4\nModes: "));
    assert!(dump.contains("APP_CURSOR"));
    let (head, screen) = dump.split_once("\nScreen:\n").unwrap();
    assert_eq!(screen, "row202\nrow203");
    let (_, history) = head.split_once("\nScrollback:\n").unwrap();
    let rows: Vec<_> = history.lines().collect();
    assert_eq!((rows.len(), rows[0], rows[199]), (200, "row004", "row203"));
}

#[test]
fn carriage_return_and_newline_move_the_cursor() {
    let (mut t, _) = term(10, 3);
    t.feed(b"ab\r\ncd");
    assert_eq!(t.screen_text(), "ab\ncd");
    let c = t.cursor();
    assert_eq!((c.line, c.col), (1, 2));
}

#[test]
fn osc_title_reaches_the_sink() {
    let (mut t, events) = term(10, 3);
    t.feed(b"\x1b]0;my title\x07");
    assert_eq!(events.lock().unwrap().as_slice(), [VtEvent::Title("my title".into())]);
}

#[test]
fn device_attributes_request_is_answered_through_the_sink() {
    let (mut t, events) = term(10, 3);
    t.feed(b"\x1b[c");
    let got = events.lock().unwrap().clone();
    assert!(matches!(got.as_slice(), [VtEvent::Write(bytes)] if bytes.starts_with(b"\x1b[?")), "{got:?}");
}

#[test]
fn bell_and_osc52_are_forwarded() {
    let (mut t, events) = term(10, 3);
    t.feed(b"\x07\x1b]52;c;aGk=\x07");
    assert_eq!(events.lock().unwrap().as_slice(), [VtEvent::Bell, VtEvent::Clipboard("hi".into())]);
}

#[test]
fn version_capabilities_and_clipboard_queries_span_single_byte_reads() {
    let (mut t, events) = term(10, 3);
    let version = concat!("\x1bP>|Aster ", env!("CARGO_PKG_VERSION"), "\x1b\\").as_bytes();
    let values = [("544E", "Aster"), ("436F", "256"), ("636F6C6F7273", "256"), ("524742", "8/8/8"),
        ("536D756C78", "\x1b[4:%p1%dm"), ("536574756C63", "\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm"),
        ("5373", "\x1b[%p1%d q"), ("5365", "\x1b[0 q")];
    let mut keys = Vec::new();
    let mut expected = String::new();
    for (name, value) in values {
        keys.push(name);
        let hex: String = value.bytes().map(|b| format!("{b:02X}")).collect();
        expected.push_str(&format!("\x1bP1+r{name}={hex}\x1b\\"));
    }
    keys.extend(["5463", "xxx", "4142"]);
    expected.push_str("\x1bP1+r5463\x1b\\\x1bP0+r\x1b\\\x1bP0+r\x1b\\");
    for byte in format!("\x1b[>q\x1b[>0q\x1bP+q{}\x1b\\\x1b]52;c;?\x07\x1b]52;p;?\x1b\\", keys.join(";")).bytes() { t.feed(&[byte]); }
    assert_eq!(events.lock().unwrap().as_slice(), [VtEvent::Write(version.into()), VtEvent::Write(version.into()),
        VtEvent::Write(expected.into_bytes()), VtEvent::ClipboardRead { selection: b'c', bell: true }, VtEvent::ClipboardRead { selection: b'p', bell: false }]);
}

#[test]
fn grapheme_mode_groups_emoji_across_chunks_with_two_cell_advance() {
    for s in ["👨‍👩‍👧‍👦","🇫🇮","❤️","👍🏽"] {
        let (mut t, events) = term(8,3);
        t.feed(b"\x1b[?2027$p\x1b[?2027h\x1b[?2027$p");
        for byte in s.bytes() { t.feed(&[byte]); }
        assert_eq!(t.cursor().col, 2, "{s}");
        t.feed(b"!");
        assert_eq!(t.row_text(0).0.trim_end(), format!("{s}!"));
        assert_eq!(t.term.grid()[Line(0)][Column(1)].flags & Flags::WIDE_CHAR_SPACER, Flags::WIDE_CHAR_SPACER);
        t.feed(b"\x1b[?2027l\x1b[?2027$p");
        assert_eq!(events.lock().unwrap().as_slice(), [VtEvent::Write(b"\x1b[?2027;2$y".to_vec()), VtEvent::Write(b"\x1b[?2027;1$y".to_vec()), VtEvent::Write(b"\x1b[?2027;2$y".to_vec())]);
    }
}

#[test]
fn grapheme_extension_respects_no_wrap_and_insert_width() {
    let (mut t, _) = term(4, 2);
    t.force_graphemes(true);
    t.feed("\x1b[?7labc❤".as_bytes());
    t.feed("\u{fe0f}".as_bytes());
    assert_eq!(wide_cells(&t, 0), "abc❤");
    assert_eq!(t.row_text(0).0, "abc❤️");
    assert_eq!(t.cursor().col, 3);
    assert_eq!(t.history(), 0);
    let (mut t, _) = term(8, 2);
    t.force_graphemes(true);
    t.feed("abcdef\r\x1b[4h❤".as_bytes());
    t.feed("\u{fe0f}".as_bytes());
    assert_eq!(wide_cells(&t, 0), "W_abcdef");
    assert_eq!(t.cursor().col, 2);
    t.feed(b"x");
    assert_eq!(wide_cells(&t, 0), "W_xabcde");
}

#[test]
fn forced_clusters_widen_at_the_right_margin_and_survive_a_mode_reset() {
    let (mut t, _) = term(4,3);
    t.force_graphemes(true);
    t.feed("abc❤️x".as_bytes());
    assert_eq!(t.row_text(0).0.trim_end(), "abc");
    assert_eq!(t.row_text(1).0.trim_end(), "❤️x");
    assert_eq!(t.cursor().col, 3);
    t.feed("\x1b[?2027l\r🇫🇮".as_bytes());
    assert_eq!(t.cursor().col, 2);
}

#[test]
fn scrollback_keeps_lines_that_left_the_screen() {
    let (mut t, _) = term(10, 2);
    t.feed(b"1\r\n2\r\n3\r\n4");
    assert_eq!(t.screen_text(), "3\n4");
    assert_eq!(t.history(), 2);
    t.scroll(Scroll::Delta(2));
    assert_eq!(t.screen_text(), "1\n2");
    assert_eq!(t.cursor().shape, CursorShape::Hidden, "cursor is below the viewport");
}

#[test]
fn frame_resolves_semantic_selection_once() {
    for (kind, start, end, scroll) in [
        (SelectionType::Semantic, (1, 3), (1, 3), 0),
        (SelectionType::Semantic, (2, 0), (2, 0), 0),
        (SelectionType::Lines, (1, 0), (1, 0), 0),
        (SelectionType::Block, (2, 4), (0, 1), 0),
        (SelectionType::Simple, (0, 2), (2, 1), 1),
    ] {
        let (mut t, _) = term(6, 3);
        t.feed(b"old\r\n(abcdefgh)\r\n]");
        if scroll != 0 { t.scroll(Scroll::Delta(scroll)); }
        t.start_selection(kind, t.viewport_point(start.0, start.1), Side::Left);
        t.update_selection(t.viewport_point(end.0, end.1), Side::Left);
        let mut expected = Vec::new();
        t.visible(|v| expected.push((v.line, v.col, v.selected)));
        assert!(expected.iter().any(|v| v.2));
        let (cursor, selection) = t.frame_cursor_selection();
        assert_eq!(cursor, t.cursor());
        t.clear_selection();
        let mut actual = Vec::new();
        for line in 0..3 {
            t.visible_row_with_selection(line, selection.columns(line), |v| actual.push((v.line, v.col, v.selected)));
        }
        assert_eq!(actual, expected, "{kind:?}");
    }
}

#[test]
fn selection_text_follows_the_selected_cells() {
    let (mut t, _) = term(10, 2);
    t.feed(b"hello\r\nworld");
    t.start_selection(SelectionType::Simple, t.viewport_point(0, 1), Side::Left);
    t.update_selection(t.viewport_point(1, 2), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("ello\nwor"));
    t.clear_selection();
    assert!(!t.has_selection());
}

#[test]
fn a_revealed_buffer_match_keeps_its_exact_selection_when_width_changes() {
    let (mut terminal, _) = term(26, 3);
    terminal.feed("before\r\nprefix 界 needle suffix\r\nafter\r\nmore\r\nbottom".as_bytes());
    let mut regex = search::compile("界 needle", search::SearchOptions::default()).unwrap();
    let hits = terminal.buffer_matches(&mut regex, -10, 2, 1, None);
    assert!(terminal.reveal_buffer_match(&hits[0], None));
    assert_eq!(terminal.selection_text().as_deref(), Some("界 needle"));
    for width in [8, 31] {
        terminal.resize(Size::new(width, 3));
        assert_eq!(terminal.selection_text().as_deref(), Some("界 needle"));
    }
}

#[test]
fn resize_reflows_wrapped_lines() {
    let (mut t, _) = term(4, 4);
    t.feed(b"abcdefgh");
    assert_eq!(t.screen_text(), "abcd\nefgh");
    t.resize(Size::new(8, 4));
    assert_eq!(t.screen_text(), "abcdefgh");
}

#[test]
fn modes_reflect_escape_sequences() {
    let (mut t, _) = term(10, 3);
    assert!(!t.mode().contains(TermMode::BRACKETED_PASTE));
    t.feed(b"\x1b[?2004h\x1b[?1049h");
    assert!(t.mode().contains(TermMode::BRACKETED_PASTE));
    assert!(t.mode().contains(TermMode::ALT_SCREEN));
}

#[test]
fn palette_resolves_named_indexed_and_true_colors() {
    let p = Palette::DARK;
    let (mut t, _) = term(10, 2);
    t.feed(b"\x1b[31ma\x1b[1;32mb\x1b[38;5;196mc\x1b[38;2;1;2;3md\x1b[7me");
    let mut cells = Vec::new();
    t.visible(|v| {
        if v.line == 0 && v.col < 5 {
            cells.push(p.cell(v.cell, t.colors()));
        }
    });
    assert_eq!(cells[0].0, p.ansi[1]);
    assert_eq!(cells[1].0, p.ansi[10], "bold green is drawn bright");
    assert_eq!(cells[2].0, Rgb { r: 255, g: 0, b: 0 });
    assert_eq!(cells[3].0, Rgb { r: 1, g: 2, b: 3 });
    assert_eq!(cells[4], (p.background, Rgb { r: 1, g: 2, b: 3 }), "inverse swaps colors");
}

#[test]
fn palette_cube_and_gray_ramp() {
    let p = Palette::default();
    assert_eq!(p.indexed(16), Rgb { r: 0, g: 0, b: 0 });
    assert_eq!(p.indexed(231), Rgb { r: 255, g: 255, b: 255 });
    assert_eq!(p.indexed(232), Rgb { r: 8, g: 8, b: 8 });
    assert_eq!(p.indexed(255), Rgb { r: 238, g: 238, b: 238 });
}

#[test]
fn every_community_scheme_parses() {
    let all = schemes::builtin();
    assert_eq!(all.len(), 2 + schemes::COMMUNITY.len());
    assert!(schemes::COMMUNITY.len() > 180);
    let night = all.iter().find(|s| s.name == "3024 Night").unwrap();
    assert_eq!(night.palette.background, Rgb { r: 0x09, g: 0x03, b: 0x00 });
}

#[test]
fn xresources_defines_and_short_hex_are_resolved() {
    let p = schemes::parse_xresources("#define bg #123
*.foreground: #ffffff
*.background: bg
*.color0: #000000
*.color1: #ff0000
*.color2: #00ff00
*.color3: #ffff00
*.color4: #0000ff
*.color5: #ff00ff
*.color6: #00ffff
*.color7: #eeeeee
").unwrap();
    assert_eq!(p.background, Rgb { r: 0x11, g: 0x22, b: 0x33 });
    assert_eq!(p.ansi[9], Rgb { r: 255, g: 0, b: 0 }, "missing bright colors repeat the normal ones");
    assert_eq!(p.cursor, p.foreground);
    assert!(schemes::parse_xresources("*.foreground: #fff").is_none());
}

#[test]
fn working_directory_comes_from_osc_7_9_9_and_1337_even_split_across_chunks() {
    let (mut t, _) = term(20, 3);
    t.feed(b"\x1b]7;file://host/home/me/my%20dir\x07");
    assert_eq!(t.cwd(), Some("/home/me/my dir"));
    t.feed(b"\x1b]7;file://pc/C:/Users/me\x1b\\");
    assert_eq!(t.cwd(), Some(r"C:\Users\me"));
    t.feed(br#"]9;9;"D:\Projects""#.as_slice().iter().fold(vec![0x1b], |mut v, b| {
        v.push(*b);
        v
    }).as_slice());
    t.feed(b"\x1b\\");
    assert_eq!(t.cwd(), Some(r"D:\Projects"));
    t.feed(b"\x1b]1337;CurrentDir=/tmp\x07");
    assert_eq!(t.cwd(), Some("/tmp"));
    t.feed(b"\x1b]0;title\x07");
    assert_eq!(t.cwd(), Some("/tmp"));
    assert_eq!(t.screen_text(), "");
}

#[test]
fn line_text_maps_characters_to_columns_around_wide_chars() {
    let (mut t, _) = term(10, 2);
    t.feed("a日b".as_bytes());
    let (text, cols) = t.line_text(0);
    assert!(text.starts_with("a日b"));
    assert_eq!(&cols[..3], &[0, 1, 3]);
}

#[test]
fn search_walks_matches_from_the_newest_and_scrolls_to_them() {
    let (mut t, _) = term(20, 3);
    t.feed(b"alpha one\r\nbeta\r\nalpha two\r\ngamma\r\ndelta\r\nend");
    t.set_search("alpha", search::SearchOptions::default()).unwrap();
    assert!(t.search_step(true));
    let first = t.visible_matches();
    assert!(first.iter().any(|m| m.current), "{first:?}");
    assert!(t.search_step(true));
    assert!(t.display_offset() > 0, "the older match scrolled into view");
    let screen = t.screen_text();
    assert!(screen.contains("alpha one"), "{screen}");
    assert!(!t.search_step(true) || t.screen_text().contains("alpha"));
}

#[test]
fn search_options_build_the_expected_patterns() {
    use search::{pattern, SearchOptions};
    assert_eq!(pattern("a.b", SearchOptions::default()), r"(?i)a\.b");
    assert_eq!(pattern("a.b", SearchOptions { regex: true, ..Default::default() }), "(?i)a.b");
    assert_eq!(pattern("Hi", SearchOptions { case_sensitive: true, whole_word: true, ..Default::default() }), r"(?-i)(?-u:\b)(?:Hi)(?-u:\b)");
    let (mut t, _) = term(20, 3);
    t.feed(b"Cat cat concat");
    t.set_search("cat", SearchOptions { whole_word: true, ..Default::default() }).unwrap();
    assert_eq!(t.visible_matches().len(), 2);
    t.set_search("cat", SearchOptions { case_sensitive: true, ..Default::default() }).unwrap();
    assert_eq!(t.visible_matches().len(), 2);
    assert!(t.set_search("(", SearchOptions { regex: true, ..Default::default() }).is_err());
}

#[test]
fn progress_reports_set_and_clear_the_state_and_count_as_output() {
    let (mut t, _) = term(20, 3);
    assert_eq!(t.progress(), None);
    let before = t.output_seq();
    t.feed(b"\x1b]9;4;1;42\x07");
    assert_eq!(t.progress(), Some(Progress { state: ProgressState::Normal, percent: 42 }));
    assert!(t.output_seq() > before);
    t.feed(b"\x1b]9;4;3\x1b\\");
    assert_eq!(t.progress().map(|p| p.state), Some(ProgressState::Indeterminate));
    t.feed(b"\x1b]9;4;2;250\x07");
    assert_eq!(t.progress(), Some(Progress { state: ProgressState::Error, percent: 100 }));
    t.feed(b"\x1b]9;4;9;1\x07");
    assert_eq!(t.progress().map(|p| p.state), Some(ProgressState::Error), "unknown states are ignored");
    t.feed(b"\x1b]9;4;0\x07");
    assert_eq!(t.progress(), None);
    t.feed(b"\x1b]9;9;C:/work\x07");
    assert_eq!(t.progress(), None);
}


struct GraphemeCase {
    text: &'static str,
    cols: &'static [usize],
    cursor: usize,
}

const GRAPHEME_CASES: &[GraphemeCase] = &[
    GraphemeCase { text: "\u{263a}\u{fe0e}", cols: &[0, 0], cursor: 1 },
    GraphemeCase { text: "\u{263a}\u{fe0f}", cols: &[0, 0], cursor: 1 },
    GraphemeCase { text: "\u{2764}\u{fe0f}", cols: &[0, 0], cursor: 1 },
    GraphemeCase { text: "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", cols: &[0, 0, 2, 2, 4], cursor: 6 },
    GraphemeCase { text: "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}", cols: &[0, 0, 0, 1], cursor: 3 },
    GraphemeCase { text: "\u{1f44d}\u{1f3fd}", cols: &[0, 2], cursor: 4 },
    GraphemeCase { text: "e\u{301}", cols: &[0, 0], cursor: 1 },
    GraphemeCase { text: "\u{1100}\u{1161}\u{11a8}", cols: &[0, 0, 0], cursor: 2 },
    GraphemeCase { text: "\u{915}\u{94d}\u{937}\u{93f}", cols: &[0, 0, 1, 2], cursor: 3 },
    GraphemeCase { text: "\u{6f22}\u{5b57}", cols: &[0, 2], cursor: 4 },
    GraphemeCase { text: "\u{ff21}", cols: &[0], cursor: 2 },
    GraphemeCase { text: "\u{1f1eb}\u{1f1ee}", cols: &[0, 1], cursor: 2 },
];

fn grapheme_line(t: &Terminal, line: usize) -> (String, Vec<usize>) {
    let (text, cols) = t.line_text(line);
    let keep = text.trim_end_matches(' ').chars().count();
    (text.chars().take(keep).collect(), cols[..keep].to_vec())
}

fn recorded(cols: usize, rows: usize, bytes: &[u8]) -> Terminal {
    let (mut t, _) = term(cols, rows);
    assert!(t.enable_fixture_recording());
    t.feed(bytes);
    t
}

fn assert_same_grid_for_every_chunking(t: &Terminal, name: &str) {
    let fixture = t.capture_fixture().unwrap();
    for chunking in crate::fixture::Chunking::ALL {
        fixture.verify(chunking).unwrap_or_else(|err| panic!("{name:?}, {chunking:?}: {err}"));
    }
}

#[test]
fn grapheme_cells_cursor_and_text_mapping_stay_consistent() {
    for case in GRAPHEME_CASES {
        let t = recorded(10, 3, case.text.as_bytes());
        let (text, cols) = grapheme_line(&t, 0);
        assert_eq!(text, case.text, "{:?}", case.text);
        assert_eq!(cols, case.cols, "{:?}", case.text);
        assert_eq!(t.cursor().col, case.cursor, "{:?}", case.text);
        assert_same_grid_for_every_chunking(&t, case.text);
    }
}

#[test]
fn grapheme_selection_copies_the_original_text() {
    for case in GRAPHEME_CASES {
        let (mut t, _) = term(10, 3);
        t.feed(format!("a{}b", case.text).as_bytes());
        t.select_all();
        assert_eq!(t.selection_text().unwrap().trim_end(), format!("a{}b", case.text), "{:?}", case.text);
    }
}

#[test]
fn every_grapheme_case_survives_splits_inside_its_bytes() {
    let all: String = GRAPHEME_CASES.iter().map(|case| case.text).collect::<Vec<_>>().join(" ");
    let t = recorded(12, 8, all.as_bytes());
    assert_same_grid_for_every_chunking(&t, "all cases");
}

#[test]
fn a_wide_character_that_does_not_fit_wraps_and_leaves_a_spacer() {
    let t = recorded(5, 3, "abcd\u{6f22}".as_bytes());
    assert_eq!(grapheme_line(&t, 0), ("abcd".to_owned(), vec![0, 1, 2, 3]));
    assert_eq!(grapheme_line(&t, 1), ("\u{6f22}".to_owned(), vec![0]));
    assert_eq!((t.cursor().line, t.cursor().col), (1, 2));
    assert_same_grid_for_every_chunking(&t, "wrap");
    let mut t = t;
    t.select_all();
    assert_eq!(t.selection_text().unwrap().trim_end(), "abcd\u{6f22}");
}

#[test]
fn a_wide_character_written_into_the_last_two_columns_stays_on_the_row() {
    let t = recorded(5, 3, "abc\u{6f22}".as_bytes());
    assert_eq!(grapheme_line(&t, 0), ("abc\u{6f22}".to_owned(), vec![0, 1, 2, 3]));
    assert_eq!(grapheme_line(&t, 1), (String::new(), vec![]));
    assert_same_grid_for_every_chunking(&t, "last two columns");
}

fn finished(events: &Arc<Mutex<Vec<VtEvent>>>) -> Vec<Option<i32>> {
    events.lock().unwrap().iter().filter_map(|event| if let VtEvent::CommandFinished { code, .. } = event { Some(*code) } else { None }).collect()
}

#[test]
fn a_non_numeric_exit_code_finishes_the_command_with_an_unknown_status() {
    let (mut terminal, events) = term(20, 6);
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07run\r\n\x1b]133;C\x07out\r\n\x1b]133;D;oops\x07\x1b]133;A\x07$ ");
    assert_eq!(finished(&events), [None]);
    assert!(!terminal.shell_command_running());
    let history = terminal.command_history();
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].command.as_str(), history[0].status), ("run", None));
}

#[test]
fn stray_marks_are_ignored_without_corrupting_command_ranges() {
    let (mut terminal, events) = term(20, 12);
    terminal.feed(b"\x1b]133;D;3\x07");
    assert!(finished(&events).is_empty());
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;A\x07$ \x1b]133;B\x07one\r\n\x1b]133;C\x07first\r\n\x1b]133;B\x07\x1b]133;C\x07\x1b]133;D;0\x07");
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;C\x07second\r\n\x1b]133;D;1\x07\x1b]133;A\x07$ ");
    assert_eq!(finished(&events), [Some(0), Some(1)]);
    let history = terminal.command_history();
    assert_eq!(history.iter().map(|c| (c.command.as_str(), c.status)).collect::<Vec<_>>(), [("", Some(1)), ("one", Some(0))]);
    assert_eq!(terminal.command_output(history[1].id).as_deref(), Some("first\n"));
    assert_eq!(terminal.command_output(history[0].id).as_deref(), Some("second\n"));
}

#[test]
fn a_prompt_without_an_end_mark_drops_the_open_command() {
    let (mut terminal, events) = term(20, 8);
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07sleep\r\n\x1b]133;C\x07partial\r\n");
    assert!(terminal.shell_command_running());
    terminal.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07next\r\n\x1b]133;C\x07done\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    assert!(!terminal.shell_command_running());
    assert_eq!(finished(&events), [Some(0)]);
    let history = terminal.command_history();
    assert_eq!(history.len(), 1);
    assert_eq!(terminal.command_output(history[0].id).as_deref(), Some("done\n"));
}

#[test]
fn progress_is_kept_while_a_command_runs_and_cleared_when_the_shell_returns() {
    let (mut t, _) = term(20, 3);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07build\r\n\x1b]133;C\x07\x1b]9;4;3\x07");
    assert_eq!(t.progress().map(|p| p.state), Some(ProgressState::Indeterminate));
    t.feed(b"\x1b]9;4;3\x07\x1b]9;4;4;60\x07");
    assert_eq!(t.progress(), Some(Progress { state: ProgressState::Paused, percent: 60 }));
    t.feed(b"\x1b]9;4;2\x07");
    assert_eq!(t.progress(), Some(Progress { state: ProgressState::Error, percent: 0 }));
    t.feed(b"\x1b]133;D;1\x07");
    assert_eq!(t.progress(), None);
    t.feed(b"\x1b]9;4;1;10\x07\x1b]133;A\x07$ ");
    assert_eq!(t.progress(), None);
}

#[test]
fn echo_window_masks_only_the_secret_in_a_title() {
    let (mut terminal, events) = term(40, 5);
    terminal.protect_input(b"secret\n123");
    terminal.feed(b"secret\x1b]2;project\x07\x1b]2;job se");
    terminal.feed(b"cret 123\x07\r\n\x1b]133;A\x07");
    let events = events.lock().unwrap();
    assert!(events.contains(&VtEvent::Title("project".into())));
    assert!(events.contains(&VtEvent::Title("job <secret> <secret>".into())));
}

#[test]
fn tail_lines_joins_wrapped_rows_and_skips_trailing_blank_lines() {
    let (mut t, _) = term(5, 4);
    t.feed(b"first\r\nabcdefgh  \r\n\r\nmid  \r\nlast \r\n\r\n");
    assert_eq!(t.tail_lines(0), Vec::<String>::new());
    assert_eq!(t.tail_lines(1), vec!["last"]);
    assert_eq!(t.tail_lines(3), vec!["", "mid", "last"]);
    assert_eq!(t.tail_lines(4), vec!["abcdefgh", "", "mid", "last"]);
    assert_eq!(t.tail_lines(10), vec!["first", "abcdefgh", "", "mid", "last"]);
    let (mut wrapped, _) = term(4, 2);
    wrapped.feed(b"abcdefghij");
    assert_eq!(wrapped.tail_lines(5), vec!["abcdefghij"]);
    let (blank, _) = term(4, 2);
    assert!(blank.tail_lines(3).is_empty());
}

#[test]
fn tail_lines_keep_spaces_inside_wrapped_rows_and_skip_wide_spacers() {
    let (mut t, _) = term(4, 3);
    t.feed("ab  cd  \r\n日本語\r\n".as_bytes());
    assert_eq!(t.tail_lines(5), vec!["ab  cd", "日本語"]);
}

#[test]
fn unchanged_options_leave_the_terminal_alone() {
    let (mut t, events) = term(10, 3);
    t.feed(b"x");
    events.lock().unwrap().clear();
    t.set_options(t.options().clone());
    assert!(events.lock().unwrap().is_empty());
    let options = Options { scrollback: 5, ..t.options().clone() };
    t.set_options(options.clone());
    assert_eq!(t.options(), &options);
    assert!(!events.lock().unwrap().is_empty());
}

#[test]
fn prompt_click_ignores_decorations_and_clamps_blank_space_to_the_end() {
    for decoration in [b"\x1b[2mmaybe\x1b[0m\x1b[5D".as_slice(), b"\x1b[15Gclock\x1b[6G"] {
        let (mut t, _) = term(24, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abc");
        t.feed(decoration);
        assert!(t.input_cursor_delta(Point::new(Line(0), Column(16)), Side::Left).unwrap_or_default() == 0);
        assert!(t.input_cursor_delta(Point::new(Line(0), Column(7)), Side::Right).unwrap_or_default() == 0);
    }
    let (mut t, _) = term(24, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abc");
    t.feed(b"\x1b[2D");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(18)), Side::Left), Some(2));
    t.feed(b"\x1b[6G\x1b[2mmaybe");
    t.feed(b"\x1b[0m\x1b[5D");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(8)), Side::Left).unwrap_or_default(), 0);
    t.feed(b"\x1b[2D");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(18)), Side::Left), Some(2));
}

#[test]
fn prompt_click_skips_matching_continuation_prefixes_and_refuses_unknown_ones() {
    for prefix in ["$ ", "> "] {
        let (mut t, _) = term(16, 5);
        t.feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07ab\r\n{prefix}next").as_bytes());
        t.feed(b"\x1b[A\x1b[5G");
        assert_eq!(t.input_cursor_delta(Point::new(Line(1), Column(1)), Side::Left), None);
        assert_eq!(t.input_cursor_delta(Point::new(Line(1), Column(10)), Side::Left), (prefix == "$ ").then_some(5));
    }
}

#[test]
fn jump_to_live_prompt_acknowledges_new_output() {
    let (mut t, _) = term(20, 4);
    t.feed(b"\x1b]133;A\x07first\r\n1\r\n2\r\n3\r\n4\r\n5\r\n\x1b]133;A\x07$ ");
    t.scroll(Scroll::Top);
    t.feed(b"x");
    assert!(t.has_new_output());
    assert!(t.jump_prompt(false));
    assert_eq!(t.display_offset(), 0);
    t.scroll(Scroll::Top);
    assert!(!t.has_new_output());
}

#[test]
fn scheme_mode_queries_and_same_brightness_palette_edits() {
    let (mut t, events) = term(20, 4);
    t.feed(b"\x1b[?2031$p\x1b[?2031h\x1b[?2031$p");
    let mut palette = Palette::DARK;
    palette.cursor = Palette::LIGHT.cursor;
    t.set_palette(palette);
    t.set_palette(Palette::LIGHT);
    let writes: Vec<_> = events.lock().unwrap().iter().filter_map(|e| if let VtEvent::Write(b) = e { Some(b.clone()) } else { None }).collect();
    assert_eq!(writes, [b"\x1b[?2031;2$y".as_slice(), b"\x1b[?2031;1$y", b"\x1b[?997;2n"]);
}

#[test]
fn unchanged_sticky_command_reuses_text_across_frames() {
    let (mut t, _) = term(24, 6);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07check\r\n\x1b]133;C\x071\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n");
    t.scroll(Scroll::Delta(2));
    let first = t.visible_command_blocks();
    let next = t.visible_command_blocks();
    assert_eq!(first[0].sticky.as_ref().unwrap().command.as_ptr(), next[0].sticky.as_ref().unwrap().command.as_ptr());
}

#[test]
fn prompt_click_tracks_inserted_and_reprinted_input_suffixes() {
    for edit in [b"\x1b[@X".as_slice(), b"Xbc\x1b[2D"] {
        let (mut t, _) = term(16, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abc");
        t.feed(b"\x1b[2D");
        t.feed(edit);
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(14)), Side::Left), Some(2));
    }
}

#[test]
fn prompt_click_follows_a_reprinted_suffix_onto_a_wrapped_row() {
    let (mut t, _) = term(6, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abcd");
    t.feed(b"\x1b[4GXbcd\x1b[A\x1b[5G");
    assert_eq!(t.input_cursor_delta(Point::new(Line(1), Column(4)), Side::Left), Some(3));
}

#[test]
fn prompt_click_refuses_styled_suggestions_and_highlighted_arguments() {
    for sgr in ["38;5;8", "31", "44", "1", "2", "3", "4", "4:3"] {
        let (mut t, _) = term(24, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd");
        t.feed(format!("x\x1b[{sgr}ma g\x1b[0m\x1b[4D").as_bytes());
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(5)), Side::Right), Some(1));
        for col in 6..9 {
            assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(col)), Side::Left), None, "{sgr} at {col}");
        }
    }
}

#[test]
fn prompt_click_requires_a_reference_cell_inside_the_input() {
    let (mut t, _) = term(24, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07maybe\x1b[5D");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(3)), Side::Left), None);
}

#[test]
fn prompt_click_after_a_trailing_space_does_not_create_a_right_prompt() {
    for movement in ["\x1b[C", "\x1b[6G", "\x1b[1;6H"] {
        let (mut t, _) = term(24, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls ");
        t.feed(b"\x1b[D");
        t.feed(movement.as_bytes());
        t.feed(b"-la");
        t.feed(b"\x1b[4G");
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(7)), Side::Right), Some(5));
    }
}

#[test]
fn prompt_click_excludes_positioned_and_space_padded_right_prompts() {
    for paint in ["\x1b[17Gclock", "           clock"] {
        let (mut t, _) = term(24, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abc");
        t.feed(format!("{paint}\x1b[6G").as_bytes());
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(17)), Side::Left), None);
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(23)), Side::Left), Some(0));
        t.feed(b"0123456789 real");
        t.feed(b"\x1b[6G");
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(18)), Side::Right), Some(14));
    }
}

#[test]
fn prompt_click_preserves_typed_trailing_spaces_across_cursor_moves() {
    for movement in [b"\x1b[D".as_slice(), b"\x08"] {
        let (mut t, _) = term(20, 4);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls ");
        t.feed(movement);
        t.feed(b"\x1b[0m");
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(15)), Side::Left), Some(1));
        t.feed(b"\x1b[C  ");
        t.feed(movement);
        assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(15)), Side::Left), Some(1));
    }
}

#[test]
fn prompt_click_keeps_double_spaces_inside_the_input() {
    let (mut t, _) = term(24, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abcdefgh  xyz");
    t.feed(b"\x1b[4G");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(13)), Side::Left), Some(10));
}

#[test]
fn prompt_click_keeps_a_trailing_space_after_a_highlighted_word() {
    let (mut t, _) = term(20, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b[32mls\x1b[0m ");
    t.feed(b"\x1b[D");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(15)), Side::Left), Some(1));
}

#[test]
fn prompt_click_forgets_trailing_spaces_on_erased_input_rows_only() {
    for erase in [b"\x08 \x08".as_slice(), b"\x1b[D\x1b[K", b"\x1b[D\x1b[J", b"\x1b[D\x1b[X", b"\x1b[D\x1b[P"] {
        for split in 0..=erase.len() {
            let (mut t, _) = term(20, 4);
            t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls ");
            t.feed(&erase[..split]);
            t.feed(&erase[split..]);
            assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(15)), Side::Left), Some(0), "{erase:?} at {split}");
        }
    }
    let (mut t, _) = term(20, 4);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls ");
    t.feed(b"\x1b[2;1H\x1b[K\x1b[1;5H");
    assert_eq!(t.input_cursor_delta(Point::new(Line(0), Column(15)), Side::Left), Some(1));
}

#[test]
fn grapheme_work_stops_at_the_cluster_limit() {
    let (mut t, _) = term(20, 3);
    t.force_graphemes(true);
    t.feed(b"a");
    let mark = "\u{301}";
    t.feed(mark.repeat(40).as_bytes());
    assert_eq!(t.row_text(0).0.trim_end().chars().count(), 32);
    t.feed(mark.repeat(9960).as_bytes());
    t.feed("漢字абв".as_bytes());
    assert_eq!(t.clusters.segmentations, 31);
    assert_eq!(t.cursor().col, 8);
    assert_eq!(t.row_text(0).0.trim_end(), format!("a{}漢字абв", mark.repeat(31)));
}

#[test]
fn grapheme_limit_survives_cursor_reset_and_allows_the_next_base() {
    let (mut t, _) = term(20, 3);
    t.force_graphemes(true);
    t.feed(format!("a{}\r\x1b[C{}\u{1100}\u{1161}", "\u{301}".repeat(31), "\u{301}".repeat(20)).as_bytes());
    assert_eq!(t.row_text(0).0.trim_end(), format!("a{}\u{1100}\u{1161}", "\u{301}".repeat(31)));
    assert_eq!(t.cursor().col, 3);
}

#[test]
fn faint_text_blends_toward_the_resolved_background_after_inverse() {
    let (mut t, _) = term(10, 2);
    t.feed(b"\x1b[38;2;0;0;0;2ma\x1b[48;2;255;0;0mb\x1b[7mc");
    let colors = |palette: Palette| {
        let mut cells = Vec::new();
        t.visible(|v| {
            if v.line == 0 && v.col < 3 { cells.push(palette.cell(v.cell, t.colors()).0); }
        });
        cells
    };
    assert_eq!(colors(Palette::LIGHT), [Rgb { r: 102, g: 102, b: 102 }, Rgb { r: 102, g: 0, b: 0 }, Rgb { r: 153, g: 0, b: 0 }]);
    assert_eq!(colors(Palette::DARK.with_faint_opacity(1.5))[1].r, 0);
    assert_eq!(colors(Palette::DARK.with_faint_opacity(0.0))[1].r, 204);
    assert_eq!(colors(Palette::LIGHT.with_faint_opacity(f32::NAN)), colors(Palette::LIGHT));
}

#[test]
fn deleting_wide_leader_keeps_prompt_reflow_safe() {
    let (mut t, _) = term(8, 3);
    t.feed("\x1b]133;A\x07界x\r\x1b[P".as_bytes());
    assert!(!t.term.grid()[Line(0)][Column(0)].flags.contains(Flags::WIDE_CHAR_SPACER));
    t.resize(Size::new(4, 3));
    assert!(t.screen_text().contains('x'));
}

#[test]
fn legacy_combining_input_is_bounded_at_left_edge_and_wide_wrap() {
    for prefix in ["", "a", "界", "ab界"] {
        let (mut t, _) = term(4, 2);
        t.feed(prefix.as_bytes());
        t.feed("\u{301}".repeat(512).as_bytes());
        let col = if prefix == "ab界" { 2 } else { 0 };
        assert_eq!(t.term.grid()[Line(0)][Column(col)].zerowidth().unwrap().len(), 31);
    }
}

#[test]
fn oversized_osc_is_discarded_before_dispatch_and_resynchronizes() {
    for start in [b"\x1b]2;".as_slice(), b"\x1b\x00]2;"] {
        let (mut t, events) = term(8, 3);
        t.feed(start);
        for _ in 0..32 { t.feed(&[b'a';1024]); }
        t.feed(b"\x1b\\ok\x1b]2;next\x07");
        assert_eq!(events.lock().unwrap().len(), 1);
        assert!(t.screen_text().contains("ok"));
    }
    let (mut t, events) = term(8,3);
    t.feed(b"\x1b]52;c;");
    t.feed("YWFh".repeat(8192).as_bytes());
    t.feed(b"\x07");
    assert!(matches!(events.lock().unwrap().first(), Some(VtEvent::Clipboard(text)) if text.len() == 24576));
}

#[test]
fn local_clear_keeps_wrapped_prompt_with_margins() {
    let (mut t, _) = term(6, 6);
    assert!(t.enable_fixture_recording());
    t.feed(b"old\x1b[6;1Htail\x1b[2;4r\x1b[?6h\x1b[2;1H\x1b]133;A\x07$ \x1b]133;B\x07abcdefghij\x1b[3");
    let before = t.row_generations().to_vec();
    let seq = t.output_seq();
    t.clear_display(true);
    assert_eq!(t.screen_text().replace('\n', ""), "$ abcdefghij");
    assert!(t.term.grid().cursor.input_needs_wrap);
    assert_eq!(t.output_seq(), seq);
    assert_eq!(t.history(), 0);
    assert!(t.row_generations().iter().zip(before).all(|(&a,b)| a != b));
    t.feed(b"1mX");
    assert_eq!(t.term.grid()[Line(2)][Column(0)].c, 'X');
    assert_eq!(t.term.grid()[Line(2)][Column(0)].fg, Color::Named(NamedColor::Red));
    t.feed(b"\x1b[HX");
    assert_eq!(t.term.grid()[Line(1)][Column(0)].c, 'X');
    for chunks in fixture::Chunking::ALL { t.capture_fixture().unwrap().verify(chunks).unwrap(); }
}

#[test]
fn local_clear_waits_for_sync_and_precedes_the_next_packet() {
    let (mut t, _) = term(12, 4);
    assert!(t.enable_fixture_recording());
    t.feed(b"old\x1b[?2026h\r\nprompt");
    t.clear_display(true);
    assert_eq!(t.screen_text(), "old");
    t.feed(b"x\x1b[?2026l");
    assert_eq!(t.screen_text(), "promptx");
    for chunks in fixture::Chunking::ALL { t.capture_fixture().unwrap().verify(chunks).unwrap(); }
}

#[test]
fn origin_motion_uses_margin_once() {
    for (mode, top) in [("", 0), ("\x1b[3;6r\x1b[?6h", 2)] {
        for (movement, row, col) in [
            ("5G", 1, 4), ("A", 0, 2), ("B", 2, 2), ("E", 2, 0), ("F", 0, 0),
            ("99A", 0, 2), ("99B", if top == 0 { 7 } else { 3 }, 2),
            ("3g\x1b[Z", 1, 0), ("4d", 3, 2), ("3;4H", 2, 3),
        ] {
            let (mut t, _) = term(10, 8);
            t.feed(format!("{mode}\x1b[2;3H\x1b[{movement}x").as_bytes());
            assert_eq!(t.term.grid()[Line(top + row)][Column(col)].c, 'x', "{mode:?} {movement}");
        }
    }
}

#[test]
fn backward_tabs_stop_at_left_margin_after_all_stops_are_cleared() {
    let (mut t, _) = term(120, 2);
    t.feed(b"\x1b[3g\x1b[120G\x1b[65535Zx");
    assert_eq!(t.term.grid()[Line(0)][Column(0)].c, 'x');
}

#[test]
fn sync_deadline_flushes_idle_and_empty_batches() {
    let (mut t, events) = term(24, 3);
    assert!(t.enable_fixture_recording());
    t.feed(b"\x1b[?2026h");
    let due = t.parser.sync_timeout().sync_timeout().unwrap();
    t.feed_timed(b"a", false, || due);
    assert_eq!(t.screen_text(), "a");
    t.feed(b"\x1b[?2026hb\x1b[6n");
    let first = t.parser.sync_timeout().sync_timeout().unwrap();
    t.feed(b"\x1b[?2026hc");
    let due = t.parser.sync_timeout().sync_timeout().unwrap();
    assert!(due >= first);
    assert_eq!(t.screen_text(), "a");
    let seq = t.seq();
    t.feed_timed(b"\x1b[?2026hd", false, || due);
    assert_eq!(t.screen_text(), "abc");
    assert_ne!(seq, t.seq());
    assert_eq!(events.lock().unwrap().len(), 1);
    t.feed(b"\x1b[?2026l");
    for chunks in fixture::Chunking::ALL {
        t.capture_fixture().unwrap().verify(chunks).unwrap();
    }
}

#[test]
fn replay_cannot_defer_replies_into_live_output() {
    let (mut t, events) = term(16, 2);
    t.feed_replay(b"\x1b[?2026hhello\x1b[6n\x1b]52;c;?\x07");
    t.feed(b"\x1b[?2026l");
    assert!(events.lock().unwrap().is_empty());
    assert!(t.screen_text().contains("hello"));
    t.feed_replay(b"\x1b[6");
    t.feed(b"n");
    assert!(events.lock().unwrap().is_empty());
    t.feed(b"\x1b[6n");
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[test]
fn private_echo_inside_synchronized_output_stays_private() {
    let (mut t, _) = term(32, 3);
    t.feed(b"\x1b[?2026h");
    t.protect_input(b"hidden-value");
    t.feed_session_output(b"hidden-value\r\n");
    t.feed(b"\x1b[?2026l");
    assert!(t.buffer_text().contains("hidden-value"));
    assert!(!t.saved_tail(3).join("").contains("hidden-value"));
}

#[test]
fn pixel_size_report_uses_wide_products_and_current_grid() {
    let (mut t, events) = term(120, 25);
    t.set_cell_pixels(800, 16);
    t.feed(b"\x1b[14t");
    t.resize(Size::new(80, 30));
    t.feed(b"\x1b[14t");
    t.feed_replay(b"\x1b[14t");
    assert_eq!(*events.lock().unwrap(), [VtEvent::Write(b"\x1b[4;400;96000t".to_vec()), VtEvent::Write(b"\x1b[4;480;64000t".to_vec())]);
}

#[test]
fn oversized_command_preserves_status_without_recording_a_prefix() {
    let (mut t, events) = term(100, 4);
    t.record_completed_commands(true);
    t.feed(b"\x1b]133;A\x07\x1b]133;B\x07");
    t.feed(&vec![b'a';17000]);
    t.feed(b"\r\n\x1b]133;C\x07out\r\n\x1b]133;D;4\x07");
    let history = t.command_history();
    assert_eq!(history[0].status, Some(4));
    assert!(history[0].command.is_empty());
    assert!(!events.lock().unwrap().iter().any(|e| matches!(e, VtEvent::CommandRecorded(_))));
}

#[test]
fn saved_command_metadata_never_turns_a_long_command_into_a_prefix() {
    let (mut t, _) = term(100, 4);
    t.feed(b"\x1b]133;A\x07\x1b]133;B\x07");
    t.feed(&[b'a';530]);
    t.feed(b"\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
    let mut next = t.blank_for_replay(t.size());
    next.feed_saved_output(t.saved_tail(20).join("\r\n").as_bytes());
    assert!(next.command_history()[0].command.is_empty());
}

#[test]
fn oversized_delete_never_clears_the_prefix() {
    let (mut t, _) = term(8, 2);
    t.feed(b"abcdefg\x1b[5G\x1b[65535P");
    assert_eq!(t.screen_text().trim(), "abcd");
}

#[test]
fn public_size_fields_cannot_bypass_minimum_grid_dimensions() {
    let empty = Size { cols: 0, rows: 0 };
    let mut t = Terminal::new(empty, Options::default(), Arc::new(|_| {}));
    assert_eq!(t.size(), Size::new(2,1));
    t.resize(Size::new(8,3));
    t.archive_limit(1);
    t.resize(empty);
    t.feed(b"ok");
    assert_eq!(t.screen_text().trim(), "ok");
}

#[test]
fn next_session_keeps_forced_clusters_and_progress_policy() {
    let (mut original, _) = term(32, 4);
    original.force_graphemes(true);
    original.set_detect_progress(false);
    original.feed("\x1b]9;4;1;70\x07👩\u{200d}".as_bytes());
    let mut next = original.next_session(Options::default(), Arc::new(|_| {}), None);
    assert_eq!(next.progress(), None);
    next.feed("💻".as_bytes());
    assert_eq!(next.cursor().col, 4);
    for mut session in [next.blank_for_replay(next.size()), next] {
        session.feed("\r\n👩\u{200d}".as_bytes());
        session.feed("💻".as_bytes());
        assert_eq!(session.cursor().col, 2);
        session.feed(b" 45%");
        assert_eq!(session.progress(), None);
    }
}

#[test]
fn partial_scroll_keeps_history_and_only_remaps_commands_reaching_the_region() {
    let (mut t,_) = term(16,6);
    t.feed(&b"\x1b]133;A\x07\x1b]133;C\x07past\x1b]133;D;1\x07\r\n".repeat(200));
    t.feed(b"\x1b[2;5r\x1b[5;1H\n\n\n\n");
    let before = t.marks.command_visits;
    t.feed(b"\x1b[1;1H\x1b]133;C\x07new\x1b[4;1Hend\x1b]133;D;0\x07");
    t.feed(b"\x1b[5;1H\n");
    assert!(t.marks.command_visits - before <= 1);
    assert_eq!(t.command_output(1).as_deref(),Some("past"));
    assert!(t.command_output(201).unwrap().ends_with("end"));
    t.feed(b"\n\n");
    assert!(t.command_output(201).is_none());
    assert_eq!(t.command_output(1).as_deref(),Some("past"));
}

#[test]
fn collected_anchors_follow_partial_scroll_resize_and_history_expiry() {
    let mut t = Terminal::new(Size::new(10,4), Options { scrollback: 3, ..Default::default() }, Arc::new(|_| {}));
    t.marks.anchor_match(8,2);
    t.marks.anchor_match(9,3);
    t.feed(b"\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(t.marks.match_row(8),Some(1));
    t.marks.remove_match(8);
    t.resize(Size::new(12,4));
    assert_eq!(t.marks.match_row(9),Some(2));
    t.feed(b"\x1b[r\x1b[4;1H\n\n\n\n\n");
    assert_eq!(t.marks.match_row(9),Some(-3));
    t.feed(b"\n");
    assert_eq!(t.marks.match_row(9),None);
}

#[test]
fn height_only_resize_moves_history_and_clips_below_the_cursor_without_reflow() {
    for history in [0,2,100] {
        let mut t = Terminal::new(Size::new(10,4), Options { scrollback: history, ..Default::default() }, Arc::new(|_| {}));
        t.feed(b"0\r\n1\r\n2\r\n3\r\n4\r\n\x1b]133;C\x07five\x1b]133;D;1\x07");
        let before = t.marks.command_visits;
        t.marks.anchor_match(8,3);
        t.resize(Size::new(10,2));
        assert_eq!(t.marks.match_row(8),Some(1));
        assert_eq!(t.command_output(1).as_deref(),Some("five"));
        t.resize(Size::new(10,4));
        assert_eq!(t.marks.match_row(8),Some(if history == 0 { 1 } else { 3 }));
        assert_eq!(t.marks.command_visits,before);
        t.feed(b"\x1b[H");
        t.resize(Size::new(10,1));
        assert_eq!(t.marks.match_row(8),None);
        assert!(t.command_output(1).is_none());
    }
}

#[test]
fn reflow_preserves_coincident_anchors_on_wide_and_combining_cells() {
    let (mut t,_) = term(12,4);
    t.feed("\x1b]133;A\x07\x1b]133;C\x07界e\u{301}abcd\x1b]133;D;0\x07".as_bytes());
    t.marks.anchor_match(5,0);
    t.marks.anchor_match(6,0);
    for cols in [5,3,12] {
        t.resize(Size::new(cols,4));
        assert_eq!(t.command_output(1).as_deref(),Some("界e\u{301}abcd"));
        assert_eq!(t.marks.match_row(5),t.marks.match_row(6));
        assert!(t.marks.match_row(5).is_some());
    }
}

#[test]
fn osc7_keeps_signed_and_truncated_escapes() {
    let (mut t, _) = term(8, 3);
    for (path, expected) in [
        ("/%+A%20%zz%FF%2", "/%+A %zz\u{fffd}%2"),
        ("/C:/a%20b/%+a%", r"C:\a b\%+a%"),
        ("/%e2%82%ac/%-F/%", "/€/%-F/%"),
    ] {
        for byte in format!("\x1b]7;file://host{path}\x07").bytes() { t.feed(&[byte]); }
        assert_eq!(t.cwd(), Some(expected));
    }
}

#[test]
fn unchanged_cwd_is_reported_without_replacing_the_path() {
    let mut t = Terminal::new(Size::new(8,3), Default::default(), std::sync::Arc::new(|_| {}));
    t.set_cwd(Some("/work".into()));
    let generation = t.context_generation();
    let ptr = t.cwd().unwrap().as_ptr();
    assert_eq!(t.reported_cwd(),None);
    t.feed(b"\x1b]7;file:///work\x07");
    assert_eq!(t.reported_cwd(),Some("/work"));
    assert_eq!(t.cwd().unwrap().as_ptr(),ptr);
    assert_eq!(t.context_generation(),generation);
    t.feed(b"\x1b]7;file://host/work\x07");
    assert_eq!(t.cwd_host(),"host");
    assert_eq!(t.context_generation(),generation+1);
    assert_eq!(t.cwd().unwrap().as_ptr(),ptr);
    t.feed(b"\x1b]7;file://host/C:/a%20b/%ff%zz\x07");
    assert_eq!(t.cwd(),Some("C:\\a b\\\u{fffd}%zz"));
    t.feed(b"\x1b]9;9;\"/new\"\x07");
    assert_eq!(t.cwd_host(),"");
    assert_eq!(t.cwd(),Some("/new"));
    t.feed(b"\x1b]1337;CurrentDir=/other\x07");
    assert_eq!(t.cwd(),Some("/other"));
}

#[test]
fn round1_marks_partial_scroll_skips_both_sides_of_the_region() {
    let (mut t,_) = term(20,60);
    t.feed(&[b'\n';1060]);
    for row in 30..=60 {
        t.feed(format!("\x1b[{row};1H\x1b]133;A\x07\x1b]133;C\x07row{row}\x1b]133;D;0\x07").as_bytes());
    }
    for i in 1..=999 { t.marks.anchor_match(i,-(i as i32)); }
    t.marks.anchor_match(1000,24);
    t.feed(b"\x1b[2;23r\x1b[23;1H");
    let before = (t.marks.command_visits,t.marks.anchor_visits);
    t.feed(b"\n");
    assert_eq!((t.marks.command_visits-before.0,t.marks.anchor_visits-before.1),(0,0));
    assert_eq!(t.command_output(1).as_deref(),Some("row30"));
    t.marks.anchor_match(1000,20);
    t.feed(b"\n");
    assert_eq!(t.marks.anchor_visits-before.1,1);
    assert_eq!(t.marks.match_row(1000),Some(19));
    t.marks.remove_match(1000);
    t.feed(b"\n");
    assert_eq!(t.marks.anchor_visits-before.1,1);
}

#[test]
fn replay_replacement_uses_live_policy_at_publication() {
    let (mut original,_) = term(32,4);
    let mut replay = original.blank_for_replay(original.size());
    replay.feed_replay(b"previous\r\n");
    original.force_graphemes(true);
    original.set_detect_progress(false);
    original.replace_with_replay(replay);
    original.feed("👩\u{200d}".as_bytes());
    original.feed("💻".as_bytes());
    assert_eq!(original.cursor().col,2);
    original.feed(b" 45%");
    assert_eq!(original.progress(),None);
}

#[test]
fn alternate_height_resize_preserves_both_cursors_and_primary_anchors() {
    let (mut t,_) = term(20,4);
    t.feed(b"0\r\n1\r\n2\r\n3\r\n\x1b]133;A\x07$ \x1b]133;C\x07ok\x1b]133;D;0\x07");
    t.marks.anchor_match(8,3);
    let primary = t.term.grid().cursor.point;
    let before = t.marks.command_visits;
    t.feed(b"\x1b[?1049h\x1b[Halt");
    let other = t.term.grid().cursor.point;
    t.resize(Size::new(20,5));
    t.resize(Size::new(20,4));
    assert_eq!(t.screen_text(),"alt");
    assert_eq!(t.term.grid().cursor.point,other);
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.term.grid().cursor.point,primary);
    assert_eq!(t.marks.command_visits,before);
    assert_eq!(t.marks.match_row(8),Some(3));
    assert_eq!(t.latest_command_output().as_deref(),Some("ok"));
}

#[test]
fn history_coordinates_follow_wrap_without_optional_tracking() {
    let (mut t,_) = term(4,2);
    t.feed(b"abcdefgh");
    assert_eq!(t.history_coordinates(),(0,0));
    t.feed("\u{301}".as_bytes());
    assert_eq!(t.history_coordinates(),(0,0));
    t.feed(b"ijk");
    t.feed("界".as_bytes());
    assert_eq!(t.history_coordinates(),(0,2));
    t.feed(b"\x1b[?1049h123456789\x1b[?1049l");
    assert_eq!(t.history_coordinates(),(2,2));
    t.feed(b"\x1b[3J");
    assert_eq!(t.history_coordinates().0,3);
}

#[test]
fn shared_combining_extras_detach_for_second_mark_and_skip_link_metadata() {
    for clusters in [false,true] {
        let (mut t,_) = term(40,3);
        t.clusters.forced = clusters;
        t.feed("e\u{301}a\u{301}".as_bytes());
        let row = &t.term.grid()[Line(0)];
        assert!(Arc::ptr_eq(row[Column(0)].extra.as_ref().unwrap(),row[Column(1)].extra.as_ref().unwrap()));
        t.feed("\u{300}\x1b]8;;https://example.invalid\x07e\u{301}\x1b]8;;\x07".as_bytes());
        let row = &t.term.grid()[Line(0)];
        assert_eq!(row[Column(0)].zerowidth().unwrap(),&['\u{301}']);
        assert_eq!(row[Column(1)].zerowidth().unwrap(),&['\u{301}','\u{300}']);
        assert!(t.hyperlink_at(0,2).is_some());
        assert!(t.hyperlink_at(0,0).is_none());
        t.resize(Size::new(10,4));
        assert!(t.buffer_text().contains("e\u{301}a\u{301}\u{300}"));
    }
}

#[test]
fn styled_burst_matches_eight_independent_parser_chunks() {
    let line = b"\x1b[1;34msrc/worker.rs\x1b[0m:42:9 \x1b[1;33mwarning\x1b[0m: unused \x1b[32mvalue\x1b[0m\r\n";
    let mut bytes = line.repeat(65536 / line.len());
    bytes.resize(65536,b' ');
    let make = || crate::Terminal::new(crate::Size::new(120,40),Default::default(),std::sync::Arc::new(|_| {}));
    let mut whole = make();
    let mut split = make();
    whole.feed_session_output(&bytes);
    for chunk in bytes.chunks(8192) { split.feed_session_output(chunk); }
    assert_eq!(whole.term.grid().cursor.point,split.term.grid().cursor.point);
    assert_eq!(whole.history(),split.history());
    for line in -(whole.history() as i32)..40 {
        assert_eq!(whole.term.grid()[crate::Line(line)][..],split.term.grid()[crate::Line(line)][..]);
    }
}

#[test]
fn growing_in_alt_keeps_primary_history_above_with_and_without_marks() {
    for marked in [false, true] {
        for cols in [40, 60] {
            let (mut t, _) = term(40, 5);
            for _ in 0..7 {
                if marked { t.feed(b"\x1b]133;A\x07"); }
                t.feed(b"old>\r\n");
            }
            t.feed(b"\x1b[2J\x1b[Hnew>\x1b[?1049h\x1b[2;3Halt");
            let cursor = t.cursor();
            t.resize(Size::new(cols, 12));
            assert_eq!(t.cursor(), cursor);
            assert!(t.screen_text().contains("alt"));
            t.feed(b"\x1b[?1049l");
            assert_eq!(t.screen_text(), "new>", "marked {marked} cols {cols}");
            assert_eq!(t.history(), 7);
            t.feed(b"x");
            assert_eq!(t.screen_text(), "new>x");
        }
    }
}

#[test]
fn growing_the_screen_below_the_cursor_keeps_history_above() {
    for marked in [false, true] {
        for cols in [40, 60] {
            let (mut t, _) = term(40, 5);
            let prompt: &[u8] = if marked { b"\x1b]133;A\x07old>\r\n" } else { b"old>\r\n" };
            for _ in 0..7 { t.feed(prompt); }
            t.feed(b"\x1b[2J\x1b[Hnew>");
            assert_eq!(t.history(), 7);
            t.resize(Size::new(cols, 12));
            assert_eq!(t.screen_text(), "new>", "marked {marked} cols {cols}");
            assert_eq!(t.history(), 7);
            t.feed(b"\r\nnext");
            assert_eq!(t.screen_text(), "new>\nnext");
        }
    }
}

#[test]
fn growing_a_full_screen_still_brings_history_down() {
    let (mut t, _) = term(40, 3);
    t.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
    assert_eq!(t.history(), 2);
    t.resize(Size::new(40, 5));
    assert_eq!(t.screen_text(), "one\ntwo\nthree\nfour\nfive");
    assert_eq!(t.history(), 0);
}

fn wide_cells(t: &Terminal, line: i32) -> String {
    let grid = t.term.grid();
    (0..grid.columns()).map(|c| {
        let cell = &grid[Line(line)][Column(c)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) { '_' }
        else if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { '<' }
        else if cell.flags.contains(Flags::WIDE_CHAR) { 'W' }
        else if cell.c == ' ' { '.' }
        else { cell.c }
    }).collect()
}

#[test]
fn erase_above_includes_first_row_from_second() {
    for row in 0..3 {
        let (mut t, _) = term(5, 3);
        t.feed(format!("abc\r\nabc\r\nabc\x1b[44m\x1b[{};2H\x1b[1J", row + 1).as_bytes());
        for line in 0..3 {
            let expected = if line < row { "....." } else if line == row { "..c.." } else { "abc.." };
            assert_eq!(wide_cells(&t, line), expected, "cursor row {row}");
            for col in 0..5 {
                let grid = t.term.grid();
                assert_eq!(grid[Line(line)][Column(col)].bg == grid.cursor.template.bg, line < row || line == row && col <= 1);
            }
        }
    }
}

#[test]
fn partial_el_ed_keep_wide_pairs_whole() {
    for erase in ["\r\x1b[1K", "\r\x1b[1J", "\x1b[2G\x1b[K", "\x1b[2G\x1b[J", "\x1b[2G\x1b[X", "\r\x1b[X"] {
        let (mut t, _) = term(10, 2);
        t.feed(format!("界\x1b[44m{erase}").as_bytes());
        assert_eq!(wide_cells(&t, 0), "..........", "{erase:?}");
        let grid = t.term.grid();
        for col in 0..2 {
            assert_eq!(grid[Line(0)][Column(col)].bg, grid.cursor.template.bg);
        }
        t.resize(Size::new(5, 2));
        assert_eq!(wide_cells(&t, 0), ".....");
    }
    let (mut t, _) = term(4, 2);
    t.feed("界界\x1b[K".as_bytes());
    assert_eq!(wide_cells(&t, 0), "W_W_");
    t.feed(b"\x1b[J");
    assert_eq!(wide_cells(&t, 0), "W_..");
    t.feed("\r界界\x1b[2G\x1b[2X".as_bytes());
    assert_eq!(wide_cells(&t, 0), "....");
}

#[test]
fn erase_edges_match_whole_pair_removal_for_every_interval() {
    let original = "W_abW_W_cW_";
    for start in 0..original.len() {
        for end in start + 1..=original.len() {
            let (mut t, _) = term(original.len(), 2);
            t.feed(format!("界ab界界c界\x1b[{}G\x1b[{}X", start + 1, end - start).as_bytes());
            let expected: String = original.chars().enumerate().map(|(i, c)| {
                let pair = match c { 'W' => i..i + 2, '_' => i - 1..i + 1, _ => i..i + 1 };
                if pair.start < end && pair.end > start { '.' } else { c }
            }).collect();
            assert_eq!(wide_cells(&t, 0), expected, "{start}..{end}");
        }
    }
}

#[test]
fn row_shifting_never_splits_a_wide_character() {
    let cases: [(&str, &str); 7] = [
        ("\x1b[1;5H\u{cdf7}\x08\x1b[4hXM", ".....XM..."),
        ("\x1b[1;5H\u{cdf7}\x08\x1b[4h\u{cdf7}", ".....W_..."),
        ("\x1b[1;5H\u{cdf7}\x08\x08\x1b[4hXM", "....XMW_.."),
        ("\x1b[1;5H\u{cdf7}\x08\x1b[@", ".........."),
        ("\x1b[1;8H\u{cdf7}\x1b[1;1H\x1b[2@", ".........."),
        ("\x1b[1;5H\u{cdf7}\x1b[1;5H\x1b[X", ".........."),
        ("\x1b[1;5H\u{cdf7}ab\x1b[1;6H\x1b[P", ".....ab..."),
    ];
    for (input, expected) in cases {
        let (mut t, _) = term(10, 2);
        t.feed(input.as_bytes());
        grid::check(&mut t);
        assert_eq!(wide_cells(&t, 0), expected, "{input:?}");
    }
}

#[test]
fn insert_mode_split_then_narrower_screen_keeps_the_cursor_on_a_whole_cell() {
    let (mut t, _) = term(20, 3);
    t.feed("\x1b[1;11H\u{cdf7}\x08\x1b[4hX".as_bytes());
    t.resize(Size::new(12, 3));
    let grid = t.term.grid();
    assert!(!grid[grid.cursor.point].flags.contains(Flags::WIDE_CHAR_SPACER));
    let _ = t.screen_text();
}

#[test]
fn wide_erase_and_resize_invariants() {
    for erase in ["\r\x1b[1K", "\r\x1b[1J", "\x1b[2G\x1b[K", "\x1b[2G\x1b[J", "\x1b[2G\x1b[X"] {
        let input = format!("界{erase}\r\nabc界");
        for step in [1, 3, input.len()] {
            let (mut t, _) = term(4, 4);
            for chunk in input.as_bytes().chunks(step) { t.feed_replay(chunk); }
            grid::check(&mut t);
            for width in [3, 8, 2, 4] {
                t.resize(Size::new(width, 4));
                grid::check(&mut t);
            }
            for keep in [true, false] {
                t.clear_display(keep);
                grid::check(&mut t);
            }
        }
    }
}

#[test]
fn characters_split_across_reads_act_like_whole_reads() {
    let cases: &[&[u8]] = &[
        b"x\xc2\x9b\x1b[210;b",
        b"x\xc2\x9f\x04\x1b[210;b",
        b"x\xc2\xc2\x9b\x1b[5b",
        b"\xc2\x9b\xff\x00\xc2\x9f\x04\x1b[210;b",
        b"\xc2\xa9\xc2\x1b[3b\xc2",
        b"\xd8 \xd8\xd8\xd8\xd8\xd8\xd8\xa5.\xff",
        b"\xf0\x9f\x98\x80.\xff\xe2\x82\xac.\xff",
        b"\xe2\x82\x1b[1m\xe2\x82\xacx\xe2",
    ];
    let make = || Terminal::new(Size::new(61, 20), Options { scrollback: 300, ..Options::default() }, Arc::new(|_| {}));
    for case in cases {
        let mut whole = make();
        whole.feed_replay(case);
        for step in 1..case.len() {
            let mut split = make();
            for chunk in case.chunks(step) { split.feed_replay(chunk); }
            assert_eq!(split.cursor(), whole.cursor(), "{case:02x?} step {step}");
            assert_eq!(split.history(), whole.history(), "{case:02x?} step {step}");
            assert_eq!(split.screen_text(), whole.screen_text(), "{case:02x?} step {step}");
        }
    }
}

#[test]
fn resizing_away_a_wrapped_wide_character_keeps_leading_spacers_at_the_edge() {
    for alt in [false, true] {
        let mut terminal = Terminal::new(Size::new(6, 4), Options { scrollback: 300, ..Options::default() }, Arc::new(|_| {}));
        terminal.feed_replay("abcde界x\x1b[1;1H".as_bytes());
        if alt { terminal.feed_replay(b"\x1b[?1049h"); }
        terminal.resize(Size::new(50, 1));
        if alt { terminal.feed_replay(b"\x1b[?1049l"); }
        grid::check(&mut terminal);
        assert_eq!(terminal.screen_text().trim_end(), "abcde", "alt {alt}");
    }
}

#[test]
fn scrolling_below_a_fixed_top_row_keeps_the_scrolled_view() {
    let scrolls: [(&str, &str); 6] = [
        ("\x1b[2;6r\x1b[6;1H", "\r\nnext"),
        ("\x1b[2;6r\x1b[6;1H", "abcdefghijklmnopqrstuvwxyz"),
        ("\x1b[2;5r", "\x1b[2S"),
        ("\x1b[3;1H", "\x1b[M"),
        ("\x1b[3;1H", "\x1b[2L\x1b[3M"),
        ("\x1b[2;5r\x1b[2;1H", "\x1bM\x1b[T\x1b[L\x1b[2M"),
    ];
    for scrollback in [5, 300] {
        for lines in [10, 40] {
            for (setup, repeated) in scrolls {
                let mut t = Terminal::new(Size::new(20, 6), Options { scrollback, ..Options::default() }, Arc::new(|_| {}));
                for i in 0..lines { t.feed(format!("line{i}\r\n").as_bytes()); }
                t.scroll(Scroll::Delta(4));
                let history = t.history();
                let shown: Vec<_> = (0..4).map(|line| t.line_text(line).0).collect();
                t.feed(setup.as_bytes());
                for _ in 0..1500 { t.feed(repeated.as_bytes()); }
                assert_eq!((t.display_offset(), t.history()), (4, history), "{scrollback} {lines} {setup:?} {repeated:?}");
                assert_eq!((0..4).map(|line| t.line_text(line).0).collect::<Vec<_>>(), shown);
                t.screen_text();
            }
        }
    }
}

#[test]
fn restored_cursor_stays_on_screen_after_alternate_resizes() {
    let (mut t, _) = term(20, 10);
    for i in 0..40 { t.feed(format!("line{i}\r\n").as_bytes()); }
    t.feed(b"\x1b[?1049h");
    t.resize(Size::new(20, 30));
    t.resize(Size::new(20, 10));
    t.feed(b"\x1b[?1049l\x1b8");
    assert_eq!(t.cursor().line, 9);
}

#[test]
fn pending_wraps_do_not_outlive_the_edge_they_were_made_at() {
    let cases: [(&[u8], &[u8]); 4] = [
        (b"abcde\x1b7", b"\x1b8X"),
        (b"\x1b[?1049habcde", b"X"),
        (b"\x1b[?1049habcde\x1b7", b"\x1b8X"),
        (b"\x1b[?1049h\x1b[Habcde\x1b7\x1b[?1049l", b"\x1b[?1049h\x1b[Habcde\x1b8X"),
    ];
    for (before, after) in cases {
        let (mut t, _) = term(5, 3);
        t.feed(before);
        t.resize(Size::new(8, 3));
        t.feed(after);
        assert_eq!(t.screen_text(), "abcdeX", "{before:?}");
        grid::check(&mut t);
    }
}

#[test]
fn a_cluster_does_not_continue_on_the_other_screen() {
    for switch in ["\x1b[?1049h", "\x1b[?1049l"] {
        let (mut t, _) = term(10, 3);
        t.feed(b"\x1b[?2027h");
        if switch.ends_with('l') { t.feed(b"\x1b[?1049h"); }
        t.feed(format!("\x1b[Hx{switch}\x1b[H\x1b[K\x1b[C\u{1f3fd}").as_bytes());
        assert!(t.term.grid()[Line(0)][Column(0)].zerowidth().is_none(), "{switch:?}");
        assert_eq!(wide_cells(&t, 0), ".W_.......", "{switch:?}");
    }
}

#[test]
fn an_alternate_selection_stays_on_its_text_when_the_height_changes() {
    for rows in [4, 9] {
        let (mut t, _) = term(10, 6);
        t.feed(b"\x1b[?1049h\x1b[4;1Hpicked\x1b[6;1H");
        t.start_selection(SelectionType::Simple, Point::new(Line(3), Column(0)), Side::Left);
        t.update_selection(Point::new(Line(3), Column(5)), Side::Right);
        t.resize(Size::new(10, rows));
        assert_eq!(t.selection_text().as_deref(), Some("picked"), "{rows}");
    }
}

#[test]
fn selection_ending_at_a_wrapped_wide_character_copies_it() {
    let select = |t: &mut Terminal, ty, start: (i32, usize), end: (i32, usize)| {
        t.start_selection(ty, Point::new(Line(start.0), Column(start.1)), Side::Left);
        t.update_selection(Point::new(Line(end.0), Column(end.1)), Side::Right);
        let mut cells = String::new();
        t.selected_cells(|cell| cells.push(cell.map_or('\n', |cell| cell.c)));
        assert_eq!(t.selection_text().as_deref(), Some(cells.as_str()));
        cells
    };
    let (mut t, _) = term(5, 4);
    t.feed("zq\r\nabcd界\u{fe0f}x".as_bytes());
    t.start_selection(SelectionType::Simple, Point::new(Line(1), Column(0)), Side::Left);
    t.update_selection(Point::new(Line(1), Column(4)), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("abcd界\u{fe0f}"));
    let (mut t, _) = term(5, 2);
    t.feed("abcd界x\r\nefgh界y\r\nz".as_bytes());
    assert_eq!(t.history(), 3);
    assert_eq!(select(&mut t, SelectionType::Simple, (-3, 1), (-3, 4)), "bcd界");
    assert_eq!(select(&mut t, SelectionType::Simple, (-3, 4), (-3, 4)), "界");
    assert_eq!(select(&mut t, SelectionType::Simple, (-3, 0), (-1, 4)), "abcd界x\nefgh界");
    assert_eq!(select(&mut t, SelectionType::Lines, (0, 0), (0, 4)), "efgh界y\n");
    assert_eq!(select(&mut t, SelectionType::Block, (-3, 3), (-1, 4)), "d界\n\nh界");
    assert_eq!(select(&mut t, SelectionType::Block, (-3, 0), (-2, 4)), "abcd\n界x");
}

#[test]
fn a_wrapped_wide_character_that_is_gone_is_not_replaced_by_its_neighbour() {
    let (mut t, _) = term(5, 3);
    t.feed("abcd界\x1b[2;1H\x1b[2Kq\x1b[1;1H".as_bytes());
    t.start_selection(SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left);
    t.update_selection(Point::new(Line(0), Column(4)), Side::Right);
    assert_eq!(t.selection_text().as_deref(), Some("abcd"));
    let (mut t, _) = term(5, 2);
    t.feed("abcd界\x1b[H\x1bMz".as_bytes());
    assert_eq!(t.buffer_text(), "z\nabcd");
}

#[test]
fn shifting_a_wrapped_row_ends_its_wrap() {
    for shift in ["\x1b[P", "\x1b[@", "\x1b[4h-\x1b[4l"] {
        let (mut t, _) = term(6, 4);
        t.feed(format!("abcdefXY\x1b[H{shift}\x1b[2;1H\x1b[2Knext").as_bytes());
        grid::check(&mut t);
        assert!(t.buffer_text().contains("\nnext"), "{shift:?} {:?}", t.buffer_text());
    }
}

#[test]
fn width_changes_leave_no_split_wide_character_or_inner_wrap_on_either_screen() {
    let (mut t, _) = term(10, 3);
    for _ in 0..4 { t.feed("abc界defghijk界mn界\r\n".as_bytes()); }
    t.feed("\x1b[?1049habc界".as_bytes());
    for width in [4, 10, 3, 7, 2, 10] {
        t.resize(Size::new(width, 3));
        grid::check(&mut t);
    }
    assert_eq!(t.screen_text(), "\n\nab");
    t.feed(b"\x1b[?1049l");
    grid::check(&mut t);
}

#[test]
fn a_pending_wrap_ends_when_its_line_reflows_into_history() {
    let (mut t, _) = term(2, 1);
    t.feed(b"abcd");
    t.resize(Size::new(14, 1));
    assert!(!t.term.grid().cursor.input_needs_wrap);
    t.feed(b"XY");
    grid::check(&mut t);
    assert_eq!(t.buffer_text(), "abcd\nXY");
}

#[test]
fn clearing_the_history_below_a_scrolled_view_renews_every_row() {
    let (mut t, _) = term(4, 2);
    t.feed(b"one\r\ntwo\r\nsix\r\nten");
    t.scroll(Scroll::Top);
    let before = t.row_generations().to_vec();
    t.clear_history();
    assert_eq!(t.display_offset(), 0);
    assert!(before.iter().zip(t.row_generations()).all(|(old, new)| old != new));
}

#[test]
fn moving_back_a_tab_ends_a_pending_wrap() {
    let (mut t, _) = term(10, 2);
    t.feed(b"abcdefghij\x1b[ZX");
    grid::check(&mut t);
    assert_eq!(t.screen_text(), "abcdefghXj");
}

#[test]
fn the_first_resize_of_an_untouched_terminal_equals_one_created_at_that_size() {
    let options = Options { scrollback: 7, ..Options::default() };
    for size in [Size::new(136, 47), Size::new(40, 10)] {
        let (mut resized, _) = term(80, 24);
        resized.set_focus(true);
        resized.set_options(options.clone());
        resized.resize(size);
        let sink: Sink = Arc::new(|_| {});
        let mut created = Terminal::new(size, options.clone(), sink);
        for t in [&mut resized, &mut created] {
            t.feed(b"\x1b[31mred\x1b[0m\tafter tab\r\n\x1b[?1049h\x1b[5;3Halternate\x1b[?1049l");
            for i in 0..60 { t.feed(format!("line {i}\r\n").as_bytes()); }
        }
        assert!(resized.term.is_focused);
        assert_eq!(resized.size(), size);
        assert_eq!(resized.history(), created.history());
        assert_eq!(resized.buffer_text(), created.buffer_text());
        assert_eq!(resized.mode(), created.mode());
        assert_eq!(resized.frame_cursor_selection().0, created.frame_cursor_selection().0);
    }
}

#[test]
fn output_before_the_first_resize_survives_it() {
    for output in [&b"prompt$ "[..], b"\x1b[?2004h", b"\x1b[4mx\r\ny"] {
        let (mut t, _) = term(80, 24);
        t.feed(output);
        let (text, mode, cursor) = (t.screen_text(), t.mode(), t.frame_cursor_selection().0);
        t.resize(Size::new(136, 47));
        assert_eq!((t.screen_text(), t.mode(), t.frame_cursor_selection().0), (text, mode, cursor));
    }
}

#[test]
fn an_unpaired_bracket_selection_is_searched_once_until_something_changes() {
    let (mut t, _) = term(20, 5);
    for i in 0..200 { t.feed(format!("line {i}\r\n").as_bytes()); }
    t.feed(b"end)");
    let at = t.frame_cursor_selection().0;
    let point = t.viewport_point(at.line, at.col - 1);
    t.start_selection(SelectionType::Semantic, point, Side::Left);
    RESOLVED_SELECTIONS.set(0);
    let selected: Vec<_> = (0..5).map(|line| t.selected_columns(line)).collect();
    let range = t.term.selection.as_ref().unwrap().to_range(&t.term).unwrap();
    let expected = Some((range.start.column.0, range.end.column.0));
    assert_eq!(selected[at.line], expected);
    assert_eq!(selected.iter().flatten().count(), 1);
    for _ in 0..3 { t.frame_cursor_selection(); }
    assert_eq!(RESOLVED_SELECTIONS.get(), 1);
    t.scroll(Scroll::Delta(1));
    t.scroll(Scroll::Bottom);
    t.feed(b"\r\nmore");
    assert_eq!(t.selected_columns(at.line - 1), expected);
    assert!(RESOLVED_SELECTIONS.get() > 1);
    t.clear_selection();
    assert!((0..5).all(|line| t.selected_columns(line).is_none()));
}

#[test]
fn a_block_selection_that_covers_no_column_selects_nothing() {
    for column in [7, 3, 0] {
        for (from, to) in [((0, Side::Right), (2, Side::Left)), ((2, Side::Left), (0, Side::Right)), ((1, Side::Right), (1, Side::Left))] {
            let (mut t, _) = term(8, 4);
            t.feed("abcdefgh".repeat(3).as_bytes());
            t.start_selection(SelectionType::Block, Point::new(Line(from.0), Column(column)), from.1);
            t.update_selection(Point::new(Line(to.0), Column(column)), to.1);
            let mut cells = 0;
            t.selected_cells_at(|_| cells += 1);
            let (text, columns) = (t.selection_text(), t.selected_columns(1));
            if from.0 != to.0 {
                assert_eq!((text, cells, columns), (None, 0, None), "{from:?} {to:?} in {column}");
                assert_eq!(t.frame_cursor_selection().1.columns(1), None);
            }
            t.resize(Size::new(5, 4));
            t.selection_text();
        }
    }
}
