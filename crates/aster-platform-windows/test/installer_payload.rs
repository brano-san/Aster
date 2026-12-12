use super::*;

#[test]
fn rollback_continues_after_one_restore_fails_and_keeps_the_backup() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("rollback-{}", nonce().unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let mut files = Vec::new();
    for name in ["first", "second"] {
        std::fs::write(dir.join(name), name).unwrap();
        let mut file = Replacement::prepare(&dir, name, &b"new"[..]).unwrap();
        file.publish().unwrap();
        files.push(file);
    }
    let collision = files[1].temporary.clone();
    std::fs::write(&collision, "other").unwrap();
    let backup = files[1].backup.clone();
    let failures = rollback(&mut files);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains(&backup.display().to_string()));
    drop(files);
    for (path, expected) in [(dir.join("first"), "first"), (dir.join("second"), "new"), (backup, "second"), (collision, "other")] {
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}
