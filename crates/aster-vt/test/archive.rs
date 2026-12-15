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

#[test]
fn total_diagnostic_counts_plain_output_and_split_scroll() {
    let mut counts = Vec::new();
    for (size,byte) in [(Size::new(400,160),b'M'),(Size::new(240,100),b'S'),(Size::new(400,160),b'm')] {
        let mut t = Terminal::new(size,Default::default(),Arc::new(|_| {}));
        t.archive_limit(1);
        let shared = crate::FairMutex::new(t);
        let (send,recv) = std::sync::mpsc::sync_channel(512);
        let mut calls = 0;
        let mut batches = 0;
        let data = [byte;8192];
        let mut left = &data[..];
        while !left.is_empty() {
            left = &left[shared.lock().archive.batch_len(left,size)..];
            batches += 1;
        }
        Terminal::feed_shared(&shared,&data,|chunk,tail| {
            calls += 1;
            assert!(tail.is_empty());
            let _ = send.try_send(chunk.to_vec());
        });
        counts.push((batches,calls));
        assert_eq!(recv.try_recv().unwrap(),data);
        Terminal::feed_shared(&shared,b"\x1b[10",|_,_| {});
        let scroll = b"0S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100S\x1b[100Sx";
        assert!(shared.lock().archive.batch_len(scroll,size) < scroll.len());
        let mut records = Vec::new();
        Terminal::feed_shared(&shared,scroll,|chunk,_| records.push(chunk.to_vec()));
        assert_eq!(records,[scroll.as_slice()]);
    }
    assert_eq!(counts,[(1,1);3]);
}

#[test]
fn total_diagnostic_consumer_can_take_the_terminal_and_sees_only_clean_output() {
    let mut t = Terminal::new(Size::new(400,160),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    t.protect_input(b"hidden");
    let shared = crate::FairMutex::new(t);
    let mut data = b"hidden\r\n\x1b]133;A\x07".to_vec();
    data.extend(b"\x1b[2S".repeat(12));
    data.extend_from_slice(b"visible");
    let mut records = Vec::new();
    Terminal::feed_shared(&shared,&data,|chunk,tail| {
        let t = shared.try_lock_unfair().expect("consumer runs outside the parser");
        assert_eq!(t.diagnostic_tail(),tail);
        records.push(chunk.to_vec());
    });
    let mut reference = Terminal::new(Size::new(400,160),Default::default(),Arc::new(|_| {}));
    reference.protect_input(b"hidden");
    assert_eq!(records,[reference.feed_session_output(&data).as_ref()]);
    assert!(records[0].starts_with(b"<secret>"));
}

#[test]
fn total_bulk_eviction_keeps_compression_off_the_caller() {
    use std::{cell::Cell,rc::Rc};
    let mut t = Terminal::new(Size::new(16,2),Options { scrollback:100_000,..Default::default() },Arc::new(|_| {}));
    t.archive_limit(8);
    let line = "abcdefghijklmno";
    t.feed(format!("{line}\r\n").repeat(100_001).as_bytes());
    assert_eq!(t.history(),100_000);
    let called = Rc::new(Cell::new(0));
    let observed = called.clone();
    ON_COMPRESS.set(Some(Box::new(move || observed.set(1))));
    t.set_options(Options { scrollback:100,..Default::default() });
    ON_COMPRESS.take();
    assert_eq!(called.get(),0);
    let snapshot = t.archive_snapshot();
    let mut out = String::new();
    snapshot.reader().read_to_string(&mut out).unwrap();
    assert_eq!(out.len(),99_900 * 16);
    assert!(out.lines().all(|s| s == line));
    t.feed(b"next\r\n");
    t.set_options(Options { scrollback:1000,..Default::default() });
    t.feed(&b"more\r\n".repeat(1200));
    assert!(t.screen_text().contains("more"));
}

#[test]
fn total_overflow_does_not_compress_inside_the_parser() {
    let mut t = Terminal::new(Size::new(16,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    let shared = Arc::new(crate::FairMutex::new(t));
    let reader = shared.clone();
    ON_COMPRESS.set(Some(Box::new(move || {
        assert!(reader.try_lock_unfair().is_some());
    })));
    Terminal::with_archive_batch(&shared,|t| t.archive.append(&"x".repeat(6*BLOCK)));
    assert_eq!(archived_bytes(&shared).len(),6*BLOCK);
}

#[test]
fn total_archive_identity_survives_appends_but_not_clears_or_replacement() {
    let mut t = Terminal::new(Size::new(16,2),Options { scrollback:0,..Default::default() },Arc::new(|_| {}));
    t.archive_limit(1);
    for reset in [b"\x1b[3J".as_slice(),b"\x1bc",b""] {
        t.feed(b"needle\r\nmore\r\nlast\r\n");
        let before = t.archive_snapshot();
        let generation = t.archive_generation();
        assert_eq!(before.generation(),generation);
        t.feed(b"tail\r\n");
        assert_eq!(t.archive_generation(),generation);
        if reset.is_empty() { t.archive_limit(0); t.archive_limit(1); } else { t.feed(reset); }
        assert_ne!(t.archive_generation(),generation);
        assert!(t.archive_snapshot().is_empty());
        assert!(!before.is_empty());
    }
}

#[test]
fn total_detached_rows_are_masked_in_order_before_and_after_publication() {
    let mut t = Terminal::new(Size::new(16,2),Default::default(),Arc::new(|_| {}));
    t.archive_limit(1);
    t.archive.append("first\n");
    t.feed(b"secret-value\r\nvisible\r\nlast\r\n");
    t.protect_input(b"secret-value");
    let store = t.archive.store.clone();
    store.lock().unwrap().running = true;
    t.set_options(Options { scrollback:0,..Default::default() });
    assert!(store.lock().unwrap().queued >= 32 * std::mem::size_of::<Cell>());
    t.archive.append("after\n");
    let before = t.archive_snapshot();
    let mut next = t.next_session(Default::default(),Arc::new(|_| {}),None);
    Store::drain(&store);
    assert_eq!(store.lock().unwrap().queued,0);
    for snapshot in [before,next.archive_snapshot()] {
        let mut out = String::new();
        snapshot.reader().read_to_string(&mut out).unwrap();
        assert_eq!(out,"first\n<secret>\nvisible\nafter\n");
    }
    next.clear_history();
    assert!(next.archive_snapshot().is_empty());
}

#[test]
fn total_line_seek_skips_prefix_and_counts_from_trimmed_front() {
    use std::io::BufRead;
    let mut a = Archive { cap:4*BLOCK,..Default::default() };
    let block = "0123456789abcde\n".repeat(BLOCK/16);
    for _ in 0..16 { a.append(&block); }
    a.append("last\ntail");
    let snapshot = a.store.lock().unwrap().snapshot();
    let line = 16 * (BLOCK/16)-1;
    DECODED.set(0);
    DECODERS.set(0);
    let mut reference = io::BufReader::new(snapshot.reader());
    for _ in 0..line { reference.skip_until(b'\n').unwrap(); }
    let mut expected = String::new();
    reference.read_to_string(&mut expected).unwrap();
    assert_eq!(DECODED.get(),16);
    assert_eq!(DECODERS.get(),1);
    DECODED.set(0);
    let mut actual = String::new();
    snapshot.reader_from_line(line).read_to_string(&mut actual).unwrap();
    assert_eq!(actual,expected);
    assert_eq!(DECODED.get(),1);
    let mut store = a.store.lock().unwrap();
    store.cap = store.blocks[0].cost() + store.pending.len();
    store.trim();
    let trimmed = store.snapshot();
    assert_eq!(trimmed.blocks.len(),1);
    for (line,expected) in [(BLOCK/16,"last\ntail"),(BLOCK/16+1,"tail"),(usize::MAX,"")] {
        actual.clear();
        trimmed.reader_from_line(line).read_to_string(&mut actual).unwrap();
        assert_eq!(actual,expected);
    }
}

#[test]
fn total_seek_handles_continuations_raw_tail_and_mid_read_cancel() {
    let mut a = Archive { cap:4*BLOCK, deferred:true,..Default::default() };
    let input = "x".repeat(BLOCK-3) + "\nyz" + &"q".repeat(BLOCK*2) + "\ntail";
    a.append(&input);
    let read = |s: Snapshot| {
        let mut line = String::new();
        s.reader_from_line(1).read_to_string(&mut line).unwrap();
        assert_eq!(line,input[BLOCK-2..]);
        let cancel = std::cell::Cell::new(false);
        let mut reader = s.reader_from_line_cancellable(1,|| cancel.get());
        let mut first = [0;16];
        assert_eq!(reader.read(&mut first).unwrap(),2);
        cancel.set(true);
        assert!(reader.read(&mut first).is_err());
        let checks = std::cell::Cell::new(0);
        let mut skip = s.reader_from_line_cancellable(1,|| {
            checks.set(checks.get()+1);
            checks.get() > 2
        });
        assert!(skip.read(&mut [0;2]).is_err());
    };
    read(a.store.lock().unwrap().snapshot());
    Store::drain(&a.store);
    read(a.store.lock().unwrap().snapshot());
}

#[test]
fn snapshot_releases_detached_rows_after_compression() {
    let mut t = Terminal::new(Size::new(120,2),Options { scrollback:25_000,..Default::default() },Arc::new(|_| {}));
    t.archive_limit(8);
    t.feed(b"needle\r\n");
    t.feed(&b"data\r\n".repeat(25_000));
    let store = t.archive.store.clone();
    store.lock().unwrap().running = true;
    t.set_options(Options { scrollback:0,..Default::default() });
    let snapshot = t.archive_snapshot();
    let pages: Vec<_> = snapshot.blocks.iter().filter_map(|b| {
        let state = b.page.as_ref()?.lock().unwrap();
        if let PageState::Rows(page) = &*state { Some(Arc::downgrade(page)) } else { None }
    }).collect();
    let bytes = || pages.iter().filter_map(|p| p.upgrade()).map(|p| p.bytes()).sum::<usize>();
    let original = bytes();
    assert_eq!(original,25_000*(std::mem::size_of::<Row<Cell>>()+120*std::mem::size_of::<Cell>()));
    let mut first = snapshot.reader();
    let mut prefix = [0;7];
    first.read_exact(&mut prefix).unwrap();
    assert_eq!(&prefix,b"needle\n");
    Store::drain(&store);
    assert_eq!(bytes(),0);
    t.clear_history();
    let mut rest = String::new();
    first.read_to_string(&mut rest).unwrap();
    assert_eq!(rest,"data\n".repeat(24_999));
    rest.clear();
    snapshot.reader_from_line(24_999).read_to_string(&mut rest).unwrap();
    assert_eq!(rest,"data\n");
}

#[test]
fn no_eviction_defers_pending_work_until_batch_end() {
    let mut a = Archive { cap:4*BLOCK,deferred:true,..Default::default() };
    let t = Terminal::new(Size::new(8,2),Default::default(),Arc::new(|_| {}));
    a.append(&"ab\nж".repeat(BLOCK/5+1));
    let before = a.store.lock().unwrap().snapshot();
    let mut expected = Vec::new();
    before.reader_from_line(17).read_to_end(&mut expected).unwrap();
    a.evicted(&t.term,0,None);
    assert!(!a.store.lock().unwrap().running);
    a.deferred = false;
    a.evicted(&t.term,0,None);
    let after = a.store.lock().unwrap().snapshot();
    assert!(after.blocks[0].compressed);
    let mut actual = Vec::new();
    after.reader_from_line(17).read_to_end(&mut actual).unwrap();
    assert_eq!(actual,expected);
}

fn queued_history() -> Terminal {
    let mut t = Terminal::new(Size::new(120,2),Options { scrollback:2500,..Default::default() },Arc::new(|_| {}));
    t.archive_limit(8);
    t.feed(&b"data\r\n".repeat(2501));
    t
}

#[test]
fn snapshot_survives_owner_change_before_drain_upgrade() {
    let shared = Arc::new(crate::FairMutex::new(queued_history()));
    let other = shared.clone();
    let (send,recv) = std::sync::mpsc::channel();
    BEFORE_DRAIN.set(Some(Box::new(move || {
        let mut t = other.lock();
        t.set_options(Options {scrollback:0,..Default::default()});
        send.send(t.archive_snapshot()).unwrap();
        t.clear_history();
    })));
    Terminal::with_archive_batch(&shared,|t| t.archive.append(&"x".repeat(BLOCK)));
    let snapshot = recv.recv().unwrap();
    let pages = snapshot.blocks.iter().filter_map(|b| b.page.as_ref()).collect::<Vec<_>>();
    assert!(pages.len()>2);
    assert!(pages.iter().all(|p| matches!(*p.lock().unwrap(),PageState::Packed(_))));
    let mut text = String::new();
    snapshot.reader().read_to_string(&mut text).unwrap();
    assert_eq!(text,"x".repeat(BLOCK)+&"data\n".repeat(2500));
}

#[test]
fn discarded_archive_stops_compressing_without_snapshots() {
    for keep in [true,false] {
        let mut t = queued_history();
        let store = t.archive.store.clone();
        store.lock().unwrap().running = true;
        t.set_options(Options {scrollback:0,..Default::default()});
        let snapshot = keep.then(|| t.archive_snapshot());
        let count = store.lock().unwrap().staged.len();
        assert!(count>2);
        ON_COMPRESS.set(Some(Box::new(move || t.archive_limit(0))));
        COMPRESSIONS.set(0);
        Store::drain(&store);
        assert_eq!(COMPRESSIONS.get(),if keep { count } else { 1 });
        assert!(!store.lock().unwrap().running);
        if let Some(snapshot) = snapshot {
            let mut text = String::new();
            snapshot.reader().read_to_string(&mut text).unwrap();
            assert_eq!(text,"data\n".repeat(2500));
        }
    }
}

#[test]
fn failed_spawn_uses_backup_without_next_output() {
    let mut t = queued_history();
    FAIL_SPAWN.set(true);
    t.set_options(Options {scrollback:0,..Default::default()});
    let store = t.archive.store.lock().unwrap();
    let space = store.space.clone();
    let (store,_) = space.wait_timeout_while(store,std::time::Duration::from_secs(10),|s| s.running).unwrap();
    assert!(!store.running && store.staged.is_empty());
    assert!(!store.blocks.is_empty());
}

#[test]
fn packed_early_pages_stream_one_part_at_a_time_with_one_decoder() {
    let mut snapshot = Snapshot::default();
    for i in 1..=16 {
        let parts = Arc::from([Block::compress(b"start\n"),Block::compress(b"end\n")]);
        snapshot.blocks.push(Block {
            data:Arc::default(), page:Some(Arc::new(Mutex::new(PageState::Packed(parts)))),
            compressed:false, previous_tail:0, lines:2*i, ends_line:true,
        });
    }
    DECODERS.set(0);
    DECODED.set(0);
    let cancel = std::cell::Cell::new(false);
    let mut stream = snapshot.reader_from_line_cancellable(0,|| cancel.get());
    stream.read_exact(&mut [0]).unwrap();
    assert_eq!(DECODED.get(),1);
    cancel.set(true);
    assert!(stream.read(&mut [0]).is_err());
    assert_eq!(DECODED.get(),1);
    cancel.set(false);
    let mut rest = String::from("s");
    stream.read_to_string(&mut rest).unwrap();
    assert_eq!(rest,"start\nend\n".repeat(16));
    assert_eq!(DECODED.get(),32);
    assert_eq!(DECODERS.get(),1);
    rest.clear();
    snapshot.reader_from_line(31).read_to_string(&mut rest).unwrap();
    assert_eq!(rest,"end\n");
    assert_eq!(DECODED.get(),34);
}

#[test]
fn raw_archive_skips_empty_locks_and_counts_each_sealed_block_once() {
    let mut t = Terminal::new(Size::new(80,24),Options {scrollback:100_000,..Default::default()},Arc::new(|_| {}));
    t.archive_limit(16);
    let shared = crate::FairMutex::new(t);
    let rows = ("x".repeat(79)+"\r\n").repeat(1000);
    EMPTY_LOCKS.set(0);
    LINE_SCANS.set(0);
    SEALED.set(0);
    COMPRESSIONS.set(0);
    for _ in 0..200 { Terminal::feed_shared(&shared,rows.as_bytes(),|_,_| {}); }
    assert_eq!(EMPTY_LOCKS.get(),0);
    assert_eq!(SEALED.get(),(200_001-100_000-24)*80/BLOCK);
    assert_eq!(LINE_SCANS.get(),SEALED.get());
    assert_eq!(COMPRESSIONS.get(),SEALED.get());
}
