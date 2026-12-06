use super::*;
use aster_vt::{CommandTiming, CompletedCommand};

#[test]
fn append_repairs_partial_tail_and_compacts_a_full_journal() {
    let dir = std::env::temp_dir().join(format!("aster-history-test-{}-{}", std::process::id(), SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store { path: dir.join("history.jsonl"), stamp: None, reported_bad: 0 };
    let entry = Entry { command: CompletedCommand { text: "echo".into(), exit: Some(0), timing: CommandTiming::default() }, profile: "p".into(), host: None };
    let line = serde_json::to_string(&entry).unwrap() + "\n";
    std::fs::write(&store.path, format!("{line}invalid\n{line}{{")).unwrap();
    store.append(&entry).unwrap();
    assert_eq!(store.read().unwrap(), vec![entry.clone(); 3]);
    std::fs::write(&store.path, format!("invalid\n{}", line.repeat(CAP))).unwrap();
    store.append(&entry).unwrap();
    assert!(!std::fs::read_to_string(&store.path).unwrap().contains("invalid"));
    assert_eq!(store.read().unwrap().len(), CAP - PRUNE + 1);
    std::fs::remove_file(store.path.with_extension("jsonl.lock")).unwrap();
    std::fs::remove_file(store.path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
