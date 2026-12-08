use super::*;
use crate::config::Config;
use crate::input::Event;
use crate::keymap::Action as KeyAction;
use crate::profile::Profile;
use aster_gfx::text::{FontMetrics, FontStyle, Gfx, GlyphBitmap, GlyphKey, ShapedGlyph, ShapedText, TextBackend};
use std::sync::Arc;

struct Mono;

impl TextBackend for Mono {
    fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        for (i, (b, c)) in text.char_indices().enumerate() {
            out.glyphs.push(ShapedGlyph { font: 0, id: c as u16, x: i as f32 * 8.0, y: 0.0, cluster: b as u32, cluster_x: i as f32 * 8.0 });
        }
        out.width = out.glyphs.len() as f32 * 8.0;
    }
    fn rasterize(&mut self, _: GlyphKey, out: &mut GlyphBitmap) -> bool {
        *out = GlyphBitmap { left: 0, top: 10, width: 6, height: 10, data: vec![255; 60], color: false };
        true
    }
    fn metrics(&mut self, _: FontStyle) -> FontMetrics {
        FontMetrics { ascent: 12.0, descent: 4.0 }
    }
}

fn split() -> (App, Gfx<Mono>, PaneId, PaneId) {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "a", "shell.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let mut g = Gfx::new(Mono, 1024);
    a.frame(&mut g, false);
    let left = a.focused_pane().unwrap();
    a.run(KeyAction::SplitRight);
    a.frame(&mut g, false);
    let right = a.focused_pane().unwrap();
    a.focus_pane(left);
    a.frame(&mut g, false);
    a.take_effects();
    (a, g, left, right)
}

fn center(a: &App, pane: PaneId) -> (f32, f32) {
    let rect = a.layout.panes.iter().find(|(id, _)| *id == pane).unwrap().1;
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

#[test]
fn hovering_files_over_a_pane_names_the_insert_action_for_that_pane() {
    let (mut a, _g, _left, right) = split();
    let (x, y) = center(&a, right);
    a.on_event(Event::FileDragOver { x, y, count: 3 });
    let hint = a.drop_hint.clone().unwrap();
    assert_eq!(hint.action, Action::Insert { pane: right, count: 3 });
    assert_eq!(hint.action.label(), "Insert 3 paths");
    assert_eq!(Action::Insert { pane: right, count: 1 }.label(), "Insert path");
    a.on_event(Event::FileDragLeave);
    assert!(a.drop_hint.is_none());
}

#[test]
fn dropping_on_an_unfocused_pane_writes_the_paths_there_and_focuses_it() {
    let (mut a, _g, left, right) = split();
    assert_eq!(a.focused_pane(), Some(left));
    let (x, y) = center(&a, right);
    a.on_event(Event::FileDragOver { x, y, count: 1 });
    a.on_event(Event::FilesDropped { x, y, paths: vec![r"C:\a b\c.txt".into()] });
    assert_eq!(a.focused_pane(), Some(right));
    assert!(a.drop_hint.is_none());
    let writes: Vec<_> = a.take_effects().into_iter().filter_map(|e| if let Effect::Write { pane, bytes } = e { Some((pane, bytes)) } else { None }).collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, right);
    assert!(String::from_utf8_lossy(&writes[0].1).contains("c.txt"));
}

#[test]
fn nothing_is_offered_outside_panes_or_while_settings_are_open() {
    let (mut a, mut g, left, _right) = split();
    a.on_event(Event::FileDragOver { x: 5.0, y: 5.0, count: 1 });
    assert!(a.drop_hint.is_none());
    let (x, y) = center(&a, left);
    a.run(KeyAction::Settings);
    a.frame(&mut g, false);
    a.on_event(Event::FileDragOver { x, y, count: 1 });
    assert!(a.drop_hint.is_none());
    a.on_event(Event::FilesDropped { x, y, paths: vec!["/tmp/x".into()] });
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn upload_and_send_labels_name_the_target() {
    assert_eq!(Action::Upload { dir: "/srv".into(), count: 2 }.label(), "Upload to /srv");
    assert_eq!(Action::Send { pane: 0, count: 2 }.label(), "Send 2 files");
    assert_eq!(Action::Send { pane: 0, count: 1 }.label(), "Send file");
}

#[test]
fn file_drop_bypasses_size_warnings_and_broadcast_and_filters_controls() {
    for coordinates in [true, false] {
        let (mut a, _g, _, right) = split();
        a.broadcast = Some(crate::app::Broadcast::Tab);
        a.config.terminal.large_paste_warning_kib = 1;
        a.config.terminal.paste_raw_controls = true;
        a.terminal(right).unwrap().lock().feed(b"\x1b[?2004h");
        let prefix = if coordinates { "prefix\x03" } else { "prefix" };
        let paths = vec![format!("{prefix}\n{}", "x".repeat(1500))];
        if coordinates {
            let (x, y) = center(&a, right);
            a.on_event(Event::FilesDropped { x, y, paths });
        } else {
            a.focus_pane(right);
            a.on_event(Event::DroppedFiles(paths));
        }
        if coordinates {
            assert_eq!(a.paste_confirm().unwrap().reason, crate::paste::PasteReason::Controls);
            a.paste_key(crate::input::Key::Enter);
        }
        assert!(a.paste_confirm.is_none());
        let writes: Vec<_> = a.take_effects().into_iter().filter_map(|e| if let Effect::Write { pane, bytes } = e { Some((pane, bytes)) } else { None }).collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, right);
        let bytes = &writes[0].1;
        assert!(bytes.starts_with(b"\x1b[200~") && bytes.ends_with(b"\x1b[201~") && !bytes.contains(&3));
    }
}
