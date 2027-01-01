use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Popularity", "views"),
    ("Rating", "rating"),
    ("Date Updated", "updated"),
    ("Date Released", "released"),
    ("Alphabetical Order", "name"),
];

pub(crate) const ORDERS: &[(&str, &str)] = &[("Descending", "DESC"), ("Ascending", "ASC")];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "continues"),
    ("Completed", "complated"),
    ("Up to date", "uptodate"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("All", ""),
    ("Aksiyon", "aksiyon"),
    ("Bilim Kurgu", "bilim-kurgu"),
    ("BL", "bl"),
    ("Büyü", "buyu"),
    ("Doğaüstü", "dogaustu"),
    ("Dövüş Sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Fantastik", "fantastik"),
    ("Gerilim", "gerilim"),
    ("Gizem", "gizem"),
    ("GL", "gl"),
    ("Harem", "harem"),
    ("İsekai", "isekai"),
    ("Josei", "josei"),
    ("Komedi", "komedi"),
    ("Korku", "korku"),
    ("Macera", "macera"),
    ("Manga", "manga"),
    ("Okul", "okul"),
    ("One-shot", "one-shot"),
    ("Oyun", "oyun"),
    ("Psikolojik", "pskolojik"),
    ("Reenkarnasyon", "reenkarnasyon"),
    ("Romantik", "romantik"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Spor", "spor"),
    ("Suç", "suc"),
    ("Süper Kahraman", "super-kahraman"),
    ("Tarih", "tarih"),
    ("Trajedi", "trajedi"),
    ("Vampir", "vampir"),
    ("Yaoi", "yaoi"),
    ("Yetişkin", "yetiskin"),
    ("Yuri", "yuri"),
    ("Zaman Yolculuğu", "zaman-yolculugu"),
];

pub(crate) const SORT_POSITION: usize = 0;
pub(crate) const ORDER_POSITION: usize = 1;
pub(crate) const STATUS_POSITION: usize = 2;
pub(crate) const GENRE_POSITION: usize = 3;

fn select(name: &str, table: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Sort", SORTS),
        select("Order", ORDERS),
        select("Status", STATUSES),
        select("Genre", GENRES),
    ]
}

#[must_use]
pub(crate) fn value<'a>(
    changes: &[FilterChange],
    position: usize,
    table: &'a [(&'a str, &'a str)],
) -> &'a str {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    table.get(state).map_or("", |(_, value)| *value)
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
    fn unset_filters_keep_their_defaults() {
        assert_eq!(value(&[], SORT_POSITION, SORTS), "views");
        assert_eq!(value(&[], ORDER_POSITION, ORDERS), "DESC");
        assert_eq!(value(&[], STATUS_POSITION, STATUSES), "");
        assert_eq!(value(&[], GENRE_POSITION, GENRES), "");
        assert_eq!(value(&[select_state(0, 4)], SORT_POSITION, SORTS), "name");
        assert_eq!(
            value(&[select_state(2, 3)], STATUS_POSITION, STATUSES),
            "uptodate"
        );
    }

    #[test]
    fn the_filter_list_matches_the_original() {
        let list = filters();
        assert_eq!(list.len(), 4);
        assert!(
            matches!(list.get(3).unwrap(), Filter::Select { name, values, .. } if name == "Genre" && values.len() == GENRES.len())
        );
    }
}
