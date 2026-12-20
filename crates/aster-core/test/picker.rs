use super::*;
use crate::config::Config;
use crate::overlay::OverlayKind;
use std::sync::Arc;

fn profiles() -> Vec<Profile> {
    let mut pwsh = Profile::new("local:pwsh", "PowerShell", "pwsh.exe", &[]);
    pwsh.icon = Some("powershell".into());
    let mut host = Profile::new("ssh:db", "SSH: db", "ssh", &["db"]);
    host.ssh = Some("db".into());
    let mut port = Profile::new("serial:COM3", "Serial: COM3", "", &[]);
    port.serial = Some("COM3:115200".into());
    vec![pwsh, host, port]
}

fn app(custom: Vec<Profile>) -> App {
    let config = Config { profiles: custom, ..Config::default() };
    let mut a = App::new(config, profiles(), true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a
}

fn groups(picks: &[Pick]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in picks {
        if out.last() != Some(&p.group) {
            out.push(p.group.clone());
        }
    }
    out
}

#[test]
fn profiles_are_grouped_with_badges_details_and_a_manage_entry() {
    let mut work = Profile { id: "custom:prod".into(), name: "Prod".into(), command: "ssh".into(), ssh: Some("prod".into()), group: Some("Work".into()), ..Profile::default() };
    work.color = Some("#112233".into());
    let mine = Profile { id: "custom:mine".into(), name: "Mine".into(), command: "bash".into(), ..Profile::default() };
    let a = app(vec![work, mine]);
    let picks = a.profile_picks();
    assert_eq!(groups(&picks), ["My profiles", "Work", "Built-in", "From ~/.ssh/config", "Serial ports", ""]);
    let prod = picks.iter().find(|p| p.label == "Prod").unwrap();
    assert_eq!((prod.badge.as_str(), prod.hint.as_str(), prod.tint), ("SSH", "prod", Some(0x112233)));
    let pwsh = picks.iter().find(|p| p.label == "PowerShell").unwrap();
    assert_eq!((pwsh.badge.as_str(), pwsh.hint.as_str()), ("PS", "pwsh.exe"));
    assert_eq!(picks.last().map(|p| p.value.as_str()), Some(MANAGE));
}

#[test]
fn hidden_profiles_leave_both_picker_sections_but_remain_addressable() {
    let config = Config::parse("hidden-profiles = ['local:pwsh']\n[[profiles]]\nid = 'work'\nname = 'Work'\nhidden = true").unwrap();
    let mut a = App::new(config, profiles(), true, None, Arc::new(|| {}));
    a.set_recent(vec!["work".into(), "local:pwsh".into()]);
    let picks = a.profile_picks();
    assert!(!picks.iter().any(|p| p.group == "Recent" || matches!(p.value.as_str(), "work" | "local:pwsh")));
    assert_eq!(a.find_profile("Work").unwrap().id, "work");
    assert!(a.find_profile("local:pwsh").is_some());
    assert!(!a.profile_actions().iter().any(|entry| matches!(entry.action.id().as_str(), "profile.work" | "profile.local:pwsh")));
}

#[test]
fn picker_preferences_hide_shells_and_recents_but_keep_discovered_connections() {
    let mut a = app(Vec::new());
    a.set_recent(vec!["ssh:db".into(), "local:pwsh".into()]);
    let mut config = a.config().clone();
    config.terminal.recent_profiles = 0;
    config.builtin_profiles.shells = false;
    a.set_config(config);
    let picks = a.profile_picks();
    assert!(!picks.iter().any(|p| p.value == "local:pwsh" || p.group == "Recent"));
    assert!(picks.iter().any(|p| p.value == "ssh:db"));
    assert!(picks.iter().any(|p| p.value == "serial:COM3"));
}

#[test]
fn badge_cache_follows_effective_profile_and_detected_changes() {
    let mut profile = Profile::new("local:group", "Group", "shell", &["-EncodedCommand", "hidden"]);
    profile.group = Some("Lab".into());
    let mut a = app(vec![profile]);
    let mut config = a.config.clone();
    config.groups.push(crate::profile::ProfileGroup { name: "Lab".into(), icon: Some("G".into()), ..Default::default() });
    a.set_config(config.clone());
    let index = a.profiles.len() - 1;
    assert_eq!(a.profile_badge(index), badge(&crate::profile::effective(&a.profiles[index], &config)));
    assert_eq!(a.profile_badge(index).0, "G");
    let rows = a.profile_rows();
    assert_eq!(rows.iter().find(|r| r.id == "local:group").unwrap().detail, "shell -EncodedCommand …");
    config.groups[0].icon = Some("Updated".into());
    a.set_config(config);
    assert_eq!(a.profile_badge(index).0, "Updated");
    a.set_detected_profiles(Vec::new());
    assert_eq!(a.profile_badge(0).0, "Updated");
}

#[test]
fn nested_groups_supply_the_section_title_badge_and_tint() {
    let config = Config::parse("[[groups]]\nid='team'\nname='Team'\nicon='cmd'\n[[groups]]\nid='qa'\nname='QA'\nparent='team'\ncolor='#123456'\n[[profiles]]\nid='qa-shell'\ngroup='QA'\ncommand='shell'").unwrap();
    let a = App::new(config, profiles(), true, None, Arc::new(|| {}));
    let pick = a.profile_picks().into_iter().find(|p| p.value == "qa-shell").unwrap();
    assert_eq!((pick.group.as_str(), pick.badge.as_str(), pick.tint), ("Team › QA", "C:", Some(0x123456)));
}

#[test]
fn chosen_profiles_become_recent_and_can_be_cleared() {
    let mut a = app(Vec::new());
    a.run(crate::keymap::Action::ProfileSelector);
    let o = a.overlay.as_mut().unwrap();
    o.insert("serial");
    let value = o.selected_value().unwrap();
    assert_eq!(value, "serial:COM3");
    a.overlay = None;
    a.note_recent("serial:COM3");
    a.note_recent("local:pwsh");
    a.note_recent("serial:COM3");
    assert_eq!(a.recent, ["serial:COM3", "local:pwsh"]);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::RecentProfiles(r) if r.len() == 2)));
    let picks = a.profile_picks();
    assert_eq!(picks[0].value, format!("{RECENT}serial:COM3"));
    assert_eq!(picks[2].value, CLEAR_RECENT);
    a.clear_recent();
    assert!(a.profile_picks().iter().all(|p| p.group != "Recent"));
}

#[test]
fn filtering_keeps_groups_together_and_matches_details() {
    let mut a = app(Vec::new());
    a.run(crate::keymap::Action::ProfileSelector);
    let o = a.overlay.as_mut().unwrap();
    assert_eq!(o.kind, OverlayKind::Profiles);
    o.insert("pwsh");
    assert_eq!(o.selected_value().as_deref(), Some("local:pwsh"), "the command matches too");
    o.set_query("");
    assert_eq!(o.header_before(0), Some("Built-in"));
    let shell_row = usize::from(o.items.iter().any(|p| p.value == SYSTEM_SHELL));
    assert_eq!(o.header_before(1 + shell_row), Some("From ~/.ssh/config"));
    assert_eq!(o.header_before(3 + shell_row), None, "the manage entry has no header");
}

#[test]
fn manage_profiles_opens_the_profiles_page_of_the_settings() {
    let mut a = app(Vec::new());
    a.run(crate::keymap::Action::ProfileSelector);
    let o = a.overlay.as_mut().unwrap();
    o.insert("manage");
    let value = o.selected_value().unwrap();
    assert_eq!(value, MANAGE);
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Enter, mods: crate::input::Mods::NONE, pressed: true });
    let page = a.settings.as_ref().expect("settings open");
    let row = page.shown[page.selected];
    assert!(page.profile_at(row).is_some() || page.is_new_profile(row));
}

#[test]
fn backspace_on_an_empty_query_puts_the_address_up_for_editing() {
    let mut a = app(Vec::new());
    a.run(crate::keymap::Action::ProfileSelector);
    let at = a.overlay.as_ref().unwrap().shown.iter().position(|(i, _)| a.overlay.as_ref().unwrap().items[*i].value == "ssh:db").unwrap();
    a.overlay.as_mut().unwrap().select(at);
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Backspace, mods: crate::input::Mods::NONE, pressed: true });
    assert_eq!(a.overlay.as_ref().unwrap().query_text(), "db");
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Backspace, mods: crate::input::Mods::NONE, pressed: true });
    assert_eq!(a.overlay.as_ref().unwrap().query_text(), "d");
}

#[test]
fn ctrl_enter_opens_the_chosen_profile_in_a_split() {
    let mut a = app(Vec::new());
    a.open_default_tab();
    a.run(crate::keymap::Action::ProfileSelector);
    a.overlay.as_mut().unwrap().insert("serial");
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Enter, mods: crate::input::Mods { ctrl: true, ..crate::input::Mods::NONE }, pressed: true });
    assert!(a.overlay.is_none());
    assert_eq!(a.tabs.len(), 1);
    let panes = a.tabs[0].root.panes();
    assert_eq!(panes.len(), 2);
    assert_eq!(a.panes[&a.tabs[0].focus].profile.id, "serial:COM3");
    assert_eq!(a.recent.first().map(String::as_str), Some("serial:COM3"));
}

#[test]
fn dynamic_actions_find_profiles_and_filter_sections_and_nested_groups() {
    let config = Config::parse("[[groups]]\nid='team'\nname='Team'\n[[groups]]\nid='qa'\nname='QA'\nparent='team'\n[[profiles]]\nid='qa-shell'\nname='QA shell'\ngroup='QA'\ncommand='shell'").unwrap();
    let mut a = App::new(config, profiles(), true, None, Arc::new(|| {}));
    for (id, expected) in [
        ("profile-selector.own", "qa-shell"),
        ("profile-selector.built-in", "local:pwsh"),
        ("profile-selector.ssh-config", "ssh:db"),
        ("profile-selector.serial-ports", "serial:COM3"),
        ("group-selector.team", "qa-shell"),
    ] {
        a.run(Action::from_id(id).unwrap());
        let values = a.overlay.as_ref().unwrap().items.iter().map(|p| p.value.as_str()).collect::<Vec<_>>();
        let expected = if id == "profile-selector.built-in" && a.system_shell().is_some() { vec![SYSTEM_SHELL, expected] } else { vec![expected] };
        assert_eq!(values, expected);
    }
    a.run(Action::CommandSelector);
    assert!(a.overlay.as_ref().unwrap().items.iter().any(|p| p.value == "profile.qa-shell" && p.label.contains("QA shell")));
    a.run(Action::from_id("profile.qa-shell").unwrap());
    assert_eq!(a.panes[&a.focused_pane().unwrap()].profile.id, "qa-shell");
    assert_eq!(a.recent, ["qa-shell"]);
    a.run(Action::Settings);
    let page = a.settings.as_mut().unwrap();
    page.show_page(crate::settings::PAGES.iter().position(|p| *p == crate::settings::SHORTCUTS).unwrap());
    assert!(page.shown.iter().any(|&i| page.shortcut(i) == Action::from_id("profile.qa-shell") && page.section(i) == crate::settings::PROFILES));
}

#[test]
fn accepting_quick_connect_opens_a_serial_tab_without_saving_a_profile() {
    let mut a = app(Vec::new());
    a.run(Action::ProfileSelector);
    let overlay = a.overlay.as_mut().unwrap();
    overlay.set_query("COM3@9600");
    assert_eq!(overlay.selected_value().as_deref(), Some("quick:serial:COM3:9600"));
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Enter, mods: crate::input::Mods::NONE, pressed: true });
    assert_eq!(a.panes[&a.focused_pane().unwrap()].profile.serial.as_deref(), Some("COM3:9600"));
    assert!(a.config.profiles.is_empty());
}

#[test]
fn page_keys_move_through_filtered_profiles_and_clamp_at_the_ends() {
    use crate::input::{Event, Key, Mods};
    let custom = (0..21).map(|i| Profile { id: format!("test-{i}"), name: format!("Test {i}"), ..Profile::default() }).collect();
    let mut a = app(custom);
    a.run(Action::SelectProfileSection(ProfileSection::Own));
    for (key, expected) in [(Key::PageUp, 0), (Key::PageDown, 10), (Key::PageDown, 20), (Key::PageDown, 20), (Key::PageUp, 10)] {
        a.on_event(Event::Key { key, mods: Mods::NONE, pressed: true });
        let picker = a.overlay.as_ref().unwrap();
        assert_eq!(picker.selected, expected);
        assert_eq!(picker.selected_value().as_deref(), Some(format!("test-{expected}").as_str()));
        assert!((picker.scroll..picker.scroll + crate::overlay::VISIBLE).contains(&picker.selected));
    }
}

#[test]
fn profile_types_filter_transport_and_default_label_tracks_only_the_configured_profile() {
    let custom = ["tcp://host:42", "telnet://host"].into_iter().map(|socket| Profile { id: socket.into(), socket: Some(socket.into()), ..Profile::default() }).collect();
    let mut a = app(custom);
    let default = a.default_profile().unwrap().id;
    let marked: Vec<_> = a.profile_picks().into_iter().filter(|p| p.default_profile).map(|p| p.value).collect();
    assert_eq!(marked, [default]);
    for (kind, expected) in [("ssh", "ssh:db"), ("tcp", "tcp://host:42"), ("telnet", "telnet://host"), ("serial", "serial:COM3"), ("local", "local:pwsh")] {
        a.run(Action::from_id(&format!("profile-selector.{kind}")).unwrap());
        let items = &a.overlay.as_ref().unwrap().items;
        assert!(items.iter().any(|p| p.value == expected));
        assert!(items.iter().all(|p| p.value == expected || (kind == "local" && p.value == SYSTEM_SHELL)));
    }
}

#[test]
fn shift_enter_requests_a_new_window_with_the_selected_profile() {
    use crate::input::{Event, Key, Mods};
    let mut a = app(Vec::new());
    a.run(Action::SelectProfileSection(ProfileSection::Ssh));
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { shift: true, ..Mods::NONE }, pressed: true });
    assert!(a.overlay.is_none());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::NewProfileWindow(profile) if profile.id == "ssh:db")));
}

#[test]
fn backspace_edits_the_selected_serial_profile_in_a_filtered_picker() {
    use crate::input::{Event, Key, Mods};
    let mut a = app(Vec::new());
    a.run(Action::SelectProfileSection(ProfileSection::SerialPorts));
    a.on_event(Event::Key { key: Key::Backspace, mods: Mods::NONE, pressed: true });
    let overlay = a.overlay.as_ref().unwrap();
    assert!(overlay.query_text().starts_with("serial:COM3:115200"));
    assert!(overlay.selected_value().unwrap().starts_with("quick:serial:COM3:115200"));
    assert!(overlay.items.iter().all(|p| p.value == "serial:COM3" || p.value.starts_with("quick:serial:")));
}

#[test]
fn profile_type_and_source_selectors_have_distinct_palette_titles() {
    let labels: std::collections::BTreeSet<_> = ProfileSection::ALL.into_iter().map(|section| Action::SelectProfileSection(section).label()).collect();
    assert_eq!(labels.len(), ProfileSection::ALL.len());
    assert_eq!(Action::SelectProfileSection(ProfileSection::Serial).source_label(), "Serial profiles");
}

#[test]
fn source_visibility_filters_recent_type_and_group_pickers() {
    let mut shells = profiles();
    shells[0].group = Some("Team".into());
    let mut config = Config::parse("[[groups]]\nid='team'\nname='Team'").unwrap();
    let mut a = App::new(config.clone(), shells, true, None, Arc::new(|| {}));
    a.set_recent(vec!["local:pwsh".into()]);
    for visible in [true, false] {
        config.builtin_profiles.shells = visible;
        a.set_config(config.clone());
        for filter in [ProfileFilter::All, ProfileFilter::SinglePane, ProfileFilter::Group("team"), ProfileFilter::Section(ProfileSection::Local), ProfileFilter::Section(ProfileSection::BuiltIn)] {
            let picks = a.filtered_profile_picks(filter);
            for id in ["local:pwsh", "recent:local:pwsh"] {
                assert_eq!(picks.iter().any(|p| p.value == id), visible);
            }
        }
    }
}

#[test]
fn palette_omits_commands_for_hidden_sources() {
    let mut a = app(vec![]);
    a.config.builtin_profiles.serial_ports = false;
    let actions = a.profile_actions();
    assert!(actions.iter().any(|p| p.action.id() == "profile.ssh:db"));
    assert!(!actions.iter().any(|p| p.action.id() == "profile.serial:COM3"));
}

#[test]
fn standard_and_custom_tab_menus_omit_hidden_sources() {
    let mut a = app(vec![]);
    a.set_recent(vec!["local:pwsh".into()]);
    a.config.builtin_profiles.shells = false;
    for menu in [vec![], vec!["local:pwsh".into(), "PowerShell".into(), "ssh:db".into()]] {
        a.config.picker.new_tab_menu = menu;
        let picks = a.filtered_profile_picks(ProfileFilter::TabMenu);
        assert!(picks.iter().any(|p| p.value == "ssh:db"));
        assert!(!picks.iter().any(|p| matches!(p.value.as_str(), "local:pwsh" | "recent:local:pwsh" | SYSTEM_SHELL)));
    }
}

#[test]
fn built_in_badges_are_borrowed_and_custom_icons_are_owned() {
    let mut p = Profile::new("local:x", "X", "x.exe", &[]);
    assert!(matches!(badge(&p), (std::borrow::Cow::Borrowed("$"), 0x3C7A3C)));
    p.icon = Some("powershell".into());
    assert!(matches!(badge(&p).0, std::borrow::Cow::Borrowed("PS")));
    p.icon = Some("★".into());
    p.color = Some("#102030".into());
    assert_eq!(badge(&p), (std::borrow::Cow::Owned("★".to_owned()), 0x102030));
}

#[test]
fn containers_refresh_in_place_only_when_the_source_is_enabled() {
    let mut a = app(Vec::new());
    a.run(Action::ProfileSelector);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::RefreshContainers)));
    a.overlay.as_mut().unwrap().insert("web");
    let mut detected = profiles();
    detected.push(Profile::new("container:engine:abcdef123456", "web", "runtime", &[]));
    a.set_detected_profiles(detected);
    let picker = a.overlay.as_ref().unwrap();
    assert_eq!(picker.query_text(), "web");
    assert_eq!(picker.selected_pick().unwrap().hint, "abcdef123456");
    assert_eq!(picker.selected_value().as_deref(), Some("container:engine:abcdef123456"));
    a.close_overlay();
    a.config.builtin_profiles.containers = false;
    a.run(Action::ProfileSelector);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::RefreshContainers)));
    assert!(a.overlay.as_ref().unwrap().items.iter().all(|p| !p.value.starts_with("container:")));
}

#[test]
fn literal_profile_ids_do_not_dispatch_picker_actions() {
    use crate::input::{Key, Mods};
    let row = |id: &str| Profile { id: id.into(), name: id.into(), command: "shell".into(), ..Profile::default() };
    for case in 0..4 {
        let mut a = app(vec![row("lab"), row("recent:lab"), row("manage:")]);
        a.open_default_tab();
        let pane = a.focused_pane().unwrap();
        a.set_recent(vec!["lab".into()]);
        let kind = if case == 3 { OverlayKind::PaneProfile(pane) } else { OverlayKind::Profiles };
        a.open_overlay(kind);
        let o = a.overlay.as_mut().unwrap();
        assert_eq!(o.items.iter().filter(|p| p.value == "recent:lab").count(), 2);
        let at = o.shown.iter().position(|(i, _)| o.items[*i].profile_id() == Some("recent:lab")).unwrap();
        o.select(at);
        a.refresh_profile_choices();
        assert_eq!(a.overlay.as_ref().unwrap().selected_pick().unwrap().profile_id(), Some("recent:lab"));
        crate::support::press(&mut a, Key::Enter, Mods { ctrl: case == 1, shift: case == 2, ..Mods::NONE });
        if case == 2 {
            assert!(a.take_effects().iter().any(|e| matches!(e, Effect::NewProfileWindow(p) if p.id == "recent:lab")));
        } else {
            assert_eq!(a.panes[&a.focused_pane().unwrap()].profile.id, "recent:lab");
        }
    }
    let mut a = app(vec![row("manage:")]);
    a.open_overlay(OverlayKind::Profiles);
    let o = a.overlay.as_mut().unwrap();
    o.set_query("manage:");
    o.select(o.shown.iter().position(|(i, _)| o.items[*i].profile_id() == Some("manage:")).unwrap());
    crate::support::press(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(a.panes[&a.focused_pane().unwrap()].profile.id, "manage:");
    let mut o = crate::overlay::Overlay::new(OverlayKind::Schemes, vec![Pick { value: "clear-recent:blue".into(), label: "Blue".into(), ..Default::default() }]);
    o.set_query("blue");
    assert_eq!(o.shown.len(), 1);
}
