use crate::app::{App, Effect};
use crate::close::CloseTarget;
use crate::input::{Event, Key, Mods, Preedit};
use crate::keymap::Action;
use crate::macros::Step;
use crate::overlay::OverlayKind;
use crate::support::{press, settle};
use std::time::Duration;

const SOURCES: [&str; 8] = ["read", "write", "crash", "macro", "probe", "serial", "sync", "schemes"];

fn app() -> App {
    crate::support::ready(crate::config::Config::parse("[terminal]\nclipboard-write = \"ask\"").unwrap())
}

fn shown(a: &App) -> bool {
    a.paste_confirm().is_some() || a.close_confirm().is_some() || a.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::CrashRecovery | OverlayKind::MacroConfirm | OverlayKind::SerialSpeed(_) | OverlayKind::HttpsConflict | OverlayKind::ImportSchemes))
}

fn scheme_file(name: &str) -> (String, Result<String, String>) {
    let scheme = crate::scheme_transfer::from_palette(name, &aster_vt::Palette::DARK);
    (format!("{name}.toml"), Ok(crate::scheme_transfer::export_text(&[scheme])))
}

fn sync_conflict() -> crate::sync::View {
    let mut view = crate::sync::View::default();
    view.finish(crate::sync::Status::Error(crate::sync::Issue::HttpConflict(Some("tag".into()))));
    view
}

fn sync_asked(a: &App) -> bool {
    a.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::HttpsConflict)
}

fn arrive(a: &mut App, source: &str) {
    let pane = a.focused_pane().unwrap();
    match source {
        "read" => {
            let generation = a.panes[&pane].generation;
            a.program_clipboard_read(pane, generation, b'c', false);
        }
        "write" => a.program_clipboard_write(pane, "secret".into()),
        "crash" => a.crash_notice(None, true),
        "schemes" => a.import_scheme_files(vec![scheme_file("night")]),
        "sync" => a.set_sync_view(sync_conflict()),
        "macro" => a.start_macro_steps(vec![Step::Confirm("Continue?".into())]),
        "probe" => {
            a.set_pane_pid(pane, 7);
            a.request_pane_change(pane, CloseTarget::PaneProfile(pane, "local:b".into()));
            let request = a.take_effects().into_iter().find_map(|e| if let Effect::ProbeCommand { request, .. } = e { Some(request) } else { None }).unwrap();
            a.command_probe_finished(request, Some(true));
        }
        _ => {
            let mut profile = crate::profile::Profile::new("serial:x", "Serial", "", &[]);
            profile.serial = Some("COM1:?".into());
            let tab = a.active;
            a.open_tab(profile);
            let opened = a.active;
            assert_ne!(tab, opened);
            a.prompt_pending_serial();
        }
    }
}

fn block(a: &mut App, blocker: &str) {
    let pane = a.focused_pane().unwrap();
    match blocker {
        "vault" => {
            a.prompt_vault_access(None);
            settle(a);
        }
        "editor" => a.edit_paste("draft".into(), vec![pane], false),
        "forward" => a.ssh_forward_form = Some(crate::ssh_forward_form::ForwardForm::new(pane)),
        "overview" => a.open_overview(),
        _ => a.on_event(Event::Preedit(Preedit::new("ni".into(), None))),
    }
}

fn pass_composition_pause(a: &mut App) {
    a.last_frame = Some(a.clock() + Duration::from_millis(50));
    a.on_event(Event::Timer);
}

#[test]
fn blocked_prompts_wait_and_open_once_the_layer_above_is_gone() {
    for source in SOURCES {
        for blocker in ["vault", "editor", "forward", "overview", "composition"] {
            let mut a = app();
            block(&mut a, blocker);
            arrive(&mut a, source);
            assert!(!shown(&a), "{source} opened over {blocker}");
            if blocker == "composition" { a.on_event(Event::Preedit(Preedit::default())); pass_composition_pause(&mut a); } else { press(&mut a, Key::Escape, Mods::NONE); }
            assert!(shown(&a), "{source} was lost behind {blocker}");
        }
    }
}

#[test]
fn a_key_on_its_way_does_not_answer_a_prompt_that_just_opened() {
    for source in SOURCES {
        for key in [Key::Enter, Key::Space, Key::Escape] {
            let mut a = app();
            arrive(&mut a, source);
            assert!(shown(&a), "{source}");
            a.take_effects();
            press(&mut a, key, Mods::NONE);
            assert!(shown(&a), "{key:?} answered {source}");
            assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(_) | Effect::Write { .. } | Effect::RequestTargetedPaste(_))));
            settle(&mut a);
            press(&mut a, Key::Escape, Mods::NONE);
            assert!(!shown(&a), "{source} ignores keys after a pause");
        }
    }
}

#[test]
fn prompts_listen_after_a_pause_and_ignore_a_held_key() {
    let mut a = app();
    arrive(&mut a, "write");
    a.last_frame = Some(a.clock() + Duration::from_millis(501));
    a.key_details.repeat = true;
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(shown(&a));
    a.key_details.repeat = false;
    a.last_frame = Some(a.clock() + Duration::from_millis(501));
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(!shown(&a));
}

#[test]
fn a_prompt_requested_by_the_key_itself_listens_at_once() {
    let mut a = App::new(crate::config::Config::parse("[[macros]]\nname='ask'\nkeys='Ctrl+Alt+M'\nsteps=[{confirm='Continue?'}]\n").unwrap(), vec![crate::profile::Profile::new("local:a", "Shell", "a.exe", &[])], true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.note_direct_input(Some(&Event::Char('m')));
    a.run(Action::RunMacro(0));
    a.note_direct_input(None);
    assert!(shown(&a));
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(!shown(&a));
}

#[test]
fn a_replaced_clipboard_text_is_not_allowed_by_the_key_meant_for_the_old_one() {
    let mut a = app();
    arrive(&mut a, "write");
    settle(&mut a);
    let pane = a.focused_pane().unwrap();
    a.program_clipboard_write(pane, "other".into());
    press(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(a.paste_confirm().unwrap().text, "other");
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(a.paste_confirm().is_none());
}

#[test]
fn a_replaced_clipboard_text_never_pauses_the_layer_above_it() {
    let mut a = app();
    arrive(&mut a, "write");
    a.prompt_vault_access(None);
    settle(&mut a);
    let pane = a.focused_pane().unwrap();
    a.program_clipboard_write(pane, "other".into());
    for c in "pass".chars() {
        press(&mut a, Key::Char(c.to_ascii_uppercase()), Mods::NONE);
        a.on_event(Event::Char(c));
    }
    press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultAccessInput(Some(text)) if text == "pass")));
    a.dismiss_config_unlock();
    a.on_event(Event::Focus(true));
    press(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(a.paste_confirm().unwrap().text, "other");
    a.last_frame = Some(a.clock() + Duration::from_millis(501));
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(a.paste_confirm().is_none());
}

#[test]
fn a_sync_conflict_waits_for_an_open_question_instead_of_replacing_it() {
    let mut a = app();
    arrive(&mut a, "macro");
    a.set_sync_view(sync_conflict());
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::MacroConfirm);
    settle(&mut a);
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(sync_asked(&a));
    settle(&mut a);
    press(&mut a, Key::Escape, Mods::NONE);
    a.set_sync_view(crate::sync::View { conflict: Some("copy".into()), ..sync_conflict() });
    assert!(a.overlay.is_none());
}

#[test]
fn a_sync_conflict_waits_for_the_window_to_get_focus() {
    let mut a = app();
    a.on_event(Event::Focus(false));
    a.set_sync_view(sync_conflict());
    assert!(a.overlay.is_none());
    a.on_event(Event::Focus(true));
    assert!(sync_asked(&a));
}

#[test]
fn a_settled_sync_conflict_is_not_asked_any_more() {
    let mut a = app();
    a.set_sync_view(sync_conflict());
    a.set_sync_view(Default::default());
    assert!(a.overlay.is_none());
    a.on_event(Event::Focus(false));
    a.set_sync_view(sync_conflict());
    a.set_sync_view(Default::default());
    a.on_event(Event::Focus(true));
    assert!(a.overlay.is_none());
}

#[test]
fn a_macro_question_behind_a_layer_does_not_redraw_the_window() {
    let mut a = app();
    block(&mut a, "vault");
    arrive(&mut a, "macro");
    a.dirty = false;
    for tick in 1..4 { a.advance_macro(a.clock() + Duration::from_millis(100 * tick)); }
    assert!(!a.dirty);
    assert!(a.running_macro.as_ref().unwrap().timer(a.clock()).is_none());
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(shown(&a));
}

#[test]
fn a_vault_prompt_does_not_take_text_meant_for_the_shell() {
    let mut a = app();
    a.prompt_vault_access(None);
    crate::support::typed(&mut a, "ls");
    press(&mut a, Key::Enter, Mods::NONE);
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultAccessInput(_))));
    settle(&mut a);
    crate::support::typed(&mut a, "key");
    press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultAccessInput(Some(text)) if text == "key")));
}

fn https_app() -> App {
    let mut a = app();
    a.config.sync.backend = crate::sync::Backend::Https;
    a.config.sync.url = "https://example.test/config".into();
    a
}

#[test]
fn a_pass_that_settles_nothing_keeps_the_sync_question_and_its_selection() {
    use crate::sync::{Operation, Status};
    let mut a = https_app();
    let mut view = sync_conflict();
    a.set_sync_view(view.clone());
    settle(&mut a);
    press(&mut a, Key::Down, Mods::NONE);
    assert_eq!(a.overlay.as_ref().unwrap().selected_value().as_deref(), Some("remote"));
    view.begin(&Operation::List);
    a.set_sync_view(view.clone());
    assert_eq!(a.overlay.as_ref().unwrap().selected_value().as_deref(), Some("remote"));
    view.finish(Status::Idle);
    a.set_sync_view(view);
    press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ConfigSync(Operation::Download(_)))));
}

#[test]
fn a_dismissed_sync_question_stays_away_until_the_user_starts_a_sync() {
    use crate::sync::{Operation, Status};
    let mut a = https_app();
    let mut view = sync_conflict();
    a.set_sync_view(view.clone());
    settle(&mut a);
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(!view.allows_automatic());
    view.begin(&Operation::List);
    a.set_sync_view(view.clone());
    view.finish(sync_conflict().status);
    a.set_sync_view(view.clone());
    assert!(!sync_asked(&a) && !view.allows_automatic());
    view.begin(&Operation::Upload { name: "desk".into(), new: false });
    assert!(view.allows_automatic());
    a.set_sync_view(view.clone());
    view.finish(sync_conflict().status);
    a.set_sync_view(view.clone());
    assert!(sync_asked(&a));
    view.finish(Status::Synced(1));
    a.set_sync_view(view.clone());
    assert!(!sync_asked(&a) && view.allows_automatic());
}

#[test]
fn an_answer_given_during_another_pass_is_asked_for_again() {
    use crate::sync::{Operation, Status};
    let mut a = https_app();
    let mut view = sync_conflict();
    a.set_sync_view(view.clone());
    settle(&mut a);
    view.begin(&Operation::List);
    a.set_sync_view(view.clone());
    press(&mut a, Key::Enter, Mods::NONE);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::ConfigSync(_))));
    view.finish(Status::Idle);
    a.set_sync_view(view);
    assert!(sync_asked(&a));
}

#[test]
fn a_late_paste_warning_ignores_a_key_on_its_way_but_a_direct_one_listens() {
    for direct in [false, true] {
        let mut a = app();
        if direct {
            a.note_direct_input(Some(&Event::Char('v')));
            a.paste("first\nsecond".into());
            a.note_direct_input(None);
        } else { a.on_event(Event::Pasted("first\nsecond".into())); }
        press(&mut a, Key::Enter, Mods::NONE);
        let wrote = a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. }));
        assert_eq!((wrote, a.paste_confirm().is_none()), (direct, direct));
        settle(&mut a);
        press(&mut a, Key::Escape, Mods::NONE);
        assert!(a.paste_confirm().is_none());
    }
}

#[test]
fn scheme_imports_wait_for_an_open_question_and_none_is_lost() {
    let mut a = app();
    arrive(&mut a, "macro");
    a.import_scheme_files(vec![scheme_file("night")]);
    a.import_scheme_files(vec![scheme_file("day")]);
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::MacroConfirm);
    for name in ["night", "day"] {
        settle(&mut a);
        press(&mut a, Key::Escape, Mods::NONE);
        let overlay = a.overlay.as_ref().unwrap();
        assert_eq!(overlay.kind, OverlayKind::ImportSchemes);
        assert!(overlay.items.iter().any(|pick| pick.label == name));
    }
    settle(&mut a);
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(a.overlay.is_none());
}

#[test]
fn a_repeated_vault_prompt_tells_that_early_text_was_ignored() {
    use crate::pointer::Owner;
    let mut a = app();
    a.config.appearance.animations = crate::config::Animations::Off;
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 1024);
    a.prompt_vault_access(None);
    assert!(!a.prompt_dropped_text(Owner::Vault));
    settle(&mut a);
    crate::support::typed(&mut a, "wrong");
    press(&mut a, Key::Enter, Mods::NONE);
    a.prompt_vault_access(Some(aster_vault_issue()));
    a.frame(&mut g, false);
    let before = red_glyphs(&g);
    a.dirty = false;
    crate::support::typed(&mut a, "re");
    assert!(a.dirty && a.prompt_dropped_text(Owner::Vault));
    a.frame(&mut g, false);
    assert_ne!(red_glyphs(&g), before);
    a.last_frame = Some(a.clock() + Duration::from_millis(501));
    crate::support::typed(&mut a, "retry");
    assert!(!a.prompt_dropped_text(Owner::Vault));
    assert_eq!(a.vault_prompt.as_ref().unwrap().display(0).chars().count(), 5);
}

fn aster_vault_issue() -> crate::settings::VaultIssue {
    crate::settings::VaultIssue::WrongPassphrase
}

fn red_glyphs(g: &aster_gfx::text::Gfx<crate::support::Mono>) -> usize {
    let red = aster_gfx::render::Color::rgb(0xFF9490).0;
    g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && i.color == red).count()
}

#[test]
fn a_retry_typed_while_the_passphrase_is_checked_is_kept() {
    let mut a = app();
    a.prompt_config_unlock();
    crate::support::typed(&mut a, "wrong");
    press(&mut a, Key::Enter, Mods::NONE);
    let request = a.vault_input_id;
    crate::support::typed(&mut a, "retrx");
    press(&mut a, Key::Backspace, Mods::NONE);
    crate::support::typed(&mut a, "y");
    a.config_unlock_error(request, aster_vault_issue());
    a.take_effects();
    press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::UnlockConfig { passphrase, .. } if passphrase == "retry")));
}

#[test]
fn a_secret_list_that_opens_after_unlocking_ignores_a_key_on_its_way() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    let view = |unlocked| crate::settings::VaultView { configured: true, unlocked, ..Default::default() };
    a.vault_state(view(false));
    a.start_type_secret();
    crate::support::typed(&mut a, "pass");
    press(&mut a, Key::Enter, Mods::NONE);
    a.vault_state(view(true));
    a.vault_reply(a.vault_input_id, Ok(crate::vault_settings::VaultReply::Applied));
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::TypeSecret(pane));
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(a.overlay.is_some());
    settle(&mut a);
    press(&mut a, Key::Escape, Mods::NONE);
    assert!(a.overlay.is_none());
}

#[test]
fn a_committed_composition_reaches_the_shell_before_a_waiting_prompt_opens() {
    for source in ["read", "write", "crash", "sync"] {
        let mut a = app();
        block(&mut a, "composition");
        arrive(&mut a, source);
        a.take_effects();
        a.on_event(Event::Preedit(Preedit::default()));
        crate::support::typed(&mut a, "你好");
        assert!(!shown(&a), "{source}");
        let effects = a.take_effects();
        assert!(effects.iter().any(|e| matches!(e, Effect::Timer(1..=50))), "{source}");
        let sent: Vec<u8> = effects.into_iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }).flatten().collect();
        assert_eq!(sent, "你好".as_bytes(), "{source}");
        pass_composition_pause(&mut a);
        assert!(shown(&a), "{source}");
    }
}

#[test]
fn a_prompt_that_arrives_right_after_a_composition_waits_for_the_committed_text() {
    let mut a = app();
    block(&mut a, "composition");
    a.on_event(Event::Preedit(Preedit::default()));
    arrive(&mut a, "write");
    assert!(!shown(&a));
    block(&mut a, "composition");
    pass_composition_pause(&mut a);
    assert!(!shown(&a));
    a.on_event(Event::Preedit(Preedit::default()));
    assert!(!shown(&a));
    pass_composition_pause(&mut a);
    assert!(shown(&a));
}
