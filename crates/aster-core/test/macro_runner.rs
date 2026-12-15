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

#[test]
fn macro_word_boundary_after_exact_limit_is_partition_invariant() {
    let regex = regex::bytes::Regex::new(r"Ax+Z\B").unwrap();
    for part in ["ZX", "Z界"] {
        let (_, mut observe) = output_wait(regex.clone());
        assert!(!observe(format!("A{}", "x".repeat(65534)).as_bytes()));
        assert!(part.as_bytes().chunks(1).any(&mut observe));
    }
}

#[test]
fn macro_wait_requires_real_right_context() {
    let regex = regex::bytes::Regex::new(r"READY\b").unwrap();
    for padding in [0, 8187] {
        let (_, mut observe) = output_wait(regex.clone());
        assert!(!observe(format!("{}READY", ".".repeat(padding)).as_bytes()));
        assert!(!observe(b"x"));
        assert!(!observe(b" READY"));
        assert!(observe(b" "));
    }
}

#[test]
fn macro_search_limits_revisited_bytes_and_oversized_attempts() {
    for chunk in [1, 64, 8192] {
        for pattern in ["Ax+Z", "(?i)ready"] {
            SEARCHED.set((0, 0));
            let (_, mut observe) = output_wait(regex::bytes::Regex::new(pattern).unwrap());
            let data = format!("A{}", "x".repeat(131071));
            assert!(!data.as_bytes().chunks(chunk).any(&mut observe));
            let (calls, bytes) = SEARCHED.get();
            assert!(bytes <= data.len() * 20);
            assert!(calls <= data.len() / chunk);
        }
    }
    let (Wait::Output(signal), mut observe) = output_wait(regex::bytes::Regex::new("(?-u:[ab]{65537})").unwrap()) else { panic!() };
    assert!(!observe(&[b'a'; 65536]));
    SEARCHED.set((0, 0));
    assert!(observe(&[b'a'; 8192]));
    assert_eq!(signal.load(Ordering::Acquire), 3);
    assert_eq!(SEARCHED.get().0, 0);
}
