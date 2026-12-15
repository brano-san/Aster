use super::*;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn rule(pattern: &str, color: &str) -> HighlightRule {
    HighlightRule { pattern: pattern.into(), color: color.into(), ..Default::default() }
}

#[test]
fn rules_compile_and_report_bad_patterns_and_colors() {
    let (rules, errors) = compile(&[rule("error", "#ff0000"), rule("(", "#00ff00"), rule("warn", "red"), rule("x*", "#0000ff")]);
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].color, Rgb { r: 255, g: 0, b: 0 });
    assert_eq!(errors.len(), 3);
    assert!(errors[0].starts_with("Highlight rule 2: "));
    assert_eq!(errors[1], "Highlight rule 3: enter the color as #RRGGBB");
    assert_eq!(errors[2], "Highlight rule 4: the pattern matches empty text");
}

#[test]
fn match_notifications_require_a_background_tab_and_wait_ten_seconds_per_rule() {
    let mut a = app("[[highlights]]\npattern='ERROR'\ncolor='#FF0000'\ncollect=true\nnotify=true");
    let id = a.focused_pane().unwrap();
    let terminal = a.terminal(id).unwrap().clone();
    let now = a.clock();
    let notes = |a: &mut App| a.take_effects().into_iter().filter(|e| matches!(e, crate::app::Effect::Notify(_))).count();
    terminal.lock().feed(b"ERROR in foreground\r\n");
    a.poll_match_notifications(now);
    assert_eq!(notes(&mut a), 0);
    a.open_default_tab();
    for (seconds, expected) in [(0, 1), (9, 0), (10, 1)] {
        terminal.lock().feed(b"ERROR in background\r\n");
        a.poll_match_notifications(now + std::time::Duration::from_secs(seconds));
        assert_eq!(notes(&mut a), expected);
    }
    let picks = a.matched_picks(id);
    assert_eq!(picks.len(), 4);
    assert_eq!(picks[0].label, "ERROR in background");
}

#[test]
fn earlier_rules_win_and_positions_count_characters() {
    let (rules, _) = compile(&[rule("ERROR", "#ff0000"), rule("ERR\\w*|42", "#00ff00")]);
    let found = line_matches(&rules, "日本 ERROR code 42");
    assert_eq!(found, [(3, 8, Rgb { r: 255, g: 0, b: 0 }), (14, 16, Rgb { r: 0, g: 255, b: 0 })]);
}

#[test]
fn profile_highlights_follow_global_rules_and_refresh_on_config_change() {
    let mut a = app("[[highlights]]\npattern = 'one'\ncolor = '#ff0000'");
    let profile = Profile { id: "custom:here".into(), command: "shell".into(), highlights: vec![rule("one|two", "#00ff00")], ..Default::default() };
    a.open_tab(profile.clone());
    let pane = a.focused_pane().unwrap();
    let matches = |a: &App| line_matches(a.highlight_rules.iter().chain(&a.panes[&pane].highlight_rules), "one two");
    assert_eq!(matches(&a), [(0, 3, Rgb { r: 255, g: 0, b: 0 }), (4, 7, Rgb { r: 0, g: 255, b: 0 })]);
    let mut config = a.config.clone();
    config.profiles.push(Profile { highlights: vec![], ..profile });
    a.set_config(config);
    assert_eq!(matches(&a).len(), 1);
}

fn app(rules: &str) -> App {
    let config = Config::parse(&format!("{rules}\n")).unwrap();
    let mut a = App::new(config, vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.take_effects();
    a
}

#[test]
fn visible_highlights_follow_soft_wraps() {
    let a = app("[[highlights]]\npattern = \"FAIL\\\\w+\"\ncolor = \"#ff8800\"");
    let terminal = a.focused_terminal().unwrap();
    let mut terminal = terminal.lock();
    terminal.resize(aster_vt::Size::new(10, 4));
    terminal.feed(b"ok\r\n1234567FAILURE\r\n");
    let found = visible(&terminal, &a.highlight_rules);
    assert_eq!(found.iter().map(|h| (h.line, h.start, h.end)).collect::<Vec<_>>(), [(1, 7, 10), (2, 0, 4)]);
}

#[test]
fn a_broken_rule_is_reported_once_the_config_loads() {
    let a = app("[[highlights]]\npattern = \"(\"\ncolor = \"#ff8800\"");
    assert!(a.highlight_rules.is_empty());
    assert!(a.tab_toast.as_ref().unwrap().text.starts_with("Highlight rule 1: "));
}

#[test]
fn jumping_finds_highlighted_lines_in_both_directions() {
    let mut a = app("[[highlights]]\npattern = \"ERROR\"\ncolor = \"#ff0000\"");
    let terminal = a.focused_terminal().unwrap();
    {
        let mut t = terminal.lock();
        t.resize(aster_vt::Size::new(40, 5));
        let mut text = String::new();
        for i in 0..60 {
            text.push_str(&if i == 10 || i == 30 { format!("ERROR at {i}\r\n") } else { format!("line {i}\r\n") });
        }
        t.feed(text.as_bytes());
    }
    a.run(Action::PreviousHighlight);
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("ERROR"));
    let offset = terminal.lock().display_offset();
    a.run(Action::PreviousHighlight);
    assert!(terminal.lock().display_offset() > offset);
    a.run(Action::NextHighlight);
    assert_eq!(terminal.lock().display_offset(), offset);
    let empty = &mut app("");
    empty.run(Action::NextHighlight);
    assert_eq!(empty.tab_toast.as_ref().unwrap().text, "No highlight rules are set up");
}

#[test]
fn cached_highlights_follow_new_output_and_rule_changes() {
    let a = app("[[highlights]]\npattern='ERROR'\ncolor='#FF0000'");
    let terminal = a.terminal(a.focused_pane().unwrap()).unwrap().clone();
    let mut cache = Cache::default();
    terminal.lock().feed(b"ERROR one\r\n");
    assert_eq!(cache.visible(&terminal.lock(), 0, a.highlight_rules.iter()).len(), 1);
    assert_eq!(cache.visible(&terminal.lock(), 0, a.highlight_rules.iter()).len(), 1);
    terminal.lock().feed(b"ERROR two\r\n");
    assert_eq!(cache.visible(&terminal.lock(), 0, a.highlight_rules.iter()).len(), 2);
    assert!(cache.visible(&terminal.lock(), 1, std::iter::empty()).is_empty());
}

#[test]
fn dense_unicode_highlights_keep_priority_and_adjacent_ranges() {
    let (rules, _) = compile(&[rule("界a", "#ff0000"), rule("a界|é", "#00ff00"), rule(".", "#0000ff")]);
    let input = "é界a界b".repeat(2000);
    let spans = line_matches(&rules, &input);
    assert_eq!(spans.len(), 8000);
    for (i, chunk) in spans.chunks_exact(4).enumerate() {
        let start = i * 5;
        let expected = [(0, 1, 1), (1, 3, 0), (3, 4, 2), (4, 5, 2)];
        for (&(a, b, color), (from, to, rule)) in chunk.iter().zip(expected) {
            assert_eq!((a, b, color), (start + from, start + to, rules[rule].color));
        }
    }
    assert!(line_matches(&rules, "").is_empty());
}

#[test]
fn watcher_limits_hits_across_global_and_profile_rules_in_order() {
    let watching = |pattern: &str| HighlightRule { collect: true, notify: true, ..rule(pattern, "#112233") };
    let (global, _) = compile(&[watching("a")]);
    let (profile, _) = compile(&[watching(".")]);
    let observe = watcher(&global, &profile, "p").unwrap();
    assert!(observe("").is_empty());
    let hits = observe(&("a".repeat(999) + "b"));
    assert_eq!(hits.len(), 1000);
    assert_eq!(hits[998].start, 998);
    assert_eq!(hits[999].start, 0);
    assert!(hits[999].rule.starts_with("p/"));
    assert!(hits.iter().all(|hit| hit.collect && hit.notify));
    assert_eq!(observe(&"a".repeat(65536)).len(), 1000);
}

#[test]
fn jump_cache_tracks_rule_replacement_and_wrapped_lines() {
    let mut a = app("[[highlights]]\npattern = 'STARTEND'\ncolor = '#ff0000'");
    let terminal = a.focused_terminal().unwrap();
    {
        let mut t = terminal.lock();
        t.resize(aster_vt::Size::new(8, 5));
        t.feed(b"fooSTARTEND\r\n");
        t.feed("ok\r\n".repeat(300).as_bytes());
    }
    a.run(Action::PreviousHighlight);
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("STARTEND"));
    let old = a.highlight_jump.as_ref().unwrap().generation;
    let mut config = a.config().clone();
    config.highlights[0].pattern = "ok".to_owned();
    a.set_config(config);
    a.run(Action::NextHighlight);
    assert_ne!(a.highlight_jump.as_ref().unwrap().generation, old);
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("ok"));
}

#[test]
fn dense_backward_jump_visits_only_the_nearest_row() {
    let a = app("");
    let terminal = a.focused_terminal().unwrap();
    let mut regex = aster_vt::search::compile("word", Default::default()).unwrap();
    let mut jump = Jump {
        generation: 0, profile: Vec::new(),
        find: Box::new(move |term, first, last, limit| {
            assert_eq!(first, last);
            term.buffer_matches(&mut regex, first, last, limit, None).pop()
        }),
    };
    terminal.lock().feed("word\r\n".repeat(3000).as_bytes());
    assert!(jump.reveal(&terminal, true));
}

#[test]
fn previous_highlight_includes_crossing_at_the_backtrack_limit() {
    let mut a = app("[[highlights]]\npattern = 'STARTEND'\ncolor = '#ff0000'");
    let terminal = a.focused_terminal().unwrap();
    {
        let mut t = terminal.lock();
        t.resize(aster_vt::Size::new(8, 5));
        t.feed(format!("fooSTARTEND{}{}", "x".repeat(16005), "\r\nok".repeat(4)).as_bytes());
    }
    a.run(Action::PreviousHighlight);
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("STARTEND"));
}

#[test]
fn forward_jump_releases_after_long_line() {
    let a = app("");
    let shared = a.focused_terminal().unwrap();
    {
        let mut t = shared.lock();
        t.resize(aster_vt::Size::new(8, 5));
        t.feed(format!("a\r\nb\r\nc\r\n{}AB{}", "x".repeat(128 * 8 - 1), "\r\nok".repeat(10000)).as_bytes());
        t.scroll(aster_vt::Scroll::Top);
    }
    let mut peaks = Vec::new();
    for older in [false, true] {
        if older { shared.lock().scroll(aster_vt::Scroll::Bottom); }
        let spans = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = spans.clone();
        let mut jump = Jump {
            generation: 0, profile: Vec::new(),
            find: Box::new(move |_, first, last, _| {
                log.lock().unwrap().push(last - first + 1);
                None
            }),
        };
        assert!(!jump.reveal(&shared, older));
        let lengths = spans.lock().unwrap();
        peaks.push((lengths.len(), *lengths.iter().max().unwrap()));
    }
    assert_eq!(peaks[0], (80, 129));
    assert!(peaks[1].1 < 257);
    shared.lock().scroll(aster_vt::Scroll::Top);
    let mut regex = aster_vt::search::compile("AB", Default::default()).unwrap();
    let mut jump = Jump {
        generation: 0, profile: Vec::new(),
        find: Box::new(move |term, first, last, limit| term.buffer_matches(&mut regex, first, last, limit, None).pop()),
    };
    assert!(jump.reveal(&shared, false));
    assert_eq!(shared.lock().selection_text().as_deref(), Some("AB"));
}
