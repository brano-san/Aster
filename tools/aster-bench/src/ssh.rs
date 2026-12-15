use crate::runner::{Bench, Scale, Work};
use aster_proto::remote_path;
use aster_ssh::{config, forward};
use std::fmt::Write;
use std::hint::black_box;
use std::path::Path;

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("ssh/config_aliases", |s| aliases(s, 1024)),
        Bench::new("ssh/discover_aliases_5000", |s| aliases(s, 5000)),
        Bench::new("ssh/config_parse_256", |s| hosts(s, 256, false)),
        Bench::new("ssh/config_parse_512", |s| hosts(s, 512, false)),
        Bench::new("ssh/config_parse", |s| hosts(s, 1024, false)),
        Bench::new("ssh/config_resolve", |s| hosts(s, 1024, true)),
        Bench::new("ssh/sftp_paths", paths),
        Bench::new("ssh/sftp_sort", listing),
        Bench::new("ssh/forward_parse", forwards),
    ]
}

fn aliases(scale: Scale, count: usize) -> Work {
    let count = scale.pick(count, 8);
    let mut text = String::new();
    for i in 0..count {
        writeln!(text, "Host node-{i}\n User user{i}").unwrap();
    }
    text.push_str("Host node-* !node-1\n Port 2222\nHost node-0\n Include more\n");
    let home = Path::new("/home/bench");
    let dir = Path::new("/home/bench/.ssh");
    Work::new(move || {
        let read = |_: &Path| Some("Host node-1\n User duplicate".to_owned());
        let names = config::aliases(black_box(&text), dir, home, &read);
        assert_eq!(names.len(), count);
        names
    })
}

fn hosts(scale: Scale, count: usize, resolve: bool) -> Work {
    let count = scale.pick(count, 8);
    let mut text = String::new();
    for i in 0..count {
        writeln!(text, "Host node-{i}\n HostName node-{i}.example.invalid\n User user{i}\n Port {}\n SetEnv GROUP=g{}", 2200 + i % 100, i % 10).unwrap();
    }
    text.push_str("Host node-*\n ServerAliveInterval 15\n ForwardAgent no\n");
    let home = Path::new("/home/bench");
    let dir = Path::new("/home/bench/.ssh");
    if resolve {
        let alias = format!("node-{}", count - 1);
        Work::new(move || {
            let host = config::resolve(black_box(&text), dir, home, &|_| None, &alias);
            assert!(host.host_name.is_some());
            host
        })
    } else {
        Work::new(move || {
            let hosts = config::parse(black_box(&text), dir, home, &|_| None);
            assert_eq!(hosts.len(), count);
            hosts
        })
    }
}

fn paths(scale: Scale) -> Work {
    let names: Vec<_> = (0..scale.pick(4096, 8)).map(|i| format!("report {i:04}.txt")).collect();
    Work::new(move || {
        for name in black_box(&names) {
            let path = remote_path::join("/home/bench/reports/2026/", name);
            black_box(remote_path::parent(&path));
        }
    })
}

fn forwards(scale: Scale) -> Work {
    let specs: Vec<_> = (0..scale.pick(1024, 6)).map(|i| {
        let port = 8100 + i;
        match i % 3 {
            0 => ("local", format!("127.0.0.1:{port}:node-{i}:443")),
            1 => ("remote", format!("[::1]:{port} [::1]:80")),
            _ => ("dynamic", format!("127.0.0.1:{port}")),
        }
    }).collect();
    Work::new(move || {
        for (kind, spec) in black_box(&specs) { black_box(forward::parse(kind, spec).unwrap()); }
    })
}

fn listing(scale: Scale) -> Work {
    use aster_ssh::sftp::{sort, Entry};
    let n = scale.pick(50_000, 32);
    let entries: Vec<_> = (0..n).map(|i| Entry {
        name: format!("Отчёт-{:014}.txt", (i * 37139) % n),
        dir: i % 4 == 0, link: false, size: 0, modified: None, mode: None,
    }).collect();
    Work::prepared(entries.clone(), move |items| items.clone_from(&entries), |items| sort(black_box(items)))
}
