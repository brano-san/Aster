use super::*;
use super::super::tests::TempDir;

#[test]
fn failed_revision_read_never_publishes_delete() {
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    for name in ["Old", "Shared"] { store.write(name, "base", true, "desk").unwrap(); }
    let changes = b"D\0aster-sync/Old.toml\0A\0aster-sync/New.toml\0M\0aster-sync/Shared.toml\0";
    let result = apply(&store, &dir.0.join("failed"), changes, Some("base"), "tip", |rev, file| {
        if rev == "tip" && file.ends_with("Shared.toml") { return Err(Issue::Git("show")); }
        Ok(rev.into())
    });
    assert!(matches!(result, Err(Issue::Git("show"))));
    assert_eq!(store.read("Old").unwrap().as_deref(), Some("base"));
    assert_eq!(store.read("Shared").unwrap().as_deref(), Some("base"));
    assert!(store.read("New").unwrap().is_none());
    apply(&store, &dir.0.join("retry"), changes, Some("base"), "tip", |rev, file| {
        assert!(!(file.ends_with("Old.toml") && rev == "tip" || file.ends_with("New.toml") && rev == "base"));
        Ok(rev.into())
    }).unwrap();
    assert!(store.read("Old").unwrap().is_none());
    for name in ["New", "Shared"] { assert_eq!(store.read(name).unwrap().as_deref(), Some("tip")); }
}

#[test]
fn independent_history_only_adds_and_unknown_status_aborts() {
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    apply(&store, &dir.0.join("stage"), b"aster-sync/One.toml\0", None, "tip", |rev, _| Ok(rev.into())).unwrap();
    assert!(apply(&store, &dir.0.join("bad"), b"T\0aster-sync/One.toml\0", Some("base"), "tip", |_, _| unreachable!()).is_err());
    assert_eq!(store.read("One").unwrap().as_deref(), Some("tip"));
}
