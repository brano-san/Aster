use super::*;

#[test]
fn resolver_preserves_ports_and_distinguishes_temporary_dns_failures() {
    for host in ["127.0.0.1", "::1"] {
        let expected = SocketAddr::new(host.parse().unwrap(), 2200);
        assert!(resolve(host, 2200).unwrap().contains(&expected));
    }
    assert_eq!(lookup_error(libc::EAI_AGAIN).kind(), ErrorKind::WouldBlock);
    assert_eq!(lookup_error(libc::EAI_NONAME).kind(), ErrorKind::NotFound);
}
