use super::*;
use crate::{Options, Size};

#[test]
fn narrowing_the_screen_archives_lines_displaced_by_reflow() {
    let mut t = Terminal::new(Size::new(8, 2), Options { scrollback: 1, ..Default::default() }, Arc::new(|_| {}));
    t.archive_limit(1);
    t.feed("аbcdefgh\r\n12345678\r\nend".as_bytes());
    t.resize(Size::new(4, 2));
    let mut text = String::new();
    t.archive_snapshot().reader().read_to_string(&mut text).unwrap();
    text.push_str(&t.buffer_text());
    assert!(text.contains("аbcdefgh\n12345678\nend"), "{text:?}");
}

#[test]
fn evicted_lines_preserve_unicode_and_wrapping_without_sgr_or_alternate_output() {
    let mut t = Terminal::new(Size::new(4, 2), Options { scrollback: 1, ..Default::default() }, Arc::new(|_| {}));
    t.archive_limit(1);
    t.feed(b"\x1b[31mabcdef\r\ng\r\nh\r\ni");
    let mut text = String::new();
    t.archive_snapshot().reader().read_to_string(&mut text).unwrap();
    assert_eq!(text, "abcdef\n");
    t.feed(b"\x1b[?1049hhidden\r\nmore\r\nlines\x1b[?1049l");
    let mut after = String::new();
    t.archive_snapshot().reader().read_to_string(&mut after).unwrap();
    assert_eq!(text, after);
}

#[test]
fn compressed_blocks_round_trip_and_evict_oldest_within_cap() {
    let mut a = Archive { cap: BLOCK * 3, ..Default::default() };
    let mut state = 1u32;
    let bytes: Vec<u8> = (0..BLOCK * 2 + 19).map(|_| { state ^= state << 13; state ^= state >> 17; state ^= state << 5; (state % 95 + 32) as u8 }).collect();
    a.append(std::str::from_utf8(&bytes).unwrap());
    assert_eq!(a.blocks.len(), 2);
    let snapshot = |a: &Archive| Snapshot { blocks: a.blocks.iter().cloned().collect(), tail: a.pending.clone() };
    let mut result = Vec::new();
    snapshot(&a).reader().read_to_end(&mut result).unwrap();
    assert!(result == bytes);
    a.cap = a.blocks[1].cost() + 19;
    a.trim();
    result.clear();
    snapshot(&a).reader().read_to_end(&mut result).unwrap();
    assert_eq!(result.len(), bytes.len() - BLOCK, "stored {}, blocks {}", a.stored, a.blocks.len());
    assert!(result == bytes[BLOCK..]);
}

#[test]
fn history_trim_invalidates_search_and_archives_the_hidden_primary() {
    for alt in [false, true] {
        let mut t = Terminal::new(Size::new(8, 2), Options { scrollback: 5, ..Default::default() }, Arc::new(|_| {}));
        t.archive_limit(1);
        t.feed(b"needle\r\nsecond\r\nlast");
        t.set_search("needle", Default::default()).unwrap();
        assert_eq!(t.search_status().unwrap().count, 1);
        if alt { t.feed(b"\x1b[?1049haux"); }
        let seq = t.seq();
        t.set_options(Options { scrollback: 0, ..Default::default() });
        assert_ne!(seq, t.seq());
        if alt {
            assert!(t.screen_text().contains("aux"));
            t.feed(b"\x1b[?1049l");
        }
        assert_eq!(t.search_status().unwrap().count, 0);
        let mut text = String::new();
        t.archive_snapshot().reader().read_to_string(&mut text).unwrap();
        assert_eq!(text, "needle\n");
    }
}

#[test]
fn archive_survives_reflow_behind_alternate_screen() {
    let mut t = Terminal::new(Size::new(8,2), Options { scrollback: 1, ..Default::default() }, Arc::new(|_| {}));
    t.archive_limit(1);
    t.feed(b"abcdefgh\r\n12345678\r\nend\x1b[?1049h\x1b[Haux");
    t.resize(Size::new(4,2));
    assert!(t.screen_text().contains("aux"));
    t.feed(b"\x1b[?1049l");
    let mut text = String::new();
    t.archive_snapshot().reader().read_to_string(&mut text).unwrap();
    text.push_str(&t.buffer_text());
    assert!(text.contains("abcdefgh\n12345678\nend"), "{text:?}");
}

#[test]
fn shared_feed_compresses_after_the_parser_releases_the_terminal() {
    let mut t = Terminal::new(Size::new(80, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    t.archive_limit(1);
    let shared = crate::FairMutex::new(t);
    let line = "x".repeat(63);
    let bytes = format!("{line}\r\n").repeat(BLOCK/64+1);
    INLINE_COMPRESSION.with(|n| n.set(0));
    for chunk in bytes.as_bytes().chunks(8192) { Terminal::feed_shared(&shared,chunk,|_,_| {}); }
    let snapshot = shared.lock().archive_snapshot();
    let mut text = String::new();
    snapshot.reader().read_to_string(&mut text).unwrap();
    assert_eq!(text.len(),BLOCK);
    assert!(text.lines().all(|l| l == line));
    assert!(shared.lock().archive.stored < BLOCK);
    assert_eq!(INLINE_COMPRESSION.with(|n| n.get()),0);
}

#[test]
fn raw_snapshots_survive_out_of_order_publication_trimming_and_clear() {
    let mut t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    let text = "a".repeat(BLOCK) + &"b".repeat(BLOCK) + "tail";
    t.archive.deferred = Some(0);
    t.archive.append(&text);
    let raw = t.archive.pending_blocks();
    let before = t.archive_snapshot();
    t.archive.publish(&raw[0],Block::compress(&raw[0]));
    let mixed = t.archive_snapshot();
    t.archive.publish(&raw[1],Block::compress(&raw[1]));
    for snap in [before,mixed,t.archive_snapshot()] {
        let mut out = String::new();
        snap.reader().read_to_string(&mut out).unwrap();
        assert_eq!(out,text);
    }
    t.archive.deferred = Some(0);
    t.archive.append(&"x".repeat(5*BLOCK));
    let jobs = t.archive.pending_blocks();
    assert!(t.archive.stored + t.archive.pending.len() <= t.archive.cap);
    assert!(jobs.len() < 5);
    t.archive.clear();
    t.archive.append("new");
    for job in jobs { t.archive.publish(&job,Block::compress(&job)); }
    let mut out = String::new();
    t.archive_snapshot().reader().read_to_string(&mut out).unwrap();
    assert_eq!(out,"new");
}
