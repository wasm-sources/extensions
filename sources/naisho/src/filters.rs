use ext_common::api::{Filter, FilterChange};

pub(crate) const CATEGORY_POSITION: i32 = 0;
pub(crate) const LANGUAGE_POSITION: i32 = 1;
pub(crate) const TAGS_POSITION: i32 = 4;

pub(crate) const CATEGORIES: [&str; 10] = [
    "Doujinshi",
    "Manga",
    "Artist CG",
    "Game CG",
    "Western",
    "Non-H",
    "Image Set",
    "Cosplay",
    "Misc",
    "Asian Porn",
];

pub(crate) const LANGUAGES: [(&str, &str); 47] = [
    ("Japanese", "jp"),
    ("English", "gb"),
    ("Korean", "kr"),
    ("Russian", "ru"),
    ("Chinese", "cn"),
    ("French", "fr"),
    ("Italian", "it"),
    ("Spanish", "es"),
    ("Portuguese", "pt"),
    ("German", "de"),
    ("Thai", "th"),
    ("Arabic", "sa"),
    ("Turkish", "tr"),
    ("Hebrew", "il"),
    ("Tagalog", "ph"),
    ("Ukrainian", "ua"),
    ("Bulgarian", "bg"),
    ("Dutch", "nl"),
    ("Mongolian", "mn"),
    ("Vietnamese", "vn"),
    ("Macedonian", "mk"),
    ("Polish", "pl"),
    ("Hungarian", "hu"),
    ("Norwegian", "no"),
    ("Indonesian", "id"),
    ("Lithuanian", "lt"),
    ("Serbian", "rs"),
    ("Persian", "ir"),
    ("Croatian", "hr"),
    ("Czech", "cz"),
    ("Slovak", "sk"),
    ("Romanian", "ro"),
    ("Finnish", "fi"),
    ("Greek", "gr"),
    ("Swedish", "se"),
    ("Latin", "va"),
    ("Albanian", "al"),
    ("Burmese", "mm"),
    ("Catalan", "es-ct"),
    ("Cebuano", "ceb"),
    ("Danish", "dk"),
    ("Estonian", "ee"),
    ("Hindi", "in"),
    ("Icelandic", "is"),
    ("Javanese", "jv"),
    ("Khmer", "kh"),
    ("Slovenian", "si"),
];

pub(crate) fn build_filters() -> Vec<Filter> {
    let mut languages = Vec::with_capacity(LANGUAGES.len() + 1);
    languages.push("All".to_owned());
    languages.extend(LANGUAGES.iter().map(|(name, _)| (*name).to_owned()));
    vec![
        Filter::Group {
            name: "Categories".to_owned(),
            filters: CATEGORIES
                .iter()
                .map(|name| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "Language".to_owned(),
            values: languages,
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tags with their namespace, separated by commas; a leading - excludes one (female:glasses, -male:yaoi)".to_owned(),
        },
        Filter::Text {
            name: "Tags".to_owned(),
            default: String::new(),
        },
    ]
}

pub(crate) fn selected_categories(changes: &[FilterChange]) -> Vec<i32> {
    let mut selected = vec![false; CATEGORIES.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == CATEGORY_POSITION)
    {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = value;
        }
    }
    selected
        .iter()
        .enumerate()
        .filter(|(_, checked)| **checked)
        .map(|(index, _)| i32::try_from(index + 1).unwrap_or(i32::MAX))
        .collect()
}

pub(crate) fn selected_language(changes: &[FilterChange]) -> Option<String> {
    let state = changes
        .iter()
        .find(|change| change.position == LANGUAGE_POSITION)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    let index = usize::try_from(state).ok()?;
    index
        .checked_sub(1)
        .and_then(|index| LANGUAGES.get(index))
        .map(|(_, code)| (*code).to_owned())
}

pub(crate) fn typed_tags(changes: &[FilterChange]) -> Vec<String> {
    changes
        .iter()
        .find(|change| change.position == TAGS_POSITION)
        .and_then(|change| change.text_state.as_deref())
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_list_starts_with_all() {
        let filters = build_filters();
        let Filter::Select { name, values, .. } = filters.get(1).unwrap() else {
            panic!("language filter missing");
        };
        assert_eq!(name, "Language");
        assert_eq!(values.len(), 48);
        assert_eq!(*values.first().unwrap(), "All");
        assert_eq!(*values.get(47).unwrap(), "Slovenian");
    }

    #[test]
    fn a_language_state_picks_its_code() {
        let change = FilterChange {
            position: LANGUAGE_POSITION,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(selected_language(&[change]), Some("gb".to_owned()));
        assert_eq!(selected_language(&[]), None);
    }

    #[test]
    fn typed_tags_are_trimmed_and_dropped_when_empty() {
        let change = FilterChange {
            position: TAGS_POSITION,
            text_state: Some(" female:glasses , , -male:yaoi".to_owned()),
            ..FilterChange::default()
        };
        assert_eq!(
            typed_tags(&[change]),
            vec!["female:glasses".to_owned(), "-male:yaoi".to_owned()]
        );
    }

    #[test]
    fn a_checked_category_uses_the_sites_numbering() {
        let change = FilterChange {
            position: CATEGORY_POSITION,
            group_change: Some(Box::new(FilterChange {
                position: 2,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(selected_categories(&[change]), vec![3]);
    }
}
