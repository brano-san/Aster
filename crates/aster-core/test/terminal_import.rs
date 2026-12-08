use super::*;
use crate::config::Config;

#[test]
fn preview_applies_only_selected_values_and_keeps_profile_scheme_links_after_renaming() {
    let mut config = Config::default();
    config.color_schemes.push(default_scheme("Night"));
    let mut app = App::new(config, Vec::new(), true, None, Arc::new(|| {}));
    app.run(Action::ImportTerminalSettings);
    let kind = app.overlay.as_ref().unwrap().kind;
    let OverlayKind::TerminalImport(id) = kind else { panic!() };
    let mut preview = Preview::default();
    preview.add(Change::Font("First".into()), "");
    preview.add(Change::Font("Second".into()), "Profile");
    preview.add(Change::Scheme(default_scheme("Night")), "");
    preview.add(Change::Profile(Box::new(Profile { name: "Build".into(), command: "sh".into(), scheme: Some("Night".into()), ..Default::default() })), "");
    preview.add(Change::Opacity(0.7), "");
    app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
    app.choose(kind, "1".into());
    app.choose(kind, "4".into());
    let old_opacity = app.config.appearance.opacity;
    app.choose(kind, "apply".into());
    assert_eq!(app.config.terminal.font, "Second");
    assert_eq!(app.config.appearance.opacity, old_opacity);
    assert_eq!(app.config.color_schemes[1].name, "Night 2");
    assert_eq!(app.config.profiles[0].scheme.as_deref(), Some("Night 2"));
    assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::SaveConfig(_))).count(), 1);
}

#[test]
fn closing_the_picker_discards_late_import_results() {
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.run(Action::ImportTerminalSettings);
    let Some(OverlayKind::TerminalImport(id)) = app.overlay.take().map(|o| o.kind) else { panic!() };
    app.terminal_import_ready(id,Ok(Reply::Sources(vec!["settings.json".into()])));
    assert!(app.overlay.is_none());
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
}
