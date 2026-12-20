use super::*;
use crate::config::Config;

#[test]
fn editor_requires_a_unique_name_and_six_digit_hex_colors() {
    let mut editor = SchemeEditor::new(None, "   ".into(), Palette::DARK);
    assert_eq!(editor.validate(|_| false), Err(SchemeIssue::MissingName));
    editor.fields[0] = "Aster Dark".into();
    assert_eq!(editor.validate(|name| name == "Aster Dark"), Err(SchemeIssue::DuplicateName));
    editor.fields[0] = "Custom palette".into();
    for invalid in ["#abc", "#01234g", "#0€00", "112233"] {
        editor.fields[2] = invalid.into();
        assert_eq!(editor.validate(|_| false), Err(SchemeIssue::Color(2)));
        assert_eq!(editor.preview().background, Palette::DARK.background);
    }
}

#[test]
fn editing_scheme_keeps_automatic_selection_ink() {
    let scheme = CustomScheme {
        name: "Original".into(), foreground: "#123456".into(), background: "#ABCDEF".into(),
        colors: vec!["#112233".into(); 16], ..Default::default()
    };
    let mut editor = SchemeEditor::new(Some(scheme.name.clone()), scheme.name.clone(), scheme.palette().unwrap());
    editor.load_optional(&scheme);
    assert_eq!(editor.validate(|_| false).unwrap(), scheme);
    editor.fields[0] = "Renamed".into();
    editor.fields[1] = "#987654".into();
    editor.fields[11] = "#554433".into();
    assert_eq!(editor.preview().cursor, editor.preview().foreground);
    assert_eq!(editor.preview().selection_text, None);
    assert_eq!(editor.validate(|_| false).unwrap().palette(), Some(editor.preview()));
    editor.fields[6] = editor.fields[1].clone();
    let explicit = editor.validate(|_| false).unwrap();
    assert_eq!(explicit.selection_text.as_deref(), Some("#987654"));
    let mut reopened = SchemeEditor::new(None, "Explicit".into(), explicit.palette().unwrap());
    reopened.load_optional(&explicit);
    assert!(!reopened.automatic(6));
    reopened.fields[6] = "#12".into();
    assert_eq!(reopened.validate(|_| false), Err(SchemeIssue::Color(6)));
    reopened.fields[6].clear();
    assert_eq!(reopened.preview().selection_text, None);
    assert_eq!(reopened.validate(|_| false).unwrap().palette(), Some(reopened.preview()));
}

#[test]
fn saved_colors_roundtrip_and_match_the_live_preview() {
    let mut editor = SchemeEditor::new(None, "  Custom palette  ".into(), Palette::DARK);
    editor.fields[2] = "#112233".into();
    editor.fields[4] = "#abcdef".into();
    editor.fields[5] = "#123456".into();
    editor.fields[6] = "#234567".into();
    editor.fields[22] = "#fedcba".into();
    let custom = editor.validate(|_| false).unwrap();
    assert_eq!(custom.name, "Custom palette");
    assert_eq!(custom.colors.len(), 16);
    assert_eq!(custom.colors[15], "#FEDCBA");
    let config = Config { color_schemes: vec![custom], ..Config::default() };
    let text = config.to_text();
    assert!(text.contains("[[color-schemes]]"));
    assert!(text.contains("cursor-text = \"#ABCDEF\""));
    assert_eq!(Config::parse(&text).unwrap().color_schemes[0].palette(), Some(editor.preview()));
}
