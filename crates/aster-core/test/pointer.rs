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

const DISAGREEMENTS: [&str; 68] = [
    "Menu over Vault: text",
    "Menu over Vault: Escape",
    "Menu over Close: Down",
    "Menu over Close: Tab",
    "Menu over Close: Escape",
    "Menu over PasteEditor: text",
    "Menu over PasteEditor: Tab",
    "Menu over PasteEditor: Escape",
    "Menu over Paste: Down",
    "Menu over Paste: Tab",
    "Menu over Paste: Escape",
    "Menu over Overview: Escape",
    "Menu over Forward: text",
    "Menu over Forward: paste",
    "Menu over Forward: Tab",
    "Menu over Forward: Escape",
    "Menu over Quick: Escape",
    "Menu over Settings: text",
    "Menu over Settings: paste",
    "Menu over Settings: Down",
    "Menu over Settings: Tab",
    "Menu over Settings: Escape",
    "Menu over Settings: click",
    "Menu over Rewind: Escape",
    "Vault over Forward: paste",
    "Vault over Overlay: paste",
    "Vault over Settings: paste",
    "Close over PasteEditor: text",
    "Close over PasteEditor: Tab",
    "Close over PasteEditor: Escape",
    "Close over Forward: text",
    "Close over Forward: paste",
    "Close over Forward: Tab",
    "Close over Forward: Escape",
    "Close over Overlay: text",
    "Close over Overlay: paste",
    "Close over Overlay: Down",
    "Close over Overlay: Escape",
    "Close over Quick: Escape",
    "Close over Settings: paste",
    "PasteEditor over Overview: text",
    "PasteEditor over Overview: Escape",
    "PasteEditor over Forward: paste",
    "PasteEditor over Overlay: paste",
    "PasteEditor over Rewind: text",
    "PasteEditor over Rewind: Escape",
    "Paste over Overview: Escape",
    "Paste over Forward: text",
    "Paste over Forward: paste",
    "Paste over Forward: Tab",
    "Paste over Forward: Escape",
    "Paste over Overlay: text",
    "Paste over Overlay: paste",
    "Paste over Overlay: Down",
    "Paste over Overlay: Escape",
    "Paste over Quick: Escape",
    "Paste over Settings: paste",
    "Paste over Rewind: Escape",
    "Overview over Forward: paste",
    "Overview over Overlay: paste",
    "Overview over Settings: paste",
    "Overview over Rewind: Escape",
    "Forward over Rewind: text",
    "Forward over Rewind: Escape",
    "Overlay over Rewind: text",
    "Overlay over Rewind: Escape",
    "Quick over Rewind: Escape",
    "Transfers over Rewind: Escape",
];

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
        Owner::Menu => a.open_tab_menu(0, 40.0, 40.0),
        Owner::Vault => a.prompt_vault_access(None),
        Owner::Close => a.close_confirm = Some(CloseConfirm { target: CloseTarget::Window, programs: vec!["job".into()], ssh: false, button: 0, opened_at: a.clock() }),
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
    assert_eq!(found, DISAGREEMENTS);
}
