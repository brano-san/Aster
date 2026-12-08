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
fn preview_and_batch_collision_choices_follow_the_file_selection() {
    let (mut a, pane) = ssh_app();
    a.run(Action::OpenFiles);
    listed(&mut a, pane, "/");
    requests(&mut a);
    a.files.as_mut().unwrap().select_row(1, Mods::NONE);
    key(&mut a, Key::Space);
    assert_eq!(requests(&mut a), [FileRequest::View { remote: "/notes.txt".into(), preview: true, target: None }]);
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
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { pane: p, bytes } if *p == pane && bytes == b"'/tmp/aster-paste-123 (1).png'")));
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
