use super::*;
use crate::config::Config;

#[test]
fn sources_identify_only_builtins_and_control_visibility_independently() {
    for (id, source) in [
        ("local:cmd", BuiltinSource::Shells),
        ("local:wsl:Debian", BuiltinSource::Wsl),
        ("local:vs2022:community", BuiltinSource::VsDevPrompt),
        ("serial:COM2", BuiltinSource::SerialPorts),
        ("container:engine:abcdef123456", BuiltinSource::Containers),
        ("ssh:server", BuiltinSource::SshConfig),
        ("file-config:server", BuiltinSource::SshProfilesFile),
        ("file:shell", BuiltinSource::ProfileFiles),
        ("extension:tool", BuiltinSource::Extensions),
    ] {
        let mut p = Profile::new(id, id, "", &[]);
        assert_eq!(BuiltinSource::of(&p), Some(source));
        assert!(!Config::default().profile_hidden(&p));
        let config = Config::parse(&format!("[builtin-profiles]\n{} = false", source.id())).unwrap();
        assert!(config.profile_hidden(&p));
        p.builtin = false;
        assert_eq!(BuiltinSource::of(&p), None);
        assert!(!config.profile_hidden(&p));
    }
}

#[test]
fn legacy_picker_setting_migrates_exactly_five_sources() {
    let old = "version = 1\n[picker]\nshow-builtin-profiles = false";
    let config = Config::parse(old).unwrap();
    let b = &config.builtin_profiles;
    assert!(!b.shells && !b.wsl && !b.vs_dev_prompt && !b.profile_files && !b.extensions);
    assert!(b.show && b.serial_ports && b.ssh_config && b.ssh_profiles_file);
    assert!(!config.to_text().contains("show-builtin-profiles"));
    assert_eq!(Config::parse(&config.to_text()).unwrap(), config);
    assert!(Config::parse(&format!("{old}\n[builtin-profiles]\nwsl = true")).unwrap().builtin_profiles.wsl);
    assert_eq!(Config { layers: None, ..Config::parse("[picker]\nshow-builtin-profiles = true").unwrap() }, Config::default());
}

#[test]
fn legacy_visibility_respects_platform_and_included_overrides_after_save() {
    let file = crate::config::IncludedFile::parse("base.toml", "[picker]\nshow-builtin-profiles = false").unwrap();
    let main = "version = 1\ninclude = ['base.toml']\n[picker]\nshow-builtin-profiles = true";
    let config = Config::parse_with(main, vec![file.clone()]).unwrap();
    assert!(config.builtin_profiles.shells && config.builtin_profiles.wsl);
    assert_eq!(Config::parse_with(&config.to_text(), vec![file]).unwrap().builtin_profiles, config.builtin_profiles);
    let layered = format!("[picker]\nshow-builtin-profiles = false\n[{}.picker]\nshow-builtin-profiles = true", crate::config_layers::SYSTEM);
    assert!(Config::parse(&layered).unwrap().builtin_profiles.shells);
    assert!(Config::parse("[picker]\nshow-builtin-profiles = 'invalid'").is_err());
}
