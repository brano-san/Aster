use super::*;
use crate::{config::Config, profile::Profile};

#[test]
fn only_current_file_results_can_be_inserted_or_opened() {
    let p = Profile::new("local:sh", "Shell", "bash", &[]);
    let mut a = App::new(Config::default(), vec![p.clone()], true, None, Arc::new(|| {}));
    a.open_tab(p);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    for view in [false, true] {
        a.open_file_finder();
        let worker = a.take_effects().into_iter().find_map(|e| if let Effect::FindFile(w) = e { Some(w) } else { None }).unwrap();
        let first = worker.queries.recv().unwrap().0;
        a.overlay.as_mut().unwrap().insert("test");
        let second = worker.queries.recv().unwrap().0;
        let reply = |generation| Update { id: worker.id, generation, cwd: PathBuf::from("folder"), done: true, error: None,
            hits: vec![Hit { relative: "my test.txt".into(), detail: String::new() }] };
        a.file_search_update(reply(first));
        assert!(a.overlay.as_ref().unwrap().items.is_empty());
        a.file_search_update(reply(second));
        a.choose_file_hit(pane, "0", view);
        assert_eq!(worker.generation.load(Ordering::Acquire), u64::MAX);
        assert!(a.take_effects().iter().any(|effect| match effect {
            Effect::ViewFile { path, .. } => view && path == &PathBuf::from("folder").join("my test.txt"),
            Effect::Write { bytes, .. } => !view && bytes == b"'my test.txt'",
            _ => false,
        }));
    }
}
