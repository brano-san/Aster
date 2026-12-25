use super::*;
use std::collections::HashMap;

fn run(text: &str, files: &[(&str, &str)]) -> Vec<HostEntry> {
    let map: HashMap<PathBuf, String> = files
        .iter()
        .map(|(path, content)| (PathBuf::from(path), content.to_string()))
        .collect();
    parse(
        text,
        Path::new("/ssh"),
        Path::new("/home/u"),
        &|path| map.get(path).cloned(),
    )
}

fn aliases(entries: &[HostEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.alias.as_str()).collect()
}

#[test]
fn basic_host_fields() {
    let entries = run(
        "Host web\n  HostName example.com\n  User root\n  Port 2222\n  ProxyJump jump\n  ProxyCommand nc %h %p\n",
        &[],
    );
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e.alias, "web");
    assert_eq!(e.host_name.as_deref(), Some("example.com"));
    assert_eq!(e.user.as_deref(), Some("root"));
    assert_eq!(e.port, Some(2222));
    assert_eq!(e.proxy_jump.as_deref(), Some("jump"));
    assert_eq!(e.proxy_command, None);
}

#[test]
fn keys_case_insensitive_and_comments_skipped() {
    let entries = run("# note\n\nhOsT a\n  HOSTNAME h\n  # inner\n  uSeR bob\n", &[]);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].host_name.as_deref(), Some("h"));
    assert_eq!(entries[0].user.as_deref(), Some("bob"));
}

#[test]
fn equals_separator() {
    let entries = run("Host=a\nHostName=h.example\nUser = carol\nPort= 22\n", &[]);
    assert_eq!(aliases(&entries), vec!["a"]);
    assert_eq!(entries[0].host_name.as_deref(), Some("h.example"));
    assert_eq!(entries[0].user.as_deref(), Some("carol"));
    assert_eq!(entries[0].port, Some(22));
}

#[test]
fn quoted_values_keep_spaces() {
    let entries = run(
        "Host \"my host\" b\n  IdentityFile \"/keys/my key\"\n",
        &[],
    );
    assert_eq!(aliases(&entries), vec!["my host", "b"]);
    assert_eq!(entries[0].identity_files, vec!["/keys/my key".to_string()]);
}

#[test]
fn multiple_patterns_make_entries_in_order_without_duplicates() {
    let entries = run("Host a b c\n  User x\nHost b d\n  User y\n", &[]);
    assert_eq!(aliases(&entries), vec!["a", "b", "c", "d"]);
    assert_eq!(entries[1].user.as_deref(), Some("x"));
    assert_eq!(entries[3].user.as_deref(), Some("y"));
}

#[test]
fn first_value_wins() {
    let entries = run("Host a\n  User one\n  User two\n  Port 1\n  Port 2\n", &[]);
    assert_eq!(entries[0].user.as_deref(), Some("one"));
    assert_eq!(entries[0].port, Some(1));
}

#[test]
fn a_comment_after_a_value_is_not_a_part_of_it() {
    let entries = run("Host foo # office box\n  ProxyJump a # via a\n  LocalForward 8080 localhost:80 # web\n  User \"a #b\"\n  IdentityFile key#1\nHost bar\n  ProxyCommand run %h # kept\n", &[]);
    assert_eq!(aliases(&entries), ["foo", "bar"]);
    assert_eq!(entries[0].proxy_jump.as_deref(), Some("a"));
    assert_eq!(entries[0].local_forwards, ["8080 localhost:80"]);
    assert_eq!(entries[0].user.as_deref(), Some("a #b"));
    assert_eq!(entries[0].identity_files, ["key#1"]);
    assert_eq!(entries[1].proxy_command.as_deref(), Some("run %h # kept"));
}

#[test]
fn identities_only_is_read_once() {
    let entries = run("Host a\n  IdentitiesOnly yes\nHost b\nHost *\n  IdentitiesOnly no\n", &[]);
    assert_eq!((entries[0].identities_only, entries[1].identities_only), (Some(true), Some(false)));
}

#[test]
fn time_values_accept_units() {
    for (text, ms) in [("0", Some(0)), ("45", Some(45_000)), ("1m", Some(60_000)), ("1H30m5", Some(5_405_000)), ("2d", Some(172_800_000)), ("1w", Some(604_800_000)), ("none", None), ("m", None), ("5x", None)] {
        assert_eq!(run(&format!("Host a\n  ServerAliveInterval {text}\n"), &[])[0].keepalive_ms, ms, "{text}");
    }
}

#[test]
fn the_first_of_proxy_command_and_proxy_jump_wins() {
    let proxy = |text: &str| {
        let entry = run(text, &[]).remove(0);
        (entry.proxy_command, entry.proxy_jump)
    };
    assert_eq!(proxy("Host a\n  ProxyCommand run\nHost *\n  ProxyJump hop\n"), (Some("run".into()), None));
    assert_eq!(proxy("Host a\n  ProxyJump hop\nHost *\n  ProxyCommand run\n"), (None, Some("hop".into())));
    assert_eq!(proxy("Host a\n  ProxyCommand none\nHost *\n  ProxyJump hop\n"), (Some("none".into()), None));
    assert_eq!(proxy("Host a\n  ProxyJump none\nHost *\n  ProxyCommand run\n"), (None, Some("none".into())));
}

#[test]
fn wildcard_block_after_host_fills_missing_only() {
    let entries = run(
        "Host a\n  User own\nHost b\nHost *\n  User fallback\n  Port 2200\n",
        &[],
    );
    assert_eq!(aliases(&entries), vec!["a", "b"]);
    assert_eq!(entries[0].user.as_deref(), Some("own"));
    assert_eq!(entries[1].user.as_deref(), Some("fallback"));
    assert_eq!(entries[0].port, Some(2200));
}

#[test]
fn wildcard_block_before_host_wins() {
    let entries = run("Host *\n  User first\nHost a\n  User later\n", &[]);
    assert_eq!(entries[0].user.as_deref(), Some("first"));
}

#[test]
fn glob_patterns_question_and_star() {
    let entries = run(
        "Host web1 web22 db\nHost web?\n  User q\nHost *.x\n  Port 9\nHost d*\n  User star\n",
        &[],
    );
    assert_eq!(entries[0].user.as_deref(), Some("q"));
    assert_eq!(entries[1].user, None);
    assert_eq!(entries[2].user.as_deref(), Some("star"));
    assert_eq!(entries[0].port, None);
}

#[test]
fn negation_excludes() {
    let entries = run("Host a b\nHost * !b\n  User u\n", &[]);
    assert_eq!(entries[0].user.as_deref(), Some("u"));
    assert_eq!(entries[1].user, None);
}

#[test]
fn options_before_first_host_apply_to_all() {
    let entries = run("User global\nHost a\nHost b\n  User own\n", &[]);
    assert_eq!(entries[0].user.as_deref(), Some("global"));
    assert_eq!(entries[1].user.as_deref(), Some("global"));
}

#[test]
fn accumulating_options_and_tilde_expansion() {
    let entries = run(
        "Host a\n  IdentityFile ~/.ssh/id1\n  IdentityFile /abs/id2\n  LocalForward 8080 localhost:80\n  LocalForward 9090 localhost:90\n  RemoteForward 2222 localhost:22\n  DynamicForward 1080\nHost *\n  IdentityFile ~/.ssh/id3\n",
        &[],
    );
    let e = &entries[0];
    let home = Path::new("/home/u");
    assert_eq!(
        e.identity_files,
        vec![
            home.join(".ssh/id1").to_string_lossy().into_owned(),
            "/abs/id2".to_string(),
            home.join(".ssh/id3").to_string_lossy().into_owned(),
        ]
    );
    assert_eq!(
        e.local_forwards,
        vec!["8080 localhost:80".to_string(), "9090 localhost:90".to_string()]
    );
    assert_eq!(e.remote_forwards, vec!["2222 localhost:22".to_string()]);
    assert_eq!(e.dynamic_forwards, vec!["1080".to_string()]);
}

#[test]
fn include_relative_and_home() {
    let entries = run(
        "Include conf.d/extra \"~/more\"\nHost a\n",
        &[
            ("/ssh/conf.d/extra", "Host inc\n  User fromrel\n"),
            ("/home/u/more", "Host home\n  User fromhome\n"),
        ],
    );
    assert_eq!(aliases(&entries), vec!["inc", "home", "a"]);
    assert_eq!(entries[0].user.as_deref(), Some("fromrel"));
    assert_eq!(entries[1].user.as_deref(), Some("fromhome"));
}

#[test]
fn include_globs_discover_nested_hosts_and_apply_in_filename_order() {
    let root = std::env::temp_dir().join(format!("aster-ssh-includes-{}", std::process::id()));
    let conf = root.join("conf.d");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("20-second.conf"), "Host build\n  Port 2202\n").unwrap();
    std::fs::write(conf.join("10-first.conf"), "Host build\n  Port 2201\nInclude more.conf\n").unwrap();
    std::fs::write(root.join("more.conf"), "Host archive\n  User backup\n").unwrap();
    let text = "Include conf.d/[12]*.conf conf.d/absent?.cfg\n";
    let read = |path: &Path| std::fs::read_to_string(path).ok();
    let entries = parse(text, &root, &root, &read);
    let build = resolve(text, &root, &root, &read, "build");
    for path in [conf.join("20-second.conf"), conf.join("10-first.conf"), root.join("more.conf")] {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(conf).unwrap();
    std::fs::remove_dir(root).unwrap();
    assert_eq!(aliases(&entries), ["build", "archive"]);
    assert_eq!(build.port, Some(2201));
    assert_eq!(entries[1].user, None);
}

#[test]
fn include_inline_inside_block() {
    let entries = run(
        "Host a\n  Include extra\n  Port 5\n",
        &[("/ssh/extra", "User inner\n")],
    );
    assert_eq!(entries[0].user.as_deref(), Some("inner"));
    assert_eq!(entries[0].port, Some(5));
}

#[test]
fn include_cycle_terminates() {
    let entries = run(
        "Include a\nHost top\n",
        &[("/ssh/a", "Include b\nHost one\n"), ("/ssh/b", "Include a\n")],
    );
    assert!(aliases(&entries).contains(&"top"));
    assert!(aliases(&entries).contains(&"one"));
}

#[test]
fn include_wildcard_and_missing_skipped() {
    let entries = run(
        "Include conf.d/*\nInclude missing\nHost a\n",
        &[("/ssh/conf.d/*", "Host star\n")],
    );
    assert_eq!(aliases(&entries), vec!["a"]);
}

#[test]
fn match_block_ignored_until_next_host() {
    let entries = run(
        "Host a\n  User one\nMatch host a\n  User bad\n  Port 1\nHost b\n  Port 2\n",
        &[],
    );
    assert_eq!(aliases(&entries), vec!["a", "b"]);
    assert_eq!(entries[0].user.as_deref(), Some("one"));
    assert_eq!(entries[0].port, None);
    assert_eq!(entries[1].port, Some(2));
}

#[test]
fn non_numeric_port_ignored() {
    let entries = run("Host a\n  Port abc\n  Port 70000\n  Port 22\n", &[]);
    assert_eq!(entries[0].port, Some(22));
}

#[test]
fn resolving_an_unlisted_host_applies_wildcards_and_first_values_win() {
    let text = "Host *.lan\n  User pi\n  Port 2200\nHost *\n  User root\n  IdentityFile ~/.ssh/work\n";
    let entry = resolve(text, Path::new("/ssh"), Path::new("/home/u"), &|_| None, "nas.lan");
    assert_eq!(entry.alias, "nas.lan");
    assert_eq!(entry.user.as_deref(), Some("pi"));
    assert_eq!(entry.port, Some(2200));
    assert_eq!(entry.identity_files.len(), 1);
    let other = resolve(text, Path::new("/ssh"), Path::new("/home/u"), &|_| None, "example.com");
    assert_eq!((other.user.as_deref(), other.port), (Some("root"), None));
}

#[test]
fn only_the_first_matching_setenv_line_applies_including_term_only_lines() {
    let entries = run("Host excluded\n SetEnv A=wrong\nHost one\n SetEnv A=first B=second\n SetEnv C=ignored\nHost two\n SetEnv TERM=custom\nHost *\n SetEnv A=fallback TERM=other D=extra\n", &[]);
    let one = entries.iter().find(|e| e.alias == "one").unwrap();
    let two = entries.iter().find(|e| e.alias == "two").unwrap();
    assert_eq!(one.set_env, [("A".into(),"first".into()), ("B".into(),"second".into())].into());
    assert!(one.term.is_none());
    assert_eq!(two.term.as_deref(), Some("custom"));
    assert!(two.set_env.is_empty());
}

#[test]
fn include_cycles_are_skipped_only_on_the_active_path() {
    let calls = std::cell::Cell::new(0);
    let entries = parse("Include loop loop\nHost end", Path::new("/ssh"), Path::new("/home/u"), &|_| {
        calls.set(calls.get() + 1);
        (calls.get() < 5).then(|| "Include loop loop".into())
    });
    assert_eq!(calls.get(), 2);
    assert_eq!(aliases(&entries), ["end"]);
}

#[test]
fn include_budget_is_shared_across_branches() {
    let calls = std::cell::Cell::new(0);
    let entries = parse(&format!("Include {}\nHost end", "branch ".repeat(600)), Path::new("/ssh"), Path::new("/home/u"), &|path| {
        calls.set(calls.get() + 1);
        path.ends_with("branch").then(|| "Include leaf".into())
    });
    assert_eq!(calls.get(), 1024);
    assert_eq!(aliases(&entries), ["end"]);
}

#[test]
fn indexed_hosts_match_individual_resolution_in_order() {
    let dir = Path::new("/ssh");
    let home = Path::new("/home/u");
    let text = "Host a a b B\n IdentityFile shared\n SetEnv X=1\nInclude one\nMatch all\n Include ignored\nHost a\n SetEnv X=2\n Port 123\nHost * !b\n User group\nHost b\n User exact\n";
    let read = |p: &Path| {
        if p.ends_with("one") { Some("Host a* !abc\n IdentityFile mask\nInclude two".into()) }
        else if p.ends_with("two") { Some("Host abc Пример a\n IdentityFile second".into()) }
        else { panic!("unexpected include") }
    };
    let entries = parse(text, dir, home, &read);
    let list = super::aliases(text, dir, home, &read);
    assert_eq!(list, ["a", "b", "B", "abc", "Пример"]);
    assert_eq!(list, aliases(&entries));
    assert_eq!(entries[0].identity_files, ["shared", "mask", "second"]);
    for entry in entries {
        assert_eq!(entry, resolve(text, dir, home, &read, &entry.alias));
    }
}

#[test]
fn include_reads_stop_after_the_first_excess_byte() {
    let mut source = std::io::Cursor::new(vec![b'x'; 10000]);
    assert!(Includes { bytes: MAX_INCLUDE_BYTES - 31, ..Default::default() }.read_limited(&mut source).unwrap().is_none());
    assert_eq!(source.position(), 32);
    assert!(Includes { bytes: MAX_INCLUDE_BYTES, ..Default::default() }.read_limited(&mut source).unwrap().is_none());
    assert_eq!(source.position(), 33);
    assert_eq!(Includes { bytes: MAX_INCLUDE_BYTES - 3, ..Default::default() }.read_limited(&b"abc"[..]).unwrap().unwrap(), b"abc");
    let dir = crate::test_server::temp_ssh_dir();
    std::fs::write(dir.join("config"), "Host a\nInclude huge\nInclude other\nHost b").unwrap();
    let mut file = std::fs::File::create(dir.join("huge")).unwrap();
    std::io::Write::write_all(&mut file, b"Host hidden\n").unwrap();
    file.set_len(MAX_INCLUDE_BYTES as u64 + 1).unwrap();
    drop(file);
    std::fs::write(dir.join("other"), "Host ignored").unwrap();
    assert_eq!(aliases_file(&dir, &dir).unwrap(), ["a", "b"]);
}

#[test]
fn ten_thousand_aliases_keep_first_spelling_and_order() {
    let mut text = String::new();
    for i in 0..10_000 { text.push_str(&format!("Host node-{i} node-{i}\n User user-{i}\n")); }
    let dir = Path::new(".");
    let names = super::aliases(&text, dir, dir, &|_| None);
    assert_eq!(names.len(), 10_000);
    assert!(names.iter().enumerate().all(|(i, name)| *name == format!("node-{i}")));
}

thread_local! { pub(super) static EXPANSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn excess_include_stops_nested_and_outer_globs() {
    let dir = crate::test_server::temp_ssh_dir();
    std::fs::write(dir.join("config"), "Include inner\nInclude *.missing\nHost outer").unwrap();
    std::fs::write(dir.join("inner"), "Include large\nInclude *.unused\nHost inner").unwrap();
    std::fs::File::create(dir.join("large")).unwrap().set_len(MAX_INCLUDE_BYTES as u64 + 1).unwrap();
    EXPANSIONS.set(0);
    assert_eq!(aliases_file(&dir, &dir).unwrap(), ["inner", "outer"]);
    println!("post_limit_expansions={}", EXPANSIONS.get());
    assert_eq!(EXPANSIONS.get(), 0);
}

#[test]
fn partial_include_error_charges_bytes_already_read() {
    struct Fault;
    impl Read for Fault {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> { Err(std::io::Error::other("fault")) }
    }
    let mut includes = Includes { bytes: MAX_INCLUDE_BYTES - 5, ..Default::default() };
    assert!(includes.read_limited((&b"abc"[..]).chain(Fault)).is_err());
    assert_eq!(includes.bytes, MAX_INCLUDE_BYTES - 2);
    assert!(includes.read_limited(&b"abc"[..]).unwrap().is_none());
    assert_eq!(includes.count, MAX_INCLUDES);
}

#[test]
fn include_sources_match_for_nested_patterns() {
    let home = crate::test_server::temp_ssh_dir();
    let dir = home.join(".ssh");
    std::fs::create_dir_all(dir.join("conf.d/sub")).unwrap();
    let input = "Include conf.d/*.conf ~/extra?.cfg\nHost last\n";
    let paths = [
        (dir.join("conf.d/20.conf"), "Host target\n Port 2222\n"),
        (dir.join("conf.d/10.conf"), "Host target\n Port 2201\nInclude conf.d/sub/[ab]*.cfg\n"),
        (dir.join("conf.d/sub/abc.cfg"), "Include conf.d/10.conf\nHost nested\n User ann\n"),
        (dir.join("conf.d/sub/deeper.conf"), "Host skipped\n"),
        (dir.join("conf.d/.hidden.conf"), "Host hidden\n"),
        (home.join("extra1.cfg"), "Host extra\n"),
    ];
    let virtual_files = VirtualIncludes::new(paths.clone());
    let expected = ["target", "nested", "extra", "last"];
    assert_eq!(virtual_files.aliases(input, &dir, &home), expected);
    for (path, content) in &paths { std::fs::write(path, content).unwrap(); }
    let disk = parse_with(input, &dir, &home, Reader::Disk);
    assert_eq!(aliases(&disk), expected);
    assert_eq!(virtual_files.parse(input, &dir, &home), disk);
    assert_eq!(virtual_files.resolve(input, &dir, &home, "target").port, Some(2201));
    assert_eq!(virtual_files.resolve(input, &dir, &home, "nested"), resolve_disk(input, &dir, &home, "nested"));
    std::fs::write(dir.join("conf.d/other.conf"), "Host disk-only\n").unwrap();
    assert_eq!(virtual_files.aliases(input, &dir, &home), expected);
    assert_eq!(virtual_files.aliases("Include conf.d/.*.conf", &dir, &home), ["hidden"]);
    assert_eq!(include_paths("conf.d/*.conf", &dir, &home, 1, Reader::Virtual(&virtual_files)), [dir.join("conf.d/10.conf")]);
}

#[test]
fn options_after_include_stay_global() {
    let entries = run("Include work\nUser me\nIdentityAgent none\nHost home\n  Port 2222\n", &[("/ssh/work", "Host build\n  Port 2201\n")]);
    assert_eq!(aliases(&entries), ["build", "home"]);
    assert_eq!((entries[0].user.as_deref(), entries[1].user.as_deref()), (Some("me"), Some("me")));
    let entries = run("Include work\nUser me\nHost home\n", &[("/ssh/work", "Match all\n  Port 2201\n")]);
    assert_eq!((entries[0].user.as_deref(), entries[0].port), (Some("me"), None));
}

#[test]
fn options_after_include_stay_in_their_host() {
    let entries = run("Host a\n  Include extra\n  User ann\nHost b\n", &[("/ssh/extra", "Host a\n  Port 5\nHost b\n  Port 6\n")]);
    let a = entries.iter().find(|e| e.alias == "a").unwrap();
    let b = entries.iter().find(|e| e.alias == "b").unwrap();
    assert_eq!((a.user.as_deref(), a.port, b.user.as_deref(), b.port), (Some("ann"), Some(5), None, None));
}

#[test]
fn a_nested_host_applies_only_inside_the_enclosing_host() {
    let text = "Host work-*\n  Include work\nHost work-1 github.com\n";
    let files = [("/ssh/work", "Host *\n  User corp\n  ProxyJump bastion\n  ForwardAgent yes\nHost *-1\n  Include deep\n"), ("/ssh/deep", "Host work-1 github.com\n  Port 7\n")];
    let entries = run(text, &files);
    assert_eq!(aliases(&entries), ["work-1", "github.com"]);
    let of = |entry: &HostEntry| (entry.user.clone(), entry.proxy_jump.clone(), entry.forward_agent, entry.port);
    assert_eq!(of(&entries[0]), (Some("corp".into()), Some("bastion".into()), Some(true), Some(7)));
    assert_eq!(of(&entries[1]), (None, None, None, None));
    let read = |path: &Path| files.iter().find(|(name, _)| Path::new(name) == path).map(|(_, text)| text.to_string());
    for entry in &entries { assert_eq!(*entry, resolve(text, Path::new("/ssh"), Path::new("/home/u"), &read, &entry.alias)); }
}

#[test]
fn every_included_file_starts_in_the_enclosing_scope() {
    let files = [("/ssh/one", "Host b\n  Port 6\n"), ("/ssh/two", "User ann\nInclude three\nPort 7\n"), ("/ssh/three", "Host a*\n  IdentityFile key\n")];
    let entries = run("Host a a.lan\n  Include one two\n  ProxyJump hop\nHost b\n", &files);
    for entry in &entries {
        let inside = entry.alias != "b";
        assert_eq!(entry.user.as_deref(), inside.then_some("ann"));
        assert_eq!(entry.port, inside.then_some(7));
        assert_eq!(entry.identity_files.len(), usize::from(inside));
        assert_eq!(entry.proxy_jump.as_deref(), inside.then_some("hop"));
        let read = |path: &Path| files.iter().find(|(name, _)| Path::new(name) == path).map(|(_, text)| text.to_string());
        assert_eq!(*entry, resolve("Host a a.lan\n  Include one two\n  ProxyJump hop\nHost b\n", Path::new("/ssh"), Path::new("/home/u"), &read, &entry.alias));
    }
}
