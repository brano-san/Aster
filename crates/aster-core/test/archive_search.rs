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
    assert!(crate::archive_lines::count(&mut reader, &mut bytes, &matcher, None, &cancel).is_err());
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
            let n = crate::archive_lines::count(&mut reader, &mut buffer, &regex, Some(query.chars().count()), &cancel).unwrap();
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
    assert_eq!(crate::archive_lines::count(&mut reader, &mut buffer, &regex::Regex::new("abc").unwrap(), Some(3), &cancel).unwrap(), None);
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
