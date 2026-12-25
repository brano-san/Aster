use super::*;

fn spans(q: &str, text: &str) -> Vec<String> {
    fuzzy(q, text).expect("a match").ranges.into_iter().map(|r| text[r].to_owned()).collect()
}

fn score(q: &str, text: &str) -> i32 {
    fuzzy(q, text).map_or(i32::MIN, |m| m.score)
}

#[test]
fn letters_match_in_order_with_gaps_and_ignore_case() {
    assert!(fuzzy("ntb", "New tab").is_some());
    assert!(fuzzy("NEWTAB", "new tab").is_some());
    assert!(fuzzy("tsb", "Toggle Subfolders").is_some());
    assert_eq!(fuzzy("bat", "New tab"), None, "letters must keep their order");
    assert_eq!(fuzzy("xyz", "New tab"), None);
    assert_eq!(fuzzy("tabs", "tab"), None);
    assert_eq!(fuzzy("", "anything"), Some(Match { score: 0, ranges: Vec::new() }));
    assert_eq!(fuzzy("  new  tab ", "New tab").map(|m| m.score), fuzzy("newtab", "New tab").map(|m| m.score));
}

#[test]
fn highlight_ranges_cover_the_matched_letters() {
    assert_eq!(spans("tab", "New tab"), ["tab"]);
    assert_eq!(spans("ntb", "New tab"), ["N", "t", "b"]);
    assert_eq!(spans("sub", "Toggle Subfolders"), ["Sub"]);
    assert_eq!(spans("ts", "Toggle Subfolders"), ["T", "S"], "word starts beat letters inside words");
    assert_eq!(spans("ü", "Größe über"), ["ü"]);
    let m = fuzzy("gRÖ", "Größe").unwrap();
    assert_eq!(m.ranges, std::iter::once(0..4).collect::<Vec<_>>(), "ranges are byte offsets on char boundaries");
}

#[test]
fn contiguous_runs_and_word_starts_rank_higher() {
    assert!(score("tab", "New tab") > score("ntb", "New tab"));
    assert!(score("new", "New tab") > score("ew", "New tab"));
    assert!(score("sel", "Select all") > score("sel", "Clear selection"), "a match at the start ranks first");
    assert!(score("sel", "Clear selection") > score("sel", "Close all files"), "a run beats scattered letters");
    assert!(score("ts", "Toggle Subfolders") > score("ts", "Tests"), "two word starts beat a start and a later letter");
    assert!(score("sp", "Split Right") > score("sp", "Show preview"));
}

#[test]
fn quick_rejection_agrees_with_the_full_match() {
    let long = format!("{}z", "a".repeat(MAX_LEN));
    assert_eq!(fuzzy("z", &long), None, "letters past the length limit never match");
    assert!(fuzzy("az", &format!("{}z", "a".repeat(MAX_LEN - 2))).is_some());
    for (q, text) in [("ab", "ba"), ("aa", "a"), ("Ä", "ä"), ("a b", "ab"), ("ss", "ß"), ("x", ""), ("st", "Size of strings")] {
        assert_eq!(subsequence(q, text), fuzzy_reference(q, text), "{q:?} in {text:?}");
        assert_eq!(fuzzy(q, text).is_some(), subsequence(q, text), "{q:?} in {text:?}");
    }
}

fn fuzzy_reference(query: &str, text: &str) -> bool {
    let lower: Vec<char> = text.chars().take(MAX_LEN).map(fold).collect();
    let mut at = 0;
    query.chars().filter(|c| !c.is_whitespace()).map(fold).all(|q| match lower[at..].iter().position(|&c| c == q) {
        Some(found) => { at += found + 1; true }
        None => false,
    })
}

#[test]
fn folding_matches_the_first_lowercase_char_everywhere() {
    for c in (0..=0x10FFFFu32).filter_map(char::from_u32) {
        let lower = c.to_lowercase().next().unwrap_or(c);
        assert_eq!(fold(c), if lower == 'ё' { 'е' } else { lower }, "{c:?}");
    }
}

#[test]
fn reused_buffers_give_the_same_results_as_fresh_ones() {
    let long = fuzzy("splt", "Split the pane to the right").unwrap();
    let short = fuzzy("ab", "a b").unwrap();
    assert_eq!(fuzzy("ab", "a b"), Some(short));
    assert_eq!(fuzzy("splt", "Split the pane to the right"), Some(long));
    assert_eq!(fuzzy("zz", "a b"), None);
    assert_eq!(fuzzy("  ", "anything"), Some(Match { score: 0, ranges: Vec::new() }));
}

#[test]
fn prepared_scores_and_highlighted_matches_agree_on_ties_unicode_and_limits() {
    for query in ["", " ", "s P", "яБ", "aa", "ab", "é", "界ß"] {
        let q = Query::new(query);
        for text in ["", "a a a", "Я я Б", "aAaBb", "Split Pane", "é界ß", "ЁжЯб"] {
            let hit = fuzzy(query, text);
            assert_eq!(q.score(text), hit.as_ref().map(|m| m.score));
            assert_eq!(q.highlight(text, || vec![0..1, 1..2]), hit);
        }
    }
    let text = "a".repeat(MAX_LEN);
    let q = Query::new(&text);
    let mut scratch = Scratch::default();
    let only = evaluate::<false>(&q.0, &text, &mut scratch, Vec::new()).unwrap();
    assert_eq!(scratch.parents.capacity(), 0);
    let full = evaluate::<true>(&q.0, &text, &mut scratch, Vec::new()).unwrap();
    assert_eq!(only.score, full.score);
    assert_eq!(full.ranges, std::iter::once(0..MAX_LEN).collect::<Vec<_>>());
    assert_eq!(scratch.parents.capacity(), 0);
    let late = format!("b{}", &text[1..]);
    evaluate::<true>(&q.0[1..], &late, &mut scratch, Vec::new()).unwrap();
    assert_eq!(scratch.parents.capacity() * std::mem::size_of::<u16>() + (scratch.previous.capacity() + scratch.current.capacity()) * std::mem::size_of::<i32>(), 2_103_296);
    assert_eq!(MAX_LEN * MAX_LEN * std::mem::size_of::<(i32, usize)>(), 16_777_216);
    assert_eq!(Query::new(&(text.clone() + "a")).score(&text), None);
    let boundary = format!("{}я", &text[1..]);
    assert_eq!(Query::new("Я").score(&boundary), Some(score("Я", &boundary)));
    assert_eq!(Query::new("Я").score(&format!("{text}я")), None);
}

#[test]
fn leading_run_uses_all_available_word_bonuses_or_competes_with_later_words() {
    let hit = fuzzy("ёжA", "ЁжAaaaa").unwrap();
    assert_eq!(hit.score, FIRST + HIT * 3 + RUN * 2 + WORD * 2);
    assert_eq!(hit.ranges, std::iter::once(0..5).collect::<Vec<_>>());
    assert_eq!(spans("abcde", "abcde aBcDe"), ["aBcDe"]);
    assert_eq!(Query::new("abcde").score("abcde aBcDe"), Some(score("abcde", "abcde aBcDe")));
}

#[test]
fn yo_and_ye_are_one_letter_in_both_directions() {
    for (query, text) in [("отчет", "Открыть отчёт диагностики"), ("всё", "Закрыть все вкладки"), ("Ёлка", "елка")] {
        assert!(fuzzy(query, text).is_some(), "{query:?} in {text:?}");
    }
    assert_eq!(spans("отчет", "Открыть отчёт").concat(), "отчёт");
}
