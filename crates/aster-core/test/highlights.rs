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
