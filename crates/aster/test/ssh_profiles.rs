use super::*;

#[test]
fn profile_file_imports_connections_and_skips_invalid_entries() {
    let yaml = r#"
- name: Build box
  group: Work
  options:
    host: build.example.test
    user: deploy
    port: 2200
    privateKeys: [~/.ssh/build]
    agentForward: false
    keepaliveInterval: 15000
    forwardedPorts:
      - type: Local
        host: 127.0.0.1
        port: 8080
        targetAddress: localhost
        targetPort: 80
      - type: Dynamic
        host: ::1
        port: 1080
- name: Bad port
  options: {host: bad.example.test, port: invalid}
- name: No host
  options: {}
- name: Build box
  options: {host: duplicate.example.test}
- name: IPv6
  options: {host: '2001:db8::42'}
"#;
    let profiles = parse_file_profiles(yaml, "ssh", &|_| None).unwrap();
    assert_eq!(
        profiles
            .iter()
            .map(|profile| profile.name.as_str())
            .collect::<Vec<_>>(),
        ["Build box", "IPv6"]
    );
    let build = &profiles[0];
    assert!(build.builtin);
    assert_eq!(build.group.as_deref(), Some("Work"));
    assert_eq!(build.ssh.as_deref(), Some("deploy@build.example.test:2200"));
    assert_eq!(
        build.args.last().map(String::as_str),
        Some("deploy@build.example.test")
    );
    let options = build.ssh_options.as_ref().unwrap();
    assert_eq!(
        options.identity_files.as_deref(),
        Some(["~/.ssh/build".to_owned()].as_slice())
    );
    assert_eq!(options.forward_agent, Some(false));
    assert_eq!(options.keepalive_ms, Some(15000));
    let forwards = options.forwards.as_ref().unwrap();
    assert_eq!(forwards[0].destination.as_deref(), Some("localhost:80"));
    assert_eq!(forwards[1].listen, "[::1]:1080");
    assert_eq!(profiles[1].ssh.as_deref(), Some("[2001:db8::42]"));
}

thread_local! {
    pub static ALIASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn aliases_built_only_for_jump() {
    let a = crate::test_dir::TestDir::new("primary");
    let b = crate::test_dir::TestDir::new("extra");
    let base = (0..10000).map(|id| {
        let mut profile = Profile::new(&format!("id-{id}"), "local", "ssh", &[]);
        profile.ssh = Some(format!("host-{id}"));
        profile
    }).collect::<Vec<_>>();
    let read = || {
        ALIASES.set(0);
        let profiles = import_files(base.clone(), "ssh", Some(&a), Some(&b));
        (profiles, ALIASES.get())
    };
    let (_, absent) = read();
    std::fs::write(a.join(FILE), "- name: a\n  options: {host: one}").unwrap();
    let (_, direct) = read();
    let jump = hashed_id("openssh-config:", "host-9");
    let imported = hashed_id("openssh-config:", "one");
    std::fs::write(a.join(FILE), format!("- name: a\n  options: {{host: one, jumpHost: '{jump}'}}")).unwrap();
    std::fs::write(b.join(FILE), format!("- name: b\n  options: {{host: two, jumpHost: '{jump}'}}\n- name: c\n  options: {{host: three, jumpHost: '{imported}'}}")).unwrap();
    let (profiles, both) = read();
    for (profile, expected) in profiles[base.len()..].iter().zip(["id-9", "id-9", &imported]) {
        assert!(matches!(&profile.ssh_options.as_ref().unwrap().proxy, Some(SshProxy::Jump { profile }) if profile == expected));
    }
    assert_eq!(profiles.len(), base.len() + 3);
    eprintln!("alias_hashes absent={absent} direct={direct} two_files={both}");
    assert_eq!((absent, direct, both), (0, 0, 10000));
}

#[test]
fn discovery_reads_only_unique_aliases_in_include_order() {
    let home = crate::test_dir::TestDir::new("aliases");
    let dir = home.join(".ssh");
    std::fs::create_dir(&dir).unwrap();
    let text = (0..256).map(|id| format!("Host site-{id}\n  HostName server-{id}\n  Port 2222\n")).collect::<String>();
    std::fs::write(dir.join("config"), "Host *\n  User guest\nInclude hosts\nHost site-0\n").unwrap();
    std::fs::write(dir.join("hosts"), text).unwrap();
    let mut result = Vec::new();
    let (calls, _, bytes) = crate::session_writer::allocations(|| result = openssh_profiles("ssh", &home));
    eprintln!("WIRE aliases={} allocations={calls} bytes={bytes}", result.len());
    assert_eq!(result.len(), 256);
    for (i,p) in result.iter().enumerate() { assert_eq!(p.ssh.as_ref().unwrap(), &format!("site-{i}")); }
}
