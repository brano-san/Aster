use super::*;
use crate::{config::Config, profile::Profile};
use std::sync::Arc;

#[test]
fn folder_rules_match_components_and_host_and_variable_globs_use_their_own_case() {
    let rules = [
        Rule { folder: Some(r"D:\Prod".into()), ..Rule::default() },
        Rule { folder: Some("/work/**/src".into()), ..Rule::default() },
        Rule { host: Some("*.prod.*".into()), ..Rule::default() },
        Rule { user_var: Some("stage=Rel?ase".into()), ..Rule::default() },
    ].map(|r| Rule { color: Some("#448899".into()), ..r });
    let matchers = compile(&rules);
    let vars = BTreeMap::from([("stage".into(), "Release".into())]);
    assert!(matchers[0].matches(Some("d:/prod/service"), None, &vars));
    assert!(!matchers[0].matches(Some("D:/production"), None, &vars));
    for dir in ["/work/src", "/work/a/b/src/sub"] { assert!(matchers[1].matches(Some(dir), None, &vars)); }
    assert!(!matchers[1].matches(Some("/WORK/src"), None, &vars));
    assert!(matchers[2].matches(None, Some("A.PROD.B"), &vars));
    assert!(matchers[3].matches(None, None, &vars));
    assert!(!matchers[3].matches(None, None, &BTreeMap::from([("stage".into(),"release".into())])));
}

#[test]
fn rule_priority_and_header_follow_changes_to_host_folder_and_variables() {
    let mut profile = Profile::new("local:a", "A", "a", &[]);
    profile.color = Some("#112233".into());
    profile.scheme = Some("Aster Dark".into());
    let mut config = Config::default();
    config.terminal.header_user_vars.push("stage".into());
    config.tab_rules = vec![
        Rule { host: Some("build".into()), color: Some("#ff0000".into()), ..Default::default() },
        Rule { user_var: Some("stage=prod".into()), scheme: Some("Aster Light".into()), ..Default::default() },
        Rule { folder: Some("/src".into()), color: Some("#0000ff".into()), ..Default::default() },
    ];
    let mut app = App::new(config.clone(), vec![profile], true, None, Arc::new(|| {}));
    app.set_local_hostname(Some("here".into()));
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    let term = app.terminal(id).unwrap().clone();
    term.lock().feed(b"\x1b]7;file://here/src/x\x07");
    app.woken();
    assert_eq!(app.panes[&id].tab_rule.index, Some(2));
    term.lock().feed(b"\x1b]1337;SetUserVar=stage=cHJvZA==\x07");
    app.woken();
    assert_eq!(app.panes[&id].tab_rule.index, Some(1));
    assert_eq!(app.panes[&id].tab_rule.header, "stage=prod");
    assert_eq!(app.pane_palette(id).background, aster_vt::Palette::LIGHT.background);
    term.lock().feed(b"\x1b]7;file://build/src/x\x07");
    app.woken();
    let color = |s| aster_vt::schemes::parse_hex(s).map(crate::theme::color);
    assert_eq!(app.tab_color(0), color("#ff0000"));
    config.tab_rules_override_profile = false;
    app.set_config(config);
    assert_eq!(app.tab_color(0), color("#112233"));
    assert_eq!(app.cli_panes()[0].user_vars()["stage"], "prod");
    app.ssh_event(id, aster_proto::ssh::SshEvent::ConnectedHost("elsewhere".into()));
    assert_eq!(app.panes[&id].tab_rule.index, Some(1));
    assert_eq!(app.pane_palette(id).background, aster_vt::Palette::DARK.background);
    app.panes.get_mut(&id).unwrap().profile.scheme = None;
    assert_eq!(app.pane_palette(id).background, aster_vt::Palette::LIGHT.background);
}

#[test]
fn malformed_rules_are_ignored_and_diagnosed() {
    let rule = Rule { color: Some("red".into()), folder: Some("dir".into()), ..Default::default() };
    assert!(rule.error().is_some());
    let rule = Rule { color: Some("#112233".into()), host: Some("*".into()), ..rule };
    assert!(rule.error().is_some());
    assert!(compile(&[rule]).is_empty());
}
