use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn app() -> App {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    a.take_effects();
    a
}

#[test]
fn the_floating_pane_keeps_its_process_while_hidden() {
    let mut a = app();
    let tiled = a.focused_pane().unwrap();
    a.run(Action::ToggleFloating);
    let floating = a.focused_pane().unwrap();
    assert_ne!(floating, tiled);
    assert_eq!(a.visible_floating(), Some(floating));
    assert!(!a.tabs[a.active].root.contains(floating));
    a.run(Action::ToggleFloating);
    assert_eq!(a.focused_pane(), Some(tiled));
    assert!(a.panes.contains_key(&floating));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Kill { pane, .. } if *pane == floating)));
    a.run(Action::ToggleFloating);
    assert_eq!(a.focused_pane(), Some(floating));
}

#[test]
fn focusing_a_tiled_pane_hides_the_floating_one_and_closing_it_forgets_it() {
    let mut a = app();
    let tiled = a.focused_pane().unwrap();
    a.run(Action::ToggleFloating);
    let floating = a.focused_pane().unwrap();
    a.focus_pane(tiled);
    assert_eq!(a.visible_floating(), None);
    a.run(Action::ToggleFloating);
    a.close_pane(floating);
    assert!(a.floating.is_none());
    assert!(!a.panes.contains_key(&floating));
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(a.focused_pane(), Some(tiled));
}

#[test]
fn the_floating_pane_is_not_saved_with_the_session() {
    let mut a = app();
    a.run(Action::ToggleFloating);
    assert_eq!(a.snapshot().tabs.len(), 1);
}

#[test]
fn the_floating_rectangle_stays_inside_the_content() {
    let content = Rect::new(0.0, 40.0, 1000.0, 660.0);
    let r = floating_rect(content, 1.0);
    assert!(r.x >= content.x && r.right() <= content.right() && r.y >= content.y && r.bottom() <= content.bottom());
    assert!(r.w > content.w / 2.0);
    let tiny = floating_rect(Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    assert!(tiny.w <= 200.0 && tiny.h <= 100.0);
}

#[test]
fn splitting_a_floating_pane_never_changes_the_tiled_tree() {
    for empty in [true, false] {
        let mut a = app();
        if empty { a.close_tab(0); }
        let tiled = a.focused_pane();
        a.run(Action::ToggleFloating);
        let before = a.panes.len();
        a.run(Action::SplitRight);
        assert_eq!(a.panes.len(), before);
        assert_eq!(a.tabs.get(a.active).map(|t| t.focus), tiled);
    }
}

#[test]
fn a_new_view_and_tab_receive_focus_over_a_floating_pane() {
    let mut a = app();
    a.toggle_floating();
    let floating = a.focused_pane().unwrap();
    let view = a.open_view("result".into(), "report", None);
    assert_eq!(a.focused_pane(), Some(view));
    a.toggle_floating();
    assert_eq!(a.focused_pane(), Some(floating));
    a.open_default_tab();
    assert_eq!(a.focused_pane(), Some(a.tabs[a.active].focus));
    assert!(a.panes.contains_key(&floating));
}

#[test]
fn dragging_selects_and_scrolls_in_tiled_and_floating_panes() {
    use crate::input::{Event, MouseButton};
    for floating in [false, true] {
        let (mut a, mut g) = crate::support::first_frame();
        if floating { a.run(Action::ToggleFloating); }
        a.frame(&mut g, false);
        let pane = a.focused_pane().unwrap();
        let text: String = (0..200).map(|i| format!("row {i}\r\n")).collect();
        a.terminal(pane).unwrap().lock().feed(format!("{text}hello world").as_bytes());
        a.frame(&mut g, false);
        let rect = a.layout.panes.iter().find(|(id, _)| *id == pane).unwrap().1;
        let inner = crate::view::pane_inner_with(a.pane_terminal_rect(pane, rect), a.ui(), &a.config.terminal);
        let m = a.metrics.unwrap();
        let (x, y) = (inner.x, inner.y + (a.terminal(pane).unwrap().lock().cursor().line as f32 + 0.5) * m.h);
        a.on_event(Event::MouseDown { x: x + 1.0, y, button: MouseButton::Left, clicks: 1 });
        a.on_event(Event::MouseMove { x: x + 5.2 * m.w, y });
        assert_eq!(a.terminal(pane).unwrap().lock().selection_text().as_deref(), Some("hello"), "floating={floating}");
        a.on_event(Event::MouseMove { x: x + 5.2 * m.w, y: rect.y - 2.0 * m.h });
        let due = a.selection_scroll_deadline().expect("auto-scroll above the pane");
        a.tick_selection_scroll(due);
        a.tick_selection_scroll(due + std::time::Duration::from_millis(50));
        assert_eq!(a.terminal(pane).unwrap().lock().display_offset(), 4, "floating={floating}");
        a.on_event(Event::MouseMove { x: x + 5.2 * m.w, y: rect.bottom() + 2.0 * m.h });
        assert!(a.selection_scroll_deadline().is_some());
        a.on_event(Event::MouseUp { x: x + 5.2 * m.w, y, button: MouseButton::Left });
        assert!(a.selection_scroll_deadline().is_none());
    }
}

#[test]
fn a_focused_floating_pane_receives_its_own_input_in_every_broadcast_mode() {
    use crate::input::{Event, Key, Mods};
    for mode in [Action::BroadcastToTab, Action::BroadcastToAllTabs] {
        let mut config = Config::default();
        config.terminal.large_paste_warning_kib = 0;
        config.snippets.insert("s".into(), crate::config::Snippet { text: "snippet".into(), tags: Vec::new() });
        let mut a = crate::support::ready(config);
        a.open_default_tab();
        a.run(Action::SplitRight);
        a.run(mode);
        a.run(Action::ToggleFloating);
        let floating = a.visible_floating().unwrap();
        for pane in a.panes.values_mut() { pane.pending = None; }
        a.take_effects();
        let check = |a: &mut App, name: &str| {
            let targets: Vec<_> = a.take_effects().into_iter().filter_map(|e| match e {
                Effect::Write { pane, .. } | Effect::StreamPaste { pane, .. } => Some(pane),
                _ => None,
            }).collect();
            assert!(!targets.is_empty() && targets.iter().all(|pane| *pane == floating), "{name}: {targets:?}, floating {floating}");
        };
        a.on_event(Event::Char('x'));
        check(&mut a, "text");
        a.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: true });
        check(&mut a, "key");
        a.run(Action::DeletePreviousWord);
        check(&mut a, "action");
        a.paste("short".into());
        check(&mut a, "paste");
        a.paste("x".repeat(crate::paste_stream::THRESHOLD + 1));
        check(&mut a, "long paste");
        a.paste_snippet("s", false);
        check(&mut a, "snippet");
        a.start_macro_steps(vec![crate::macros::Step::Text("macro".into())]);
        check(&mut a, "macro");
        assert_eq!(a.session_targets().iter().map(|(pane, _)| *pane).collect::<Vec<_>>(), [floating]);
        a.panes.get_mut(&floating).unwrap().read_only = true;
        a.on_event(Event::Char('x'));
        a.paste("short".into());
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
        a.run(Action::ToggleFloating);
        a.on_event(Event::Char('x'));
        let count = a.take_effects().iter().filter(|e| matches!(e, Effect::Write { .. })).count();
        assert!(count >= 2);
    }
}

#[test]
fn dividers_of_tiled_panes_are_drawn_below_the_floating_pane() {
    let (mut a, mut gfx) = crate::support::first_frame();
    a.run(Action::SplitRight);
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let pane = floating_rect(a.chrome.content, 1.0).snap();
    let covers = |r: [f32; 4]| r[0] <= pane.x && r[1] <= pane.y && r[0] + r[2] >= pane.right() && r[1] + r[3] >= pane.bottom();
    let instances = &gfx.dl.instances;
    let divider = instances.iter().rposition(|i| i.color == a.theme.divider.0 && i.rect[2] < 4.0 && i.rect[3] > pane.h).unwrap();
    let background = instances.iter().rposition(|i| i.color == a.theme.background.0 && covers(i.rect)).unwrap();
    assert!(divider < background, "{divider} {background}");
}

fn left_press(a: &mut App, x: f32, y: f32) {
    use crate::input::{Event, MouseButton};
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
}

#[test]
fn a_divider_below_the_floating_pane_is_out_of_reach() {
    use crate::input::{CursorIcon, Event};
    let (mut a, mut gfx) = crate::support::first_frame();
    a.run(Action::SplitRight);
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let floating = a.focused_pane().unwrap();
    let area = floating_rect(a.chrome.content, 1.0);
    let x = a.layout.splitters[0].rect.x + 1.0;
    let shape = |a: &mut App| a.take_effects().into_iter().filter_map(|e| if let Effect::Cursor(icon) = e { Some(icon) } else { None }).last();
    a.on_event(Event::MouseMove { x, y: area.bottom() + 10.0 });
    assert_eq!(shape(&mut a), Some(CursorIcon::ResizeHorizontal));
    let y = area.y + area.h / 2.0;
    a.on_event(Event::MouseMove { x, y });
    assert_eq!(shape(&mut a), Some(CursorIcon::Default));
    left_press(&mut a, x, y);
    assert!(matches!(a.drag, crate::app::Drag::Select { pane, .. } if pane == floating), "{:?}", a.drag);
}

#[test]
fn a_collapsed_stack_header_below_the_floating_pane_is_out_of_reach() {
    let (mut a, mut gfx) = crate::support::first_frame();
    a.run(Action::SplitBottom);
    a.run(Action::SplitBottom);
    a.run(Action::StackPanes);
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let floating = a.focused_pane().unwrap();
    let area = floating_rect(a.chrome.content, 1.0);
    let x = area.x + 40.0;
    let header = a.layout.stack_headers.iter().find(|(id, r)| a.layout.headers.contains(id) && area.contains(x, r.y + r.h / 2.0)).unwrap().1;
    left_press(&mut a, x, header.y + header.h / 2.0);
    assert_eq!(a.visible_floating(), Some(floating));
    assert_eq!(a.focused_pane(), Some(floating));
}

#[test]
fn a_paste_cancel_button_below_the_floating_pane_is_out_of_reach() {
    let (mut a, mut gfx) = crate::support::first_frame();
    let covered = a.focused_pane().unwrap();
    a.run(Action::SplitRight);
    a.focus_pane(covered);
    a.run(Action::SplitBottom);
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let floating = a.focused_pane().unwrap();
    for pane in [covered, floating] {
        let progress = crate::paste_stream::PasteJob::new(Arc::new("text".into()), false, 0, std::time::Duration::ZERO).1;
        a.panes.get_mut(&pane).unwrap().paste_progress.push_back(progress);
    }
    let cancel = |a: &App, pane| {
        let rect = a.layout.panes.iter().find(|(id, _)| *id == pane).unwrap().1;
        let button = crate::paste_editor::progress_rect(rect, 1.0).1;
        (button.x + button.w / 2.0, button.y + button.h / 2.0)
    };
    let (x, y) = cancel(&a, covered);
    assert_eq!(a.pane_at(x, y).unwrap().0, floating);
    left_press(&mut a, x, y);
    assert_eq!(a.panes[&covered].paste_progress.len(), 1);
    assert_eq!(a.panes[&floating].paste_progress.len(), 1);
    let (x, y) = cancel(&a, floating);
    left_press(&mut a, x, y);
    assert!(a.panes[&floating].paste_progress.is_empty());
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let (x, y) = cancel(&a, covered);
    left_press(&mut a, x, y);
    assert!(a.panes[&covered].paste_progress.is_empty());
}

#[test]
fn a_click_where_the_broadcast_hint_is_hidden_keeps_the_broadcast() {
    let (mut a, mut gfx) = crate::support::first_frame();
    a.run(Action::SplitRight);
    a.run(Action::BroadcastToTab);
    a.run(Action::ToggleFloating);
    a.frame(&mut gfx, false);
    let (x, y) = (a.chrome.content.x + 20.0, a.chrome.content.bottom() - 4.0);
    let pane = a.pane_at(x, y).unwrap().0;
    assert_ne!(Some(pane), a.visible_floating());
    left_press(&mut a, x, y);
    assert!(a.broadcast.is_some());
    assert_eq!(a.visible_floating(), None);
    assert_eq!(a.focused_pane(), Some(pane));
    a.frame(&mut gfx, false);
    left_press(&mut a, x, y);
    assert!(a.broadcast.is_none());
}
