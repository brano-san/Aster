use super::*;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

const XRESOURCES: &str = "*.foreground: #c0c0c0\n*.background: #101010\n*.cursorColor: #ffffff\n*.color0: #000000\n*.color1: #aa0000\n*.color2: #00aa00\n*.color3: #aaaa00\n*.color4: #0000aa\n*.color5: #aa00aa\n*.color6: #00aaaa\n*.color7: #aaaaaa\n*.color8: #555555\n*.color9: #ff5555\n*.color10: #55ff55\n*.color11: #ffff55\n*.color12: #5555ff\n*.color13: #ff55ff\n*.color14: #55ffff\n*.color15: #ffffff\n";

fn app() -> App {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.take_effects();
    a
}

#[test]
fn xresources_and_exported_files_are_recognized() {
    let schemes = parse_scheme_file("night.Xresources", XRESOURCES).unwrap();
    assert_eq!(schemes.len(), 1);
    assert_eq!(schemes[0].name, "night");
    assert_eq!(schemes[0].colors.len(), 16);
    assert!(schemes[0].palette().is_some());
    let exported = export_text(&schemes);
    let back = parse_scheme_file("all.toml", &exported).unwrap();
    assert_eq!(back, schemes);
    assert!(parse_scheme_file("notes.txt", "hello").is_err());
    let broken = "[[color-schemes]]\nname = \"X\"\nforeground = \"nope\"\nbackground = \"#000000\"\ncolors = []\n";
    assert!(parse_scheme_file("bad.toml", broken).unwrap_err().contains('X'));
}

#[test]
fn names_get_a_number_when_taken() {
    let taken = ["Night", "Night 2"];
    assert_eq!(unique_name("Night", |n| taken.contains(&n)), "Night 3");
    assert_eq!(unique_name("Day", |n| taken.contains(&n)), "Day");
}

#[test]
fn importing_several_files_adds_schemes_saves_and_reports() {
    let mut a = app();
    a.import_scheme_files(vec![
        ("night.Xresources".into(), Ok(XRESOURCES.into())),
        ("night.Xresources".into(), Ok(XRESOURCES.into())),
        ("readme.txt".into(), Ok("hi".into())),
        ("gone.toml".into(), Err("not found".into())),
    ]);
    let names: Vec<_> = a.config.color_schemes.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["night", "night 2"]);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
    let toast = a.tab_toast.as_ref().unwrap().text.clone();
    assert!(toast.starts_with("Imported 2 color schemes; skipped: "), "{toast}");
    assert!(toast.contains("readme:") && toast.contains("gone: not found"), "{toast}");
}

#[test]
fn import_and_export_actions_reach_the_handler() {
    let mut a = app();
    a.run(Action::ImportColorSchemes);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ReadSchemeFiles { paths } if paths.is_empty())));
    a.run(Action::ExportColorSchemes);
    assert!(a.take_effects().is_empty());
    a.import_scheme_files(vec![("night.Xresources".into(), Ok(XRESOURCES.into()))]);
    a.take_effects();
    a.run(Action::ExportColorSchemes);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::OpenText { name, text } if name == "color-schemes.toml" && text.contains("night"))));
}
