use std::sync::Mutex;

use ext_common::api::{PrefValue, Preference};

const PREF_EMAIL: &str = "toonbr_email";
const PREF_PASSWORD: &str = "toonbr_password";
const WARNING: &str =
    "⚠️ Os dados inseridos nessa seção serão usados somente para realizar o login na fonte";

pub(crate) struct Settings {
    email: Mutex<String>,
    password: Mutex<String>,
}

fn edit_text(key: &str, title: &str, summary: &str, message: &str, current: &str) -> Preference {
    Preference::EditTextPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(String::new()),
        dialog_title: None,
        dialog_message: Some(format!("{message}\n\n{WARNING}")),
        text: None,
    }
}

impl Settings {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            email: Mutex::new(String::new()),
            password: Mutex::new(String::new()),
        }
    }

    pub(crate) fn set(&self, position: usize, value: PrefValue) {
        let PrefValue::Text(text) = value else {
            return;
        };
        match position {
            0 => {
                if let Ok(mut guard) = self.email.lock() {
                    *guard = text;
                }
            }
            1 => {
                if let Ok(mut guard) = self.password.lock() {
                    *guard = text;
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        let email = self
            .email
            .lock()
            .map_or_else(|_| String::new(), |value| value.clone());
        let password = self
            .password
            .lock()
            .map_or_else(|_| String::new(), |value| value.clone());
        vec![
            edit_text(
                PREF_EMAIL,
                "📧 Email",
                "Email de acesso",
                "Insira seu email para prosseguir com o acesso aos recursos disponíveis na fonte",
                &email,
            ),
            edit_text(
                PREF_PASSWORD,
                "🔑 Senha",
                "Senha de acesso",
                "Insira sua senha para prosseguir com o acesso aos recursos disponíveis na fonte",
                &password,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_start_empty_and_keep_the_typed_values() {
        let settings = Settings::new();
        assert_eq!(settings.preferences().len(), 2);
        settings.set(0, PrefValue::Text("a@b.c".to_owned()));
        settings.set(1, PrefValue::Text("secret".to_owned()));
        let preferences = settings.preferences();
        assert!(matches!(
            preferences.first().unwrap(),
            Preference::EditTextPreference { current_value: Some(value), .. } if value == "a@b.c"
        ));
        assert!(matches!(
            preferences.get(1).unwrap(),
            Preference::EditTextPreference { current_value: Some(value), .. } if value == "secret"
        ));
    }
}
