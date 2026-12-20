use super::*;

#[test]
fn target_requires_its_original_revision() {
    let target = Target { id: "work", revision: 3 };
    assert_eq!(target.resolve(&3), Some(&"work"));
    assert_eq!(target.resolve(&4), None);
}
