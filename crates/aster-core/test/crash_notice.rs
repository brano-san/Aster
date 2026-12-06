use super::*;
use crate::config::Config;
use std::sync::Arc;

#[test]
fn recovery_precedes_report_actions_and_dismiss_releases_the_notice() {
    let mut a = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    a.crash_notice(Some("crash-1.txt".into()), true);
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::CrashRecovery);
    a.choose(OverlayKind::CrashRecovery, "no".into());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::CrashSafeMode(false))));
    a.choose_crash_action("copy");
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::CopyCrashReport(p) if p == std::path::Path::new("crash-1.txt"))));
    a.choose_crash_action("dismiss");
    assert!(a.crash.report.is_none());
}

#[test]
fn closing_the_recovery_prompt_keeps_extensions_enabled() {
    let mut a = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    a.crash_notice(None, true);
    a.close_overlay();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::CrashSafeMode(false))));
}
