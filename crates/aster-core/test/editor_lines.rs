use super::*;

#[test]
fn block_boundaries_survive_split_utf8_dense_runs_and_repeated_edits() {
    let mut text = format!("{}界\n{}{}\nend", "x".repeat(BYTES - 1), "\n".repeat(8192), "é\n".repeat(4096));
    let mut lines = Lines::default();
    lines.update(&text, 0..0, text.len());
    for i in 0..80 {
        let at = if i % 2 == 0 { 0 } else { text.find('界').unwrap() + '界'.len_utf8() };
        let inserted = if i % 3 == 0 { "中\n" } else { "a" };
        text.insert_str(at, inserted);
        lines.update(&text, at..at, inserted.len());
        assert!(lines.0.len() <= text.len().div_ceil(BYTES) * 2);
    }
    let removed = text.find('界').unwrap()..text.find('é').unwrap();
    text.replace_range(removed.clone(), "\n\n");
    lines.update(&text, removed, 2);
    let mut byte = 0;
    for (row, line) in text.split('\n').enumerate() {
        assert_eq!(lines.start(row), byte);
        assert_eq!(lines.row(byte), row);
        assert_eq!(lines.row(byte + line.len()), row);
        byte += line.len() + 1;
    }
    let end = text.len();
    text.clear();
    lines.update(&text, 0..end, 0);
    assert_eq!(lines.len(), 0);
    assert_eq!(lines.start(0), 0);
}
