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
    let mut a = a.store.lock().unwrap();
    assert_eq!(a.blocks.len(), 2);

    let mut result = Vec::new();
    a.snapshot().reader().read_to_end(&mut result).unwrap();
    assert!(result == bytes);
    a.cap = a.blocks[1].cost() + 19;
    a.trim();
    result.clear();
    a.snapshot().reader().read_to_end(&mut result).unwrap();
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
    let shared = Arc::new(crate::FairMutex::new(t));
    let line = "x".repeat(63);
    let bytes = format!("{line}\r\n").repeat(BLOCK/64+1);
    let (tx,rx) = std::sync::mpsc::channel();
    let reader = shared.clone();
    ON_COMPRESS.set(Some(Box::new(move || {
        std::thread::spawn(move || {
            let t = reader.try_lock_unfair().expect("unlocked during compression");
            tx.send(t.archive_snapshot()).unwrap();
        }).join().unwrap();
    })));
    for chunk in bytes.as_bytes().chunks(8192) { Terminal::feed_shared(&shared,chunk,|_,_| {}); }
    let snapshot = shared.lock().archive_snapshot();
    let mut text = String::new();
    snapshot.reader().read_to_string(&mut text).unwrap();
    assert_eq!(text.len(),BLOCK);
    assert!(text.lines().all(|l| l == line));
    assert!(shared.lock().archive.store.lock().unwrap().stored < BLOCK);
    let mut before = String::new();
    rx.try_recv().unwrap().reader().read_to_string(&mut before).unwrap();
    assert_eq!(before,text);
}

#[test]
fn raw_snapshots_survive_out_of_order_publication_trimming_and_clear() {
    let mut t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    let text = "a".repeat(BLOCK) + &"b".repeat(BLOCK) + "tail";
    t.archive.deferred = true;
    t.archive.append(&text);
    let mut raw = t.archive.pending_blocks();
    let store = t.archive.store.clone();
    let before = t.archive_snapshot();
    let block = Block::compress(&raw[1]);
    store.lock().unwrap().publish(raw.pop().unwrap(),block);
    let mixed = t.archive_snapshot();
    let block = Block::compress(&raw[0]);
    store.lock().unwrap().publish(raw.pop().unwrap(),block);
    for snap in [before,mixed,t.archive_snapshot()] {
        let mut out = String::new();
        snap.reader().read_to_string(&mut out).unwrap();
        assert_eq!(out,text);
    }
    t.archive.deferred = true;
    t.archive.append(&"x".repeat(5*BLOCK));
    let jobs = t.archive.pending_blocks();
    assert_eq!(jobs.len(),MAX_STAGED);
    let before = t.archive_snapshot();
    let mut bytes = Vec::new();
    before.reader().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes.len(),text.len()+5*BLOCK);
    t.archive.clear();
    t.archive.append("new");
    for job in jobs { let block = Block::compress(&job); store.lock().unwrap().publish(job,block); }
    let mut out = String::new();
    t.archive_snapshot().reader().read_to_string(&mut out).unwrap();
    assert_eq!(out,"new");
}

fn archived_bytes(shared: &crate::FairMutex<Terminal>) -> Vec<u8> {
    let mut bytes = Vec::new();
    shared.lock().archive_snapshot().reader().read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn round1_archive_retention_is_independent_of_feed_boundaries() {
    let lines = 5120;
    let input = format!("{}\r\n","x".repeat(255)).repeat(lines + 63);
    let commands = b"\x1b[32S".repeat(lines/32);
    let expected = format!("{}\n","x".repeat(255)).repeat(lines);
    for chunk in [0,5,commands.len()] {
        let mut t = Terminal::new(Size::new(256,64),Options { scrollback: lines,..Default::default() },Arc::new(|_| {}));
        t.feed(input.as_bytes());
        t.archive_limit(1);
        let shared = crate::FairMutex::new(t);
        if chunk == 0 { shared.lock().feed(&commands); }
        else { for bytes in commands.chunks(chunk) { Terminal::feed_shared(&shared,bytes,|_,_| {}); } }
        let bytes = archived_bytes(&shared);
        {
            let t = shared.lock();
            let store = t.archive.store.lock().unwrap();
            assert!(store.staged.is_empty() && store.stored + store.pending.len() <= store.cap);
        }
        assert_eq!(bytes.len(),expected.len(),"{chunk}");
        assert_eq!(bytes,expected.as_bytes());
    }
}

#[test]
fn round1_archive_job_follows_the_moved_owner() {
    let mut t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    t.archive.deferred = true;
    t.archive.append(&"x".repeat(BLOCK));
    let jobs = t.archive.pending_blocks();
    let store = t.archive.store.clone();
    let before = t.archive_snapshot();
    let next = t.next_session(Default::default(),Arc::new(|_| {}),None);
    for job in jobs { let block = Block::compress(&job); store.lock().unwrap().publish(job,block); }
    let state = next.archive.store.lock().unwrap();
    assert!(state.stored > 0 && state.stored < BLOCK && state.staged.is_empty());
    assert_eq!(before.blocks[0].data.len(),BLOCK);
}

#[test]
fn round1_archive_sealing_moves_the_pending_buffer() {
    let mut a = Archive { cap:4*BLOCK, deferred:true,..Default::default() };
    a.append(&"x".repeat(BLOCK-1));
    let ptr = a.store.lock().unwrap().pending.as_ptr();
    a.append("x");
    assert_eq!(a.pending_blocks()[0].as_ptr(),ptr);
}

#[test]
fn round1_archive_final_charge_does_not_evict_for_a_temporary_block() {
    let mut t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    let mut state = 1u32;
    let input: String = (0..4*BLOCK).map(|_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state%95+32) as u8 as char
    }).collect();
    t.archive.cap = 5*BLOCK;
    t.archive.append(&input);
    let used = t.archive.store.lock().unwrap().stored;
    t.archive.cap = used + BLOCK/2;
    let shared = Arc::new(crate::FairMutex::new(t));
    let reader = shared.clone();
    let (tx,rx) = std::sync::mpsc::channel();
    ON_COMPRESS.set(Some(Box::new(move || {
        std::thread::spawn(move || {
            let mut t = reader.try_lock_unfair().unwrap();
            let next = t.next_session(Default::default(),Arc::new(|_| {}),None);
            tx.send(next).unwrap();
        }).join().unwrap();
    })));
    Terminal::with_archive_batch(&shared,|t| t.archive.append(&"x".repeat(BLOCK)));
    let next = rx.try_recv().unwrap();
    let mut bytes = Vec::new();
    next.archive_snapshot().reader().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes.len(),5*BLOCK);
    assert!(bytes.starts_with(input.as_bytes()));
    let store = next.archive.store.lock().unwrap();
    assert!(store.staged.is_empty() && store.stored <= store.cap);
}
