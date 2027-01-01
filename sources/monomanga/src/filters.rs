use ext_common::api::{Filter, FilterChange};

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Tüm Türler", "all"),
    ("Aksiyon", "68845665ba4508edd90b6803"),
    ("Bilim Kurgu", "68853016cca6c27536e02435"),
    ("Büyü", "68845d2fba4508edd90b6a68"),
    ("Doğaüstü", "6884586a3f93b2c335a7eb23"),
    ("Dram", "6882b538a5832fa7b6621b33"),
    ("Ecchi", "46a064824d4b459e9f424b9dcacd4e61"),
    ("Fantazi", "6884575fa10f8fc8413aa59c"),
    ("Gerilim", "6884edc3188dc5d95677291a"),
    ("Gizem", "6884505d3f93b2c335a7ea7e"),
    ("Harem", "68845af9ba4508edd90b69c3"),
    ("Isekai", "68845d33e6987d135d824dbf"),
    ("Josei", "ead89dbbc1f54afd8f24deb6ef5ce0d1"),
    ("Komedi", "6883b2c8cb54dd70c707be1f"),
    ("Korku", "68845e89e6987d135d824e62"),
    ("Macera", "68845758a10f8fc8413aa599"),
    ("Okul Hayatı", "6883b2d4cb54dd70c707be25"),
    ("One-Shot", "68845446ba4508edd90b67b2"),
    ("Psikoloji", "6882b533a5832fa7b6621b30"),
    ("Romantizm", "68844e5e3f93b2c335a7ea40"),
    ("Seinen", "6882b53da5832fa7b6621b36"),
    ("Shoujo", "68844f38ba4508edd90b675e"),
    ("Shounen", "688451d63f93b2c335a7eaa6"),
    ("Spor", "6883b2cecb54dd70c707be22"),
    ("Tarihi", "6884566bba4508edd90b6806"),
    ("Trajedi", "68845e84e6987d135d824e5f"),
    ("Yaşamdan Kesitler", "6883b2dacb54dd70c707be28"),
    ("Çıplaklık", "68844e4aba4508edd90b6750"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Tüm Durumlar", "all"),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Bırakıldı", "dropped"),
    ("Ara Verildi", "hiatus"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Tüm Tipler", "all"),
    ("Manga", "manga"),
    ("Webtoon", "webtoon"),
];

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("En Yeni", "newest"),
    ("En Eski", "oldest"),
    ("A-Z", "name_asc"),
    ("Z-A", "name_desc"),
    ("En Çok Bölüm", "most_chapters"),
];

#[must_use]
pub(crate) fn build() -> Vec<Filter> {
    vec![
        select("Tür", GENRES, 0),
        select("Durum", STATUSES, 0),
        select("Tip", TYPES, 0),
        select("Sırala", SORTS, 0),
    ]
}

fn select(name: &str, pairs: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: pairs.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default,
    }
}

#[must_use]
pub(crate) fn selected(pairs: &[(&str, &str)], changes: &[FilterChange], at: usize) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position).ok() == Some(at))
        .and_then(|change| change.select_state);
    let index = state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < pairs.len())
        .unwrap_or_default();
    pairs.get(index).map_or("", |pair| pair.1).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_selected_values() {
        let change = FilterChange {
            position: 0,
            select_state: Some(4),
            ..FilterChange::default()
        };
        assert_eq!(selected(GENRES, &[change], 0), "6884586a3f93b2c335a7eb23");
        assert_eq!(selected(GENRES, &[], 0), "all");
        assert_eq!(selected(SORTS, &[], 3), "newest");
    }
}
