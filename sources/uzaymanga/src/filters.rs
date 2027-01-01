use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_OPTIONS: &[(&str, &str)] = &[
    ("En Yeni", "new"),
    ("En Popüler", "popular"),
    ("A-Z", "name"),
    ("Son Güncelleme", "update"),
];

pub(crate) const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Seçiniz...", ""),
    ("Devam Ediyor", "1"),
    ("Tamamlandı", "2"),
    ("Durduruldu", "3"),
];

pub(crate) const COUNTRY_OPTIONS: &[(&str, &str)] = &[
    ("Seçiniz...", ""),
    ("Japonya", "1"),
    ("Güney Kore", "2"),
    ("Çin", "3"),
    ("Diğer", "4"),
];

pub(crate) const CATEGORY_OPTIONS: &[(&str, &str)] = &[
    ("Seçiniz...", ""),
    ("Aksiyon", "aksiyon"),
    ("Avcı", "avci"),
    ("Bebek", "bebek"),
    ("Büyü", "buyu"),
    ("Canavar", "canavar"),
    ("Çete", "cete"),
    ("Cin", "cin"),
    ("Cin-serisi", "cin-serisi"),
    ("Doğaüstü", "dogaustu"),
    ("Doktor", "doktor"),
    ("Dövüş", "dovus"),
    ("Dövüş-sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantastik", "fantastik"),
    ("Fantezi", "fantezi"),
    ("Geçmişe-dönme", "gecmise-donme"),
    ("Geri-dönüş", "geri-donus"),
    ("Gizem", "gizem"),
    ("Harem", "harem"),
    ("Hayattan-kesitler", "hayattan-kesitler"),
    ("Intikam", "intikam"),
    ("Isekai", "isekai"),
    ("Komedi", "komedi"),
    ("Kule", "kule"),
    ("Macera", "macera"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Mature", "mature"),
    ("Murim", "murim"),
    ("Okul", "okul"),
    ("Okul-hayatı", "okul-hayati"),
    ("Oyun", "oyun"),
    ("Peri", "peri"),
    ("Reankarnasyon", "reankarnasyon"),
    ("Reankarne", "reankarne"),
    ("Romantik", "romantik"),
    ("Romantizm", "romantizm"),
    ("Sanal-gerçeklik", "sanal-gerceklik"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Şeytani", "seytani"),
    ("Shounen", "shounen"),
    ("Şiddet", "siddet"),
    ("Sistem", "sistem"),
    ("Spor", "spor"),
    ("Super-güç", "super-guc"),
    ("Tarihi", "tarihi"),
    ("Trajedi", "trajedi"),
    ("Uzay Manga", "uzay-manga"),
    ("Webtoon", "webtoon"),
    ("Yetişkin", "yetiskin"),
    ("Yıldız", "yildiz"),
    ("Zindan", "zindan"),
    ("Zindanlar", "zindanlar"),
    ("Zorbalar", "zorbalar"),
];

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        select_filter("Sıralama", SORT_OPTIONS),
        select_filter("Kategori", CATEGORY_OPTIONS),
        select_filter("Durum", STATUS_OPTIONS),
        select_filter("Ülke", COUNTRY_OPTIONS),
    ]
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}
