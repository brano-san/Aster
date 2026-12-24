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

fn history_compact(scale: Scale) -> Work {
    use aster_core::command_history::{write_jsonl, Entry};
    struct Output(usize);
    impl std::io::Write for Output {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0 += black_box(data).len();
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let rows = vec![Entry {
        command: aster_vt::CompletedCommand { text: "x".repeat(16384), exit: Some(0), timing: Default::default() },
        profile: "local".into(),
        host: None,
    }; scale.pick(256, 2)];
    let bytes = rows.len() * 16384;
    Work::new(move || {
        let mut output = Output(0);
        write_jsonl(&mut output, &rows).unwrap();
        output.0
    }).throughput(bytes)
}

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("core/history_compact", history_compact),
        Bench::new("core/large_field_search", |scale| large_field(scale, true)),
        Bench::new("core/large_field_palette", |scale| large_field(scale, false)),
        Bench::new("core/palette_filter", palette_filter),
        Bench::new("core/broadcast_short", |scale| broadcast(scale, false)),
        Bench::new("core/matched_picks_shared", matched_picks_shared),
        Bench::new("core/frame_decorations", frame_decorations),
        Bench::new("core/frame_long_link", frame_long_link),
        Bench::new("core/search_large_selection", search_large_selection),
        Bench::new("core/copy_masked_runs", copy_masked_runs),
        Bench::new("core/mask_steady", mask_steady),
        Bench::new("core/mask_prepare", mask_prepare),
        Bench::new("core/frame_beam", frame_beam),
        Bench::new("core/mask_tooltip_long", mask_tooltip_long),
        Bench::new("core/mask_stream_dense", mask_stream_dense),
        Bench::new("core/frame_fence_label", frame_fence_label),
        Bench::new("core/highlight_one_row", highlight_one_row),
        Bench::new("core/inspect_command", inspect_command),
        Bench::new("core/viewer_resident_rgba", viewer_resident_rgba),
        Bench::new("core/archive_reveal", archive_reveal),
        Bench::new("core/frame_full", |s| frame(s, Frame::Full)),
        Bench::new("core/frame_steady", |s| frame(s, Frame::Steady)),
        Bench::new("core/frame_one_changed_row", frame_one_changed_row),
        Bench::new("core/row_atlas_retry", row_atlas_retry),
        Bench::new("core/frame_bracket_history", |s| frame_bracket_history(s, false)),
        Bench::new("core/frame_bracket_history_cold", |s| frame_bracket_history(s, true)),
        Bench::new("core/key_frame", |s| frame(s, Frame::Key)),
        Bench::new("core/key_frame_recycled", |s| frame(s, Frame::Recycled)),
        Bench::new("core/settings_move_plain", settings_move_plain),
        Bench::new("core/mask_prepare_growing", |s| mask_growing(s, false)),
        Bench::new("core/mask_screen_growing", |s| mask_growing(s, true)),
        Bench::new("core/mask_log_visit", mask_log_visit),
        Bench::new("core/mask_log_raw", |s| mask_log(s, true)),
        Bench::new("core/mask_log_text", |s| mask_log(s, false)),
        Bench::new("core/palette_edit", palette_edit),
        Bench::new("core/import_duplicate_settings", import_duplicate_settings),
        Bench::new("core/frame_search", |s| frame(s, Frame::Search)),
        Bench::new("core/frame_panes", |s| frame(s, Frame::Panes)),
        Bench::new("core/frame_panes_static_neighbor", frame_panes_static_neighbor),
        Bench::new("core/encode_key", |_| Work::new(|| {
            encode_key(black_box(Key::Up), Mods { ctrl: true, ..Mods::NONE }, TermMode::empty()).unwrap()
        })),
        Bench::new("core/encode_mouse", |_| Work::new(|| {
            encode_mouse(black_box(MouseAction::Motion(Some(MouseButton::Left))), 111, 32, Mods::NONE, TermMode::SGR_MOUSE | TermMode::MOUSE_DRAG).unwrap()
        })),
        Bench::new("core/fuzzy_commands", |s| fuzzy(s, OverlayKind::Commands)),
        Bench::new("core/fuzzy_profiles", |s| fuzzy(s, OverlayKind::Profiles)),
        Bench::new("core/config_parse", config),
        Bench::new("core/wire_watch", watch_appends),
        Bench::new("core/wire_repeat", |s| search_request(s, false, false)),
        Bench::new("core/wire_command", |s| search_request(s, true, false)),
        Bench::new("core/wire_masked_command", |s| search_request(s, true, true)),
        Bench::new("core/watch_dense", watch_dense),
        Bench::new("core/highlight_dense", highlight_dense),
        Bench::new("core/frame_scroll", frame_scroll),
        Bench::new("core/settings_config", settings_config),
        Bench::new("core/wake_panes", wake_panes),
        Bench::new("core/drain_mixed_events", drain_mixed_events),
        Bench::new("core/quick_select", quick_select),
        Bench::new("core/plain_viewer_short_lines", plain_viewer_short_lines),
        Bench::new("core/open_window", open_window),
        Bench::new("core/files_listing", files_listing),
        Bench::new("core/files_batch", files_batch),
        Bench::new("core/mask_dense_window", mask_dense_window),
        Bench::new("core/quick_paths", quick_paths),
        Bench::new("core/accessible_selected", accessible_selected),
        Bench::new("core/archive_mask_dense", archive_mask_dense),
        Bench::new("core/archive_mask_overlap", archive_mask_overlap),
        Bench::new("core/reimport_profiles", reimport_profiles),
        Bench::new("core/table_activation", table_activation),
        Bench::new("core/palette_reopen", palette_reopen),
        Bench::new("core/editor_prefix_dense", editor_prefix_dense),
        Bench::new("core/editor_prefix_pairs", editor_prefix_pairs),
        Bench::new("core/editor_prefix_regular", editor_prefix_regular),
        Bench::new("core/frame_images_single", frame_images_single),
        Bench::new("core/frame_images_many", frame_images_many),
        Bench::new("core/mask_wrap", mask_wrap),
        Bench::new("core/accessible_scroll", accessible_scroll),
        Bench::new("core/config_wheel", config_wheel),
        Bench::new("core/import_profiles", import_profiles),
        Bench::new("core/local_links", local_links),
        Bench::new("core/tab_mru", tab_mru),
        Bench::new("core/release_notes", release_notes),
        Bench::new("core/key_bindings", key_bindings),
        Bench::new("core/files_frame", files_frame),
        Bench::new("core/jump_highlight", jump_highlight),
        Bench::new("core/copy_repeat", copy_repeat),
        Bench::new("core/buffer_view", buffer_view),
        Bench::new("core/session_masked", session_masked),
        Bench::new("core/cli_tail", cli_tail),
        Bench::new("core/config_typing", config_typing),
        Bench::new("core/config_receive_windows", config_receive_windows),
        Bench::new("core/scheme_import_duplicates", scheme_import_duplicates),
        Bench::new("core/overview_live", overview_live),
        Bench::new("core/overview_32", overview_32),
        Bench::new("core/row_changes", row_changes),
        Bench::new("core/frame_upload_cold", |scale| upload(scale, true)),
        Bench::new("core/frame_upload_many_cold", |scale| upload_many(scale, true)),
        Bench::new("core/frame_upload_many_warm", |scale| upload_many(scale, false)),
        Bench::new("core/frame_upload_warm", |scale| upload(scale, false)),
        Bench::new("core/frame_dialogs", frame_dialogs),
        Bench::new("core/overview_motion", overview_motion),
        Bench::new("core/pane_layout", pane_layout),
        Bench::new("core/settings_filter", settings_filter),
        Bench::new("core/broadcast_paste", broadcast_paste),
        Bench::new("core/extension_list", extension_list),
        Bench::new("core/shortcut_nav", shortcut_nav),
        Bench::new("core/editor_tail", editor_tail),
        Bench::new("core/files_filter", files_filter),
        Bench::new("core/bookmarks", bookmarks),
        Bench::new("core/history_filter", history_filter),
        Bench::new("core/workspace_rows", workspace_rows),
        Bench::new("core/frame_background", frame_background),
        Bench::new("core/link_hover", link_hover),
        Bench::new("core/fuzzy_paths", fuzzy_paths),
        Bench::new("core/fuzzy_long", fuzzy_long),
        Bench::new("core/fuzzy_max", |s| {
            let text = "a".repeat(s.pick(1024, 32));
            Work::new(move || aster_core::fuzzy::fuzzy(black_box(&text), black_box(&text)))
        }),
        Bench::new("core/dense_ranges", dense_ranges),
    ]
}

#[derive(Clone, Copy, PartialEq)]
enum Frame { Full, Steady, Key, Recycled, Search, Panes }

struct Scene {
    app: App,
    gfx: Gfx<Mono>,
    screens: Vec<(Shared, String)>,
}

pub fn window(config: Config, wake: aster_core::app::Wake) -> (App, Gfx<Mono>, (u32, u32)) {
    let profile = Profile::new("local:bench", "Bench", "shell", &[]);
    let mut app = App::new(config, vec![profile.clone()], true, None, wake);
    let mut gfx = Gfx::new(Mono, 1024);
    app.set_viewport(1000, 700, 1.0);
    app.open_tab(profile);
    app.on_event(Event::Focus(true));
    let (w, h) = app.initial_client_size(&mut gfx).unwrap();
    app.set_viewport(w, h, 1.0);
    (app, gfx, (w, h))
}

impl Scene {
    fn new(scale: Scale, kind: Frame) -> Self {
        let mut config = Config::default();
        config.appearance.animations = Animations::Off;
        config.terminal.cursor_blink = false;
        config.window.columns = scale.pick(120, 64) as u16;
        config.window.rows = scale.pick(40, 16) as u16;
        let size = Size::new(config.window.columns.into(), config.window.rows.into());
        let (mut app, mut gfx, _) = window(config, Arc::new(|| {}));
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

fn frame_panes_static_neighbor(scale: Scale) -> Work {
    let mut config = Config::default();
    config.appearance.animations = Animations::Off;
    config.terminal.ligatures = false;
    config.terminal.padding_left = 0.0;
    config.terminal.padding_right = 0.0;
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::Off;
    config.window.columns = scale.pick(240, 80) as u16;
    config.window.rows = scale.pick(40, 16) as u16;
    let size = Size::new(usize::from(config.window.columns) / 2, config.window.rows.into());
    let (mut app, gfx, (w, h)) = window(config, Arc::new(|| {}));
    app.set_viewport(w + 1, h, 1.0);
    let neighbor = app.focused_terminal().unwrap();
    app.run(Action::SplitRight);
    let focused = app.focused_terminal().unwrap();
    let mut scene = Scene { app, gfx, screens: vec![(focused.clone(), screen(size))] };
    scene.draw();
    for terminal in [neighbor, focused] {
        let mut term = terminal.lock();
        assert_eq!(term.size(), size);
        term.feed(b"\x1b[?1049h\x1b[?25l");
        term.feed(scene.screens[0].1.as_bytes());
    }
    scene.draw();
    Work::prepared(scene, Scene::repaint, Scene::draw)
}

fn frame(scale: Scale, kind: Frame) -> Work {
    let mut scene = Scene::new(scale, kind);
    match kind {
        Frame::Full | Frame::Panes => Work::prepared(scene, Scene::repaint, Scene::draw),
        Frame::Steady | Frame::Search => Work::new(move || scene.draw()),
        Frame::Key | Frame::Recycled => Work::new(move || {
            scene.app.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: true });
            let mut effects = scene.app.take_effects();
            assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if !bytes.is_empty())));
            black_box(&effects);
            if kind == Frame::Recycled {
                effects.clear();
                scene.app.recycle_effects(effects);
            } else { drop(effects); }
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

fn highlight_rule(pattern: &str, collect: bool) -> aster_core::highlights::HighlightRule {
    aster_core::highlights::HighlightRule { pattern: pattern.into(), color: "#cc9966".into(), collect, notify: false }
}

fn search_window(mut config: Config) -> App {
    config.window.columns = 120;
    config.window.rows = 40;
    window(config, Arc::new(|| {})).0
}

fn watch_appends(scale: Scale) -> Work {
    let config = Config { highlights: vec![highlight_rule("marker", true)], ..Default::default() };
    let app = search_window(config);
    let terminal = app.focused_terminal().unwrap();
    let data = "x\x1b]8;;\x07".repeat(scale.pick(8192, 32)) + "marker\r\n";
    let len = data.len();
    Work::new(move || {
        let mut vt = terminal.lock();
        for part in data.as_bytes().chunks(8192) { vt.feed(part); }
        assert!(vt.collected_lines().next_back().unwrap().text.ends_with("marker"));
    }).throughput(len)
}

fn search_request(scale: Scale, command: bool, masked: bool) -> Work {
    let mut config = Config::default();
    config.terminal.search_options.regex = true;
    if masked { config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies; }
    let app = search_window(config);
    let terminal = app.focused_terminal().unwrap();
    if command {
        let mut vt = terminal.lock();
        vt.resize(Size::new(2048, 10));
        vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07emit\r\n\x1b]133;C\x07");
        vt.feed("match ".repeat(scale.pick(320, 16)).as_bytes());
        vt.feed(b"\r\n\x1b]133;D;0\x07");
    } else {
        terminal.lock().feed(&vec![b'a'; scale.pick(400_000, 256)]);
    }
    Work::prepared((app, None), move |(app, work)| {
        if command {
            app.run(Action::CommandHistory);
            app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
            app.paste("match".into());
        } else {
            app.open_search();
            app.paste("a+".into());
        }
        std::thread::sleep(Duration::from_millis(110));
        app.on_timer();
        *work = app.take_effects().into_iter().find(|e| matches!(e, Effect::SearchPane(_) | Effect::SearchSessions(_)));
        assert_eq!(matches!(work, Some(Effect::SearchSessions(_))), command);
    }, |(app, work)| {
        match work.take().unwrap() {
            Effect::SearchPane(request) => {
                request.run(|_, update| { black_box(update); });
                app.close_search();
            }
            Effect::SearchSessions(request) => {
                black_box(request.run().unwrap());
                app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
            }
            _ => unreachable!(),
        }
    })
}

fn watch_dense(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.highlights = vec![highlight_rule(".", true); scale.pick(16, 2)];
    scene.app.set_config(config);
    let term = scene.screens[0].0.clone();
    term.lock().feed(b"\x1b[2J\x1b[H");
    let line = "x".repeat(scale.pick(60 * 1024, 512)) + "\r\n";
    let len = line.len();
    Work::new(move || {
        let mut t = term.lock();
        t.feed(black_box(line.as_bytes()));
        assert_eq!(t.collected_lines().count(), 1000);
    }).throughput(len)
}

fn highlight_dense(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.highlights = ["a", "aa", "."].map(|pattern| highlight_rule(pattern, false)).into();
    scene.app.set_config(config);
    let cols = scene.screens[0].0.lock().size().cols;
    let rows = scene.screens[0].0.lock().size().rows;
    scene.screens[0].1 = format!("\x1b[H{}", "a".repeat(cols * rows));
    Work::prepared(scene, Scene::repaint, Scene::draw)
}

fn frame_scroll(scale: Scale) -> Work {
    let scene = Scene::new(scale, Frame::Steady);
    scene.screens[0].0.lock().feed("abcdefghijklmnopqrstuvwxyz0123456789\r\n".repeat(90).as_bytes());
    let mut delta = 1;
    Work::prepared(scene, move |scene| {
        scene.screens[0].0.lock().scroll(aster_vt::Scroll::Delta(delta));
        delta = -delta;
    }, Scene::draw)
}

fn settings_config(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.profiles = (0..scale.pick(1000, 4)).map(|i| Profile::new(&format!("node{i}"), "Server", "shell", &[])).collect();
    config.vault.sealed = "x".repeat(scale.pick(1024 * 1024, 16));
    scene.app.set_config(config);
    scene.app.run(Action::from_id("settings-tab.window").unwrap());
    scene.draw();
    Work::new(move || scene.draw())
}

fn drain_mixed_events(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.woken();
    scene.app.take_effects();
    let events = b"\x1b]2;build\x07\x1b[5n".repeat(128);
    Work::prepared(scene, move |scene| scene.screens[0].0.lock().feed(&events), |scene| {
        scene.app.woken();
        let mut effects = scene.app.take_effects();
        assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Write { .. })).count(), 128);
        effects.clear();
        scene.app.recycle_effects(effects);
    })
}

fn wake_panes(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for i in 1..scale.pick(64, 3) {
        scene.app.open_tab(Profile::new(&format!("local:{i}"), "Idle", "shell", &[]));
    }
    scene.draw();
    let term = scene.app.focused_terminal().unwrap();
    scene.app.woken();
    Work::prepared(scene, move |_| term.lock().feed(b"\rwork"), |scene| {
        scene.app.woken();
        black_box(scene.app.take_effects());
    })
}

fn quick_select(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.quick_select.patterns = vec![".".into()];
    scene.app.set_config(config);
    let mut term = scene.screens[0].0.lock();
    term.resize(Size::new(240, 60));
    term.feed(format!("\x1b[H\x1b[2J{}]", "[".repeat(scale.pick(12_000, 32))).as_bytes());
    drop(term);
    Work::prepared(scene, |scene| {
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        scene.app.take_effects();
    }, |scene| {
        scene.app.run(Action::QuickSelect);
        black_box(&scene.app);
    })
}

fn plain_viewer_short_lines(scale: Scale) -> Work {
    let text = "x\n".repeat(scale.pick(4 * 1024 * 1024, 40));
    let bytes = text.len();
    Work::new(move || aster_core::file_viewer::Document::from_text(black_box(text.clone()), false)).throughput(bytes)
}

fn dense_ranges(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["b".to_owned()];
    scene.app.set_config(config);
    scene.app.open_search();
    let size = scene.screens[0].0.lock().size();
    scene.screens[0].1 = format!("\x1b[H{}", "ab".repeat(size.cols * size.rows / 2));
    Work::prepared(scene, |scene| {
        scene.repaint();
        let mut term = scene.screens[0].0.lock();
        term.set_search("a", Default::default()).unwrap();
        assert!(term.search_status().unwrap().count > 0);
    }, Scene::draw)
}

fn link_hover(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let (_, h) = scene.app.initial_client_size(&mut scene.gfx).unwrap();
    let y = h as f32 - 40.0;
    let size = scene.screens[0].0.lock().size();
    let text = format!("\x1b[H\x1b[0m{}", format!("https://example.test/{} \r\n", "a".repeat(size.cols - 23)).repeat(size.rows - 1));
    scene.screens[0].0.lock().feed(text.as_bytes());
    scene.draw();
    let (x, button) = (100.0, MouseButton::Left);
    scene.app.on_event(Event::MouseDown { x, y, button, clicks: 1 });
    scene.app.on_event(Event::MouseUp { x, y, button });
    assert!(scene.app.take_effects().iter().any(|e| matches!(e, Effect::Open(url) if url.starts_with("https://example.test/"))));
    Work::prepared(scene, |scene| scene.screens[0].0.lock().feed(b"\rX"), move |scene| {
        for col in 4..52 { scene.app.on_event(Event::MouseMove { x: col as f32 * 8.0, y }); }
        black_box(scene.app.take_effects());
    })
}

fn fuzzy_paths(scale: Scale) -> Work {
    let paths: Vec<_> = (0..scale.pick(200_000, 32)).map(|n| format!("src/core/{n:087}")).collect();
    Work::new(move || {
        let query = aster_core::fuzzy::Query::new("srccore/");
        paths.iter().filter_map(|path| query.score(black_box(path))).map(i64::from).sum::<i64>()
    })
}

fn fuzzy_long(scale: Scale) -> Work {
    let text = "a".repeat(scale.pick(1024, 32));
    let query = "a".repeat(scale.pick(128, 4));
    Work::new(move || aster_core::fuzzy::fuzzy(black_box(&query), black_box(&text)))
}

fn open_window(_: Scale) -> Work {
    Work::new(|| App::new(Config::default(), vec![], true, None, Arc::new(|| {})))
}

fn frame_background(scale: Scale) -> Work {
    let scene = Scene::new(scale, Frame::Steady);
    let columns = scene.screens[0].0.lock().size().cols;
    let line = format!("\x1b[44m{}\x1b[0m\r\n", " ".repeat(columns));
    scene.screens[0].0.lock().feed(line.repeat(96).as_bytes());
    let mut delta = 1;
    Work::prepared(scene, move |scene| {
        scene.screens[0].0.lock().scroll(aster_vt::Scroll::Delta(delta));
        delta = -delta;
    }, Scene::draw)
}

fn bookmarks(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.terminal.scrollback_lines = 32_000;
    scene.app.set_config(config);
    let line = b"\x1b]133;A\x07$ \x1b]133;B\x07build target\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07";
    scene.screens[0].0.lock().feed(&line.repeat(scale.pick(10_000, 20)));
    scene.app.run(Action::CommandHistory);
    let mark = Event::Key { key: Key::Char('B'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true };
    Work::new(move || {
        scene.app.on_event(mark.clone());
        black_box(scene.app.take_effects());
    })
}

fn history_filter(scale: Scale) -> Work {
    use aster_core::command_history::Entry;
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.run(Action::SearchCommandHistory);
    let request = scene.app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::ReadHistory(id) => Some(id),
        _ => None,
    }).unwrap();
    let entries = (0..scale.pick(10_000, 10)).map(|i| Entry {
        command: aster_vt::CompletedCommand {
            text: format!("build project library {i:098}"),
            exit: Some(0),
            timing: aster_vt::CommandTiming { started: 1_780_000_000 + i as u64, duration_ms: 10, cwd: Some("/work".into()) },
        },
        profile: "Local".into(),
        host: None,
    }).collect();
    scene.app.history_loaded(request, Ok(entries));
    scene.app.paste("build project librar".into());
    Work::new(move || {
        scene.app.on_event(Event::Char('y'));
        scene.app.on_event(Event::Key { key: Key::Backspace, mods: Mods::NONE, pressed: true });
        black_box(scene.app.take_effects());
    })
}

fn workspace_rows(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for space in 0..scale.pick(10, 2) {
        if space > 0 {
            scene.app.run(Action::NewWorkspace);
            scene.app.paste(format!("space{space}"));
            scene.app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        }
        for tab in 0..scale.pick(10, 2) {
            if tab > 0 { scene.app.open_tab(Profile::new("local:bench", "Bench", "shell", &[])); }
            scene.app.run(Action::SplitRight);
        }
    }
    scene.app.run(Action::ToggleWorkspacesPanel);
    scene.app.woken();
    scene.draw();
    Work::new(move || scene.draw())
}

fn files_filter(scale: Scale) -> Work {
    use aster_core::files::{FileEntry, FileReply, FileRequest};
    let mut profile = Profile::new("ssh:box", "Remote", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.set_viewport(1000, 700, 1.0);
    app.open_default_tab();
    app.ssh_event(app.cli_focused_id().unwrap(), aster_proto::ssh::SshEvent::Forwards(Vec::new()));
    app.run(Action::OpenFiles);
    let id = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Files { request: FileRequest::List { id, .. }, .. } => Some(id),
        _ => None,
    }).unwrap();
    let entries = (0..scale.pick(50_000, 50)).map(|i| FileEntry {
        name: format!("Отчёт-ABC-{i:032}"),
        dir: i % 11 == 0, link: false, size: i as u64, mode: None, modified: None,
    }).collect();
    app.files_reply(app.files_page().unwrap().pane, FileReply::Listing { id, path: "/".into(), entries });
    Work::new(move || {
        for c in "отчёт-ab".chars() { app.on_event(Event::Char(c)); }
        assert_eq!(app.files_page().unwrap().query, "отчёт-ab");
        for _ in 0..8 { app.on_event(Event::Key { key: Key::Backspace, mods: Mods::NONE, pressed: true }); }
        black_box(app.files_page().unwrap().rows());
    })
}

fn editor_tail(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.run(Action::PasteSpecial);
    scene.app.on_event(Event::Pasted(("x".repeat(79) + "\n").repeat(scale.pick(100_000, 100))));
    scene.draw();
    let mut up = true;
    Work::new(move || {
        scene.app.on_event(Event::Key { key: if up { Key::Up } else { Key::Down }, mods: Mods::NONE, pressed: true });
        up = !up;
        scene.draw();
    })
}

fn shortcut_nav(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.set_detected_profiles((0..scale.pick(1000, 3)).map(|k| Profile::new(&format!("local:{k}"), "Server", "shell", &[])).collect());
    scene.app.run(Action::from_id("settings-tab.shortcuts").unwrap());
    for _ in 0..10 { scene.app.on_event(Event::Key { key: Key::Down, mods: Mods::NONE, pressed: true }); }
    scene.draw();
    let mut up = false;
    Work::new(move || {
        scene.app.on_event(Event::Key { key: if up { Key::Up } else { Key::Down }, mods: Mods::NONE, pressed: true });
        up = !up;
        scene.draw();
    })
}

fn extension_list(scale: Scale) -> Work {
    use aster_core::extensions::{CatalogEntry, Reply};
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    let url = "https://example.test/catalog".to_owned();
    config.extensions.index_url.clone_from(&url);
    scene.app.set_config(config);
    scene.app.run(Action::from_id("settings-tab.extensions").unwrap());
    scene.app.on_event(Event::Key { key: Key::Right, mods: Mods::NONE, pressed: true });
    let entries = (0..scale.pick(2000, 10)).map(|i| CatalogEntry {
        id: format!("item-{i}"), name: format!("Item {i}"), version: "2".into(),
        author: "Sample".into(), description: "Test ".repeat(40), url: format!("https://example.test/item-{i}.zip"),
    }).collect();
    scene.app.extension_reply(Reply::Catalog { url, result: Ok(entries) });
    scene.app.on_event(Event::Char('t'));
    scene.draw();
    let mut down = true;
    Work::new(move || {
        scene.app.on_event(Event::Key { key: if down { Key::PageDown } else { Key::PageUp }, mods: Mods::NONE, pressed: true });
        down = !down;
        scene.draw();
    })
}

fn settings_filter(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.set_detected_profiles((0..scale.pick(5000, 3)).map(|k| Profile::new(&format!("local:{k}"), "Server", "shell", &[])).collect());
    scene.app.run(Action::from_id("settings-tab.extensions").unwrap());
    let mods = Mods { ctrl: true, ..Mods::NONE };
    Work::new(move || {
        for key in [Key::PageDown, Key::PageUp] {
            scene.app.on_event(Event::Key { key, mods, pressed: true });
        }
        black_box(scene.app.take_effects());
    })
}

fn broadcast_paste(scale: Scale) -> Work { broadcast(scale, true) }

fn broadcast(scale: Scale, streamed: bool) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let count = scale.pick(16, 2);
    let mut config = scene.app.config().clone();
    config.terminal.warn_on_multiline_paste = false;
    config.terminal.large_paste_warning_kib = 0;
    scene.app.set_config(config);
    for i in 0..count {
        if i > 0 { scene.app.open_tab(Profile::new(&format!("local:{i}"), "Bench", "shell", &[])); }
        if i % 2 == 0 { scene.app.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h"); }
        scene.draw();
    }
    scene.app.run(Action::BroadcastToAllTabs);
    let text = "sample\r\n".repeat(if streamed { scale.pick(1_048_576, 10_000) } else { scale.pick(7000, 100) });
    Work::prepared(scene, |scene| {
        scene.app.on_timer();
        scene.app.take_effects();
    }, move |scene| {
        scene.app.paste(text.clone());
        let effects = scene.app.take_effects();
        assert_eq!(effects.iter().filter(|e| if streamed { matches!(e, Effect::StreamPaste { .. }) } else { matches!(e, Effect::Write { .. }) }).count(), count);
        black_box(effects);
    })
}


fn overview_motion(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for _ in 1..scale.pick(32, 3) {
        scene.app.open_default_tab();
        scene.draw();
    }
    scene.app.run(Action::Overview);
    scene.draw();
    let mut x = 0.0;
    Work::new(move || {
        x = (x + 5.0) % 500.0;
        scene.app.on_event(Event::MouseMove { x, y: 120.0 });
        if scene.app.needs_redraw() { scene.draw(); }
        black_box(&scene.gfx.dl.instances);
    })
}

fn pane_layout(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for i in 1..scale.pick(40, 3) {
        scene.app.open_tab(Profile::new(&format!("local:{i}"), "Bench", "shell", &[]));
    }
    for i in 1..scale.pick(8, 2) {
        scene.app.run(if i % 2 == 0 { Action::SplitBottom } else { Action::SplitRight });
    }
    scene.draw();
    Work::new(move || scene.draw())
}


fn jump_highlight(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.highlights.push(highlight_rule("progress-[0-9]+", false));
    scene.app.set_config(config);
    let term = scene.app.focused_terminal().unwrap();
    term.lock().feed("progress-125\r\n".repeat(scale.pick(10_000, 30)).as_bytes());
    Work::prepared((scene, term), |(_, term)| term.lock().scroll(aster_vt::Scroll::Bottom), |(scene, term)| {
        scene.app.run(Action::PreviousHighlight);
        assert!(term.lock().display_offset() > 0);
    })
}

fn copy_repeat(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.focused_terminal().unwrap().lock().feed("needle found\r\n".repeat(scale.pick(5000, 30)).as_bytes());
    scene.app.run(Action::CopyMode);
    for c in "?needle".chars() { scene.app.on_event(Event::Char(c)); }
    scene.app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    Work::new(move || {
        for c in ['n', 'N'] { scene.app.on_event(Event::Char(c)); }
        black_box(scene.app.take_effects());
    })
}

fn buffer_view(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let term = scene.app.focused_terminal().unwrap();
    term.lock().feed(format!("{}\r\n", "a".repeat(110)).repeat(scale.pick(10_000, 30)).as_bytes());
    Work::new(move || {
        scene.app.run(Action::OpenBufferTab);
        assert!(!Arc::ptr_eq(&term, &scene.app.focused_terminal().unwrap()));
        scene.app.run(Action::CloseTab);
        assert!(Arc::ptr_eq(&term, &scene.app.focused_terminal().unwrap()));
        black_box(scene.app.take_effects());
    })
}

fn session_masked(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::CopiesAndExports;
    scene.app.set_config(config);
    let text = "\x1b]133;A\x07$ \x1b]133;B\x07build\x1b]133;C\x07\r\nresult\r\n\x1b]133;D;0\x07".repeat(scale.pick(500, 5));
    for i in 0..scale.pick(8, 1) {
        if i > 0 { scene.app.open_default_tab(); }
        scene.app.focused_terminal().unwrap().lock().feed(text.as_bytes());
    }
    Work::new(move || scene.app.snapshot())
}

fn cli_tail(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::CopiesAndExports;
    scene.app.set_config(config);
    let term = scene.app.focused_terminal().unwrap();
    term.lock().feed("sample line\r\n".repeat(scale.pick(20_000, 50)).as_bytes());
    term.lock().feed(b"last");
    Work::new(move || {
        let pane = scene.app.cli_panes().pop().unwrap();
        assert_eq!(pane.text(Some(1)), "last");
    })
}

fn config_typing(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut source = "version = 1\r\n".to_owned();
    for i in 0..scale.pick(512, 3) {
        write!(source, "[[profiles]]\r\nname = 'Node {i}'\r\ncommand = 'shell'\r\n").unwrap();
    }
    scene.app.set_config_path(Some("data/config.toml".into()));
    scene.app.set_config_editor_source(Ok(Some(source.clone())));
    scene.app.run(Action::Settings);
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    scene.app.on_event(Event::Key { key: Key::PageUp, mods: ctrl, pressed: true });
    scene.app.on_event(Event::Key { key: Key::F(6), mods: Mods::NONE, pressed: true });
    scene.app.take_effects();
    Work::prepared(scene, move |scene| scene.app.set_config_editor_source(Ok(Some(source.clone()))), move |scene| {
        for _ in 0..10 { scene.app.on_event(Event::Char(' ')); }
        scene.app.on_event(Event::Key { key: Key::Char('S'), mods: ctrl, pressed: true });
        let saved = scene.app.take_effects().into_iter().find_map(|effect| match effect {
            Effect::SaveRawConfig { text, .. } => Some(text),
            _ => None,
        }).unwrap();
        scene.app.config_editor_saved(saved);
    })
}


fn mask_wrap(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies;
    scene.app.set_config(config);
    let term = scene.app.focused_terminal().unwrap();
    term.lock().feed(format!("\x1b[2J\x1b[Htoken={}", "a".repeat(scale.pick(250_000, 2000))).as_bytes());
    scene.draw();
    let mut flip = false;
    Work::new(move || {
        flip = !flip;
        term.lock().feed(if flip { b"\x08b" } else { b"\x08a" });
        scene.draw();
    })
}

fn accessible_scroll(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let term = scene.app.focused_terminal().unwrap();
    let line = format!("{}\r\n", "a".repeat(scale.pick(119, 60)));
    term.lock().feed(line.repeat(scale.pick(15_000, 100)).as_bytes());
    scene.draw();
    let mut step = 1;
    Work::new(move || {
        term.lock().scroll(aster_vt::Scroll::Delta(step));
        step = -step;
        let tree = scene.app.accessibility_tree();
        assert!(tree.nodes.iter().any(|node| node.text.is_some()));
        black_box(tree);
    })
}

fn config_wheel(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for _ in 1..scale.pick(32, 2) { scene.app.open_default_tab(); }
    let mut config = scene.app.config().clone();
    config.profiles = (0..scale.pick(1000, 3)).map(|i| Profile::new(&format!("local:bench-{i}"), "Benchmark", "shell", &[])).collect();
    config.mouse.wheel_lines = 2;
    scene.app.set_config(config);
    let mut lines = 3_i64;
    Work::new(move || {
        let config = aster_core::settings::set(scene.app.config(), "mouse.wheel-lines", lines.into()).unwrap();
        scene.app.set_config(config);
        lines = 5 - lines;
        black_box(scene.app.take_effects());
    })
}

fn import_profiles(scale: Scale) -> Work {
    use aster_core::terminal_import::{Change, Preview, Reply};
    let count = scale.pick(500, 10);
    let profile = Profile::new("local:bench", "Bench", "shell", &[]);
    let prepare = move || {
        let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
        app.run(Action::ImportTerminalSettings);
        let id = app.take_effects().into_iter().find_map(|effect| match effect {
            Effect::TerminalImport { id, .. } => Some(id),
            _ => None,
        }).unwrap();
        let mut preview = Preview::default();
        for _ in 0..count { preview.add(Change::Profile(Box::new(profile.clone())), "local"); }
        app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
        app
    };
    prompted(scale, prepare, move |app| {
        app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        assert_eq!(app.config().profiles.len(), count);
        black_box(app.take_effects());
    })
}

fn local_links(scale: Scale) -> Work {
    let count = scale.pick(1000, 5);
    let text = "a.rs:1 b.rs:2 /work/a.rs:4 ".repeat(count);
    Work::new(move || {
        let links = aster_core::links::find_local_links(&text);
        assert_eq!(links.len(), count * 3);
        black_box(links);
    })
}

fn tab_mru(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for i in 1..scale.pick(500, 5) {
        scene.app.open_tab(Profile::new(&format!("local:{i}"), "Bench", "shell", &[]));
    }
    scene.app.take_effects();
    Work::new(move || {
        scene.app.run(Action::NextMruTab);
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        black_box(scene.app.take_effects());
    })
}

fn release_notes(scale: Scale) -> Work {
    use aster_core::update::{NoticeButton, Release, UpdateEvent};
    let mut scene = Scene::new(scale, Frame::Steady);
    let release = Release { version: "1.0".into(), notes: "Improved keyboard navigation and rendering of colored text inside the selected pane.\n".repeat(scale.pick(500, 35)), url: String::new(), signature: String::new() };
    scene.app.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release)) });
    scene.app.press_update(NoticeButton::Notes);
    scene.draw();
    assert!(scene.app.update_notice().unwrap().wrapped.len() >= 30);
    Work::new(move || scene.draw())
}

fn key_bindings(scale: Scale) -> Work {
    use aster_core::keymap::{Chord, Keymap};
    let mut defaults = Keymap::new(&Default::default());
    let keys: Vec<_> = (0..scale.pick(2000, 20)).map(|i| format!("Ctrl-{} Down", char::from_u32(0x4e00 + i as u32).unwrap())).collect();
    let mut large = Keymap::new(&[("split-right".to_owned(), keys)].into());
    let ordinary = Chord::parse("A").unwrap();
    let prefix = Chord::parse("Ctrl-一").unwrap();
    Work::new(move || {
        for _ in 0..100 {
            black_box(defaults.press(black_box(ordinary)));
            black_box(large.press(black_box(ordinary)));
        }
        black_box(large.press(prefix));
        black_box(large.press(ordinary));
    })
}

fn files_frame(scale: Scale) -> Work {
    use aster_core::files::{FileEntry, FileReply, FileRequest};
    let mut profile = Profile::new("ssh:box", "Remote", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.set_viewport(1100, 960, 1.0);
    app.open_default_tab();
    app.ssh_event(app.cli_focused_id().unwrap(), aster_proto::ssh::SshEvent::Forwards(Vec::new()));
    app.run(Action::OpenFiles);
    let id = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Files { request: FileRequest::List { id, .. }, .. } => Some(id),
        _ => None,
    }).unwrap();
    let entries = (0..scale.pick(30, 4)).map(|i| FileEntry {
        name: format!("Отчёт-ABC-{i:032}"),
        dir: false, link: false, size: i as u64, mode: Some(0o644), modified: Some(951782400),
    }).collect();
    app.files_reply(app.files_page().unwrap().pane, FileReply::Listing { id, path: "/".into(), entries });
    let mut gfx = Gfx::new(Mono, 1024);
    Work::new(move || {
        app.frame(&mut gfx, false);
        black_box(gfx.dl.instances.len());
        black_box(app.take_effects());
    })
}

fn frame_images_single(scale: Scale) -> Work {
    layered_images(scale, 1)
}

fn frame_images_many(scale: Scale) -> Work {
    layered_images(scale, 100)
}

fn layered_images(scale: Scale, count: usize) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    {
        let mut term = scene.screens[0].0.lock();
        term.feed(b"\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=3,z=-1,C=1;AQID\x1b\\");
        for i in 1..=count {
            term.feed(format!("\x1b_Ga=p,i=3,p={i},z=1,C=1\x1b\\").as_bytes());
        }
        assert_eq!(term.visible_images().count(), count + 1);
    }
    scene.draw();
    let mut shown = true;
    Work::prepared(scene, move |scene| {
        shown = !shown;
        scene.screens[0].0.lock().feed(if shown { b"\x1b[?25h" } else { b"\x1b[?25l" });
    }, Scene::draw)
}

fn editor_prefix_dense(scale: Scale) -> Work {
    editor_prefix(scale, "\n")
}

fn editor_prefix_pairs(scale: Scale) -> Work {
    editor_prefix(scale, "x\n")
}

fn editor_prefix_regular(scale: Scale) -> Work {
    editor_prefix(scale, &("x".repeat(79) + "\n"))
}

fn editor_prefix(scale: Scale, line: &str) -> Work {
    let source = line.repeat(scale.pick(8 * 1024 * 1024, 8192) / line.len());
    let scene = Scene::new(scale, Frame::Steady);
    Work::prepared((scene, String::new()), move |(scene, input)| {
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        scene.app.take_effects();
        input.clone_from(&source);
    }, |(scene, input)| {
        let ctrl = |key| Event::Key { key, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true };
        scene.app.run(Action::PasteSpecial);
        scene.app.on_event(Event::Pasted(std::mem::take(input)));
        scene.app.on_event(ctrl(Key::Home));
        scene.app.on_event(Event::Char('z'));
        scene.app.on_event(ctrl(Key::Char('Z')));
        scene.app.on_event(ctrl(Key::Char('Y')));
    })
}

fn table_activation(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    let mut table = aster_core::key_tables::KeyTable { one_shot: true, ..Default::default() };
    let mut keys: Vec<_> = (0..scale.pick(99, 10)).map(|i| char::from_u32(0x4e00 + i as u32).unwrap().to_string()).collect();
    keys.push("X".into());
    table.bindings.insert("toggle-read-only".into(), keys);
    config.key_tables.insert("sample".into(), table);
    scene.app.set_config(config);
    Work::new(move || {
        scene.app.run(Action::ActivateKeyTable("sample".into()));
        scene.app.on_event(Event::Key { key: Key::Char('X'), mods: Mods::NONE, pressed: true });
        scene.app.take_effects()
    })
}

fn palette_reopen(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    let keys = (0..scale.pick(2000, 20)).map(|i| format!("Ctrl-{} Down", char::from_u32(0x4e00 + i as u32).unwrap())).collect();
    config.hotkeys.insert("split-right".into(), keys);
    scene.app.set_config(config);
    Work::prepared(scene, |scene| {
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        scene.app.take_effects();
    }, |scene| scene.app.run(Action::CommandSelector))
}

fn prompted(scale: Scale, prepare: impl Fn() -> App + 'static, mut op: impl FnMut(&mut App) + 'static) -> Work {
    let stock = scale.pick(32, 1);
    let next = move |apps: &mut Vec<App>| {
        apps.pop();
        if apps.is_empty() {
            apps.extend((0..stock).map(|_| prepare()));
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
    };
    Work::prepared(Vec::new(), next, move |apps| op(apps.last_mut().unwrap()))
}

fn reimport_profiles(scale: Scale) -> Work {
    use aster_core::terminal_import::{Change, Preview, Reply};
    let count = scale.pick(500, 10);
    let mut config = Config::default();
    for index in 1..=count {
        let id = if index == 1 { "custom:bench".into() } else { format!("custom:bench-{index}") };
        config.profiles.push(Profile::new(&id, "Bench", "shell", &[]));
    }
    let prepare = move || {
        let mut app = App::new(config.clone(), Vec::new(), true, None, Arc::new(|| {}));
        app.run(Action::ImportTerminalSettings);
        let id = app.take_effects().into_iter().find_map(|effect| match effect {
            Effect::TerminalImport { id, .. } => Some(id),
            _ => None,
        }).unwrap();
        let mut preview = Preview::default();
        for _ in 0..count { preview.add(Change::Profile(Box::new(Profile::new("", "Bench", "shell", &[]))), "local"); }
        app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
        app
    };
    prompted(scale, prepare, move |app| {
        app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        assert_eq!(app.config().profiles.len(), count * 2);
        black_box(app.take_effects());
    })
}

fn archive_mask_dense(scale: Scale) -> Work {
    let source = vec![b'x'; scale.pick(1024 * 1024, 1024)];
    let patterns = aster_core::secret_mask::Patterns::compile(&["x".into()]).0;
    Work::new(move || patterns.write_redacted(source.as_slice(), std::io::sink()).unwrap())
}

fn archive_mask_overlap(scale: Scale) -> Work {
    let source = "xyx".repeat(scale.pick(250000, 256));
    let patterns = aster_core::secret_mask::Patterns::compile(&["xy".into(), "yx".into()]).0;
    Work::new(move || patterns.write_redacted(source.as_bytes(), std::io::sink()).unwrap())
}

fn accessible_selected(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let term = scene.app.focused_terminal().unwrap();
    let line = format!("{}\r\n", "a".repeat(scale.pick(119, 60)));
    term.lock().feed(line.repeat(scale.pick(15_000, 100)).as_bytes());
    scene.draw();
    let mut column = 2;
    Work::new(move || {
        let mut vt = term.lock();
        column = 5 - column;
        let point = |col| aster_vt::Point::new(aster_vt::Line(1), aster_vt::Column(col));
        vt.start_selection(aster_vt::SelectionType::Simple, point(0), aster_vt::Side::Left);
        vt.update_selection(point(column), aster_vt::Side::Right);
        drop(vt);
        let tree = scene.app.accessibility_tree();
        assert!(tree.nodes.iter().any(|node| node.text.as_ref().is_some_and(|text| text.selection.is_some())));
        black_box(tree);
    })
}

fn quick_paths(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.quick_select.patterns = Vec::new();
    scene.app.set_config(config);
    let mut term = scene.screens[0].0.lock();
    term.resize(Size::new(240, 60));
    term.feed(format!("\x1b[H\x1b[2J{}", "a.rs ".repeat(scale.pick(2400, 32))).as_bytes());
    drop(term);
    Work::prepared(scene, |scene| {
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        scene.app.take_effects();
    }, |scene| {
        scene.app.run(Action::QuickSelect);
        black_box(&scene.app);
    })
}

fn files_listing(scale: Scale) -> Work {
    use aster_core::files::{FileReply, FileRequest};
    let mut profile = Profile::new("ssh:box", "Remote", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.set_viewport(1000, 700, 1.0);
    app.open_default_tab();
    app.ssh_event(app.cli_focused_id().unwrap(), aster_proto::ssh::SshEvent::Forwards(Vec::new()));
    app.run(Action::OpenFiles);
    let pane = app.files_page().unwrap().pane;
    let entries: Vec<_> = (0..scale.pick(50_000, 50)).map(|i| aster_core::files::FileEntry {
        name: format!("Report-ABC-{i:016}"), dir: false, link: false, size: i as u64, mode: None, modified: None,
    }).collect();
    Work::new(move || {
        let id = app.take_effects().into_iter().find_map(|e| match e {
            Effect::Files { request: FileRequest::List { id, .. }, .. } => Some(id),
            _ => None,
        }).unwrap();
        app.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries: entries.clone() });
        assert_eq!(app.files_page().unwrap().rows(), entries.len());
        app.on_event(Event::Key { key: Key::F(5), mods: Mods::NONE, pressed: true });
    })
}

fn files_batch(scale: Scale) -> Work {
    use aster_core::files::{FileReply, FileRequest};
    let mut profile = Profile::new("ssh:box", "Remote", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.set_viewport(1000, 700, 1.0);
    app.open_default_tab();
    app.ssh_event(app.cli_focused_id().unwrap(), aster_proto::ssh::SshEvent::Forwards(Vec::new()));
    app.run(Action::OpenFiles);
    let pane = app.files_page().unwrap().pane;
    let id = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Files { request: FileRequest::List { id, .. }, .. } => Some(id),
        _ => None,
    }).unwrap();
    app.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries: vec![] });
    let paths: Vec<_> = (0..scale.pick(4096, 32)).map(|i| format!("/data/file-{i}")).collect();
    Work::new(move || {
        app.on_event(Event::DroppedFiles(paths.clone()));
        let mut count = 0;
        for effect in app.take_effects() {
            if let Effect::Files { request: FileRequest::Upload { id, .. }, .. } = effect {
                app.files_reply(pane, FileReply::Progress { id, done: 50, total: 100 });
                app.files_reply(pane, FileReply::Failed { id: Some(id), error: String::new() });
                count += 1;
            }
        }
        assert_eq!(count, paths.len());
    })
}

fn mask_dense_window(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["x".into()];
    scene.app.set_config(config);
    let term = scene.app.focused_terminal().unwrap();
    term.lock().feed("x".repeat(scale.pick(250_000, 2000)).as_bytes());
    scene.draw();
    let mut flip = false;
    Work::new(move || {
        flip = !flip;
        term.lock().feed(if flip { b"\x08y" } else { b"\x08x" });
        scene.draw();
    })
}

fn archive_reveal(scale: Scale) -> Work {
    let n = scale.pick(100_000, 32);
    let mut term = aster_vt::Terminal::new(Size::new(80, 2), aster_vt::Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    term.archive_limit(32);
    term.feed(format!("{}\r\n", "a".repeat(78)).repeat(n).as_bytes());
    let snapshot = term.archive_snapshot();
    Work::new(move || {
        let context = aster_core::archive_search::context(&snapshot, n - 10).unwrap();
        assert_eq!(context.lines().count(), 14);
        context
    })
}

fn viewer_resident_rgba(scale: Scale) -> Work {
    use aster_core::file_viewer::{Document, Source};
    let side = scale.pick(1024, 16) as u32;
    let image = Arc::new(Document::Image(aster_vt::bitmap::Bitmap {
        source_size: [side; 2], size: [side; 2], rgba: vec![255; 4 * (side * side) as usize],
    }));
    let scene = Scene::new(scale, Frame::Steady);
    Work::prepared(scene, move |scene| {
        if scene.app.tab_count() > 1 {
            scene.app.close_tab(1);
            scene.draw();
        }
        scene.app.file_view_loaded(Source::Local("image.png".into()), Ok(image.clone()), None, None);
        assert_eq!(scene.app.tab_count(), 2);
    }, Scene::draw)
}

fn inspect_command(scale: Scale) -> Work {
    let mut config = Config::default();
    config.terminal.scrollback_lines = 30_000;
    config.window.columns = 100;
    config.window.rows = 30;
    config.appearance.animations = Animations::Off;
    let (mut app, mut gfx, _) = window(config, Arc::new(|| {}));
    app.frame(&mut gfx, false);
    let terminal = app.focused_terminal().unwrap();
    let line = b"\x1b]133;A\x07$ \x1b]133;B\x07build\r\n\x1b]133;C\x07output\r\n\x1b]133;D;0\x07";
    terminal.lock().feed(&line.repeat(scale.pick(10_000, 10)));
    assert!(terminal.lock().command_history_len() >= 10);
    Work::prepared(app, |app| {
        if app.tab_count() > 1 { app.close_tab(1); }
        app.take_effects();
    }, |app| {
        app.run(Action::TerminalInspector);
        assert_eq!(app.tab_count(), 2);
    })
}

fn masked_scene(scale: Scale) -> Scene {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["x+".into()];
    config.terminal.copy_as_html = true;
    scene.app.set_config(config);
    let data = format!("\x1b[2J\x1b[H{}", "x".repeat(scale.pick(250_000, 1600)));
    scene.screens[0].0.lock().feed(data.as_bytes());
    scene.draw();
    scene
}

fn copy_masked_runs(scale: Scale) -> Work {
    let mut scene = masked_scene(scale);
    scene.screens[0].0.lock().select_all();
    let mut copy = move || {
        scene.app.run(Action::Copy);
        let effects = scene.app.take_effects();
        assert!(effects.iter().any(|e| matches!(e, Effect::SetClipboardHtml { text, .. } if text.contains("[redacted]") && !text.contains("xxx"))));
        black_box(effects);
    };
    copy();
    Work::new(copy)
}

fn mask_steady(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["task".into()];
    scene.app.set_config(config);
    scene.draw();
    Work::new(move || scene.draw())
}

fn mask_tooltip_long(scale: Scale) -> Work {
    let mut scene = masked_scene(scale);
    for _ in 0..scale.pick(10, 1) { scene.draw(); }
    let (_, h) = scene.app.initial_client_size(&mut scene.gfx).unwrap();
    scene.app.on_event(Event::MouseMove { x: 100.0, y: h as f32 * 0.6 });
    scene.app.on_event(Event::Modifiers(Mods { ctrl: true, ..Mods::NONE }));
    scene.app.run(Action::CopySecret);
    assert!(scene.app.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(value) if value.len() == scale.pick(250_000, 1600))));
    Work::new(move || scene.draw())
}

fn mask_stream_dense(scale: Scale) -> Work {
    let patterns = aster_core::secret_mask::Patterns::compile(&["x".into(), "x+".into()]).0;
    let input = "xxxxxxxx\x1b[0m".repeat(scale.pick(16_384, 128)).into_bytes();
    Work::prepared(input.clone(), move |bytes| bytes.copy_from_slice(&input), move |bytes| {
        patterns.mask_bytes(bytes);
        black_box(bytes);
    })
}

fn frame_fence_label(scale: Scale) -> Work {
    use aster_core::file_viewer::{Source, Document};
    let mut scene = Scene::new(scale, Frame::Steady);
    let text = format!("~~~{}\nprint\n~~~", "x".repeat(scale.pick(250_000, 200)));
    scene.app.file_view_loaded(Source::Local("notes.md".into()), Ok(Arc::new(Document::from_text(text, true))), None, None);
    Work::new(move || scene.draw())
}

fn highlight_one_row(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.highlights = ["task", "abc", "[0-9]+"].map(|pattern| highlight_rule(pattern, false)).into();
    scene.app.set_config(config);
    scene.draw();
    let mut flip = false;
    Work::prepared(scene, move |scene| {
        flip = !flip;
        scene.screens[0].0.lock().feed(if flip { b"\x1b[6;1Htask" } else { b"\x1b[6;1H1234" });
    }, Scene::draw)
}

fn matched_picks_shared(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.highlights = vec![highlight_rule("a", true)];
    scene.app.set_config(config);
    let term = scene.screens[0].0.clone();
    term.lock().feed(format!("\x1b[2J\x1b[H{}\r\n", "a".repeat(scale.pick(60 * 1024, 1024))).as_bytes());
    assert_eq!(term.lock().collected_lines().count(), 1000);
    Work::new(move || {
        scene.app.run(Action::ShowMatches);
        for c in "aaaaa".chars() { scene.app.on_event(Event::Char(c)); }
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        black_box(scene.app.take_effects());
    })
}

fn frame_decorations(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let size = scene.screens[0].0.lock().size();
    scene.screens[0].0.lock().feed(format!("\x1b[H\x1b[4;9m{}", "a".repeat(size.rows * size.cols)).as_bytes());
    scene.draw();
    Work::new(move || scene.draw())
}

fn frame_long_link(scale: Scale) -> Work {
    use aster_core::file_viewer::{Source, Document};
    let mut scene = Scene::new(scale, Frame::Steady);
    let text = format!("[link](https://example.test/{})", "x".repeat(scale.pick(1024 * 1024, 200)));
    scene.app.file_view_loaded(Source::Local("notes.md".into()), Ok(Arc::new(Document::from_text(text, true))), None, None);
    scene.draw();
    Work::new(move || scene.draw())
}

fn search_large_selection(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let term = scene.screens[0].0.clone();
    term.lock().feed("long line\r\n".repeat(scale.pick(8000, 100)).as_bytes());
    term.lock().select_all();
    Work::new(move || {
        scene.app.open_search();
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        black_box(scene.app.take_effects());
    })
}

fn large_field(scale: Scale, search: bool) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.set_primary_selection_enabled(true);
    if search { scene.app.open_search(); } else { scene.app.run(Action::CommandSelector); }
    scene.app.paste("x".repeat(scale.pick(128_000, 2048)));
    scene.app.on_event(Event::Key { key: Key::Char('A'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    scene.draw();
    Work::new(move || scene.draw())
}

fn palette_filter(scale: Scale) -> Work {
    let scene = Scene::new(scale, Frame::Steady);
    Work::prepared(scene, |scene| {
        scene.app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
        scene.app.run(Action::CommandSelector);
    }, |scene| {
        scene.app.on_event(Event::Char('s'));
        black_box(scene.app.take_effects());
    })
}

fn config_receive_windows(scale: Scale) -> Work {
    let mut windows = (0..scale.pick(8, 2)).map(|_| App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}))).collect::<Vec<_>>();
    let text = format!("version = 1\n#{}\n", "a".repeat(scale.pick(1024 * 1024, 1024)));
    let mut version = 0u64;
    Work::new(move || {
        version += 1;
        for app in &mut windows {
            app.set_config_editor_source(Ok(Some(format!("{text}#{version}"))));
        }
        black_box(&windows);
    })
}

fn scheme_import_duplicates(scale: Scale) -> Work {
    let count = scale.pick(256, 8);
    let colors = ["'#777777'"; 16].join(",");
    let text = format!("[[color-schemes]]\nname = 'Repeated'\nforeground = '#ffffff'\nbackground = '#222222'\ncolors = [{colors}]\n").repeat(count);
    let prepare = move || {
        let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
        app.import_scheme_files(vec![("source.toml".into(), Ok(text.clone()))]);
        app
    };
    prompted(scale, prepare, move |app| {
        app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        assert_eq!(app.config().color_schemes.len(), count);
        black_box(app.take_effects());
    })
}

fn overview_32(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    for _ in 1..32 {
        scene.app.open_default_tab();
        scene.draw();
        scene.app.focused_terminal().unwrap().lock().feed(scene.screens[0].1.as_bytes());
    }
    scene.app.run(Action::Overview);
    scene.draw();
    Work::prepared(scene, |scene| scene.screens[0].0.lock().feed(b"\rnext"), Scene::draw)
}

fn frame_one_changed_row(scale: Scale) -> Work {
    let mut config = Config::default();
    config.appearance.animations = Animations::Off;
    config.terminal.cursor_blink = false;
    config.window.columns = scale.pick(200, 64) as u16;
    config.window.rows = scale.pick(60, 16) as u16;
    let size = Size::new(config.window.columns.into(), config.window.rows.into());
    let (mut app, mut gfx, _) = window(config, Arc::new(|| {}));
    app.frame(&mut gfx, false);
    let term = app.focused_terminal().unwrap();
    assert_eq!(term.lock().size(), size);
    let line = "x".repeat(size.cols);
    for row in 1..=size.rows { term.lock().feed(format!("\x1b[{row};1H{line}").as_bytes()); }
    let mut scene = Scene { app, gfx, screens: Vec::new() };
    scene.draw();
    assert!(scene.gfx.dl.instances.len() >= size.cols * size.rows);
    let row = size.rows / 2;
    let mut count = 0;
    Work::prepared(scene, move |_| {
        count = (count + 1) % 1000;
        term.lock().feed(format!("\x1b[{row};1H{count:03}").as_bytes());
    }, Scene::draw)
}

fn row_changes(_: Scale) -> Work {
    let mut config = Config::default();
    config.terminal.ligatures = true;
    config.window.columns = 120;
    config.window.rows = 40;
    config.appearance.animations = Animations::Off;
    let (app, gfx, _) = window(config, Arc::new(|| {}));
    let term = app.focused_terminal().unwrap();
    let line = format!("\r{}", "e\u{301}=>".repeat(20));
    let mut scene = Scene { app, gfx, screens: vec![(term, line)] };
    scene.draw();
    Work::prepared(scene, Scene::repaint, Scene::draw)
}

fn frame_bracket_history(scale: Scale, cold: bool) -> Work {
    let history = scale.pick(25_000, 32);
    let mut config = Config::default();
    config.appearance.animations = Animations::Off;
    config.terminal.cursor_blink = false;
    config.terminal.scrollback_lines = history;
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::Off;
    config.window.columns = 120;
    config.window.rows = 80;
    let (app, gfx, _) = window(config, Arc::new(|| {}));
    let terminal = app.focused_terminal().unwrap();
    let mut scene = Scene { app, gfx, screens: vec![] };
    scene.draw();
    {
        let mut term = terminal.lock();
        assert_eq!(term.size(), Size::new(120, 80));
        term.feed(&b"x\r\n".repeat(history + 79));
        term.feed(b")");
        assert_eq!(term.history(), history);
        let point = term.viewport_point(79, 0);
        term.start_selection(aster_vt::SelectionType::Semantic, point, aster_vt::Side::Left);
        term.update_selection(point, aster_vt::Side::Left);
    }
    Work::prepared(scene, move |scene| {
        if cold { scene.gfx.reset_atlas(); }
    }, Scene::draw)
}

fn row_atlas_retry(_: Scale) -> Work {
    let mut config = Config::default();
    config.appearance.animations = Animations::Off;
    config.appearance.tab_bar = aster_core::config::TabBar::Never;
    config.terminal.ligatures = false;
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::Off;
    config.window.columns = 10;
    config.window.rows = 2;
    let (app, _, _) = window(config, Arc::new(|| {}));
    let terminal = app.focused_terminal().unwrap();
    let mut scene = Scene { app, gfx: Gfx::new(Mono, 32), screens: vec![] };
    scene.draw();
    let packet = format!("\x1b[H\x1b_Ga=T,f=24,s=31,v=31,i=1,C=1;{}\x1b\\", "AQID".repeat(31 * 31));
    terminal.lock().configure_images(true, 1);
    terminal.lock().feed(b"\x1b[?25lAAAAAAAAAA\r\nAAAAAAAAAA");
    Work::prepared(scene, move |scene| {
        scene.gfx.reset_atlas();
        terminal.lock().feed(packet.as_bytes());
        scene.draw();
        assert_eq!(terminal.lock().visible_images().count(), 1);
        terminal.lock().feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
    }, Scene::draw)
}

fn upload_many(scale: Scale, cold: bool) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.gfx = Gfx::new(Mono, 4096);
    let count = scale.pick(128, 4);
    let side = scale.pick(192, 8);
    let data = "AQID".repeat(side * side);
    {
        let mut term = scene.screens[0].0.lock();
        term.configure_images(true, 64);
        term.feed(b"\x1b[H");
        for id in 1..=count {
            term.feed(format!("\x1b_Ga=T,f=24,s={side},v={side},i={id},C=1;{data}\x1b\\").as_bytes());
        }
        assert_eq!(term.visible_images().map(|image| image.key).collect::<std::collections::HashSet<_>>().len(), count);
    }
    scene.draw();
    Work::prepared(scene, move |scene| {
        if cold { scene.gfx.reset_atlas(); }
    }, Scene::draw)
}

fn upload(scale: Scale, cold: bool) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.gfx = Gfx::new(Mono, 4096);
    {
        let mut term = scene.screens[0].0.lock();
        term.configure_images(true, 64);
        term.feed(b"\x1b[H\x1b_Ga=T,f=24,s=2048,v=2048,i=3,z=-1,C=1,m=1;AQID\x1b\\");
        let packet = format!("\x1b_Gm=1;{}\x1b\\", "AQID".repeat(1024));
        for _ in 1..4096 { term.feed(packet.as_bytes()); }
        term.feed(format!("\x1b_Gm=0;{}\x1b\\", "AQID".repeat(1023)).as_bytes());
        assert_eq!(term.visible_images().next().unwrap().bitmap.rgba.len(), 16 << 20);
    }
    scene.draw();
    Work::prepared(scene, move |scene| {
        if cold { scene.gfx = Gfx::new(Mono, 4096); }
        scene.screens[0].0.lock().feed(b"\rnext");
    }, Scene::draw)
}

fn overview_live(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Panes);
    scene.app.run(Action::Overview);
    let mut right = false;
    Work::new(move || {
        right = !right;
        scene.screens[0].0.lock().feed(b"\rnext");
        scene.app.on_event(Event::Key { key: if right { Key::Right } else { Key::Left }, mods: Mods::NONE, pressed: true });
        scene.draw();
    })
}

fn frame_dialogs(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.terminal.right_click = aster_core::config::RightClick::Menu;
    scene.app.set_config(config);
    scene.draw();
    scene.app.on_event(Event::MouseDown { x: 220.0, y: 170.0, button: MouseButton::Right, clicks: 1 });
    scene.draw();
    Work::new(move || scene.draw())
}

fn mask_prepare(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = aster_core::config::MaskSecrets::CopiesAndExports;
    scene.app.set_config(config);
    scene.screens[0].0.lock().feed(&vec![b'x'; scale.pick(500_000, 4096)]);
    scene.draw();
    Work::new(move || scene.draw())
}

fn frame_beam(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Panes);
    for (terminal, _) in &scene.screens {
        terminal.lock().feed(b"\x1b[6 q\x1b[H");
    }
    scene.draw();
    Work::new(move || scene.draw())
}

fn settings_move_plain(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.run(Action::Settings);
    scene.draw();
    Work::new(move || {
        for key in [Key::Down, Key::Up] {
            scene.app.on_event(Event::Key { key, mods: Mods::NONE, pressed: true });
            scene.draw();
        }
    })
}

fn mask_growing(scale: Scale, screen: bool) -> Work {
    use aster_core::config::MaskSecrets;
    let mut scene = Scene::new(scale, Frame::Steady);
    let mut config = scene.app.config().clone();
    config.privacy.mask_secrets = if screen { MaskSecrets::ScreenAndCopies } else { MaskSecrets::CopiesAndExports };
    scene.app.set_config(config);
    scene.screens[0].0.lock().feed(&vec![b'x'; scale.pick(500_000, 4096)]);
    scene.draw();
    Work::prepared(scene, |scene| scene.screens[0].0.lock().feed(b"x"), Scene::draw)
}

fn mask_log_visit(scale: Scale) -> Work {
    use aster_core::secret_mask::{Patterns, PemState};
    let patterns = Patterns::compile(&["x".into()]).0;
    let text = format!("\x1b[0m{}", "x.".repeat(scale.pick(524_286, 512)));
    Work::new(move || patterns.visit_stream_spans(&text, &mut PemState::default(), |span| { black_box(span); }))
}

fn mask_log(scale: Scale, raw: bool) -> Work {
    use aster_core::secret_mask::{Patterns, PemState};
    let patterns = Patterns::compile(&["x".into()]).0;
    let text = format!("\x1b[0m{}", "x.".repeat(scale.pick(524_286, 512)));
    Work::new(move || {
        if raw { black_box(patterns.stream_spans(&text, &mut PemState::default())); }
        else { black_box(patterns.redact_line(&text, &mut PemState::default())); }
    })
}

fn palette_edit(scale: Scale) -> Work {
    let mut scene = Scene::new(scale, Frame::Steady);
    scene.app.set_detected_profiles((0..scale.pick(5000, 5)).map(|k| Profile::new(&format!("local:{k}"), "Server", "shell", &[])).collect());
    scene.app.run(Action::CommandSelector);
    Work::new(move || {
        scene.app.on_event(Event::Char('s'));
        scene.app.on_event(Event::Key { key: Key::Backspace, mods: Mods::NONE, pressed: true });
        black_box(scene.app.take_effects());
    })
}

fn import_duplicate_settings(scale: Scale) -> Work {
    use aster_core::terminal_import::{Change, Preview, Reply};
    let count = scale.pick(200, 8);
    let prepare = move || {
        let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
        app.run(Action::ImportTerminalSettings);
        let id = app.take_effects().into_iter().find_map(|effect| match effect {
            Effect::TerminalImport { id, .. } => Some(id),
            _ => None,
        }).unwrap();
        let scheme = aster_core::terminal_import::default_scheme("duplicate");
        let mut preview = Preview::default();
        for _ in 0..count { preview.add(Change::Scheme(scheme.clone()), "local"); }
        app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
        app
    };
    prompted(scale, prepare, move |app| {
        app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        assert_eq!(app.config().color_schemes.len(), count);
    })
}
