use super::*;

fn targets(text: &str) -> Vec<String> {
    find_links(text).into_iter().map(|l| l.target).collect()
}

#[test]
fn urls_stop_at_spaces_quotes_and_trailing_punctuation() {
    assert_eq!(targets("see https://example.com/a?b=1, then"), ["https://example.com/a?b=1"]);
    assert_eq!(targets("(https://en.wikipedia.org/wiki/Rust_(language))."), ["https://en.wikipedia.org/wiki/Rust_(language)"]);
    assert_eq!(targets("\"http://x.io/\""), ["http://x.io/"]);
    assert_eq!(targets("HTTPS://UP.CASE"), ["HTTPS://UP.CASE"]);
    assert!(targets("https:// nothing").is_empty());
}

#[test]
fn windows_and_unix_paths_are_found_at_word_starts() {
    assert_eq!(targets(r"error in C:\src\main.rs:12: oops"), [r"C:\src\main.rs:12"]);
    assert_eq!(targets("open D:/work/file.txt."), ["D:/work/file.txt"]);
    assert_eq!(targets("at /home/me/notes.md and ~/x"), ["/home/me/notes.md", "~/x"]);
    assert!(targets("a/b/c and /x and 3/4").is_empty());
}

#[test]
fn link_positions_are_char_indices() {
    let l = &find_links("日本 https://a.b/c")[0];
    assert_eq!((l.start, l.end), (3, 16));
}

fn local(text: &str) -> Vec<String> {
    find_local_links(text).into_iter().map(|l| l.target).collect()
}

#[test]
fn local_links_add_relative_paths_with_positions() {
    assert_eq!(local("error: src/main.rs:12:5: mismatched types"), ["src/main.rs:12:5"]);
    assert_eq!(local(r"crates\x\y.rs(3,9): warning"), [r"crates\x\y.rs(3,9)"]);
    assert_eq!(local("main.c:7: note"), ["main.c:7"]);
    assert_eq!(local("(see lib.rs:4)."), ["lib.rs:4"]);
    assert_eq!(local(r"at C:\src\main.rs:12 and b.rs:2"), [r"C:\src\main.rs:12", "b.rs:2"]);
}

#[test]
fn local_links_skip_relative_paths_without_positions_and_lookalikes() {
    assert!(local("src/main.rs and notes.txt").is_empty());
    assert!(local("time 12:30:45 ver 1.2:3").is_empty());
    assert!(local("main.rs:0").is_empty());
}

#[test]
fn link_segments_follow_rows_and_wide_cells() {
    let cells = [(0, 6), (0, 7), (0, 8), (0, 9), (1, 0), (1, 2), (1, 3)];
    assert_eq!(segments(&cells, 1, 6), [(0, 7, 10), (1, 0, 3)]);
    assert_eq!(segments(&cells, 0, 2), [(0, 6, 8)]);
}

#[test]
fn tooltip_keeps_both_ends_and_counts_unicode_characters() {
    let prefix = "界".repeat(40);
    let suffix = "🙂".repeat(39);
    assert_eq!(tooltip(&format!("{prefix}X{suffix}")), format!("{prefix}X{suffix}"));
    assert_eq!(tooltip(&format!("{prefix}12{suffix}")), format!("{prefix}…{suffix}"));
}

#[test]
fn relative_paths_trim_long_nested_suffixes_in_one_pass() {
    let line = format!("src/file.rs(2,3){}", ")]}.".repeat(4096));
    TAIL_INPUT.set(0);
    assert_eq!(local(&line), ["src/file.rs(2,3)"]);
    assert!(TAIL_INPUT.get() <= line.len());
}

#[test]
fn local_merge_preserves_absolute_priority_and_character_order() {
    let line = "src/file.rs:4 (/work/one.rs:2) a.rs:1 /src/main.rs:8 界.rs:7";
    let links = find_local_links(line);
    assert_eq!(links.iter().map(|link| link.target.as_str()).collect::<Vec<_>>(),
        ["src/file.rs:4", "/work/one.rs:2", "a.rs:1", "/src/main.rs:8", "界.rs:7"]);
    assert!(links.windows(2).all(|pair| pair[0].end <= pair[1].start));
    assert!(find_local_links("").is_empty());
    assert_eq!(find_local_links("a.rs:1 b.rs:2").len(), 2);
}
