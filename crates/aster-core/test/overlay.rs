use super::*;

fn items() -> Vec<Pick> {
    ["New tab", "Split to the right", "Split to the bottom", "Close tab"].iter().map(|l| Pick { label: (*l).into(), value: l.to_lowercase(), ..Pick::default() }).collect()
}

#[test]
fn filtering_ranks_by_fuzzy_score_and_resets_the_selection() {
    let mut o = Overlay::new(OverlayKind::Commands, items());
    assert_eq!(o.shown.len(), 4);
    o.step(2);
    o.insert("spl b");
    assert_eq!(o.selected, 0);
    assert_eq!(o.selected_value().as_deref(), Some("split to the bottom"));
    o.backspace(true);
    assert_eq!(o.query, "spl ");
    o.insert("zzz");
    assert_eq!(o.selected_value(), None);
}

#[test]
fn stepping_wraps_by_one_and_clamps_by_pages() {
    let mut o = Overlay::new(OverlayKind::Commands, items());
    o.step(-1);
    assert_eq!(o.selected, 3);
    o.step(1);
    assert_eq!(o.selected, 0);
    o.step(8);
    assert_eq!(o.selected, 3);
}

#[test]
fn serial_speed_opens_at_115200_and_navigates_the_presets() {
    let mut o = Overlay::serial_speed(4);
    assert_eq!(o.kind, OverlayKind::SerialSpeed(4));
    assert_eq!(o.selected_value().as_deref(), Some("115200"));
    let speeds: Vec<_> = o.shown.iter().map(|(i, _)| o.items[*i].value.as_str()).collect();
    assert_eq!(speeds, ["110", "300", "1200", "2400", "4800", "9600", "19200", "38400", "57600", "115200", "230400", "460800", "921600", "1500000"]);
    o.step(1);
    assert_eq!(o.selected_value().as_deref(), Some("230400"));
    o.step(10);
    assert_eq!(o.selected_value().as_deref(), Some("1500000"));
    assert!(o.selected < o.scroll + VISIBLE);
}

#[test]
fn serial_speed_accepts_exact_custom_values_and_rejects_invalid_input() {
    let mut o = Overlay::serial_speed(1);
    for (text, value) in [("50", "50"), ("31250", "31250"), ("009600", "9600"), ("4000000", "4000000")] {
        o.set_query(text);
        assert_eq!(o.selected_value().as_deref(), Some(value));
        assert_eq!(o.shown.len(), 1);
    }
    for text in ["0", "49", "4000001", "4294967296", "+9600", "9k6"] {
        o.set_query(text);
        assert_eq!(o.selected_value(), None);
    }
    o.backspace(true);
    assert_eq!(o.selected_value().as_deref(), Some("115200"));
}

#[test]
fn quick_connect_offers_an_ssh_target_typed_into_the_selector() {
    let mut o = Overlay::new(OverlayKind::Profiles, items()).with_quick_connect(Some(Provider::Ssh), true);
    o.insert("root@db1:2222");
    assert_eq!(o.selected_value().as_deref(), Some("quick:ssh://root@db1:2222"));
    o.backspace(true);
    o.insert("split");
    assert_ne!(o.selected_value().as_deref(), Some("quick:ssh://split"), "a plain word keeps profiles first");
    assert!(o.shown.iter().any(|(i, _)| o.items[*i].value == "quick:ssh://split"));
    o.backspace(true);
    o.insert("two words");
    assert!(o.items.iter().all(|p| !p.value.starts_with(QUICK)));
}

#[test]
fn translated_commands_are_still_found_by_their_english_names() {
    crate::i18n::set_language("ru");
    let actions = [crate::keymap::Action::NewTab, crate::keymap::Action::NewAdminTab];
    let picks = actions.iter().map(|a| Pick { label: a.label(), value: a.id(), ..Pick::default() }).collect();
    let mut o = Overlay::new(OverlayKind::Commands, picks);
    o.insert("administrator");
    assert_eq!(o.selected_value().as_deref(), Some("new-admin-tab"));
    assert!(o.shown[0].1.is_empty(), "the translated label is not highlighted for an English match");
    o.backspace(true);
    o.insert("администратора");
    assert_eq!(o.selected_value().as_deref(), Some("new-admin-tab"));
    crate::i18n::set_language("en");
}

#[test]
fn quick_connect_offers_telnet_and_tcp_addresses_without_ssh() {
    let mut o = Overlay::new(OverlayKind::Profiles, items());
    o.insert("telnet://router");
    assert_eq!(o.selected_value().as_deref(), Some("quick:telnet://router:23"));
    assert_eq!(o.items.last().map(|p| p.hint.as_str()), Some("Telnet"));
    o.backspace(true);
    o.insert("tcp://10.0.0.5:7000");
    assert_eq!(o.selected_value().as_deref(), Some("quick:tcp://10.0.0.5:7000"));
    o.backspace(true);
    o.insert("router");
    assert!(o.items.iter().all(|p| !p.value.starts_with(QUICK)), "a bare host needs a scheme or SSH");
}

#[test]
fn unicode_word_deletion_in_overlay() {
    let mut o = Overlay::new(OverlayKind::Commands, items());
    o.insert("а б ");
    o.backspace(true);
    assert_eq!(o.query, "а ");
}

#[test]
fn prepared_filter_tracks_query_edits_and_preserves_input_order_for_ties() {
    let labels = ["Split pane", "Split pane", "Сеанс", "Shell 01", "箱", "aK"];
    let mut overlay = Overlay::new(OverlayKind::Commands, labels.iter().map(|text| Pick { label: text.to_string(), ..Default::default() }).collect());
    for query in ["sp", "СЕ", "s P", "箱", "k", "", "sp", "01"] {
        overlay.set_query(query);
        let mut expected = labels.iter().enumerate().filter_map(|(i, label)| crate::fuzzy::fuzzy(query, label).map(|m| (std::cmp::Reverse(m.score), i, m.ranges))).collect::<Vec<_>>();
        expected.sort_by_key(|m| (m.0, m.1));
        assert_eq!(overlay.shown, expected.into_iter().map(|(_, i, ranges)| (i, ranges)).collect::<Vec<_>>());
    }
}

#[test]
fn opened_filter_keeps_public_order_without_unpainted_ranges() {
    let items = ["split", "space", "spring", "split", "unrelated"].map(|label| Pick { label: label.into(), ..Default::default() });
    let mut public = Overlay::new(OverlayKind::Commands, items.to_vec());
    let mut ui = public.clone().opened(std::time::Instant::now());
    for query in ["sp", "s", "", "sp"] {
        public.set_query(query);
        ui.set_query(query);
        assert!(public.shown.iter().map(|v| v.0).eq(ui.shown.iter().map(|v| v.0)));
        assert!(ui.shown.iter().all(|v| v.1.is_empty()));
    }
    assert!(public.shown.iter().all(|v| !v.1.is_empty()));
}

#[test]
fn editing_open_palette_reuses_scores_and_restores_order() {
    let mut lazy = Overlay::new(OverlayKind::Commands, items()).opened(Instant::now());
    let mut eager = Overlay::new(OverlayKind::Commands, items());
    lazy.insert("s");
    let scores = lazy.scores.as_ptr();
    for q in ["s", "spl", "spl b", "t", "zzz", "", "s"] {
        for o in [&mut lazy, &mut eager] {
            o.query = q.to_string();
            o.refilter();
        }
        assert_eq!(scores, lazy.scores.as_ptr());
        assert!(lazy.shown.iter().all(|row| row.1.is_empty()));
        assert!(lazy.shown.iter().map(|r| r.0).eq(eager.shown.iter().map(|r| r.0)));
        if q.is_empty() { assert!(lazy.shown.iter().map(|r| r.0).eq(0..4)); }
    }
}

#[test]
fn the_recovery_question_gives_its_reason() {
    crate::i18n::set_language("en");
    assert!(Overlay::new(OverlayKind::CrashRecovery, Vec::new()).placeholder().starts_with("Aster crashed twice"));
}
