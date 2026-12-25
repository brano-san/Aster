use super::*;

#[test]
fn file_dates_follow_the_interface_language() {
    crate::i18n::set_language("en");
    assert_eq!(date(1_709_164_800), "2024-02-29");
    crate::i18n::set_language("ru");
    assert_eq!(date(1_709_164_800), "29.02.2024");
    crate::i18n::set_language("en");
}
use crate::config::Config;
use crate::input::{Event, MouseButton};
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn ssh_app() -> (App, PaneId) {
    let mut profile = Profile::new("ssh:box", "SSH: box", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut a = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    a.set_ssh_forwards(pane, vec![]);
    a.take_effects();
    (a, pane)
}

fn requests(a: &mut App) -> Vec<FileRequest> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::Files { request, .. } = e { Some(request) } else { None }).collect()
}

fn entry(name: &str, dir: bool, size: u64) -> FileEntry {
    FileEntry { name: name.into(), dir, link: false, size, modified: Some(1_763_164_800), mode: Some(if dir { 0o40755 } else { 0o100644 }) }
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

fn listed(a: &mut App, pane: PaneId, path: &str) {
    let id = a.files_page().unwrap().pending.unwrap();
    a.files_reply(pane, FileReply::Listing { id, path: path.into(), entries: vec![entry("docs", true, 0), entry("notes.txt", false, 2048), entry("photo.jpg", false, 3_500_000)] });
}

fn list_request(a: &mut App) -> (u64, Vec<String>) {
    let requests = requests(a);
    let [FileRequest::List { id, paths }] = requests.as_slice() else { panic!("{requests:?}") };
    (*id, paths.clone())
}

#[test]
fn a_lost_connection_tells_that_editing_stopped() {
    for names in [&["notes.txt"][..], &["notes.txt", "photo.jpg"]] {
        let (mut a, pane) = ssh_app();
        a.run(Action::OpenFiles);
        listed(&mut a, pane, "/etc");
        requests(&mut a);
        for (row, name) in names.iter().enumerate() {
            a.files.as_mut().unwrap().select_row(row + 2, Mods::NONE);
            key(&mut a, Key::F(4));
            let sent = requests(&mut a);
            let [FileRequest::Edit { id, .. }] = sent.as_slice() else { panic!("{sent:?}") };
            a.files_reply(pane, FileReply::Editing { id: *id, local: format!("C:/tmp/aster-edit/{id}/{name}").into() });
        }
        a.tab_toast = None;
        a.end_file_transfers(pane);
        let text = a.tab_toast.as_ref().unwrap().text.clone();
        if let [name] = names { assert!(text.contains(&format!("changes to {name}")) && text.contains("aster-edit"), "{text}"); }
        else { assert!(text.contains("2 files") && text.ends_with("C:/tmp/aster-edit"), "{text}"); }
        a.tab_toast = None;
        a.end_file_transfers(pane);
        assert!(a.tab_toast.is_none());
    }
}

#[test]
fn disconnect_during_collision_leaves_dismissible_history() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/");
    requests(&mut a);
    a.files.as_mut().unwrap().select_row(1, Mods::NONE);
    a.download_selected();
    let sent = requests(&mut a);
    let [FileRequest::Download { id, .. }] = sent.as_slice() else { panic!() };
    let id = *id;
    a.files_reply(pane, FileReply::Collision { id, path: "notes.txt".into(), replaceable: true });
    assert_eq!(a.overlay.as_ref().unwrap().kind, crate::overlay::OverlayKind::TransferCollision(id));
    a.end_file_transfers(pane);
    assert!(a.overlay.is_none());
    let row = a.transfers.get(id).unwrap();
    assert!(matches!(row.state, TransferState::Failed(_)));
    assert!(row.conflict.is_none() && row.retry.is_none());
    a.open_overlay(crate::overlay::OverlayKind::Commands);
    a.choose_transfer_conflict(id, "overwrite");
    assert_eq!(a.overlay.as_ref().unwrap().kind, crate::overlay::OverlayKind::Commands);
    assert!(requests(&mut a).is_empty());
    a.transfer_action(id);
    assert!(a.transfers.get(id).is_none());
}

#[test]
fn preview_and_batch_collision_choices_follow_the_file_selection() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/");
    requests(&mut a);
    a.files.as_mut().unwrap().select_row(1, Mods::NONE);
    key(&mut a, Key::Space);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/notes.txt".into(), preview: true, target: Some(pane) }]);
    a.files.as_mut().unwrap().select_row(2, Mods { shift: true, ..Mods::NONE });
    a.download_selected();
    let requests_sent = requests(&mut a);
    let [FileRequest::Download { id: a_id, .. }, FileRequest::Download { id: b_id, .. }] = requests_sent.as_slice() else { panic!("{requests_sent:?}") };
    a.files_reply(pane, FileReply::Collision { id: *a_id, path: "notes.txt".into(), replaceable: true });
    a.choose_transfer_conflict(*a_id, "all");
    a.choose_transfer_conflict(*a_id, "overwrite");
    assert!(matches!(requests(&mut a).as_slice(), [FileRequest::Download { choice: Collision::Overwrite, .. }]));
    a.files_reply(pane, FileReply::Collision { id: *b_id, path: "photo.jpg".into(), replaceable: false });
    assert!(a.overlay.as_ref().is_some_and(|o| o.items.iter().all(|p| p.value != "overwrite")));
    a.close_overlay();
    assert!(requests(&mut a).is_empty());
    assert!(a.transfers.iter().any(|t| t.id == *b_id && matches!(t.state, TransferState::Done(_))));
}

#[test]
fn restored_sftp_view_uses_its_shell_connection_and_reads_once_after_login() {
    let (mut a, source) = ssh_app();
    let profile = a.panes[&source].source_profile.id.clone();
    let saved = crate::file_viewer::SavedFile::Remote { profile, host: "box".into(), path: "/docs/notes.txt".into(), transient: None };
    let viewer = a.restore_file_view(&saved);
    a.bind_restored_file_connections();
    assert!(a.panes[&viewer].pending.is_none());
    a.set_ssh_forwards(source, vec![]);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/docs/notes.txt".into(), preview: false, target: Some(viewer) }]);
    a.set_ssh_forwards(source, vec![]);
    assert!(requests(&mut a).is_empty());
}

#[test]
fn copy_remote_paths_joins_root_and_nested_selections_in_display_order() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/");
    a.files.as_mut().unwrap().select_row(2, Mods::NONE);
    a.files.as_mut().unwrap().select_row(0, Mods { ctrl: true, ..Mods::NONE });
    a.on_event(Event::Key { key: Key::Char('C'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "/docs\n/photo.jpg")));
    a.browse("/srv/team/".into());
    listed(&mut a, pane, "/srv/team/");
    let page = a.files.as_mut().unwrap();
    page.select_row(1, Mods::NONE);
    page.select_row(2, Mods { shift: true, ..Mods::NONE });
    a.run(Action::CopyRemotePath);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "/srv/team/docs\n/srv/team/notes.txt")));
}

#[test]
fn remote_files_start_in_the_shell_directory_and_keep_the_last_browsed_path() {
    let (mut a, pane) = ssh_app();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]7;file://box/srv/project\x07");
    a.run(Action::OpenFiles);
    assert_eq!(list_request(&mut a).1, ["/srv/project", ""]);
    listed(&mut a, pane, "/var/log");
    a.close_files();
    a.run(Action::OpenFiles);
    assert_eq!(list_request(&mut a).1, ["/var/log", "/srv/project", ""]);
    listed(&mut a, pane, "/var/log");
    let shell = a.files_geometry().unwrap().shell_directory.unwrap();
    a.files_click(shell.x + 2.0, shell.y + 2.0, 1);
    assert_eq!(list_request(&mut a).1, ["/srv/project"]);
}

#[test]
fn opening_lists_the_home_folder_and_enter_walks_into_folders() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    assert_eq!(list_request(&mut a).1, [""]);
    listed(&mut a, pane, "/home/ann");
    let page = a.files_page().unwrap();
    assert_eq!(page.rows(), 4, "an up row comes first below the root");
    key(&mut a, Key::Down);
    key(&mut a, Key::Enter);
    assert_eq!(list_request(&mut a).1, ["/home/ann/docs"]);
    key(&mut a, Key::Backspace);
    assert_eq!(list_request(&mut a).1, ["/home"]);
}

#[test]
fn breadcrumbs_support_mouse_and_keyboard_and_ignore_superseded_replies() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv/projects/acme");
    requests(&mut a);

    key(&mut a, Key::Tab);
    key(&mut a, Key::Left);
    key(&mut a, Key::Enter);
    let (older, paths) = list_request(&mut a);
    assert_eq!(paths, ["/srv/projects"]);
    let (_, _, srv) = a.files_geometry().unwrap().crumbs.into_iter().find(|(_, crumb, _)| crumb.path == "/srv").unwrap();
    a.files_click(srv.x + 2.0, srv.y + 2.0, 1);
    assert_eq!(list_request(&mut a).1, ["/srv"]);

    listed(&mut a, pane, "/srv");
    a.files_reply(pane, FileReply::Listing { id: older, path: "/srv/projects".into(), entries: Vec::new() });
    assert_eq!(a.files_page().unwrap().path, "/srv");
}

#[test]
fn mutation_during_listing_refreshes_the_arriving_snapshot() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    requests(&mut a);
    key(&mut a, Key::F(5));
    let (id, _) = list_request(&mut a);

    a.files_reply(pane, FileReply::Changed { dir: "/srv".into() });
    assert!(requests(&mut a).is_empty());
    a.files_reply(pane, FileReply::Listing { id, path: "/srv".into(), entries: Vec::new() });
    let (refresh, paths) = list_request(&mut a);
    assert_ne!(refresh, id);
    assert_eq!(paths, ["/srv"]);
}

#[test]
fn cancelling_an_edit_while_it_downloads_ignores_a_late_editing_reply() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/etc");
    requests(&mut a);
    key(&mut a, Key::Down);
    key(&mut a, Key::Down);
    key(&mut a, Key::F(4));
    let reqs = requests(&mut a);
    let [FileRequest::Edit { id, .. }] = reqs.as_slice() else { panic!("{reqs:?}") };
    a.transfer_action(*id);
    assert_eq!(requests(&mut a), [FileRequest::Cancel(*id)]);
    a.files_reply(pane, FileReply::Editing { id: *id, local: "C:/tmp/notes.txt".into() });
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::Open(_))));
}

#[test]
fn activating_a_file_symlink_downloads_its_target_under_the_link_name() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    let (id, _) = list_request(&mut a);
    let mut alias = entry("alias", false, 0);
    alias.link = true;
    a.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries: vec![alias] });
    key(&mut a, Key::Enter);
    let reqs = requests(&mut a);
    let [FileRequest::OpenLink { id, path }] = reqs.as_slice() else { panic!("{reqs:?}") };
    assert_eq!(path, "/alias");
    a.files_reply(pane, FileReply::LinkFile { id: *id, path: path.clone() });
    assert!(matches!(requests(&mut a).as_slice(), [FileRequest::Download { remote, .. }] if remote == "/alias"));
}

#[test]
fn transfer_center_controls_a_transfer_from_another_tab() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.close_files();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.upload("C:/tmp/a.zip".into());
    let id = a.transfers_of(pane)[0].id;
    a.close_files();
    a.open_default_tab();
    assert_ne!(a.focused_pane(), Some(pane));
    a.take_effects();
    a.run(Action::SftpTransfers);
    assert_eq!(a.global_transfer_geometry().unwrap().rows[0].id, id);
    key(&mut a, Key::Delete);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::Files { pane: target, request: FileRequest::Cancel(target_id) } if *target == pane && *target_id == id)));

    a.files_reply(pane, FileReply::Uploaded { id, remote: "/srv/a.zip".into() });
    key(&mut a, Key::Tab);
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::RevealFile(path) if path == &PathBuf::from("C:/tmp/a.zip"))));
    key(&mut a, Key::Tab);
    key(&mut a, Key::Enter);
    assert_eq!(a.focused_pane(), Some(pane));
    assert!(!a.global_transfers_open());
}

#[test]
fn growing_the_file_list_keeps_the_bottom_row_clickable() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    let entries = (0..35).map(|i| entry(&format!("{i:02}.txt"), false, 14)).collect();
    let (id, _) = list_request(&mut a);
    a.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries });
    key(&mut a, Key::End);
    let before = a.files_page().unwrap().scroll;
    a.set_viewport(1000, 900, 1.0);
    a.chrome = a.tab_chrome();
    let geo = a.files_geometry().unwrap();
    assert!(geo.scroll < before);
    let r = geo.rows.last().unwrap().1;
    assert_eq!(r.bottom(), geo.list.bottom());
    a.files_click(r.x + 2.0, r.y + 2.0, 2);
    assert!(requests(&mut a).iter().any(|request| matches!(request, FileRequest::Download { remote, .. } if remote == "/34.txt")));
}

#[test]
fn enter_on_a_file_downloads_it_and_progress_updates_the_transfer() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    for _ in 0..2 {
        key(&mut a, Key::Down);
    }
    key(&mut a, Key::Enter);
    let reqs = requests(&mut a);
    let FileRequest::Download { id, remote, .. } = &reqs[0] else { panic!("{reqs:?}") };
    assert_eq!(remote, "/srv/notes.txt");
    a.files_reply(pane, FileReply::Progress { id: *id, done: 1024, total: 2048 });
    assert_eq!(a.transfers_of(pane)[0].done, 1024);
    a.files_reply(pane, FileReply::Downloaded { id: *id, local: "C:/Users/a/Downloads/notes.txt".into() });
    assert!(matches!(a.transfers_of(pane)[0].state, TransferState::Done(_)));
}

#[test]
fn typing_filters_and_escape_clears_before_closing() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    for c in "PHO".chars() {
        a.on_event(Event::Char(c));
    }
    let page = a.files_page().unwrap();
    assert_eq!((page.rows(), page.entry(0).map(|e| e.name.as_str())), (1, Some("photo.jpg")));
    key(&mut a, Key::Escape);
    assert_eq!(a.files_page().unwrap().rows(), 4);
    key(&mut a, Key::Escape);
    assert!(!a.files_open());
}

#[test]
fn prompts_create_rename_and_delete_in_the_current_folder() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    key(&mut a, Key::F(7));
    for c in "logs".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter);
    assert_eq!(requests(&mut a), [FileRequest::Mkdir("/srv/logs".into())]);
    key(&mut a, Key::Down);
    key(&mut a, Key::Down);
    key(&mut a, Key::F(2));
    key(&mut a, Key::Backspace);
    key(&mut a, Key::Backspace);
    key(&mut a, Key::Backspace);
    for c in "md".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter);
    assert_eq!(requests(&mut a), [FileRequest::Rename { from: "/srv/notes.txt".into(), to: "/srv/notes.md".into() }]);
    key(&mut a, Key::Delete);
    key(&mut a, Key::Escape);
    assert!(requests(&mut a).is_empty(), "escape keeps the file");
    key(&mut a, Key::Delete);
    key(&mut a, Key::Enter);
    assert_eq!(requests(&mut a), [FileRequest::Remove { path: "/srv/notes.txt".into(), dir: false }]);
    a.files_reply(pane, FileReply::Changed { dir: "/srv".into() });
    assert_eq!(list_request(&mut a).1, ["/srv"]);
}

#[test]
fn dropped_files_upload_into_the_open_folder() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    a.on_event(Event::DroppedFiles(vec![r"C:\data\a.zip".into()]));
    let reqs = requests(&mut a);
    assert!(matches!(&reqs[0], FileRequest::Upload { local, dir, .. } if dir == "/srv" && local == &PathBuf::from(r"C:\data\a.zip")));
    let FileRequest::Upload { id, .. } = reqs[0] else { unreachable!() };
    a.files_reply(pane, FileReply::Uploaded { id, remote: "/srv/a.zip".into() });
    assert_eq!(list_request(&mut a).1, ["/srv"], "the folder refreshes after an upload");
}

#[test]
fn upload_conflicts_apply_the_choice_to_the_original_batch_and_folder() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    a.files_dropped(vec!["a.txt".into(), "b.txt".into()]);
    let sent = requests(&mut a);
    a.close_files();
    for (index, request) in sent.iter().enumerate() {
        let FileRequest::Upload { id, local, .. } = request else { panic!("{request:?}") };
        a.files_reply(pane, FileReply::Collision { id: *id, path: format!("/srv/{}", local.display()), replaceable: true });
        if index == 0 {
            assert!(a.overlay.as_ref().unwrap().items.iter().any(|row| row.value == "all"));
            a.choose_transfer_conflict(*id, "all");
            a.choose_transfer_conflict(*id, "keep");
        }
        assert_eq!(requests(&mut a), [FileRequest::Upload { id: *id, local: local.clone(), dir: "/srv".into(), choice: Collision::KeepBoth }]);
    }
}

#[test]
fn clicking_a_running_transfer_cancels_it() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    a.on_event(Event::DroppedFiles(vec!["/tmp/x.bin".into()]));
    a.take_effects();
    let (id, r) = a.files_geometry().unwrap().transfers[0];
    a.on_event(Event::MouseDown { x: r.x + 5.0, y: r.y + 5.0, button: MouseButton::Left, clicks: 1 });
    assert_eq!(requests(&mut a), [FileRequest::Cancel(id)]);
}

#[test]
fn local_panes_cannot_open_the_file_panel() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "cmd.exe", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    a.run(Action::OpenFiles);
    assert!(!a.files_open());
}

#[test]
fn sizes_and_dates_read_naturally() {
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(2048), "2.0 KB");
    assert_eq!(human_size(3_500_000), "3.3 MB");
    assert_eq!(human_size(50 * 1024 * 1024), "50 MB");
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(1_763_164_800), "2025-11-15");
    assert_eq!(date(951_782_400), "2000-02-29");
}

#[test]
fn dropped_paths_are_quoted_for_the_shell_of_the_pane() {
    let paths = vec![r"C:\My Files\a.txt".to_owned(), r"C:\b.txt".to_owned()];
    let cmd = Profile::new("local:cmd", "CMD", r"C:\Windows\System32\cmd.exe", &[]);
    assert_eq!(crate::app::dropped_text(&cmd, &paths), r#""C:\My Files\a.txt" C:\b.txt"#);
    let pwsh = Profile::new("local:pwsh", "PowerShell", "pwsh.exe", &[]);
    assert_eq!(crate::app::dropped_text(&pwsh, &paths), r"'C:\My Files\a.txt' C:\b.txt");
    let wsl = Profile::new("local:wsl:u", "WSL", "wsl.exe", &[]);
    assert_eq!(crate::app::dropped_text(&wsl, &paths), "'/mnt/c/My Files/a.txt' /mnt/c/b.txt");
}

#[test]
fn pasted_remote_image_waits_for_upload_and_quotes_the_returned_path_once() {
    let (mut a, pane) = ssh_app();
    a.panes.get_mut(&pane).unwrap().pending = None;
    let generation = a.panes[&pane].generation;
    a.image_paste_saved(pane, generation, "aster-paste-123.png".into());
    let [FileRequest::PasteImage { id, .. }] = requests(&mut a)[..] else { panic!() };
    let remote = "/tmp/aster-paste-123 (1).png";
    a.files_reply(pane, FileReply::Uploaded { id, remote: remote.into() });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { pane: p, bytes, .. } if *p == pane && bytes == b"'/tmp/aster-paste-123 (1).png'")));
    a.files_reply(pane, FileReply::Uploaded { id, remote: remote.into() });
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn f4_edits_a_file_locally_opens_it_and_counts_saves_until_stopped() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/etc");
    a.take_effects();
    key(&mut a, Key::Down);
    key(&mut a, Key::Down);
    key(&mut a, Key::F(4));
    let reqs = requests(&mut a);
    let FileRequest::Edit { id, remote } = &reqs[0] else { panic!("{reqs:?}") };
    assert_eq!(remote, "/etc/notes.txt");
    let id = *id;
    a.files_reply(pane, FileReply::Editing { id, local: "C:/tmp/aster-edit/1/notes.txt".into() });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(p) if p.ends_with("notes.txt"))));
    a.files_reply(pane, FileReply::Saved { id, remote: "/etc/notes.txt".into() });
    a.files_reply(pane, FileReply::Saved { id, remote: "/etc/notes.txt".into() });
    assert_eq!(a.transfers_of(pane)[0].state, TransferState::Editing { saves: 2 });
    let (_, r) = a.files_geometry().unwrap().transfers[0];
    a.take_effects();
    a.on_event(Event::MouseDown { x: r.x + 5.0, y: r.y + 5.0, button: MouseButton::Left, clicks: 1 });
    assert_eq!(requests(&mut a), [FileRequest::Cancel(id)]);
    a.files_reply(pane, FileReply::Failed { id: Some(id), error: "cancelled".into() });
    assert!(matches!(&a.transfers_of(pane)[0].state, TransferState::Done(m) if m.contains("2 saves")));
}

#[test]
fn ctrl_d_downloads_folders_and_f9_sets_permissions_from_octal() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.take_effects();
    key(&mut a, Key::Down);
    a.on_event(Event::Key { key: Key::Char('D'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    assert!(matches!(&requests(&mut a)[0], FileRequest::Download { remote, .. } if remote == "/srv/docs"));
    key(&mut a, Key::F(9));
    assert!(matches!(&a.files_page().unwrap().prompt, Some(Prompt::Chmod { text, .. }) if text == "755"));
    key(&mut a, Key::Backspace);
    key(&mut a, Key::Backspace);
    for c in "00".chars() {
        a.on_event(Event::Char(c));
    }
    key(&mut a, Key::Enter);
    assert_eq!(requests(&mut a), [FileRequest::Chmod { path: "/srv/docs".into(), mode: 0o700, recursive: true }]);
    assert_eq!(permissions(0o100754), "rwxr-xr--");
}

#[test]
fn sleep_is_allowed_only_after_the_last_transfer_or_marked_command() {
    use crate::app::PaneTransfer;
    let (mut app, pane) = ssh_app();
    app.run(Action::OpenFiles);
    listed(&mut app, pane, "/srv");
    let vt = app.panes[&pane].terminal.clone();
    vt.lock().feed(b"\x1b]133;A\x07\x1b]133;B\x07work\r\n\x1b]133;C\x07");
    app.woken();
    assert!(!app.needs_awake());
    app.config.power.keep_awake_commands = true;
    assert!(app.needs_awake());
    app.upload("C:/tmp/file.zip".into());
    let id = app.transfers_of(pane)[0].id;
    app.close_files();
    app.open_default_tab();
    vt.lock().feed(b"\x1b]133;D;0\x07");
    app.woken();
    assert!(app.needs_awake());
    app.transfer_offered(pane, PaneTransfer::Running);
    app.files_reply(pane, FileReply::Uploaded { id, remote: "/srv/file.zip".into() });
    assert!(app.needs_awake());
    app.transfer_offered(pane, PaneTransfer::None);
    assert!(!app.needs_awake());
}

#[test]
fn files_only_connection_opens_when_focused_and_closes_on_disconnect() {
    let (mut a, pane) = ssh_app();
    a.track_tab();
    a.open_tab(Profile::new("other", "Other", "shell", &[]));
    a.track_tab();
    a.ssh_event(pane, aster_proto::ssh::SshEvent::FilesOnly("box".into()));
    assert!(!a.files_open());
    a.active = 0;
    a.track_tab();
    assert_eq!(a.files_page().unwrap().pane, pane);
    assert!(matches!(requests(&mut a).as_slice(), [FileRequest::List { .. }]));
    a.write(pane, b"command".to_vec());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
    a.active = 1;
    a.track_tab();
    assert!(!a.files_open());
    a.active = 0;
    a.track_tab();
    assert!(a.files_open());
    a.exited(pane, Some(1));
    assert!(!a.files_open());
}

#[test]
fn file_menu_owns_the_pointer_until_dismissed() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    listed(&mut a, pane, "/");
    let rows = a.files_geometry().unwrap().rows;
    let (x, y) = (rows[0].1.x + 5.0, rows[0].1.y + 4.0);
    a.on_event(Event::MouseDown { x, y, button: MouseButton::Right, clicks: 1 });
    assert!(a.menu_open());
    a.on_event(Event::MouseMove { x, y: rows[2].1.y + 3.0 });
    assert_eq!(a.layer_mouse(crate::pointer::Owner::Base), (-1.0, -1.0));
    a.on_event(Event::Wheel { dx: 0.0, dy: -2.0 });
    assert!(!a.menu_open());
    assert_eq!(a.files_page().unwrap().scroll, 0.0);
}

#[test]
fn transfer_modal_returns_with_its_pane_and_activity_stays_on_its_tab() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.upload("C:/tmp/file.zip".into());
    let id = a.transfers_of(pane)[0].id;
    a.close_files();
    a.run(Action::SftpTransfers);
    assert!(a.global_transfers_open());
    a.open_default_tab();
    assert!(!a.global_transfers_open());
    assert!(a.global_transfer_geometry().is_none());
    assert!(a.tab_frame(0).progress.is_some());
    assert!(a.tab_frame(1).progress.is_none());
    a.run(Action::SftpTransfers);
    a.chrome = a.tab_chrome();
    let target = a.chrome.tabs[0].rect;
    a.on_event(Event::MouseDown { x: target.x + 8.0, y: target.y + 8.0, button: MouseButton::Left, clicks: 1 });
    assert_eq!(a.focused_pane(), Some(pane));
    assert_eq!(a.global_transfer_selected(), Some(id));
    a.files_reply(pane, FileReply::Uploaded { id, remote: "/srv/file.zip".into() });
    assert!(a.tab_frame(0).progress.is_none());
    key(&mut a, Key::Escape);
    assert!(!a.global_transfers_open());
    a.activate(1);
    assert!(a.global_transfers_open());
}

#[test]
fn file_headers_sort_each_column_keep_folders_first_and_preserve_selection() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    listed(&mut a, pane, "/");
    let page = a.files.as_mut().unwrap();
    page.selected = 1;
    page.entries[1].modified = Some(0);
    page.entries[1].mode = Some(0o600);
    for (column, rect) in a.files_geometry().unwrap().columns {
        let click = |app: &mut App| app.files_click(rect.x + 2.0, rect.y + 2.0, 1);
        if column != SortColumn::Name { click(&mut a); }
        assert_eq!(a.files_page().unwrap().entry(1).unwrap().name, "notes.txt");
        click(&mut a);
        let page = a.files_page().unwrap();
        assert!(page.entry(0).unwrap().dir && page.descending);
        assert_eq!(page.sort, column);
        assert_eq!(page.entry(1).unwrap().name, "photo.jpg");
        assert_eq!(page.entry(page.selected).unwrap().name, "notes.txt");
    }
}

#[test]
fn measured_breadcrumbs_omit_only_the_leading_components_when_space_runs_out() {
    let mut page = FilesPage::new(1, String::new());
    page.path = "/home/team".into();
    page.crumb_widths = vec![6.0, 43.0, 27.0];
    let layout = |w| breadcrumb_geometry(Rect::new(0.0, 0.0, w, 32.0), 1.0, &page);
    let all = layout(180.0);
    assert_eq!(all.len(), 3);
    assert!(all[1].2.w >= 55.0);
    let tail = layout(95.0);
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].1.path, page.path);
}

#[test]
fn address_field_edits_at_keyboard_and_pointer_caret_without_primary_clipboard() {
    use crate::primary_selection::{Field, FieldLayout};
    let (mut a, pane) = ssh_app();
    a.open_files();
    listed(&mut a, pane, "/home/я");
    a.files_key(Key::Char('L'), Mods { ctrl: true, ..Mods::NONE });
    key(&mut a, Key::Left);
    a.on_event(Event::Char('a'));
    key(&mut a, Key::Right);
    a.on_event(Event::Char('z'));
    assert_eq!(a.active_field().unwrap().1, "/home/aяz");
    let geo = a.files_geometry().unwrap();
    a.primary.layout.borrow_mut().push(FieldLayout { field: Field::FilePrompt(pane), text: "/home/aяz".into(), bounds: geo.path, ordered: None, stops: vec![(1, geo.path.x + 15.0)] });
    assert!(a.primary_field_down(geo.path.x + 15.0, geo.path.y + 3.0, MouseButton::Left, 1));
    a.primary_field_up();
    a.on_event(Event::Char('t'));
    assert_eq!(a.active_field().unwrap().1, "/thome/aяz");
    a.files_click(geo.filter.x + 1.0, geo.filter.y + 1.0, 1);
    assert!(a.files_page().unwrap().prompt.is_none());
    key(&mut a, Key::Down);
    assert_eq!(a.files_page().unwrap().selected, 1);
}

#[test]
fn transfer_history_is_bounded_collapsible_and_clears_only_finished_rows() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    let active = a.new_transfer(pane, "active".into(), false, false, None);
    for n in 0..105 {
        let id = a.new_transfer(pane, n.to_string(), false, false, None);
        a.files_reply(pane, FileReply::Downloaded { id, local: "file".into() });
    }
    assert_eq!(a.transfers.len(), 101);
    assert_eq!(a.transfers.iter().nth(1).unwrap().name, "5");
    let click = |app: &mut App, index: usize| {
        let button = app.files_geometry().unwrap().history.unwrap()[index];
        app.files_click(button.x + 2.0, button.y + 2.0, 1);
    };
    click(&mut a, 0);
    assert!(a.files_geometry().unwrap().transfers.is_empty());
    click(&mut a, 0);
    assert!(!a.files_geometry().unwrap().transfers.is_empty());
    click(&mut a, 1);
    assert_eq!(a.transfers.len(), 1);
    assert_eq!(a.transfers.iter().next().unwrap().id, active);
    click(&mut a, 2);
    assert!(a.files_geometry().unwrap().history.is_none());
}

#[test]
fn listing_cancels_delete_on_directory_change() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/one");
    a.browse("/two".into());
    key(&mut a, Key::Down);
    key(&mut a, Key::Down);
    key(&mut a, Key::Delete);
    assert!(matches!(a.files_page().unwrap().prompt, Some(Prompt::Delete { .. })));
    requests(&mut a);
    listed(&mut a, pane, "/two");
    assert!(a.files_page().unwrap().prompt.is_none());
    key(&mut a, Key::Enter);
    assert!(!requests(&mut a).iter().any(|r| matches!(r, FileRequest::Remove { .. })));
}

#[test]
fn filter_keys_follow_unicode_sort_selection_and_replacement() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    let id = a.files_page().unwrap().pending.unwrap();
    let entries = vec![entry("ЁЖ", false, 1), entry("Ёжик", true, 0), entry("ёж", false, 2), entry("Other", false, 0)];
    a.files_reply(pane, FileReply::Listing { id, path: "/dir".into(), entries });
    let page = a.files.as_mut().unwrap();
    let storage = page.shown.as_ptr();
    for query in ["ёЖ", "ёжик", "ёж", "", "ЁЖ"] {
        page.query = query.into();
        page.refilter();
        assert_eq!(page.shown.as_ptr(), storage);
        assert_eq!(page.rows(), match query { "ёжик" => 1, "" => 5, _ => 3 });
    }
    page.selected = 1;
    let selected = page.entry(1).unwrap().name.clone();
    for column in [SortColumn::Size, SortColumn::Size, SortColumn::Name, SortColumn::Name] {
        page.sort_by(column);
        assert_eq!(page.entry(page.selected).unwrap().name, selected);
        assert!(page.entry(0).unwrap().dir);
        assert!(page.entries.iter().zip(&page.names).all(|(entry, key)| entry.name.to_lowercase() == key.as_deref().unwrap_or(&entry.name)));
    }
    a.browse("/new".into());
    listed(&mut a, pane, "/new");
    a.files_text("ё");
    assert_eq!(a.files_page().unwrap().rows(), 0);
}

#[test]
fn closing_viewer_source_wakes_the_new_window_on_disconnect() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (mut owner, source) = ssh_app();
    owner.run(Action::OpenFiles);
    listed(&mut owner, source, "/");
    owner.files.as_mut().unwrap().select_row(1, Mods::NONE);
    owner.view_selected_in_split();
    let target = owner.focused_pane().unwrap();
    let wakes = Arc::new(AtomicUsize::new(0));
    let calls = wakes.clone();
    let mut viewer = App::new(Config::default(), vec![], true, None, Arc::new(move || { calls.fetch_add(1, Ordering::SeqCst); }));
    assert!(owner.move_live_pane(target, &mut viewer));
    wakes.store(0, Ordering::SeqCst);
    owner.close_pane(source);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    viewer.woken();
    assert!(viewer.file_viewers.contains_key(&target));
}

#[test]
fn split_view_reply_follows_moved_target_and_source() {
    use crate::file_viewer::Document;
    for move_source in [false, true] {
        let (mut owner, source) = ssh_app();
        owner.run(Action::OpenFiles);
        listed(&mut owner, source, "/");
        owner.files.as_mut().unwrap().select_row(1, Mods::NONE);
        owner.view_selected_in_split();
        let target = owner.focused_pane().unwrap();
        assert_ne!(source, target);
        let mut other = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
        assert!(owner.move_live_pane(if move_source { source } else { target }, &mut other));
        let (connection, viewer) = if move_source { (&mut other, &mut owner) } else { (&mut owner, &mut other) };
        let document = Arc::new(Document::from_text("ready".into(), false));
        let reply = |path: &str| FileReply::Viewed { remote: path.into(), target: Some(target), result: Ok(document.clone()) };
        connection.files_reply(source, reply("/old"));
        viewer.woken();
        assert!(!viewer.file_viewers.contains_key(&target));
        connection.files_reply(source, reply("/notes.txt"));
        viewer.woken();
        assert!(Arc::ptr_eq(&viewer.file_viewers[&target].document, &document));
        assert!(viewer.saved_files.contains_key(&target));
        viewer.close_pane(target);
        connection.files_reply(source, reply("/notes.txt"));
        assert!(!connection.file_viewers.contains_key(&target));
    }
}

#[test]
fn moving_waiting_viewer_keeps_the_request() {
    let (mut a, source) = ssh_app();
    let saved = crate::file_viewer::SavedFile::Remote { profile: a.panes[&source].source_profile.id.clone(), host: "box".into(), path: "/notes.txt".into(), transient: None };
    let target = a.restore_file_view(&saved);
    a.tabs[0].root.split(source, crate::panes::Side::Right, target);
    a.bind_restored_file_connections();
    assert_eq!(a.viewer_requests.counts(), (1, 1));
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    assert!(a.move_live_pane(target, &mut b));
    assert!(!b.file_viewers.contains_key(&target));
    a.set_ssh_forwards(source, vec![]);
    assert_eq!(requests(&mut a).len(), 1);
    a.files_reply(source, block_reply(target));
    b.woken();
    assert!(b.file_viewers.contains_key(&target));
}

fn split_request() -> (App, PaneId, PaneId) {
    let (mut owner, source) = ssh_app();
    owner.run(Action::OpenFiles);
    listed(&mut owner, source, "/");
    owner.files.as_mut().unwrap().select_row(1, Mods::NONE);
    owner.view_selected_in_split();
    let target = owner.focused_pane().unwrap();
    owner.take_effects();
    (owner, source, target)
}

fn block_reply(target: PaneId) -> FileReply {
    FileReply::Viewed { remote: "/notes.txt".into(), target: Some(target), result: Ok(Arc::new(crate::file_viewer::Document::from_text("~~~sh\necho one\n~~~".into(), true))) }
}

#[test]
fn split_view_accepts_checked_delivery_to_either_owner_once() {
    for move_source in [false, true] {
        for failed in [false, true] {
            let (mut a, source, target) = split_request();
            let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
            assert!(a.move_live_pane(if move_source { source } else { target }, &mut b));
            let (owner, viewer) = if move_source { (&mut b, &mut a) } else { (&mut a, &mut b) };
            viewer.files_reply(source + 100, block_reply(target));
            assert!(!viewer.file_viewers.contains_key(&target));
            viewer.files_reply(source, if failed {
                FileReply::Viewed { remote: "/notes.txt".into(), target: Some(target), result: Err("closed".into()) }
            } else { block_reply(target) });
            let doc = viewer.file_viewers[&target].document.clone();
            owner.woken();
            assert_eq!(owner.viewer_requests.counts(), (0, 0));
            assert_eq!(viewer.viewer_requests.counts(), (0, 0));
            owner.files_reply(source, block_reply(target));
            viewer.woken();
            assert!(Arc::ptr_eq(&doc, &viewer.file_viewers[&target].document));
        }
    }
}

#[test]
fn closing_moved_viewer_cancels_the_route_in_the_current_source_window() {
    let (mut a, source, target) = split_request();
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    let mut c = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    assert!(a.move_live_pane(target, &mut b));
    assert!(a.move_live_pane(source, &mut c));
    b.close_pane(target);
    c.woken();
    assert_eq!(c.viewer_requests.counts(), (0, 0));
    c.files_reply(source, block_reply(target));
    assert!(!c.file_viewers.contains_key(&target));
}

#[test]
fn moved_source_starts_waiting_read_once_on_connection() {
    let (mut a, source) = ssh_app();
    let saved = crate::file_viewer::SavedFile::Remote { profile: a.panes[&source].source_profile.id.clone(), host: "box".into(), path: "/notes.txt".into(), transient: None };
    let target = a.restore_file_view(&saved);
    a.tabs[0].root.split(source, crate::panes::Side::Right, target);
    a.bind_restored_file_connections();
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    assert!(a.move_live_pane(source, &mut b));
    assert!(!a.file_viewers.contains_key(&target));
    b.set_ssh_forwards(source, vec![]);
    b.set_ssh_forwards(source, vec![]);
    assert!(matches!(requests(&mut b).as_slice(), [FileRequest::View { target: Some(id), remote, .. }] if *id == target && remote == "/notes.txt"));
    b.files_reply(source, block_reply(target));
    a.woken();
    assert!(a.file_viewers.contains_key(&target));
}

#[test]
fn moved_remote_block_never_falls_back_to_another_session() {
    use crate::file_viewer::BlockAction;
    let (mut a, source, target) = split_request();
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    b.share_window_ids(a.pane_ids.clone(), Arc::new(1.into()));
    b.open_tab(Profile::new("local:other", "Other", "shell", &[]));
    let other = b.focused_pane().unwrap();
    assert!(a.move_live_pane(target, &mut b));
    a.files_reply(source, block_reply(target));
    b.woken();
    b.panes.get_mut(&other).unwrap().queued.clear();
    b.use_code_block(target, 0, BlockAction::Insert);
    b.use_code_block(target, 0, BlockAction::Run);
    assert!(b.panes[&other].queued.is_empty());
    assert!(b.paste_confirm.is_none());
    assert!(a.move_live_pane(source, &mut b));
    b.panes.get_mut(&source).unwrap().generation += 1;
    b.panes.get_mut(&source).unwrap().queued.clear();
    b.use_code_block(target, 0, BlockAction::Insert);
    assert!(b.panes[&source].queued.is_empty());
}

#[test]
fn listing_keeps_only_changed_lowercase_keys() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    let mut measurements = Vec::new();
    for (path, entries) in [
        ("/", (0..50_000).map(|i| entry(&format!("item{i:028}"), false, i)).collect()),
        ("/mixed", vec![entry("жук", true, 0), entry("Жук", false, 1), entry("a", false, 2), entry("İ", false, 3)]),
        ("/empty", vec![]),
    ] {
        if path != "/" { a.browse(path.into()); }
        let id = a.files_page().unwrap().pending.unwrap();
        a.files_reply(pane, FileReply::Listing { id, path: path.into(), entries });
        let page = a.files.as_mut().unwrap();
        page.sort_by(SortColumn::Size);
        page.sort_by(SortColumn::Size);
        let bytes = page.names.capacity() * size_of::<Option<Box<str>>>() + page.names.iter().flatten().map(|key| key.len()).sum::<usize>();
        measurements.push((page.names.iter().flatten().count(), bytes));
    }
    assert_eq!(measurements, [(0, 0), (2, 4 * size_of::<Option<Box<str>>>() + "жук".len() + "İ".to_lowercase().len()), (0, 0)]);
}

fn preview_target(a: &mut App) -> Option<PaneId> {
    let list = requests(a);
    let [FileRequest::View { preview: true, target, .. }] = list.as_slice() else { panic!("{list:?}") };
    *target
}

#[test]
fn old_preview_cannot_replace_a_new_listing_or_open_after_close() {
    for close in [false, true] {
        let (mut a, pane) = ssh_app();
        a.open_files();
        listed(&mut a, pane, "/");
        requests(&mut a);
        a.files.as_mut().unwrap().select_row(1, Mods::NONE);
        key(&mut a, Key::Space);
        let target = preview_target(&mut a);
        if close { a.close_files(); } else { a.browse("/other".into()); listed(&mut a, pane, "/other"); }
        let doc = Arc::new(crate::file_viewer::Document::from_text("old".into(), false));
        a.files_reply(pane, FileReply::Viewed { remote: "/notes.txt".into(), target, result: Ok(doc) });
        assert_eq!(a.tabs.len(), 1);
        assert_eq!(a.files.is_none(), close);
    }
}

#[test]
fn preview_burst_keeps_only_the_last_request_and_discards_the_first_error() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    listed(&mut a, pane, "/");
    requests(&mut a);
    a.files.as_mut().unwrap().select_row(1, Mods::NONE);
    key(&mut a, Key::Space);
    let target = preview_target(&mut a);
    a.files.as_mut().unwrap().select_row(2, Mods::NONE);
    for _ in 0..50 { key(&mut a, Key::Space); }
    assert!(requests(&mut a).is_empty());
    a.files_reply(pane, FileReply::Viewed { remote: "/notes.txt".into(), target, result: Err("expired".into()) });
    let target = preview_target(&mut a);
    assert!(a.files.is_some());
    let doc = Arc::new(crate::file_viewer::Document::from_text("new".into(), false));
    a.files_reply(pane, FileReply::Viewed { remote: "/photo.jpg".into(), target, result: Ok(doc) });
    assert!(a.files.is_none());
    assert_eq!(a.tabs.len(), 2);
}

fn click_remote_link(a: &mut App, target: PaneId) {
    let viewer = a.file_viewers.get_mut(&target).unwrap();
    viewer.document = Arc::new(crate::file_viewer::Document::from_text("[next](next.md)".into(), true));
    viewer.links.push((Rect::new(0.0, 0.0, 20.0, 20.0), 0, 7..14));
    a.viewer_click(target, 5.0, 5.0);
}

#[test]
fn moved_viewer_routes_relative_links_to_the_current_connection_owner() {
    let (mut a, source, target) = split_request();
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    b.share_window_ids(Arc::new(std::sync::atomic::AtomicU64::new(100)), Arc::new(std::sync::atomic::AtomicU64::new(100)));
    assert!(a.move_live_pane(target, &mut b));
    b.files_reply(source, block_reply(target));
    click_remote_link(&mut b, target);
    let next = b.focused_pane().unwrap();
    assert!(requests(&mut b).is_empty());
    a.woken();
    assert_ne!(target, next);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/next.md".into(), target: Some(next), preview: false }]);
    b.files_reply(source, FileReply::Viewed { remote: "/next.md".into(), target: Some(next), result: Ok(Arc::new(crate::file_viewer::Document::from_text("next".into(), false))) });
    assert_eq!(b.file_viewers[&next].remote_generation, Some(a.panes[&source].generation));
}

#[test]
fn reconnect_invalidates_links_from_existing_remote_documents() {
    let (mut a, source, target) = split_request();
    a.files_reply(source, block_reply(target));
    let p = a.panes.get_mut(&source).unwrap();
    p.retry_launch = p.pending.take().map(Box::new);
    let generation = p.generation;
    a.restart_session(source);
    assert_ne!(a.panes[&source].generation, generation);
    requests(&mut a);
    click_remote_link(&mut a, target);
    assert!(requests(&mut a).is_empty());
}

#[test]
fn unknown_size_progress_reports_bytes_and_speed_until_completion_or_failure() {
    for fail in [false, true] {
        let (mut a, pane) = ssh_app();
        a.download_from(pane, "/file".into());
        let id = a.transfers.iter().next().unwrap().id;
        assert_eq!(a.transfers.get(id).unwrap().description(), crate::i18n::t("Preparing…"));
        a.transfers.get_mut(id).unwrap().sample_at -= std::time::Duration::from_secs(1);
        a.files_reply(pane, FileReply::Progress { id, done: 4096, total: 0 });
        let text = a.transfers.get(id).unwrap().description();
        assert!(text.contains(&human_size(4096)) && text.contains('/') && !text.contains('%'), "{text}");
        assert_eq!(a.transfer_progress(0).unwrap().state, aster_vt::ProgressState::Indeterminate);
        if fail {
            a.files_reply(pane, FileReply::Failed { id: Some(id), error: "cancelled".into() });
            assert!(matches!(a.transfers.get(id).unwrap().state, TransferState::Failed(_)));
        } else {
            a.files_reply(pane, FileReply::Progress { id, done: 4096, total: 4096 });
            assert_eq!(a.transfer_progress(0).unwrap().percent, 100);
            a.files_reply(pane, FileReply::Downloaded { id, local: "file".into() });
        }
        assert!(a.transfer_progress(0).is_none());
    }
}

#[test]
fn ordered_entries_delay_keys_until_filtering_and_still_sort_other_columns() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    let id = a.files_page().unwrap().pending.unwrap();
    let entries = vec![entry("Docs", true, 0), entry("A", false, 9), entry("a", false, 2), entry("Z", false, 1)];
    a.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries: entries.clone() });
    let page = a.files.as_mut().unwrap();
    assert_eq!(page.entries, entries);
    assert!(page.names.is_empty());
    page.query = "A".into();
    page.refilter();
    assert_eq!(page.shown, [1, 2]);
    page.sort_by(SortColumn::Size);
    assert_eq!(page.entry(page.selected).unwrap().name, "A");
    assert_eq!(page.entry(0).unwrap().name, "a");
}

#[test]
fn transfer_index_preserves_latest_ids_and_moves_active_rows() {
    let (mut owner, pane) = ssh_app();
    let ids: Vec<_> = (0..4096).map(|i| owner.new_transfer(pane, i.to_string(), false, false, None)).collect();
    for &id in ids.iter().skip(1).rev() {
        owner.files_reply(pane, FileReply::Progress { id, done: 8, total: 9 });
        owner.files_reply(pane, FileReply::Failed { id: Some(id), error: String::new() });
    }
    assert_eq!(owner.transfers.len(), 101);
    assert_eq!(owner.transfers.iter().nth(1).unwrap().id, ids[3996]);
    let mut dest = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    assert!(owner.move_live_pane(pane, &mut dest));
    assert!(owner.transfers.is_empty());
    assert!(dest.transfer_progress(0).is_some());
    dest.end_file_transfers(pane);
    assert!(dest.transfer_progress(0).is_none());
    assert_eq!(dest.transfers.len(), 100);
    assert!(dest.transfers.get(ids[0]).is_none());
}

fn standalone_viewer() -> (App, PaneId) {
    let (mut a, pane) = ssh_app();
    a.panes.get_mut(&pane).unwrap().profile.viewer = true;
    a.saved_files.insert(pane, crate::file_viewer::SavedFile::Remote { profile: "ssh:box".into(), host: "box".into(), path: "/original".into(), transient: None });
    a.set_ssh_forwards(pane, vec![]);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/original".into(), preview: false, target: Some(pane) }]);
    (a, pane)
}

#[test]
fn standalone_restored_view_reissues_read_after_reconnect() {
    let (mut a, pane) = standalone_viewer();
    a.abandon_file_reads(pane);
    a.panes.get_mut(&pane).unwrap().generation += 1;
    a.set_ssh_forwards(pane, vec![]);
    a.set_ssh_forwards(pane, vec![]);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/original".into(), preview: false, target: Some(pane) }]);
    let doc = Arc::new(crate::file_viewer::Document::from_text("loaded".into(), false));
    a.files_reply(pane, FileReply::Viewed { remote: "/original".into(), target: Some(pane), result: Ok(doc.clone()) });
    a.set_ssh_forwards(pane, vec![]);
    assert!(Arc::ptr_eq(&a.file_viewers[&pane].document, &doc));
    assert!(requests(&mut a).is_empty());
}

#[test]
fn preview_from_standalone_viewer_preserves_loaded_document_and_releases_slot() {
    for fail in [true, false] {
        let (mut a, pane) = standalone_viewer();
        let doc = Arc::new(crate::file_viewer::Document::from_text("original".into(), false));
        a.files_reply(pane, FileReply::Viewed { remote: "/original".into(), target: Some(pane), result: Ok(doc.clone()) });
        a.open_files();
        listed(&mut a, pane, "/");
        requests(&mut a);
        a.files.as_mut().unwrap().select_row(1, Mods::NONE);
        key(&mut a, Key::Space);
        let target = preview_target(&mut a);
        let result = if fail { Err("error".into()) } else { Ok(Arc::new(crate::file_viewer::Document::from_text("preview".into(), false))) };
        a.files_reply(pane, FileReply::Viewed { remote: "/notes.txt".into(), target, result });
        assert!(Arc::ptr_eq(&a.file_viewers[&pane].document, &doc));
        assert!(a.viewer_requests.previews.is_empty());
        assert_eq!(a.tabs.len(), if fail { 1 } else { 2 });
        if fail {
            a.files.as_mut().unwrap().select_row(2, Mods::NONE);
            key(&mut a, Key::Space);
            assert_eq!(preview_target(&mut a), Some(pane));
        }
    }
}

#[test]
fn open_files_during_text_login_does_not_lose_navigation() {
    let (mut a, pane) = ssh_app();
    a.ssh_forwards.remove(&pane);
    a.panes.get_mut(&pane).unwrap().ssh_connecting = true;
    a.run(Action::OpenFiles);
    assert!(!a.files_open());
    assert!(requests(&mut a).is_empty());
    a.ssh_event(pane, aster_proto::ssh::SshEvent::ConnectedHost("box".into()));
    a.run(Action::OpenFiles);
    assert!(!a.files_open());
    a.set_ssh_forwards(pane, vec![]);
    a.run(Action::OpenFiles);
    assert!(matches!(requests(&mut a).as_slice(), [FileRequest::List { .. }]));
}

#[test]
fn undo_after_exit_finishes_transfers() {
    let (mut a, pane) = ssh_app();
    a.config.terminal.undo_close_seconds = 10;
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/srv");
    a.upload("tmp/file.zip".into());
    a.close_files();
    a.panes.get_mut(&pane).unwrap().files_only = true;
    assert!(a.needs_awake());
    a.close_user_tab(0);
    assert!(a.awaiting_undo(pane));
    a.exited(pane, None);
    a.run(Action::ReopenTab);
    assert_eq!(a.focused_pane(), Some(pane));
    assert!(!a.panes[&pane].files_only);
    assert!(!a.needs_awake());
    assert!(matches!(a.transfers_of(pane)[0].state, TransferState::Failed(_)));
    a.exited(pane, None);
    assert_eq!(a.transfers_of(pane).len(), 1);
    assert!(!a.needs_awake());
}

#[test]
fn click_uses_presented_row_mid_scroll_files_and_context() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    let entries = (0..60).map(|i| entry(&format!("{i:02}.txt"), false, 14)).collect();
    let (id, _) = list_request(&mut a);
    a.files_reply(pane, FileReply::Listing { id, path: "/".into(), entries });
    let geo = a.files_geometry().unwrap();
    let start = std::time::Instant::now();
    let target = geo.rows[0].1.h * 3.0;
    a.files.as_mut().unwrap().scroll = target;
    a.list_motion.files.retarget(0.0, target, true, start);
    let offset = a.list_motion.files.sample(target, geo.height - geo.list.h, true, start + crate::motion::SLIDE / 4, &mut false);
    let rows = visible_rows(geo.list, a.ui(), a.files.as_ref().unwrap().rows(), offset);
    let (index, rect) = rows[2];
    let (x, y) = (rect.x + 12.0, rect.y + rect.h / 2.0);
    a.files_click(x, y, 1);
    assert!(a.files.as_ref().unwrap().selected_row(index));
    a.files.as_mut().unwrap().select_row(0, Mods::NONE);
    a.files_context_menu(x, y);
    assert!(a.files.as_ref().unwrap().selected_row(index));
}

#[test]
fn image_paste_rechecks_remote_readiness() {
    let (mut a, pane) = ssh_app();
    a.config.clipboard.paste_images = true;
    a.panes.get_mut(&pane).unwrap().pending = None;
    let generation = a.panes[&pane].generation;
    a.ssh_forwards.remove(&pane);
    a.image_paste_saved(pane, generation, "private.png".into());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. } | Effect::Files { .. })));
    assert!(a.image_paste_target().is_none());
    a.set_ssh_forwards(pane, vec![]);
    a.image_paste_saved(pane, generation, "private.png".into());
    assert!(matches!(requests(&mut a).as_slice(), [FileRequest::PasteImage { .. }]));
}

#[test]
fn a_transfer_question_waits_for_the_layer_above_and_for_a_pause() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/");
    requests(&mut a);
    a.files.as_mut().unwrap().select_row(1, Mods::NONE);
    a.download_selected();
    let sent = requests(&mut a);
    let [FileRequest::Download { id, .. }] = sent.as_slice() else { panic!() };
    let id = *id;
    let asked = |a: &App| a.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::TransferCollision(id));
    a.edit_paste("draft".into(), vec![pane], false);
    a.files_reply(pane, FileReply::Collision { id, path: "notes.txt".into(), replaceable: true });
    assert!(a.overlay.is_none());
    key(&mut a, Key::Escape);
    assert!(asked(&a));
    requests(&mut a);
    key(&mut a, Key::Enter);
    assert!(asked(&a) && requests(&mut a).is_empty());
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter);
    assert!(!asked(&a) && !requests(&mut a).is_empty());
}

#[test]
fn the_keyboard_sorts_by_each_column_and_opens_the_file_menu() {
    let (mut a, pane) = ssh_app();
    a.open_files();
    listed(&mut a, pane, "/");
    let columns: Vec<_> = a.files_geometry().unwrap().columns.iter().map(|(column, _)| *column).collect();
    assert!(columns.len() > 1);
    for next in columns.iter().cycle().skip(1).take(columns.len()) {
        key(&mut a, Key::F(3));
        let page = a.files_page().unwrap();
        assert_eq!((page.sort, page.descending), (*next, false));
    }
    a.on_event(Event::Key { key: Key::F(3), mods: Mods { shift: true, ..Mods::NONE }, pressed: true });
    let page = a.files_page().unwrap();
    assert_eq!((page.sort, page.descending), (SortColumn::Name, true));
    key(&mut a, Key::Down);
    key(&mut a, Key::Apps);
    assert!(a.menu.as_ref().is_some_and(|menu| menu.selected == Some(0)));
}
