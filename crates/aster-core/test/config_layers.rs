use super::*;
use crate::settings;

#[test]
fn platform_tables_merge_nested_keys_replace_arrays_and_leave_the_other_os_alone() {
    let text = "[terminal]\nfont = 'base'\n[quick-select]\npatterns = ['base']\n[windows.terminal]\nfont-size = 19\n[windows.quick-select]\npatterns = ['win']\n[linux.terminal]\nfont = 'linux'";
    let mut windows: Table = toml::from_str(text).unwrap();
    let mut linux = windows.clone();
    apply(&mut windows, "windows").unwrap();
    apply(&mut linux, "linux").unwrap();
    assert_eq!(windows["terminal"]["font"].as_str(), Some("base"));
    assert_eq!(windows["terminal"]["font-size"].as_integer(), Some(19));
    assert_eq!(windows["quick-select"]["patterns"].as_array().unwrap().len(), 1);
    assert_eq!(windows["quick-select"]["patterns"][0].as_str(), Some("win"));
    assert_eq!(linux["terminal"]["font"].as_str(), Some("linux"));
    assert_eq!(linux["quick-select"]["patterns"][0].as_str(), Some("base"));
}

#[test]
fn settings_write_to_the_original_layer_and_preserve_inactive_values() {
    let other = if SYSTEM == "windows" { "linux" } else { "windows" };
    let text = format!("[terminal]\nfont='base'\n[{SYSTEM}.terminal]\nfont='override'\n[{other}.terminal]\nfont='other'");
    let original = Config::parse(&text).unwrap();
    assert_eq!(crate::value_source::setting_source(&original, "terminal.font"), crate::value_source::Source::PlatformLayer);
    let changed = settings::set(&original, "terminal.font", "new".into()).unwrap();
    let changed = settings::set(&changed, "terminal.font-size", 16.into()).unwrap();
    let saved: Table = toml::from_str(&changed.to_text()).unwrap();
    assert_eq!(saved["terminal"]["font"].as_str(), Some("base"));
    assert!(saved["terminal"].get("font-size").is_some());
    assert_eq!(saved[SYSTEM]["terminal"]["font"].as_str(), Some("new"));
    assert_eq!(saved[other]["terminal"]["font"].as_str(), Some("other"));
    assert_eq!(Config::parse(&changed.to_text()).unwrap().terminal.font, "new");
}
