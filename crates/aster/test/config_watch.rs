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

#[test]
fn rejected_include_list_is_not_stat_polled() {
    let source = format!("include = [{}]", (0..1024).map(|id| format!("'item-{id}',")).collect::<String>());
    let main = Path::new("root/main.toml");
    let mut paths = crate::config_file::watched_includes(main, &source);
    let bytes = paths.iter().map(|p| p.capacity() + size_of::<PathBuf>()).sum::<usize>();
    paths.push(main.into());
    let calls = std::cell::Cell::new(0);
    let stat = |file: &Path| { if file != main { calls.set(calls.get()+1); } None };
    let mut watch = Watch::new(paths, stat);
    for _ in 0..2 { assert!(!watch.changed(stat)); }
    eprintln!("MEASURE watch paths={} included_stats={} path_bytes={bytes}", watch.paths.len(), calls.get());
    assert_eq!((watch.paths.len(),calls.get()), (1,0));
    let valid = crate::config_file::watched_includes(main,"include = ['missing','missing']");
    assert_eq!(valid, [Path::new("root").join("missing")]);
}
