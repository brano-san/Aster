#![no_main]

use aster_core::session::SessionState;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Some(state) = SessionState::parse(text) {
        let _ = SessionState::parse(&state.to_text());
    }
});
