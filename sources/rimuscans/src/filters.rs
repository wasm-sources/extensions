use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: [(&str, &str); 5] = [
    ("Populaires", "popular"),
    ("Récemment mis à jour", "updated"),
    ("Récemment ajoutés", "new"),
    ("Alphabétique (A-Z)", "az"),
    ("Meilleures notes", "rating"),
];

pub(crate) const TYPES: [(&str, &str); 3] =
    [("Tous", ""), ("Manhwa", "webtoon"), ("Manga", "manga")];

pub(crate) const STATUS_OPTIONS: [(&str, &str); 3] = [
    ("En cours", "ongoing"),
    ("Terminé", "completed"),
    ("En pause", "hiatus"),
];

pub(crate) const MIN_CHAPTERS: [(&str, &str); 7] = [
    ("Tous", ""),
    ("10+", "10"),
    ("50+", "50"),
    ("100+", "100"),
    ("200+", "200"),
    ("300+", "300"),
    ("500+", "500"),
];

pub(crate) const SORT_POSITION: i32 = 1;
pub(crate) const TYPE_POSITION: i32 = 2;
pub(crate) const STATUS_POSITION: i32 = 3;
pub(crate) const MIN_CHAPTERS_POSITION: i32 = 4;
pub(crate) const PREMIUM_POSITION: i32 = 5;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Les filtres sont ignorés par la recherche texte".to_owned(),
        },
        select("Trier par", &SORTS),
        select("Type", &TYPES),
        Filter::Group {
            name: "Statut".to_owned(),
            filters: STATUS_OPTIONS
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        select("Minimum de chapitres", &MIN_CHAPTERS),
        Filter::CheckBox {
            name: "Premium uniquement".to_owned(),
            default: false,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn selected(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options.len())
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[must_use]
pub(crate) fn selected_status(changes: &[FilterChange]) -> String {
    let mut states = [false; STATUS_OPTIONS.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == STATUS_POSITION)
    {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(position) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(position)
        {
            *slot = checked;
        }
    }
    STATUS_OPTIONS
        .iter()
        .zip(states)
        .filter_map(|((_, value), checked)| checked.then_some(*value))
        .collect::<Vec<_>>()
        .join(",")
}

#[must_use]
pub(crate) fn premium_only(changes: &[FilterChange]) -> bool {
    changes
        .iter()
        .rev()
        .find(|change| change.position == PREMIUM_POSITION)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    fn group_change(position: i32, inner_position: i32) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: inner_position,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_sort_filter_sits_after_the_header() {
        let filters = filters();
        assert!(matches!(
            filters.first(),
            Some(Filter::Header { name }) if name == "Les filtres sont ignorés par la recherche texte"
        ));
        assert!(matches!(
            filters.get(1),
            Some(Filter::Select { name, default: 0, .. }) if name == "Trier par"
        ));
        assert!(matches!(
            filters.get(7),
            Some(Filter::Header { name }) if name == "Tap 'Reset' to load filters"
        ));
    }

    #[test]
    fn status_checkboxes_join_into_comma_separated_values() {
        let changes = vec![
            group_change(STATUS_POSITION, 0),
            group_change(STATUS_POSITION, 2),
        ];
        assert_eq!(selected_status(&changes), "ongoing,hiatus");
        assert_eq!(selected_status(&[]), "");
    }

    #[test]
    fn selections_map_to_the_uri_parts() {
        assert_eq!(selected(&[], SORT_POSITION, &SORTS), "popular");
        assert_eq!(selected(&[change(1, 2)], SORT_POSITION, &SORTS), "new");
        assert_eq!(selected(&[change(2, 1)], TYPE_POSITION, &TYPES), "webtoon");
        assert_eq!(
            selected(&[change(4, 3)], MIN_CHAPTERS_POSITION, &MIN_CHAPTERS),
            "100"
        );
    }

    #[test]
    fn the_premium_checkbox_is_read_from_its_change() {
        assert!(!premium_only(&[]));
        let checked = vec![FilterChange {
            position: PREMIUM_POSITION,
            check_box_state: Some(true),
            ..FilterChange::default()
        }];
        assert!(premium_only(&checked));
    }
}
