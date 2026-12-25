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
    let r = a.config_notice_geometry().unwrap().buttons[BUTTONS.iter().position(|b| *b == button).unwrap()];
    a.on_event(Event::MouseDown { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0, button: MouseButton::Left, clicks: 1 });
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
