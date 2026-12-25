use super::*;
use crate::settings::SettingsPage;

#[test]
fn query_is_prepared_once_for_mixed_language_results() {
    crate::i18n::set_language("ru");
    let mut page = SettingsPage::new();
    page.query = "  NeW ВКЛАДКА ".into();
    PREPARED.set(0);
    page.refilter();
    assert_eq!(PREPARED.get(), 1);
    assert!(page.shown.iter().any(|&item| page.shortcut(item) == Some(Action::NewTab)));
    crate::i18n::set_language("en");
}

#[test]
fn yo_and_ye_are_one_letter_in_settings_search() {
    assert!(found("Открыть отчёт диагностики", &fold_query("отчет")));
    assert!(found("Закрыть все вкладки", &fold_query("ВСЁ")));
    assert_eq!(match_rank(&fold_query("отчет"), &["Отчёт"], &[], ""), 0);
    assert_eq!(match_rank(&fold_query("темная"), &["Тёмная схема"], &[], ""), 1);
}

#[test]
fn shortcuts_are_found_by_their_keys_in_any_order() {
    let keys = ["Ctrl-Shift-T".to_owned(), "F5".to_owned()];
    let rank = |query| shortcut_rank(&Action::NewTab, None, &keys, query);
    for query in ["ctrl-shift-t", "ctrl+shift+t", "shift ctrl t", "f5"] { assert_eq!(rank(query), Some(0), "{query}"); }
    assert_eq!(rank("ctrl"), Some(3));
    for query in ["ctrl-shift-tab", "f", "f55", "-"] { assert_eq!(rank(query), shortcut_rank(&Action::NewTab, None, &[], query), "{query}"); }
}
