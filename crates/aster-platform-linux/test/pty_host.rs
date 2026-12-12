use super::*;

#[test]
fn reaper_reports_launch_errors_to_the_caller() {
    let result = start_reaped(std::process::Command::new("/dev/null/aster"));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotADirectory);
}
