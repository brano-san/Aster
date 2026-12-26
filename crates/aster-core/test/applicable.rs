use super::*;
use crate::config::Config;
use crate::input::{Key, Mods};
use crate::panes::Side;
use crate::profile::Profile;
use std::sync::Arc;

fn app() -> App {
    crate::i18n::set_language("en");
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a
}

fn labels(a: &App) -> Vec<String> {
    a.command_picks().into_iter().map(|pick| pick.value).collect()
}

#[test]
fn an_action_called_inapplicable_changes_nothing() {
    let split: fn(&mut App) = |a| a.split_with(Side::Right, a.default_profile().unwrap());
    let states: [fn(&mut App); 5] = [|_| {}, split, |a| a.open_default_tab(), |a| a.run(Action::Settings), |a| a.run(Action::ClosePane)];
    let mut acted = Vec::new();
    for (state, prepare) in states.into_iter().enumerate() {
        for action in Action::all() {
            let mut a = app();
            prepare(&mut a);
            if a.applicable(&action) { continue; }
            a.take_effects();
            a.dirty = false;
            let before = format!("{:?}", (a.tabs.iter().map(|tab| (&tab.root, tab.focus, tab.zoomed)).collect::<Vec<_>>(), a.active, &a.recent));
            a.perform(action.clone());
            let after = format!("{:?}", (a.tabs.iter().map(|tab| (&tab.root, tab.focus, tab.zoomed)).collect::<Vec<_>>(), a.active, &a.recent));
            let told = a.tab_toast.is_some() && !matches!(action, Action::NextBookmark | Action::PreviousBookmark);
            let sent = a.take_effects().iter().any(|effect| match effect {
                crate::app::Effect::SessionLog(_, job) => job.is_some(),
                crate::app::Effect::RecentProfiles(recent) => !recent.is_empty(),
                _ => true,
            });
            if before != after || a.overlay.is_some() || told || sent { acted.push((state, action)); }
        }
    }
    assert!(acted.is_empty(), "{acted:?}");
}

#[test]
fn the_palette_offers_only_what_applies_here() {
    let mut a = app();
    let rows = labels(&a);
    for action in [Action::ReconnectTab, Action::DisconnectTab, Action::RestartSsh, Action::RestartSerial, Action::RestartTelnet, Action::OpenFiles, Action::FillPassword, Action::CombineTabs,
        Action::ExplodeTab, Action::EqualizeSplits, Action::PaneMaximize, Action::CycleLayout, Action::StackPanes, Action::UndoClose, Action::ReopenTab, Action::ClearRecentProfiles, Action::StopLogging] {
        assert!(!rows.contains(&action.id()), "{action:?}");
    }
    a.split_with(Side::Right, a.default_profile().unwrap());
    let rows = labels(&a);
    for action in [Action::ExplodeTab, Action::EqualizeSplits, Action::PaneMaximize, Action::CycleLayout, Action::StackPanes] {
        assert!(rows.contains(&action.id()), "{action:?}");
    }
}

#[test]
fn a_shortcut_that_cannot_work_says_so_and_stays_out_of_the_program() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    a.on_event(crate::input::Event::Key { key: Key::Enter, mods: Mods { ctrl: true, alt: true, ..Mods::NONE }, pressed: true });
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "“Maximize the active pane” is not available here");
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::Write { .. })));
    a.split_with(Side::Right, a.default_profile().unwrap());
    a.tab_toast = None;
    a.on_event(crate::input::Event::Key { key: Key::Enter, mods: Mods { ctrl: true, alt: true, ..Mods::NONE }, pressed: true });
    assert!(a.tab_toast.is_none() && a.tabs[a.active].zoomed.is_some());
}

#[test]
fn stepping_through_a_stack_is_offered_only_in_a_stack() {
    let mut a = app();
    let steps = [Action::StackNext, Action::StackPrevious];
    a.split_with(Side::Right, a.default_profile().unwrap());
    assert!(steps.iter().all(|action| !a.applicable(action)));
    a.run(Action::StackPanes);
    assert!(steps.iter().all(|action| a.applicable(action)));
}

#[test]
fn restarting_telnet_sessions_is_offered_only_with_a_telnet_session() {
    for (address, telnet) in [("tcp://host:42", false), ("telnet://host", true)] {
        let mut a = app();
        a.open_tab(Profile { socket: Some(address.into()), ..Profile::default() });
        assert_eq!(a.applicable(&Action::RestartTelnet), telnet, "{address}");
    }
}
