use super::*;
use crate::config::Config;
use crate::input::Event;
use std::sync::Arc;

#[test]
fn table_rejects_non_keyboard_and_reserved_steps() {
    for step in ["Escape", "Ctrl-Escape", "MouseLeft", "DoubleClick+Left", "Ctrl-WheelUp", "Ctrl"] {
        for binding in [step.to_owned(), format!("X {step}"), format!("{step} X")] {
            assert!(crate::keymap::parse_binding(&binding).is_some());
            let config = Config::parse(&format!("[key-tables.test]\nnew-tab = ['{binding}']")).unwrap();
            assert_eq!(config.key_tables["test"].invalid().collect::<Vec<_>>(), ["new-tab"]);
            assert!(config.to_text().contains(&binding));
        }
    }
}

#[test]
fn table_keeps_reachable_siblings() {
    let config = Config::parse("[key-tables.test]\nnew-tab = ['X Escape', 'Y Z', 'Ctrl']").unwrap();
    let map = Keymap::table(&config.key_tables["test"].bindings);
    assert_eq!(map.bindings_of(&Action::NewTab).cloned().collect::<Vec<_>>(), [table_binding("Y Z").unwrap()]);
}

#[test]
fn key_tables_swallow_unmatched_keys_finish_a_sequence_and_leave_on_escape_or_timeout() {
    let config = Config::parse("[key-tables.panes]\none-shot = true\nnew-tab = ['X Y']\n[key-tables.hold]\ntimeout-ms = 50\n").unwrap();
    let mut app = App::new(config, vec![crate::profile::Profile::new("local:a", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.on_event(Event::Focus(true));
    let initial = app.tabs.len();
    let activate = Action::from_id("activate-key-table:panes").unwrap();
    assert_eq!(activate.id(), "activate-key-table:panes");
    app.run(activate);
    for (key, c) in [('Z', 'z'), ('X', 'x'), ('Y', 'y')] {
        app.on_event(Event::Key { key: Key::Char(key), mods: Mods::NONE, pressed: true });
        app.on_event(Event::Char(c));
    }
    assert_eq!(app.tabs.len(), initial + 1);
    assert!(app.key_table.is_none());
    assert!(app.panes.values().all(|p| p.queued.is_empty()));
    app.run(Action::ActivateKeyTable("hold".into()));
    let due = app.key_table.as_ref().unwrap().deadline.unwrap();
    app.expire_table(due);
    assert!(app.key_table.is_none());
    app.run(Action::ActivateKeyTable("hold".into()));
    assert!(app.table_key(Key::Escape, Mods::NONE));
    assert!(app.key_table.is_none());
}
