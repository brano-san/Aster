use crate::gfx::Mono;
use crate::runner::{Bench, Scale, Work};
use crate::vt::screen;
use aster_core::app::{App, Effect, Shared};
use aster_core::config::{Animations, Config};
use aster_core::input::{Event, Key, Mods, MouseButton};
use aster_core::keymap::Action;
use aster_core::keys::{encode_key, encode_mouse, MouseAction};
use aster_core::overlay::{Overlay, OverlayKind, Pick};
use aster_core::profile::Profile;
use aster_gfx::text::Gfx;
use aster_vt::{Size, TermMode};
use std::fmt::Write;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Duration;

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("core/frame_full", |s| frame(s, Frame::Full)),
        Bench::new("core/frame_steady", |s| frame(s, Frame::Steady)),
        Bench::new("core/key_frame", |s| frame(s, Frame::Key)),
        Bench::new("core/frame_search", |s| frame(s, Frame::Search)),
        Bench::new("core/frame_panes", |s| frame(s, Frame::Panes)),
        Bench::new("core/encode_key", |_| Work::new(|| {
            encode_key(black_box(Key::Up), Mods { ctrl: true, ..Mods::NONE }, TermMode::empty()).unwrap()
        })),
        Bench::new("core/encode_mouse", |_| Work::new(|| {
            encode_mouse(black_box(MouseAction::Motion(Some(MouseButton::Left))), 111, 32, Mods::NONE, TermMode::SGR_MOUSE | TermMode::MOUSE_DRAG).unwrap()
        })),
        Bench::new("core/fuzzy_commands", |s| fuzzy(s, OverlayKind::Commands)),
        Bench::new("core/fuzzy_profiles", |s| fuzzy(s, OverlayKind::Profiles)),
        Bench::new("core/config_parse", config),
    ]
}

#[derive(Clone, Copy, PartialEq)]
enum Frame { Full, Steady, Key, Search, Panes }

struct Scene {
    app: App,
    gfx: Gfx<Mono>,
    screens: Vec<(Shared, String)>,
}

impl Scene {
    fn new(scale: Scale, kind: Frame) -> Self {
        let mut config = Config::default();
        config.appearance.animations = Animations::Off;
        config.terminal.cursor_blink = false;
        config.window.columns = scale.pick(120, 64) as u16;
        config.window.rows = scale.pick(40, 16) as u16;
        let size = Size::new(config.window.columns.into(), config.window.rows.into());
        let profile = Profile::new("local:bench", "Bench", "shell", &[]);
        let mut app = App::new(config, vec![profile.clone()], true, None, Arc::new(|| {}));
        let mut gfx = Gfx::new(Mono, 1024);
        app.set_viewport(1000, 700, 1.0);
        app.open_tab(profile);
        app.on_event(Event::Focus(true));
        let (w, h) = app.initial_client_size(&mut gfx).unwrap();
        app.set_viewport(w, h, 1.0);
        let mut terminals = vec![app.focused_terminal().unwrap()];
        if kind == Frame::Panes {
            for action in [Action::SplitRight, Action::SplitBottom] {
                app.run(action);
                terminals.push(app.focused_terminal().unwrap());
            }
        }
        app.frame(&mut gfx, false);
        app.take_effects();
        if kind != Frame::Panes { assert_eq!(terminals[0].lock().size(), size); }
        let screens = terminals.into_iter().map(|term| {
            let text = screen(term.lock().size());
            (term, text)
        }).collect();
        let mut scene = Self { app, gfx, screens };
        scene.repaint();
        if kind == Frame::Search { scene.search(); }
        scene.draw();
        assert!(!scene.gfx.dl.instances.is_empty());
        scene
    }

    fn search(&mut self) {
        self.app.open_search();
        for c in "task".chars() { self.app.on_event(Event::Char(c)); }
        std::thread::sleep(Duration::from_millis(110));
        self.app.on_timer();
        let request = self.app.take_effects().into_iter().find_map(|effect| match effect {
            Effect::SearchPane(request) => Some(request),
            _ => None,
        }).unwrap();
        request.run(|id, update| self.app.pane_search_update(id, update));
        assert!(self.screens[0].0.lock().search_status().unwrap().count > 0);
    }

    fn repaint(&mut self) {
        for (term, text) in &self.screens { term.lock().feed(text.as_bytes()); }
    }

    fn draw(&mut self) {
        self.app.frame(&mut self.gfx, false);
        black_box(&self.gfx.dl.instances);
        self.gfx.uploads.clear();
        black_box(self.app.take_effects());
    }
}

fn frame(scale: Scale, kind: Frame) -> Work {
    let mut scene = Scene::new(scale, kind);
    match kind {
        Frame::Full | Frame::Panes => Work::prepared(scene, Scene::repaint, Scene::draw),
        Frame::Steady | Frame::Search => Work::new(move || scene.draw()),
        Frame::Key => Work::new(move || {
            scene.app.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: true });
            let effects = scene.app.take_effects();
            assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if !bytes.is_empty())));
            black_box(effects);
            scene.draw();
        }),
    }
}

fn fuzzy(scale: Scale, kind: OverlayKind) -> Work {
    let names = match kind {
        OverlayKind::Commands => ["Split pane right", "Open project", "Select profile", "Search session"],
        _ => ["Server production", "Development", "Storage primary", "Local session"],
    };
    let items = (0..scale.pick(4096, 32)).map(|i| {
        let mut pick = Pick::default();
        pick.label = format!("{} {i:04}", names[i % names.len()]);
        pick.group = format!("Group {}", i % 16);
        pick.value = format!("entry.{i}");
        pick
    }).collect();
    let mut overlay = Overlay::new(kind, items);
    Work::new(move || {
        overlay.set_query(black_box("sp0"));
        assert!(!overlay.shown.is_empty());
        black_box(&overlay.shown);
    })
}

fn config(scale: Scale) -> Work {
    let count = scale.pick(512, 4);
    let mut text = String::new();
    for i in 0..count {
        writeln!(text, "[[profiles]]\nname = 'Node {i}'\ncommand = 'shell'\nargs = ['--node', '{i}']\ncwd = '/work/{i}'").unwrap();
    }
    assert_eq!(Config::parse(&text).unwrap().profiles.len(), count);
    Work::new(move || Config::parse(black_box(&text)).unwrap())
}
