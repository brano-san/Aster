use super::*;

#[test]
fn bounded_macro_match_checks_the_start_and_end_of_the_window() {
    let regex = regex::bytes::Regex::new("Ax+Z").unwrap();
    for size in [65536, 65537] {
        let (_, mut observe) = output_wait(regex.clone());
        let data = format!("{}A{}Zmore", "x".repeat(20001), "x".repeat(size - 2));
        let found = data.as_bytes().chunks(7391).any(&mut observe);
        assert_eq!(found, size == 65536);
    }
    let (_, mut observe) = output_wait(regex::bytes::Regex::new("^x+Z").unwrap());
    assert!(!observe(&[b'x'; 100000]));
    assert!(!observe(b"Z"));
    let (_, mut observe) = output_wait(regex::bytes::Regex::new("a界b").unwrap());
    assert!("a界b".as_bytes().chunks(1).any(&mut observe));
}
