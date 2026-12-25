use super::*;
use crate::close::{CloseConfirm, CloseTarget};
use crate::input::{Key, Mods};
use crate::keymap::Action;
use crate::profile::Profile;
use crate::support::{press, typed, Mono};
use crate::vault_settings::VaultDialog;
use aster_gfx::render::Rect;
use aster_gfx::text::Gfx;

const TOP_DOWN: [Owner; 12] = [
    Owner::Menu, Owner::Vault, Owner::Close, Owner::PasteEditor, Owner::Paste, Owner::Overview, Owner::Forward,
    Owner::Overlay, Owner::Quick, Owner::Transfers, Owner::Settings, Owner::Rewind,
];

const PANE_BOUND: [Owner; 5] = [Owner::PasteEditor, Owner::Forward, Owner::Quick, Owner::Transfers, Owner::Rewind];

const REPLACED: [(Owner, Owner); 3] = [(Owner::Menu, Owner::Overlay), (Owner::Forward, Owner::Overlay), (Owner::Overlay, Owner::Quick)];

fn reachable(top: Owner, beneath: Owner) -> bool {
    !REPLACED.contains(&(top, beneath)) && (beneath != Owner::Settings || !PANE_BOUND.contains(&top)) && (top != Owner::Settings || !PANE_BOUND.contains(&beneath))
}

fn app() -> (App, Gfx<Mono>) {
    let mut config = crate::config::Config::default();
    config.appearance.animations = crate::config::Animations::Off;
    let mut a = App::new(config, vec![Profile::new("local:a", "Shell", "a.exe", &[])], true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let mut g = Gfx::new(Mono, 1024);
    a.frame(&mut g, false);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.terminal(pane).unwrap().lock().feed(b"\x1b[?1049hhttps://example.com");
    (a, g)
}

fn open(a: &mut App, layer: Owner) {
    let pane = a.focused_pane().unwrap();
    match layer {
        Owner::Menu => a.open_tab_menu(a.active, 40.0, 40.0),
        Owner::Vault => {
            a.prompt_vault_access(None);
            crate::support::settle(a);
        }
        Owner::Close => a.close_confirm = Some(CloseConfirm { target: CloseTarget::Window, programs: vec!["job".into()], ssh: false, button: 0, heading: Vec::new(), opened_at: a.clock() }),
        Owner::PasteEditor => a.edit_paste("draft".into(), vec![pane], false),
        Owner::Paste => a.ask_clipboard_write(pane, "Shell".into(), "text".into()),
        Owner::Overview => a.open_overview(),
        Owner::Forward => a.ssh_forward_form = Some(crate::ssh_forward_form::ForwardForm::new(pane)),
        Owner::Overlay => a.open_overlay(OverlayKind::Commands),
        Owner::Quick => a.start_quick_selection(false),
        Owner::Transfers => a.toggle_global_transfers(),
        Owner::Settings => {
            a.run(Action::ManageProfiles);
            a.track_tab();
            a.settings.as_mut().unwrap().group_editor = Some(crate::profiles_page::GroupEditor::new(None, &[]));
        }
        Owner::Rewind => a.open_rewind(),
        _ => unreachable!(),
    }
}

fn state(a: &App, layer: Owner) -> Option<(String, Option<VaultDialog>)> {
    let text = match layer {
        Owner::Menu => a.menu.as_ref().map(|menu| format!("{:?}", menu.selected)),
        Owner::Vault => return a.vault_prompt.clone().map(|dialog| (String::new(), Some(dialog))),
        Owner::Close => a.close_confirm.as_ref().map(|confirm| confirm.button.to_string()),
        Owner::PasteEditor => a.paste_editor.as_ref().map(|editor| format!("{} {:?} {}", editor.focus, editor.editor.selection(), editor.editor.text())),
        Owner::Paste => a.paste_confirm.as_ref().map(|confirm| confirm.button.to_string()),
        Owner::Overview => a.overview.map(|pane| pane.to_string()),
        Owner::Forward => a.ssh_forward_form.as_ref().map(|form| format!("{} {:?}", form.focus, form.fields.iter().map(|field| field.text().to_owned()).collect::<Vec<_>>())),
        Owner::Overlay => a.overlay.as_ref().map(|overlay| format!("{} {}", overlay.selected, overlay.query)),
        Owner::Quick => a.quick_selection.as_ref().map(|selection| selection.prefix.clone()),
        Owner::Transfers => a.global_transfers_open().then(String::new),
        Owner::Settings => a.settings.as_ref().and_then(|page| page.group_editor.as_ref()).map(|group| format!("{} {:?}", group.focus, group.fields)),
        Owner::Rewind => a.rewind.as_ref().map(|view| format!("{:?}", view.stamp)),
        _ => unreachable!(),
    };
    text.map(|text| (text, None))
}

fn frame(a: &App, layer: Owner) -> Option<Rect> {
    let content = a.chrome.content;
    let s = a.ui();
    Some(match layer {
        Owner::Menu => a.menu_geometry()?.frame,
        Owner::Vault => crate::vault_settings::vault_layout(content, s, a.vault_prompt.as_ref()?, false).frame,
        Owner::Close => a.close_geometry()?.frame,
        Owner::PasteEditor => a.paste_editor.as_ref()?.layout(content, s).frame,
        Owner::Paste => a.paste_geometry()?.frame,
        Owner::Overview => Rect::new(0.0, 0.0, a.size.0, a.size.1),
        Owner::Forward => a.ssh_forward_form.as_ref()?.geometry(content, s).frame,
        Owner::Overlay => view::overlay_geometry(a, a.overlay.as_ref()?).frame,
        Owner::Quick => {
            let pane = a.quick_selection.as_ref()?.pane;
            a.pane_terminal_rect(pane, a.layout.panes.iter().find(|(id, _)| *id == pane)?.1)
        }
        Owner::Transfers => a.global_transfer_geometry()?.frame,
        Owner::Settings => a.settings.as_ref()?.profile_layout(a.presented_settings()?.page, s)?.frame,
        _ => return None,
    })
}

fn drawn_at(a: &App, g: &Gfx<Mono>, layer: Owner) -> Option<usize> {
    let r = frame(a, layer)?;
    g.dl.instances.iter().rposition(|instance| instance.rect == [r.x, r.y, r.w, r.h])
}

fn accepts_text(layer: Owner) -> bool {
    matches!(layer, Owner::Vault | Owner::PasteEditor | Owner::Forward | Owner::Overlay | Owner::Settings)
}

fn disagreements(top: Owner, beneath: Owner) -> Vec<String> {
    let mut found = Vec::new();
    let ready = || {
        let (mut a, mut g) = app();
        open(&mut a, beneath);
        open(&mut a, top);
        a.frame(&mut g, false);
        a.take_effects();
        assert!(state(&a, top).is_some() && state(&a, beneath).is_some(), "{top:?} over {beneath:?} did not open");
        (a, g)
    };
    let mut check = |way: &str, fine: bool| if !fine { found.push(format!("{top:?} over {beneath:?}: {way}")); };
    let (a, g) = ready();
    check("pointer", a.pointer_owner() == top);
    if beneath != Owner::Rewind {
        let (above, below) = (drawn_at(&a, &g, top), drawn_at(&a, &g, beneath));
        assert!(above.is_some(), "{top:?} is not drawn");
        check("drawing", above > below);
    }
    let (mut a, _) = ready();
    let (kept, shown) = (state(&a, beneath), state(&a, top));
    typed(&mut a, "z");
    check("text", state(&a, beneath) == kept && (!accepts_text(top) || state(&a, top) != shown));
    let (mut a, _) = ready();
    let kept = state(&a, beneath);
    a.paste("pasted".into());
    check("paste", state(&a, beneath) == kept);
    for key in [Key::Down, Key::Tab, Key::Escape] {
        let (mut a, _) = ready();
        let kept = state(&a, beneath);
        press(&mut a, key, Mods::NONE);
        check(&format!("{key:?}"), state(&a, beneath) == kept && (key != Key::Escape || state(&a, top).is_none())
            && !a.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::Write { .. })));
    }
    let (mut a, _) = ready();
    let kept = state(&a, beneath);
    let content = a.chrome.content;
    a.on_event(Event::MouseDown { x: content.x + 2.0, y: content.bottom() - 2.0, button: MouseButton::Left, clicks: 1 });
    check("click", state(&a, beneath) == kept);
    found
}

#[test]
fn drawing_pointer_keys_and_text_agree_on_the_top_layer() {
    let mut found = Vec::new();
    for (i, &top) in TOP_DOWN.iter().enumerate() {
        for &beneath in &TOP_DOWN[i + 1..] {
            if reachable(top, beneath) { found.extend(disagreements(top, beneath)); }
        }
    }
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn keys_for_a_menu_never_reach_the_clipboard_question_beneath() {
    for key in [Key::Left, Key::Right, Key::Tab, Key::Enter, Key::Space, Key::Escape, Key::Char('A')] {
        let (mut a, mut g) = app();
        let pane = a.focused_pane().unwrap();
        let generation = a.panes[&pane].generation;
        a.terminal(pane).unwrap().lock().feed(b"\x1b]52;c;?\x1b\\");
        a.woken();
        let button = a.paste_confirm.as_ref().unwrap().button;
        a.open_tab_menu(0, 40.0, 40.0);
        a.frame(&mut g, false);
        a.take_effects();
        press(&mut a, key, Mods::NONE);
        assert!(a.paste_confirm.as_ref().is_some_and(|c| c.reason == crate::paste::PasteReason::ClipboardRead && c.button == button), "{key:?}");
        assert!(!a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::RequestTargetedPaste(_) | crate::app::Effect::RequestPrimaryPaste(_) | crate::app::Effect::Write { .. })), "{key:?}");
        a.menu = None;
        a.program_clipboard_read(pane, generation, b'c', false);
        assert!(a.paste_confirm.is_some());
    }
}

#[test]
fn global_shortcuts_stop_at_dialogs_but_work_over_transfers_and_settings() {
    let chord = crate::keymap::Chord { key: Key::ModifiersOnly, mods: Mods { ctrl: true, shift: true, ..Mods::NONE } };
    for layer in TOP_DOWN {
        let (mut a, _) = app();
        a.keymap = crate::keymap::Keymap::new(&[("new-tab".to_owned(), vec!["Ctrl-Shift".to_owned()])].into());
        open(&mut a, layer);
        let tabs = a.tabs.len();
        a.non_keyboard_shortcut(chord);
        assert_eq!(a.tabs.len() > tabs, layer == Owner::Transfers, "{layer:?}");
    }
}

fn last_area(a: &mut App) -> Option<Rect> {
    a.take_effects().into_iter().rev().find_map(|effect| if let crate::app::Effect::ImeArea(rect) = effect { Some(rect) } else { None })
}

fn composed(a: &mut App, g: &mut Gfx<Mono>, bounds: Option<Rect>, name: &str) {
    a.frame(g, false);
    let quiet: Vec<_> = g.dl.instances.iter().map(|i| format!("{i:?}")).collect();
    a.take_effects();
    a.on_event(Event::Preedit(crate::input::Preedit::new("ni".into(), None)));
    a.frame(g, false);
    let fresh: Vec<_> = g.dl.instances.iter().filter(|i| !quiet.contains(&format!("{i:?}"))).map(|i| i.rect).collect();
    let area = last_area(a).or((name == "Terminal").then_some(a.ime_area));
    let Some(bounds) = bounds else {
        assert!(fresh.is_empty() && area.is_none(), "{name} shows a composition nobody receives");
        return;
    };
    assert!(!fresh.is_empty(), "{name} hides the composition");
    for r in fresh {
        assert!(r[0] >= bounds.x - 1.0 && r[1] >= bounds.y - 1.0 && r[0] + r[2] <= bounds.right() + 1.0 && r[1] + r[3] <= bounds.bottom() + 1.0, "{name} draws the composition outside: {r:?}");
    }
    let area = area.unwrap_or_else(|| panic!("{name} does not place the input window"));
    assert!(bounds.contains(area.x, area.y) && area.bottom() <= bounds.bottom() + 1.0, "{name} places the input window at {area:?}");
}

#[test]
fn composition_is_drawn_in_the_field_that_has_the_text_focus() {
    for layer in [Owner::PasteEditor, Owner::Forward, Owner::Overlay, Owner::Settings] {
        let (mut a, mut g) = app();
        open(&mut a, layer);
        a.frame(&mut g, false);
        let bounds = frame(&a, layer);
        composed(&mut a, &mut g, bounds, &format!("{layer:?}"));
    }
    let (mut a, mut g) = app();
    a.run(Action::Search);
    a.frame(&mut g, false);
    let bounds = a.search_geometry().map(|geo| geo.frame);
    assert!(bounds.is_some());
    composed(&mut a, &mut g, bounds, "Search");
    let (mut a, mut g) = app();
    a.run(Action::Settings);
    a.frame(&mut g, false);
    let bounds = a.presented_settings().map(|geo| geo.field);
    composed(&mut a, &mut g, bounds, "Settings search");
    let (mut a, mut g) = app();
    let bounds = Some(a.chrome.content);
    composed(&mut a, &mut g, bounds, "Terminal");
}

#[test]
fn layers_without_text_show_no_composition() {
    for layer in [Owner::Menu, Owner::Close, Owner::Paste, Owner::Transfers, Owner::Overview] {
        let (mut a, mut g) = app();
        open(&mut a, layer);
        a.frame(&mut g, false);
        composed(&mut a, &mut g, None, &format!("{layer:?}"));
    }
}

fn accessible(a: &mut App) -> (crate::accessibility::Tree, crate::accessibility::Node) {
    let tree = a.accessibility_tree();
    let focus = tree.focus.and_then(|id| tree.node(id)).unwrap_or_else(|| panic!("{:?} has no focus", a.top_layer())).clone();
    (tree, focus)
}

fn focus_role(layer: Owner) -> crate::accessibility::Role {
    use crate::accessibility::Role;
    match layer {
        Owner::Base => Role::Terminal,
        Owner::Overlay | Owner::Vault => Role::Edit,
        Owner::Switcher | Owner::Overview => Role::ListItem,
        Owner::Close | Owner::Paste => Role::Button,
        Owner::Menu | Owner::PasteEditor | Owner::Forward | Owner::Quick | Owner::Transfers | Owner::Settings
            | Owner::ProfileChoice | Owner::Choice | Owner::Rewind | Owner::Authentication => Role::Dialog,
    }
}

#[test]
fn accessible_focus_belongs_to_the_top_layer() {
    use crate::accessibility::Role;
    for (i, &top) in TOP_DOWN.iter().enumerate() {
        for beneath in std::iter::once(None).chain(TOP_DOWN[i + 1..].iter().copied().filter(|beneath| reachable(top, *beneath)).map(Some)) {
            let (mut a, mut g) = app();
            a.on_event(Event::Focus(true));
            if let Some(beneath) = beneath { open(&mut a, beneath); }
            open(&mut a, top);
            a.frame(&mut g, false);
            assert_eq!(a.top_layer(), top);
            let (tree, focus) = accessible(&mut a);
            assert_eq!(focus.role, focus_role(top), "{top:?} over {beneath:?}");
            assert!(tree.nodes.iter().all(|node| node.role != Role::Terminal), "{top:?} exposes the covered terminal");
            let dialogs: Vec<_> = tree.nodes.iter().filter(|node| node.role == Role::Dialog).collect();
            assert_eq!(dialogs.len(), 1, "{top:?} over {beneath:?}");
            assert!(!dialogs[0].name.is_empty());
            if !matches!(top, Owner::Settings | Owner::Rewind) { assert_eq!(Some(dialogs[0].bounds), frame(&a, top), "{top:?} over {beneath:?}"); }
        }
    }
}

#[test]
fn the_accessible_switcher_reports_its_own_selection() {
    let (mut a, mut g) = app();
    a.on_event(Event::Focus(true));
    a.open_default_tab();
    a.open_default_tab();
    a.switch_mru(Action::NextMruTab, true);
    a.frame(&mut g, false);
    assert_eq!(a.top_layer(), Owner::Switcher);
    let (tree, first) = accessible(&mut a);
    assert_eq!(first.role, focus_role(Owner::Switcher));
    assert!(first.selected && tree.nodes.iter().filter(|node| node.selected).count() == 1);
    let rows = a.mru_layout().unwrap().1;
    assert_eq!(rows.iter().find(|row| row.2).map(|row| row.1), Some(first.bounds));
    a.switch_mru(Action::NextMruTab, true);
    assert_ne!(accessible(&mut a).1.id, first.id);
}

#[test]
fn covered_terminals_refuse_accessible_text_selection() {
    use crate::accessibility::Action as Accessible;
    for layer in [Owner::Overview, Owner::Rewind, Owner::Quick, Owner::Settings] {
        let (mut a, mut g) = app();
        a.on_event(Event::Focus(true));
        a.frame(&mut g, false);
        let (_, node) = accessible(&mut a);
        assert_eq!(node.role, focus_role(Owner::Base));
        let terminal = a.focused_terminal().unwrap().clone();
        a.on_event(Event::Accessibility(Accessible::SelectText { node: node.id, start: 0, end: 4 }));
        assert!(terminal.lock().has_selection());
        a.on_event(Event::Accessibility(Accessible::SelectText { node: node.id, start: 0, end: 0 }));
        open(&mut a, layer);
        a.on_event(Event::Accessibility(Accessible::SelectText { node: node.id, start: 0, end: 4 }));
        assert!(!terminal.lock().has_selection(), "{layer:?}");
    }
}
