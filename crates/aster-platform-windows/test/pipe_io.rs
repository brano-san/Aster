use super::*;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY, E_FAIL};

#[test]
fn pipe_errors_keep_os_codes() {
    for code in [ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY, ERROR_ACCESS_DENIED] {
        let error = io::Error::from(windows::core::Error::from_hresult(code.to_hresult()));
        assert_eq!(error.raw_os_error(), Some(code.0 as i32));
    }
    let error = io::Error::from(windows::core::Error::from_hresult(E_FAIL));
    assert_eq!(error.raw_os_error(), Some(E_FAIL.0));
}
