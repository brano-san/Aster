use super::*;

#[test]
fn run_value_quotes_the_executable_with_optional_hidden_flag() {
    let exe = Path::new(r"C:\Portable Apps\Aster\aster.exe");
    let text = |args| run_value(exe, args).into_string().unwrap();
    assert_eq!(text(&[]), r#""C:\Portable Apps\Aster\aster.exe""#);
    assert_eq!(text(&["--hidden"]), r#""C:\Portable Apps\Aster\aster.exe" --hidden"#);
}
