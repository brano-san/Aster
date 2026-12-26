use super::*;

fn manifest(platforms: &str) -> String {
    format!(r#"{{"version":"0.9.0","notes":" Faster scrolling \n","pub_date":"2026-11-21T10:00:00Z","platforms":{{{platforms}}}}}"#)
}

#[test]
fn manifest_gives_the_release_for_this_platform() {
    let text = manifest(r#""windows-x86_64":{"url":"https://example.com/aster-0.9.0-x86_64-windows.zip","signature":"AAAA"},"linux-x86_64":{"url":"https://example.com/aster.tar.gz","signature":"QUJD"}"#);
    let win = parse_manifest(&text, WINDOWS).unwrap();
    assert_eq!(win, Release { version: "0.9.0".into(), notes: "Faster scrolling".into(), url: "https://example.com/aster-0.9.0-x86_64-windows.zip".into(), signature: "AAAA".into() });
    assert_eq!(parse_manifest(&text, LINUX).unwrap().url, "https://example.com/aster.tar.gz");
}

#[test]
fn manifest_without_this_platform_or_broken_is_an_error() {
    let only_linux = manifest(r#""linux-x86_64":{"url":"https://example.com/a.tar.gz","signature":"QUJD"}"#);
    let err = parse_manifest(&only_linux, WINDOWS).unwrap_err();
    assert!(err.contains("0.9.0") && err.contains(WINDOWS), "{err}");
    assert!(parse_manifest("not json", WINDOWS).is_err());
    assert!(parse_manifest(r#"{"version":"soon","platforms":{}}"#, WINDOWS).is_err());
    let plain_http = manifest(r#""windows-x86_64":{"url":"http://example.com/a.zip","signature":"QUJD"}"#);
    assert!(parse_manifest(&plain_http, WINDOWS).is_err(), "only https downloads");
    let bad_signature = manifest(r#""windows-x86_64":{"url":"https://example.com/a.zip","signature":"*!"}"#);
    assert!(parse_manifest(&bad_signature, WINDOWS).is_err());
}

#[test]
fn local_files_are_allowed_only_from_a_local_description() {
    let text = manifest(r#""windows-x86_64":{"url":"file:///C:/updates/aster.zip","signature":"QUJD"}"#);
    assert!(parse_manifest(&text, WINDOWS).is_err());
    assert_eq!(parse_manifest_since(&text, WINDOWS, "0.1.0", true).unwrap().url, "file:///C:/updates/aster.zip");
    assert_eq!(local_path("file:///C:/updates/aster.zip"), Some("C:/updates/aster.zip"));
    assert_eq!(local_path("file:///tmp/aster.tar.gz"), Some("/tmp/aster.tar.gz"));
    assert_eq!(local_path("https://example.com/a.zip"), None);
}

#[test]
fn skipped_releases_show_each_version_once_newest_first() {
    let text = r#"{"version":"0.11.0","notes":"latest","history":[
        {"version":"v0.9.0","notes":"nine"},{"version":"0.8.0","notes":"already installed"},
        {"version":"0.11.0","notes":"duplicate"},{"version":"0.10.0","notes":"ten"},
        {"version":"0.12.0","notes":"future"},{"version":"invalid","notes":"bad"}],
        "platforms":{"linux-x86_64":{"url":"https://x/a","signature":"QUJD"}}}"#;
    let notes = |installed| parse_manifest_since(text, LINUX, installed, false).unwrap().notes;
    assert_eq!(notes("0.8.0"), "## 0.11.0\n\nlatest\n\n## 0.10.0\n\nten\n\n## 0.9.0\n\nnine");
    assert_eq!(notes("0.10.0"), "latest");
}

#[test]
fn rendered_manifest_parses_back() {
    let text = render_manifest("1.2.3", "Notes\nline two", "2026-11-21T10:00:00Z", &[(WINDOWS, "https://x/a.zip".into(), "QUJD".into()), (LINUX, "https://x/a.tar.gz".into(), "REVG".into())]);
    let r = parse_manifest(&text, LINUX).unwrap();
    assert_eq!((r.version.as_str(), r.notes.as_str(), r.url.as_str(), r.signature.as_str()), ("1.2.3", "Notes\nline two", "https://x/a.tar.gz", "REVG"));
    assert!(text.contains("\"pub_date\": \"2026-11-21T10:00:00Z\""));
}

#[test]
fn release_assets_map_to_platform_keys() {
    assert_eq!(platform_of_asset("aster-0.9.0-x86_64-windows.zip"), Some(WINDOWS));
    assert_eq!(platform_of_asset("aster-0.9.0-x86_64-linux.tar.gz"), Some(LINUX));
    assert_eq!(platform_of_asset("aster_0.9.0_amd64.deb"), None);
    assert_eq!(platform_of_asset("other-0.9.0-x86_64-windows.zip"), None);
}

#[test]
fn only_strictly_newer_versions_count() {
    assert!(newer("0.8.1", "0.8.0"));
    assert!(newer("0.10.0", "0.9.9"), "numeric, not text order");
    assert!(newer("1.0", "0.99.99"));
    assert!(newer("v0.9.0", "0.8.0"));
    assert!(newer("0.9.0", "0.9.0-rc.1"), "a release beats its pre-release");
    assert!(!newer("0.9.0-rc.1", "0.9.0"));
    assert!(!newer("0.8.0", "0.8.0"));
    assert!(!newer("0.8.0.0", "0.8.0"));
    assert!(!newer("0.7.9", "0.8.0"));
    assert!(!newer("garbage", "0.8.0"));
    assert!(!newer("1.0.0", "garbage"));
}

#[test]
fn base64_round_trips_and_rejects_noise() {
    for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
        let text = base64_encode(bytes);
        assert_eq!(base64_decode(&text).as_deref(), Some(bytes), "{text}");
    }
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_decode("Zm8").as_deref(), Some(&b"fo"[..]));
    assert_eq!(base64_decode("Zm9v YmFy"), None);
    assert_eq!(base64_decode("Zm9=x"), None);
}

#[test]
fn percent_needs_a_known_total() {
    assert_eq!(percent(42, Some(100)), Some(42));
    assert_eq!(percent(150, Some(100)), Some(100));
    assert_eq!(percent(5, None), None);
    assert_eq!(percent(5, Some(0)), None);
}

mod notice {
    use super::super::*;
    use crate::app::{App, Effect};
    use crate::config::Config;
    use crate::input::{Event, MouseButton};
    use aster_gfx::text::Gfx;
    use std::sync::Arc;

    use crate::support::Mono;

    fn app_with(config: Config) -> (App, Gfx<Mono>) {
        let mut a = App::new(config, Vec::new(), true, None, Arc::new(|| {}));
        a.set_viewport(1000, 700, 1.0);
        let mut g = Gfx::new(Mono, 1024);
        a.frame(&mut g, false);
        a.take_effects();
        (a, g)
    }

    fn app() -> (App, Gfx<Mono>) {
        app_with(Config::default())
    }

    fn release(notes: &str) -> Release {
        Release { version: "9.1.0".into(), notes: notes.into(), url: "https://example.com/aster.zip".into(), signature: "QUJD".into() }
    }

    fn requests(a: &mut App) -> Vec<UpdateRequest> {
        a.take_effects().into_iter().filter_map(|e| if let Effect::Update(r) = e { Some(r) } else { None }).collect()
    }

    fn click(a: &mut App, g: &mut Gfx<Mono>, button: NoticeButton) {
        a.frame(g, false);
        let r = a.update_geometry().unwrap().buttons.into_iter().find(|(b, _)| *b == button).map(|(_, r)| r).unwrap_or_else(|| panic!("{button:?} is not shown"));
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
        a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    }

    #[test]
    fn the_start_check_follows_the_setting() {
        let (mut a, _) = app();
        a.check_updates_on_start();
        assert_eq!(requests(&mut a), [UpdateRequest::Check { manual: false }]);
        let mut config = Config::default();
        config.updates.check_automatically = false;
        let (mut off, _) = app_with(config);
        off.check_updates_on_start();
        assert!(requests(&mut off).is_empty());
    }

    #[test]
    fn a_found_release_shows_a_notice_and_install_downloads_it() {
        let (mut a, mut g) = app();
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release("## 9.1.0\n\n- Faster"))) });
        let notice = a.update_notice().unwrap();
        assert_eq!((notice.stage, notice.buttons()), (Stage::Offer, vec![NoticeButton::Install, NoticeButton::Notes, NoticeButton::Later]));
        assert!(notice.title().contains("9.1.0"));
        click(&mut a, &mut g, NoticeButton::Install);
        assert_eq!(requests(&mut a), [UpdateRequest::Install(release("## 9.1.0\n\n- Faster"))]);
        assert_eq!(a.update_notice().unwrap().stage, Stage::Downloading);
        a.on_update(UpdateEvent::Progress { received: 50, total: Some(200) });
        let notice = a.update_notice().unwrap();
        assert_eq!((notice.fraction(), notice.status()), (Some(0.25), "Downloading… 25%".to_owned()));
        a.on_update(UpdateEvent::Installing);
        assert_eq!(a.update_notice().unwrap().stage, Stage::Installing);
        assert!(a.update_notice().unwrap().buttons().is_empty());
    }

    #[test]
    fn a_two_step_shortcut_finishes_while_the_notice_has_the_focus() {
        use crate::input::{Key, Mods};
        use crate::support::press;
        let (mut a, mut g) = app();
        a.set_config(Config::parse("[hotkeys]\nsettings = ['Ctrl+F12 A']\n").unwrap());
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release(""))) });
        a.frame(&mut g, false);
        a.run(crate::keymap::Action::UpdateNotice);
        assert!(!a.settings_open());
        press(&mut a, Key::F(12), Mods { ctrl: true, ..Mods::NONE });
        press(&mut a, Key::Char('A'), Mods::NONE);
        assert!(a.settings_open() && !a.keymap.is_pending());
    }

    #[test]
    fn the_notice_is_operated_from_the_keyboard_and_keeps_keys_from_the_shell() {
        use crate::input::{Key, Mods};
        use crate::support::{press, typed};
        let (mut a, mut g) = app();
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release("- Faster"))) });
        a.frame(&mut g, false);
        let writes = |a: &mut App| a.take_effects().iter().filter(|e| matches!(e, Effect::Write { .. })).count();
        a.take_effects();
        a.on_event(Event::Focus(true));
        assert!(a.terminal_has_focus());
        a.run(crate::keymap::Action::UpdateNotice);
        assert!(!a.terminal_has_focus());
        writes(&mut a);
        press(&mut a, Key::Right, Mods::NONE);
        press(&mut a, Key::Space, Mods::NONE);
        typed(&mut a, " x");
        assert!(a.update_notice().unwrap().notes_open);
        assert_eq!(writes(&mut a), 0);
        press(&mut a, Key::Escape, Mods::NONE);
        assert!(a.update_notice().is_none() && a.terminal_has_focus());
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release(""))) });
        a.run(crate::keymap::Action::UpdateNotice);
        press(&mut a, Key::Enter, Mods::NONE);
        assert_eq!(requests(&mut a), [UpdateRequest::Install(release(""))]);
        press(&mut a, Key::Escape, Mods::NONE);
        assert_eq!(a.update_notice().unwrap().stage, Stage::Downloading);
        assert!(a.terminal_has_focus());
    }

    #[test]
    fn cancel_waits_for_the_worker_and_offers_a_retry() {
        let (mut a, mut g) = app();
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release(""))) });
        assert_eq!(a.update_notice().unwrap().buttons(), [NoticeButton::Install, NoticeButton::Later]);
        click(&mut a, &mut g, NoticeButton::Install);
        requests(&mut a);
        click(&mut a, &mut g, NoticeButton::Cancel);
        assert_eq!(requests(&mut a), [UpdateRequest::Cancel]);
        assert!(a.update_notice().unwrap().buttons().is_empty() && a.update_notice().unwrap().status() == "Cancelling…");
        a.on_update(UpdateEvent::Failed(error_cancelled()));
        let notice = a.update_notice().unwrap();
        assert_eq!((notice.stage, notice.status()), (Stage::Failed, error_cancelled()));
        click(&mut a, &mut g, NoticeButton::Retry);
        assert!(matches!(requests(&mut a)[..], [UpdateRequest::Install(_)]));
        a.on_update(UpdateEvent::ReadOnly("C:\\Program Files\\Aster".into()));
        assert_eq!(a.update_notice().unwrap().buttons(), [NoticeButton::OpenReleases, NoticeButton::Later]);
        click(&mut a, &mut g, NoticeButton::OpenReleases);
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(url) if url == RELEASES_URL)));
        assert!(a.update_notice().is_none());
    }

    #[test]
    fn later_hides_the_notice_and_a_new_check_does_not_interrupt_a_download() {
        let (mut a, mut g) = app();
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release(""))) });
        click(&mut a, &mut g, NoticeButton::Later);
        assert!(a.update_notice().is_none());
        a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release(""))) });
        click(&mut a, &mut g, NoticeButton::Install);
        assert_eq!(requests(&mut a), [UpdateRequest::Install(release(""))]);
        a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release("other"))) });
        assert_eq!(a.update_notice().unwrap().stage, Stage::Downloading);
        a.run(crate::keymap::Action::CheckForUpdates);
        assert!(requests(&mut a).is_empty(), "no second check while downloading");
    }

    #[test]
    fn a_manual_check_says_when_aster_is_up_to_date_or_the_check_failed() {
        let (mut a, _) = app();
        a.run(crate::keymap::Action::CheckForUpdates);
        assert_eq!(requests(&mut a), [UpdateRequest::Check { manual: true }]);
        assert_eq!(a.tab_toast.as_ref().map(|t| t.text.as_str()), Some("Checking for updates…"));
        a.on_update(UpdateEvent::Checked { manual: true, found: Ok(None) });
        assert_eq!(a.tab_toast.as_ref().map(|t| t.text.clone()), Some(format!("Aster {CURRENT} is up to date")));
        a.on_update(UpdateEvent::Checked { manual: true, found: Err("offline".into()) });
        assert_eq!(a.tab_toast.as_ref().map(|t| t.text.as_str()), Some("Could not check for updates: offline"));
        a.tab_toast = None;
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(None) });
        a.on_update(UpdateEvent::Checked { manual: false, found: Err("offline".into()) });
        assert!(a.tab_toast.is_none() && a.update_notice().is_none(), "automatic checks stay silent");
    }

    #[test]
    fn release_notes_open_wrapped_inside_the_notice_and_scroll() {
        let (mut a, mut g) = app();
        let notes = (1..=30).map(|n| format!("- change number {n} with a long description that needs more than one line to fit")).collect::<Vec<_>>().join("\n");
        a.on_update(UpdateEvent::Checked { manual: false, found: Ok(Some(release(&format!("## 9.1.0\n\n{notes}")))) });
        click(&mut a, &mut g, NoticeButton::Notes);
        a.frame(&mut g, false);
        let notice = a.update_notice().unwrap();
        assert!(notice.notes_shown() && notice.wrapped.len() > 30);
        assert_eq!(notice.wrapped[0], "9.1.0");
        assert!(notice.wrapped[2].starts_with("\u{2022} change number 1"));
        let geo = a.update_geometry().unwrap();
        assert!(a.chrome.content.contains(geo.frame.x, geo.frame.y) && geo.frame.right() <= a.chrome.content.right());
        assert_eq!(notice.visible_notes().len(), NOTES_VISIBLE);
        let notes_rect = geo.notes.unwrap();
        a.on_event(Event::MouseMove { x: notes_rect.x + 5.0, y: notes_rect.y + 5.0 });
        a.on_event(Event::Wheel { dx: 0.0, dy: -1.0 });
        assert_eq!(a.update_notice().unwrap().notes_scroll, 3);
        assert_eq!(a.update_notice().unwrap().button_widths.len(), 3);
        assert_eq!(a.update_notice().unwrap().buttons()[1].label(true), "Hide notes");
    }

    #[test]
    fn note_wrap_cache_preserves_scroll_and_resets_for_new_content() {
        let (mut a, mut g) = app();
        a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release(&"note with words ".repeat(600)))) });
        a.press_update(NoticeButton::Notes);
        a.frame(&mut g, false);
        a.update_notice.as_mut().unwrap().notes_scroll = 3;
        let key = a.update_notice().unwrap().wrap_key;
        assert!(key.is_some());
        a.frame(&mut g, false);
        assert_eq!(a.update_notice().unwrap().notes_scroll, 3);
        a.set_viewport(260, 500, 1.0);
        a.frame(&mut g, false);
        assert_ne!(a.update_notice().unwrap().wrap_key, key);
        a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release("changed"))) });
        assert!(a.update_notice().unwrap().wrap_key.is_none());
        a.press_update(NoticeButton::Notes);
        a.frame(&mut g, false);
        assert_eq!(a.update_notice().unwrap().wrapped, ["changed"]);
    }

    #[test]
    fn markdown_notes_become_plain_lines() {
        assert_eq!(note_lines("## 1.0\n\n\n* **Bold** item\n- `code` item\nplain\n\n"), ["1.0", "", "\u{2022} Bold item", "\u{2022} code item", "plain"]);
    }
}

#[test]
fn notes_rewrap_on_ui_family_change() {
    use crate::{app::App, config::Config, support::Mono};
    use aster_gfx::text::{FontMetrics, FontStyle, Gfx, GlyphBitmap, GlyphKey, ShapedText, TextBackend};
    struct Family(bool);
    impl TextBackend for Family {
        fn set_ui_family(&mut self, name: &str) -> bool { self.0 = name == "wide"; true }
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
            Mono.shape(text, style, out);
            if self.0 {
                out.width *= 2.0;
                for glyph in &mut out.glyphs {
                    glyph.x *= 2.0;
                    glyph.cluster_x *= 2.0;
                }
            }
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool { Mono.rasterize(key, out) }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { Mono.metrics(style) }
    }
    let mut a = App::new(Config::default(), vec![], true, None, std::sync::Arc::new(|| {}));
    let mut g = Gfx::new(Family(false), 1024);
    a.set_viewport(1000, 700, 1.0);
    let notes = "one two three four five ".repeat(20);
    let release = Release { version: "9.1.0".into(), notes: notes.clone(), url: String::new(), signature: String::new() };
    a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release)) });
    a.press_update(NoticeButton::Notes);
    a.frame(&mut g, false);
    let previous = a.update_notice().unwrap().wrapped.len();
    let mut config = a.config().clone();
    config.appearance.ui_font = "wide".into();
    a.set_config(config);
    a.frame(&mut g, false);
    let notice = a.update_notice().unwrap();
    let (width, style, ..) = notice.wrap_key.unwrap();
    assert!(notice.wrapped.len() > previous);
    assert!(notice.wrapped.iter().all(|line| g.measure(line, style) <= width));
    assert!(notice.wrapped.join(" ").split_whitespace().eq(notes.split_whitespace()));
}

#[test]
fn verified_document_skips_the_second_eight_mib_parse() {
    let source = manifest(r#""windows-x86_64":{"url":"https://example.test/a","signature":"QUJD"}"#);
    let mut doc: Json = serde_json::from_str(&source).unwrap();
    doc["extra"] = Json::String(String::new());
    let limit = 8 * 1024 * 1024;
    doc["extra"] = Json::String("x".repeat(limit - doc.to_string().len()));
    PARSED_BYTES.set(0);
    let expected = parse_manifest_since(&doc.to_string(), WINDOWS, "0.8.0", false);
    assert_eq!(PARSED_BYTES.get(), limit);
    PARSED_BYTES.set(0);
    let release = parse_manifest_value(&doc, WINDOWS, "0.8.0", false);
    assert_eq!(release, expected);
    assert_eq!(PARSED_BYTES.get(), 0);
}

#[test]
fn parsed_manifest_and_text_agree_with_fixed_delivery_bytes() {
    let source = manifest(r#""windows-x86_64":{"url":"https://example.test/a","signature":"QUJD"}"#);
    let doc: Json = serde_json::from_str(&source).unwrap();
    let release = parse_manifest_value(&doc, WINDOWS, "0.8.0", false).unwrap();
    assert_eq!(parse_manifest_since(&source, WINDOWS, "0.8.0", false), Ok(release.clone()));
    assert_eq!(delivery_payload(&release.version, WINDOWS, &release.url, &release.signature).as_bytes(),
        b"aster-update:1\n0.9.0\nwindows-x86_64\nhttps://example.test/a\nQUJD");
    assert_eq!(base64_decode(" QUJD "), Some(b"ABC".to_vec()));
    assert_eq!(base64_decode("YQ"), Some(vec![b'a']));
    for invalid in ["A", "YR==", "AA=A", "AA?"] { assert!(base64_decode(invalid).is_none()); }
    assert!(parse_manifest_value(&doc, LINUX, "0.8.0", false).is_err());
}
