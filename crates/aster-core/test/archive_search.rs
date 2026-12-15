use super::*;
use aster_vt::{Options, Size, Terminal};

#[test]
fn archived_search_indexes_multiple_occurrences_and_opens_at_the_matching_line() {
    let mut vt = Terminal::new(Size::new(32, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    vt.archive_limit(1);
    vt.feed(b"no\r\nOLD old\r\nnewer\r\nnow\r\nend");
    let hits = Hits::scan(vt.archive_snapshot(), "old", Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(hits.count, 2);
    vt.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\nend");
    let snapshot = vt.archive_snapshot();
    let excerpt = context(&snapshot, 9).unwrap();
    assert_eq!(excerpt.lines().nth(5), Some("5"));
    assert_eq!(hits.line(0), Some(1));
    assert_eq!(hits.line(1), Some(1));
    assert!(context(&hits.snapshot, 1).unwrap().starts_with("no\nOLD old\nnewer"));
}

#[test]
fn archive_line_bounds_regex_and_never_exports_an_unmasked_tail() {
    use std::io::Read;
    let mut reader = BufReader::new(io::repeat(b'x').take(256 * 1024 * 1024));
    let mut bytes = Vec::new();
    let cancel = AtomicBool::new(false);
    let matcher = regex::Regex::new("x+$").unwrap();
    assert!(crate::archive_lines::count(&mut reader, &mut bytes, &matcher, None, None, &cancel).is_err());
    assert_eq!(bytes.capacity(), 8 * 1024 * 1024);
    let mut output = Vec::new();
    let mask = crate::secret_mask::Patterns::compile(&[]).0;
    assert!(mask.write_redacted(BufReader::new(io::repeat(b'x').take(8 * 1024 * 1024 + 1)), &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn archive_literal_streams_across_utf8_chunks_and_checks_cancel() {
    let source = format!("{}яxxxЯxx Яxx!{}", "z".repeat(65_534), "xxЯ".repeat(20_000));
    let cancel = AtomicBool::new(false);
    let mut buffer = Vec::new();
    for word in [true, false] {
        let options = SearchOptions { whole_word: word, ..Default::default() };
        for query in ["xxx", "яxx", "xxЯ"] {
            let regex = regex::Regex::new(&aster_vt::search::pattern(query, options)).unwrap();
            let mut reader = BufReader::with_capacity(257, source.as_bytes());
            let n = crate::archive_lines::count(&mut reader, &mut buffer, &regex, Some(query.chars().count()), None, &cancel).unwrap();
            assert_eq!(n, Some(regex.find_iter(&source).count()));
            assert!(buffer.capacity() < 200_000);
        }
    }
    struct Interrupt<'a>(&'a AtomicBool, usize);
    impl io::Read for Interrupt<'_> {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            self.1 += 1;
            assert!(self.1 <= 2);
            if self.1 == 2 { self.0.store(true, std::sync::atomic::Ordering::Release); }
            data.fill(b'x');
            Ok(data.len())
        }
    }
    let mut reader = BufReader::new(Interrupt(&cancel, 0));
    assert_eq!(crate::archive_lines::count(&mut reader, &mut buffer, &regex::Regex::new("abc").unwrap(), Some(3), None, &cancel).unwrap(), None);
    assert_eq!(reader.get_ref().1, 2);
}

#[test]
fn archive_hit_index_bounds_repetitive_history() {
    let rows = 8_388_608;
    let mut hits = Hits::default();
    for first in (0..rows).step_by(BLOCK) { hits.add_block(first, &[1; BLOCK]); }
    assert_eq!(hits.lines.len(), 1);
    assert!(matches!(hits.lines[0].counts, Counts::Uniform(1)));
    assert!(hits.lines.capacity() * std::mem::size_of::<Block>() <= 128);
    assert_eq!(hits.count, rows);
    for rank in [0, 255, 256, rows / 2, rows - 1] { assert_eq!(hits.line(rank), Some(rank)); }
    assert_eq!(hits.line(rows), None);
}

#[test]
fn archive_hit_index_skips_empty_blocks_and_locates_large_counts() {
    let mut hits = Hits::default();
    let mut expected = Vec::new();
    for b in 0..7 {
        let mut counts = [0; BLOCK];
        match b {
            0 | 2 => counts.fill(3),
            1 => {}
            3 => counts[255] = 50_000,
            4 => { counts[1] = 255; counts[200] = 17; }
            5 => { counts[0] = 256; counts[10] = 1; }
            _ => counts[0] = 2,
        }
        hits.add_block(b * BLOCK, &counts[..if b == 6 { 1 } else { BLOCK }]);
        for (i, n) in counts.into_iter().enumerate() { expected.extend(std::iter::repeat_n(b * BLOCK + i, n)); }
    }
    assert_eq!(hits.count, expected.len());
    for (i, line) in expected.into_iter().enumerate() { assert_eq!(hits.line(i), Some(line)); }
    assert_eq!(hits.line(hits.count), None);
}

#[test]
fn archive_context_keeps_target_before_and_after_oversized_neighbors() {
    use crate::archive_lines::LIMIT;
    let huge = "x".repeat(LIMIT);
    assert_eq!(read_context(format!("{huge}\nlast\nhit\n").as_bytes(), 2).unwrap(), "last\nhit\n");
    assert_eq!(read_context(format!("hit\n{huge}\n").as_bytes(), 0).unwrap(), "hit\n");
    assert!(read_context(huge.as_bytes(), 0).is_err());
    let exact = &huge[1..];
    let full = read_context(format!("a\n{exact}\nb\n").as_bytes(), 1).unwrap();
    assert_eq!(full.len(), LIMIT);
    assert_eq!(full.trim_end(), exact);
    assert_eq!(read_context(format!("a\n{exact}").as_bytes(), 1).unwrap(), full);
}

#[test]
fn archive_index_measures_distributions() {
    use std::mem::{size_of, size_of_val};
    let mut sizes = Vec::new();
    for pair in [(1, 1), (256, 1), (1, 256)] {
        let mut hits = Hits::default();
        let mut counts = [0; BLOCK];
        counts[0] = pair.0;
        counts[255] = pair.1;
        for i in 0..32768 {
            hits.add_block(i * BLOCK, &counts);
        }
        let mut bytes = hits.lines.capacity() * size_of::<Block>();
        for block in &hits.lines {
            bytes += match &block.counts {
                Counts::Uniform(_) | Counts::Single(_) | Counts::Pair { .. } => 0,
                Counts::Indexed(index) => size_of_val(&**index) + size_of_val(&*index.ends)
                    + index.packed.as_ref().map_or(0, |bytes| size_of_val(&**bytes)),
                Counts::Packed(data) => size_of_val(&**data),
                Counts::Wide(data) => size_of_val(&**data),
            };
        }
        assert_eq!(hits.line(0), Some(0));
        assert_eq!(hits.line(pair.0), Some(255));
        assert_eq!(hits.line(hits.count - 1), Some(8_388_607));
        sizes.push(bytes);
    }
    assert!(size_of::<Block>() <= 32);
    assert_eq!(sizes, [32768 * size_of::<Block>(); 3]);
}

#[test]
fn sparse_and_overflow_archive_ranks_match_dense_counts() {
    for active in [2, 3, 10, 15, 20, 128, 255, 256] {
        let mut counts = [0; BLOCK];
        let mut hits = Hits::default();
        for index in 0..active { counts[(index * 17) % BLOCK] = if index % 12 == 0 { 257 } else { 2 }; }
        hits.add_block(0, &counts);
        let tail = [1000; 7];
        hits.add_block(BLOCK, &tail);
        let mut rank = 0;
        for (index, &count) in tail.iter().enumerate().rev() {
            rank += count;
            assert_eq!(hits.line(hits.count - rank), Some(BLOCK + index));
        }
        let mut rank = 0;
        for (line, count) in counts.into_iter().enumerate() {
            if count == 0 { continue; }
            assert_eq!(hits.line(rank), Some(line));
            rank += count;
            assert_eq!(hits.line(rank - 1), Some(line));
        }
    }
}

#[test]
fn empty_search_releases_the_snapshot_even_when_the_archive_is_replaced() {
    use std::io::Read;
    let mut vt = Terminal::new(Size::new(32, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    vt.archive_limit(1);
    vt.feed(&b"123456789012345\r\n".repeat(4098));
    let snapshot = vt.archive_snapshot();
    let mut bytes = Vec::new();
    snapshot.reader().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes.len(), 65552);
    let hits = Hits::scan(snapshot, "missing", Default::default(), &AtomicBool::new(false)).unwrap();
    vt.archive_limit(0);
    assert_eq!(hits.count, 0);
    assert_eq!(std::io::copy(&mut hits.snapshot.reader(), &mut std::io::sink()).unwrap(), 0);
}

#[test]
fn archive_reveal_seeks_and_cancels() {
    let mut vt = Terminal::new(Size::new(80, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    vt.archive_limit(8);
    vt.feed(format!("{}\r\n", "a".repeat(78)).repeat(8000).as_bytes());
    vt.feed(b"target\r\nnext\r\nlast\r\n");
    let snapshot = vt.archive_snapshot();
    let calls = std::cell::Cell::new(0);
    let text = context_cancellable(&snapshot, 8000, || {
        calls.set(calls.get() + 1);
        calls.get() > 40
    }).unwrap();
    assert_eq!(text.lines().nth(5), Some("target"));
    assert_eq!(text.lines().last(), Some("next"));
    assert!(context_cancellable(&snapshot, 8000, || true).is_err());
    assert_eq!(context(&snapshot, 0).unwrap(), context(&snapshot, 5).unwrap());
    assert!(context(&snapshot, 9000).unwrap().is_empty());
}

#[test]
fn short_archive_lines_match_regex_at_every_buffer_boundary() {
    let cancel = AtomicBool::new(false);
    let input = "aaaAaA\n\nKKk\nTASK Task task\nend";
    for exact in [true, false] {
        let options = SearchOptions { case_sensitive: exact, ..Default::default() };
        for query in ["aa", "k", "task", "end"] {
            let regex = regex::Regex::new(&aster_vt::search::pattern(query, options)).unwrap();
            for size in 1..=input.len() {
                let mut reader = BufReader::with_capacity(size, input.as_bytes());
                let mut bytes = Vec::new();
                for line in input.lines() {
                    let actual = crate::archive_lines::count(&mut reader, &mut bytes, &regex, Some(query.len()), Some((query.as_bytes(), exact)), &cancel).unwrap();
                    assert_eq!(actual, Some(regex.find_iter(line).count()));
                }
                assert_eq!(crate::archive_lines::count(&mut reader, &mut bytes, &regex, None, None, &cancel).unwrap(), None);
            }
        }
    }
}
