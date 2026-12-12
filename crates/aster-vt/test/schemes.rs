
use super::*;

#[test]
fn repeated_resources_borrow_the_definition() {
    let source = format!("#define shade {}\n*a: shade\n*b: shade\n", "a".repeat(8192));
    let values = resource_values(&source);
    assert_eq!(values["a"].as_ptr(), values["b"].as_ptr());
    assert_eq!(values["a"].len(), 8192);
}
