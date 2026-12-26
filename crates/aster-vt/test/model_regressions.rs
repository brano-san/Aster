use super::*;

fn all_lines(t: &Terminal) -> Vec<String> {
    let (mut row, bottom) = t.buffer_lines();
    let mut lines = Vec::new();
    let mut text = String::new();
    while row <= bottom { row = t.read_logical_text(row, &mut text); lines.push(text.trim_end().to_owned()); }
    while lines.last().is_some_and(String::is_empty) { lines.pop(); }
    lines
}

fn plain(cols: usize, rows: usize, scrollback: usize) -> Terminal {
    let mut t = Terminal::new(Size::new(cols, rows), Options { scrollback, ..Options::default() }, Arc::new(|_| {}));
    t.set_cell_pixels(8, 16);
    t.configure_images(true, 4);
    t
}

#[test]
fn image_above_a_cleared_history_survives_a_resize() {
    let mut t = plain(20, 6, 100);
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,c=2,r=5;AQID\x1b\\\r\n\r\n\r\n\r\n");
    t.feed(b"\x1b[3J");
    let cleared = t.visible_images().map(|p| p.row).collect::<Vec<_>>();
    t.resize(Size::new(20, 7));
    let taller = t.visible_images().map(|p| p.row).collect::<Vec<_>>();
    assert_eq!(cleared.len(), taller.len());
}

#[test]
fn timed_publication_changes_the_buffer_version() {
    let mut t = plain(20, 6, 100);
    t.feed(b"old\x1b[?2026h\rnew");
    let version = t.buffer_version();
    t.finish_sync();
    assert!(version != t.buffer_version());
}

#[test]
fn timed_publication_during_a_scan_leaves_no_stale_candidates() {
    use std::sync::atomic::AtomicBool;
    let mut t = plain(20, 6, 100);
    t.feed(b"a here\x1b[?2026h\r\nab here");
    let shared = FairMutex::new(t);
    let once = std::cell::Cell::new(false);
    let find = |query: &'static str| { let once = &once; let shared = &shared; move |line: &str, hit: &mut dyn FnMut(std::ops::Range<usize>)| {
        if !once.replace(true) { shared.lock().finish_sync(); }
        for (i, _) in line.match_indices(query) { hit(i..i + query.len()); }
    } };
    search_index::run_with_lines(&shared, "a", Default::default(), &AtomicBool::new(false), None, Some(&find("a")), |_| {});
    search_index::run_with_lines(&shared, "ab", Default::default(), &AtomicBool::new(false), None, Some(&find("ab")), |_| {});
    let second = shared.lock().search_status().unwrap().count;
    assert_eq!(second, 1);
}

fn finishes(work: impl FnOnce() + Send + 'static) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { work(); let _ = tx.send(()); });
    rx.recv_timeout(std::time::Duration::from_secs(3)).is_ok()
}

fn half_wide(resized: bool) -> (Terminal, u64) {
    let mut t = plain(if resized { 10 } else { 4 }, 4, 10);
    t.feed("\x1b]133;C\x07eab界".as_bytes());
    if resized { t.resize(Size::new(4, 4)); } else { t.feed(b"\x1b[D"); }
    t.feed(b"\x1b]133;D;0\x07");
    let id = t.command_history()[0].id;
    (t, id)
}

#[test]
fn command_search_ends_on_a_split_wide_character() {
    let mut stuck = Vec::new();
    for resized in [false, true] {
        let (t, id) = half_wide(resized);
        if !finishes(move || { let shared = FairMutex::new(t); search_index::run_scoped(&shared, "xyz", Default::default(), &std::sync::atomic::AtomicBool::new(false), Some(id), |_| {}); }) { stuck.push(("worker", resized)); }
        let (mut t, id) = half_wide(resized);
        if !finishes(move || { let mut found = search::Search::for_query(search::compile("xyz", Default::default()).unwrap(), "xyz", Default::default()); found.command = Some(id); t.search = Some(found); t.search_status(); }) { stuck.push(("refresh", resized)); }
    }
    assert!(stuck.is_empty(), "{stuck:?}");
}

#[test]
fn shrinking_keeps_the_cursor_after_the_last_wide_character() {
    let mut bad = Vec::new();
    for text in ["eab界", "ab界界", "界界界", "a界b", "abcdefghijk"] { for (from, to) in (2..13).flat_map(|from| (2..13).map(move |to| (from, to))) {
        let mut t = plain(from, 6, 100);
        t.feed(text.as_bytes());
        t.resize(Size::new(to, 6));
        t.feed(b"Z");
        let line = all_lines(&t).join("|");
        if line != format!("{text}Z") { bad.push(format!("{text} {from} -> {to}: {line:?}")); }
    } }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn an_image_upload_survives_the_publication_of_held_text() {
    let mut lost = Vec::new();
    for clear in ["", "\x1b[2J\x1b[H", "\x1b[?1049l", "\x1bc"] { for end in ["none", "timed", "marked", "marked after an image"] {
        let mut t = plain(20, 6, 100);
        t.feed(b"\x1b[?1049h");
        if end != "none" { t.feed(b"\x1b[?2026h"); }
        if end == "marked after an image" { t.feed(b"\x1b_Ga=q,i=9;\x1b\\"); }
        t.feed(clear.as_bytes());
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=4,c=2,r=2,m=1;AQ\x1b\\");
        match end {
            "timed" => { t.finish_sync(); }
            "none" => {}
            _ => t.feed(b"\x1b[?2026l"),
        }
        t.feed(b"\x1b_Gm=0;ID\x1b\\");
        if t.visible_images().count() != 1 { lost.push((clear, end)); }
    } }
    assert!(lost.is_empty(), "{lost:?}");
}

#[test]
fn an_upload_left_by_a_full_screen_program_ends_with_it() {
    for clear in ["\x1b[?1049l", "\x1b[?2027;1049l", "\x1bc"] { for order in ["CE", "EC", "C"] { for whole in [false, true] {
        let mut t = plain(20, 6, 100);
        t.feed(b"\x1b[?1049h");
        let mut parts = vec!["\x1b[?2026h", "\x1b_Ga=T,f=24,s=1,v=1,i=4,c=2,r=2,m=1;AQ\x1b\\"];
        parts.extend(order.chars().map(|c| if c == 'C' { clear } else { "\x1b[?2026l" }));
        if whole { t.feed(parts.concat().as_bytes()); } else { for part in parts { t.feed(part.as_bytes()); } }
        t.finish_sync();
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=5,c=2,r=2;AQID\x1b\\");
        assert_eq!(t.visible_images().count(), 1, "{clear:?} {order} {whole}");
    } } }
    for clear in ["\x1b[?1049l", "\x1bc"] { for held in [false, true] {
        let mut t = plain(20, 6, 100);
        t.feed(b"\x1b[?1049h");
        let first = b"\x1b_Ga=T,f=24,s=1,v=1,i=4,c=2,r=2,m=1;AQ\x1b\\";
        t.feed(first);
        if held { t.feed(b"\x1b[?2026h"); }
        t.feed(clear.as_bytes());
        if held { t.finish_sync(); }
        assert!(t.graphics.partial.is_none(), "{clear:?} {held}");
        t.feed(b"\x1b[?1049h\x1b[?2026h");
        t.feed(first);
        t.finish_sync();
        t.feed(clear.as_bytes());
        assert!(t.graphics.partial.is_none(), "{clear:?} {held}");
    } }
}

#[test]
fn hostile_input_stays_bounded() {
    let mut t = plain(80, 24, 1000);
    let block = vec![b'A'; 1 << 20];
    for start in [&b"\x1b]2;"[..], b"\x1bP+q", b"\x1bPq", b"\x1b_G", b"\x1b_Ga=T,f=24,s=9,v=9;", b"\x1b]1337;File=inline=1:", b"\x1b]8;;http://"] {
        t.feed(start);
        for _ in 0..6 { t.feed(&block); }
        assert!(t.image_memory() <= 4 << 20);
        t.feed(b"\x1b\\\x18\x1b[0mok");
        assert!(t.title().is_none_or(|title| title.len() < 1 << 16));
    }
    for i in 0..3000u32 { t.feed(format!("\x1b_Ga=T,f=24,s=1,v=1,i={},p={},q=2;AQID\x1b\\", i % 1500 + 1, i).as_bytes()); }
    assert!(t.visible_images().count() <= 1024 && t.image_memory() <= 4 << 20);
    for i in 0..500u32 { t.feed(format!("\x1b]1337;SetUserVar=k{i}=YWI=\x07").as_bytes()); }
    assert!(t.user_vars().len() <= 64);
}

#[test]
fn image_in_the_input_line_moves_the_input_end() {
    let before = [&b"\x1b]133;A\x1b\\"[..], b"1;hi\\", b"xyzebb", b"\x1b]133;B\x07"];
    let after = [&b"abab\t"[..], b"\x1b]1337;File=inline=1:iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\x07"];
    let mut direct = plain(5, 4, 0);
    let shared = crate::FairMutex::new(plain(5, 4, 0));
    for bytes in before { direct.feed(bytes); Terminal::feed_shared(&shared, bytes, |_, _| {}); }
    direct.resize(Size::new(7, 3));
    shared.lock().resize(Size::new(7, 3));
    for bytes in after { direct.feed(bytes); Terminal::feed_shared(&shared, bytes, |_, _| {}); }
    direct.resize(Size::new(4, 5));
    shared.lock().resize(Size::new(4, 5));
    assert_eq!(direct.screen_text(), shared.lock().screen_text());
}

#[test]
fn a_resized_cursor_stays_on_its_cell() {
    let mut bad = Vec::new();
    for (text, up) in [("a界b界cdef", ""), ("abcdefghijk", ""), ("abcdefghijk", "\x1b[A"), ("abcdefghijk", "\x1b[2A")] { for back in 0..8 { for spaces in [0, 2] { for (from, to) in (3..13).flat_map(|from| (3..13).map(move |to| (from, to))) {
        let mut t = plain(from, 8, 100);
        t.feed(&b"\r\n".repeat(7));
        t.feed(text.as_bytes());
        t.feed(&b"  "[..spaces]);
        let under = |t: &Terminal| { let p = t.term.grid().cursor.point; (t.term.grid()[p].c, t.term.grid()[p].flags.contains(Flags::WIDE_CHAR)) };
        let start = t.term.grid().cursor.point;
        t.feed("\x08".repeat(back).as_bytes());
        if t.term.grid().cursor.point.line != start.line || back == 0 { continue; }
        t.feed(up.as_bytes());
        let before = under(&t);
        if before.0 == ' ' { continue; }
        t.resize(Size::new(to, 8));
        if under(&t) != before { bad.push(format!("{text}{up:?} {back} {spaces} {from} -> {to}: {before:?} {:?}", under(&t))); }
    } } } }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn text_inserted_before_a_wide_character_at_the_edge_stays_whole() {
    for (before, inserted, expected) in [("abcd界", "x", "axbcd"), ("abcd界", "xy", "axybcd"), ("ab界界", "é", "aéb界"), ("abc界e", "漢", "a漢bc"), ("界界界", "xyz", "xyz界")] {
        let mut t = Terminal::new(Size::new(6, 2), Options::default(), Arc::new(|_| {}));
        let start = if before.starts_with('a') { "\x1b[1;2H" } else { "\r" };
        t.feed(format!("{before}{start}\x1b[4h{inserted}").as_bytes());
        assert_eq!(t.screen_text().lines().next().unwrap().trim_end(), expected, "{inserted} into {before}");
    }
}

#[test]
fn an_inserted_character_keeps_every_other_character_of_the_row_whole() {
    let mut bad = Vec::new();
    for cols in 4..=8usize { for shape in 0..1u32 << cols {
        let mut row = Vec::new();
        let mut used = 0;
        for i in 0..cols as u32 {
            let wide = shape >> i & 1 == 1;
            if used + 1 + usize::from(wide) > cols { break; }
            used += 1 + usize::from(wide);
            row.push(char::from_u32(if wide { 0x4e00 } else { 0x61 } + i).unwrap());
        }
        let width = |text: &[char]| text.iter().map(|c| 1 + usize::from(!c.is_ascii())).sum::<usize>();
        for at in 0..row.len() { for inserted in ['X', '漢'] {
            let column = width(&row[..at]);
            if column + width(&[inserted]) > cols { continue; }
            let mut expected = [&row[..at], &[inserted], &row[at..]].concat();
            while width(&expected) > cols { expected.pop(); }
            let mut t = Terminal::new(Size::new(cols, 2), Options::default(), Arc::new(|_| {}));
            t.feed(format!("{}\x1b[1;{}H\x1b[4h{inserted}", row.iter().collect::<String>(), column + 1).as_bytes());
            let shown = t.screen_text().lines().next().unwrap().to_owned();
            if shown != expected.iter().collect::<String>() { bad.push(format!("{row:?} {at} {inserted} {shown}")); }
        } }
    } }
    assert!(bad.is_empty(), "{} {:#?}", bad.len(), &bad[..bad.len().min(5)]);
}

#[test]
fn the_row_of_the_cursor_returns_from_the_history_when_rows_below_are_empty() {
    let text: String = "$ ".chars().chain('!'..='f').collect();
    assert_eq!(text.len(), 72);
    for (from, to, below, line) in [(80, 60, 0, 0), (80, 30, 0, 0), (80, 60, 22, 0), (80, 20, 21, -3), (80, 60, 23, -1)] {
        let mut t = plain(from, 24, 100);
        let rows: String = (0..below).map(|i| format!("\r\nrow {i}")).collect();
        t.feed(format!("\x1b]133;A\x07{text}{rows}\x1b[1;6H").as_bytes());
        t.resize(Size::new(to, 24));
        assert_eq!(t.history() as i32, -line, "{to} {below}");
        command_marks::tests::consistent(&mut t);
        let whole: String = t.buffer_text().lines().next().unwrap().into();
        assert_eq!(whole.trim_end(), text, "{to} {below}");
        if line == 0 {
            t.feed(b"Z");
            assert_eq!(t.screen_text().replace('\n', "")[..72], format!("{}Z{}", &text[..5], &text[6..]), "{to} {below}");
        }
    }
}

#[test]
fn a_program_writes_into_the_same_cell_after_the_width_changes() {
    let mut bad = Vec::new();
    for (text, step, from, to, expected) in [("abcd@xxxxx", "\x1b[A\x1b[5G", 5, 4, "abcdZxxxxx"), ("babbcaaccabcbacbcb@xxx", "\x1b[A\x1b[9G", 10, 3, "acbcbZxxx"), ("abcdef", "", 5, 9, "abcdefZ"), ("abcdefgh", "\x1b[2G", 4, 10, "abcdeZgh")] {
        let mut t = plain(from, 12, 100);
        t.feed(b"$ ls\r\n");
        t.feed(text.as_bytes());
        t.feed(step.as_bytes());
        t.resize(Size::new(to, 12));
        t.feed(b"Z");
        let shown = t.screen_text().replace('\n', "");
        if !shown.ends_with(expected) { bad.push(format!("{text} {from} -> {to}: {shown}")); }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_cursor_alone_is_found_without_a_walk_through_the_history() {
    for (checkpoint, limit) in [(false, 20 * 8), (true, 20 * 8 + 600)] {
        let mut t = plain(40, 8, 5000);
        t.feed(&b"line\r\n".repeat(500));
        if checkpoint { t.record_pem_checkpoint(-400, false); }
        t.feed(b"abcdefghijk\x1b[3G");
        t.resize(Size::new(20, 8));
        assert!((1..=limit).contains(&t.marks.reflow_visits), "{checkpoint} {}", t.marks.reflow_visits);
        assert_eq!(t.term.grid().cursor.point.column.0, 2);
    }
}
