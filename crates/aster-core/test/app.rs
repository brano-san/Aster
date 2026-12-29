use super::*;
use crate::config::LinkModifier;
use crate::view;
use aster_vt::SelectionType;
use crate::config::SchemeMode;

#[test]
fn ssh_toolbar_reserves_its_header_and_reconnects_the_existing_pane() {
    let mut a = App::new(Config::default(), Vec::new(), true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_tab(Profile { name: "Remote".into(), ssh: Some("ann@host".into()), ..Default::default() });
    let pane = a.focused_pane().unwrap();
    a.chrome = a.tab_chrome();
    a.layout = a.tabs[0].root.layout(a.chrome.content, a.ui());
    let bounds = a.layout.panes[0].1;
    let header = a.pane_header(pane, bounds);
    let inner = a.pane_terminal_rect(pane, bounds);
    let reconnect = a.ssh_toolbar(pane, bounds).unwrap().buttons[0];
    assert_eq!(header.bottom(), inner.y);
    assert_eq!(inner.bottom(), bounds.bottom());
    let state = a.panes.get_mut(&pane).unwrap();
    state.retry_launch = state.pending.take().map(Box::new);
    a.take_effects();
    a.on_down(reconnect.x + 1.0, reconnect.y + 1.0, MouseButton::Left, 1);
    let effects = a.take_effects();
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Kill { pane: target, .. } if *target == pane)));
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Spawn { pane: target, reconnecting: true, .. } if *target == pane)));
    assert_eq!(a.focused_pane(), Some(pane));
    a.on_down(header.x + 10.0, reconnect.y + 1.0, MouseButton::Left, 2);
    assert_eq!(a.pane_rename.as_ref().map(|edit| edit.pane), Some(pane));
}

#[test]
fn prompt_click_uses_the_active_keyboard_protocol_and_drag_only_selects() {
    for (mode, arrow) in [("", b"\x1b[D".as_slice()), ("\x1b[?1h", b"\x1bOD"), ("\x1b[>3u", b"\x1b[D\x1b[1;1:3D")] {
        let (mut a, mut gfx) = app();
        a.open_default_tab();
        a.frame(&mut gfx, false);
        let pane = a.focused_pane().unwrap();
        a.terminal(pane).unwrap().lock().feed(format!("{mode}\x1b]133;A\x07$ \x1b]133;B\x07abcd").as_bytes());
        a.take_effects();
        let rect = a.layout.panes[0].1;
        let inner = view::pane_inner_with(a.pane_terminal_rect(pane, rect), a.ui(), &a.config.terminal);
        let m = a.metrics.unwrap();
        let (x, y) = (inner.x + 3.1 * m.w, inner.y + m.h * 0.5);
        a.on_down(x, y, MouseButton::Left, 1);
        a.on_up(x, y, MouseButton::Left);
        assert_eq!(writes(&a.take_effects()), [arrow.repeat(3)]);
        a.on_down(x, y, MouseButton::Left, 1);
        a.on_move(x + m.w * 2.0, y);
        a.on_up(x + m.w * 2.0, y, MouseButton::Left);
        assert!(writes(&a.take_effects()).is_empty());
        a.config.terminal.click_moves_cursor = false;
        a.on_down(x, y, MouseButton::Left, 1);
        a.on_up(x, y, MouseButton::Left);
        assert!(writes(&a.take_effects()).is_empty());
    }
}

#[test]
fn command_header_and_new_output_clicks_reveal_prompt_and_bottom() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    let terminal = a.terminal(pane).unwrap().clone();
    let rows = terminal.lock().size().rows;
    let bytes = format!("\x1b]133;A\x07$ \x1b]133;B\x07check\r\n\x1b]133;C\x07{}\x1b]133;D;1\x07\x1b]133;A\x07$ ", "output\r\n".repeat(rows*3));
    terminal.lock().feed(bytes.as_bytes());
    terminal.lock().scroll(Scroll::PageUp);
    a.frame(&mut gfx, false);
    let rect = a.layout.panes.iter().find(|(id, _)| *id == pane).unwrap().1;
    let inner = view::pane_inner_with(a.pane_terminal_rect(pane, rect), a.ui(), &a.config.terminal);
    a.on_down(inner.x + 10.0, inner.y + 3.0, MouseButton::Left, 1);
    let history = terminal.lock().history();
    assert_eq!(terminal.lock().display_offset(), history);
    terminal.lock().feed(b"new");
    a.frame(&mut gfx, false);
    assert!(terminal.lock().has_new_output());
    a.on_down(inner.right() - 54.0, inner.bottom() - 14.0, MouseButton::Left, 1);
    assert_eq!(terminal.lock().display_offset(), 0);
    assert!(!terminal.lock().has_new_output());
}

#[test]
fn subscribed_panes_report_their_own_scheme_after_a_system_theme_change() {
    let (mut a, _) = app();
    a.config.appearance.color_scheme_mode = SchemeMode::Auto;
    a.on_event(Event::ThemeChanged { dark: true });
    a.open_tab(profile("local:following"));
    let following = a.focused_pane().unwrap();
    let mut fixed_profile = profile("local:fixed");
    fixed_profile.scheme = Some("Aster Light".into());
    a.open_tab(fixed_profile);
    let fixed = a.focused_pane().unwrap();
    a.take_effects();
    for pane in [following, fixed] { a.terminal(pane).unwrap().lock().feed(b"\x1b[?2031h\x1b[?996n"); }
    a.woken();
    assert_eq!(writes(&a.take_effects()), [b"\x1b[?997;1n", b"\x1b[?997;2n"]);
    a.on_event(Event::ThemeChanged { dark: false });
    a.woken();
    let effects = a.take_effects();
    assert_eq!(writes(&effects), [b"\x1b[?997;2n"]);
    assert!(effects.iter().any(|e| matches!(e, Effect::Write { pane, .. } if *pane == following)));
}

#[test]
fn profile_can_keep_its_title_when_the_terminal_issues_osc_title_changes() {
    let (mut a, _) = app();
    let mut profile = Profile::new("custom:fixed", "Fixed", "shell", &[]);
    profile.keep_tab_title = Some(true);
    profile.clear_after_connect = Some(true);
    a.open_tab(profile);
    let pane = a.focused_pane().unwrap();
    assert!(a.pane_clears_after_connect(pane));
    assert_eq!(a.panes[&pane].pending.as_ref().unwrap().clear_after_connect, Some(true));
    a.focused_terminal().unwrap().lock().feed(b"\x1b]0;dynamic\x07");
    a.woken();
    assert_eq!(a.panes[&pane].title, None);
}
use crate::config::Config;
use aster_gfx::text::{FontMetrics, FontStyle, GlyphBitmap, GlyphKey, Gfx, ShapedText, TextBackend};

use crate::support::Mono;

fn profile(id: &str) -> Profile {
    Profile::new(id, id, "shell.exe", &[])
}

fn app() -> (App, Gfx<Mono>) {
    let mut a = App::new(Config::default(), vec![profile("local:a"), profile("local:b")], true, Some("C:\\home".into()), Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    (a, Gfx::new(Mono, 1024))
}

fn app_with_chord() -> (App, Gfx<Mono>) {
    let (mut a, mut gfx) = app();
    let mut config = Config::default();
    config.appearance.animations = crate::config::Animations::Off;
    config.hotkeys.insert("split-right".into(), vec!["Ctrl-K Ctrl-R".into()]);
    a.set_config(config);
    a.open_tab(profile("local:a"));
    a.open_tab(profile("local:b"));
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    a.take_effects();
    (a, gfx)
}

#[test]
fn stacking_cycles_by_key_clicks_a_header_and_restores_the_expanded_pane() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    a.run(Action::SplitBottom);
    let second = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    let original = a.tabs[0].root.clone();
    a.run(Action::StackPanes);
    a.frame(&mut gfx, false);
    assert_eq!(a.layout.headers, [first]);
    let expanded = a.layout.panes.iter().find(|p| p.0 == second).unwrap().1;
    assert!(a.pane_terminal_rect(second, expanded).y > expanded.y);
    let key = Event::Key { key: Key::Down, mods: Mods { ctrl: true, alt: true, ..Mods::NONE }, pressed: true };
    a.on_event(key);
    assert_eq!(a.focused_pane(), Some(first));
    a.frame(&mut gfx, false);
    let r = a.layout.panes.iter().find(|(id, _)| *id == second).unwrap().1;
    a.on_down(r.x + 8.0, r.y + r.h * 0.5, MouseButton::Left, 1);
    assert_eq!(a.focused_pane(), Some(second));
    let state = a.snapshot();
    let (mut b, mut gfx) = app();
    b.restore(&state);
    b.frame(&mut gfx, false);
    assert_eq!(b.layout.headers.len(), 1);
    assert_ne!(b.layout.headers.first().copied(), b.focused_pane());
    a.run(Action::StackPanes);
    assert_eq!(a.tabs[0].root, original);
}

#[test]
fn overview_frame_places_each_split_panes_first_glyph_at_the_card_origin() {
    use aster_gfx::render::{kind, Color};
    let (mut app, mut gfx) = app();
    app.config.appearance.animations = crate::config::Animations::Off;
    app.set_viewport(1100, 700, 1.0);
    app.open_default_tab();
    let left = app.focused_pane().unwrap();
    app.run(Action::SplitRight);
    let right = app.focused_pane().unwrap();
    app.frame(&mut gfx, false);
    app.panes[&left].terminal.lock().feed(b"\x1b[38;2;234;173;93mL");
    app.panes[&right].terminal.lock().feed(b"\x1b[38;2;89;218;243mR");
    app.run(Action::Overview);
    app.frame(&mut gfx, false);
    let cards = app.overview_cards().1;
    assert_eq!(cards.len(), 2);
    for (pane, color) in [(left, Color::rgb(0xeaad5d)), (right, Color::rgb(0x59daf3))] {
        let card = cards.iter().find(|c| c.pane == pane).unwrap();
        let inner = card.rect.inset(4.0 * app.ui(), 4.0 * app.ui());
        let glyph = gfx.dl.instances.iter().find(|i| i.kind == kind::TERMINAL_GLYPH && i.color == color.0
            && i.clip[0] >= inner.x && i.clip[1] >= inner.y && i.clip[2] <= inner.right() && i.clip[3] <= inner.bottom()).unwrap();
        assert!((glyph.rect[0] - inner.x).abs() <= 2.0 && (glyph.rect[1] - inner.y).abs() <= 2.0,
            "pane {pane:?}: glyph {:?}, card {inner:?}", glyph.rect);
    }
}

#[test]
fn overview_renders_live_grids_without_resizing_and_routes_selection_to_the_other_tab() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let first = a.focused_pane().unwrap();
    let size = a.panes[&first].terminal.lock().size();
    let source = a.layout.panes.iter().find(|(pane,_)| *pane == first).unwrap().1;
    a.panes[&first].terminal.lock().feed(b"first card");
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.run(Action::Overview);
    a.take_effects();
    a.frame(&mut gfx, false);
    let cards = a.overview_cards().1;
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|c| c.rect.w <= a.size.0 * 0.45 && c.rect.h < a.size.1));
    let area = cards[0].rect;
    assert!(source.w > area.w && source.h > area.h);
    let scale = crate::overview::preview_scale(area, source);
    assert!((scale - (area.w / source.w).min(area.h / source.h)).abs() < 0.001);
    let inner = area.inset(4.0,4.0);
    let grid = crate::view::pane_inner_with(source, a.ui(), &a.config.terminal);
    let (x,y) = crate::overview::preview_origin(inner,grid,scale);
    assert!((x + grid.x * scale - inner.x).abs() < 0.001);
    assert!((y + grid.y * scale - inner.y).abs() < 0.001);
    assert!(cards[0].rect.right() <= cards[1].rect.x || cards[0].rect.bottom() <= cards[1].rect.y);
    assert_eq!(a.panes[&first].terminal.lock().size(), size);
    let key = |key| Event::Key { key, mods: Mods::NONE, pressed: true };
    a.on_event(key(Key::Left));
    a.on_event(key(Key::Enter));
    assert_eq!(a.focused_pane(), Some(first));
    assert!(a.overview.is_none());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. } | Effect::Resize { .. })));
}

#[test]
fn shell_mark_actions_target_the_command_at_the_cursor_or_last_finished() {
    let (mut a, _) = app();
    a.open_default_tab();
    let term = a.focused_terminal().unwrap();
    term.lock().resize(aster_vt::Size::new(30, 8));
    for (input, output) in [("one", "first"), ("two", "second"), ("three", "third")] {
        term.lock().feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07{input}\r\n\x1b]133;C\x07{output}\r\n\x1b]133;D;0\x07").as_bytes());
    }
    a.take_effects();
    a.run(Action::CopyCommandText);
    assert!(matches!(&a.take_effects()[..], [Effect::SetClipboard(text)] if text == "three"));
    term.lock().feed(b"\x1b[4;3H");
    a.run(Action::SelectCommand);
    assert_eq!(term.lock().selection_text().as_deref(), Some("two"));
    a.run(Action::SelectOutput);
    assert_eq!(term.lock().selection_text().as_deref(), Some("second"));
    a.run(Action::CopyCommandText);
    assert!(matches!(&a.take_effects()[..], [Effect::SetClipboard(text)] if text == "two"));
}

#[test]
fn shell_mark_actions_leave_an_unmarked_pane_alone() {
    let (mut a, _) = app();
    a.open_default_tab();
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"plain text");
    a.take_effects();
    for action in [Action::CopyCommandText, Action::SelectCommand, Action::SelectOutput] { a.run(action); }
    assert!(a.take_effects().is_empty());
    assert!(term.lock().selection_text().is_none());
}

#[test]
fn shell_integration_uses_the_profile_override_or_global_setting_at_launch() {
    let (mut a, _) = app();
    assert!(a.config.terminal.shell_integration);
    for (global, local, enabled) in [(true, None, true), (true, Some(false), false), (false, None, false), (false, Some(true), true)] {
        a.config.terminal.shell_integration = global;
        let mut profile = Profile::new("custom:test", "Local", "bash", &["-l"]);
        profile.shell_integration = local;
        a.open_tab(profile);
        let launch = a.panes[&a.focused_pane().unwrap()].pending.as_ref().unwrap();
        assert_eq!(launch.args, ["-l"]);
        assert_eq!(!launch.local_environment.as_ref().unwrap().disable_shell_integration, enabled);
    }
}

#[test]
fn pending_chord_requests_only_one_redraw_after_the_delay() {
    let (mut a, mut gfx) = app_with_chord();
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    key(&mut a, Key::Char('K'), ctrl);
    assert!(!a.needs_redraw());
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(400))));
    let due = a.timer_due.unwrap();
    a.on_timer_at(due - Duration::from_millis(1));
    assert!(!a.needs_redraw());
    a.on_timer_at(due);
    assert!(a.needs_redraw());
    a.mark_drawn(due);
    a.on_timer_at(due + Duration::from_secs(1));
    assert!(!a.needs_redraw());
    assert!(a.timer_due.is_none());

    let pane_count = a.panes.len();
    key(&mut a, Key::Char('R'), ctrl);
    assert_eq!(a.panes.len(), pane_count + 1);
    assert!(!a.keymap.is_pending());
    a.frame(&mut gfx, false);
    assert!(!a.needs_redraw());
}

#[test]
fn pending_chord_escape_is_consumed_without_terminal_input() {
    let (mut a, _) = app_with_chord();
    key(&mut a, Key::Char('K'), Mods { ctrl: true, ..Mods::NONE });
    let due = a.timer_due.unwrap();
    key(&mut a, Key::Escape, Mods::NONE);
    a.on_event(Event::Char('\x1b'));
    a.on_timer_at(due);
    assert!(!a.keymap.is_pending());
    assert!(!a.needs_redraw());
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Write { .. })));
}

#[test]
fn breaking_a_visible_chord_hides_it_and_routes_text_to_the_terminal() {
    let (mut a, mut gfx) = app_with_chord();
    key(&mut a, Key::Char('K'), Mods { ctrl: true, ..Mods::NONE });
    let due = a.timer_due.unwrap();
    a.on_timer_at(due);
    a.last_frame = Some(due);
    a.frame(&mut gfx, false);
    assert_eq!(a.chord_hint.opened_at(due), Some(due));

    key(&mut a, Key::Char('X'), Mods::NONE);
    a.on_event(Event::Char('x'));
    assert!(!a.keymap.is_pending());
    assert!(a.chord_hint.opened_at(due).is_none());
    assert!(a.needs_redraw());
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::Write { bytes, .. } if bytes == b"x")));
}

#[test]
fn changing_context_cancels_a_pending_chord() {
    let (mut a, _) = app_with_chord();
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    key(&mut a, Key::Char('K'), ctrl);
    a.on_event(Event::Focus(false));
    assert!(!a.keymap.is_pending());

    a.on_event(Event::Focus(true));
    key(&mut a, Key::Char('K'), ctrl);
    a.run(Action::CommandSelector);
    assert!(!a.keymap.is_pending());
    key(&mut a, Key::Escape, Mods::NONE);

    key(&mut a, Key::Char('K'), ctrl);
    let tab = a.chrome.tabs[0].rect;
    let (x, y) = (tab.x + 20.0, tab.y + tab.h / 2.0);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    assert_eq!(a.active, 0);
    assert!(!a.keymap.is_pending());
}

#[test]
fn accessible_tabs_palette_and_search_follow_the_keyboard_focus() {
    use crate::accessibility::{Action as Accessible, Role};

    let (mut app, mut gfx) = app();
    app.open_tab(profile("local:a"));
    app.open_tab(profile("local:b"));
    app.on_event(Event::Focus(true));
    app.frame(&mut gfx, false);
    let tree = app.accessibility_tree();
    let tabs: Vec<_> = tree.nodes.iter().filter(|node| node.role == Role::Tab).collect();
    assert_eq!(tabs.len(), 2);
    assert!(!tabs[0].selected && tabs[1].selected);
    let first = tabs[0].id;
    assert_eq!(tree.node(tree.focus.unwrap()).unwrap().role, Role::Terminal);

    app.on_event(Event::Accessibility(Accessible::Invoke(first)));
    app.frame(&mut gfx, false);
    let tree = app.accessibility_tree();
    assert!(tree.node(first).unwrap().selected);
    let terminal = tree.focus.unwrap();

    app.run(Action::CommandSelector);
    app.frame(&mut gfx, false);
    let tree = app.accessibility_tree();
    assert_eq!(tree.node(tree.focus.unwrap()).unwrap().role, Role::Edit);
    assert!(tree.nodes.iter().any(|node| node.role == Role::ListItem && node.invokable && node.selected));
    assert!(tree.node(terminal).is_none());
    let result = tree.nodes.iter().find(|node| node.role == Role::ListItem && !node.selected).unwrap().id;
    app.on_event(Event::Accessibility(Accessible::SelectItem(result)));
    let selection = app.accessibility_tree();
    assert!(selection.node(result).unwrap().selected);
    assert_eq!(selection.focus, tree.focus);

    app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert_eq!(app.accessibility_tree().focus, Some(terminal));
    app.open_search();
    app.on_event(Event::Char('x'));
    let tree = app.accessibility_tree();
    let field = tree.node(tree.focus.unwrap()).unwrap();
    assert_eq!(field.role, Role::Edit);
    assert_eq!(field.text.as_ref().unwrap().value, "x");
    app.on_event(Event::Accessibility(Accessible::Focus(terminal)));
    assert_eq!(app.accessibility_tree().focus, Some(terminal));
    app.on_event(Event::Focus(false));
    assert_eq!(app.accessibility_tree().focus, None);
}

#[test]
fn accessible_terminal_selection_maps_unicode_to_terminal_cells() {
    use crate::accessibility::Action as Accessible;

    let (mut app, mut gfx) = app();
    app.open_default_tab();
    app.on_event(Event::Focus(true));
    app.frame(&mut gfx, false);
    let terminal = app.focused_terminal().unwrap().clone();
    terminal.lock().feed("A界e\u{301}\r\nB".as_bytes());
    let tree = app.accessibility_tree();
    let node = tree.focus.unwrap();
    let text = tree.node(node).unwrap().text.as_ref().unwrap();
    assert!(text.value.starts_with("A界e\u{301}\nB"));
    assert_eq!(text.caret, Some(6));
    assert_eq!(text.lines[0].end, 5);
    assert_eq!(text.lines[1].start, 5);
    assert!(text.lines[0].bounds.w > 0.0 && text.lines[1].bounds.y > text.lines[0].bounds.y);
    let width = text.lines[0].offsets[1];
    assert_eq!(text.lines[0].offsets, vec![0.0, width, 3.0 * width, 3.0 * width, 4.0 * width, 4.0 * width]);

    app.on_event(Event::Accessibility(Accessible::SelectText { node, start: 1, end: 4 }));
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("界e\u{301}"));
    let tree = app.accessibility_tree();
    assert_eq!(tree.node(node).unwrap().text.as_ref().unwrap().selection, Some((1, 4)));
    app.on_event(Event::Accessibility(Accessible::SelectText { node, start: 4, end: 4 }));
    assert!(terminal.lock().selection_text().is_none());
}

#[test]
fn menu_motion_ends_after_unfold_and_ghost_fade() {
    use crate::motion::{POP, UNFOLD};
    let (mut a, mut gfx) = app();
    a.open_terminal_menu(100.0, 100.0);
    let opened = a.menu.as_ref().unwrap().opened_at;
    a.frame_at(&mut gfx, false, opened);
    let geo = a.menu_geometry().unwrap();
    a.frame_at(&mut gfx, false, opened + UNFOLD / 2);
    assert!(a.motion);
    assert_eq!(a.menu_geometry(), Some(geo));
    a.frame_at(&mut gfx, false, opened + UNFOLD);
    assert!(!a.motion);

    a.close_menu();
    let closed = opened + UNFOLD;
    a.frame_at(&mut gfx, false, closed);
    assert!(a.motion);
    assert!(!a.menu_open());
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    let plain = gfx.dl.instances.len();

    a.set_system_animations(false);
    a.open_terminal_menu(100.0, 100.0);
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    assert!(gfx.dl.instances.len() > plain);
    a.close_menu();
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    assert_eq!(gfx.dl.instances.len(), plain);
}

#[test]
fn profile_editor_pops_in_and_fades_out() {
    use crate::motion::POP;
    let (mut a, mut gfx) = app();
    a.open_profile_settings();
    let start = a.clock();
    a.frame_at(&mut gfx, false, start);
    a.frame_at(&mut gfx, false, start + POP);
    assert!(!a.motion);
    let plain = gfx.dl.instances.len();

    a.edit_profile_settings_row("local:a");
    assert!(a.settings.as_ref().unwrap().editor.is_some());
    let opened = start + POP;
    a.frame_at(&mut gfx, false, opened);
    a.frame_at(&mut gfx, false, opened + POP / 2);
    assert!(a.motion);
    a.frame_at(&mut gfx, false, opened + POP);
    assert!(!a.motion);
    assert!(gfx.dl.instances.len() > plain);

    a.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert!(a.settings.as_ref().unwrap().editor.is_none());
    let closed = opened + POP;
    a.frame_at(&mut gfx, false, closed);
    assert!(a.motion);
    assert!(gfx.dl.instances.len() > plain);
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    assert_eq!(gfx.dl.instances.len(), plain);

    a.set_system_animations(false);
    a.edit_profile_settings_row("local:a");
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    a.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    a.frame_at(&mut gfx, false, closed + POP);
    assert!(!a.motion);
    assert_eq!(gfx.dl.instances.len(), plain);
}

#[test]
fn toast_animates_at_both_deadlines_and_stays_opaque_when_disabled() {
    use crate::motion::{TOAST_IN, TOAST_OUT};
    let (mut a, mut gfx) = app();
    a.toast("Error".into(), Duration::from_secs(1));
    let toast = a.tab_toast.as_ref().unwrap();
    let (opened, fade) = (toast.opened_at, toast.fade_at);
    assert_eq!(a.timer_due, Some(fade));
    a.frame_at(&mut gfx, false, opened + TOAST_IN / 2);
    assert!(a.motion);
    a.frame_at(&mut gfx, false, opened + TOAST_IN);
    assert!(!a.motion);

    a.on_timer_at(fade);
    assert!(a.needs_redraw());
    assert!(a.tab_toast.is_some());
    assert_eq!(a.timer_due, Some(fade + TOAST_OUT));
    a.frame_at(&mut gfx, false, fade + TOAST_OUT / 2);
    assert!(a.motion);
    a.on_timer_at(fade + TOAST_OUT);
    a.frame_at(&mut gfx, false, fade + TOAST_OUT);
    assert!(a.tab_toast.is_none());
    assert!(!a.motion);

    a.set_system_animations(false);
    a.toast("Error".into(), Duration::from_secs(1));
    let toast = a.tab_toast.as_ref().unwrap();
    let fade = toast.fade_at;
    a.frame_at(&mut gfx, false, toast.opened_at);
    assert!(!a.motion);
    assert_eq!(gfx.dl.instances.last().unwrap().color >> 24, 255);
    a.on_timer_at(fade);
    assert!(a.tab_toast.is_none());
}

#[test]
fn visual_bell_decays_and_stops_requesting_frames() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let now = a.clock();
    a.bell = Some((pane, now));
    let halfway = a.bell_alpha(pane, now + BELL_FLASH / 2);
    assert_eq!(a.bell_alpha(pane, now), 1.0);
    assert!(halfway > 0.0 && halfway < 1.0);
    a.frame_at(&mut gfx, false, now + BELL_FLASH / 2);
    assert!(a.motion);
    a.frame_at(&mut gfx, false, now + BELL_FLASH);
    assert!(!a.motion);
    a.set_system_animations(false);
    assert_eq!(a.bell_alpha(pane, now), 0.0);
}

#[test]
fn busy_ssh_spinner_moves_until_the_session_opens() {
    let (mut a, mut gfx) = app();
    a.open_tab(Profile { name: "Remote".into(), ssh: Some("ann@host".into()), ..Default::default() });
    let pane = a.focused_pane().unwrap();
    let now = a.clock();
    a.frame_at(&mut gfx, false, now);
    assert!(a.motion && a.needs_redraw());

    a.set_system_animations(false);
    a.frame_at(&mut gfx, false, now);
    let static_geometry: Vec<_> = gfx.dl.instances.iter().map(|i| i.rect).collect();
    a.frame_at(&mut gfx, false, now + Duration::from_millis(100));
    assert!(!a.motion);
    assert_eq!(gfx.dl.instances.iter().map(|i| i.rect).collect::<Vec<_>>(), static_geometry);

    a.set_system_animations(true);
    a.ssh_event(pane, aster_proto::ssh::SshEvent::ConnectedHost("box".into()));
    a.ssh_event(pane, aster_proto::ssh::SshEvent::Forwards(Vec::new()));
    a.frame_at(&mut gfx, false, now + Duration::from_millis(150));
    assert!(!a.motion);
    assert!(gfx.dl.instances.len() < static_geometry.len());
}

#[test]
fn a_tab_waiting_for_output_does_not_keep_redrawing() {
    for pinned in [false, true] {
        let (mut a, mut gfx) = app();
        a.open_default_tab();
        a.tabs[a.active].pinned = pinned;
        let now = a.clock() + Duration::from_secs(10);
        a.frame_at(&mut gfx, false, now);
        a.frame_at(&mut gfx, false, now + Duration::from_secs(1));
        assert!(!a.motion);
        let idle = gfx.dl.instances.len();
        a.toggle_output_watch();
        for seconds in 2..5 {
            a.frame_at(&mut gfx, false, now + Duration::from_secs(seconds));
        }
        assert!(gfx.dl.instances.len() != idle);
        assert!(!a.motion && !a.needs_redraw());
    }
}

fn spawns(effects: &[Effect]) -> Vec<(PaneId, Launch)> {
    effects.iter().filter_map(|e| if let Effect::Spawn { pane, launch, .. } = e { Some((*pane, launch.clone())) } else { None }).collect()
}

#[test]
fn moving_over_a_palette_row_starts_the_hover_transition() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::System;
    a.open_default_tab();
    a.open_overlay(OverlayKind::Commands);
    a.overlay.as_mut().unwrap().opened_at -= std::time::Duration::from_secs(1);
    a.frame(&mut gfx, false);
    assert!(!a.needs_redraw());
    let geo = crate::view::overlay_geometry(&a, a.overlay.as_ref().unwrap());
    let row = geo.items[1].1;
    a.on_event(Event::MouseMove { x: row.x + 1.0, y: row.y + 1.0 });
    assert!(a.needs_redraw());
    a.frame(&mut gfx, false);
    assert!(a.motion);
}

#[test]
fn pane_transition_resizes_the_terminal_once_and_snaps_when_disabled() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::System;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let original = a.focused_pane().unwrap();
    a.take_effects();
    a.run(Action::SplitRight);
    a.frame(&mut gfx, false);
    let final_rect = a.layout.panes[0].1;
    assert!(a.motion);
    assert_ne!(a.pane_motion.pane(original, a.last_frame.unwrap()), final_rect);
    let changes = a.take_effects();
    assert_eq!(changes.iter().filter(|effect| matches!(effect, Effect::Resize { pane, .. } if *pane == original)).count(), 1);
    a.frame(&mut gfx, false);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Resize { .. })));
    a.set_system_animations(false);
    a.frame(&mut gfx, false);
    assert!(!a.motion);
    assert!(!a.needs_redraw());
    assert_eq!(a.pane_motion.pane(original, a.last_frame.unwrap()), final_rect);
}

#[test]
fn the_config_page_wraps_full_paths_and_errors_in_a_narrow_window() {
    let (mut a, mut gfx) = app();
    a.set_viewport(350, 640, 1.0);
    let path = format!("data/{}/config.toml", "файлы/".repeat(16));
    let error = format!("Line 3, column 9: {}", "unexpected key ".repeat(7));
    a.set_config_path(Some(path.clone()));
    a.set_config_status(crate::config_notice::ConfigStatus::Unreadable(error.clone()));
    a.run(Action::Settings);
    a.on_event(Event::Key { key: Key::PageUp, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    a.frame(&mut gfx, false);
    let page = a.settings.as_ref().unwrap();
    let geo = a.settings_geometry().unwrap();
    for (n, expected) in [(0, path), (3, error)] {
        let lines = &page.info_rows[&page.shown[n]];
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), expected);
        let row = geo.rows.iter().find(|r| r.kind == crate::settings::RowKind::Item(n)).unwrap();
        assert!(lines.iter().all(|line| line.chars().count() as f32 * 8.0 <= row.rect.w - 28.0));
        assert!(row.rect.h >= 58.0 + (lines.len() - 1) as f32 * 16.0);
    }
}

fn take_command_probe(a: &mut App) -> (u64, Vec<u32>) {
    a.take_effects().into_iter().find_map(|e| match e {
        Effect::ProbeCommand { request, pids } => Some((request, pids)),
        _ => None,
    }).expect("a scheduled command probe")
}

#[test]
fn command_notification_polls_until_busy_then_idle_only_once() {
    let (mut a, _) = app();
    a.config.terminal.cursor_blink = false;
    a.open_default_tab();
    a.set_pane_pid(a.focused_pane().unwrap(), 72);
    a.run(Action::SplitRight);
    a.set_pane_pid(a.focused_pane().unwrap(), 91);
    a.run(Action::NotifyCommand);
    let (request, pids) = take_command_probe(&mut a);
    assert_eq!(pids, [72, 91]);
    let before = Instant::now();
    a.command_probe_finished(request, Some(false));
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::Timer(1..=2000))));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Attention)));
    let next = a.tabs[0].command_watch.deadline().unwrap();
    assert!(next >= before + Duration::from_secs(2));
    a.poll_commands(next - Duration::from_millis(1));
    assert!(a.take_effects().is_empty());
    a.poll_commands(next);
    let (request, _) = take_command_probe(&mut a);
    a.command_probe_finished(request, Some(true));
    a.open_default_tab();
    a.poll_commands(a.tabs[0].command_watch.deadline().unwrap());
    let (request, _) = take_command_probe(&mut a);
    a.command_probe_finished(request, Some(false));
    assert!(a.tab_frame(0).activity);
    a.command_probe_finished(request, Some(false));
    a.poll_commands(Instant::now() + Duration::from_secs(5));
    let effects = a.take_effects();
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Attention)).count(), 1);
    assert!(!effects.iter().any(|e| matches!(e, Effect::ProbeCommand { .. })));
    a.activate(0);
    assert!(!a.tab_frame(0).activity);
}

#[test]
fn shell_command_notification_uses_only_the_watched_pane_and_reports_the_exit_code() {
    let (mut app, _) = app();
    app.config.notifications.command_finished = true;
    app.open_default_tab();
    let other = app.focused_pane().unwrap();
    app.run(Action::SplitRight);
    let watched = app.focused_pane().unwrap();
    for pane in [other, watched] {
        app.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07$ cmd\r\n\x1b]133;C\x07");
    }
    app.take_effects();
    app.run(Action::NotifyCommand);
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::ProbeCommand { .. })));
    app.terminal(other).unwrap().lock().feed(b"\x1b]133;D;9\x07");
    app.woken();
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Notify(_))));
    app.terminal(watched).unwrap().lock().feed(b"\x1b]133;D;7\x07\x1b]133;D;8\x07");
    app.woken();
    let notes: Vec<_> = app.take_effects().into_iter().filter_map(|effect| {
        if let Effect::Notify(note) = effect { Some(note) } else { None }
    }).collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].body.contains('7'));
}

#[test]
fn long_shell_commands_notify_once_and_respect_the_explicit_watch() {
    for (armed, command_finished, title) in [
        (false, false, "Long command finished"),
        (true, false, "Long command finished"),
        (true, true, "Command finished"),
    ] {
        let (mut app, _) = app();
        app.config.notifications.long_command_seconds = 60;
        app.config.notifications.command_finished = command_finished;
        app.open_default_tab();
        let pane = app.focused_pane().unwrap();
        let key = app.tabs[0].key;
        let start = app.clock();
        app.mark_drawn(start + Duration::from_secs(1));
        app.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07");
        app.woken();
        if armed { app.run(Action::NotifyCommand); }
        app.open_default_tab();
        app.take_effects();
        app.mark_drawn(start + Duration::from_secs(66));
        app.terminal(pane).unwrap().lock().feed(b"result\r\n\x1b]133;D;7\x07\x1b]133;D;8\x07");
        app.woken();
        let effects = app.take_effects();
        assert_eq!(effects.iter().filter(|effect| matches!(effect, Effect::Attention)).count(), 1);
        let notes: Vec<_> = effects.iter().filter_map(|effect| {
            if let Effect::Notify(note) = effect { Some(note) } else { None }
        }).collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].target, crate::notifications::Target::Tab(key));
        assert_eq!(notes[0].title, title);
        assert!(notes[0].body.contains("\nExit code 7"));
        assert_eq!(notes[0].body.ends_with("\nRan for 1 min 5 s"), title == "Long command finished");
        assert!(app.panes[&pane].command_started.is_none());
    }
}

#[test]
fn arming_a_shell_command_notification_ignores_completions_already_received() {
    let (mut app, _) = app();
    app.config.notifications.command_finished = true;
    app.open_default_tab();
    let pane = app.focused_pane().unwrap();
    app.terminal(pane).unwrap().lock().feed(b"\x1b]133;C\x07done\x1b]133;D;0\x07");
    app.run(Action::NotifyCommand);
    app.woken();
    assert!(app.tabs[0].command_watch.armed());
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Notify(_))));
}

#[test]
fn exiting_a_watched_pane_without_a_finish_mark_settles_the_notification() {
    let (mut app, _) = app();
    app.config.notifications.command_finished = true;
    app.open_default_tab();
    app.run(Action::SplitRight);
    let pane = app.focused_pane().unwrap();
    app.terminal(pane).unwrap().lock().feed(b"\x1b]133;C\x07running");
    app.run(Action::NotifyCommand);
    app.take_effects();
    app.exited(pane, Some(7));
    assert!(!app.tabs[0].command_watch.armed());
    let notes: Vec<_> = app.take_effects().into_iter().filter_map(|effect| {
        if let Effect::Notify(note) = effect { Some(note) } else { None }
    }).collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].body.contains('7'));
}

#[test]
fn command_notification_discards_cancelled_and_closed_tab_replies() {
    let (mut a, _) = app();
    a.open_default_tab();
    a.set_pane_pid(a.focused_pane().unwrap(), 44);
    a.run(Action::NotifyCommand);
    let (first, _) = take_command_probe(&mut a);
    a.run(Action::NotifyCommand);
    a.run(Action::NotifyCommand);
    let (second, _) = take_command_probe(&mut a);
    a.command_probe_finished(first, Some(true));
    a.command_probe_finished(second, Some(false));
    assert!(!a.tab_frame(0).activity);
    a.poll_commands(a.tabs[0].command_watch.deadline().unwrap());
    let (request, _) = take_command_probe(&mut a);
    a.open_default_tab();
    a.close_tab(0);
    a.command_probe_finished(request, Some(true));
    assert!(!a.tabs[0].command_watch.armed());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Attention)));
}

#[test]
fn failed_command_probe_retries_without_clearing_the_busy_state() {
    let (mut a, _) = app();
    a.open_default_tab();
    a.set_pane_pid(a.focused_pane().unwrap(), 10);
    a.run(Action::NotifyCommand);
    let (request, _) = take_command_probe(&mut a);
    a.command_probe_finished(request, Some(true));
    a.poll_commands(a.tabs[0].command_watch.deadline().unwrap());
    let (request, _) = take_command_probe(&mut a);
    a.command_probe_finished(request, None);
    assert!(!a.tab_frame(0).activity);
    a.poll_commands(a.tabs[0].command_watch.deadline().unwrap());
    let (request, _) = take_command_probe(&mut a);
    a.command_probe_finished(request, Some(false));
    assert!(a.tab_frame(0).activity);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Attention)));
}

#[test]
fn turning_animations_off_clears_transients_and_stops_the_cursor_timer() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.blink.tick(a.blink.deadline());
    a.bell = Some((pane, Instant::now()));
    a.tab_toast = Some(crate::notices::Toast::new(String::new(), Instant::now(), TOAST, true));
    a.set_config(Config::parse("[appearance]\nanimations = false").unwrap());
    a.frame(&mut gfx, false);
    assert_eq!(a.cursor_blink(a.clock()), (1.0, false));
    assert!(a.tab_toast.is_none() && a.bell.is_none());
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
    a.terminal(pane).unwrap().lock().feed(b"\x07");
    a.woken();
    assert_eq!(a.bell_alpha(pane, a.clock()), 0.0);
    assert_eq!(a.take_effects().iter().filter(|effect| matches!(effect, Effect::Attention)).count(), 1);
}

#[test]
fn needs_redraw_stays_dirty_only_while_motion_continues() {
    let (mut a, mut gfx) = app();
    let now = Instant::now() + Duration::from_secs(1);
    a.motion = true;
    a.mark_drawn(now);
    assert!(a.needs_redraw());
    assert_eq!(a.last_frame, Some(now));
    assert!(a.clock() >= now);
    a.motion = false;
    a.mark_drawn(now);
    assert!(!a.needs_redraw());
    a.motion = true;
    a.frame(&mut gfx, false);
    assert!(!a.motion);
    assert!(!a.needs_redraw());
}

#[test]
fn system_preference_clears_animations_and_combines_with_config() {
    let (mut a, mut gfx) = app();
    let mut config = Config::parse("[appearance]\ntab-bar = 'never'").unwrap();
    a.set_config(config.clone());
    a.open_default_tab();
    a.open_default_tab();
    a.on_event(Event::Modifiers(Mods::NONE));
    a.activate(0);
    a.on_event(Event::Modifiers(Mods::NONE));
    assert!(a.tab_toast.is_some());
    a.terminal(a.focused_pane().unwrap()).unwrap().lock().feed(b"\x07");
    a.woken();
    assert!(a.bell.is_some());
    a.blink.tick(a.blink.deadline());
    a.motion = true;
    a.take_effects();

    a.on_event(Event::Animations(false));
    assert!(!a.animations());
    assert!(!a.cursor_blink_enabled());
    assert!(a.bell.is_none() && a.tab_toast.is_none());
    assert_eq!(a.cursor_blink(a.clock()), (1.0, false));
    assert!(!a.motion);
    assert!(a.needs_redraw());
    a.activate(1);
    a.on_event(Event::Modifiers(Mods::NONE));
    a.flash_bell();
    a.frame(&mut gfx, false);
    assert!(a.bell.is_none() && a.tab_toast.is_none());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Timer(_))));

    config.appearance.animations = crate::config::Animations::Off;
    a.set_config(config.clone());
    a.on_event(Event::Animations(true));
    assert!(!a.animations());
    config.appearance.animations = crate::config::Animations::System;
    a.set_config(config.clone());
    assert!(a.animations() && a.cursor_blink_enabled());
    a.on_event(Event::Animations(false));
    assert!(!a.animations());
    config.appearance.animations = crate::config::Animations::On;
    a.set_config(config);
    assert!(a.animations() && a.cursor_blink_enabled());
}

#[test]
fn animation_settings_read_old_switches_and_the_three_modes() {
    use crate::config::Animations;
    let read = |text: &str| Config::parse(&format!("[appearance]\nanimations = {text}")).unwrap().appearance.animations;
    assert_eq!(read("true"), Animations::System);
    assert_eq!(read("false"), Animations::Off);
    assert_eq!(read("'system'"), Animations::System);
    assert_eq!(read("'on'"), Animations::On);
    assert_eq!(read("'off'"), Animations::Off);
    assert_eq!(Config::default().appearance.animations, Animations::System);
    let mut config = Config::default();
    config.appearance.animations = Animations::On;
    assert_eq!(Config::parse(&toml::to_string(&config).unwrap()).unwrap().appearance.animations, Animations::On);
}

#[test]
fn pane_shapes_ligatures_only_across_adjacent_cells_with_the_same_style() {
    #[derive(Default)]
    struct Recorder(Vec<String>);

    impl TextBackend for Recorder {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
            if style.ligatures {
                self.0.push(text.to_owned());
            }
            Mono.shape(text, style, out);
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
            Mono.rasterize(key, out)
        }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics {
            Mono.metrics(style)
        }
    }

    let (mut app, _) = app();
    let mut g = Gfx::new(Recorder::default(), 1024);
    app.open_default_tab();
    app.frame(&mut g, false);
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().feed("=>界e\u{301}\x1b[31m!=\x1b[0m\r\n->".as_bytes());
    app.frame(&mut g, false);
    assert!(g.text.0.is_empty());
    app.config.terminal.ligatures = true;
    app.frame(&mut g, false);
    assert_eq!(g.text.0, ["=>界e\u{301}", "!=", "->"]);
    let mut vt = terminal.lock();
    vt.start_selection(SelectionType::Simple, vt_point(0), aster_vt::Side::Left);
    vt.update_selection(vt_point(0), aster_vt::Side::Right);
    drop(vt);
    g.text.0.clear();
    app.frame(&mut g, false);
    assert_eq!(g.text.0, ["=", ">界e\u{301}"]);

    fn vt_point(col: usize) -> aster_vt::Point {
        aster_vt::Point::new(aster_vt::Line(0), aster_vt::Column(col))
    }
}

#[test]
fn density_scales_the_tab_bar_without_changing_terminal_cell_metrics() {
    let (mut app, mut gfx) = app();
    app.set_viewport(1000, 700, 1.5);
    app.open_default_tab();
    app.frame(&mut gfx, false);
    let original = app.metrics.unwrap();
    for density in [0.7, 1.3] {
        let config = Config::parse(&format!("[appearance]\ndensity = {density}")).unwrap();
        app.set_config(config);
        app.frame(&mut gfx, false);
        assert_eq!(app.chrome.tab_bar.h, (view::TAB_H * 1.5 * density).round());
        let metrics = app.metrics.unwrap();
        assert_eq!((metrics.px, metrics.w, metrics.h, metrics.baseline), (original.px, original.w, original.h, original.baseline));
    }
}

fn writes(effects: &[Effect]) -> Vec<Vec<u8>> {
    effects.iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes.clone()) } else { None }).collect()
}

#[test]
fn native_keyboard_reports_consume_the_following_text_and_pair_releases_with_presses() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let source = a.focused_pane().unwrap();
    a.terminal(source).unwrap().lock().feed(b"\x1b[>31u");
    a.take_effects();
    let native = |pressed, repeat| Event::NativeKey {
        key: Key::Char('A'), mods: Mods::NONE, pressed,
        details: crate::keyboard_protocol::KeyDetails { repeat, unmodified: Some('a'), text: if pressed { "ab".into() } else { String::new() }, ..Default::default() },
    };
    a.on_event(native(true, false));
    a.on_event(Event::Char('a'));
    a.on_event(Event::Char('b'));
    a.on_event(native(true, true));
    a.on_event(native(false, false));
    assert_eq!(writes(&a.take_effects()), [b"\x1b[97;1;97:98u".as_slice(), b"\x1b[97;1:2;97:98u", b"\x1b[97;1:3u"]);
    a.on_event(native(true, false));
    a.open_default_tab();
    a.take_effects();
    a.on_event(native(false, false));
    assert!(writes(&a.take_effects()).is_empty());
}

#[test]
fn alt_letters_use_the_configured_meta_prefix() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let mods = Mods { alt: true, ..Mods::NONE };
    for (enabled, expected) in [(true, "\x1bж"), (false, "ж")] {
        a.set_config(Config::parse(&format!("[terminal]\nalt-is-meta = {enabled}")).unwrap());
        key(&mut a, Key::Char('J'), mods);
        a.on_event(Event::AltChar('ж'));
        assert_eq!(writes(&a.take_effects()), [expected.as_bytes()]);
    }
}

const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false, meta: false };

use crate::support::press as key;

#[test]
fn control_session_maps_windows_routes_input_and_releases_only_mapped_tabs_on_exit() {
    let (mut app,mut gfx) = app();
    app.open_default_tab();
    app.frame(&mut gfx,false);
    app.take_effects();
    let source = app.focused_pane().unwrap();
    let original = app.focused_terminal().unwrap();
    original.lock().feed(b"\x1bP1000p%session-changed $1 work\n%window-add @3\n");
    app.woken();
    assert_eq!(app.tabs.len(),1);
    let list = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Write { bytes, .. } if bytes.starts_with(b"list-windows") => String::from_utf8(bytes).ok(),
        _ => None,
    }).unwrap();
    let marker = list.split('\'').nth(1).unwrap().split_whitespace().next().unwrap();
    let listing = format!("%begin 1 4 1\n{marker} @3 abcd,80x24,0,0{{40x24,0,0,4,39x24,41,0,5}} remote\n%end 1 4 1\n%output %4 hi\\041\n");
    for &byte in listing.as_bytes() { original.lock().feed(&[byte]); }
    app.woken();
    assert_eq!(app.tabs.len(),2);
    assert_eq!(app.tabs[app.active].title.as_deref(),Some("remote"));
    let panes = app.tabs[app.active].root.panes();
    assert_eq!(panes.len(),2);
    let deadline = Instant::now()+Duration::from_secs(2);
    while !app.terminal(panes[0]).unwrap().lock().screen_text().contains("hi!") { assert!(Instant::now()<deadline); std::thread::yield_now(); }
    app.take_effects();
    app.write(panes[1],b"ab\n".to_vec());
    app.run(Action::NewTab);
    app.close_tab(app.active);
    let sent = writes(&app.take_effects());
    assert_eq!(sent,[b"send-keys -H -t %5 61 62 0a\n".as_slice(),b"new-window\n",b"kill-window -t @3\n"]);
    original.lock().feed(b"%exit\n\x1b\\normal");
    app.woken();
    assert_eq!(app.tabs.len(),1);
    assert_eq!(app.focused_pane(),Some(source));
    assert!(original.lock().screen_text().contains("normal"));
}

#[test]
fn cached_rows_match_a_fresh_draw_after_text_selection_scroll_and_palette_changes() {
    let (mut app,mut gfx) = app();
    app.config.appearance.animations = crate::config::Animations::Off;
    app.config.terminal.cursor_blink = false;
    app.open_default_tab();
    app.frame(&mut gfx,false);
    let id = app.focused_pane().unwrap();
    let terminal = app.focused_terminal().unwrap();
    let now = Instant::now();
    for step in 0..6 {
        {
            let mut t = terminal.lock();
            match step {
                0 => t.feed("row\r\n\x1b[4m下線\x1b[0m\r\nA🙂Z".as_bytes()),
                1 => t.feed(b"\x1b[2;2H\x1b[31mZ"),
                2 => { let p = t.viewport_point(0,0); t.start_selection(aster_vt::SelectionType::Simple,p,aster_vt::Side::Left); let end = t.viewport_point(2,2); t.update_selection(end,aster_vt::Side::Right); }
                3 => t.feed(b"\x1b]4;1;rgb:00/ff/00\x07"),
                4 => { t.clear_selection(); t.feed(&[b'\n';70]); t.scroll(aster_vt::Scroll::Top); },
                _ => t.feed(b"\x1b[?1049h\x1b[2Jalternate"),
            }
        }
        app.frame_at(&mut gfx,false,now);
        let cached = gfx.dl.instances.clone();
        app.panes.get_mut(&id).unwrap().row_cache = Default::default();
        app.frame_at(&mut gfx,false,now);
        assert_eq!(cached,gfx.dl.instances,"step {step}");
    }
}

#[test]
fn cached_rows_with_contrast_styles_and_a_moving_block_cursor_match_a_fresh_draw() {
    let (mut app,mut gfx) = app();
    app.config.appearance.animations = crate::config::Animations::Off;
    app.config.terminal.cursor_blink = false;
    app.config.terminal.minimum_contrast_ratio = 4.5;
    app.on_event(Event::Focus(true));
    app.open_default_tab();
    app.frame(&mut gfx,false);
    let id = app.focused_pane().unwrap();
    let terminal = app.focused_terminal().unwrap();
    let now = Instant::now();
    let steps: [&[u8]; 5] = [
        b"\x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m \x1b[1;3mboth\x1b[0m\r\n\x1b[38;2;30;30;30mdim ink\x1b[0m",
        b"\x1b[1;3H",
        b"\x1b[2;1H\x1b[48;2;200;200;200m\x1b[38;2;210;210;210mlow contrast\x1b[0m",
        b"\x1b[3;5Hx",
        b"\r\n\r\n",
    ];
    for (step,bytes) in steps.iter().enumerate() {
        terminal.lock().feed(bytes);
        app.frame_at(&mut gfx,false,now);
        let cached = gfx.dl.instances.clone();
        app.panes.get_mut(&id).unwrap().row_cache = Default::default();
        app.frame_at(&mut gfx,false,now);
        assert_eq!(cached,gfx.dl.instances,"step {step}");
        app.frame_at(&mut gfx,false,now);
        assert_eq!(cached,gfx.dl.instances,"step {step} redrawn from the cache");
    }
}

#[test]
fn the_first_frame_spawns_the_default_profile_sized_to_the_pane() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let s = spawns(&a.take_effects());
    assert_eq!(s.len(), 1);
    let launch = &s[0].1;
    assert_eq!(launch.command, "shell.exe");
    assert_eq!(launch.cwd.as_deref(), Some("C:\\home"));
    assert_eq!(launch.env.get("COLORTERM").map(String::as_str), Some("truecolor"));
    assert_eq!((launch.cols, launch.rows), (123, 40));
    assert!(!g.dl.instances.is_empty());
}

fn serial_profile(spec: &str) -> Profile {
    Profile { serial: Some(spec.into()), ..profile("serial:test") }
}

#[test]
fn serial_profile_waits_for_a_valid_speed_before_spawning() {
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile("dev:port:?,7E2,rtscts,slow"));
    let pane = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    let picker = a.overlay.as_ref().unwrap();
    assert_eq!(picker.kind, OverlayKind::SerialSpeed(pane));
    assert_eq!(picker.selected_value().as_deref(), Some("115200"));
    assert!(spawns(&a.take_effects()).is_empty());
    crate::support::settle(&mut a);
    a.on_event(Event::Char('1'));
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert!(spawns(&a.take_effects()).is_empty());
    for c in "2345".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter, Mods::NONE);
    a.on_event(Event::Char('\r'));
    a.frame(&mut gfx, false);
    let effects = a.take_effects();
    let launches = spawns(&effects);
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].0, pane);
    assert_eq!(launches[0].1.serial.as_deref(), Some("dev:port:12345,7E2,rtscts,slow"));
    assert_eq!((launches[0].1.cols, launches[0].1.rows), (123, 40));
    assert!(writes(&effects).is_empty());
}

#[test]
fn cancelling_serial_speed_closes_only_an_unlaunched_pane() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let original = a.focused_pane();
    a.split_with(Side::Right, serial_profile("COM3 : ? "));
    a.frame(&mut gfx, false);
    let first = spawns(&a.take_effects());
    assert_eq!(first.len(), 1);
    assert_eq!(Some(first[0].0), original);
    crate::support::settle(&mut a);
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(a.focused_pane(), original);
    assert_eq!(a.panes.len(), 1);
    a.open_tab(serial_profile("COM3:9600"));
    a.frame(&mut gfx, false);
    a.run(Action::SerialSpeed);
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(a.panes.len(), 2);
    assert!(a.overlay.is_none());
    assert!(a.take_effects().iter().all(|e| !matches!(e, Effect::SerialControl { .. })));
}

#[test]
fn restored_serial_panes_wait_for_their_own_speed_selection() {
    let (mut original, _) = app();
    original.open_tab(serial_profile("COM1:?"));
    original.split_with(Side::Right, serial_profile("COM2:?"));
    let (mut restored, mut gfx) = app();
    assert!(restored.restore(&original.snapshot()));
    restored.frame(&mut gfx, false);
    assert!(spawns(&restored.take_effects()).is_empty());
    crate::support::settle(&mut restored);
    key(&mut restored, Key::Enter, Mods::NONE);
    restored.frame(&mut gfx, false);
    let launches = spawns(&restored.take_effects());
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].1.serial.as_deref(), Some("COM2:115200"));
    restored.run(Action::PaneNavPrevious);
    restored.frame(&mut gfx, false);
    assert!(spawns(&restored.take_effects()).is_empty());
    assert_eq!(restored.overlay.as_ref().map(|o| o.kind), restored.focused_pane().map(OverlayKind::SerialSpeed));
    crate::support::settle(&mut restored);
    key(&mut restored, Key::Escape, Mods::NONE);
    assert_eq!(restored.focused_pane(), Some(launches[0].0));
}

#[test]
fn serial_actions_target_only_the_focused_serial_session() {
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile("COM1:9600"));
    a.frame(&mut gfx, false);
    a.take_effects();
    let pane = a.focused_pane().unwrap();
    a.run(Action::SerialSpeed);
    a.on_event(Event::Pasted("57600".into()));
    key(&mut a, Key::Enter, Mods::NONE);
    a.run(Action::SerialBreak);
    let controls: Vec<_> = a.take_effects().into_iter().filter_map(|e| match e {
        Effect::SerialControl { pane, control } => Some((pane, control)),
        _ => None,
    }).collect();
    assert_eq!(controls, [(pane, SerialControl::Baud(57600)), (pane, SerialControl::Break)]);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.run(Action::SerialSpeed);
    a.run(Action::SerialBreak);
    assert!(a.overlay.is_none());
    assert!(a.take_effects().iter().all(|e| !matches!(e, Effect::SerialControl { .. })));
    a.run(Action::CommandSelector);
    assert!(!a.overlay.unwrap().items.iter().any(|p| matches!(p.value.as_str(), "serial-speed" | "serial-break")));
}

#[test]
fn terminal_identification_in_spawn_preserves_explicit_environment() {
    for mode in ["aster", "xterm"] {
        for overrides in [false, true] {
            let (mut a, mut gfx) = app();
            if mode != "aster" {
                a.set_config(toml::from_str("[terminal]\nidentification = 'xterm'").unwrap());
            }
            let mut p = profile("local");
            if overrides {
                a.config.terminal.environment.insert("TERM_PROGRAM_VERSION".into(), "custom-version".into());
                a.config.terminal.environment.insert("TERM_PROGRAM".into(), "global".into());
                p.env.insert("TERM_PROGRAM".into(), "profile".into());
            }
            a.open_tab(p);
            a.frame(&mut gfx, false);
            let launches = spawns(&a.take_effects());
            let env = &launches[0].1.env;
            assert_eq!(env["TERM"], "xterm-256color");
            assert_eq!(env["COLORTERM"], "truecolor");
            let (name, version) = if overrides { (Some("profile"), Some("custom-version")) }
                else if mode == "aster" { (Some("Aster"), Some(env!("CARGO_PKG_VERSION"))) }
                else { (None, None) };
            assert_eq!(env.get("TERM_PROGRAM").map(String::as_str), name);
            assert_eq!(env.get("TERM_PROGRAM_VERSION").map(String::as_str), version);
        }
    }
}

#[test]
fn disconnected_socket_keeps_the_pane_and_enter_restarts_its_launch() {
    let (mut a, mut gfx) = app();
    a.open_tab(Profile { socket: Some("tcp://host:42".into()), ..Default::default() });
    let pane = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    a.take_effects();
    a.run(Action::DisconnectTab);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Kill { pane: p, .. } if *p == pane)));
    a.write(pane, b"x".to_vec());
    assert_eq!(a.focused_pane(), Some(pane));
    assert!(a.task_key(Key::Enter));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Spawn { pane: p, launch, .. } if *p == pane && launch.socket.as_deref() == Some("tcp://host:42"))));
}

#[test]
fn debug_actions_target_the_focused_terminal() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"first pane");
    a.run(Action::SplitRight);
    a.frame(&mut gfx, false);
    a.take_effects();
    a.focused_terminal().unwrap().lock().feed(b"second pane");
    let pane = a.focused_pane().unwrap();
    a.run(Action::DebugCopyState);
    a.run(Action::DebugSaveOutput);
    a.run(Action::DebugSaveState);
    a.on_event(Event::DebugOutputPasted { pane, text: r"\r\nreplayed".into() });
    assert!(a.focused_terminal().unwrap().lock().buffer_text().contains("replayed"));
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::SetClipboard(s) if s.contains("second pane") && !s.contains("first pane"))));
    assert!(effects.iter().any(|e| matches!(e, Effect::SaveOutput { pane: id } if *id == pane)));
    assert!(effects.iter().any(|e| matches!(e, Effect::SaveState { pane: id, text } if *id == pane && text.contains("second pane"))));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn debug_state_and_a_log_begun_inside_a_key_hide_it() {
    let (mut a, _) = app();
    a.apply_setting("privacy.mask-secrets", "screen-and-copies".into());
    a.open_default_tab();
    let mut logged = |output: &str| {
        a.focused_terminal().unwrap().lock().feed(output.as_bytes());
        a.take_effects();
        for action in [Action::StartLogging, Action::DebugCopyState, Action::DebugSaveState] { a.run(action); }
        let mut state = None;
        for effect in a.take_effects() { match effect {
            Effect::SessionLog(_, Some(job)) => state = Some((job.pem, job.begun)),
            Effect::SetClipboard(text) | Effect::SaveState { text, .. } => assert!(!text.contains("MIIEvQ"), "{text}"),
            _ => {}
        } }
        let (mut state, begun) = state.unwrap();
        state.observe(&(begun + "KEY-----")).is_some() || state.observe("README").is_some()
    };
    let body: String = (0..300).map(|i| format!("{i:03}MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\r\n")).collect();
    assert!(!logged("$ "));
    assert!(logged("cat key\r\n-----BEGIN PRIVATE "));
    assert!(!logged("KEY-----\r\n-----END PRIVATE KEY-----\r\n$ "));
    assert!(logged("cat key\r\n\x1b[?2026h-----BEGIN PRIVATE KEY-----\r\n"));
    assert!(!logged("\x1b[?2026l-----END PRIVATE KEY-----\r\n$ "));
    assert!(logged(&format!("cat key\r\n-----BEGIN PRIVATE KEY-----\r\n{body}")));
    assert!(!logged("-----END PRIVATE KEY-----\r\n$ "));
    assert!(logged(&format!("\x1bc\x1b[3J{}", &body[..41 * 10])));
    assert!(!logged("$ "));
}

#[test]
fn fixture_actions_only_record_the_new_tab_and_save_the_focused_pane() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let regular = a.focused_terminal().unwrap();
    a.run(Action::DebugRecordFixture);
    assert_eq!(a.tab_count(), 2);
    assert!(regular.lock().capture_fixture().is_err());
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().feed(b"fixture output");
    assert!(terminal.lock().capture_fixture().is_ok());
    a.run(Action::DebugSaveFixture);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveFixture { pane: id } if *id == pane)));
}

#[test]
fn export_buffer_snapshots_the_focused_panes_history_and_screen() {
    let (mut a, _) = app();
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"other pane");
    a.run(Action::SplitRight);
    let id = a.focused_pane().unwrap();
    let terminal = a.focused_terminal().unwrap();
    let mut vt = terminal.lock();
    vt.resize(Size::new(5, 2));
    vt.feed("abcdef\r\n\x1b[31me\u{301}界\r\nlast".as_bytes());
    vt.scroll(Scroll::Top);
    drop(vt);
    a.run(Action::from_id("export-buffer").unwrap());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ExportBuffer { pane, text, .. } if *pane == id && text == "abcdef\ne\u{301}界\nlast")));
}

#[test]
fn copy_as_html_keeps_plain_text_and_styles_only_the_selected_cells() {
    let (mut a, _) = app();
    a.open_default_tab();
    let terminal = a.focused_terminal().unwrap();
    let mut vt = terminal.lock();
    vt.resize(Size::new(6, 2));
    vt.feed("x\x1b[1;38;2;1;2;3;48;2;4;5;6m<&>界e\u{301}\x1b[0m\r\nend\r\nlast".as_bytes());
    vt.scroll(Scroll::Top);
    let start = vt.viewport_point(0, 1);
    vt.start_selection(SelectionType::Simple, start, aster_vt::Side::Left);
    vt.update_selection(aster_vt::Point::new(aster_vt::Line(0), aster_vt::Column(2)), aster_vt::Side::Right);
    drop(vt);
    a.run(Action::Copy);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "<&>界e\u{301}\nend")));
    a.config.terminal.copy_as_html = true;
    a.run(Action::Copy);
    let effects = a.take_effects();
    let (plain, html) = effects.iter().find_map(|e| match e { Effect::SetClipboardHtml { text, html } => Some((text, html)), _ => None }).unwrap();
    assert_eq!(plain, "<&>界e\u{301}\nend");
    assert!(html.starts_with("<pre><span style=\"color:#010203;background-color:#040506;font-weight:bold\">&lt;&amp;&gt;界e\u{301}"));
    assert!(html.ends_with("end</span></pre>"));
    assert_eq!(html.matches("<span ").count(), 2);
}

#[test]
fn typing_writes_to_the_focused_pane_and_hotkeys_swallow_their_char() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    a.on_event(Event::Char('x'));
    key(&mut a, Key::Enter, Mods::NONE);
    a.on_event(Event::Char('\r'));
    key(&mut a, Key::Char('T'), CTRL_SHIFT);
    a.on_event(Event::Char('\u{14}'));
    assert_eq!(writes(&a.take_effects()), [b"x".to_vec(), b"\r".to_vec()]);
    assert_eq!(a.tab_count(), 2);
    assert_eq!(a.active, 1);
}

#[test]
fn splitting_and_closing_panes() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    key(&mut a, Key::Char('S'), CTRL_SHIFT);
    a.frame(&mut g, false);
    let s = spawns(&a.take_effects());
    assert_eq!(s.len(), 2);
    assert!(s[0].1.cols < 70, "the split halves the width");
    assert_eq!(a.layout.panes.len(), 2);
    let second = s[1].0;
    assert_eq!(a.focused_pane(), Some(second));
    a.exited(second, Some(0));
    assert_eq!(a.layout.panes.len(), 2, "layout refreshes on the next frame");
    a.frame(&mut g, false);
    assert_eq!(a.layout.panes.len(), 1);
    let first = s[0].0;
    a.exited(first, Some(0));
    assert_eq!(a.tab_count(), 0);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn input_typed_before_the_shell_starts_is_sent_after_the_spawn() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.take_effects();
    a.on_event(Event::Char('l'));
    a.on_event(Event::Char('s'));
    assert!(matches!(a.take_effects().as_slice(), [Effect::Cursor(CursorIcon::Hidden)]));
    a.frame(&mut g, false);
    let e = a.take_effects();
    let at_spawn = e.iter().position(|e| matches!(e, Effect::Spawn { .. })).unwrap();
    let at_write = e.iter().position(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"ls")).unwrap();
    assert!(at_spawn < at_write);
}

#[test]
fn a_failing_exit_keeps_the_pane_until_a_key_is_pressed() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.exited(pane, Some(1));
    assert_eq!(a.tab_count(), 1);
    a.on_event(Event::Char('q'));
    assert_eq!(a.tab_count(), 0);
}

#[test]
fn explicitly_started_task_reruns_in_the_same_split_with_its_original_launch() {
    let (mut a, mut g) = app();
    let mut config = a.config.clone();
    config.terminal.environment.insert("VAR".into(), "first".into());
    a.set_config(config.clone());
    let argv = ["program".to_owned(), "arg with spaces".to_owned(), "".to_owned()];
    let cwd = r"D:\work dir";
    a.run_command(&argv, Some(cwd.into()));
    let task = a.focused_pane().unwrap();
    a.split_with(Side::Right, a.default_profile().unwrap());
    let shell = a.focused_pane().unwrap();
    a.frame(&mut g, false);
    let launch = spawns(&a.take_effects()).into_iter().find(|(pane, _)| *pane == task).unwrap().1;
    assert_eq!(launch.command, "program");
    assert_eq!(launch.args, ["arg with spaces", ""]);
    assert_eq!(launch.cwd.as_deref(), Some(cwd));
    a.terminal(task).unwrap().lock().feed(b"task output");
    let peer = a.terminal(shell).unwrap().clone();
    peer.lock().feed(b"peer output");
    a.exited(task, Some(45));
    a.frame(&mut g, false);
    a.take_effects();
    assert!(a.terminal(task).unwrap().lock().buffer_text().contains("45"));
    let bounds = a.layout.panes.iter().find(|(pane, _)| *pane == task).unwrap().1;
    let button = a.task_rerun_button(task, bounds).unwrap();
    config.terminal.environment.insert("VAR".into(), "changed".into());
    a.set_config(config);
    a.take_effects();
    a.on_down(button.x + 1.0, button.y + 1.0, MouseButton::Left, 1);
    a.frame(&mut g, false);
    let effects = a.take_effects();
    let rerun = spawns(&effects);
    assert_eq!(rerun.len(), 1);
    assert_eq!(rerun[0].0, task);
    assert_eq!(rerun[0].1.command, launch.command);
    assert_eq!(rerun[0].1.args, launch.args);
    assert_eq!(rerun[0].1.cwd, launch.cwd);
    assert_eq!(rerun[0].1.env, launch.env);
    assert_eq!(rerun[0].1.local_environment, launch.local_environment);
    assert!(!effects.iter().any(|effect| matches!(effect, Effect::Kill { .. } | Effect::Write { .. })));
    assert!(a.terminal(task).unwrap().lock().buffer_text().contains("task output"));
    assert!(Arc::ptr_eq(a.terminal(shell).unwrap(), &peer));
    assert!(peer.lock().buffer_text().contains("peer output"));
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn task_pause_waits_for_enter_then_can_open_a_shell_or_cancel() {
    let (mut a, mut gfx) = app();
    let args = ["build".into(), "with spaces".into()];
    let cwd = r"D:\work dir";
    a.run_task(&args, Some(cwd.into()), true);
    let task = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    assert!(spawns(&a.take_effects()).is_empty());
    assert!(a.terminal(task).unwrap().lock().buffer_text().contains("Press Enter to run: build"));
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert_eq!(spawns(&a.take_effects())[0].1.command, "build");
    a.exited(task, Some(1));
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert_eq!(spawns(&a.take_effects())[0].0, task);
    a.exited(task, Some(0));
    key(&mut a, Key::Char('S'), Mods::NONE);
    a.on_event(Event::Char('s'));
    a.frame(&mut gfx, false);
    let launches = spawns(&a.take_effects());
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(launches[0].1.command, "shell.exe");
    assert_eq!(launches[0].1.cwd.as_deref(), Some(cwd));
    a.run_task(&args, None, true);
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(a.tabs.len(), 1);
    assert!(spawns(&a.take_effects()).is_empty());
}

#[test]
fn reconnect_reuses_the_launch_and_preserves_output_in_a_background_pane() {
    let (mut a, mut g) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.open_tab(Profile { on_exit: crate::profile::OnExit::Reconnect, ..serial_profile("device:?,8N1") });
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut g, false);
    let (pane, launch) = spawns(&a.take_effects()).pop().unwrap();
    assert_eq!(launch.serial.as_deref(), Some("device:115200,8N1"));
    let terminal = a.terminal(pane).unwrap().clone();
    terminal.lock().feed(b"prior output\x1b[?2004h");
    a.exited(pane, Some(0));
    let deadline = a.panes[&pane].reconnect_at.unwrap();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Timer(ms) if (1..=1000).contains(ms))));
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    a.resume_connections(deadline - Duration::from_millis(1));
    assert!(spawns(&a.take_effects()).is_empty());
    a.resume_connections(deadline);
    let effects = a.take_effects();
    assert_eq!(spawns(&effects), [(pane, launch)]);
    assert!(effects.iter().any(|e| matches!(e, Effect::Spawn { reconnecting: true, .. })));
    terminal.lock().feed(b"late output\x1b]0;stale title\x07\x1b[6n");
    a.woken();
    let current = a.terminal(pane).unwrap();
    assert!(current.lock().buffer_text().contains("prior output"));
    assert!(!current.lock().buffer_text().contains("late output"));
    assert!(!current.lock().mode().contains(TermMode::BRACKETED_PASTE));
    assert!(a.panes[&pane].title.is_none());
    assert!(writes(&a.take_effects()).is_empty());
    a.resume_connections(deadline);
    assert!(spawns(&a.take_effects()).is_empty());
}

#[test]
fn a_failed_reconnect_reports_the_error_and_schedules_another_attempt() {
    let (mut a, mut g) = app();
    a.open_tab(Profile { ssh: Some("host".into()), on_exit: crate::profile::OnExit::Reconnect, ..Profile::default() });
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    for _ in 0..2 {
        a.spawn_failed(pane, "connection failed");
        assert!(a.terminal(pane).unwrap().lock().buffer_text().contains("connection failed"));
        a.resume_connections(a.panes[&pane].reconnect_at.unwrap());
        assert_eq!(spawns(&a.take_effects()).len(), 1);
    }
}

#[test]
fn a_key_cancels_reconnect_and_keeps_the_pane() {
    let (mut a, mut g) = app();
    a.open_tab(Profile { socket: Some("tcp://host:23".into()), on_exit: crate::profile::OnExit::Reconnect, ..Profile::default() });
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.exited(pane, Some(1));
    let deadline = a.panes[&pane].reconnect_at.unwrap();
    key(&mut a, Key::Char('T'), CTRL_SHIFT);
    a.on_event(Event::Char('\u{14}'));
    a.resume_connections(deadline);
    a.frame(&mut g, false);
    assert_eq!(a.tab_count(), 1);
    assert_eq!(a.focused_pane(), Some(pane));
    assert!(spawns(&a.take_effects()).is_empty());
    assert!(a.panes[&pane].exited.is_some());
    a.on_event(Event::Char('q'));
    assert_eq!(a.tab_count(), 0);
}

#[test]
fn osc_titles_name_the_tab_and_the_window() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.panes[&pane].terminal.lock().feed(b"\x1b]0;vim notes.txt\x07");
    a.woken();
    assert_eq!(a.tab_title(0), "vim notes.txt");
    a.frame(&mut g, false);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Title(t) if t == "vim notes.txt")));
}

#[test]
fn the_command_selector_runs_the_chosen_action() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    key(&mut a, Key::Char('P'), CTRL_SHIFT);
    assert!(a.overlay.is_some());
    for c in "split bottom".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter, Mods::NONE);
    assert!(a.overlay.is_none());
    a.frame(&mut g, false);
    assert_eq!(a.layout.panes.len(), 2);
    assert!(a.layout.panes[0].1.h < a.layout.panes[0].1.w, "split to the bottom stacks the panes");
}

#[test]
fn the_tab_bar_is_a_caption_except_on_tabs_and_buttons() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    assert_eq!(a.hit_test(600.0, 10.0), HitArea::Caption);
    assert_eq!(a.hit_test(990.0, 10.0), HitArea::Close);
    assert_eq!(a.hit_test(30.0, 20.0), HitArea::Client);
    assert_eq!(a.hit_test(500.0, 300.0), HitArea::Client);
}

#[test]
fn ctrl_c_copies_a_selection_or_interrupts() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    key(&mut a, Key::Char('C'), Mods { ctrl: true, ..Mods::NONE });
    assert_eq!(writes(&a.take_effects()), [vec![3u8]]);
    {
        let mut t = a.panes[&pane].terminal.lock();
        t.feed(b"hello");
        t.select_all();
    }
    key(&mut a, Key::Char('C'), Mods { ctrl: true, ..Mods::NONE });
    let e = a.take_effects();
    assert!(e.iter().any(|e| matches!(e, Effect::SetClipboard(t) if t.starts_with("hello"))));
    assert!(writes(&e).is_empty());
}

#[test]
fn the_scheme_selector_previews_restores_on_escape_and_saves_on_enter() {
    let (mut a, _) = app();
    let before = a.theme.background;
    a.run(Action::SelectColorScheme);
    for c in "dracula".chars() {
        a.on_event(Event::Char(c));
    }
    assert_ne!(a.theme.background, before, "the selection is previewed");
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(a.theme.background, before);
    a.run(Action::SelectColorScheme);
    for c in "dracula".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter, Mods::NONE);
    let saved = a.take_effects().into_iter().find_map(|e| if let Effect::SaveConfig(t) = e { Some(t) } else { None }).unwrap();
    assert!(saved.contains("color-scheme = \"Dracula\""), "{saved}");
}

#[test]
fn new_panes_start_in_the_working_directory_of_the_focused_pane() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.panes[&pane].terminal.lock().feed(b"\x1b]7;file://pc/D:/work\x07");
    key(&mut a, Key::Char('D'), CTRL_SHIFT);
    a.frame(&mut g, false);
    let s = spawns(&a.take_effects());
    assert_eq!(s[0].1.cwd.as_deref(), Some(r"D:\work"));
}

#[test]
fn a_shell_that_does_not_report_its_directory_is_asked_through_its_process() {
    let (mut a, mut g) = app();
    let (tx, rx) = std::sync::mpsc::channel();
    a.set_folder_queue(Arc::new(move |work| tx.send(work).unwrap()));
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.set_pane_pid(pane, 42);
    key(&mut a, Key::Char('D'), CTRL_SHIFT);
    a.frame(&mut g, false);
    assert!(spawns(&a.take_effects()).is_empty());
    let work = rx.try_recv().unwrap();
    std::thread::spawn(move || work.run(|pid| (pid == 42).then(|| r"E:\probed".to_owned()))).join().unwrap();
    a.woken();
    a.frame(&mut g, false);
    assert_eq!(spawns(&a.take_effects())[0].1.cwd.as_deref(), Some(r"E:\probed"));
    a.panes[&pane].terminal.lock().feed(b"\x1b]7;file://pc/D:/work\x07");
    let snapshot = a.snapshot();
    let text = format!("{snapshot:?}");
    assert!(text.contains(r"D:\\work") && text.contains(r"E:\\probed"), "{text}");
}

#[test]
fn native_ssh_duplicate_and_restore_inherit_only_the_remote_cwd() {
    let (mut a, mut g) = app();
    let mut remote = profile("remote");
    remote.ssh = Some("work".into());
    remote.ssh_options = Some(crate::profile::SshOptions { remember_cwd: Some(true), ..Default::default() });
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    a.focused_terminal().unwrap().lock().set_cwd(Some("/local".into()));
    a.open_tab(remote.clone());
    a.frame(&mut g, false);
    assert_eq!(spawns(&a.take_effects())[0].1.cwd, None);
    a.focused_terminal().unwrap().lock().feed(b"\x1b]7;file://work/srv/app\x07");
    key(&mut a, Key::Char('D'), CTRL_SHIFT);
    a.frame(&mut g, false);
    let duplicate = &spawns(&a.take_effects())[0].1;
    assert_eq!(duplicate.cwd.as_deref(), Some("/srv/app"));
    assert_eq!(duplicate.ssh_options.as_deref(), remote.ssh_options.as_ref());
    let (mut restored, mut graphics) = app();
    assert!(restored.restore(&a.snapshot()));
    restored.frame(&mut graphics, false);
    assert!(spawns(&restored.take_effects()).iter().any(|(_, l)| l.ssh == remote.ssh && l.cwd.as_deref() == Some("/srv/app")));
    remote.ssh = Some("elsewhere".into());
    a.open_tab(remote);
    a.frame(&mut g, false);
    assert_eq!(spawns(&a.take_effects())[0].1.cwd, None);
}

#[test]
fn a_saved_system_ssh_folder_is_passed_to_the_remote_shell() {
    let (mut app, _) = app();
    app.set_config(Config::parse("[ssh]\nclient='system'").unwrap());
    let mut profile = crate::ssh::host_profile("build", "ssh");
    profile.cwd = Some("/srv/team folder".into());
    app.open_tab(profile);
    let launch = app.panes[&app.focused_pane().unwrap()].pending.as_ref().unwrap();
    assert_eq!(launch.cwd.as_deref(), Some(r"C:\home"));
    assert_eq!(launch.args, ["-t", "build", "cd '/srv/team folder' && exec \"$SHELL\" -l"]);
}

#[test]
fn wsl_profiles_receive_a_unix_directory_through_their_cd_argument() {
    let wsl = Profile::new("local:wsl:u", "WSL", "wsl.exe", &["-d", "Ubuntu", "--cd", "~"]);
    let (args, cwd) = inherit_cwd(&wsl, Some("/srv/app".into()), Some(r"C:\home".into()));
    assert_eq!(args, ["-d", "Ubuntu", "--cd", "/srv/app"]);
    assert_eq!(cwd.as_deref(), Some(r"C:\home"));
    let saved = Profile { id: "custom:saved".into(), cwd: Some("/saved".into()), ..wsl };
    assert_eq!(dropped_text(&saved, &[r"C:\src".into()]), "/mnt/c/src");
    assert_eq!(inherit_cwd(&saved, None, Some(r"C:\home".into())), (vec!["-d".to_owned(), "Ubuntu".into(), "--cd".into(), "/saved".into()], Some(r"C:\home".into())));
    let cmd = Profile::new("local:cmd", "CMD", "cmd.exe", &[]);
    assert_eq!(inherit_cwd(&cmd, Some("/srv/app".into()), None).1, cfg!(unix).then(|| "/srv/app".to_owned()));
    assert_eq!(inherit_cwd(&cmd, None, Some("H".into())).1.as_deref(), Some("H"));
}

fn hover_at(a: &mut App, g: &mut Gfx<Mono>, line: usize, col: usize) -> Option<crate::app::HoverLink> {
    a.frame(g, false);
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    a.on_event(Event::MouseMove { x: inner.x + (col as f32 + 0.5) * m.w, y: inner.y + (line as f32 + 0.5) * m.h });
    a.hover_link.clone()
}

#[test]
fn a_link_wrapped_by_the_terminal_is_one_link_on_both_rows() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    let cols = a.panes[&pane].terminal.lock().size().cols;
    let url = format!("https://aster.dev/{}", "a".repeat(cols));
    a.panes[&pane].terminal.lock().feed(format!("> {url} done").as_bytes());
    let first = hover_at(&mut a, &mut g, 0, 5).unwrap();
    assert_eq!(first.target, url);
    assert_eq!(first.segments.len(), 2);
    assert_eq!(first.segments[0], (0, 2, cols));
    let second = hover_at(&mut a, &mut g, 1, 1).unwrap();
    assert_eq!(second, first);
}

#[test]
fn a_hard_line_break_does_not_join_links() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.panes[&pane].terminal.lock().feed(b"https://aster.dev/one\r\nmore");
    let link = hover_at(&mut a, &mut g, 0, 3).unwrap();
    assert_eq!(link.target, "https://aster.dev/one");
    assert!(hover_at(&mut a, &mut g, 1, 1).is_none());
}

#[test]
fn clicking_a_relative_build_error_location_opens_it_in_the_file_editor() {
    let (mut a, mut g) = app();
    let mut config = Config::default();
    config.terminal.file_editor = "code -g {path}:{line}:{column}".into();
    a.set_config(config);
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.panes[&pane].terminal.lock().feed(b"error at src/main.rs:12:5: oops");
    let link = hover_at(&mut a, &mut g, 0, 12).unwrap();
    assert_eq!(link.target, "src/main.rs:12:5");
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let (x, y) = (inner.x + 12.5 * m.w, inner.y + 0.5 * m.h);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::OpenOutputPath { target, editor, .. } if target == "src/main.rs:12:5" && editor == "code -g {path}:{line}:{column}")));
}

#[test]
fn relative_locations_are_not_links_in_remote_panes() {
    let (mut a, mut g) = app();
    let mut ssh = profile("ssh:box");
    ssh.ssh = Some("me@box".into());
    a.open_tab(ssh);
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.panes[&pane].terminal.lock().feed(b"\r\n\r\n\r\nerror at src/main.rs:12:5 and /etc/hosts");
    let at = |a: &mut App, g: &mut Gfx<Mono>, col: usize| (0..8).filter_map(|line| hover_at(a, g, line, col).map(|h| h.target)).collect::<Vec<_>>();
    assert!(at(&mut a, &mut g, 12).is_empty());
    assert_eq!(at(&mut a, &mut g, 32), ["/etc/hosts"]);
}

#[test]
fn hovering_a_link_underlines_it_and_a_plain_click_opens_it() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.panes[&pane].terminal.lock().feed(b"see https://aster.dev/x ok");
    a.frame(&mut g, false);
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let (x, y) = (inner.x + 8.0 * 6.5, inner.y + 8.0);
    a.on_event(Event::MouseMove { x, y });
    assert_eq!(a.hover_link.as_ref().map(|l| l.segments.clone()), Some(vec![(0, 4, 23)]));
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(t) if t == "https://aster.dev/x")));
}

#[test]
fn link_menu_uses_clicked_target_and_checks_the_scheme_before_opening() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes[&pane].terminal.lock().feed(b"\x1b]8;id=a;unknown:payload\x07label\x1b]8;;\x07 normal https://sample.test");
    for (col, expected) in [(2, Some("unknown:payload")), (10, None), (21, Some("https://sample.test"))] {
        hover_at(&mut a, &mut g, 0, col);
        let (x, y) = a.mouse;
        a.open_terminal_menu(x, y);
        let menu = a.menu.as_ref().unwrap();
        let row = |action| menu.entries.iter().position(|e| matches!(e, crate::menu::Entry::Item { action: value, .. } if *value == action));
        assert_eq!(row(Action::OpenLink).is_some(), expected.is_some());
        assert_eq!(row(Action::CopyLink).is_some(), expected.is_some());
        if let Some(target) = expected {
            a.menu.as_mut().unwrap().selected = row(Action::CopyLink);
            a.menu_key(Key::Enter);
            assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == target)));
        } else { a.close_menu(); }
    }
    let link = hover_at(&mut a, &mut g, 0, 0).unwrap();
    a.use_link(link, false);
    assert!(a.tab_toast.is_some());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Open(_) | Effect::OpenOutputPath { .. })));
}

#[test]
fn secret_menu_copies_only_the_clicked_value_and_toggle_remembers_the_mode() {
    use crate::config::MaskSecrets;
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::ToggleSecretMask);
    assert_eq!(a.config.privacy.mask_secrets, MaskSecrets::ScreenAndCopies);
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes[&pane].terminal.lock().feed(b"token=example rest");
    hover_at(&mut a, &mut g, 0, 7);
    let (x, y) = a.mouse;
    a.open_terminal_menu(x, y);
    assert_eq!(a.menu.as_ref().unwrap().secret.as_deref(), Some("example"));
    a.menu.as_mut().unwrap().selected = Some(0);
    a.menu_key(Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "example")));
    a.apply_setting("privacy.mask-secrets", "copies-and-exports".into());
    a.run(Action::ToggleSecretMask);
    assert_eq!(a.config.privacy.mask_secrets, MaskSecrets::Off);
    a.run(Action::ToggleSecretMask);
    assert_eq!(a.config.privacy.mask_secrets, MaskSecrets::CopiesAndExports);
    a.open_terminal_menu(x, y);
    assert_eq!(a.menu.as_ref().unwrap().secret.as_deref(), Some("example"));
    a.menu.as_mut().unwrap().selected = Some(0);
    a.menu_key(Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "example")));
    a.run(Action::ToggleSecretMask);
    a.open_terminal_menu(x, y);
    assert!(a.menu.as_ref().unwrap().secret.is_none());
}

#[test]
fn links_use_the_configured_modifier_at_mouse_down() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"see https://aster.dev/x ok");
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    let shift = Mods { shift: true, ..Mods::NONE };
    for (setting, required, wrong) in [("ctrl", ctrl, shift), ("shift", shift, ctrl)] {
        a.set_config(Config::parse(&format!("[terminal]\nlink-modifier = '{setting}'")).unwrap());
        a.frame(&mut g, false);
        let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
        let (x, y) = (inner.x + 8.0 * 6.5, inner.y + 8.0);
        for (down, up, opens) in [(Mods::NONE, required, false), (wrong, wrong, false), (required, Mods::NONE, true)] {
            a.on_event(Event::Modifiers(down));
            a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
            a.on_event(Event::Modifiers(up));
            a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
            assert_eq!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(t) if t == "https://aster.dev/x")), opens);
        }
    }
}

#[test]
fn executable_path_titles_fall_back_to_the_profile_name() {
    assert!(is_program_path("C:/WINDOWS/System32/OpenSSH/ssh.exe"));
    assert!(!is_program_path("vim notes.txt"));
    assert!(!is_program_path("C:/work"));
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"\x1b]0;C:/Windows/system32/cmd.exe\x07");
    a.woken();
    assert_eq!(a.tab_title(0), "local:a");
}

#[test]
fn opacity_reaches_the_backgrounds_only_where_the_window_can_show_it() {
    let (mut a, _) = app();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Surface { backdrop: crate::config::Backdrop::None, blur: 0.0 })));
    let mut config = Config::default();
    config.appearance.opacity = 0.5;
    config.appearance.backdrop = crate::config::Backdrop::Mica;
    a.set_config(config);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Surface { backdrop: crate::config::Backdrop::Mica, blur: 0.0 })));
    assert_eq!(a.theme.background.0 >> 24, 0xFF, "an opaque window keeps opaque backgrounds");
    a.set_surface(true, true);
    assert_eq!((a.theme.background.0 >> 24, a.theme.chrome.0 >> 24, a.theme.surface.0 >> 24), (128, 0, 0xFF));
    a.set_surface(true, false);
    assert_eq!(a.theme.chrome.0 >> 24, 128, "without a backdrop the tab bar is as clear as the terminal");
}

#[test]
fn background_blur_follows_opacity_without_discarding_the_saved_amount() {
    use crate::config::Backdrop;

    let (mut a, _) = app();
    a.take_effects();
    let mut config = Config::parse("[appearance]\nbackground-blur = 0.35\nbackdrop = 'mica'").unwrap();
    a.set_config(config.clone());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Surface { backdrop: Backdrop::Mica, blur: 0.0 })));

    config.appearance.opacity = 0.75;
    a.set_config(config.clone());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Surface { backdrop: Backdrop::Mica, blur: 0.35 })));

    config.appearance.opacity = 0.65;
    a.set_config(config.clone());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Surface { .. })));

    config.appearance.opacity = 1.0;
    a.set_config(config);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Surface { backdrop: Backdrop::Mica, blur: 0.0 })));
    assert_eq!(a.config().appearance.background_blur, 0.35);
}

#[test]
fn the_enter_that_picks_a_profile_does_not_reach_the_new_tab() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    key(&mut a, Key::Char('E'), CTRL_SHIFT);
    a.on_event(Event::Char('\u{5}'));
    for c in "local:b".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter, Mods::NONE);
    a.on_event(Event::Char('\r'));
    a.frame(&mut g, false);
    let e = a.take_effects();
    assert_eq!(spawns(&e).len(), 1);
    assert!(writes(&e).is_empty(), "{:?}", writes(&e));
}

#[test]
fn a_waiting_transfer_takes_typed_paths_drops_and_escape_instead_of_the_shell() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    a.transfer_offered(pane, PaneTransfer::AwaitingFiles);
    for c in r"C:\\notes.txt".chars() {
        a.on_event(Event::Char(c));
    }
    assert_eq!(a.offer(pane), Some(r"C:\\notes.txt"));
    key(&mut a, Key::Enter, Mods::NONE);
    a.on_event(Event::Char('\r'));
    let e = a.take_effects();
    assert!(writes(&e).is_empty(), "nothing reaches the remote shell");
    assert!(e.iter().any(|e| matches!(e, Effect::SendFiles { files, .. } if files == &[std::path::PathBuf::from(r"C:\\notes.txt")])));
    a.on_event(Event::DroppedFiles(vec!["/tmp/a".into(), "/tmp/b".into()]));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SendFiles { files, .. } if files.len() == 2)));
    key(&mut a, Key::Escape, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::CancelTransfer { .. })));
    assert_eq!(a.offer(pane), None);
    a.on_event(Event::Char('x'));
    assert_eq!(writes(&a.take_effects()), [b"x".to_vec()], "typing goes to the shell again");
}

const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, meta: false };

fn transfer_pane() -> (App, Gfx<Mono>, PaneId) {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = spawns(&a.take_effects())[0].0;
    (a, g, pane)
}

#[test]
fn incoming_files_wait_for_enter_before_they_are_received() {
    let (mut a, mut g, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Incoming);
    assert_eq!(a.transfer(pane), PaneTransfer::Incoming);
    assert_eq!(a.offer(pane), None, "no path field while files come in");
    a.frame(&mut g, false);
    a.offer_quiet = None;
    a.on_event(Event::Char('y'));
    key(&mut a, Key::Enter, Mods::NONE);
    a.on_event(Event::Char('\r'));
    let e = a.take_effects();
    assert!(writes(&e).is_empty(), "nothing reaches the remote side");
    assert!(e.iter().any(|e| matches!(e, Effect::AcceptTransfer { pane: p } if *p == pane)));
    assert_eq!(a.transfer(pane), PaneTransfer::Running);
}

#[test]
fn an_enter_already_on_its_way_does_not_accept_incoming_files() {
    let (mut a, _, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Incoming);
    key(&mut a, Key::Enter, Mods::NONE);
    assert!(writes(&a.take_effects()).is_empty());
    assert_eq!(a.transfer(pane), PaneTransfer::Incoming);
    a.last_frame = Some(Instant::now() + std::time::Duration::from_secs(1));
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(a.transfer(pane), PaneTransfer::Running);
}

#[test]
fn escape_refuses_incoming_files() {
    let (mut a, _, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Incoming);
    key(&mut a, Key::Escape, Mods::NONE);
    let e = a.take_effects();
    assert!(e.iter().any(|e| matches!(e, Effect::CancelTransfer { pane: p } if *p == pane)));
    assert!(!e.iter().any(|e| matches!(e, Effect::AcceptTransfer { .. })));
    assert_eq!(a.transfer(pane), PaneTransfer::None);
    a.on_event(Event::Char('x'));
    assert_eq!(writes(&a.take_effects()), [b"x".to_vec()]);
}

#[test]
fn escape_cancels_a_running_transfer() {
    let (mut a, mut g, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Running);
    a.frame(&mut g, false);
    key(&mut a, Key::Escape, Mods::NONE);
    a.on_event(Event::Char('\u{1b}'));
    let e = a.take_effects();
    assert!(writes(&e).is_empty());
    assert!(e.iter().any(|e| matches!(e, Effect::CancelTransfer { pane: p } if *p == pane)));
    assert_eq!(a.transfer(pane), PaneTransfer::None);
}

#[test]
fn ctrl_c_cancels_a_running_transfer_without_reaching_the_remote_side() {
    let (mut a, _, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Running);
    key(&mut a, Key::Char('C'), CTRL);
    a.on_event(Event::Char('\u{3}'));
    let e = a.take_effects();
    assert!(writes(&e).is_empty(), "{:?}", writes(&e));
    assert!(e.iter().any(|e| matches!(e, Effect::CancelTransfer { pane: p } if *p == pane)));
}

#[test]
fn other_keys_typing_pastes_and_drops_are_swallowed_while_a_transfer_runs() {
    let (mut a, _, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Running);
    for k in [Key::Enter, Key::Backspace, Key::Tab, Key::Up] {
        key(&mut a, k, Mods::NONE);
    }
    for c in "ls\r\t".chars() {
        a.on_event(Event::Char(c));
    }
    a.on_event(Event::Pasted("echo hi".into()));
    a.on_event(Event::DroppedFiles(vec!["/tmp/a".into()]));
    let e = a.take_effects();
    assert!(writes(&e).is_empty(), "{:?}", writes(&e));
    assert!(!e.iter().any(|e| matches!(e, Effect::CancelTransfer { .. } | Effect::SendFiles { .. } | Effect::AcceptTransfer { .. })));
    assert_eq!(a.transfer(pane), PaneTransfer::Running);
}

#[test]
fn the_end_of_a_transfer_removes_the_strip_and_returns_the_keyboard() {
    let (mut a, mut g, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::Running);
    a.transfer_offered(pane, PaneTransfer::None);
    assert_eq!(a.transfer(pane), PaneTransfer::None);
    a.frame(&mut g, false);
    a.on_event(Event::Char('x'));
    assert_eq!(writes(&a.take_effects()), [b"x".to_vec()]);
}

#[test]
fn awaiting_files_keeps_the_typed_path_when_the_same_state_repeats() {
    let (mut a, mut g, pane) = transfer_pane();
    a.transfer_offered(pane, PaneTransfer::AwaitingFiles);
    a.on_event(Event::Char('a'));
    a.transfer_offered(pane, PaneTransfer::AwaitingFiles);
    assert_eq!(a.offer(pane), Some("a"));
    a.frame(&mut g, false);
    a.transfer_offered(pane, PaneTransfer::Running);
    assert_eq!(a.offer(pane), None);
}

#[test]
fn a_translucent_window_paints_each_background_once_over_a_clear_frame() {
    let (mut a, mut g) = app();
    let mut config = Config::default();
    config.appearance.opacity = 0.6;
    a.set_config(config);
    a.set_surface(true, false);
    a.open_default_tab();
    a.frame(&mut g, false);
    assert_eq!(g.dl.clear.0 >> 24, 0, "the frame starts fully transparent");
    let alpha = (0.6f32 * 255.0).round() as u32;
    let content = a.chrome.content;
    let covering: Vec<_> = g.dl.instances.iter().filter(|i| i.color >> 24 == alpha && i.rect[0] <= content.x && i.rect[1] <= content.y + 1.0 && i.rect[2] >= content.w && i.rect[3] >= content.h).collect();
    assert_eq!(covering.len(), 1, "the terminal background is drawn once");
}

fn select_with(a: &mut App, mods: Mods, from: (usize, usize), to: (usize, usize), clicks: u8) {
    let m = a.metrics.unwrap();
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let at = |(col, row): (usize, usize), part: f32| (inner.x + m.w * (col as f32 + part), inner.y + m.h * (row as f32 + 0.5));
    let (x, y) = at(from, 0.2);
    a.on_event(Event::Modifiers(mods));
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks });
    let (x, y) = at(to, 0.8);
    a.on_event(Event::MouseMove { x, y });
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    a.on_event(Event::Modifiers(Mods::NONE));
}

fn selected(a: &App) -> String {
    a.focused_terminal().unwrap().lock().selection_text().unwrap_or_default()
}

#[test]
fn terminal_uses_the_arrow_over_text_and_empty_space_without_disabling_selection() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"abcdef");
    a.frame(&mut g, false);
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let metrics = a.metrics.unwrap();
    for (x, y) in [(inner.x + 1.0, inner.y + metrics.h / 2.0), (inner.right() - 20.0, inner.bottom() - 20.0)] {
        a.on_event(Event::MouseMove { x, y });
        assert_eq!(a.cursor_icon, CursorIcon::Default);
    }
    select_with(&mut a, Mods::NONE, (0, 0), (2, 0), 1);
    assert_eq!(a.cursor_icon, CursorIcon::Default);
    assert_eq!(selected(&a), "abc");
}

#[test]
fn alt_drag_selects_a_block_and_shift_click_extends_the_selection() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"abcdef\r\nghijkl\r\nmnopqr");
    a.frame(&mut g, false);
    select_with(&mut a, Mods { alt: true, ..Mods::NONE }, (1, 0), (3, 2), 1);
    assert_eq!(selected(&a), "bcd\nhij\nnop");
    select_with(&mut a, Mods::NONE, (0, 0), (2, 0), 1);
    assert_eq!(selected(&a), "abc");
    select_with(&mut a, Mods { shift: true, ..Mods::NONE }, (4, 1), (4, 1), 1);
    assert_eq!(selected(&a), "abcdef\nghijk");
}

#[test]
fn selecting_below_the_pane_scrolls_and_moves_the_endpoint_on_timer_ticks() {
    let (mut a, mut g) = app();
    a.set_system_animations(false);
    a.open_default_tab();
    a.frame(&mut g, false);
    let terminal = a.focused_terminal().unwrap().clone();
    let output = (0..100).map(|i| format!("row-{i:03}")).collect::<Vec<_>>().join("\r\n");
    terminal.lock().feed(output.as_bytes());
    terminal.lock().scroll(Scroll::Delta(3));
    a.frame(&mut g, false);
    a.take_effects();

    let rect = a.layout.panes[0].1;
    let inner = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, rect), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let x = inner.x + m.w * 6.75;
    let start_y = inner.y + m.h;
    let y = rect.bottom() + 1.0;
    let button = MouseButton::Left;
    a.on_event(Event::MouseDown { x, y: start_y, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y });
    let first = a.clock() + Duration::from_millis(50);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(1..=50))));
    assert!(selected(&a).ends_with("row-096"));

    a.on_timer_at(first);
    assert_eq!(terminal.lock().display_offset(), 2);
    assert!(selected(&a).ends_with("row-097"));
    a.on_timer_at(first + Duration::from_millis(50));
    assert_eq!(terminal.lock().display_offset(), 1);
    assert!(selected(&a).ends_with("row-098"));
    a.on_timer_at(first + Duration::from_millis(100));
    assert_eq!(terminal.lock().display_offset(), 0);
    assert!(selected(&a).ends_with("row-099"));
    a.take_effects();
    a.on_timer_at(first + Duration::from_millis(150));
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
}

#[test]
fn selection_scroll_stops_when_reentering_releasing_or_losing_the_pane() {
    let (mut a, mut g) = app();
    a.set_system_animations(false);
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    let terminal = a.terminal(pane).unwrap().clone();
    terminal.lock().feed(&b"history\r\n".repeat(128));
    let rect = a.layout.panes[0].1;
    let x = rect.x + 32.0;
    let inside = rect.y + 40.0;
    let outside = rect.y - 1.0;
    let button = MouseButton::Left;
    a.take_effects();

    a.on_event(Event::MouseDown { x, y: inside, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y: outside });
    a.on_timer_at(a.clock() + Duration::from_millis(50));
    assert_eq!(terminal.lock().display_offset(), 1);
    a.on_event(Event::MouseMove { x, y: inside });
    a.take_effects();
    a.on_timer_at(a.clock() + Duration::from_millis(200));
    assert_eq!(terminal.lock().display_offset(), 1);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));

    a.on_event(Event::MouseMove { x, y: outside });
    a.on_event(Event::MouseUp { x, y: outside, button });
    a.take_effects();
    a.on_timer_at(a.clock() + Duration::from_millis(200));
    assert_eq!(terminal.lock().display_offset(), 1);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));

    a.on_event(Event::MouseDown { x, y: inside, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y: outside });
    a.close_pane(pane);
    a.take_effects();
    a.on_timer_at(a.clock() + Duration::from_millis(200));
    assert_eq!(terminal.lock().display_offset(), 1);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
}

#[test]
fn alternate_screen_selection_and_mouse_reporting_do_not_arm_autoscroll() {
    let (mut a, mut g) = app();
    a.set_system_animations(false);
    a.open_default_tab();
    a.frame(&mut g, false);
    let terminal = a.focused_terminal().unwrap().clone();
    terminal.lock().feed(&b"history\r\n".repeat(128));
    let rect = a.layout.panes[0].1;
    let x = rect.x + 32.0;
    let inside = rect.y + 40.0;
    let outside = rect.y - 1.0;
    let button = MouseButton::Left;
    a.take_effects();

    terminal.lock().feed(b"\x1b[?1049h");
    a.on_event(Event::MouseDown { x, y: inside, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y: outside });
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
    a.on_event(Event::MouseUp { x, y: outside, button });

    terminal.lock().feed(b"\x1b[?1049l\x1b[?1002h\x1b[?1006h");
    a.take_effects();
    a.on_event(Event::MouseDown { x, y: inside, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y: outside });
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes.starts_with(b"\x1b[<32;"))));
    assert!(!effects.iter().any(|effect| matches!(effect, Effect::Timer(_))));
    assert_eq!(terminal.lock().display_offset(), 0);
}

#[test]
fn double_click_words_stop_at_the_configured_separators() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"path/to:file.rs end");
    a.frame(&mut g, false);
    select_with(&mut a, Mods::NONE, (3, 0), (3, 0), 2);
    assert_eq!(selected(&a), "path/to:file.rs");
    let mut config = Config::default();
    config.terminal.word_separator = " /:".into();
    a.set_config(config);
    select_with(&mut a, Mods::NONE, (9, 0), (9, 0), 2);
    assert_eq!(selected(&a), "file.rs");
}

#[test]
fn broadcast_input_reaches_every_pane_in_scope_until_its_bar_is_clicked() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.frame(&mut g, false);
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    let targets = |effects: &[Effect]| {
        let mut panes: Vec<PaneId> = effects.iter().filter_map(|e| if let Effect::Write { pane, bytes, .. } = e { (bytes == b"x").then_some(*pane) } else { None }).collect();
        panes.sort();
        panes
    };
    a.run(Action::BroadcastToAllTabs);
    a.on_event(Event::Char('x'));
    assert_eq!(targets(&a.take_effects()).len(), 3);
    a.run(Action::BroadcastToTab);
    a.on_event(Event::Char('x'));
    assert_eq!(targets(&a.take_effects()).len(), 1, "the active tab has one pane");
    a.activate(0);
    a.frame(&mut g, false);
    a.on_event(Event::Char('x'));
    assert_eq!(targets(&a.take_effects()).len(), 2);
    let (_, r) = a.layout.panes[1];
    a.on_event(Event::MouseDown { x: r.x + 20.0, y: r.bottom() - 5.0, button: MouseButton::Left, clicks: 1 });
    a.on_event(Event::MouseUp { x: r.x + 20.0, y: r.bottom() - 5.0, button: MouseButton::Left });
    assert_eq!(a.broadcast, None);
    a.on_event(Event::Char('x'));
    assert_eq!(targets(&a.take_effects()).len(), 1);
}

#[test]
fn broadcast_hint_matches_targets_across_zoom_float_and_exit() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::SplitRight);
    let focus = a.focused_pane().unwrap();
    a.frame(&mut g, false);
    assert!(!a.broadcast_hint(focus));
    a.open_default_tab();
    let other = a.focused_pane().unwrap();
    a.activate(0);
    a.tabs[0].zoomed = Some(focus);
    a.run(Action::ToggleFloating);
    for action in [Action::BroadcastToTab, Action::BroadcastToAllTabs] {
        a.run(action);
        a.frame(&mut g, false);
        let floating = a.visible_floating().unwrap();
        assert_eq!(a.paste_targets(), [floating]);
        assert!(!a.broadcast_hint(floating) && !a.broadcast_hint(focus));
        a.run(Action::ToggleFloating);
        a.frame(&mut g, false);
        let targets = a.paste_targets();
        assert_eq!(targets.contains(&other), a.broadcast == Some(Broadcast::AllTabs));
        assert!(a.broadcast_hint(focus));
        for (id, _) in &a.layout.panes {
            assert_eq!(a.broadcast_hint(*id), targets.contains(id));
        }
        a.run(Action::ToggleFloating);
    }
    a.run(Action::ToggleFloating);
    a.panes.get_mut(&focus).unwrap().exited = Some(None);
    assert!(!a.broadcast_hint(focus));
    assert!(!a.paste_targets().contains(&focus));
    a.activate(1);
    a.frame(&mut g, false);
    assert!(a.broadcast_hint(other));
}

#[test]
fn background_output_marks_the_tab_and_progress_reaches_the_taskbar() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    assert!(!a.tab_frame(0).activity);
    a.tabs[0].root.panes().iter().for_each(|p| a.panes[p].terminal.lock().feed(b"build done"));
    assert!(a.tab_frame(0).activity);
    assert!(!a.tab_frame(1).activity);
    a.focused_terminal().unwrap().lock().feed(b"\x1b]9;4;1;30\x07");
    a.frame(&mut g, false);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Progress(Some(p)) if p.percent == 30)));
    a.frame(&mut g, false);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Progress(_))), "unchanged progress is not sent again");
    a.activate(0);
    a.frame(&mut g, false);
    assert!(!a.tab_frame(0).activity);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Progress(None))));
    assert_eq!(a.tab_frame(1).progress.map(|p| p.state), Some(ProgressState::Normal));
}

#[test]
fn focus_follows_the_mouse_only_when_enabled() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.frame(&mut g, false);
    let (left, right) = (a.layout.panes[0], a.layout.panes[1]);
    assert_eq!(a.focused_pane(), Some(right.0));
    a.on_event(Event::MouseMove { x: left.1.x + 10.0, y: left.1.y + 10.0 });
    assert_eq!(a.focused_pane(), Some(right.0));
    let mut config = Config::default();
    config.panes.focus_follows_mouse = true;
    a.set_config(config);
    a.on_event(Event::MouseMove { x: left.1.x + 10.0, y: left.1.y + 10.0 });
    assert_eq!(a.focused_pane(), Some(left.0));
}

#[test]
fn reporting_a_problem_opens_a_prefilled_issue_with_the_version() {
    let (mut a, _) = app();
    a.run(Action::ReportProblem);
    let url = a.take_effects().into_iter().find_map(|e| if let Effect::Open(u) = e { Some(u) } else { None }).unwrap();
    assert!(url.starts_with("https://github.com/brano-san/Aster/issues/new?body="));
    assert!(url.contains(&format!("Aster%20{}%20on%20{}", env!("CARGO_PKG_VERSION"), std::env::consts::OS)));
    assert!(!url.contains(' ') && !url.contains('\n'));
    a.run(Action::OpenLog);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::OpenLog)));
}

#[test]
fn text_padding_shrinks_the_grid_from_every_edge() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = a.tabs[0].focus;
    let before = a.panes[&pane].size;
    let mut config = Config::default();
    config.terminal.padding_top = 40.0;
    config.terminal.padding_bottom = 40.0;
    config.terminal.padding_right = 40.0;
    config.terminal.padding_left = 40.0;
    a.set_config(config);
    a.frame(&mut g, false);
    let after = a.panes[&pane].size;
    assert!((8..=9).contains(&(before.cols - after.cols)), "68 px less width at 8 px per column");
    assert!(after.rows < before.rows);
}

#[test]
fn panes_use_the_profile_color_scheme_or_the_window_palette() {
    let (mut a, _) = app();
    let scheme = a.schemes.iter().find(|s| s.palette.background != a.palette.background).unwrap();
    let background = scheme.palette.background;
    a.palette.bold_is_bright = !scheme.palette.bold_is_bright;
    let mut themed = profile("custom:themed");
    themed.scheme = Some(scheme.name.clone());
    a.open_tab(themed);
    a.open_default_tab();
    let mut unknown = profile("custom:unknown");
    unknown.scheme = Some("unknown scheme".into());
    a.open_tab(unknown);

    let palette = a.pane_palette(a.tabs[0].focus);
    assert_eq!(palette.background, background);
    assert_ne!(palette.background, a.palette.background);
    assert_eq!(palette.bold_is_bright, a.palette.bold_is_bright);
    assert_eq!(a.pane_palette(a.tabs[1].focus).background, a.palette.background);
    assert_eq!(a.pane_palette(a.tabs[2].focus).background, a.palette.background);
}

#[test]
fn launching_a_settings_profile_by_keyboard_or_mouse_starts_it_in_the_background() {
    let (mut a, mut gfx) = app();
    a.frame(&mut gfx, false);
    a.select_profile_settings("local:b");
    a.frame(&mut gfx, false);
    for mouse in [false, true] {
        if mouse {
            let page = a.settings.as_ref().unwrap();
            let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| r.kind == crate::settings::RowKind::Item(page.selected)).unwrap();
            let button = crate::profiles_page::layout::row_action(row.rect, a.ui());
            a.on_event(Event::MouseDown { x: button.x + button.w / 2.0, y: button.y + button.h / 2.0, button: MouseButton::Left, clicks: 1 });
        } else {
            a.on_event(Event::Key { key: Key::F(5), mods: Mods::NONE, pressed: true });
        }
        a.frame(&mut gfx, false);
        let launched = spawns(&a.take_effects());
        assert_eq!(launched.len(), 1, "mouse launch = {mouse}");
        assert_eq!(a.panes[&launched[0].0].source_profile.id, "local:b");
        assert!(launched[0].1.cols > 2);
        assert_eq!(a.focused_pane(), Some(SETTINGS_PANE));
        assert!(a.settings_open());
    }
}

#[test]
fn terminal_scrollbar_navigates_a_full_scrollback() {
    use std::fmt::Write;

    let (mut a, mut g) = app();
    a.set_viewport(420, 600, 1.0);
    a.open_default_tab();
    a.frame(&mut g, false);
    let terminal = a.focused_terminal().unwrap().clone();
    let rows = terminal.lock().size().rows;
    let mut output = String::new();
    for line in 0..25_009 + rows {
        write!(output, "Line {line:05}\r\n").unwrap();
    }
    write!(output, "Line {:05}", 25_009 + rows).unwrap();
    terminal.lock().feed(output.as_bytes());
    assert_eq!(terminal.lock().history(), 25_000);
    assert_eq!(terminal.lock().display_offset(), 0);
    a.frame(&mut g, false);

    let rect = a.layout.panes[0].1;
    a.on_event(Event::MouseMove { x: rect.x + 20.0, y: rect.y + 50.0 });
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(terminal.lock().display_offset(), 3);
    a.on_event(Event::Wheel { dx: 0.0, dy: -1.0 });
    assert_eq!(terminal.lock().display_offset(), 0);

    let x = rect.right() - 7.0;
    let bottom = rect.bottom() - 12.0;
    let top = rect.y + 5.0;
    let button = MouseButton::Left;
    a.on_event(Event::MouseDown { x, y: bottom, button, clicks: 1 });
    a.on_event(Event::MouseMove { x, y: top });
    assert_eq!(terminal.lock().display_offset(), 25_000);
    assert_eq!(terminal.lock().line_text(0).0.trim_end(), "Line 00010");
    a.on_event(Event::MouseUp { x, y: top, button });

    a.on_event(Event::MouseDown { x, y: bottom, button, clicks: 1 });
    a.on_event(Event::MouseUp { x, y: bottom, button });
    assert_eq!(terminal.lock().display_offset(), 0);
}

#[test]
fn shift_wheel_scrolls_saved_lines_when_the_terminal_application_captures_the_mouse() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    let terminal = a.focused_terminal().unwrap().clone();
    terminal.lock().feed(&b"history\r\n".repeat(256));
    assert!(terminal.lock().history() > 3);
    let rect = a.layout.panes[0].1;
    a.on_event(Event::MouseMove { x: rect.x + 20.0, y: rect.y + 50.0 });
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(terminal.lock().display_offset(), 3);
    a.on_event(Event::Wheel { dx: 0.0, dy: -1.0 });
    terminal.lock().feed(b"\x1b[?1000h\x1b[?1006h");
    a.take_effects();

    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(terminal.lock().display_offset(), 0);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes.starts_with(b"\x1b[<64;"))));

    a.on_event(Event::Modifiers(Mods { shift: true, ..Mods::NONE }));
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(terminal.lock().display_offset(), 3);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn right_drag_selects_from_the_press_and_releases_only_for_its_button() {
    let (mut a, mut g) = app();
    let config = Config::parse("[hotkeys]\nselect-word = [{binding='Drag+Right', mouse-reporting='override'}]\nzoom-in=['DoubleClick+Middle']").unwrap();
    a.set_config(config);
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes[&pane].terminal.lock().feed(b"alpha beta gamma\x1b[?1000h");
    let r = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let (x, y) = (r.x + 1.5 * m.w, r.y + 0.5 * m.h);
    a.on_down(x, y, MouseButton::Right, 1);
    a.on_move(x + 6.0 * m.w, y);
    a.on_up(x, y, MouseButton::Left);
    assert!(matches!(a.drag, Drag::Select { button: MouseButton::Right, .. }));
    a.on_up(x + 6.0 * m.w, y, MouseButton::Right);
    assert_eq!(a.panes[&pane].terminal.lock().selection_text().as_deref(), Some("alpha beta"));
    assert_eq!(a.drag, Drag::None);
    let prev = a.zoom;
    a.on_down(x, y, MouseButton::Middle, 2);
    a.on_up(x, y, MouseButton::Middle);
    assert_eq!(prev, a.zoom);
    a.panes[&pane].terminal.lock().feed(b"\x1b[?1000l");
    a.last_click = None;
    a.on_down(x, y, MouseButton::Middle, 2);
    assert!(a.zoom > prev);
}

#[test]
fn mouse_reporting_wins_except_for_bindings_with_explicit_override() {
    let (mut a, mut g) = app();
    let mut config = a.config().clone();
    config.hotkeys = Config::parse("[hotkeys]\nzoom-in = ['MouseMiddle', 'WheelDown', { binding = 'Ctrl+WheelUp', mouse-reporting = 'override' }]").unwrap().hotkeys;
    a.set_config(config);
    a.open_default_tab();
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    let (_, rect) = a.layout.panes[0];
    let x = rect.x + 10.0;
    let y = rect.y + 10.0;
    let click = Event::MouseDown { x, y, button: MouseButton::Middle, clicks: 1 };
    let up = Event::MouseUp { x, y, button: MouseButton::Middle };
    a.on_event(click.clone());
    a.on_event(up.clone());
    let zoomed = a.zoom;
    a.panes[&pane].terminal.lock().feed(b"\x1b[?1000h\x1b[?1006h");
    a.take_effects();

    a.on_event(click);
    a.on_event(up);
    a.on_event(Event::Wheel { dx: 0.0, dy: -1.0 });
    assert_eq!(a.zoom, zoomed);
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes.starts_with(b"\x1b[<1;"))));
    assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes.starts_with(b"\x1b[<65;"))));

    a.on_event(Event::Modifiers(Mods { ctrl: true, ..Mods::NONE }));
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    a.on_event(Event::Modifiers(Mods::NONE));
    assert!(a.zoom > zoomed);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn modifier_only_shortcut_does_not_fire_after_typing_or_focus_loss() {
    let (mut a, _) = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("new-tab".to_owned(), vec!["Ctrl-Shift".to_owned()]);
    a.set_config(config);
    a.open_default_tab();
    let mods = Mods { ctrl: true, shift: true, ..Mods::NONE };
    a.on_event(Event::Modifiers(mods));
    a.on_event(Event::Key { key: Key::Char('X'), mods, pressed: true });
    a.on_event(Event::Modifiers(Mods::NONE));
    assert_eq!(a.tabs.len(), 1);
    a.on_event(Event::Modifiers(mods));
    a.on_event(Event::Focus(false));
    a.on_event(Event::Modifiers(Mods::NONE));
    assert_eq!(a.tabs.len(), 1);
    a.on_event(Event::Focus(true));
    a.on_event(Event::Modifiers(mods));
    a.on_event(Event::Modifiers(Mods::NONE));
    assert_eq!(a.tabs.len(), 2);
}

#[test]
fn released_modifier_binding_commits_an_mru_switch_immediately() {
    let (mut a, _) = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("next-mru-tab".to_owned(), vec!["Ctrl-Shift".to_owned()]);
    a.set_config(config);
    a.open_default_tab();
    a.open_default_tab();
    assert_eq!(a.active, 1);
    a.on_event(Event::Modifiers(Mods { ctrl: true, shift: true, ..Mods::NONE }));
    a.on_event(Event::Modifiers(Mods::NONE));
    assert_eq!(a.active, 0);
    assert!(a.mru.selection().is_none());
}

#[test]
fn paste_path_quotes_for_the_active_shell_and_only_writes_to_its_pane() {
    let (mut app, mut gfx) = app();
    app.open_tab(Profile::new("local:cmd", "CMD", "cmd.exe", &[]));
    app.open_tab(Profile::new("local:ps", "PowerShell", "pwsh.exe", &[]));
    app.frame(&mut gfx, false);
    app.take_effects();
    app.broadcast = Some(Broadcast::AllTabs);
    let pane = app.focused_pane().unwrap();
    app.paste_path(r"C:\Work & Notes\a'b.txt");
    app.paste_path(r"C:\work\a.txt");
    let writes: Vec<_> = app.take_effects().into_iter().filter_map(|effect| match effect {
        Effect::Write { pane, bytes, .. } => Some((pane, bytes)),
        _ => None,
    }).collect();
    assert_eq!(writes, [
        (pane, br"'C:\Work & Notes\a''b.txt'".to_vec()),
        (pane, br"C:\work\a.txt".to_vec()),
    ]);
    app.active = 0;
    app.frame(&mut gfx, false);
    let pane = app.focused_pane().unwrap();
    app.paste_path(r"C:\Work & Notes\a.txt");
    assert!(app.take_effects().into_iter().any(|effect| matches!(effect, Effect::Write { pane: target, bytes, .. } if target == pane && bytes == br#""C:\Work & Notes\a.txt""#)));
}

#[test]
fn printable_altgr_reaches_the_pane_under_disambiguation() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let native = |key, mods, pressed, character, text: &str| Event::NativeKey {
        key: Key::Char(key), mods, pressed, details: crate::keyboard_protocol::KeyDetails { altgr: key == 'Q', unmodified: Some(character), text: text.into(), ..Default::default() },
    };
    a.focused_terminal().unwrap().lock().feed(b"\x1b[>1u");
    a.take_effects();
    a.on_event(native('Q', Mods { alt: true, ctrl: true, ..Mods::NONE }, true, 'q', "@"));
    a.on_event(Event::Char('@'));
    assert_eq!(writes(&a.take_effects()), [b"@"]);
    a.on_event(native('1', Mods { alt: true, ctrl: true, ..Mods::NONE }, true, '1', "1"));
    assert_eq!(writes(&a.take_effects()), [b"\x1b[49;7u"]);
}


#[test]
fn reported_letter_releases_after_control_is_up() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let native = |key, mods, pressed, character, text: &str| Event::NativeKey {
        key: Key::Char(key), mods, pressed, details: crate::keyboard_protocol::KeyDetails { unmodified: Some(character), text: text.into(), ..Default::default() },
    };
    a.focused_terminal().unwrap().lock().feed(b"\x1b[>3u");
    a.take_effects();
    a.on_event(native('J', Mods { ctrl: true, ..Mods::NONE }, true, 'j', "\n"));
    a.on_event(native('J', Mods::NONE, false, 'j', ""));
    assert_eq!(writes(&a.take_effects()), [b"\x1b[106;5u".as_slice(), b"\x1b[106;1:3u"]);
}


thread_local! { pub(super) static MODE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn one_mode_snapshot_per_key_press() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    a.take_effects();
    let terminal = a.focused_terminal().unwrap();
    for (mode, arrow) in [("", b"\x1b[A"), ("\x1b[?1h", b"\x1bOA"), ("\x1b[?1l\x1b[>3u", b"\x1b[A")] {
        terminal.lock().feed(mode.as_bytes());
        MODE_READS.set(0);
        a.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: true });
        assert_eq!(MODE_READS.get(), 1);
        assert_eq!(writes(&a.take_effects()), [arrow]);
    }
    terminal.lock().feed(b"\x1b[<u");
    a.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: false });
    assert_eq!(MODE_READS.get(), 2);
    assert!(writes(&a.take_effects()).is_empty());
}

#[test]
fn plain_text_keys_report_release_with_only_the_event_flag() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let native = |key, mods, pressed, character, text: &str| Event::NativeKey {
        key: Key::Char(key), mods, pressed, details: crate::keyboard_protocol::KeyDetails { unmodified: Some(character), text: text.into(), ..Default::default() },
    };
    a.focused_terminal().unwrap().lock().feed(b"\x1b[>2u");
    a.take_effects();
    a.on_event(native('J', Mods::NONE, true, 'j', "j"));
    a.on_event(Event::Char('j'));
    let mut repeat = native('J', Mods::NONE, true, 'j', "j");
    if let Event::NativeKey { details, .. } = &mut repeat { details.repeat = true; }
    a.on_event(repeat);
    a.on_event(Event::Char('j'));
    a.on_event(native('J', Mods::NONE, false, 'j', ""));
    assert_eq!(writes(&a.take_effects()), [b"j".as_slice(), b"j", b"\x1b[106;1:3u"]);
}


#[test]
fn fixture_view_preserves_its_grid_when_the_pane_resizes() {
    let (mut a, mut gfx) = app();
    let size = Size::new(12, 3);
    let terminal = Terminal::new(size, Default::default(), Arc::new(|_| {}));
    a.debug_view_ready(Ok(crate::debug_output::Loaded { terminal: Box::new(terminal), fixture: true, mismatch: false }));
    for width in [1100, 360] {
        a.set_viewport(width, 420, 1.0);
        a.frame(&mut gfx, false);
        assert_eq!(a.focused_terminal().unwrap().lock().size(), size);
    }
}


#[test]
fn command_history_duration_units_follow_the_elapsed_time() {
    let duration = crate::command_output::duration;
    assert_eq!([850, 12400, 185000, 3720000].map(duration), ["850 ms", "12.4 s", "3 min 5 s", "1 h 2 min"]);
    assert_eq!([59949,59950,59999,60000].map(duration), ["59.9 s","1 min 0 s","1 min 0 s","1 min 0 s"]);
    crate::i18n::set_language("ru");
    assert!(duration(12400).starts_with("12,4 "));
    crate::i18n::set_language("en");
}

#[test]
fn routed_terminal_replies_do_not_become_multiplexer_input() {
    let (mut app, _) = app();
    app.open_default_tab();
    let pane = app.focused_pane().unwrap();
    let generation = app.panes[&pane].generation;
    app.multiplexers.routes.insert(pane, (pane + 1, 2));
    app.take_effects();
    app.apply_terminal_event(pane, generation, VtEvent::Write(b"reply".to_vec()));
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn multiplexer_mapping_requires_our_listing_and_obeys_the_window_limit() {
    use aster_vt::multiplexer::{Event as Mux, Layout};
    let (mut a, _) = app();
    a.open_default_tab();
    let source = a.focused_pane().unwrap();
    a.mux_event(source, Mux::Enter);
    let list = a.take_effects().into_iter().find_map(|e| match e {
        Effect::Write { bytes, .. } if bytes.starts_with(b"list-windows") => String::from_utf8(bytes).ok(),
        _ => None,
    }).unwrap();
    let nonce = list.split("ASTER:").nth(1).unwrap().split_whitespace().next().unwrap().parse::<u64>().unwrap();
    a.mux_event(source, Mux::Tree(1, Layout::Pane(1)));
    a.mux_event(source, Mux::Listed(nonce.wrapping_add(1), 1, Layout::Pane(1), "wrong".into()));
    assert_eq!(a.tabs.len(), 1);
    a.mux_event(source, Mux::Listed(nonce, 1, Layout::Pane(1), "valid".into()));
    a.mux_event(source, Mux::ListEnd(Some(nonce), true));
    for id in 2..40 { a.mux_event(source, Mux::Tree(id, Layout::Pane(id))); }
    assert_eq!(a.tabs.len(), 33);
    assert_eq!(a.multiplexers.routes.len(), 32);
    a.take_effects();
    a.mux_event(source, Mux::Session);
    a.mux_event(source, Mux::Window(41));
    a.mux_event(source, Mux::Listed(nonce, 2, Layout::Pane(2), "retained".into()));
    a.mux_event(source, Mux::ListEnd(Some(nonce), true));
    assert_eq!(a.multiplexers.routes.len(), 1);
    assert_eq!(a.tabs.len(), 2);
    assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Write {bytes,..} if bytes.starts_with(b"display-message"))).count(), 2);
    a.mux_event(source, Mux::ListEnd(Some(nonce), false));
    a.mux_event(source, Mux::Window(41));
    assert!(!a.take_effects().is_empty());
    a.mux_event(source, Mux::ListEnd(None,true));
    a.mux_event(source, Mux::ListStart(nonce));
    a.mux_event(source, Mux::Listed(nonce, 3, Layout::Pane(3), "new".into()));
    a.mux_event(source, Mux::ListEnd(Some(nonce), false));
    assert_eq!(a.tabs.len(), 3);
    a.mux_event(source, Mux::Exit);
    a.take_effects();
    a.mux_event(source, Mux::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write {bytes,..} if bytes.starts_with(b"list-windows"))));
}

#[test]
fn persistent_ssh_reconnects_on_transport_loss_and_reports_missing_program() {
    let (mut a, _) = app();
    let mut profile = Profile { name: "Remote".into(), ssh: Some("user@host".into()), ..Default::default() };
    profile.ssh_options.get_or_insert_with(Default::default).remote_session = Some(true);
    a.open_tab(profile);
    let pane = a.focused_pane().unwrap();
    a.exited(pane, Some(127));
    assert!(a.panes[&pane].reconnect_at.is_none());
    assert!(a.panes[&pane].terminal.lock().debug_dump().contains("multiplexer is not installed"));
}

#[test]
fn primary_selection_is_published_once_on_release_with_copy_on_select_off() {
    let (mut a, _, _) = transfer_pane();
    a.config.terminal.copy_on_select = false;
    a.set_primary_selection_enabled(true);
    a.focused_terminal().unwrap().lock().feed(b"hello world");
    let r = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let y = r.y + 0.5 * m.h;
    a.on_event(Event::MouseDown { x: r.x + 0.2 * m.w, y, button: MouseButton::Left, clicks: 1 });
    for col in [1.8, 2.8, 4.8] {
        a.on_event(Event::MouseMove { x: r.x + col * m.w, y });
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetPrimarySelection(_) | Effect::SetClipboard(_))));
    }
    a.on_event(Event::MouseUp { x: r.x + 4.8 * m.w, y, button: MouseButton::Left });
    let effects = a.take_effects();
    let primary: Vec<_> = effects.iter().filter_map(|e| if let Effect::SetPrimarySelection(text) = e { Some(text.as_str()) } else { None }).collect();
    assert_eq!(primary, ["hello"]);
    assert!(!effects.iter().any(|e| matches!(e, Effect::SetClipboard(_) | Effect::SetClipboardHtml { .. })));
}

fn primary_request(a: &mut App) -> crate::input::PasteTarget {
    a.take_effects().into_iter().find_map(|e| if let Effect::RequestPrimaryPaste(target) = e { Some(target) } else { None }).unwrap()
}

#[test]
fn middle_paste_uses_primary_with_brackets_and_the_normal_warnings() {
    let (mut a, _, pane) = transfer_pane();
    a.set_primary_selection_enabled(true);
    a.panes.get_mut(&pane).unwrap().pending = None;
    let r = view::pane_inner_with(a.pane_terminal_rect(a.layout.panes[0].0, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let click = Event::MouseDown { x: r.x + 10.0, y: r.y + 10.0, button: MouseButton::Middle, clicks: 1 };
    a.config.terminal.paste_on_middle_click = false;
    a.on_event(click.clone());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::RequestPrimaryPaste(_) | Effect::RequestTargetedPaste(_))));
    a.config.terminal.paste_on_middle_click = true;
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.on_event(click.clone());
    let target = primary_request(&mut a);
    a.on_event(target.event("one\ntwo".into()));
    assert_eq!(writes(&a.take_effects()), [b"\x1b[200~one\rtwo\x1b[201~".to_vec()]);
    a.on_event(click.clone());
    let target = primary_request(&mut a);
    a.on_event(target.event(String::new()));
    assert!(writes(&a.take_effects()).is_empty());
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004l");
    a.on_event(click);
    let target = primary_request(&mut a);
    a.on_event(target.event("one\ntwo".into()));
    assert!(a.paste_confirm().is_some());
    assert!(writes(&a.take_effects()).is_empty());
}

#[test]
fn palette_drag_sets_primary_and_middle_click_inserts_at_the_shaped_offset() {
    let (mut a, mut gfx, _) = transfer_pane();
    a.set_primary_selection_enabled(true);
    a.open_overlay(OverlayKind::Commands);
    a.paste("до猫me".into());
    a.frame(&mut gfx, false);
    let r = view::overlay_geometry(&a, a.overlay.as_ref().unwrap()).input;
    let x = r.x + (14.0 * a.ui()).round();
    let y = r.y + r.h / 2.0;
    a.on_event(Event::MouseDown { x: x + 8.0, y, button: MouseButton::Left, clicks: 1 });
    a.on_event(Event::MouseMove { x: x + 24.0, y });
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetPrimarySelection(_))));
    a.on_event(Event::MouseUp { x: x + 24.0, y, button: MouseButton::Left });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetPrimarySelection(t) if t == "о猫")));
    let click = Event::MouseDown { x: x + 8.0, y, button: MouseButton::Middle, clicks: 1 };
    a.on_event(click.clone());
    let target = primary_request(&mut a);
    a.on_event(target.event("42".into()));
    assert_eq!(a.overlay.as_ref().unwrap().query, "д42о猫me");
    a.frame(&mut gfx, false);
    a.on_event(click);
    let target = primary_request(&mut a);
    a.close_overlay();
    a.on_event(target.event("stale".into()));
    assert!(writes(&a.take_effects()).is_empty());
}

#[test]
fn primary_paste_targets_search_settings_sftp_and_rename_fields() {
    fn insert(a: &mut App, r: Rect, padding: f32) {
        let x = r.x + padding + 8.0;
        a.on_event(Event::MouseDown { x, y: r.y + r.h / 2.0, button: MouseButton::Middle, clicks: 1 });
        let target = primary_request(a);
        a.on_event(target.event("+".into()));
        assert_eq!(a.active_field().unwrap().1, "a+bc");
        a.on_event(Event::Key { key: Key::Char('A'), mods: CTRL, pressed: true });
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetPrimarySelection(t) if t == "a+bc")));
    }
    let (mut a, mut gfx, pane) = transfer_pane();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.set_primary_selection_enabled(true);
    a.open_search();
    a.paste("abc".into());
    a.frame(&mut gfx, false);
    let r = a.search_geometry().unwrap().field;
    insert(&mut a, r, 0.0);
    a.close_search();
    a.start_rename(0);
    a.rename.as_mut().unwrap().text = "abc".into();
    a.frame(&mut gfx, false);
    let r = a.chrome.tabs[0].rect;
    insert(&mut a, r, 12.0);
    a.commit_rename();
    a.files = Some(crate::files::FilesPage::new(pane, "host".into()));
    a.files.as_mut().unwrap().prompt = Some(crate::files::Prompt::GoTo("abc".into()));
    a.frame(&mut gfx, false);
    let r = a.files_geometry().unwrap().path;
    insert(&mut a, r, 10.0);
    a.close_files();
    a.run(Action::Settings);
    a.paste("abc".into());
    a.frame(&mut gfx, false);
    let r = a.settings_geometry().unwrap().field;
    insert(&mut a, r, 10.0);
}

#[test]
fn hidden_tabs_keep_row_caches_for_quick_switches_and_release_them_later() {
    let (mut a, mut gfx) = app();
    a.open_tab(profile("local:a"));
    a.open_tab(profile("local:b"));
    a.activate(0);
    a.frame(&mut gfx, false);
    let first = a.focused_pane().unwrap();
    assert!(!a.panes[&first].row_cache.rows.is_empty());
    a.activate(1);
    a.frame(&mut gfx, false);
    a.frame(&mut gfx, false);
    let second = a.focused_pane().unwrap();
    assert!(!a.panes[&first].row_cache.rows.is_empty());
    let later = a.clock() + Duration::from_secs(31);
    a.frame_at(&mut gfx, false, later);
    assert!(a.panes[&first].row_cache.rows.is_empty());
    assert!(!a.panes[&second].row_cache.rows.is_empty());
    a.frame_at(&mut gfx, false, later + Duration::from_secs(60));
    assert!(!a.panes[&second].row_cache.rows.is_empty());
}

#[test]
fn set_config_rebuilds_profiles_and_bindings_when_their_settings_change() {
    let (mut a, _) = app();
    let mut config = a.config().clone();
    config.profiles.push(profile("custom"));
    a.set_config(config.clone());
    assert!(a.profiles.iter().any(|p| p.id == "custom"));
    config.hotkeys.insert("split-right".into(), vec!["Ctrl-K Ctrl-R".into()]);
    a.set_config(config.clone());
    assert!(a.keymap.bindings_of(&Action::SplitRight).any(|b| crate::keymap::format_binding(b) == "Ctrl-K Ctrl-R"));
    config.profiles.clear();
    a.set_config(config);
    assert!(!a.profiles.iter().any(|p| p.id == "custom"));
    assert!(a.keymap.bindings_of(&Action::SplitRight).any(|b| crate::keymap::format_binding(b) == "Ctrl-K Ctrl-R"));
}

#[test]
fn prompt_click_clearing_selection_sends_no_cursor_keys() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    let terminal = a.terminal(pane).unwrap();
    terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07abcd");
    terminal.lock().select_all();
    let grid = view::pane_inner_with(a.pane_terminal_rect(pane, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let (x, y) = (grid.x + m.w * 3.1, grid.y + m.h * 0.5);
    a.on_down(x, y, MouseButton::Left, 1);
    a.on_up(x, y, MouseButton::Left);
    assert!(!a.terminal(pane).unwrap().lock().has_selection());
    assert!(writes(&a.take_effects()).is_empty());
}

#[test]
fn snippets_always_filter_controls_in_raw_paste_mode() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.config.terminal.paste_raw_controls = true;
    a.paste_snippet_text("left\x03right", false);
    assert_eq!(writes(&a.take_effects()), [b"left right".to_vec()]);
}

#[test]
fn paths_of_panes_in_another_environment_never_open_a_local_program() {
    for profile in [
        Profile { ssh: Some("user@host".into()), ..Default::default() },
        Profile { id: "local:wsl:x".into(), command: "wsl.exe".into(), ..Default::default() },
    ] {
        let (mut a, mut gfx) = app();
        a.open_tab(profile);
        a.frame(&mut gfx, false);
        let pane = a.focused_pane().unwrap();
        a.take_effects();
        for (target, explicit) in [("/srv/log.txt:12:3", false), ("C:/Windows/System32/calc.exe", false), ("file://host/share/run.exe", false), ("file://host/share/run.exe", true)] {
            a.tab_toast = None;
            a.use_link(HoverLink { pane, target: target.into(), explicit, segments: Vec::new() }, false);
            let effects = a.take_effects();
            assert!(!effects.iter().any(|e| matches!(e, Effect::Open(_) | Effect::OpenOutputPath { .. })), "{target}");
            assert_eq!(a.tab_toast.as_ref().unwrap().text, "This path belongs to another environment", "{target}");
        }
        a.use_link(HoverLink { pane, target: "https://aster.dev".into(), explicit: false, segments: Vec::new() }, false);
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(url) if url == "https://aster.dev")));
    }
}

#[test]
fn correction_accepts_only_an_untouched_prompt() {
    use crate::corrections::Offer;
    let (mut a, mut gfx) = app();
    a.config.terminal.suggest_corrections = true;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    a.take_effects();
    for input in 0..6 {
        a.panes.get_mut(&pane).unwrap().correction = Some(Offer::Ready("fixed".into()));
        match input {
            0 => a.on_event(Event::Char('l')),
            1 => key(&mut a, Key::Left, Mods::NONE),
            2 => key(&mut a, Key::Backspace, Mods::NONE),
            3 => a.send_paste(pane, "ls", 0, 0),
            4 => a.send_paste(pane, "ls", 1, 1),
            _ => {}
        }
        a.take_effects();
        key(&mut a, Key::Enter, Mods::NONE);
        assert_eq!(writes(&a.take_effects()), [if input == 5 { b"fixed".to_vec() } else { b"\r".to_vec() }]);
        assert!(a.panes[&pane].correction.is_none());
    }
    let p = a.panes.get_mut(&pane).unwrap();
    p.correction = Some(Offer::Looking("fixd".into()));
    let (generation, seq) = (p.generation, p.command_seq);
    a.on_event(Event::Char('x'));
    a.executable_found(pane, generation, seq, Some("fixed".into()));
    assert!(a.panes[&pane].correction.is_none());
}

#[test]
fn directory_correction_matches_the_shell_executable() {
    for (program, expected) in [
        (r"C:\system\PowerShell.EXE", "New-Item -ItemType Directory -Path logs | Out-Null; Set-Location logs"),
        ("pwsh.exe", "New-Item -ItemType Directory -Path logs && cd logs"),
    ] {
        let (mut a, mut gfx) = app();
        a.config.terminal.suggest_corrections = true;
        a.open_tab(Profile::new("local:test", "Shell", program, &[]));
        a.frame(&mut gfx, false);
        let id = a.focused_pane().unwrap();
        a.terminal(id).unwrap().lock().feed(b"\x1b]133;A\x07> \x1b]133;B\x07cd logs\r\n\x1b]133;C\x07Cannot find path\r\n\x1b]133;D;1\x07");
        a.offer_correction(id, Some(1));
        let Some(crate::corrections::Offer::Ready(text)) = &a.panes[&id].correction else { panic!() };
        assert_eq!(text, expected);
    }
}

#[test]
fn secret_hover_needs_ctrl_and_only_changed_targets_redraw() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::ToggleSecretMask);
    a.frame(&mut g, false);
    a.focused_terminal().unwrap().lock().feed(b"token=example rest\r\nhttps://example.test/?key=sample");
    hover_at(&mut a, &mut g, 0, 7);
    let (x, y) = a.mouse;
    let step = a.metrics.unwrap().w;
    a.dirty = false;
    a.on_move(x + step, y);
    assert!(!a.dirty);
    assert!(a.hovered_secret(a.mouse, a.mouse_mods.ctrl).is_none());
    a.on_event(Event::Modifiers(Mods { ctrl: true, ..Mods::NONE }));
    assert_eq!(a.hovered_secret(a.mouse, a.mouse_mods.ctrl).unwrap().1, "example");
    assert!(a.dirty);
    a.dirty = false;
    a.on_move(x, y);
    assert!(!a.dirty);
    a.on_move(x + step * 9.0, y);
    assert!(a.dirty);
    a.config.terminal.link_modifier = LinkModifier::Shift;
    a.on_move(x, y);
    assert_eq!(a.hovered_secret(a.mouse, a.mouse_mods.ctrl).unwrap().1, "example");
    a.config.terminal.link_modifier = LinkModifier::None;
    a.on_event(Event::Modifiers(Mods::NONE));
    assert!(hover_at(&mut a, &mut g, 1, 4).is_some());
    a.dirty = false;
    a.on_move(a.mouse.0 + step, a.mouse.1);
    assert!(!a.dirty);
}

#[test]
fn glyphs_use_linear_blending_on_images_and_translucent_surfaces() {
    use aster_gfx::render::kind;
    let (mut app, mut gfx) = app();
    app.open_default_tab();
    app.frame(&mut gfx, false);
    app.panes[&app.focused_pane().unwrap()].terminal.lock().feed(b"Text");
    let mut flags = |app: &mut App| {
        app.frame(&mut gfx, false);
        gfx.dl.instances.iter().find(|i| i.kind == kind::TERMINAL_GLYPH).unwrap().border
    };
    assert_eq!(flags(&mut app), 2.0);
    app.config.appearance.background_image_opacity = 0.6;
    app.background.bitmap = Some(crate::background::Bitmap { source_size: [1, 1], size: [1, 1], rgba: vec![0, 0, 0, 255] });
    assert_eq!(flags(&mut app), 1.0);
    app.config.appearance.background_image_opacity = 0.0;
    assert_eq!(flags(&mut app), 2.0);
    app.config.appearance.opacity = 0.8;
    app.set_surface(true, false);
    assert_eq!(flags(&mut app), 1.0);
    app.config.font.thicken = true;
    assert_eq!(flags(&mut app), 5.0);
    app.set_surface(false, false);
    assert_eq!(flags(&mut app), 6.0);
}

#[test]
fn typing_hides_the_pointer_until_movement_blur_or_disabling_the_setting() {
    let (mut a, mut gfx) = app_with_chord();
    a.on_event(Event::Char('x'));
    a.on_event(Event::Char('y'));
    assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Cursor(CursorIcon::Hidden))).count(), 1);
    a.on_event(Event::MouseMove { x: 120.0, y: 180.0 });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Cursor(CursorIcon::Default))));
    a.on_event(Event::Preedit(Preedit::new("x".into(), None)));
    assert!(a.pointer_hidden);
    a.on_event(Event::Focus(false));
    assert!(!a.pointer_hidden);
    a.on_event(Event::Focus(true));
    a.on_event(Event::Char('x'));
    assert!(a.pointer_hidden);
    let mut config = a.config.clone();
    config.mouse.hide_while_typing = false;
    a.set_config(config);
    a.frame(&mut gfx, false);
    a.on_event(Event::Char('y'));
    assert!(!a.pointer_hidden);
}

#[test]
fn read_only_preserves_mouse_reports_and_local_scroll() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::ToggleReadOnly);
    a.frame(&mut g, false);
    let id = a.focused_pane().unwrap();
    let vt = a.panes[&id].terminal.clone();
    vt.lock().feed(&b"data\r\n".repeat(200));
    let rect = a.layout.panes[0].1;
    assert!(a.pane_header(id, rect).h > 0.0);
    let (x, y) = (rect.x + 120.0, rect.y + 120.0);
    a.on_event(Event::MouseMove { x, y });
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert!(vt.lock().display_offset() > 0);
    vt.lock().feed(b"\x1b[?1000h\x1b[?1006h");
    a.take_effects();
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { pane, bytes, .. } if *pane == id && bytes.starts_with(b"\x1b[<"))));
}

#[test]
fn wheel_lines_clamp_accumulate_and_leave_precise_scrolling_unchanged() {
    let (mut a, mut g) = app();
    a.set_config(Config::parse("[mouse]\nwheel-lines=9").unwrap());
    a.open_default_tab();
    a.frame(&mut g, false);
    let vt = a.focused_terminal().unwrap().clone();
    vt.lock().feed(&b"data\r\n".repeat(256));
    let rect = a.layout.panes[0].1;
    a.on_event(Event::MouseMove { x: rect.x + 20.0, y: rect.y + 50.0 });
    for expected in [4, 9] {
        a.on_event(Event::Wheel { dx: 0.0, dy: 0.5 });
        assert_eq!(vt.lock().display_offset(), expected);
    }
    a.on_event(Event::PreciseWheel { dx: 0.0, dy: 120.0, pixels_per_notch: 120.0 });
    assert_eq!(vt.lock().display_offset(), 12);
    for (setting, expected) in [(0, 13), (60, 33)] {
        a.config.mouse.wheel_lines = setting;
        a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
        assert_eq!(vt.lock().display_offset(), expected);
    }
}

#[test]
fn resize_overlay_tracks_changed_grids_expires_and_respects_the_switch() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.frame(&mut g, false);
    assert!(a.panes.values().all(|p| p.resize_until.is_none()));
    let start = a.clock();
    a.run(Action::PaneResizeLeft);
    a.frame_at(&mut g, false, start);
    let end = start + Duration::from_secs(1);
    assert!(a.panes.values().all(|p| p.resize_until == Some(end)));
    a.on_timer_at(end);
    assert!(a.panes.values().all(|p| p.resize_until.is_none()));
    a.on_event(Event::Resized { width: 1200, height: 800 });
    a.frame_at(&mut g, false, end);
    assert!(a.panes.values().all(|p| p.resize_until.is_some()));
    a.on_timer_at(end + Duration::from_secs(1));
    a.set_config(Config::parse("[window]\nresize-overlay = 'off'").unwrap());
    a.run(Action::PaneResizeRight);
    a.frame(&mut g, false);
    assert!(a.panes.values().all(|p| p.resize_until.is_none()));
}

#[test]
fn initial_window_grid_uses_current_font_chrome_headers_and_padding() {
    let (mut a, mut g) = app();
    assert!(a.initial_client_size(&mut g).is_none());
    let config = Config::parse("[window]\ncolumns=120\nrows=40\nstart-state='full-screen'\nremember-geometry=false\n[appearance]\npane-titles=true\n[terminal]\npadding-left=13\npadding-bottom=9").unwrap();
    assert_eq!(config.window.start_state, crate::config::StartState::FullScreen);
    assert!(!config.window.remember_geometry);
    a.set_config(config);
    a.open_default_tab();
    a.set_viewport(1000, 700, 1.25);
    let (width, height) = a.initial_client_size(&mut g).unwrap();
    a.set_viewport(width, height, 1.25);
    a.frame(&mut g, false);
    assert_eq!(a.panes[&a.focused_pane().unwrap()].size, Size::new(120, 40));
    a.config.window.columns = 0;
    a.set_viewport(900, 600, 1.25);
    assert_eq!(a.initial_client_size(&mut g), Some((900, height)));
}

#[test]
fn serial_launch_scans_once_and_chooses_a_port_before_the_speed() {
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile(":?,7E2"));
    let pane = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    a.frame(&mut gfx, false);
    let effects = a.take_effects();
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::ListSerialPorts(id) if *id == pane)).count(), 1);
    assert!(spawns(&effects).is_empty());
    a.serial_ports_ready(pane, Vec::new());
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ListSerialPorts(_))));
    a.serial_ports_ready(pane, vec![("COM1".into(), String::new()), ("COM2".into(), "USB".into())]);
    key(&mut a, Key::Down, Mods::NONE);
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::SerialSpeed(pane));
    key(&mut a, Key::Enter, Mods::NONE);
    a.frame(&mut gfx, false);
    assert_eq!(spawns(&a.take_effects())[0].1.serial.as_deref(), Some("COM2:115200,7E2"));
    assert_eq!(a.panes[&pane].profile.serial.as_deref(), Some(":?,7E2"));
}

#[test]
fn serial_launch_uses_the_only_available_port() {
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile(""));
    a.frame(&mut gfx, false);
    a.serial_ports_ready(a.focused_pane().unwrap(), vec![("COM8".into(), String::new())]);
    a.frame(&mut gfx, false);
    assert!(a.overlay.is_none());
    assert_eq!(spawns(&a.take_effects())[0].1.serial.as_deref(), Some("COM8"));
}

#[test]
fn topmost_picker_clears_settings_hover_and_owns_window_hit_testing() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.open_settings();
    a.frame(&mut gfx, false);
    let geo = a.settings_geometry().unwrap();
    let row = geo.rows.iter().find(|row| matches!(row.kind, crate::settings::RowKind::Item(_))).unwrap();
    let crate::settings::RowKind::Item(n) = row.kind else { unreachable!() };
    let item = a.settings.as_ref().unwrap().shown[n];
    let (x, y) = (row.rect.x + 45.0, row.rect.y + 14.0);
    a.on_event(Event::MouseMove { x, y });
    a.frame(&mut gfx, false);
    assert!(a.hover_state.settings.alpha(item, a.clock() + Duration::from_secs(2)) > 0.0);
    a.run(Action::ProfileSelector);
    a.on_event(Event::MouseMove { x: x + 1.0, y });
    a.frame(&mut gfx, false);
    assert_eq!(a.hover_state.settings.alpha(item, a.clock() + Duration::from_secs(2)), 0.0);
    assert_eq!(a.hit_test(a.chrome.close.x + 1.0, a.chrome.close.y + 1.0), HitArea::Client);
}

#[test]
fn opening_a_modal_cancels_an_underlying_drag_and_blocks_wheel() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.drag = Drag::Tab { index: 0, start: (20.0, 10.0), grab: (3.0, 3.0), moved: false };
    a.open_overlay(OverlayKind::Profiles);
    a.on_event(Event::MouseMove { x: 400.0, y: 380.0 });
    assert!(a.drag == Drag::None);
    a.close_overlay();
    a.open_settings();
    a.frame(&mut gfx, false);
    a.ask_paste_for("first\nsecond".into(), crate::paste::PasteReason::Multiline, a.paste_targets(), false);
    a.on_event(Event::Wheel { dx: 0.0, dy: -4.0 });
    assert_eq!(a.settings.as_ref().unwrap().scroll, 0.0);
}

#[test]
fn clear_writes_only_to_a_known_local_line_editor() {
    let mut actual = Vec::new();
    for (command, remote) in [("powershell.exe", false), ("pwsh.exe", false), ("cmd.exe", false), ("/bin/bash", false), ("/bin/bash", true)] {
        let (mut a, mut gfx) = app();
        let mut p = Profile::new("shell", "Local", command, &[]);
        if remote { p.ssh = Some("host".into()); }
        a.open_tab(p);
        a.frame(&mut gfx, false);
        a.take_effects();
        a.run(Action::Clear);
        let sent = writes(&a.take_effects());
        println!("clear {command} remote={remote} bytes={sent:02x?}");
        actual.push(sent);
    }
    assert_eq!(actual, [vec![], vec![], vec![], vec![vec![12u8]], vec![]]);
}

#[test]
fn clear_asks_powershell_on_a_console_transport_to_redraw_its_prompt_at_the_top() {
    let mut actual = Vec::new();
    for command in ["powershell.exe", "pwsh.exe", "cmd.exe"] {
        let (mut a, mut gfx) = app();
        a.open_tab(Profile::new("shell", "Local", command, &[]));
        a.frame(&mut gfx, false);
        let terminal = a.focused_terminal().unwrap().clone();
        terminal.lock().set_transport_repaints(true);
        terminal.lock().feed(b"first\r\nsecond\r\nprompt> abc");
        a.take_effects();
        a.run(Action::Clear);
        let cleared = terminal.lock().screen_text();
        actual.push((writes(&a.take_effects()), cleared.trim().to_owned()));
    }
    let key = b"\x1b[17;29;0;1;8;1_\x1b[76;38;108;1;8;1_\x1b[76;38;108;0;8;1_\x1b[17;29;0;0;0;1_".to_vec();
    assert_eq!(actual, [(vec![key.clone()], String::new()), (vec![key], String::new()), (vec![], "prompt> abc".into())]);
}

#[test]
fn clear_moves_the_prompt_and_input_to_the_top_without_replaying_old_output() {
    for (command, remote) in [("powershell.exe", false), ("cmd.exe", false), ("/bin/bash", true)] {
        let (mut a, mut gfx) = app();
        let mut profile = Profile::new("shell", "Local", command, &[]);
        if remote { profile.ssh = Some("host".into()); }
        a.open_tab(profile);
        a.frame(&mut gfx, false);
        let terminal = a.focused_terminal().unwrap().clone();
        terminal.lock().feed(b"first\r\nsecond\r\nprompt> abc");
        terminal.lock().row_generations();
        a.run(Action::Clear);
        assert_eq!(terminal.lock().screen_text(), "prompt> abc", "{command}");
        terminal.lock().feed("old\r\n".repeat(90).as_bytes());
        terminal.lock().feed(b"prompt> abc");
        a.take_effects();
        a.run(Action::Clear);
        let mut t = terminal.lock();
        assert_eq!(t.history(), 0);
        assert_eq!(t.screen_text(), "prompt> abc", "{command}");
        t.feed(b"x\r\nnext");
        assert_eq!(t.screen_text(), "prompt> abcx\nnext", "{command}");
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Resize { .. } | Effect::Write { .. })));
    }
}

#[test]
fn clear_keeps_a_wrapped_prompt_whole_at_the_top() {
    let (mut a, mut gfx) = app();
    a.open_tab(Profile::new("shell", "Local", "cmd.exe", &[]));
    a.frame(&mut gfx, false);
    let terminal = a.focused_terminal().unwrap().clone();
    let cols = terminal.lock().size().cols;
    let long = "y".repeat(cols + 5);
    terminal.lock().feed(format!("old\r\nold\r\nprompt> {long}").as_bytes());
    a.run(Action::Clear);
    let mut t = terminal.lock();
    assert_eq!(t.screen_text().replace('\n', ""), format!("prompt> {long}"));
    assert!(t.screen_text().starts_with("prompt> "));
    t.feed(b"z");
    assert!(t.screen_text().ends_with("yz"));
}

#[test]
fn scrolling_reuses_measured_rows_and_only_places_visible_files_and_snippets() {
    use crate::overlay::{Overlay, OverlayKind, Pick};
    use crate::settings::{LIST_WORK, PAGES, PROFILES, SHORTCUTS};
    let take = || LIST_WORK.with(|work| work.take());
    let mut measurements = Vec::new();
    let (mut a, mut gfx) = app();
    a.set_detected_profiles((0..1000).map(|k| profile(&format!("local:{k}"))).collect());
    a.run(Action::Settings);
    for section in [SHORTCUTS, "Window", PROFILES] {
        a.show_settings_page(PAGES.iter().position(|&s| s == section).unwrap());
        take();
        a.frame(&mut gfx, false);
        let cold = take();
        a.settings.as_mut().unwrap().scroll = 620.0;
        a.frame(&mut gfx, false);
        let warm = take();
        println!("{section} cold={cold:?} scroll={warm:?}");
        measurements.push(warm);
    }
    for kind in [OverlayKind::Commands, OverlayKind::Profiles, OverlayKind::CommandHistory(1), OverlayKind::SavedCommands(1)] {
        let items = (0..1000).map(|i| Pick { label: format!("item {i}"), ..Default::default() }).collect();
        let mut overlay = Overlay::new(kind, items);
        take();
        crate::view::overlay_geometry(&a, &overlay);
        let cold = take();
        overlay.select(500);
        crate::view::overlay_geometry(&a, &overlay);
        let warm = take();
        println!("{kind:?} cold={cold:?} scroll={warm:?}");
        measurements.push(warm);
    }
    let mut files = crate::files::FilesPage::new(1, "box".into());
    files.shown = (0..1000).collect();
    files.scroll = 620.0;
    let geo = crate::files::geometry(a.chrome.content, 1.0, &files, &[], false);
    let sftp = take();
    println!("files scroll={sftp:?}");
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.toggle_snippet_panel();
    let panel = a.snippet_panel.as_mut().unwrap();
    panel.names = (0..1000).map(|i| format!("name {i}")).collect();
    panel.scroll = 500;
    a.frame(&mut gfx, false);
    let snippets = take();
    println!("snippets scroll={snippets:?}");
    assert!(measurements.iter().all(|&work| work == (0, 0)));
    assert!(sftp.0 < 30 && geo.rows.first().unwrap().0 > 0);
    assert!((1..30).contains(&snippets.0));
}

#[test]
fn shortcut_rows_are_measured_again_only_after_layout_changes() {
    use crate::settings::{LIST_WORK, PAGES, SHORTCUTS};
    let (mut a, mut gfx) = app();
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&s| s == SHORTCUTS).unwrap());
    let mut draw = |app: &mut App| {
        LIST_WORK.with(|work| work.take());
        app.frame(&mut gfx, false);
        LIST_WORK.with(|work| work.take().1)
    };
    assert!(draw(&mut a) > 0);
    assert_eq!(draw(&mut a), 0);
    a.set_viewport(720, 600, 1.0);
    assert!(draw(&mut a) > 0);
    assert_eq!(draw(&mut a), 0);
    let mut config = a.config().clone();
    config.appearance.mru_tabs = !config.appearance.mru_tabs;
    a.set_config(config);
    assert!(draw(&mut a) > 0);
    assert_eq!(draw(&mut a), 0);
    a.settings_text("copy");
    assert!(draw(&mut a) > 0);
    assert_eq!(draw(&mut a), 0);
}

#[test]
fn hundred_thousand_line_scrolling_and_incremental_search() {
    use std::fmt::Write;
    let (mut a, mut gfx) = app();
    let mut config = a.config().clone();
    config.terminal.scrollback_lines = 100_000;
    a.set_config(config);
    a.set_viewport(420, 600, 1.0);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let term = a.focused_terminal().unwrap().clone();
    let mut output = String::new();
    for i in 0..100_000 {
        write!(output, "row {i:05} {}\r\n", if i % 100 == 0 { "needle" } else { "value" }).unwrap();
    }
    term.lock().feed(output.as_bytes());
    assert!(term.lock().history() > 99_900);
    a.frame(&mut gfx, false);
    let (pane, rect) = a.layout.panes[0];
    let x = rect.x + 30.0;
    let y = rect.y + 40.0;
    a.on_event(Event::MouseMove { x, y });
    let measure = |a: &mut App, gfx: &mut Gfx<Mono>, drag: bool| {
        let start = Instant::now();
        for n in 0..32 {
            if drag {
                a.drag_terminal_scrollbar(pane, 0.0, rect.y + (n * 17 % 32) as f32 * rect.h / 32.0);
            } else {
                a.on_event(Event::Wheel { dx: 0.0, dy: if n < 16 { 3.0 } else { -3.0 } });
            }
            a.frame(gfx, false);
        }
        start.elapsed() / 32
    };
    println!("100k wheel={:?} drag={:?}", measure(&mut a, &mut gfx, false), measure(&mut a, &mut gfx, true));
    a.open_search();
    for (query, regex, expected) in [("needle", false, 1000), ("needle!", false, 0), ("row [0-9]+ needle", true, 1000), ("row", false, 100_000)] {
        a.config.terminal.search_options.regex = regex;
        a.search.as_mut().unwrap().query = query.into();
        a.rerun_search();
        a.request_pane_search(Instant::now() + Duration::from_secs(2));
        let request = a.take_effects().into_iter().find_map(|e| if let Effect::SearchPane(r) = e { Some(r) } else { None }).unwrap();
        let start = Instant::now();
        request.run(|id, event| a.pane_search_update(id, event));
        println!("100k {query} {:?}", start.elapsed());
        assert_eq!(term.lock().search_status().unwrap().count, expected);
    }
    println!("100k dense-search wheel={:?} drag={:?}", measure(&mut a, &mut gfx, false), measure(&mut a, &mut gfx, true));
}

#[test]
fn command_menu_uses_clicked_block_masks_copies_and_waits_for_a_prompt() {
    let (mut a, mut gfx) = app();
    let mut config = a.config().clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    config.privacy.secret_patterns = vec!["sample".into()];
    a.set_config(config);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    let vt = a.focused_terminal().unwrap().clone();
    vt.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07print sample\r\n\x1b]133;C\x07out sample\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07next\r\n\x1b]133;C\x07busy");
    let inner = view::pane_inner_with(a.pane_terminal_rect(pane, a.layout.panes[0].1), a.ui(), &a.config.terminal);
    let m = a.metrics.unwrap();
    let x = inner.x + 3.5 * m.w;
    let y = inner.y + 1.5 * m.h;
    let target = a.command_target_at(x, y).unwrap();
    assert_eq!(a.command_target_at(x, y - m.h), Some(target));
    assert_ne!(a.command_target_at(x, y + m.h), Some(target));
    assert_eq!(a.command_target_at(x, y + 4.0 * m.h), None);
    a.open_terminal_menu(x, y);
    assert_eq!(a.menu.as_ref().unwrap().command, Some(target));
    a.close_menu();
    a.take_effects();
    for (action, expected) in [(Action::CopyCommandOutput, "out [redacted]\n"), (Action::CopyCommandText, "print [redacted]"), (Action::CopyCommandAndOutput, "print [redacted]\nout [redacted]\n")] {
        a.command_target_action(target, action);
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == expected)));
    }
    a.command_target_action(target, Action::SaveCommandOutput);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ExportBuffer { text, archive, patterns: None, .. } if text == "out [redacted]\n" && archive.is_empty())));
    a.command_target_action(target, Action::SelectOutput);
    assert_eq!(vt.lock().selection_text().unwrap().trim(), "out sample");
    a.command_target_action(target, Action::RunCommandAgain);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
    assert!(a.tab_toast.is_some());
    vt.lock().feed(b"\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    a.command_target_action(target, Action::RunCommandAgain);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"print sample\r")));
}

#[test]
fn reconnect_status_fits_before_buttons_and_hover_includes_details() {
    #[derive(Default)]
    struct Labels(Vec<String>);
    impl TextBackend for Labels {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
            self.0.push(text.to_owned());
            Mono.shape(text, style, out);
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool { Mono.rasterize(key, out) }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { Mono.metrics(style) }
    }
    crate::i18n::set_language("en");
    let (mut a, _) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.set_viewport(1000, 700, 1.0);
    a.open_tab(Profile { name: "Remote".repeat(32), ssh: Some("user@host".into()), ..Default::default() });
    let mut g = Gfx::new(Labels::default(), 1024);
    a.frame(&mut g, false);
    let id = a.focused_pane().unwrap();
    let now = a.clock();
    a.ssh_status.entry(id).or_default().ended("connection lost".into(), now, Some(now + std::time::Duration::from_secs(1)));
    let toolbar = a.ssh_toolbar(id, a.layout.panes[0].1).unwrap();
    let chip = toolbar.status.unwrap();
    a.mouse = (chip.x + 2.0, chip.y + 2.0);
    a.frame(&mut g, false);
    let label = g.text.0.iter().find(|line| line.starts_with("Reconnect") && line.ends_with('…')).unwrap();
    assert!(chip.x + 19.0 + label.chars().count() as f32 * 8.0 <= chip.right());
    assert!(chip.right() < toolbar.buttons[0].x);
    assert!(g.text.0.iter().any(|line| line.contains("attempt 1")));
    assert!(g.text.0.iter().any(|line| line.contains("connection lost")));
}

#[test]
fn closing_an_earlier_tab_never_retargets_rename_close_or_menu() {
    let (mut a, _) = app();
    for _ in 0..3 { a.open_default_tab(); }
    a.start_rename(1);
    a.rename.as_mut().unwrap().text = "edited".into();
    a.close_tab(0);
    a.commit_rename();
    assert!(a.tabs[1].title.is_none());
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    a.drag = Drag::TabClose(1);
    a.close_tab(0);
    assert_eq!(a.drag, Drag::None);
    a.open_tab_menu(0, 40.0, 10.0);
    assert!(a.menu.is_some());
    a.close_tab(0);
    assert!(a.menu.is_none());
}

#[test]
fn keyboard_focus_switches_the_zoomed_leaf_and_drawn_terminal_together() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    a.run(Action::SplitRight);
    a.tabs[0].zoomed = a.focused_pane();
    a.step_pane(1);
    assert_eq!(a.tabs[0].zoomed, Some(first));
    a.frame(&mut g, false);
    assert_eq!(a.layout.panes.len(), 1);
    assert_eq!(a.layout.panes[0].0, first);
    assert_eq!(a.focused_pane(), Some(first));
}

#[test]
fn a_bell_flood_is_batched_and_the_protocol_reply_survives() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = std::sync::Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, std::sync::Arc::new(move || { calls.fetch_add(1, Ordering::Relaxed); }));
    a.open_default_tab();
    let vt = a.focused_terminal().unwrap();
    count.store(0, Ordering::Relaxed);
    vt.lock().feed(&[7; 8192]);
    vt.lock().feed(b"\x1b[5n");
    assert_eq!(count.load(Ordering::Relaxed), 1);
    a.woken();
    assert!(count.load(Ordering::Relaxed) > 1);
    for _ in 0..20 { a.woken(); }
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"\x1b[0n")));
}

#[test]
fn wrapping_long_unicode_lines_shapes_only_bounded_prefixes() {
    struct Count(usize);
    impl TextBackend for Count {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
            self.0 = self.0.max(text.len());
            Mono.shape(text, style, out);
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool { Mono.rasterize(key, out) }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { Mono.metrics(style) }
    }
    let mut g = Gfx::new(Count(0), 1024);
    let text = "аб界".repeat(256);
    let style = FontStyle::new(aster_gfx::text::FontFamily::Ui, 12.0, false);
    let rows = crate::view::wrapped_info(&mut g, &text, style, 96.0);
    assert_eq!(rows.concat(), text);
    assert!(rows.iter().all(|row| row.chars().count() <= 12));
    assert!(g.text.0 <= 128);
    assert_eq!(crate::view::wrapped_info(&mut g, "界а", style, 0.0), ["界", "а"]);
}

#[test]
fn localized_ssh_reconnect_label_has_space_inside_its_button() {
    let (mut a, mut g) = app();
    crate::i18n::set_language("ru");
    a.set_viewport(1000, 700, 1.0);
    a.open_tab(Profile { ssh: Some("user@host".into()), ..Default::default() });
    a.frame(&mut g, false);
    let id = a.focused_pane().unwrap();
    let toolbar = a.ssh_toolbar(id, a.layout.panes[0].1).unwrap();
    let style = FontStyle::new(aster_gfx::text::FontFamily::Ui, 12.0, false);
    let width = g.measure(crate::i18n::t("Reconnect"), style);
    crate::i18n::set_language("en");
    assert!(toolbar.buttons[0].w >= width + 10.0);
}

#[test]
fn moving_image_viewer_releases_source_pixels() {
    use crate::file_viewer::{Document, Source, Viewer};
    let (mut source, mut a) = app();
    let (mut dest, mut b) = app();
    source.open_default_tab();
    dest.open_default_tab();
    let bitmap = aster_vt::bitmap::Bitmap { source_size: [128, 128], size: [128, 128], rgba: vec![255; 128 * 128 * 4] };
    source.file_view_loaded(Source::Local("image.png".into()), Ok(Arc::new(Document::Image(bitmap))), None, None);
    let id = source.focused_pane().unwrap();
    let key = Viewer::image_key(id);
    source.frame(&mut a, false);
    assert!(a.has_image(key));
    a.reset_atlas();
    source.frame(&mut a, false);
    assert!(a.dl.instances.iter().any(|i| i.kind == aster_gfx::render::kind::IMAGE));
    assert!(source.move_live_pane(id, &mut dest));
    source.frame(&mut a, false);
    dest.frame(&mut b, false);
    assert!(!a.has_image(key));
    assert!(b.has_image(key));
    assert!(dest.move_live_pane(id, &mut source));
    assert!(source.move_live_pane(id, &mut dest));
    dest.frame(&mut b, false);
    assert!(b.has_image(key));
    dest.close_pane(id);
    dest.frame(&mut b, false);
    assert!(!b.has_image(key));
}

#[test]
fn shortcut_steps_measure_only_changed_rows_and_match_full_layout() {
    use crate::settings::{LIST_WORK, PAGES, SHORTCUTS};
    let (mut a, mut gfx) = app();
    a.set_detected_profiles((0..1000).map(|k| profile(&format!("local:{k}"))).collect());
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&s| s == SHORTCUTS).unwrap());
    let page = a.settings.as_mut().unwrap();
    let first = page.shown.iter().position(|&i| page.shortcut(i).is_some()).unwrap();
    page.selected = first;
    a.frame(&mut gfx, false);
    for n in 1..=100 {
        a.settings.as_mut().unwrap().selected = first + n;
        LIST_WORK.with(|work| work.take());
        a.frame(&mut gfx, false);
        assert_eq!(LIST_WORK.with(|work| work.take()), (0, 2));
    }
    for key in [Key::Enter, Key::Escape] {
        a.on_event(Event::Key { key, mods: Mods::NONE, pressed: true });
        LIST_WORK.with(|work| work.take());
        a.frame(&mut gfx, false);
        assert_eq!(LIST_WORK.with(|work| work.take()), (0, 1));
        let current = a.settings.as_ref().unwrap();
        let layouts = current.shortcut_rows.clone();
        let rows = crate::settings::geometry(a.chrome.content, 1.0, current).rows;
        a.settings.as_mut().unwrap().invalidate_measurements();
        a.frame(&mut gfx, false);
        let rebuilt = a.settings.as_ref().unwrap();
        assert_eq!(rebuilt.shortcut_rows, layouts);
        assert_eq!(crate::settings::geometry(a.chrome.content, 1.0, rebuilt).rows, rows);
    }
}

#[test]
fn hidden_cursor_skips_timer_ticks_and_resumes_with_a_visible_phase() {
    use crate::config::CursorBlinkStyle;
    for style in [CursorBlinkStyle::Step, CursorBlinkStyle::Smooth] {
        let (mut a, mut gfx) = app();
        a.config.appearance.animations = crate::config::Animations::On;
        a.config.terminal.cursor_blink = true;
        a.config.terminal.cursor_blink_style = style;
        a.open_default_tab();
        a.on_event(Event::Focus(true));
        let term = a.focused_terminal().unwrap();
        term.lock().feed(b"\x1b[?25l");
        let start = Instant::now();
        a.frame_at(&mut gfx, false, start);
        let mut ticks = 0;
        for i in 1..=113 {
            let previous = a.blink.deadline();
            a.on_timer_at(start + i * crate::cursor_motion::BLINK);
            ticks += usize::from(a.blink.deadline() != previous);
        }
        assert_eq!(ticks, 0);
        term.lock().feed(b"\x1b[?25h");
        let later = start + Duration::from_secs(61);
        a.frame_at(&mut gfx, false, later);
        assert!(a.blinking());
        assert_eq!(a.cursor_blink(later), (1.0, false));
        assert_eq!(a.blink.deadline(), later + crate::cursor_motion::BLINK);
        a.on_timer_at(a.blink.deadline());
        assert_eq!(a.blink.deadline(), later + 2 * crate::cursor_motion::BLINK);
        a.on_event(Event::Focus(false));
        a.frame_at(&mut gfx, false, later + Duration::from_secs(1));
        assert!(!a.blinking());
        a.on_event(Event::Focus(true));
        a.frame_at(&mut gfx, false, later + Duration::from_secs(2));
        assert!(a.blinking());
        a.file_view_loaded(crate::file_viewer::Source::Local("readme".into()), Ok(Arc::new(crate::file_viewer::Document::from_text("word".into(), false))), None, None);
        a.frame_at(&mut gfx, false, later + Duration::from_secs(3));
        assert!(!a.blinking());
    }
}

#[test]
fn tab_indicators_read_each_live_pane_once_per_frame() {
    let (mut a, _) = app();
    for _ in 0..32 { a.open_default_tab(); }
    crate::tab_frame::LOCKS.set(0);
    for _ in 0..120 {
        let active = a.tab_frame(a.active);
        for i in 0..32 {
            let frame = if i == a.active { active } else { a.tab_frame(i) };
            assert!(!frame.activity);
            assert!(frame.progress.is_none());
        }
    }
    assert_eq!(crate::tab_frame::LOCKS.get(), 32 * 120);
    a.run(Action::SplitRight);
    let focus = a.focused_pane().unwrap();
    let other = a.tabs[a.active].root.panes().into_iter().find(|&p| p != focus).unwrap();
    a.terminal(other).unwrap().lock().feed(b"\x1b]9;4;1;20\x07");
    assert_eq!(a.tab_frame(a.active).progress.unwrap().percent, 20);
    a.terminal(focus).unwrap().lock().feed(b"\x1b]9;4;1;50\x07");
    assert_eq!(a.tab_frame(a.active).progress.unwrap().percent, 50);
}

#[test]
fn scrolling_reuses_row_storage_and_redraws_the_new_contents() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let term = a.focused_terminal().unwrap();
    term.lock().feed("left right\r\n".repeat(90).as_bytes());
    a.frame(&mut gfx, false);
    let allocation = a.panes[&id].row_cache.rows[0].text.as_ptr();
    for scroll in [aster_vt::Scroll::Delta(1), aster_vt::Scroll::Top, aster_vt::Scroll::Bottom] {
        term.lock().scroll(scroll);
        a.frame(&mut gfx, false);
        assert_eq!(a.panes[&id].row_cache.rows[0].text.as_ptr(), allocation);
    }
    term.lock().feed(b"\x1b[?1049h\x1b[2J\x1b[H!");
    a.frame(&mut gfx, false);
    assert_eq!(a.panes[&id].row_cache.rows[0].text.len(), 1);
    a.set_viewport(260, 200, 1.0);
    a.frame(&mut gfx, false);
    assert_eq!(a.panes[&id].row_cache.rows.len(), term.lock().size().rows);
}

#[test]
fn solid_backgrounds_merge_wide_cells_but_keep_gaps_and_selection() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.set_viewport(1000, 700, 1.25);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let term = a.focused_terminal().unwrap();
    term.lock().feed("\x1b[44mA界B\x1b[49m \x1b[44mC\x1b[41mD\x1b[0m\r\n\x1b[44mX".as_bytes());
    a.frame(&mut gfx, false);
    let rows = &a.panes[&id].row_cache.rows;
    let first = &rows[0].background;
    let unit = rows[1].background[0].rect[2];
    assert_eq!(first.len(), 3);
    assert_eq!(first[0].rect[2], 4.0 * unit);
    assert_eq!(first[1].rect[0] - first[0].rect[0], 5.0 * unit);
    assert_eq!(first[0].color, first[1].color);
    assert_ne!(first[1].color, first[2].color);
    assert_eq!(std::mem::size_of_val(&first[0]), 64);
    term.lock().select_all();
    a.frame(&mut gfx, false);
    assert_eq!(a.panes[&id].row_cache.rows[0].background.len(), 1);
}

#[test]
fn opening_tab_during_preview_keeps_saved_scheme() {
    let (mut a, mut gfx) = app();
    let before = a.theme.background;
    let saved = a.config.to_text();
    a.run(Action::SelectColorScheme);
    for c in "dracula".chars() { a.on_event(Event::Char(c)); }
    assert_ne!(a.theme.background, before);
    assert_eq!(a.config.to_text(), saved);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    assert_eq!(a.theme.background, before);
    assert_eq!(a.config.to_text(), saved);
    a.run(Action::SelectColorScheme);
    for c in "dracula".chars() { a.on_event(Event::Char(c)); }
    a.set_config(Config::default());
    assert_eq!(a.theme.background, before);
    assert_eq!(a.config.to_text(), saved);
}

#[test]
fn preview_cancel_after_system_theme_change_keeps_both_defaults() {
    let (mut a, _) = app();
    a.config.appearance.color_scheme_mode = SchemeMode::Auto;
    let saved = a.config.to_text();
    a.run(Action::SelectColorScheme);
    for c in "dracula".chars() { a.on_event(Event::Char(c)); }
    a.on_event(Event::ThemeChanged { dark: false });
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(a.config.to_text(), saved);
    assert_eq!(a.current_scheme(), a.config.appearance.light_color_scheme);
}

#[test]
fn windows_share_builtins_but_keep_their_own_scheme_choices() {
    let (a, _) = app();
    let (mut b, _) = app();
    assert!(std::ptr::eq(a.schemes, b.schemes));
    assert_eq!(a.schemes, aster_vt::schemes::builtin());
    let original = a.current_scheme().to_owned();
    let selected = a.schemes.iter().find(|scheme| scheme.name != original).unwrap();
    b.apply_scheme(selected.name.clone());
    assert_eq!(a.current_scheme(), original);
    assert_eq!(b.current_scheme(), selected.name);
    assert_eq!(b.scheme_names(), b.available_schemes().map(|(scheme, _, _)| scheme.name).collect::<Vec<_>>());
}

#[test]
fn overview_pointer_motion_preserves_pending_redraw_without_scheduling_frames() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.run(Action::Overview);
    a.frame(&mut gfx, false);
    assert!(a.overview.is_some());
    for x in 0..1000 {
        a.on_event(Event::MouseMove { x: x as f32, y: 120.0 });
        assert!(!a.needs_redraw());
    }
    assert_eq!(a.mouse, (999.0, 120.0));
    a.dirty = true;
    a.on_event(Event::MouseMove { x: 42.0, y: 72.0 });
    assert!(a.needs_redraw());
}

#[test]
fn terminal_rasterization_does_not_hold_the_reader_lock() {
    struct Probe {
        terminal: Shared,
        calls: usize,
        locked: usize,
    }
    impl TextBackend for Probe {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) { Mono.shape(text, style, out); }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { Mono.metrics(style) }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
            if (0x4e00..0x4f00).contains(&key.id) {
                self.calls += 1;
                self.locked += usize::from(self.terminal.try_lock_unfair().is_none());
            }
            Mono.rasterize(key, out)
        }
    }
    let (mut a, _) = app();
    a.open_default_tab();
    let terminal = a.focused_terminal().unwrap();
    let mut gfx = Gfx::new(Probe { terminal: terminal.clone(), calls: 0, locked: 0 }, 1024);
    a.frame(&mut gfx, false);
    let text = (0x4e00..0x4f00).filter_map(char::from_u32).collect::<String>();
    terminal.lock().feed(text.as_bytes());
    a.frame(&mut gfx, false);
    assert_eq!(gfx.text.calls, 256);
    assert_eq!(gfx.text.locked, 0);
}

#[test]
fn inner_bounds_clamp_and_hit_the_first_cell_at_fractional_scale() {
    let (mut a, mut g) = app();
    let narrow = view::pane_inner_with(Rect::new(8.0, 0.0, 4.0, 40.0), 1.5, &a.config.terminal);
    assert_eq!((narrow.x, narrow.w), (12.0, 0.0));
    a.config.terminal.padding_left = 2.0;
    a.config.terminal.padding_right = 13.0;
    a.set_viewport(1100, 700, 1.5);
    a.open_default_tab();
    a.frame(&mut g, false);
    let (pane, rect) = a.layout.panes[0];
    let area = a.pane_terminal_rect(pane, rect);
    let inner = view::pane_inner_with(area, a.ui(), &a.config.terminal);
    assert_eq!((inner.x, inner.right()), (area.x + 3.0, area.right() - 20.0));
    let m = a.metrics.unwrap();
    assert_eq!(a.cell_at(pane, rect, inner.x + m.w * 0.75, inner.y + 1.0), (0, 0, aster_vt::Side::Right));
    assert_eq!(a.cell_at(pane, rect, inner.x + m.w * 1.25, inner.y + 1.0), (0, 1, aster_vt::Side::Left));
}

thread_local! {
    pub(super) static TIMER_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn frame_plans_timer_once_on_offer_and_early_exit() {
    let (mut a, mut gfx) = app();
    a.set_system_animations(false);
    a.open_default_tab();
    a.submit_workspace_name(false, "Tools");
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    let now = a.clock();
    a.workspace_root_resolved(pane, "/projects/frame-timer", "/projects/frame-timer");
    a.timer_due = None;
    a.announcer.due = Some(now + Duration::from_millis(1));
    TIMER_PASSES.set(0);
    a.frame_at(&mut gfx, false, now);
    let normal = TIMER_PASSES.get();
    assert_eq!(a.workspace_offers[0].until, Some(now + Duration::from_secs(12)));
    assert!(a.timer_due.is_some_and(|due| due <= now + Duration::from_millis(1)));
    a.prompt_config_unlock();
    a.timer_due = Some(now);
    TIMER_PASSES.set(0);
    a.frame_at(&mut gfx, false, now);
    let early = TIMER_PASSES.get();
    assert_eq!(a.timer_due, Some(now));
    assert_eq!((normal, early), (1, 1));
}

#[test]
fn external_config_cancels_scheme_picker_before_confirm() {
    for dark in [true, false] {
        let (mut a, _) = app();
        a.config.appearance.color_scheme_mode = SchemeMode::Auto;
        a.on_event(Event::ThemeChanged { dark });
        a.run(Action::SelectColorScheme);
        for c in "dracula".chars() { a.on_event(Event::Char(c)); }
        a.on_event(Event::ThemeChanged { dark: !dark });
        let saved = a.config.to_text();
        a.set_config(a.config.clone());
        a.take_effects();
        key(&mut a, Key::Enter, Mods::NONE);
        assert!(a.overlay.is_none());
        assert_eq!(a.config.to_text(), saved);
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
    }
}

#[test]
fn unavailable_scheme_cannot_be_committed() {
    let (mut a, _) = app();
    let saved = a.config.to_text();
    a.run(Action::SelectColorScheme);
    a.apply_scheme("removed".into());
    assert_eq!(a.config.to_text(), saved);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
}

#[test]
fn folder_deadlines_arm_once_without_scanning_all_panes() {
    let (mut a, _) = app();
    let (tx, rx) = std::sync::mpsc::channel();
    a.config.appearance.pane_titles = true;
    for _ in 0..64 {
        a.open_default_tab();
        let id = a.focused_pane().unwrap();
        a.panes.get_mut(&id).unwrap().pending = None;
        a.set_pane_pid(id, 42);
    }
    a.set_folder_queue(Arc::new(move |work| tx.send(work).unwrap()));
    let start = a.clock() + Duration::from_secs(60);
    a.focused = false;
    a.last_frame = Some(start);
    a.woken();
    assert_eq!(rx.try_iter().map(|work| work.run(|_| None)).count(), 64);
    a.poll_folders();
    a.take_effects();
    a.timer_due = None;
    for p in a.panes.values() { p.terminal.lock().feed(b"x"); }
    a.last_frame = Some(start + Duration::from_millis(10));
    TIMER_PASSES.set(0);
    a.woken();
    let passes = TIMER_PASSES.get();
    let deadline = start + Duration::from_millis(500);
    assert_eq!(passes, 0);
    assert_eq!(a.timer_due, Some(deadline));
    assert!(a.panes.values().all(|p| p.folder.due == Some(deadline)));
    assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Timer(490))).count(), 1);
    a.poll_folder_timers(deadline);
    assert_eq!(rx.try_iter().count(), 64);
}

#[test]
fn frame_plans_timer_once_on_cursor_change() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::On;
    a.config.terminal.cursor_blink = true;
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    let start = a.clock();
    let mut passes = Vec::new();
    for step in 0..3 {
        let now = start + Duration::from_secs(step * 2);
        if step == 1 {
            let term = a.focused_terminal().unwrap();
            term.lock().feed(b"\x1b[?25l");
            a.frame_at(&mut gfx, false, now - Duration::from_secs(1));
            term.lock().feed(b"\x1b[?25h");
        }
        if step == 2 { a.open_default_tab(); }
        a.timer_due = (step == 2).then_some(now);
        TIMER_PASSES.set(0);
        a.frame_at(&mut gfx, false, now);
        passes.push(TIMER_PASSES.get());
        assert!(a.blinking());
        assert_eq!(a.blink.deadline(), now + crate::cursor_motion::BLINK);
        assert!(a.timer_due.unwrap() <= if step == 2 { now } else { a.blink.deadline() });
    }
    assert_eq!(passes, [1, 1, 1]);
}

#[test]
fn frame_scratch_shrinks_after_large_pane_closes() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let large = a.focused_pane().unwrap();
    let bytes = |a: &App| a.frame_cells.ink.capacity() * std::mem::size_of::<crate::pane_frame::Ink>()
        + a.frame_cells.marks.capacity() * std::mem::size_of::<char>();
    a.frame_cells.ink.reserve(512 * 256);
    a.frame_cells.marks.reserve(512 * 256);
    let peak = bytes(&a);
    a.open_default_tab();
    a.close_pane(large);
    for _ in 0..40 { a.frame(&mut gfx, false); }
    assert!(bytes(&a) < peak / 8, "scratch {peak} -> {}", bytes(&a));
}

#[test]
fn row_storage_follows_gradual_shrink() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let term = a.focused_terminal().unwrap();
    let mut bytes = Vec::new();
    for width in [480, 320, 180, 100] {
        let size = aster_vt::Size::new(width, 60);
        let pane = a.panes.get_mut(&id).unwrap();
        pane.fixed_grid = true;
        pane.size = size;
        term.lock().resize(size);
        term.lock().feed(format!("\x1b[2J\x1b[H{}", "x".repeat(60 * width)).as_bytes());
        a.frame(&mut gfx, false);
        if width == 100 { for _ in 0..32 { a.frame(&mut gfx, false); } }
        let rows = &a.panes[&id].row_cache.rows;
        assert_eq!(rows.len(), 60);
        assert!(rows.iter().map(|r| r.text.len()).sum::<usize>() >= 59 * width);
        bytes.push(rows.iter().map(|r| r.text.capacity()).sum::<usize>() * std::mem::size_of::<aster_gfx::render::Instance>());
    }
    assert!(bytes[3] <= 60 * 200 * 64, "rows {bytes:?}");
}

#[test]
fn streamed_layers_straddle_terminal_text_in_draw_order() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"\x1b[4mtext\x1b[0m\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=3,z=-1,C=1;AQID\x1b\\");
    for i in 1..=4 {
        term.lock().feed(format!("\x1b_Ga=p,i=3,p={i},z=1,C=1\x1b\\").as_bytes());
    }
    assert_eq!(term.lock().visible_images().count(), 5);
    for _ in 0..3 {
        a.frame(&mut gfx, false);
        let range = &gfx.dl.terminals[0];
        let images: Vec<_> = gfx.dl.instances.iter().enumerate().filter(|(_, instance)| instance.kind == aster_gfx::render::kind::IMAGE).map(|(i, _)| i).collect();
        assert_eq!(images.iter().filter(|&&i| range.contains(&i)).count(), 1);
        assert_eq!(images.iter().filter(|&&i| i >= range.end).count(), 4);
    }
}

#[test]
fn broadcast_paste_cleanup_bounds_progress() {
    let (mut a, mut gfx) = app();
    a.config.terminal.warn_on_multiline_paste = false;
    a.config.terminal.large_paste_warning_kib = 0;
    for _ in 0..16 {
        a.open_default_tab();
        a.frame(&mut gfx, false);
    }
    a.run(Action::BroadcastToAllTabs);
    let text = "sample\r\n".repeat(10_000);
    for _ in 0..8 {
        a.on_timer();
        a.take_effects();
        assert!(a.panes.values().all(|p| p.paste_progress.is_empty()));
        a.paste(text.clone());
        assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::StreamPaste { .. })).count(), 16);
        assert!(a.panes.values().all(|p| p.paste_progress.len() == 1));
    }
    a.on_timer();
    assert!(a.panes.values().all(|p| p.paste_progress.is_empty()));
}

#[test]
fn serial_retry_starts_clean_and_keeps_history_and_launch() {
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile("device:115200,8N1"));
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let old = a.focused_terminal().unwrap();
    let generation = a.panes[&id].generation;
    a.take_effects();
    old.lock().feed(b"previous\r\n\x1b[?1049h\x1b]0;unfinished");
    a.prepare_serial_retry(id);
    old.lock().feed(b"stale\x07\x1b[6n");
    a.woken();
    let now = a.focused_terminal().unwrap();
    assert_eq!(a.panes[&id].generation, generation + 1);
    assert!(!now.lock().mode().contains(TermMode::ALT_SCREEN));
    assert!(now.lock().buffer_text().contains("previous"));
    assert!(a.panes[&id].title.is_none());
    assert!(writes(&a.take_effects()).is_empty());
    assert_eq!(a.panes[&id].retry_launch.as_ref().unwrap().serial.as_deref(), Some("device:115200,8N1"));
}

#[test]
fn reconnect_discards_previous_correction() {
    use crate::corrections::Offer;
    let (mut a, mut gfx) = app();
    a.config.terminal.suggest_corrections = true;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    for offer in [Offer::Ready("fixed".into()), Offer::Looking("fixd".into())] {
        let options = a.options();
        let p = a.panes.get_mut(&id).unwrap();
        p.correction = Some(offer);
        let (generation, seq) = (p.generation, p.command_seq);
        p.begin_generation(id, options, None);
        a.executable_found(id, generation, seq, Some("fixed".into()));
        assert!(a.panes[&id].correction.is_none());
        a.take_effects();
        key(&mut a, Key::Enter, Mods::NONE);
        assert_eq!(writes(&a.take_effects()), [b"\r".to_vec()]);
    }
}

#[test]
fn files_only_refuses_both_sides_of_paste_threshold() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().files_only = true;
    a.take_effects();
    for size in [65536, 65537] {
        let text = "x".repeat(size);
        a.send_paste(id, &text, 0, 0);
        a.send_paste(id, &text, 1, 1);
        a.cli_send(id, text);
    }
    assert!(a.panes[&id].paste_progress.is_empty());
    assert!(!a.cli_writable(id));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. } | Effect::StreamPaste { .. })));
    a.open_default_tab();
    let other = a.focused_pane().unwrap();
    let mut batch = crate::paste_stream::Batch::new("text", 1, 0);
    batch.send(&mut a, id);
    batch.send(&mut a, other);
    assert!(a.panes[&id].paste_progress.is_empty());
    assert_eq!(a.panes[&other].paste_progress.len(), 1);
}

#[test]
fn accessible_action_after_scrollback_shift() {
    use crate::accessibility::Action as Accessible;
    let (mut app, mut gfx) = app();
    app.open_default_tab();
    app.on_event(Event::Focus(true));
    app.frame(&mut gfx, false);
    let terminal = app.focused_terminal().unwrap().clone();
    terminal.lock().feed(&b"row\r\n".repeat(10_001));
    let node = app.accessibility_tree().focus.unwrap();
    terminal.lock().feed(b"new row\r\n");
    app.on_event(Event::Accessibility(Accessible::SelectText { node, start: 0, end: 3 }));
    assert!(!terminal.lock().has_selection());
    app.on_event(Event::Accessibility(Accessible::RevealText { node, offset: 0, top: Some(true) }));
    assert_eq!(terminal.lock().display_offset(), 0);
}

#[test]
fn disconnect_disarms_layout_commands() {
    let (mut a, mut gfx) = app();
    a.config.terminal.cursor_blink = false;
    a.open_tab(Profile { socket: Some("tcp://host:42".into()), ..Default::default() });
    let pane = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    let now = a.clock();
    let state = a.panes.get_mut(&pane).unwrap();
    state.layout_commands.push("old".into());
    state.layout_due = Some(now);
    a.run(Action::DisconnectTab);
    a.take_effects();
    let mut ticks = 0;
    for second in 1..=3 {
        a.on_timer_at(now + std::time::Duration::from_secs(second));
        ticks += a.take_effects().iter().filter(|e| matches!(e, Effect::Timer(1))).count();
    }
    assert_eq!(ticks, 0);
    assert!(a.panes[&pane].layout_commands.is_empty());
    assert!(a.panes[&pane].layout_due.is_none());
}

#[test]
fn hidden_mask_expires_even_without_rows_and_returns_on_first_frame() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.run(Action::ToggleSecretMask);
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    a.focused_terminal().unwrap().lock().feed(b"token=example");
    a.frame(&mut gfx, false);
    assert!(!a.panes[&id].screen_mask.row(0).is_empty());
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.panes.get_mut(&id).unwrap().row_cache = Default::default();
    let later = a.clock() + Duration::from_secs(31);
    a.frame_at(&mut gfx, false, later);
    assert!(!a.panes[&id].screen_mask.has_cache());
    a.activate(0);
    a.frame_at(&mut gfx, false, later);
    assert!(!a.panes[&id].screen_mask.row(0).is_empty());
}

#[test]
fn foreground_batch_updates_once_and_rejects_replaced_pids() {
    let (mut a, _) = app();
    a.focused = true;
    for pid in 1..=64 {
        a.open_tab(profile("local:bench"));
        let pane = a.focused_pane().unwrap();
        a.panes.get_mut(&pane).unwrap().pid = Some(pid);
    }
    a.poll_foreground_programs(a.clock());
    a.open_tab_menu(63, 12.0, 12.0);
    let answers: Vec<_> = a.take_effects().into_iter().rev().filter_map(|e| match e {
        Effect::ForegroundChild { request, pid } => Some((request, pid, Some((pid + 1, format!("child{pid}"))))),
        _ => None,
    }).collect();
    assert_eq!(answers.len(), 65);
    let first = a.tabs[0].focus;
    a.panes.get_mut(&first).unwrap().pid = Some(999);
    TIMER_PASSES.set(0);
    a.foreground_children_ready(answers);
    assert!(a.menu.as_ref().unwrap().process_request.is_none());
    assert!(a.panes[&first].status.program.is_none());
    assert_eq!(a.panes[&a.tabs[63].focus].status.program.as_deref(), Some("child64"));
    assert_eq!(TIMER_PASSES.get(), 1);
}

#[test]
fn workspace_frame_and_hit_each_prepare_one_index() {
    use crate::workspace_panel::PREPARES;
    let (mut a, mut gfx) = app();
    for _ in 0..8 { a.open_default_tab(); }
    a.workspace_panel = Some(5);
    a.frame(&mut gfx, false);
    PREPARES.set(0);
    a.frame(&mut gfx, false);
    let frame = PREPARES.replace(0);
    let rect = a.sidebar_geometry_at(a.chrome.workspaces).row(0, 0.0);
    a.workspace_panel_down(rect.x + 2.0, rect.y + 2.0, MouseButton::Left);
    assert_eq!((frame, PREPARES.get()), (1, 1));
}

#[test]
fn cursor_cache_tracks_block_shape_focus_and_previous_column() {
    let (mut a, mut gfx) = app();
    a.config.terminal.cursor_blink = false;
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"hello\x1b[2 q\x1b[H");
    a.frame(&mut gfx, false);
    assert_eq!(a.panes[&id].row_cache.rows[0].block.map(|v| v.0), Some(0));
    term.lock().feed(b"\x1b[3G");
    a.frame(&mut gfx, false);
    assert_eq!(a.panes[&id].row_cache.rows[0].block.map(|v| v.0), Some(2));
    a.on_event(Event::Focus(false));
    a.frame(&mut gfx, false);
    assert!(a.panes[&id].row_cache.rows[0].block.is_none());
    a.on_event(Event::Focus(true));
    term.lock().feed(b"\x1b[6 q");
    a.frame(&mut gfx, false);
    assert!(a.panes[&id].row_cache.rows[0].block.is_none());
}

#[test]
fn viewer_link_range_opens_second_unchanged_unicode_target() {
    use crate::file_viewer::{Source, Document};
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let url = format!("https://example.test/{}", "界".repeat(10000));
    let doc = Document::from_text(format!("# α [β](first) δ [second]({url}) tail"), true);
    a.file_view_loaded(Source::Local("a.md".into()), Ok(Arc::new(doc)), None, None);
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let (r, _, bytes) = &a.file_viewers[&id].links[1];
    assert_eq!(bytes.len(), url.len());
    a.viewer_click(id, r.x + 1.0, r.y + 1.0);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(text) if text == &url)));
}

#[test]
fn recycled_effects_preserve_nested_writes_and_ignore_oversized_storage() {
    let (mut a, _) = app();
    a.take_effects();
    let buffer = Vec::with_capacity(32);
    let allocation = buffer.as_ptr();
    a.push(Effect::Timer(7));
    a.recycle_effects(buffer);
    a.push(Effect::Timer(8));
    let effects = a.take_effects();
    assert_eq!(effects.as_ptr(), allocation);
    assert!(matches!(effects.as_slice(), [Effect::Timer(7), Effect::Timer(8)]));
    a.recycle_effects(Vec::with_capacity(1024));
    assert_eq!(a.effects.capacity(), 0);
    a.recycle_effects(Vec::with_capacity(32));
    assert!(a.take_effects().is_empty());
    assert_eq!(a.effects.capacity(), 32);
}

#[test]
fn overview_skips_lower_grid_only_under_opaque_chrome() {
    use aster_gfx::render::{kind, Color};
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.focused_terminal().unwrap().lock().feed(b"\x1b[38;2;234;173;93mL");
    a.run(Action::Overview);
    for (alpha, count) in [(255, 1), (125, 2), (0, 2), (255, 1)] {
        a.theme.chrome = a.theme.chrome.alpha(alpha);
        a.frame(&mut gfx, false);
        assert_eq!(gfx.dl.instances.iter().filter(|i| i.kind == kind::TERMINAL_GLYPH && i.color == Color::rgb(0xeaad5d).0).count(), count);
    }
}

#[test]
fn unchanged_title_reuses_buffer_and_workspace_changes_emit_once() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.workspace = Some("Lab".into());
    a.frame(&mut gfx, false);
    let title = a.active_title();
    assert!(title.starts_with("Lab · "));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Title(t) if t == &title)));
    let buffer = a.title_buffer.as_ptr();
    a.frame(&mut gfx, false);
    assert_eq!(a.title_buffer.as_ptr(), buffer);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Title(_))));
    a.tabs[0].title = Some(String::new());
    a.frame(&mut gfx, false);
    assert_eq!(a.active_title(), "Lab");
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Title(t) if t == "Lab")));
}

#[test]
fn unchanged_beam_does_not_recapture_rows_under_terminal_lock() {
    let (mut a, mut gfx) = app();
    a.config.terminal.cursor_blink = false;
    a.config.appearance.animations = crate::config::Animations::Off;
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.run(Action::SplitBottom);
    a.frame(&mut gfx, false);
    for pane in a.panes.values() { pane.terminal.lock().feed(b"hello\x1b[6 q\x1b[H"); }
    a.frame(&mut gfx, false);
    a.frame(&mut gfx, false);
    let mut dirty = 0;
    for _ in 0..8 {
        a.frame(&mut gfx, false);
        dirty += a.panes.values().flat_map(|pane| &pane.row_cache.rows).filter(|row| row.dirty).count();
    }
    assert_eq!(dirty, 0);
    a.focused_terminal().unwrap().lock().feed(b"new");
    a.frame(&mut gfx, false);
    assert!(a.panes[&a.focused_pane().unwrap()].row_cache.rows[0].dirty);
}

#[test]
fn shared_match_text_keeps_accessible_name() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    let pane = a.focused_pane().unwrap();
    let item = crate::overlay::Pick { collected: Some("shared text".into()), ..Default::default() };
    a.overlay = Some(crate::overlay::Overlay::new(crate::overlay::OverlayKind::Matches(pane), vec![item]));
    a.frame(&mut gfx, false);
    assert!(a.accessibility_tree().nodes.iter().any(|node| node.role == crate::accessibility::Role::ListItem && node.name == "shared text"));
}

#[test]
fn files_only_is_excluded_before_paste_confirmation() {
    let (mut a, _) = app();
    a.config.terminal.warn_on_multiline_paste = true;
    a.open_default_tab();
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().pending = None;
    a.panes.get_mut(&id).unwrap().files_only = true;
    a.paste_terminal("one\ntwo".into());
    assert!(a.paste_confirm().is_none());
    a.open_default_tab();
    let other = a.focused_pane().unwrap();
    a.panes.get_mut(&other).unwrap().pending = None;
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.broadcast = Some(Broadcast::AllTabs);
    a.paste_terminal("one\ntwo".into());
    assert!(a.paste_confirm().is_none());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { pane, .. } if *pane == other)));
}

#[test]
fn oversized_title_releases_both_buffers() {
    let (mut a, _) = app();
    a.open_default_tab();
    for size in [1 << 20, 12] {
        a.tabs[0].title = Some("x".repeat(size));
        a.mark_drawn(a.clock());
    }
    assert!(a.title.capacity() <= 4096 && a.title_buffer.capacity() <= 4096);
}

#[test]
fn accessible_action_rejects_shifted_projection_without_output() {
    use crate::accessibility::Action as Accessible;
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    let term = a.focused_terminal().unwrap();
    term.lock().set_options(aster_vt::Options { scrollback: 13000, ..Default::default() });
    term.lock().feed(&b"row\r\n".repeat(12000));
    let node = a.accessibility_tree().focus.unwrap();
    term.lock().scroll(aster_vt::Scroll::Delta(11000));
    a.on_event(Event::Accessibility(Accessible::SelectText { node, start: 0, end: 3 }));
    assert!(!term.lock().has_selection());
    a.on_event(Event::Accessibility(Accessible::RevealText { node, offset: 100, top: Some(true) }));
    assert_eq!(term.lock().display_offset(), 11000);
}

#[test]
fn idle_workspace_wake_reuses_activity_until_output_changes() {
    use crate::workspace_panel::REFRESHES;
    let (mut a, _) = app();
    for i in 0..10 {
        if i > 0 {
            let previous = a.replace_workspace(crate::workspaces::Workspace { name: Some(i.to_string()), ..Default::default() });
            a.workspaces.push(previous);
        }
        for _ in 0..10 {
            a.open_default_tab();
            a.run(Action::SplitRight);
        }
    }
    let pane = a.workspaces[0].tabs[0].focus;
    a.woken();
    a.workspace_rows(0..10);
    REFRESHES.set(0);
    for _ in 0..10 {
        a.woken();
        a.workspace_rows(0..10);
    }
    assert_eq!(REFRESHES.get(), 0);
    a.terminal(pane).unwrap().lock().feed(b"changed");
    a.woken();
    a.workspace_rows(0..10);
    assert_eq!(REFRESHES.get(), 1);
    a.workspaces[0].tabs.swap(0, 1);
    a.workspace_rows(0..10);
    assert_eq!(REFRESHES.get(), 2);
}

#[test]
fn overview_only_recaptures_changed_rows_across_tabs() {
    let (mut a, mut gfx) = app();
    a.config.terminal.cursor_blink = false;
    a.config.appearance.animations = crate::config::Animations::Off;
    for _ in 0..32 { a.open_default_tab(); }
    for pane in a.panes.values() { pane.terminal.lock().feed(b"hello"); }
    a.run(Action::Overview);
    a.frame(&mut gfx, false);
    assert_eq!(a.overview_cards().1.len(), 32);
    let term = a.focused_terminal().unwrap();
    let changed = |a: &App| a.panes.values().filter(|p| p.row_cache.rows.iter().any(|r| r.dirty)).count();
    term.lock().feed(b"\rnext");
    a.frame(&mut gfx, false);
    assert_eq!(changed(&a), 1);
    {
        let mut vt = term.lock();
        let start = vt.viewport_point(0, 0);
        let end = vt.viewport_point(0, 2);
        vt.start_selection(aster_vt::SelectionType::Simple, start, aster_vt::Side::Left);
        vt.update_selection(end, aster_vt::Side::Right);
    }
    a.frame(&mut gfx, false);
    assert_eq!(changed(&a), 1);
    a.frame(&mut gfx, false);
    assert_eq!(changed(&a), 0);
}

#[test]
fn dirty_ligature_runs_reuse_text_and_origins() {
    let (mut a, mut gfx) = app();
    a.config.terminal.ligatures = true;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().feed("e\u{301}=>".repeat(12).as_bytes());
    a.frame(&mut gfx, false);
    let buffers = a.frame_cells.run.buffers();
    assert!(buffers.2 >= 36);
    terminal.lock().feed(b"\ra");
    a.frame(&mut gfx, false);
    assert_eq!(buffers, a.frame_cells.run.buffers());
}

#[test]
fn cold_image_upload_does_not_hold_terminal() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let terminal = a.focused_terminal().unwrap();
    {
        let mut term = terminal.lock();
        term.configure_images(true, 64);
        term.feed(b"\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=2,z=-2,C=1;AQID\x1b\\");
        term.feed(b"\x1b_Ga=T,f=24,s=256,v=256,i=3,z=-1,C=1,m=1;AQID\x1b\\");
        let packet = format!("\x1b_Gm=1;{}\x1b\\", "AQID".repeat(1024));
        for _ in 1..64 { term.feed(packet.as_bytes()); }
        term.feed(format!("\x1b_Gm=0;{}\x1b\\", "AQID".repeat(1023)).as_bytes());
        term.feed(b"\x1b_Ga=p,i=3,p=1,z=1,C=1\x1b\\");
        assert_eq!(term.visible_images().count(), 3);
    }
    for (reset, expected) in [(false, 1), (false, 1), (true, 2)] {
        if reset { gfx.reset_atlas(); }
        gfx.uploads.clear();
        a.frame(&mut gfx, false);
        assert_eq!(a.frame_cells.unlocked_uploads, expected);
        assert!(terminal.lock().visible_images().all(|image| gfx.has_image(image.key)));
        assert_eq!(gfx.dl.instances.iter().filter(|v| v.kind == aster_gfx::render::kind::IMAGE).count(), 3);
    }
}

#[test]
fn viewport_changes_before_a_frame_resize_the_live_pane_once() {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    a.take_effects();
    let terminal = a.focused_terminal().unwrap();
    let before = terminal.lock().size();
    for i in 0..64 {
        a.set_viewport(600 + i * 4, 400 + i * 2, 1.0);
    }
    assert_eq!(terminal.lock().size(), before);
    a.frame(&mut gfx, false);
    let sizes = a.take_effects().into_iter().filter_map(|e| match e {
        Effect::Resize { cols, rows, .. } => Some(aster_vt::Size::new(cols.into(), rows.into())),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(sizes, [terminal.lock().size()]);
    a.frame(&mut gfx, false);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Resize { .. })));
}

#[test]
fn static_neighbor_keeps_focused_screen() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.config.terminal.cursor_blink = false;
    a.config.terminal.ligatures = false;
    a.open_default_tab();
    let left = a.focused_pane().unwrap();
    a.run(Action::SplitRight);
    let right = a.focused_pane().unwrap();
    assert_ne!(left, right);
    let now = Instant::now();
    a.frame_at(&mut gfx, false, now);
    for id in [left, right] {
        a.terminal(id).unwrap().lock().feed(b"\x1b[?1049h\x1b[?25l");
    }
    for id in [left, right, left] {
        a.focus_pane(id);
        let terminal = a.focused_terminal().unwrap();
        let rows = terminal.lock().size().rows;
        let text = (1..=rows).map(|row| format!("\x1b[{row};1H{id} row {row}")).collect::<String>();
        for pass in 0..3 {
            terminal.lock().feed(text.as_bytes());
            a.frame_at(&mut gfx, false, now);
            let reused = a.panes[&id].row_cache.rows.iter().all(|row| !row.dirty);
            if pass == 0 { assert!(!reused); }
            if pass == 2 { assert!(reused); }
        }
        terminal.lock().feed(b"\x1b[H!");
        a.frame_at(&mut gfx, false, now);
        terminal.lock().feed(text.as_bytes());
        a.frame_at(&mut gfx, false, now);
        assert!(a.panes[&id].row_cache.rows[0].dirty);
        let expected = gfx.dl.instances.clone();
        a.panes.get_mut(&id).unwrap().row_cache = Default::default();
        a.frame_at(&mut gfx, false, now);
        assert_eq!(expected, gfx.dl.instances);
    }
}

#[test]
fn full_alternate_repaints_reuse_only_identical_unmasked_glyphs() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.config.terminal.cursor_blink = false;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().feed(b"\x1b[?1049h\x1b[?25l");
    let now = Instant::now();
    for (index, text) in ["row", "row", "row", "rot", "ro\u{301}t", "row", "row"].iter().enumerate() {
        let rows = terminal.lock().size().rows;
        let output = (1..=rows).map(|row| format!("\x1b[{row};1H{text}")).collect::<String>();
        terminal.lock().feed(output.as_bytes());
        a.frame_at(&mut gfx, false, now);
        let reused = a.panes[&id].row_cache.rows.iter().all(|row| !row.dirty);
        if index == 2 { assert!(reused); }
        if matches!(index, 3..=5) { assert!(!reused); }
        if index >= 2 {
            let expected = gfx.dl.instances.clone();
            a.panes.get_mut(&id).unwrap().row_cache = Default::default();
            a.frame_at(&mut gfx, false, now);
            assert_eq!(expected, gfx.dl.instances);
        }
    }
    let mut config = a.config.clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["row".into()];
    a.set_config(config);
    for _ in 0..3 {
        terminal.lock().feed(b"\x1b[Hrow");
        a.frame_at(&mut gfx, false, now);
        assert!(a.panes[&id].row_cache.rows[0].dirty);
    }
}

#[test]
fn scrolling_repeated_rows_refreshes_changed_edges_and_matches_fresh_glyphs() {
    let (mut a, mut gfx) = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    a.config.terminal.cursor_blink = false;
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let id = a.focused_pane().unwrap();
    let terminal = a.focused_terminal().unwrap();
    let rows = terminal.lock().size().rows;
    terminal.lock().feed(&b"same text\r\n".repeat(rows + 4));
    let now = Instant::now();
    for delta in [0, 1, -1] {
        terminal.lock().scroll(aster_vt::Scroll::Delta(delta));
        a.frame_at(&mut gfx, false, now);
    }
    let cached = &a.panes[&id].row_cache.rows;
    assert!(!cached[1].dirty);
    assert!(cached.last().unwrap().dirty);
    let expected = gfx.dl.instances.clone();
    a.panes.get_mut(&id).unwrap().row_cache = Default::default();
    a.frame_at(&mut gfx, false, now);
    assert_eq!(expected, gfx.dl.instances);
}

#[test]
fn right_clicking_anywhere_on_a_command_line_offers_its_block() {
    let stream: &[u8] = b"\x1b]133;A\x1b\\PS D:\\P> \x1b]133;B\x1b\\\x1b[?25l\x1b[1;10H\x1b[93mecho\x1b[39;49m \x1b[37mone\x1b[0m\x1b[1;18H\x1b[?25h\r\n\x1b]133;C\x1b\\one\r\ntwo\r\n\x1b]133;D;0\x1b\\\x1b]133;A\x1b\\PS D:\\P> \x1b]133;B\x1b\\";
    let (mut a, mut g) = app();
    a.open_tab(Profile::new("shell", "Local", "powershell.exe", &["-NoLogo"]));
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.panes[&pane].terminal.lock().feed(stream);
    let mut offered = Vec::new();
    for line in 0..4 {
        hover_at(&mut a, &mut g, line, 1);
        let (x, y) = a.mouse;
        a.open_terminal_menu(x, y);
        let menu = a.menu.as_ref().unwrap();
        let first = menu.entries.iter().find_map(|e| if let crate::menu::Entry::Item { label, .. } = e { Some(label.to_string()) } else { None });
        offered.push((first.unwrap(), menu.command.is_some()));
        a.close_menu();
    }
    let block = ("Copy command output".to_owned(), true);
    assert_eq!(offered, [block.clone(), block.clone(), block, ("Copy".to_owned(), false)]);
    hover_at(&mut a, &mut g, 0, 1);
    let (x, y) = a.mouse;
    let target = a.command_target_at(x, y).unwrap();
    a.take_effects();
    a.command_target_action(target, Action::CopyCommandOutput);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "one\ntwo\n")));
    a.command_target_action(target, Action::CopyCommandAndOutput);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text.ends_with("echo one\none\ntwo\n"))));
}

#[test]
fn pending_log_intent_survives_move_and_expires_on_cancel() {
    use crate::logging::Mode;
    for start in [false, true] {
        let mut config = Config::default();
        if !start { config.logging.mode = Mode::RawBytes; }
        let window = || App::new(config.clone(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
        let mut source = window();
        let mut dest = window();
        source.open_default_tab();
        let pane = source.focused_pane().unwrap();
        source.set_session_logging(!start);
        source.take_effects();
        if !start { source.panes.get_mut(&pane).unwrap().pending.take(); }
        source.set_session_logging(start);
        source.take_effects();
        assert!(source.move_live_pane(pane, &mut dest));
        assert_eq!(dest.take_initial_log_job(pane).map(|job| job.settings.mode), start.then_some(Mode::PlainText));
        dest.set_session_logging(start);
        let options = dest.options();
        dest.panes.get_mut(&pane).unwrap().begin_generation(pane, options, None);
        assert_eq!(dest.take_initial_log_job(pane).is_some(), !start);
        dest.set_session_logging(true);
        dest.panes.get_mut(&pane).unwrap().profile.private = true;
        assert!(dest.take_initial_log_job(pane).is_none());
    }
}

fn working_session(on_exit: crate::profile::OnExit) -> (App, PaneId) {
    let mut a = App::new(Config::default(), vec![Profile { on_exit, ..Profile::new("local:shell", "Shell", "sh", &[]) }], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let launch = a.panes.get_mut(&pane).unwrap().pending.take();
    a.panes.get_mut(&pane).unwrap().retry_launch = launch.map(Box::new);
    a.set_pane_pid(pane, 42);
    a.panes[&pane].terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07make\x1b]133;C\x07\r\n[sudo] password for me: ");
    a.toggle_command_watch();
    a.woken();
    a.panes.get_mut(&pane).unwrap().logging = true;
    a.offers.insert(pane, (PaneTransfer::Running, String::new()));
    assert!(a.prompts.contains_key(&pane) && a.panes[&pane].command_started.is_some());
    assert!(matches!(a.tabs[0].command_watch, crate::close::CommandWatch::Marked { .. }));
    (a, pane)
}

fn session_leftovers(a: &App, pane: PaneId) -> (Option<u32>, bool, bool, bool, bool) {
    let p = &a.panes[&pane];
    (p.pid, p.logging, p.command_started.is_some(), a.prompts.contains_key(&pane), a.offers.contains_key(&pane))
}

#[test]
fn a_lost_session_ends_like_an_exited_one() {
    use crate::{close::CommandWatch, profile::OnExit};
    for lost in [true, false] {
        for on_exit in [OnExit::Auto, OnExit::Keep] {
            let (mut a, pane) = working_session(on_exit);
            if lost { a.spawn_failed(pane, "Disconnected"); } else { a.exited(pane, Some(1)); }
            assert_eq!(session_leftovers(&a, pane), (None, false, false, false, false), "lost {lost}");
            assert!(a.panes[&pane].exited.is_some());
            assert_eq!(a.tabs[0].command_watch, CommandWatch::Finished, "lost {lost}");
        }
    }
}

#[test]
fn a_failed_start_says_what_a_key_does_next() {
    use crate::profile::OnExit;
    let failed = |a: &mut App| {
        let pane = a.focused_pane().unwrap();
        a.spawn_failed(pane, "no such program");
        let text = a.panes[&pane].terminal.lock().buffer_text();
        (pane, text)
    };
    let (mut a, _) = working_session(OnExit::Auto);
    let (pane, text) = failed(&mut a);
    assert!(text.contains("no such program") && text.contains("Press any key to close"), "{text}");
    a.write(pane, b"x".to_vec());
    assert!(!a.panes.contains_key(&pane));
    a.run_command(&["missing".into()], None);
    let text = failed(&mut a).1;
    assert!(text.contains("Enter to rerun") && !text.contains("to close"), "{text}");
}

#[test]
fn a_restart_drops_the_old_session_without_reporting_its_command() {
    use crate::{close::CommandWatch, profile::OnExit};
    let (mut a, pane) = working_session(OnExit::Keep);
    a.restart_session(pane);
    assert_eq!(session_leftovers(&a, pane), (None, false, false, false, false));
    assert_eq!(a.tabs[0].command_watch, CommandWatch::Off);
    let (mut a, pane) = working_session(OnExit::Keep);
    a.panes.get_mut(&pane).unwrap().profile.serial = Some("device:9600".into());
    a.prepare_serial_retry(pane);
    assert_eq!(session_leftovers(&a, pane), (None, false, false, false, false));
    assert_eq!(a.tabs[0].command_watch, CommandWatch::Off);
}

#[path = "random_events.rs"]
mod random_events;

#[test]
fn losing_focus_ends_every_drag_once() {
    let written = |a: &mut App| a.take_effects().into_iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }).collect::<Vec<_>>();
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b[?1002h\x1b[?1006h");
    a.on_event(Event::Focus(true));
    let (x, y) = (a.chrome.content.x + 60.0, a.chrome.content.y + 60.0);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    assert!(matches!(a.drag, Drag::Report { .. }));
    written(&mut a);
    a.on_event(Event::Focus(false));
    let sent = written(&mut a);
    assert_eq!(sent.iter().filter(|bytes| bytes.starts_with(b"\x1b[<") && bytes.ends_with(b"m")).count(), 1, "{sent:?}");
    a.on_event(Event::MouseMove { x: x + 40.0, y });
    a.on_event(Event::MouseUp { x: x + 40.0, y, button: MouseButton::Left });
    assert!(written(&mut a).is_empty());

    a.drag = Drag::SidebarResize { width: 333.0 };
    a.on_event(Event::Focus(false));
    assert_eq!(a.drag, Drag::None);
    assert_eq!(a.config.appearance.profile_sidebar_width, 333.0);
    a.on_event(Event::MouseMove { x: 500.0, y });
    assert_eq!(a.config.appearance.profile_sidebar_width, 333.0);

    a.open_default_tab();
    a.frame(&mut gfx, false);
    let (tabs, order) = (a.tabs.len(), a.tabs.iter().map(|t| t.focus).collect::<Vec<_>>());
    a.take_effects();
    for drag in [
        Drag::Tab { index: 0, start: (20.0, 10.0), grab: (3.0, 3.0), moved: true },
        Drag::Pane { pane, start: (20.0, 10.0), moved: true },
        Drag::TabClose(0),
        Drag::Button(HitArea::Close),
        Drag::Plus,
        Drag::SnippetResize,
        Drag::TerminalScrollbar { pane, grab: 1.0 },
    ] {
        a.drag = drag.clone();
        a.on_event(Event::Focus(false));
        assert_eq!(a.drag, Drag::None, "{drag:?} goes on without focus");
        a.on_event(Event::MouseMove { x: 5000.0, y: 5000.0 });
        a.on_event(Event::MouseUp { x: 5000.0, y: 5000.0, button: MouseButton::Left });
        assert_eq!(a.tabs.len(), tabs);
        assert_eq!(a.tabs.iter().map(|t| t.focus).collect::<Vec<_>>(), order);
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::MovePaneWindow { .. })), "{drag:?} was finished");
    }
}

#[test]
fn a_prompt_that_opens_during_a_drag_ends_it_once() {
    let releases = |a: &mut App| a.take_effects().into_iter().filter(|e| matches!(e, Effect::Write { bytes, .. } if bytes.starts_with(b"\x1b[<") && bytes.ends_with(b"m"))).count();
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.frame(&mut gfx, false);
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b[?1002h\x1b[?1006h");
    let (x, y) = (a.chrome.content.x + 60.0, a.chrome.content.y + 60.0);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    assert!(matches!(a.drag, Drag::Report { .. }));
    releases(&mut a);
    a.crash_notice(None, true);
    a.frame(&mut gfx, false);
    assert_eq!(releases(&mut a), 1);
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    assert_eq!(releases(&mut a), 0);

    a.overlay = None;
    a.frame(&mut gfx, false);
    a.drag = Drag::SidebarResize { width: 333.0 };
    a.crash_notice(None, true);
    a.frame(&mut gfx, false);
    assert_eq!(a.drag, Drag::None);
    assert_eq!(a.config.appearance.profile_sidebar_width, 333.0);
}

#[test]
fn keyboard_focus_is_visible_on_chosen_and_checked_controls() {
    use aster_proto::ssh::*;
    use crate::ssh_auth::Focus;
    let shot = |a: &mut App, gfx: &mut Gfx<Mono>| { a.frame(gfx, false); a.frame(gfx, false); format!("{:?}", gfx.dl.instances) };
    let mut config = Config::default();
    config.appearance.animations = crate::config::Animations::Off;
    config.profiles = vec![Profile { ssh: Some("ann@host".into()), builtin: false, ..Profile::new("custom:a", "A", "", &[]) }];
    let mut a = crate::support::ready(config);
    let mut gfx = Gfx::new(Mono, 1024);
    a.on_event(Event::Focus(true));
    a.open_tab(a.config.profiles[0].clone());
    let pane = a.focused_pane().unwrap();
    let mut form = crate::ssh_forward_form::ForwardForm::new(pane);
    form.save = true;
    a.ssh_forward_form = Some(form);
    assert!(a.can_save_forward(pane));
    let mut seen = Vec::new();
    for focus in [99, 0, 4, crate::ssh_forward_form::SAVE, crate::ssh_forward_form::CANCEL, crate::ssh_forward_form::ADD] {
        a.ssh_forward_form.as_mut().unwrap().focus = focus;
        let picture = shot(&mut a, &mut gfx);
        assert!(!seen.contains(&picture), "forward form focus {focus} looks like another state");
        seen.push(picture);
    }
    a.ssh_forward_form = None;
    let challenge = InteractiveChallenge { id: 1, name: String::new(), instructions: "Open https://example.test/device".into(), prompts: vec![InteractivePrompt { label: "Password".into(), echo: false }], remember: Some(0) };
    a.ssh_event(pane, SshEvent::Challenge(challenge));
    crate::support::settle(&mut a);
    let link = a.ssh_auth[&pane].rows.iter().position(|row| matches!(row, crate::ssh_auth::Row::Link(_))).unwrap();
    for remember in [false, true] {
        a.ssh_auth.get_mut(&pane).unwrap().remember = remember;
        a.ssh_auth.get_mut(&pane).unwrap().focus = Focus::Prompt(99);
        let none = shot(&mut a, &mut gfx);
        for focus in [Focus::Remember, Focus::Link(link)] {
            a.ssh_auth.get_mut(&pane).unwrap().focus = focus;
            assert!(shot(&mut a, &mut gfx) != none, "sign-in focus {focus:?} with remember {remember}");
        }
    }
}

#[test]
fn duplicating_a_file_viewer_opens_nothing() {
    let (mut a, _) = app();
    a.can_elevate = true;
    a.open_default_tab();
    a.restore_file_view(&crate::file_viewer::SavedFile::Local { path: "D:/notes.txt".into() });
    let viewer = *a.panes.iter().find(|(_, p)| p.profile.viewer).unwrap().0;
    a.tabs[0].root = crate::panes::Node::Leaf(viewer);
    a.tabs[0].focus = viewer;
    let panes = a.panes.len();
    for action in [Action::DuplicateTab, Action::DuplicateAsAdmin] {
        a.run(action.clone());
        assert_eq!((a.tabs.len(), a.panes.len()), (1, panes), "{action:?}");
        let enabled = a.tab_menu_entries(0).into_iter().find_map(|entry| match entry {
            crate::menu::Entry::Item { action: found, enabled, .. } if found == action => Some(enabled),
            _ => None,
        });
        assert_eq!(enabled, Some(false), "{action:?}");
    }
}

fn waiting_for_port() -> (App, Gfx<Mono>, PaneId, PaneId) {
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    let shell = a.focused_pane().unwrap();
    a.split_with(crate::panes::Side::Right, serial_profile("device:115200,8N1"));
    let port = a.focused_pane().unwrap();
    a.frame(&mut gfx, false);
    a.prepare_serial_retry(port);
    a.take_effects();
    (a, gfx, shell, port)
}

#[test]
fn a_port_waiting_to_reconnect_is_not_a_live_session() {
    let (mut a, _gfx, shell, port) = waiting_for_port();
    a.run(Action::BroadcastToTab);
    assert_eq!(a.broadcast_targets(), [shell]);
    assert!(!a.broadcast_hint(port));
    assert!(!a.cli_writable(port));
    assert!(a.recipient(port).is_none());
    assert!(!a.env_target(port, a.panes[&port].generation));
    assert!(a.image_paste_target().is_none());
    a.run(Action::SerialBreak);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SerialControl { .. })));
    assert!(!a.command_picks().iter().any(|pick| pick.value == "serial-break"));
    assert!(a.command_picks().iter().any(|pick| pick.value == "serial-speed"));
}

#[test]
fn broadcast_reaches_a_waiting_port_only_from_its_own_pane() {
    let (mut a, _gfx, shell, port) = waiting_for_port();
    a.run(Action::BroadcastToTab);
    a.write_focused(b"\r".to_vec());
    assert_eq!(writes(&a.take_effects()), [b"\r", b"\r"]);
    a.focus_pane(shell);
    a.take_effects();
    a.write_focused(b"\x1b".to_vec());
    assert_eq!(writes(&a.take_effects()), [b"\x1b"]);
    assert!(a.panes.contains_key(&port));
}

#[test]
fn a_lost_port_reports_the_end_of_its_session() {
    let (mut a, mut gfx) = app();
    a.config.notifications.command_finished = true;
    a.open_tab(serial_profile("device:115200,8N1"));
    a.frame(&mut gfx, false);
    let port = a.focused_pane().unwrap();
    a.take_effects();
    a.prepare_serial_retry(port);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Notify(n) if n.title == "Process finished")));
}

#[test]
fn every_reconnect_opens_the_port_at_the_confirmed_speed() {
    let speeds = |a: &mut App| a.take_effects().into_iter().filter_map(|e| if let Effect::Spawn { launch, .. } = e { launch.serial } else { None }).collect::<Vec<_>>();
    let (mut a, mut gfx) = app();
    a.open_tab(serial_profile("device:115200,8N1,rtscts"));
    a.frame(&mut gfx, false);
    let port = a.focused_pane().unwrap();
    assert_eq!(speeds(&mut a), ["device:115200,8N1,rtscts"]);
    a.serial_speed_confirmed(port, 115200);
    assert_eq!(a.panes[&port].retry_launch.as_ref().unwrap().serial.as_deref(), Some("device:115200,8N1,rtscts"));
    a.serial_speed_confirmed(port, 9600);
    a.run(Action::RestartSerial);
    assert_eq!(speeds(&mut a), ["device:9600,8N1,rtscts"]);
    a.run(Action::DisconnectTab);
    a.run(Action::ReconnectTab);
    assert_eq!(speeds(&mut a), ["device:9600,8N1,rtscts"]);
    assert_eq!(a.panes[&port].source_profile.serial.as_deref(), Some("device:115200,8N1,rtscts"));
}

#[test]
fn a_reconnecting_port_is_live_again() {
    let (mut a, _gfx, shell, port) = waiting_for_port();
    a.serial_reconnecting(port);
    a.run(Action::BroadcastToTab);
    assert_eq!(a.broadcast_targets(), [shell, port]);
    assert!(a.cli_writable(port));
    a.prepare_serial_retry(port);
    a.exited(port, Some(1));
    assert!(!a.panes[&port].waiting_for_port);
}

#[test]
fn a_launch_knows_the_kind_of_its_profile() {
    use crate::profile::ProfileKind;
    let base = || Profile { command: "shell".into(), ..profile("kind") };
    let cases = [
        (base(), ProfileKind::Local), (Profile { ssh: Some("ann@host".into()), ..base() }, ProfileKind::Ssh),
        (Profile { serial: Some("device:9600".into()), ..base() }, ProfileKind::Serial), (Profile { socket: Some("telnet://host.test:23".into()), ..base() }, ProfileKind::Socket),
        (Profile { ssh: Some("ann@host".into()), serial: Some("device:9600".into()), socket: Some("telnet://host.test:23".into()), ..base() }, ProfileKind::Ssh),
    ];
    let (mut a, _) = app();
    for (profile, kind) in cases {
        assert_eq!(profile.kind(), kind);
        let id = a.new_pane_in(profile, None);
        assert_eq!(a.panes[&id].pending.as_ref().unwrap().kind(), kind);
    }
}

#[test]
fn a_closed_pane_takes_its_overlay_along() {
    use crate::overlay::OverlayKind;
    let (mut a, _) = app();
    a.open_default_tab();
    let other = a.focused_pane().unwrap();
    a.run(Action::SplitRight);
    let pane = a.focused_pane().unwrap();
    for (kind, stays) in [(OverlayKind::SerialSpeed(pane), false), (OverlayKind::PaneProfile(pane), false), (OverlayKind::PaneProfile(other), true), (OverlayKind::Commands, true)] {
        a.open_overlay(kind);
        assert!(a.overlay.is_some());
        a.forget_pane_refs(pane);
        assert_eq!(a.overlay.take().is_some(), stays, "{kind:?}");
    }
}

#[test]
fn default_contrast_lifts_dark_command_flags_but_keeps_block_graphics() {
    let (mut app, mut gfx) = app();
    app.config.appearance.animations = crate::config::Animations::Off;
    app.open_default_tab();
    app.frame(&mut gfx, false);
    let terminal = app.focused_terminal().unwrap();
    let dark = crate::theme::color(aster_vt::Rgb { r: 0x31, g: 0x31, b: 0x31 });
    let count = |app: &mut App, gfx: &mut Gfx<_>, bytes: &[u8]| {
        terminal.lock().feed(b"\x1b[2J\x1b[H\x1b[38;2;49;49;49m");
        terminal.lock().feed(bytes);
        app.frame(gfx, false);
        gfx.dl.instances.iter().filter(|i| i.color == dark.0).count()
    };
    assert_eq!(count(&mut app, &mut gfx, b"-fsSL"), 0);
    assert!(count(&mut app, &mut gfx, "▀▀".as_bytes()) >= 2);
    app.config.terminal.minimum_contrast_ratio = 1.0;
    assert!(count(&mut app, &mut gfx, b"-fsSL") >= 5);
}
