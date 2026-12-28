//! Provider login normalization regressions for the shared server step.

use super::{ServerFields, effective_login, text};

impl ServerFields {
    /// Fill the provider fields so wizard tests can validate the real outbound forms offline.
    pub(crate) fn fill_provider(&self, window: &mut gpui::Window, cx: &mut gpui::App) {
        self.set_host("203.0.113.7", window, cx);
        self.password.update(cx, |state, cx| {
            state.set_value("fixture".to_owned(), window, cx)
        });
    }

    /// Return the current host input for login request verification in test builds.
    pub(crate) fn host_value(&self, cx: &gpui::App) -> String {
        text(&self.host, cx)
    }
}

/// Rejecting empty input again would make the root placeholder unusable for newcomers.
#[test]
fn empty_login_uses_root() {
    assert_eq!(effective_login(""), Some("root"));
    assert_eq!(effective_login(" \n\t"), Some("root"));
}

/// Keeping pasted padding would reject valid provider credentials or send the wrong login.
#[test]
fn provider_login_trims_surrounding_whitespace() {
    assert_eq!(effective_login("root\n"), Some("root"));
    assert_eq!(effective_login(" admin "), Some("admin"));
}

/// Removing all whitespace would silently turn an invalid login into a different account.
#[test]
fn provider_login_rejects_inner_whitespace() {
    for login in ["ro ot", "ro\not", "ad\tmin"] {
        assert_eq!(effective_login(login), None);
    }
}

#[test]
fn key_errors_identify_the_field_in_the_wizard_language() {
    use moon_remote::keys::KeyError;
    let _locale = crate::test_locale::force("ru");
    assert_eq!(
        super::login_error(KeyError::WrongPassphrase.into()),
        "Проверьте пароль от ключа SSH."
    );
    assert_eq!(
        super::login_error(std::io::Error::from(std::io::ErrorKind::NotFound).into()),
        "Не удалось прочитать файл ключа SSH. Проверьте путь."
    );
}
