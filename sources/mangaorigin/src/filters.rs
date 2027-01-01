use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: &[&str] = &[
    "آليات",
    "أكشن",
    "ألعاب",
    "تاريخي",
    "تراجيدي",
    "جوسيه",
    "حياة مدرسية",
    "حياة يومية",
    "خيال",
    "خيال علمي",
    "دراما",
    "راشد",
    "رعب",
    "رومانسي",
    "رياضي",
    "زمانكاني",
    "سينين",
    "شوجو",
    "شونين",
    "غموض",
    "فنون قتال",
    "قوى خارقة",
    "كوميدي",
    "مغامرة",
    "نفسي",
    "وحوش",
    "ون شوت",
    "ويبتون",
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![Filter::Select {
        name: "التصنيف".to_owned(),
        values: std::iter::once("الكل")
            .chain(GENRES.iter().copied())
            .map(ToOwned::to_owned)
            .collect(),
        default: 0,
    }]
}

pub(crate) fn selected_genre(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())?;
    state
        .checked_sub(1)
        .and_then(|index| GENRES.get(index))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_option_is_every_genre() {
        let filters = filter_list();
        match filters.first().unwrap() {
            Filter::Select { values, .. } => {
                assert_eq!(values.len(), 29);
                assert_eq!(*values.first().unwrap(), "الكل");
                assert_eq!(*values.get(28).unwrap(), "ويبتون");
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }

    #[test]
    fn the_selected_genre_skips_the_all_option() {
        assert_eq!(selected_genre(&[]), None);
        let changes = [FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(selected_genre(&changes), None);
        let changes = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(selected_genre(&changes), Some("أكشن"));
    }
}
