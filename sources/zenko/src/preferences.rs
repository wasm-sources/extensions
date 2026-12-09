use ext_common::api::Preference;

use crate::settings::{
    GENRES_PREF, GENRES_PREF_DIALOG, GENRES_PREF_TITLE, LANGUAGE_PREF, LANGUAGE_PREF_TITLE,
    SITE_AGE_PREF, SITE_AGE_PREF_ALL, SITE_AGE_PREF_DIALOG, SITE_AGE_PREF_TITLE,
    SITE_CATEGORIES_PREF, SITE_CATEGORIES_PREF_DIALOG, SITE_CATEGORIES_PREF_TITLE,
    SITE_PREF_EXPLANATION, Settings,
};
use crate::tables::{AGE, CATEGORIES, GENRES};

fn labels_for(values: &[(&str, &str)], selected: &[String]) -> String {
    let labels: Vec<&str> = values
        .iter()
        .filter(|(_, value)| selected.iter().any(|chosen| chosen == value))
        .map(|(label, _)| *label)
        .collect();
    if labels.is_empty() {
        SITE_AGE_PREF_ALL.to_owned()
    } else {
        labels.join(", ")
    }
}

pub fn build(settings: &Settings) -> Vec<Preference> {
    let language = settings.language();
    let age = settings.age();
    let genres = settings.genres();
    let hidden = settings.categories();
    vec![
        Preference::ListPreference {
            key: Some(LANGUAGE_PREF.to_owned()),
            title: Some(LANGUAGE_PREF_TITLE.to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(language.clone()),
            default: Some("ua".to_owned()),
            entries: vec!["Українська".to_owned(), "Англійська".to_owned()],
            entry_values: vec!["ua".to_owned(), "eng".to_owned()],
        },
        Preference::MultiSelectListPreference {
            key: Some(SITE_AGE_PREF.to_owned()),
            title: Some(SITE_AGE_PREF_TITLE.to_owned()),
            summary: Some(labels_for(AGE, &age)),
            visible: true,
            enabled: true,
            current_value: Some(age),
            default: Some(Vec::new()),
            dialog_title: Some(SITE_AGE_PREF_DIALOG.to_owned()),
            dialog_message: None,
            entries: AGE.iter().map(|(label, _)| (*label).to_owned()).collect(),
            entry_values: AGE.iter().map(|(_, value)| (*value).to_owned()).collect(),
        },
        Preference::MultiSelectListPreference {
            key: Some(GENRES_PREF.to_owned()),
            title: Some(GENRES_PREF_TITLE.to_owned()),
            summary: Some(genres.join(", ")),
            visible: true,
            enabled: true,
            current_value: Some(genres),
            default: Some(Vec::new()),
            dialog_title: Some(GENRES_PREF_DIALOG.to_owned()),
            dialog_message: None,
            entries: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: GENRES
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        },
        Preference::MultiSelectListPreference {
            key: Some(SITE_CATEGORIES_PREF.to_owned()),
            title: Some(SITE_CATEGORIES_PREF_TITLE.to_owned()),
            summary: Some(format!(
                "{}{SITE_PREF_EXPLANATION}",
                labels_for(CATEGORIES, &hidden)
            )),
            visible: true,
            enabled: true,
            current_value: Some(hidden.clone()),
            default: Some(hidden),
            dialog_title: Some(SITE_CATEGORIES_PREF_DIALOG.to_owned()),
            dialog_message: None,
            entries: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: CATEGORIES
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        },
    ]
}
