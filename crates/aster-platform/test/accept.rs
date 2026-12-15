use super::*;

#[test]
fn accept_resource_exhaustion_backs_off() {
    let mut retry = AcceptRetry::default();
    let mut delays = Vec::new();
    let mut logs = 0;
    for _ in 0..12 {
        if let Ok(true) = retry.wait(io::ErrorKind::OutOfMemory.into(), |d| delays.push(d.as_millis())) { logs += 1; }
    }
    println!("attempts=12 total_pause_ms={} diagnostics={logs}", delays.iter().sum::<u128>());
    assert_eq!(delays, [1,2,4,8,16,32,64,128,256,512,1000,1000]);
    assert_eq!(logs, 4);
    retry.reset();
    retry.wait(io::ErrorKind::Interrupted.into(), |_| panic!()).unwrap();
    retry.wait(io::Error::other("busy"), |d| assert_eq!(d.as_millis(), 1)).unwrap();
    assert!(retry.wait(io::ErrorKind::InvalidInput.into(), |_| panic!()).is_err());
}

#[test]
fn accept_resource_pressure() {
    for failed in [false,true] {
        let mut pending = 42;
        let mut completion = Completion::default();
        let mut ready_calls = 0;
        for attempt in 0..3 {
            let result = completion.replace(&mut pending, |value| {
                ready_calls += 1;
                if *value == 43 { return Ok(false); }
                if failed { Err(io::ErrorKind::ConnectionReset.into()) } else { Ok(true) }
            }, || if attempt == 0 { Err(io::ErrorKind::OutOfMemory.into()) } else { Ok(43) });
            match attempt {
                0 => assert_eq!(result.unwrap_err().kind(), io::ErrorKind::OutOfMemory),
                1 if failed => assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionReset),
                1 => assert_eq!(result.unwrap(), Some(42)),
                _ => assert_eq!(result.unwrap(), None),
            }
        }
        assert_eq!((pending,ready_calls), (43,2));
    }
}
