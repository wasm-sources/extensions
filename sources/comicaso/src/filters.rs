use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPE_VALUES: &[Option<&str>] =
    &[None, Some("Manga"), Some("Manhwa"), Some("Manhua")];
const TYPE_LABELS: &[&str] = &["Semua jenis", "Manga", "Manhwa", "Manhua"];

pub(crate) const STATUS_VALUES: &[Option<&str>] = &[None, Some("Ongoing"), Some("Completed")];
const STATUS_LABELS: &[&str] = &["Semua status", "Berjalan", "Tamat"];

pub(crate) const SORT_VALUES: &[Option<&str>] = &[Some("updated"), Some("new")];
const SORT_LABELS: &[&str] = &["Terakhir diperbarui", "Terbaru ditambahkan"];

pub(crate) const TYPE_POSITION: usize = 0;
pub(crate) const STATUS_POSITION: usize = 1;
pub(crate) const SORT_POSITION: usize = 2;

fn select(name: &str, labels: &[&str]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: labels.iter().map(|label| (*label).to_owned()).collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Jenis", TYPE_LABELS),
        select("Status", STATUS_LABELS),
        select("Urutkan", SORT_LABELS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn selected<'a>(
    changes: &[FilterChange],
    position: usize,
    options: &'a [Option<&'a str>],
) -> Option<&'a str> {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options.get(state).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select_state(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn unset_selects_keep_the_first_value() {
        assert_eq!(selected(&[], TYPE_POSITION, TYPE_VALUES), None);
        assert_eq!(selected(&[], SORT_POSITION, SORT_VALUES), Some("updated"));
        assert_eq!(
            selected(&[select_state(0, 2)], TYPE_POSITION, TYPE_VALUES),
            Some("Manhwa")
        );
        assert_eq!(
            selected(&[select_state(1, 2)], STATUS_POSITION, STATUS_VALUES),
            Some("Completed")
        );
        assert_eq!(
            selected(&[select_state(2, 9)], SORT_POSITION, SORT_VALUES),
            None
        );
    }

    #[test]
    fn the_filter_list_matches_the_original() {
        let list = filters();
        assert_eq!(list.len(), 5);
        assert!(
            matches!(list.first().unwrap(), Filter::Select { name, values, .. } if name == "Jenis" && values.len() == 4)
        );
    }
}
