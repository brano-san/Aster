use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn fish_paths_are_quoted_for_the_init_command() {
    assert_eq!(fish_quote("/tmp/aster-shell-x/marks.fish"), "'/tmp/aster-shell-x/marks.fish'");
    assert_eq!(fish_quote("/tmp/it's"), r"'/tmp/it\'s'");
    assert_eq!(fish_quote(r"/tmp/a\b"), r"'/tmp/a\\b'");
}

#[test]
fn interactive_fish_shells_source_the_marks_after_their_config() {
    for args in [&[][..], &["-l"], &["-i"], &["--login"], &["-il"], &["--interactive"]] {
        let mut expected = strings(args);
        expected.extend(strings(&["--init-command", "source '/tmp/m.fish'"]));
        assert_eq!(interactive_fish_args(&strings(args), "/tmp/m.fish"), Some(expected));
    }
}

#[test]
fn fish_running_a_command_or_script_is_left_alone() {
    assert_eq!(interactive_fish_args(&strings(&["-c", "echo hi"]), "/tmp/m.fish"), None);
    assert_eq!(interactive_fish_args(&strings(&["script.fish"]), "/tmp/m.fish"), None);
}

#[test]
fn powershell_without_a_command_gets_the_marks() {
    let args = interactive_powershell_args(&strings(&["-NoLogo"])).unwrap();
    assert_eq!(&args[..3], ["-NoLogo", "-NoExit", "-EncodedCommand"]);
    assert_eq!(interactive_powershell_args(&strings(&["-Command", "dir"])), None);
}

#[test]
fn interactive_startup_plan_matches_both_adapters() {
    for args in [&[][..], &["-i"], &["-i", "-i"]] {
        assert_eq!(startup_plan(&strings(args), || panic!()), Some(StartupPlan::Interactive));
    }
    for flag in ["-l", "-il", "-li", "--login"] {
        let args = strings(&["-i", flag]);
        assert_eq!(startup_plan(&args, || false), Some(StartupPlan::Login));
        assert_eq!(startup_plan(&args, || true), None);
    }
    assert_eq!(startup_plan(&strings(&["-c", "one"]), || panic!()), None);
    assert_eq!(startup_file_args("a b".into()), ["--rcfile", "a b", "-i"]);
}
