use super::*;

#[test]
fn assignments_quote_literals_for_each_supported_shell() {
    assert_eq!(Shell::Posix.literal("APP", "it's $ok").as_deref(), Some("export APP='it'\\''s $ok'"));
    assert_eq!(Shell::Fish.literal("APP", "a\\b'c").as_deref(), Some("set -gx APP 'a\\\\b\\'c'"));
    assert_eq!(Shell::PowerShell.literal("APP", "it's $ok").as_deref(), Some("$env:APP = 'it''s $ok'"));
    assert_eq!(Shell::Cmd.literal("APP", "a & b").as_deref(), Some("set \"APP=a & b\""));
    assert!(Shell::Cmd.literal("APP", "%PATH%").is_none());
    assert!(Shell::Posix.literal("A;cmd", "").is_none());
    assert!(Shell::Posix.literal("VAR", "one\ntwo").is_none());
}

#[test]
fn protected_assignments_read_data_outside_the_command_history() {
    assert_eq!(Shell::Posix.read("TOKEN", "mark"), " printf '%s' 'mark'; IFS= read -r TOKEN && export TOKEN");
    assert_eq!(Shell::Fish.read("TOKEN", "mark"), " read --silent --prompt-str 'mark' TOKEN; and set -gx TOKEN \"$TOKEN\"");
    assert!(Shell::PowerShell.read("TOKEN","mark").contains("Read-Host 'mark' -AsSecureString"));
    assert_eq!(Shell::Cmd.read("TOKEN","mark"), "set /p \"TOKEN=mark\"");
}

#[test]
fn configuration_validates_all_three_value_sources() {
    let set: Set = toml::from_str("name='Build'\n[vars]\nSTAGE='test'\nTOKEN={vault='label'}\nOTHER={command='read-value'}").unwrap();
    assert!(set.valid());
    assert!(toml::from_str::<Set>("name='Bad'\n[vars]\nVAR={vault='a',command='b'}").is_err());
}
