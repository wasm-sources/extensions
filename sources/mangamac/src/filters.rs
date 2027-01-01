pub(crate) const TYPES: &[&str] = &["Tümü", "Manga", "Webtoon"];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("+18", "22"),
    ("Aksiyon", "1"),
    ("Aliens", "32"),
    ("Askeri", "29"),
    ("Bilim Kurgu", "7"),
    ("Büyü", "26"),
    ("Demons", "35"),
    ("Drama", "4"),
    ("Ecchi", "28"),
    ("FanMade", "37"),
    ("Fantastik", "5"),
    ("Fantezi", "34"),
    ("Gizem", "9"),
    ("Harem", "24"),
    ("Isekai", "19"),
    ("Josei", "18"),
    ("Komedi", "3"),
    ("Korku", "8"),
    ("Macera", "2"),
    ("Martial Arts", "36"),
    ("Monster", "31"),
    ("Okul Hayatı", "21"),
    ("One Shot", "25"),
    ("Psikolojik", "10"),
    ("Romantik", "6"),
    ("Seinen", "15"),
    ("Shoujo", "17"),
    ("Shounen", "16"),
    ("Slice of Life", "11"),
    ("Spor", "12"),
    ("Suç", "27"),
    ("Supernatural", "13"),
    ("Tarihi", "20"),
    ("Thriller", "14"),
    ("Vampir", "30"),
    ("War", "23"),
    ("Western", "33"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
];

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("En Yeni", "latest"),
    ("En Popüler", "popular"),
    ("En Yüksek Puan", "rating"),
    ("Son Güncellenen", "updated"),
    ("A-Z", "title"),
];

const MANGA_CATALOG: &str = "mangalar";
const WEBTOON_CATALOG: &str = "browse-webtoons";

#[must_use]
pub(crate) fn catalogs(state: usize) -> Vec<&'static str> {
    match state {
        1 => vec![MANGA_CATALOG],
        2 => vec![WEBTOON_CATALOG],
        _ => vec![MANGA_CATALOG, WEBTOON_CATALOG],
    }
}

#[must_use]
pub(crate) fn genre_part(state: usize) -> &'static str {
    GENRES.get(state).map_or("", |(_, part)| *part)
}

#[must_use]
pub(crate) fn status_part(state: usize) -> &'static str {
    STATUSES.get(state).map_or("", |(_, part)| *part)
}

#[must_use]
pub(crate) fn sort_part(state: usize) -> &'static str {
    SORTS.get(state).map_or("popular", |(_, part)| *part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_filter_picks_the_catalogs() {
        assert_eq!(catalogs(0), vec!["mangalar", "browse-webtoons"]);
        assert_eq!(catalogs(1), vec!["mangalar"]);
        assert_eq!(catalogs(2), vec!["browse-webtoons"]);
    }

    #[test]
    fn uri_parts_default_to_the_first_entry() {
        assert_eq!(genre_part(0), "");
        assert_eq!(genre_part(1), "22");
        assert_eq!(genre_part(999), "");
        assert_eq!(status_part(2), "completed");
        assert_eq!(sort_part(1), "popular");
        assert_eq!(sort_part(999), "popular");
    }
}
