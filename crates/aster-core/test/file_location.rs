use super::*;

fn at(line: u32, column: Option<u32>) -> Option<Location> {
    Some(Location { line, column })
}

#[test]
fn colon_positions_are_split_from_the_path() {
    assert_eq!(split("src/main.rs:12"), ("src/main.rs", at(12, None)));
    assert_eq!(split("src/main.rs:12:5"), ("src/main.rs", at(12, Some(5))));
    assert_eq!(split("src/main.rs:12:5:"), ("src/main.rs", at(12, Some(5))));
    assert_eq!(split(r"C:\src\main.rs:3:1"), (r"C:\src\main.rs", at(3, Some(1))));
    assert_eq!(split("C:/src/main.rs:7"), ("C:/src/main.rs", at(7, None)));
}

#[test]
fn parenthesized_positions_are_split_from_the_path() {
    assert_eq!(split(r"src\lib.cs(12)"), (r"src\lib.cs", at(12, None)));
    assert_eq!(split(r"src\lib.cs(12,5)"), (r"src\lib.cs", at(12, Some(5))));
    assert_eq!(split("main.c(12, 5)"), ("main.c", at(12, Some(5))));
}

#[test]
fn drive_letters_zeros_and_words_are_not_positions() {
    assert_eq!(split(r"C:\src\main.rs"), (r"C:\src\main.rs", None));
    assert_eq!(split("C:12"), ("C:12", None));
    assert_eq!(split("main.rs:0"), ("main.rs:0", None));
    assert_eq!(split("main.rs:12:x"), ("main.rs:12:x", None));
    assert_eq!(split("main.rs:+12"), ("main.rs:+12", None));
    assert_eq!(split("Rust_(language)"), ("Rust_(language)", None));
    assert_eq!(split("call (12)"), ("call (12)", None));
    assert_eq!(split("https://a.b:8080"), ("https://a.b:8080", None));
}

#[test]
fn editor_templates_fill_the_path_and_position() {
    let position = at(12, Some(5));
    assert_eq!(
        editor_command("code -g {path}:{line}:{column}", "/w/a.rs", position),
        Some(("code".into(), vec!["-g".into(), "/w/a.rs:12:5".into()]))
    );
    assert_eq!(
        editor_command("vim +{line} {path}", "/w/a.rs", at(3, None)),
        Some(("vim".into(), vec!["+3".into(), "/w/a.rs".into()]))
    );
    assert_eq!(
        editor_command("code -g {path}:{line}:{column}", "/w/a.rs", at(3, None)),
        Some(("code".into(), vec!["-g".into(), "/w/a.rs:3:1".into()]))
    );
}

#[test]
fn editor_templates_drop_position_parts_without_a_position() {
    assert_eq!(
        editor_command("code -g {path}:{line}:{column}", "/w/a.rs", None),
        Some(("code".into(), vec!["-g".into(), "/w/a.rs".into()]))
    );
    assert_eq!(
        editor_command("vim +{line} {path}", "/w/a.rs", None),
        Some(("vim".into(), vec!["/w/a.rs".into()]))
    );
}

#[test]
fn editor_templates_quote_programs_and_append_a_missing_path() {
    assert_eq!(
        editor_command(r#""C:\Program Files\Editor\edit.exe" --wait"#, r"C:\a b\x.txt", None),
        Some((r"C:\Program Files\Editor\edit.exe".into(), vec!["--wait".into(), r"C:\a b\x.txt".into()]))
    );
    assert_eq!(editor_command("   ", "/w/a.rs", None), None);
    assert_eq!(editor_command(r#""""#, "/w/a.rs", None), None);
}
