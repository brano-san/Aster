use super::*;
use std::io::Write;

#[test]
fn parallel_target_reservations_and_cancelled_overwrites_preserve_files() {
    let dir = std::env::temp_dir().join(format!("aster-reserve-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let Destination::File(first, mut f) = Target::reserve(&dir, "a.txt", Collision::Ask).unwrap() else { panic!() };
    f.write_all(b"old").unwrap();
    drop(f);
    assert!(matches!(Target::reserve(&dir, "a.txt", Collision::Overwrite).unwrap(), Destination::Collision { replaceable: false, .. }));
    let Destination::File(other, f) = Target::reserve(&dir, "a.txt", Collision::KeepBoth).unwrap() else { panic!() };
    drop(f);
    assert_eq!(other.finish().unwrap(), dir.join("a (1).txt"));
    let path = first.finish().unwrap();
    assert!(matches!(Target::reserve(&dir, "a.txt", Collision::Ask).unwrap(), Destination::Collision { replaceable: true, .. }));
    for finish in [false, true] {
        let Destination::File(target, mut f) = Target::reserve(&dir, "a.txt", Collision::Overwrite).unwrap() else { panic!() };
        f.write_all(b"new").unwrap();
        drop(f);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        if finish { target.finish().unwrap(); }
    }
    assert_eq!(std::fs::read(path).unwrap(), b"new");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_components_are_rejected_before_creating_a_directory() {
    let dir = std::env::temp_dir().join(format!("aster-invalid-component-{}", std::process::id()));
    for name in ["..", ".", "a/b", "a\\b", "a\nb", "CON.dat", "a:b", "a."] {
        assert!(Target::reserve(&dir, name, Collision::Ask).is_err());
    }
    assert!(!dir.exists());
}
