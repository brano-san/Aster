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
