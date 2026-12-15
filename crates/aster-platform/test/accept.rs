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
    let mut retry = AcceptRetry::default();
    let retained = (42, b"replay".as_slice());
    let mut accepted = Vec::new();
    for result in [Err(io::ErrorKind::OutOfMemory), Err(io::ErrorKind::ConnectionReset), Ok(retained)] {
        match result {
            Err(error) => { retry.wait(error.into(), |_| {}).unwrap(); }
            Ok(connection) => { retry.reset(); accepted.push(connection); }
        }
    }
    assert_eq!(accepted, [retained]);
}
