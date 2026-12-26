use super::*;
use crate::config::Config;

const SOURCE: &str = "# my settings
version = 2

[terminal] # looks
# big screen
font-size = 14 # points
cursor-blink = false

# work
[[profiles]]
id = 'a'
name = 'A' # first
command = 'a.exe'

[profiles.env]
# token place
X = '1'

# home
[[profiles]]
id = 'b'
name = 'B'
command = 'b.exe'

[linux.terminal]
# only here
font = 'Mono'

[windows.terminal]
# only there
font = 'Consolas'

[hotkeys]
copy = ['F5'] # easy
";

fn edited(change: impl FnOnce(&mut Config)) -> String {
    let mut config = Config::parse(SOURCE).unwrap();
    change(&mut config);
    let text = config.to_text();
    let kept = keep_comments(SOURCE, &text).unwrap();
    assert_eq!(toml::from_str::<Table>(&kept).unwrap(), toml::from_str::<Table>(&text).unwrap());
    kept
}

#[test]
fn an_unchanged_configuration_is_written_back_letter_for_letter() {
    assert_eq!(edited(|_| {}), SOURCE);
    assert_eq!(keep_comments(&SOURCE.replace('\n', "\r\n"), &Config::parse(SOURCE).unwrap().to_text()).unwrap(), SOURCE);
}

#[test]
fn a_changed_value_changes_only_its_own_line() {
    assert_eq!(edited(|c| c.terminal.font_size = 20.0), SOURCE.replace("font-size = 14 #", "font-size = 20.0 #"));
    assert_eq!(edited(|c| c.profiles[0].name = "Z".into()), SOURCE.replace("name = 'A' #", "name = \"Z\" #"));
    assert_eq!(edited(|c| { c.hotkeys.remove("copy"); }), SOURCE.replace("\n[hotkeys]\ncopy = ['F5'] # easy\n", ""));
    let added = edited(|c| c.mouse.wheel_lines = 7);
    assert!(added.starts_with(SOURCE) && added.contains("\n\n[mouse]\nwheel-lines = 7"), "{added}");
}

#[test]
fn layers_keep_their_comments_and_receive_their_own_edits() {
    let text = edited(|c| c.terminal.font = "Other".into());
    let (mine, other) = if cfg!(windows) { ("# only there\nfont = \"Other\"", "# only here\nfont = 'Mono'") } else { ("# only here\nfont = \"Other\"", "# only there\nfont = 'Consolas'") };
    assert!(text.contains(mine) && text.contains(other), "{text}");
}

#[test]
fn entries_take_their_comments_along() {
    let swapped = edited(|c| c.profiles.swap(0, 1));
    assert!(swapped.find("# home").unwrap() < swapped.find("# work").unwrap(), "{swapped}");
    assert!(swapped.contains("# token place\nX = '1'"));
    let removed = edited(|c| { c.profiles.remove(0); });
    assert!(!removed.contains("# work") && removed.contains("# home\n[[profiles]]\nid = 'b'"));
    let grown = edited(|c| { let mut next = c.profiles[0].clone(); next.id = "c".into(); c.profiles.insert(1, next); });
    assert!(grown.contains("# work") && grown.contains("# home") && grown.contains("id = \"c\""));
}

#[test]
fn a_source_that_cannot_be_followed_is_left_to_the_plain_writer() {
    assert_eq!(keep_comments("[", "version = 2\n"), None);
    assert_eq!(keep_comments("", "version = 2\n\n[mouse]\nwheel-lines = 7\n").unwrap(), "version = 2\n\n[mouse]\nwheel-lines = 7\n");
    let inline = "macros = [{ name = 'm', steps = ['copy'] }] # mine\nterminal = { font-size = 12 }\n";
    let mut config = Config::parse(inline).unwrap();
    config.macros[0].name = "n".into();
    config.terminal.font_size = 13.0;
    let kept = keep_comments(inline, &config.to_text()).unwrap();
    assert!(kept.contains("# mine") && kept.contains("terminal = { font-size = 13.0 }"), "{kept}");
}

#[test]
fn a_comment_apart_from_the_removed_entry_stays() {
    let source = "# head

[[profiles]]
id = 'a'
name = 'A'

[terminal]
font-size = 14 # points
# commented-out = 1

# work
[[profiles]]
id = 'b'
name = 'B'

[mouse]
# spare = 2

# speed
wheel-lines = 7
hide-while-typing = false
# last = 3

# keys
[hotkeys]
copy = ['F5']
";
    let edited = |change: &dyn Fn(&mut Config)| {
        let mut config = Config::parse(source).unwrap();
        change(&mut config);
        keep_comments(source, &config.to_text()).unwrap()
    };
    let comments = |text: &str| text.lines().filter(|line| line.starts_with('#')).map(str::to_owned).collect::<Vec<_>>();
    let first = edited(&|c| { c.profiles.remove(0); });
    assert_eq!(comments(&first), comments(source));
    assert!(first.contains("# head\n\n[terminal]"), "{first}");
    let second = edited(&|c| { c.profiles.remove(1); });
    assert!(second.contains("# points\n# commented-out = 1\n\n[mouse]") && !second.contains("# work"), "{second}");
    let none = edited(&|c| c.profiles.clear());
    assert_eq!(comments(&none), ["# head", "# commented-out = 1", "# spare = 2", "# speed", "# last = 3", "# keys"]);
    let default = Config::default().mouse;
    let speed = edited(&|c| c.mouse.wheel_lines = default.wheel_lines);
    assert!(speed.contains("[mouse]\n# spare = 2\n\nhide-while-typing = false\n"), "{speed}");
    let mouse = edited(&|c| c.mouse = default);
    assert!(mouse.contains("# last = 3\n\n# keys\n[hotkeys]") && !mouse.contains("# speed"), "{mouse}");
    let hotkeys = edited(&|c| { c.hotkeys.remove("copy"); });
    assert!(hotkeys.ends_with("hide-while-typing = false\n# last = 3\n"), "{hotkeys}");
}

#[test]
fn a_comment_apart_moves_to_the_next_dotted_key() {
    let source = "[mouse]\n# note\n\n# own\np = 1\nd.a.b = 1\ni = { x = 1 }\n";
    assert_eq!(keep_comments(source, "[mouse]\ni = { x = 1 }\n[mouse.d.a]\nb = 1\n").unwrap(), "[mouse]\n# note\n\nd.a.b = 1\ni = { x = 1 }\n");
}

#[test]
fn a_comment_apart_stays_when_a_dotted_key_or_a_table_with_parts_elsewhere_is_removed() {
    let kept = |source: &str, target: &str| keep_comments(source, target).unwrap().trim_start().to_owned();
    let dotted = kept("[mouse]\nwheel-lines = 7\n# spare = 2\n\n# own\na.b = 1\na.c.d = 2\n\n[hotkeys]\ncopy = ['F5']\n", "[mouse]\nwheel-lines = 7\n[hotkeys]\ncopy = ['F5']\n");
    assert_eq!(dotted, "[mouse]\nwheel-lines = 7\n# spare = 2\n\n[hotkeys]\ncopy = ['F5']\n");
    let source = "[terminal]\nfont-size = 14\n\n[mouse]\nwheel-lines = 7\n# spare = 2\n\n# own\n[terminal.inner]\nx = 1\n\n[hotkeys]\ncopy = ['F5']\n";
    assert_eq!(kept(source, "[mouse]\nwheel-lines = 7\n[hotkeys]\ncopy = ['F5']\n"), "[mouse]\nwheel-lines = 7\n# spare = 2\n\n[hotkeys]\ncopy = ['F5']\n");
    let entries = "[[profiles]]\nid = 'a'\n# spare = 2\n\n[profiles.env]\nX = '1'\n\n[hotkeys]\ncopy = ['F5']\n";
    assert_eq!(kept(entries, "[hotkeys]\ncopy = ['F5']\n"), "# spare = 2\n\n[hotkeys]\ncopy = ['F5']\n");
}
