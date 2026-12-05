use super::*;
use std::time::UNIX_EPOCH;

#[test]
fn each_file_tracks_changes_disappearance_and_recreation_independently() {
    let newer = Some(UNIX_EPOCH + Duration::from_secs(10));
    let older = Some(UNIX_EPOCH);
    let mut watch = Watch::new(vec!["main".into(), "include".into()], |p| if p == Path::new("main") { newer } else { older });
    for (include, changed) in [(older, false), (Some(UNIX_EPOCH + Duration::from_secs(1)), true), (None, true), (None, false), (older, true)] {
        assert_eq!(watch.changed(|p| if p == Path::new("main") { newer } else { include }), changed);
    }
}
