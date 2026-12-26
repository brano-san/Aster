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
