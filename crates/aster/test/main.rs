use super::*;

#[test]
fn placement_round_trips_and_rejects_garbage() {
    let p = Placement { x: -8, y: 20, width: 1200, height: 700, maximized: true };
    assert_eq!(parse_placement(&format_placement(&p)), Some(p));
    assert_eq!(parse_placement("1 2 3"), None);
    assert_eq!(parse_placement(""), None);
}

#[test]
fn hidden_start_requires_both_the_request_and_a_configured_activation_mode() {
    let mut config = Config::default();
    assert!(!starts_hidden(&config, &cli::Command::Hidden));
    config.appearance.tray = true;
    assert!(starts_hidden(&config, &cli::Command::Hidden));
    assert!(!starts_hidden(&config, &cli::Command::Window));
    config.appearance.tray = false;
    config.appearance.dock = aster_core::config::Dock::Top;
    assert!(starts_hidden(&config, &cli::Command::Hidden));
}

#[test]
fn portable_mode_requires_a_data_directory_beside_the_executable() {
    let root = std::env::temp_dir().join(format!("aster-portable-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let exe = root.join("aster");
    let data = root.join("data");
    let fallback = || Some(root.join("system"));
    assert_eq!(choose_config_dir(Some(&exe), fallback), fallback());
    std::fs::write(&data, []).unwrap();
    assert_eq!(choose_config_dir(Some(&exe), fallback), fallback());
    std::fs::remove_file(&data).unwrap();
    std::fs::create_dir(&data).unwrap();
    assert_eq!(choose_config_dir(Some(&exe), || None), Some(data.clone()));
    assert_eq!(choose_config_dir(None, fallback), fallback());
    std::fs::remove_dir(data).unwrap();
    std::fs::remove_dir(root).unwrap();
}

pub(super) fn say(_: &str) {
    panic!("Unexpected console output from the GUI")
}

#[test]
fn launch_queries_are_optional_and_fall_back_to_deferred_messages() {
    let request = cli::Request { cwd: Some("work".into()), command: cli::Command::Profile { name: "Build".into() } };
    let send = |text: &str| cli::Request::decode(text).as_ref() == Some(&request);
    assert!(forward_request(&request, false, |_| panic!(), send, say));
    assert!(forward_request(&request, true, |_| Err(std::io::Error::other("configuration is locked")), send, say));
    assert!(!forward_request(&request, true, |_| Err(std::io::ErrorKind::NotFound.into()), |_| false, say));
    let mut printed = String::new();
    assert!(forward_request(&request, true, |text| {
        assert!(matches!(serde_json::from_str(text), Ok(cli::Query::Control(cli_control::Control::Launch { .. }))));
        Ok("2:17".into())
    }, |_| panic!(), |id| printed.push_str(id)));
    assert_eq!(printed, "2:17");
}

#[test]
fn geometry_is_optional_and_locked_settings_defer_the_decision() {
    let saved = Some(Placement { x: 5, y: 7, width: 900, height: 600, maximized: true });
    assert_eq!(startup_placement(saved, true, false), (saved, None));
    assert_eq!(startup_placement(saved, false, false), (None, None));
    assert_eq!(startup_placement(saved, true, true), (None, saved));
    assert_eq!(startup_placement(Some(Placement::default()), true, false), (None, None));
}
