use super::*;

const SAMPLE: &str = r##"
include = ['a.toml']
hidden-profiles = ['x']
[key-tables.move]
timeout-ms = 5
split-right = ['X']
[hotkeys]
new-tab = ['F5', { binding = 'Ctrl-MouseLeft', mouse-reporting = 'override' }]
[snippets.'a b']
text = 'x'
tags = ['t']
[[profiles]]
id = 'p'
name = 'P'
command = 'p.exe'
env = { A = '1' }
hidden = false
on-exit = 'close'
quick-select-patterns = ['x']
[profiles.ssh-options]
user = 'me'
[profiles.logging]
mode = 'off'
[[groups]]
id = 'g'
name = 'G'
[profile-defaults.ssh]
scheme = 'x'
[[color-schemes]]
name = 'mine'
foreground = '#ffffff'
background = '#000000'
[[macros]]
name = 'm'
steps = ['copy']
[[highlights]]
pattern = 'x'
color = '#ffffff'
[[tab-rules]]
host = 'h'
color = '#ffffff'
[[env-sets]]
name = 'e'
vars = { A = '1' }
"##;

#[test]
fn every_written_setting_is_known() {
    Config::parse(SAMPLE).unwrap();
    assert_eq!(find(SAMPLE), [""; 0]);
    assert_eq!(find(&Config::defaults_text()), [""; 0]);
    let mut all = Vec::new();
    let defaults: Table = toml::from_str(&Config::defaults_text()).unwrap();
    search(&defaults, None, &mut Vec::new(), &|table| decoded(&table).is_some(), &mut HashSet::new(), &mut all);
    assert_eq!(all, ["version"]);
}

#[test]
fn misspelled_keys_are_named_where_they_stand() {
    let text = "colour = 1\n[terminal]\nscrolback-lines = 5\nfont-size = 12\n[terminl]\nx = 1\n[linux.terminal]\nfnt = 'x'\n[windows]\nmouse.speed = 3\n[[macros]]\nname = 'm'\nsteps = []\nkey = 'x'\n[[highlights]]\npattern = 'x'\ncolor = '#ffffff'\nbold-ish = true";
    let mut found = find(text);
    found.sort();
    assert_eq!(found, ["colour", "highlights.1.bold-ish", "linux.terminal.fnt", "macros.m.key", "terminal.scrolback-lines", "terminl", "windows.mouse.speed"]);
    assert_eq!(find("version = 99\nx = 1"), [""; 0]);
    assert_eq!(find("[terminal]\nbracketedPaste = true\n[sync]\nlast-synced = 4"), [""; 0]);
}

#[test]
fn a_misspelled_key_is_found_in_any_entry_of_a_list() {
    let entry = |i: usize, extra: &str| format!("[[profiles]]\nname = 'P{i}'\ncommand = 'shell'\nhidden = false\n{extra}[profiles.logging]\nmode = 'off'\n{extra}");
    let text = (0..40).map(|i| entry(i, if i % 13 == 5 { "colour = 1\n" } else { "" })).collect::<String>();
    assert_eq!(find(&text), ["profiles.P5.colour", "profiles.P5.logging.colour", "profiles.P18.colour", "profiles.P18.logging.colour", "profiles.P31.colour", "profiles.P31.logging.colour"]);
}
