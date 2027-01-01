use ext_common::api::{Filter, FilterChange};

const SORT_POSITION: usize = 0;
const GENRE_POSITION: usize = 1;
const TYPE_POSITION: usize = 2;
const STATUS_POSITION: usize = 3;
const DEFAULT_SORT: usize = 1;

type Options = &'static [(&'static str, Option<&'static str>)];

const SORT_OPTIONS: Options = &[
    ("Tarih", Some("date")),
    ("Görüntülenme", Some("views")),
    ("Yorumlar", Some("comment")),
];
const GENRE_OPTIONS: Options = &[
    ("Tüm Türler", None),
    ("Aksiyon", Some("91")),
    ("Bilim Kurgu", Some("113")),
    ("Doğaüstü", Some("100")),
    ("Dövüş Sanatları", Some("92")),
    ("Dram", Some("166")),
    ("Drama", Some("137")),
    ("Ecchi", Some("72")),
    ("Fantastik", Some("93")),
    ("Fantezi", Some("103")),
    ("Gizem", Some("110")),
    ("Harem", Some("38")),
    ("Isekai", Some("167")),
    ("Josei", Some("75")),
    ("Komedi", Some("88")),
    ("Korku", Some("111")),
    ("Macera", Some("112")),
    ("Manga", Some("171")),
    ("Mature", Some("106")),
    ("Mecha", Some("56")),
    ("Okul Hayatı", Some("89")),
    ("Olgun", Some("162")),
    ("Psikolojik", Some("97")),
    ("Reenkarnasyon", Some("181")),
    ("Romance", Some("225")),
    ("Romantizm", Some("101")),
    ("Seinen", Some("19")),
    ("Shoujo", Some("30")),
    ("Shounen", Some("23")),
    ("Spor", Some("227")),
    ("Tarihi", Some("94")),
    ("Tarihsel", Some("135")),
    ("Trajedi", Some("134")),
    ("Villainess", Some("168")),
    ("Yaşamdan Alıntı", Some("131")),
    ("Yetişkin", Some("107")),
    ("Yuri", Some("174")),
];
const TYPE_OPTIONS: Options = &[
    ("Tümü", None),
    ("Webtoon", Some("webtoon")),
    ("Manhwa", Some("manhwa")),
];
const STATUS_OPTIONS: Options = &[
    ("Tümü", None),
    ("Devam Ediyor", Some("publishing")),
    ("Tamamlandı", Some("finished")),
    ("Ara Verildi", Some("on-hiatus")),
    ("Yayından Kalktı", Some("discontinued")),
    ("Henüz Yayınlanmadı", Some("not-yet-published")),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Sırala", SORT_OPTIONS, DEFAULT_SORT),
        select("Tür", GENRE_OPTIONS, 0),
        select("Tip", TYPE_OPTIONS, 0),
        select("Durum", STATUS_OPTIONS, 0),
    ]
}

fn select(name: &str, options: Options, default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

pub(crate) fn query_params(filters: &[FilterChange]) -> Vec<(&'static str, &'static str)> {
    let mut params = Vec::new();
    push(
        &mut params,
        "sort",
        SORT_OPTIONS,
        SORT_POSITION,
        DEFAULT_SORT,
        filters,
    );
    push(
        &mut params,
        "genre",
        GENRE_OPTIONS,
        GENRE_POSITION,
        0,
        filters,
    );
    push(&mut params, "type", TYPE_OPTIONS, TYPE_POSITION, 0, filters);
    push(
        &mut params,
        "manga_status",
        STATUS_OPTIONS,
        STATUS_POSITION,
        0,
        filters,
    );
    params
}

fn push(
    params: &mut Vec<(&'static str, &'static str)>,
    name: &'static str,
    options: Options,
    position: usize,
    default: usize,
    filters: &[FilterChange],
) {
    let index = filters
        .iter()
        .filter(|change| usize::try_from(change.position).ok() == Some(position))
        .find_map(|change| {
            change
                .select_state
                .and_then(|index| usize::try_from(index).ok())
        })
        .unwrap_or(default);
    if let Some(Some(value)) = options.get(index).map(|(_, value)| *value) {
        params.push((name, value));
    }
}
