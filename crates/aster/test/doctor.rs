use super::*;
use std::path::PathBuf;

#[test]
fn home_folders_are_replaced_with_a_tilde() {
    let home = PathBuf::from(if cfg!(windows) { r"C:\Users\someone" } else { "/home/someone" });
    let text = if cfg!(windows) { r"C:\Users\someone\AppData\Roaming\Aster\config.toml and c:\users\SOMEONE\x" } else { "/home/someone/.config/aster/config.toml and /home/someone" };
    let expected = if cfg!(windows) { r"~\AppData\Roaming\Aster\config.toml and ~\x" } else { "~/.config/aster/config.toml and ~" };
    assert_eq!(redact(text, Some(&home)), expected);
    let other = if cfg!(windows) { r"C:\Users\someone2\x" } else { "/home/someone2/x" };
    assert_eq!(redact(other, Some(&home)), other);
    assert_eq!(redact("plain", None), "plain");
}

#[test]
fn the_report_groups_checks_by_section_and_redacts_details() {
    let home = PathBuf::from("/home/me");
    let checks = vec![
        check("config", "file", Status::Ok, "/home/me/.config/aster/config.toml"),
        check("config", "schema version", Status::Warn, "2"),
        check("fonts", "terminal font", Status::Fail, "broken\nline"),
    ];
    let report = format(&checks, Some(&home));
    assert!(report.starts_with(&format!("Aster {} diagnostics\n", env!("CARGO_PKG_VERSION"))));
    assert!(report.contains("\n[config]\nok    file: ~/.config/aster/config.toml\nwarn  schema version: 2\n"));
    assert!(report.contains("\n[fonts]\nfail  terminal font: broken line\n"));
    assert_eq!(exit_code(&checks), 1);
    assert_eq!(exit_code(&checks[..2]), 0);
}

#[test]
fn config_checks_report_parse_errors_and_versions() {
    let dir = std::env::temp_dir().join(format!("aster-doctor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "version = 1\n[terminal\nfont-size = 3").unwrap();
    let (checks, _) = config_checks(Some(&path), Some(std::fs::read_to_string(&path)));
    assert_eq!(checks[0].status, Status::Fail);
    assert!(checks[0].detail.contains("config.toml"));
    let (checks, config) = config_checks(Some(&path), Some(Ok("version = 1\n[terminal]\nfont-size = 20\n".into())));
    assert_eq!(checks.iter().map(|c| c.status).collect::<Vec<_>>(), [Status::Ok, Status::Ok]);
    assert_eq!(config.terminal.font_size, 20.0);
    let (checks, _) = config_checks(Some(&path), Some(Ok("[terminal]\n".into())));
    assert!(checks[1].detail.starts_with("not written"));
    let (checks, config) = config_checks(Some(&path), Some(Ok("version = 99\n".into())));
    assert_eq!(checks[1].status, Status::Warn);
    assert!(config.read_only());
    let (checks, _) = config_checks(Some(&path), None);
    assert!(checks[0].detail.contains("not created yet"));
    let (checks, _) = config_checks(None, None);
    assert_eq!(checks[0].status, Status::Fail);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_renderer_check_reads_the_last_run_from_the_log() {
    assert_eq!(renderer_check(None).status, Status::Ok);
    let gpu = "x INFO renderer_new{warp=false}: d3d: renderer ready warp=false\n";
    assert!(renderer_check(Some(gpu)).detail.contains("used the GPU"));
    let ignored = renderer_check(Some("rendering{requested_software=true}: renderer ready software=false"));
    assert_eq!(ignored.status, Status::Warn);
    assert!(ignored.detail.contains("driver ignored it"));
    let explicit = renderer_check(Some("rendering{requested_software=true}: renderer ready warp=true"));
    assert_eq!(explicit.status, Status::Ok);
    assert!(explicit.detail.contains("by request"));
    let software = "old renderer ready warp=false\nnew renderer ready warp=true\n";
    assert_eq!(renderer_check(Some(software)).status, Status::Warn);
    assert_eq!(renderer_check(Some("renderer ready software=true")).status, Status::Warn);
}

#[test]
fn shells_report_their_integration() {
    let profiles = vec![
        Profile::new("local:bash", "Bash", "/bin/bash", &["-l"]),
        Profile::new("local:cmd", "CMD", r"C:\Windows\System32\cmd.exe", &[]),
        Profile::new("local:nu", "Nu", "nu", &[]),
        Profile::new("local:pwsh", "PowerShell", "pwsh", &["-NoExit", &"A".repeat(80)]),
    ];
    let checks = shell_checks(&profiles, &Config::default());
    assert_eq!(checks[0].detail, "/bin/bash -l · shell integration marks");
    assert!(checks[1].detail.ends_with("folder reported through PROMPT"));
    assert!(checks[2].detail.ends_with("no shell integration"));
    assert_eq!(checks[3].detail, "pwsh -NoExit … · shell integration marks");
    assert_eq!(shell_checks(&[], &Config::default())[0].status, Status::Warn);
}

#[test]
fn fonts_and_extensions_are_counted() {
    let mut config = Config::default();
    config.terminal.font = "Iosevka".into();
    assert_eq!(font_check(&config, &["iosevka".into()]).status, Status::Ok);
    assert_eq!(font_check(&config, &["Other".into()]).status, Status::Warn);
    config.terminal.font = "monospace".into();
    assert_eq!(font_check(&config, &[]).status, Status::Ok);
    let dir = std::env::temp_dir().join(format!("aster-doctor-ext-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("one")).unwrap();
    std::fs::create_dir_all(dir.join("two")).unwrap();
    std::fs::write(dir.join("file.txt"), "x").unwrap();
    assert_eq!(extension_check(Some(&dir), &["one".into()]).detail, "2 installed, 1 disabled");
    assert_eq!(extension_check(None, &[]).detail, "0 installed, 0 disabled");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logging_checks_reject_invalid_profile_templates() {
    let source = "[logging]\nmode='plain-text'\n[[profiles]]\nname='serial'\n[profiles.logging]\nfile-name='{bad}.log'\n";
    let (checks, _) = config_checks(Some(std::path::Path::new("config.toml")), Some(Ok(source.into())));
    assert!(checks.iter().any(|c| c.status == Status::Warn && c.detail.contains("template")));
}

#[test]
fn local_image_support_matches_the_probed_backend() {
    assert!(console_images(Some("system")).detail.contains("filters Sixel and APC"));
    assert!(console_images(Some("bundled")).detail.contains("passes Sixel and APC"));
    assert_eq!(console_images(None).status, Status::Warn);
}

#[test]
fn empty_home_after_trimming_never_matches() {
    assert_eq!(find_path_prefix("/", ""), None);
    assert_eq!(redact("a/b", Some(Path::new("//"))), "a/b");
}
