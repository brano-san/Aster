use super::*;

#[test]
fn handover_preserves_identity_dimensions_and_replay_and_rejects_another_version() {
    let item = Session { info: SessionInfo { id: 8,profile_id:Some("local:original".into()),pid: 300,cols: 120,rows: 40,title:"work".into(),cwd:"/src".into() },replay:b"\x1b[32mready".to_vec(),startup:String::new() };
    let bundle = Bundle { next:9,token:"ab".repeat(32),sessions:vec![item] };
    let mut bytes = Vec::new();
    bundle.write(&mut bytes).unwrap();
    let result = Bundle::read(&mut bytes.as_slice()).unwrap();
    assert_eq!(result.next,bundle.next);
    assert_eq!(result.sessions,bundle.sessions);
    assert_eq!(result.token,bundle.token);
    assert!(Bundle::read(&mut &bytes[..bytes.len()-1]).is_err());
    bytes[4] = PROTOCOL_VERSION.wrapping_add(1);
    assert_eq!(Bundle::read(&mut bytes.as_slice()).err().unwrap().kind(),io::ErrorKind::Unsupported);
}
