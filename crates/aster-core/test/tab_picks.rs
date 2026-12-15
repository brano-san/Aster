use crate::app::{App, Wake};
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
use crate::overlay::OverlayKind;
use crate::profile::Profile;
use std::sync::{mpsc, Arc};
use std::time::Duration;

fn app_with_wake(titles: &[&str], wake: Wake) -> App {
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, wake);
    for title in titles {
        a.open_default_tab();
        a.tabs[a.active].title = Some((*title).into());
    }
    a
}

fn app(titles: &[&str]) -> App {
    app_with_wake(titles, Arc::new(|| {}))
}

fn tab_value(a: &App, index: usize) -> String {
    format!("tab:{}", a.tabs[index].key)
}

fn press(a: &mut App, key: Key) {
    a.on_event(Event::Key { key, mods: Mods::NONE, pressed: true });
}

#[test]
fn open_tab_picks_exclude_the_active_tab_and_follow_mru_then_strip_order() {
    let mut a = app(&["One", "Two", "Three", "Four", "Five"]);
    for at in [4, 1] {
        a.mru.remove(a.tabs[at].key);
    }
    a.activate(0);
    let picks = a.command_picks();
    let titles: Vec<_> = picks.iter().filter(|p| p.value.starts_with("tab:")).map(|p| p.label.as_str()).collect();
    assert_eq!(titles, ["Four", "Three", "Two", "Five"]);
}

#[test]
fn choosing_an_open_tab_activates_it_and_updates_mru() {
    let mut a = app(&["One", "Two", "Three"]);
    let one = tab_value(&a, 0);
    let pane = a.tabs[0].focus;
    let mut title = a.tabs[0].title.take().unwrap();
    title.push_str(" deployment");
    a.tabs[0].title = Some(title);
    a.run(Action::CommandSelector);
    let overlay = a.overlay.as_mut().unwrap();
    overlay.set_query("One deployment");
    assert_eq!(overlay.selected_value().as_deref(), Some(one.as_str()));
    press(&mut a, Key::Enter);
    assert_eq!((a.active, a.focused_pane()), (0, Some(pane)));
    assert!(a.overlay.is_none());
    a.activate(1);
    let picks = a.command_picks();
    assert_eq!(picks.iter().find(|p| p.value.starts_with("tab:")).map(|p| p.value.as_str()), Some(one.as_str()));
}

#[test]
fn tab_search_uses_the_profile_and_the_focused_panes_directory() {
    let mut a = app(&["Deployment"]);
    a.run(Action::SplitRight);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().profile.name = "Runner".into();
    a.terminal(pane).unwrap().lock().set_cwd(Some("/src/release-build".into()));
    a.open_default_tab();
    let value = tab_value(&a, 0);
    let picks = a.command_picks();
    let pick = picks.iter().find(|p| p.value == value).unwrap();
    assert_eq!(pick.hint, "Runner · /src/release-build");
    a.open_overlay(OverlayKind::Commands);
    for query in ["Runner", "release-build"] {
        let overlay = a.overlay.as_mut().unwrap();
        overlay.set_query(query);
        assert_eq!(overlay.selected_value().as_deref(), Some(value.as_str()));
    }
}

#[test]
fn an_unreported_local_directory_is_probed_off_the_ui_thread_and_becomes_searchable() {
    let (wake, woken) = mpsc::channel();
    let mut a = app(&["Deployment", "Active"]);
    a.set_pane_pid(a.tabs[0].focus, 42);
    let ui = std::thread::current().id();
    a.set_folder_queue(Arc::new(move |work| {
        let wake = wake.clone();
        std::thread::spawn(move || {
            work.run(|pid| {
                assert_eq!(pid, 42);
                assert_ne!(std::thread::current().id(), ui);
                Some("/src/live-build".into())
            });
            wake.send(()).unwrap();
        });
    }));
    let value = tab_value(&a, 0);
    a.run(Action::CommandSelector);
    a.overlay.as_mut().unwrap().set_query("live-build");
    woken.recv_timeout(Duration::from_secs(2)).unwrap();
    a.woken();
    let overlay = a.overlay.as_ref().unwrap();
    assert_eq!(overlay.query_text(), "live-build");
    assert_eq!(overlay.selected_value().as_deref(), Some(value.as_str()));
}

#[test]
fn closed_tab_picks_are_newest_first_and_restore_only_the_selected_entry() {
    let mut a = app(&["Keep", "Oldest", "Middle", "Newest"]);
    a.activate(2);
    a.run(Action::SplitRight);
    a.focused_terminal().unwrap().lock().set_cwd(Some("/src/middle".into()));
    for _ in 0..3 {
        a.activate(1);
        a.run(Action::CloseTab);
    }
    a.run(Action::CommandSelector);
    let overlay = a.overlay.as_mut().unwrap();
    let picks: Vec<_> = overlay.items.iter().filter(|p| p.value.starts_with("closed-tab:"))
        .map(|p| (p.label.as_str(), p.value.as_str())).collect();
    assert_eq!(picks, [("Newest", "closed-tab:0"), ("Middle", "closed-tab:1"), ("Oldest", "closed-tab:2")]);
    overlay.set_query("Middle");
    assert_eq!(overlay.selected_value().as_deref(), Some("closed-tab:1"));
    press(&mut a, Key::Enter);
    assert_eq!(a.tab_title(a.active), "Middle");
    assert_eq!(a.tabs[a.active].root.panes().len(), 2);
    assert_eq!(a.focused_terminal().unwrap().lock().cwd(), Some("/src/middle"));
    let remaining: Vec<_> = a.closed_tabs.iter().map(|state| state.title.as_deref()).collect();
    assert_eq!(remaining, [Some("Oldest"), Some("Newest")]);
}

#[test]
fn closed_tab_pick_uses_the_focused_profiles_name_and_directory_without_a_saved_title() {
    let mut a = app(&["Keep", "Split"]);
    a.tabs[a.active].title = None;
    a.run(Action::SplitRight);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().source_profile.name = "Runner".into();
    a.terminal(pane).unwrap().lock().set_cwd(Some("/src/focused".into()));
    a.run(Action::CloseTab);
    let picks = a.command_picks();
    let pick = picks.iter().find(|p| p.value == "closed-tab:0").unwrap();
    assert_eq!(pick.label, "Runner");
    assert_eq!(pick.hint, "Reopen closed tab · /src/focused");
}

#[test]
fn reopen_tab_still_restores_the_newest_and_out_of_range_picks_do_nothing() {
    let mut a = app(&["Keep", "Older", "Newest"]);
    a.activate(1);
    a.run(Action::CloseTab);
    a.run(Action::CloseTab);
    a.choose(OverlayKind::Commands, format!("closed-tab:{}", usize::MAX));
    assert_eq!((a.tabs.len(), a.closed_tabs.len()), (1, 2));
    a.run(Action::ReopenTab);
    assert_eq!(a.tab_title(a.active), "Newest");
    assert_eq!(a.closed_tabs.len(), 1);
    assert_eq!(a.closed_tabs[0].title.as_deref(), Some("Older"));
}

#[test]
fn tab_switcher_lists_only_open_and_closed_tabs_and_shares_search_enter_and_escape() {
    let mut a = app(&["Live compilation", "Focused", "Closed deployment"]);
    a.set_config(Config::parse("[snippets.Example]\ntext = 'hello'").unwrap());
    a.terminal(a.tabs[0].focus).unwrap().lock().set_cwd(Some("/src/kernel-source".into()));
    a.run(Action::CloseTab);
    let live = tab_value(&a, 0);
    a.run(Action::CommandSelector);
    let overlay = a.overlay.as_mut().unwrap();
    overlay.set_query("Switch to a tab");
    assert_eq!(overlay.selected_value().as_deref(), Some("tab-switcher"));
    press(&mut a, Key::Enter);
    let overlay = a.overlay.as_mut().unwrap();
    let values: Vec<_> = overlay.items.iter().map(|p| p.value.as_str()).collect();
    assert_eq!(values, [live.as_str(), "closed-tab:0"]);
    overlay.set_query("kernel-source");
    assert_eq!(overlay.selected_value().as_deref(), Some(live.as_str()));
    press(&mut a, Key::Escape);
    assert!(a.overlay.is_none());
    assert_eq!(a.tab_title(a.active), "Focused");
    a.run(Action::from_id("tab-switcher").unwrap());
    a.overlay.as_mut().unwrap().set_query("Closed deployment");
    press(&mut a, Key::Enter);
    assert!(a.overlay.is_none());
    assert_eq!(a.tab_title(a.active), "Closed deployment");
}

#[test]
fn tab_switcher_is_bindable_without_a_default_and_opens_with_no_matching_tabs() {
    let mut a = app(&["Only tab"]);
    let action = Action::from_id("tab-switcher").unwrap();
    assert!(a.keymap.bindings_of(&action).next().is_none());
    let hotkeys = crate::settings::SETTINGS.len();
    assert!(Action::all().enumerate().any(|(index, candidate)| {
        candidate == action && crate::settings::shortcut(hotkeys + index) == Some(action.clone())
    }));
    let mut config = a.config().clone();
    config.hotkeys.insert(action.id(), vec!["F8".into()]);
    a.set_config(config);
    press(&mut a, Key::F(8));
    let overlay = a.overlay.as_ref().unwrap();
    assert!(overlay.items.is_empty() && overlay.shown.is_empty());
    assert_eq!(overlay.selected_value(), None);
}

#[test]
fn present_parts_are_joined_without_empty_gaps() {
    assert_eq!(super::join_present(&["", "a", "", "b"], " · "), "a · b");
    assert_eq!(super::join_present(&["", ""], " "), "");
    assert_eq!(super::tab_source_label("title", "", "/home/dir"), "title /home/dir");
}

#[test]
fn simultaneous_folder_replies_refresh_the_palette_once_and_keep_the_selection() {
    let mut a = app(&["Node"; 51]);
    for i in 0..50 { a.set_pane_pid(a.tabs[i].focus, 100 + i as u32); }
    let (tx, rx) = mpsc::channel();
    a.set_folder_queue(Arc::new(move |work| tx.send(work).unwrap()));
    a.run(Action::CommandSelector);
    let expected = tab_value(&a, 25);
    let overlay = a.overlay.as_mut().unwrap();
    overlay.set_query("Node");
    let row = overlay.shown.iter().position(|(i, _)| overlay.items[*i].value == expected).unwrap();
    overlay.select(row);
    for work in rx.try_iter() { work.run(|pid| Some(format!("/node-{pid}"))); }
    super::REFILTERS.set(0);
    a.poll_folders();
    assert_eq!(super::REFILTERS.get(), 1);
    a.poll_folders();
    assert_eq!(super::REFILTERS.get(), 1);
    let overlay = a.overlay.as_ref().unwrap();
    assert_eq!(overlay.selected_value(), Some(expected));
    assert_eq!(overlay.items.iter().filter(|pick| pick.hint.contains("/node-")).count(), 50);
}
