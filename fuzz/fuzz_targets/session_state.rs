#![no_main]

use aster_core::session::SessionState;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Some(state) = SessionState::parse(text) {
        let restored = SessionState::parse(&state.to_text()).expect("serialized session must reparse");
        assert_eq!(restored.windows.len(), state.windows.len());
        assert_eq!(restored.recent, state.recent);
        assert_eq!(restored.recent_folders, state.recent_folders);
    }
});
