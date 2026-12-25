use super::*;
use crate::app::Effect;
use crate::config::{Config, RightClick};
use crate::input::{Event, Mods, MouseButton};
use crate::profile::Profile;

fn app(tabs: usize) -> App {
    let mut a = crate::support::with_tabs(Profile::new("local:a", "A", "a.exe", &[]), tabs);
    a.chrome = a.tab_chrome();
    a.take_effects();
    a
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

fn right_click(a: &mut App, x: f32, y: f32) {
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Right, clicks: 1 });
}

fn labels(a: &App) -> Vec<(&str, bool)> {
    a.menu.as_ref().unwrap().entries.iter().filter_map(|e| if let Entry::Item { label, enabled, .. } = e { Some((label.as_ref(), *enabled)) } else { None }).collect()
}

#[test]
fn snippet_menu_ignores_global_shortcuts() {
    let mut a = app(1);
    for custom in [false, true] {
        let mut config = Config::parse("[snippets.demo]\ntext='saved'").unwrap();
        if custom { config.hotkeys.insert(Action::CloseTab.id(), vec!["F8".into()]); }
        a.set_config(config);
        a.snippet_menu_action("demo".into(), Action::NewTab);
        assert!(a.overlay.is_none());
        a.open_tab_menu(0, 0.0, 0.0);
        let menu = a.menu.as_ref().unwrap();
        assert!((0..menu.entries.len()).any(|i| menu.shortcut_action(i) == Some(&Action::CloseTab)));
        a.open_snippet_menu("demo".into(), 0.0, 0.0);
        let menu = a.menu.as_ref().unwrap();
        assert!((0..menu.entries.len()).all(|i| menu.shortcut_action(i).is_none()));
        key(&mut a, Key::End);
        key(&mut a, Key::Enter);
        assert_eq!(a.overlay.as_ref().unwrap().kind, crate::overlay::OverlayKind::DeleteSnippet);
        assert_eq!(a.tabs.len(), 1);
        a.close_overlay();
    }
}

#[test]
fn tab_menu_adds_only_the_current_probe_result_as_a_disabled_row() {
    let mut a = app(2);
    a.set_pane_pid(a.tabs[0].focus, 41);
    a.open_tab_menu(0, 0.0, 0.0);
    let request = a.menu.as_ref().unwrap().process_request.unwrap().0;
    assert!(labels(&a).contains(&("Change profile…", true)));
    assert!(!labels(&a).iter().any(|(s, _)| s.starts_with("Running:")));
    a.open_tab_menu(1, 0.0, 0.0);
    a.foreground_children_ready([(request, 41, Some((52, "build".into())))]);
    assert!(!labels(&a).iter().any(|(s, _)| s.starts_with("Running:")));
    a.open_tab_menu(0, 0.0, 0.0);
    let request = a.menu.as_ref().unwrap().process_request.unwrap().0;
    a.foreground_children_ready([(request, 41, Some((52, "build".into())))]);
    assert!(labels(&a).contains(&("Running: build (52)", false)));
}

#[test]
fn menu_item_delay_is_staggered_and_capped() {
    let now = std::time::Instant::now();
    assert_eq!(item_delay(0), std::time::Duration::ZERO);
    assert_eq!(item_delay(3), 3 * crate::motion::UNFOLD_STEP);
    assert_eq!(item_delay(7), crate::motion::UNFOLD_STEP_MAX);
    assert_eq!(item_delay(100), crate::motion::UNFOLD_STEP_MAX);
    let start = now + item_delay(3);
    assert_eq!(item_progress(now, start, 3), 0.0);
    assert!(item_progress(now, start + crate::motion::UNFOLD_ITEM / 2, 3) > 0.0);
    assert_eq!(item_progress(now, start + crate::motion::UNFOLD_ITEM, 3), 1.0);
}

#[test]
fn menu_unfolds_from_the_edge_at_the_pointer() {
    let mut a = app(1);
    a.open_terminal_menu(400.0, 100.0);
    let down = a.menu_geometry().unwrap();
    assert_eq!(down.unfolded(0.5).y, down.frame.y);
    assert_eq!(down.unfolded(0.5).h, down.frame.h / 2.0);

    a.open_terminal_menu(400.0, 650.0);
    let up = a.menu_geometry().unwrap();
    assert_eq!(up.unfolded(0.5).bottom(), up.frame.bottom());
    assert_eq!(up.unfolded(0.5).h, up.frame.h / 2.0);
    assert_eq!(up.unfolded(1.0), up.frame);
}

#[test]
fn right_clicking_a_tab_activates_it_and_offers_only_possible_actions() {
    let mut a = app(3);
    let r = a.chrome.tabs[0].rect;
    right_click(&mut a, r.x + 10.0, r.y + 10.0);
    assert_eq!(a.active, 0);
    let items = labels(&a);
    assert!(items.contains(&("Move left", false)));
    assert!(items.contains(&("Close tabs to the left", false)));
    assert!(items.contains(&("Close tabs to the right", true)));
}

#[test]
fn keyboard_navigation_skips_separators_and_disabled_items() {
    let mut a = app(1);
    let r = a.chrome.tabs[0].rect;
    right_click(&mut a, r.x + 10.0, r.y + 10.0);
    assert!(!labels(&a).iter().any(|(label, _)| *label == "Save the layout as a profile"));
    for action in [Action::NewTab, Action::DuplicateTab, Action::RenameTab, Action::ChangePaneProfile, Action::PinTab, Action::SetTabColor, Action::NotifyOutput, Action::SaveAsProfile, Action::CloseTab] {
        key(&mut a, Key::Down);
        let m = a.menu.as_ref().unwrap();
        assert_eq!(m.action(m.selected.unwrap()), Some(action));
    }
    key(&mut a, Key::Up);
    let m = a.menu.as_ref().unwrap();
    assert_eq!(m.action(m.selected.unwrap()), Some(Action::SaveAsProfile));
    key(&mut a, Key::Escape);
    assert!(!a.menu_open());
}

#[test]
fn choosing_an_item_runs_its_action_and_closes_the_menu() {
    let mut a = app(3);
    let r = a.chrome.tabs[1].rect;
    right_click(&mut a, r.x + 10.0, r.y + 10.0);
    let geo = a.menu_geometry().unwrap();
    let (_, row) = geo.rows.iter().find(|(i, _)| a.menu.as_ref().unwrap().action(*i) == Some(Action::CloseOtherTabs)).copied().unwrap();
    a.on_event(Event::MouseDown { x: row.x + 5.0, y: row.y + 5.0, button: MouseButton::Left, clicks: 1 });
    assert!(!a.menu_open());
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn a_click_outside_only_closes_the_menu() {
    let mut a = app(2);
    let r = a.chrome.tabs[0].rect;
    right_click(&mut a, r.x + 10.0, r.y + 10.0);
    a.on_event(Event::MouseDown { x: 900.0, y: 650.0, button: MouseButton::Left, clicks: 1 });
    assert!(!a.menu_open());
    assert_eq!(a.tab_count(), 2);
}

#[test]
fn the_pin_menu_reflects_state_and_skips_protected_close_targets() {
    let mut a = app(3);
    a.open_tab_menu(2, 20.0, 20.0);
    assert!(labels(&a).contains(&("Pin tab", true)));
    a.run(Action::PinTab);
    a.open_tab_menu(0, 20.0, 20.0);
    assert!(labels(&a).contains(&("Unpin tab", true)));
    assert!(labels(&a).contains(&("Move right", false)));
    a.open_tab_menu(1, 20.0, 20.0);
    assert!(labels(&a).contains(&("Close tabs to the left", false)));
}

#[test]
fn the_menu_stays_inside_the_window() {
    let menu = Menu { entries: vec![Entry::Separator; 3], at: (990.0, 690.0), selected: None, width: 0.0, scroll: 0.0, profile: None, snippet: None, workspace: None, process_request: None, link: None, secret: None, command: None, opened_at: std::time::Instant::now() };
    let geo = geometry(&menu, 1.0, (1000.0, 700.0));
    assert!(geo.frame.right() <= 1000.0 && geo.frame.bottom() <= 700.0);
}

#[test]
fn a_sidebar_menu_fits_a_short_window_and_owns_caption_clicks() {
    use crate::input::HitArea;
    let mut a = app(1);
    a.config.appearance.tab_bar_position = crate::config::TabBarPosition::Right;
    a.set_viewport(720, 350, 1.0);
    a.chrome = a.tab_chrome();
    let r = a.chrome.tabs[0].rect;
    right_click(&mut a, r.right() - 2.0, r.y + 12.0);
    let geo = a.menu_geometry().unwrap();
    assert!(geo.frame.right() <= 720.0 && geo.frame.bottom() <= 350.0);
    assert!(geo.rows.iter().all(|(_, row)| row.h >= 16.0 && row.bottom() <= geo.frame.bottom()));
    let (_, first) = geo.rows[0];
    let (x, y) = (first.right() - 4.0, first.y + first.h / 2.0);
    assert!(a.chrome.close.contains(x, y));
    assert_eq!(a.hit_test(x, y), HitArea::Client);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    assert_eq!(a.tab_count(), 2);
}

#[test]
fn the_terminal_menu_appears_when_right_click_is_set_to_menu() {
    let mut a = app(1);
    let mut config = Config::default();
    config.terminal.right_click = RightClick::Menu;
    a.set_config(config);
    let pane = a.focused_pane().unwrap();
    a.layout = crate::panes::Layout { panes: vec![(pane, a.chrome.content)], ..Default::default() };
    right_click(&mut a, 500.0, 400.0);
    assert_eq!(labels(&a)[0], ("Copy", false));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::RequestTargetedPaste(_))));
}

#[test]
fn command_notification_menu_follows_the_tab_shell_and_watch_state() {
    let mut a = app(1);
    a.open_tab_menu(0, 25.0, 20.0);
    assert!(labels(&a).contains(&("Notify when the command finishes", false)));
    a.set_pane_pid(a.focused_pane().unwrap(), 56);
    a.open_tab_menu(0, 25.0, 20.0);
    assert!(labels(&a).contains(&("Notify when the command finishes", true)));
    let i = a.menu.as_ref().unwrap().entries.iter().position(|e| matches!(e, Entry::Item { action: Action::NotifyCommand, .. })).unwrap();
    a.run_menu(i);
    a.open_tab_menu(0, 25.0, 20.0);
    assert!(labels(&a).contains(&("Cancel command notification", true)));
}

#[test]
fn output_notification_can_be_armed_and_cancelled_from_the_tab_menu() {
    let mut a = app(1);
    let pane = a.focused_pane().unwrap();
    let output_item = |a: &App| a.menu.as_ref().unwrap().entries.iter()
        .position(|entry| matches!(entry, Entry::Item { action: Action::NotifyOutput, .. })).unwrap();
    a.open_tab_menu(0, 25.0, 20.0);
    let index = output_item(&a);
    assert!(matches!(a.menu.as_ref().unwrap().entries[index - 1], Entry::Item { action: Action::NotifyCommand, .. }));
    assert!(labels(&a).contains(&("Notify on next output", true)));
    a.run_menu(index);
    a.open_tab_menu(0, 25.0, 20.0);
    assert!(labels(&a).contains(&("Cancel output notification", true)));
    a.run_menu(output_item(&a));
    assert!(a.tabs[0].output_watch.is_none());
    a.open_default_tab();
    a.terminal(pane).unwrap().lock().feed(b"new output");
    a.woken();
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Notify(_))));
    a.run(Action::Settings);
    a.open_tab_menu(a.active, 25.0, 20.0);
    assert!(labels(&a).contains(&("Notify on next output", false)));
}

#[test]
fn the_terminal_menu_offers_line_controls_only_for_serial_panes() {
    let mut a = app(1);
    a.open_terminal_menu(200.0, 150.0);
    let actions = ["Change the serial port speed", "Send a break on the serial line"];
    assert!(labels(&a).iter().all(|(label, _)| !actions.contains(label)));
    let mut profile = Profile::new("serial:COM4", "COM4", "", &[]);
    profile.serial = Some("COM4:9600".into());
    a.open_tab(profile);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.open_terminal_menu(200.0, 150.0);
    let items = labels(&a);
    assert!(actions.iter().all(|label| items.contains(&(*label, true))));
}

#[test]
fn a_menu_grows_to_fit_its_longest_row_but_never_past_the_window() {
    let mut a = crate::support::ready(Config::default());
    a.set_viewport(1184, 792, 1.0);
    a.chrome = a.tab_chrome();
    a.open_menu(vec![item("A label that needs more than the usual width", Action::CopySecret, true)], 100.0, 40.0);
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    a.frame(&mut g, false);
    let geo = a.menu_geometry().unwrap();
    assert_eq!(geo.frame.w, 44.0 * 8.0 + 36.0 + 10.0 + 1.0);
    assert!(geo.frame.right() <= 1184.0);
    a.menu.as_mut().unwrap().entries = vec![item("Copy", Action::CopySecret, true)];
    a.frame(&mut g, false);
    assert_eq!(a.menu_geometry().unwrap().frame.w, 260.0);
    a.menu.as_mut().unwrap().entries = vec![Entry::Item { label: Cow::Owned("x".repeat(400)), action: Action::Copy, enabled: false }];
    a.frame(&mut g, false);
    assert_eq!(a.menu_geometry().unwrap().frame.w, 440.0);
    a.set_viewport(300, 200, 1.0);
    a.frame(&mut g, false);
    assert_eq!(a.menu_geometry().unwrap().frame.w, 300.0);
}

#[test]
fn a_disabled_row_dims_its_shortcut_like_its_label() {
    let mut a = crate::support::ready(Config::default());
    a.set_system_animations(false);
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    let mut colors = |enabled: bool| {
        a.menu = Some(Menu { entries: vec![Entry::Item { label: "Row".into(), action: Action::NewTab, enabled }], at: (40.0, 40.0), selected: None, width: 0.0, scroll: 0.0, profile: None, snippet: None, workspace: None, process_request: None, link: None, secret: None, command: None, opened_at: a.clock() });
        a.frame(&mut g, false);
        let dim = a.theme.text_dim;
        [dim.0, a.theme.disabled().0].map(|color| g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && i.color == color && i.rect[0] >= 40.0 && i.rect[1] >= 40.0 && i.rect[1] < 76.0).count())
    };
    assert!(colors(true)[0] > 0);
    let [bright, dimmed] = colors(false);
    assert_eq!(bright, 0);
    assert!(dimmed > 3);
}

#[test]
fn the_menu_key_goes_to_the_program_that_asked_for_it_and_shift_f10_always_does() {
    let mut a = crate::support::ready(Config::default());
    let mut gfx = aster_gfx::text::Gfx::new(crate::support::Mono, 1024);
    a.on_event(Event::Focus(true));
    a.frame(&mut gfx, false);
    a.take_effects();
    let pane = a.focused_pane().unwrap();
    let written = |a: &mut App| a.take_effects().into_iter().any(|e| matches!(e, Effect::Write { .. }));
    crate::support::press(&mut a, Key::F(10), Mods { shift: true, ..Mods::NONE });
    assert!(written(&mut a) && a.menu.is_none());
    crate::support::press(&mut a, Key::Apps, Mods::NONE);
    assert!(!written(&mut a) && a.menu.is_some());
    a.close_menu();
    a.terminal(pane).unwrap().lock().feed(b"\x1b[>8u");
    crate::support::press(&mut a, Key::Apps, Mods::NONE);
    assert!(written(&mut a) && a.menu.is_none());
}

fn low_menu() -> App {
    let mut a = app(1);
    a.set_viewport(720, 260, 1.0);
    a.chrome = a.tab_chrome();
    a.open_tab_menu(0, 20.0, 20.0);
    a
}

#[test]
fn a_menu_higher_than_the_window_keeps_readable_rows_and_scrolls_to_the_selected_one() {
    let mut a = low_menu();
    let readable = |a: &App| {
        let geo = a.menu_geometry().unwrap();
        assert!(geo.frame.y >= 0.0 && geo.frame.bottom() <= 260.0);
        assert!(geo.rows.iter().all(|(_, r)| r.h >= 20.0 && r.y >= geo.frame.y && r.bottom() <= geo.frame.bottom()));
        assert!(geo.rows.windows(2).all(|pair| pair[1].1.y >= pair[0].1.bottom()));
        geo.rows.iter().map(|(i, _)| *i).collect::<Vec<_>>()
    };
    let menu = a.menu.as_ref().unwrap();
    let rows: Vec<_> = (0..menu.entries.len()).filter(|i| menu.action(*i).is_some()).collect();
    assert!(!readable(&a).contains(rows.last().unwrap()));
    for expected in rows.iter().chain(&rows[..1]) {
        key(&mut a, Key::Down);
        assert_eq!(a.menu.as_ref().unwrap().selected, Some(*expected));
        assert!(readable(&a).contains(expected), "{expected}");
    }
    key(&mut a, Key::End);
    assert!(readable(&a).contains(rows.last().unwrap()));
    key(&mut a, Key::Home);
    assert!(readable(&a).contains(&rows[0]));
}

#[test]
fn the_wheel_and_the_arrow_strips_scroll_a_high_menu_and_outside_it_the_wheel_closes_it() {
    let mut a = low_menu();
    let wheel = |a: &mut App, dy| a.on_event(Event::Wheel { dx: 0.0, dy });
    let geo = a.menu_geometry().unwrap();
    a.on_event(Event::MouseMove { x: geo.frame.x + 40.0, y: geo.frame.y + 100.0 });
    wheel(&mut a, -1.0);
    assert_eq!(a.menu_geometry().unwrap().first, 3.min(geo.last_first));
    wheel(&mut a, -100.0);
    let end = a.menu_geometry().unwrap();
    assert_eq!(end.first, end.last_first);
    assert_eq!(end.rows.last().unwrap().0, a.menu.as_ref().unwrap().entries.len() - 1);
    wheel(&mut a, 100.0);
    assert_eq!(a.menu_geometry().unwrap().first, 0);
    let [_, down] = geo.more.unwrap();
    a.on_event(Event::MouseDown { x: down.x + 5.0, y: down.y + 5.0, button: MouseButton::Left, clicks: 1 });
    assert!(a.menu_open() && a.menu_geometry().unwrap().first > 0);
    a.on_event(Event::MouseMove { x: 700.0, y: 5.0 });
    wheel(&mut a, -1.0);
    assert!(!a.menu_open());
}
