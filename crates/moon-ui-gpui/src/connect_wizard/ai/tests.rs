//! The list of AI applications the wizard offers.

use moon_core::ai_clients::AiApp;
use moon_core::config::Language;

use super::offered;

/// The select keeps the names it was given, so the list has to read as changed once the language has:
/// the last entry is worded, and it stayed in the language the wizard was opened in.
#[test]
fn another_language_makes_another_list_of_the_same_applications() {
    let found = [AiApp::ClaudeCode, AiApp::ChatGpt];
    let list = |language: Language| {
        let _locale = crate::test_locale::force(language.code());
        offered(found)
    };
    let (ru, en) = (list(Language::Ru), list(Language::En));
    assert_ne!(ru, en);
    for list in [ru, en] {
        let apps: Vec<AiApp> = list.iter().map(|(app, _)| *app).collect();
        assert_eq!(apps, [AiApp::ClaudeCode, AiApp::ChatGpt, AiApp::Other]);
    }
}
