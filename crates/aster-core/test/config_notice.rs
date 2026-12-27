use super::*;
use crate::config::Config;
use crate::input::{Event, MouseButton};
use crate::profile::Profile;
use crate::support::Mono;
use aster_gfx::text::Gfx;

fn app() -> (App, Gfx<Mono>) {
    let mut a = crate::support::with_tabs(Profile::new("local:a", "A", "a.exe", &[]), 1);
    let mut gfx = Gfx::new(Mono, 1024);
    a.frame(&mut gfx, true);
    (a, gfx)
}

fn press(a: &mut App, button: Button) {
    let r = a.config_notice_geometry().unwrap().buttons[a.shown_config_notice().unwrap().buttons().iter().position(|b| *b == button).unwrap()];
    a.on_event(Event::MouseDown { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0, button: MouseButton::Left, clicks: 1 });
}

#[test]
fn closing_reopens_a_dismissed_save_error_before_tearing_down_the_shell() {
    let (mut a, mut gfx) = app();
    let pane = a.focused_pane().unwrap();
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.frame(&mut gfx, true);
    press(&mut a, Button::Dismiss);
    a.take_effects();
    a.on_event(Event::CloseRequested);
    a.frame(&mut gfx, true);
    assert_eq!(a.focused_pane(), Some(pane));
    assert_eq!(a.config_notice_focus(), Some(0));
    assert!(a.shown_config_notice().unwrap().text().contains("before closing"));
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Close | Effect::Kill { .. })));
    press(&mut a, Button::Retry);
    a.set_config_status(ConfigStatus::Saving);
    a.on_event(Event::CloseRequested);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Close)));
    a.set_config_status(ConfigStatus::Valid);
    a.on_event(Event::CloseRequested);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::Close)));
}

#[test]
fn closing_the_last_tab_or_quitting_does_not_drop_unsaved_settings() {
    let (mut a, _) = app();
    a.config.terminal.close_window_with_last_tab = true;
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.run(Action::Quit);
    a.close_tab(0);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Quit | Effect::Close)));
    assert!(a.shown_config_notice().is_some());
}

#[test]
fn an_unreadable_config_leads_to_its_page_and_stays_quiet_after_that() {
    let (mut a, mut gfx) = app();
    let status = ConfigStatus::Unreadable("Line 6, column 13: no value".into());
    a.set_config_status(status.clone());
    a.frame(&mut gfx, true);
    assert!(a.shown_config_notice().unwrap().text().starts_with("Line 6, column 13: no value\n"));
    press(&mut a, Button::Open);
    assert_eq!(PAGES[a.settings.as_ref().unwrap().page], CONFIG_FILE);
    a.set_config_status(status);
    a.run(Action::SettingsTab(0));
    a.frame(&mut gfx, true);
    assert!(a.shown_config_notice().is_none());
}

#[test]
fn the_notice_returns_for_a_new_failure_and_leaves_when_the_file_is_fine() {
    let (mut a, mut gfx) = app();
    a.set_config_status(ConfigStatus::Unreadable("broken".into()));
    a.frame(&mut gfx, true);
    press(&mut a, Button::Dismiss);
    assert!(a.shown_config_notice().is_none() && a.settings.is_none());
    a.set_config_status(ConfigStatus::Saving);
    assert!(a.shown_config_notice().is_none());
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    assert_eq!(a.shown_config_notice().unwrap().title(), "Settings were not saved");
    a.run(Action::SettingsTab(1));
    a.frame(&mut gfx, true);
    assert!(a.config_notice_geometry().is_some(), "the settings page is where the lost change was made");
    a.set_config_status(ConfigStatus::Valid);
    assert!(a.shown_config_notice().is_none());
}

#[test]
fn opening_the_config_page_from_the_keyboard_acknowledges_the_notice() {
    let (mut a, mut gfx) = app();
    a.set_config(Config::default());
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.run(Action::SettingsTab(PAGES.len() - 1));
    a.frame(&mut gfx, true);
    a.run(Action::SettingsTab(0));
    a.frame(&mut gfx, true);
    assert!(a.shown_config_notice().is_none());
}

#[test]
fn an_unsaved_change_is_retried_or_given_up_from_the_notice() {
    let (mut a, mut gfx) = app();
    for button in [Button::Retry, Button::Discard] {
        a.set_config_status(ConfigStatus::Unsaved("denied".into()));
        a.frame(&mut gfx, true);
        a.take_effects();
        press(&mut a, button);
        let effects = a.take_effects();
        assert_eq!(effects.iter().any(|e| matches!(e, Effect::RetrySettings)), button == Button::Retry);
        assert_eq!(effects.iter().any(|e| matches!(e, Effect::DiscardSettings)), button == Button::Discard);
        assert!(a.shown_config_notice().is_none());
        a.set_config_status(ConfigStatus::Saving);
        a.set_config_status(ConfigStatus::Unsaved("denied".into()));
        assert!(a.shown_config_notice().is_some(), "the same failure is reported again after an answer");
    }
}

#[test]
fn notice_buttons_stay_inside_a_narrow_window() {
    let (mut a, mut gfx) = app();
    for width in [320, 480, 1200] {
        a.set_viewport(width, 700, 1.0);
        a.set_config_status(ConfigStatus::Unsaved("denied".into()));
        a.frame(&mut gfx, true);
        let geo = a.config_notice_geometry().unwrap();
        assert_eq!(geo.buttons.len(), 4);
        for (i, r) in geo.buttons.iter().enumerate() {
            assert!(r.x >= geo.frame.x && r.right() <= geo.frame.right() && r.y >= geo.text.bottom() && r.bottom() <= geo.frame.bottom(), "{width}: {r:?}");
            assert!(geo.buttons[..i].iter().all(|other| other.right() <= r.x || other.bottom() <= r.y), "{width}: {r:?}");
        }
    }
}

#[test]
fn the_notice_is_operated_from_the_keyboard_and_keeps_keys_from_the_shell() {
    use crate::support::{press as key, typed};
    let (mut a, mut gfx) = app();
    a.on_event(Event::Focus(true));
    assert!(!a.applicable(&Action::ConfigNotice));
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.frame(&mut gfx, true);
    a.run(Action::ConfigNotice);
    assert!(!a.terminal_has_focus());
    a.take_effects();
    typed(&mut a, "x");
    key(&mut a, Key::Tab, Mods::NONE);
    key(&mut a, Key::Enter, Mods::NONE);
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::DiscardSettings)) && !effects.iter().any(|e| matches!(e, Effect::Write { .. })));
    assert!(a.terminal_has_focus());
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.run(Action::ConfigNotice);
    key(&mut a, Key::Escape, Mods::NONE);
    assert!(a.shown_config_notice().is_none() && a.terminal_has_focus());
}

#[test]
fn a_dismissed_notice_returns_when_another_change_is_refused() {
    let (mut a, mut gfx) = app();
    for (status, returns) in [(ConfigStatus::Unsaved("denied".into()), true), (ConfigStatus::Unreadable("broken".into()), false)] {
        a.set_config_status(status.clone());
        a.frame(&mut gfx, true);
        press(&mut a, Button::Dismiss);
        a.set_config_status(status.clone());
        assert!(a.shown_config_notice().is_none(), "the same state read again stays quiet");
        a.set_config_status(ConfigStatus::Saving);
        a.set_config_status(status);
        assert_eq!(a.shown_config_notice().is_some(), returns);
    }
}

#[test]
fn a_missing_file_does_not_claim_that_settings_are_lost() {
    let (mut a, mut gfx) = app();
    a.set_config_status(ConfigStatus::Missing);
    a.frame(&mut gfx, true);
    let notice = a.shown_config_notice().unwrap();
    assert_eq!((notice.title(), notice.text().as_str()), (t("The config file is missing"), t(MISSING)));
    a.set_config_status(ConfigStatus::Valid);
    assert!(a.shown_config_notice().is_none());
}

#[test]
fn a_two_step_shortcut_finishes_while_the_notice_has_the_focus() {
    let (mut a, mut gfx) = app();
    a.set_config(Config::parse("[hotkeys]\nsettings = ['Ctrl+F12 A']\n").unwrap());
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    a.frame(&mut gfx, true);
    a.run(Action::ConfigNotice);
    crate::support::press(&mut a, Key::F(12), Mods { ctrl: true, ..Mods::NONE });
    crate::support::press(&mut a, Key::Char('A'), Mods::NONE);
    assert!(a.settings_open() && !a.keymap.is_pending());
}
