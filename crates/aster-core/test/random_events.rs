use super::*;
use crate::keymap::Action;

const KEYS: [Key; 16] = [
    Key::Up, Key::Down, Key::Left, Key::Right, Key::PageUp, Key::PageDown, Key::Home, Key::End,
    Key::Enter, Key::Escape, Key::Backspace, Key::Delete, Key::Tab, Key::Space, Key::F(2), Key::Char('C'),
];
const TEXT: [char; 10] = ['a', 'é', '漢', ' ', '1', 'v', 'y', '/', '👍', '\\'];
const PASTES: [&str; 5] = ["one", "two\nlines 漢", "", "\u{301}", "a\tb\x1b[0m"];
const OUTPUT: [&str; 12] = [
    "日本語 wide 漢字\r\n", "e\u{301}a\u{308}\u{200d}👨 x\r\n", "text C:\\a\\b.rs:10:2 http://a.b/c\r\n",
    "\x1b[3J\x1b[2J\x1b[H", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?1000h", "\x1b[?1000l", "\x1b[5;5H\x07",
    "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;1\x07", "\x1b]8;;http://x.y/\x07link\x1b]8;;\x07",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
];

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn pane(a: &App, random: &mut Random) -> Option<PaneId> {
    let mut panes: Vec<_> = a.panes.keys().copied().collect();
    panes.sort_unstable();
    (!panes.is_empty()).then(|| *random.pick(&panes))
}

fn step(a: &mut App, random: &mut Random, actions: &[Action]) -> String {
    let (w, h) = a.size;
    let (x, y) = (random.below(w as usize + 2) as f32, random.below(h as usize + 2) as f32);
    match random.below(18) {
        0..=4 => {
            let action = random.pick(actions).clone();
            let note = format!("{action:?}");
            a.run(action);
            note
        }
        5 | 6 => {
            let c = *random.pick(&TEXT);
            a.on_event(Event::Char(c));
            format!("text {c}")
        }
        7..=9 => {
            let key = *random.pick(&KEYS);
            let mods = Mods { ctrl: random.below(4) == 0, shift: random.below(4) == 0, alt: random.below(8) == 0, meta: false };
            a.on_event(Event::Key { key, mods, pressed: true });
            a.on_event(Event::Key { key, mods, pressed: false });
            format!("{key:?} {mods:?}")
        }
        10 | 11 => {
            let button = *random.pick(&[MouseButton::Left, MouseButton::Left, MouseButton::Right, MouseButton::Middle]);
            let clicks = random.below(3) as u8 + 1;
            a.on_event(Event::MouseMove { x, y });
            a.on_event(Event::MouseDown { x, y, button, clicks });
            let release = random.below(3) > 0;
            if release { a.on_event(Event::MouseUp { x, y, button }); }
            format!("{button:?} {x} {y} clicks {clicks} release {release}")
        }
        12 => {
            let dy = random.below(9) as f32 - 4.0;
            a.on_event(Event::Wheel { dx: 0.0, dy });
            format!("wheel {dy}")
        }
        13 | 14 => {
            let Some(id) = pane(a, random) else { return "no pane".into() };
            let (text, count) = (*random.pick(&OUTPUT), 1 + random.below(40));
            if let Some(terminal) = a.terminal(id) { terminal.lock().feed(text.repeat(count).as_bytes()); }
            a.woken();
            format!("output {id} {text:?} x{count}")
        }
        15 => {
            let scale = *random.pick(&[1.0, 1.25, 1.5, 2.0]);
            let size = ((360.0 * scale) as u32 + random.below(1500) as u32, (200.0 * scale) as u32 + random.below(900) as u32);
            a.set_viewport(size.0, size.1, scale);
            format!("size {size:?} {scale}")
        }
        16 => {
            let text = *random.pick(&PASTES);
            a.paste(text.into());
            format!("paste {text:?}")
        }
        _ => {
            let Some(id) = pane(a, random).filter(|_| random.below(3) == 0) else { return "nothing".into() };
            let code = *random.pick(&[None, Some(0), Some(1)]);
            a.exited(id, code);
            format!("exit {id} {code:?}")
        }
    }
}

fn check(a: &App) {
    assert!(a.tabs.is_empty() || a.active < a.tabs.len());
    for tab in &a.tabs {
        assert!(tab.root.contains(tab.focus));
        assert!(tab.root.panes().iter().all(|id| *id == SETTINGS_PANE || a.panes.contains_key(id)));
    }
}

fn waits_for_the_platform(a: &App) -> bool {
    a.pane_profile_probe.is_some() || a.panes.keys().any(|&id| a.pane_connecting(id))
        || a.all_tabs().any(|tab| matches!(tab.command_watch, crate::close::CommandWatch::Polling { .. }))
}

struct Trace(u64, Vec<String>);

impl Drop for Trace {
    fn drop(&mut self) {
        if std::thread::panicking() { eprintln!("seed {}: {}", self.0, self.1.join(" | ")); }
    }
}

#[test]
fn random_event_sequences_keep_the_window_consistent_and_come_to_rest() {
    let actions: Vec<Action> = Action::all().collect();
    for seed in 1..=8_u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (mut a, mut gfx) = app();
        a.open_default_tab();
        let mut trace = Trace(seed, Vec::new());
        for _ in 0..200 {
            let note = step(&mut a, &mut random, &actions);
            trace.1.push(note);
            a.take_effects();
            if random.below(3) == 0 {
                a.frame(&mut gfx, false);
                a.take_effects();
                check(&a);
                assert!(gfx.dl.instances.iter().all(|i| i.rect.iter().all(|v| v.is_finite())));
            }
        }
        let mut now = a.clock() + Duration::from_secs(3600);
        for _ in 0..12 {
            a.on_timer_at(now);
            a.frame_at(&mut gfx, false, now);
            a.take_effects();
            now += Duration::from_millis(1500);
        }
        check(&a);
        assert!(!a.motion || waits_for_the_platform(&a));
    }
}
