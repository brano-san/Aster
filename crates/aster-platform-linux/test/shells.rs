use super::*;

#[test]
fn disabled_integration_preserves_each_shells_arguments_and_environment() {
    for shell in ["bash", "zsh", "fish", "pwsh", "powershell"] {
        let req = SpawnRequest {
            command: format!("/usr/bin/{shell}"), args: vec!["-l".into()],
            local_environment: Some(Box::new(aster_core::environment::LocalEnvironment { disable_shell_integration: true, ..Default::default() })),
            ..Default::default()
        };
        let mut args = req.args.clone();
        let mut env = vec![CString::new("ZDOTDIR=/existing").unwrap()];
        assert!(startup(&req, &mut args, &mut env).is_none());
        assert_eq!(args, req.args);
        assert_eq!(env, [CString::new("ZDOTDIR=/existing").unwrap()]);
    }
}
