use chrono::{DateTime, Datelike};
use ext_common::api::{Filter, FilterChange};

use crate::sites::{Quirk, Site};

pub(crate) const DEFAULT_SORT_VALUES: &[(&str, &str)] = &[
    ("Default", "default"),
    ("Latest Updated", "latest-updated"),
    ("Score", "score"),
    ("Name A-Z", "name-az"),
    ("Release Date", "release-date"),
    ("Most Viewed", "most-viewed"),
];

pub(crate) const RAWOTAKU_SORT_VALUES: &[(&str, &str)] = &[
    ("デフォルト", "default"),
    ("最新の更新", "latest-updated"),
    ("最も見られました", "most-viewed"),
    ("Title [A-Z]", "title-az"),
    ("Title [Z-A]", "title-za"),
];

const MANGANOW_TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "8"),
    ("Manhua", "53"),
    ("Manhwa", "39"),
    ("OEL", "169"),
    ("Web Comic", "344"),
    ("Webtoon", "983"),
];

const MANGANOW_STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Completed", "completed"),
    ("Ongoing", "ongoing"),
    ("On-hiatus", "on-hiatus"),
    ("Discontinued", "discontinued"),
    ("Not-yet-published", "not-yet-published"),
];

const MANGANOW_SCORES: &[(&str, &str)] = &[
    ("All", ""),
    ("(1) Appalling", "1"),
    ("(2) Horrible", "2"),
    ("(3) Very Bad", "3"),
    ("(4) Bad", "4"),
    ("(5) Average", "5"),
    ("(6) Fine", "6"),
    ("(7) Good", "7"),
    ("(8) Very Good", "8"),
    ("(9) Great", "9"),
    ("(10) Masterpiece", "10"),
];

const MANGANOW_GENRES: &[(&str, &str)] = &[
    ("Action", "1"),
    ("Adventure", "2"),
    ("Animated", "641"),
    ("Anime", "375"),
    ("Cartoon", "463"),
    ("Comedy", "3"),
    ("Comic", "200"),
    ("Completed", "326"),
    ("Cooking", "133"),
    ("Detective", "386"),
    ("Doujinshi", "534"),
    ("Drama", "10"),
    ("Ecchi", "41"),
    ("Fantasy", "17"),
    ("Gender Bender", "89"),
    ("Harem", "11"),
    ("Historical", "30"),
    ("Horror", "21"),
    ("Isekai", "70"),
    ("Josei", "67"),
    ("Magic", "420"),
    ("Manga", "137"),
    ("Manhua", "51"),
    ("Manhwa", "79"),
    ("Martial Arts", "12"),
    ("Mature", "22"),
    ("Mecha", "72"),
    ("Military", "1180"),
    ("Mystery", "44"),
    ("One shot", "721"),
    ("Psychological", "23"),
    ("Reincarnation", "1603"),
    ("Romance", "13"),
    ("School Life", "4"),
    ("Sci-fi", "24"),
    ("Seinen", "25"),
    ("Shoujo", "33"),
    ("Shoujo Ai", "123"),
    ("Shounen", "5"),
    ("Shounen Ai", "680"),
    ("Slice of Life", "14"),
    ("Smut", "734"),
    ("Sports", "142"),
    ("Super Power", "28"),
    ("Supernatural", "6"),
    ("Thriller", "1816"),
    ("Tragedy", "97"),
    ("Webtoon", "60"),
];

const JMANGA_TYPES: &[(&str, &str)] = &[
    ("全て", "all"),
    ("Raw Manga", "Raw Manga"),
    ("女性マンガ", "女性マンガ"),
    ("少女マンガ", "少女マンガ"),
    ("少年マンガ", "少年マンガ"),
    ("青年マンガ", "青年マンガ"),
];

const RAWOTAKU_TYPES: &[(&str, &str)] = &[
    ("全て", "all"),
    ("Raw Manga", "Raw Manga"),
    ("BLコミック", "BLコミック"),
    ("TLコミック", "TLコミック"),
    ("オトナコミック", "オトナコミック"),
    ("女性マンガ", "女性マンガ"),
    ("少女マンガ", "少女マンガ"),
    ("少年マンガ", "少年マンガ"),
    ("青年マンガ", "青年マンガ"),
];

const RAWOTAKU_STATUSES: &[(&str, &str)] = &[
    ("全て", "all"),
    ("Publishing", "Publishing"),
    ("Finished", "Finished"),
];

const RAWOTAKU_LANGUAGES: &[(&str, &str)] =
    &[("全て", "all"), ("Japanese", "ja"), ("English", "en")];

const RAWOTAKU_GENRES: &[(&str, &str)] = &[
    ("アクション", "55"),
    ("エッチ", "15706"),
    ("コメディ", "91"),
    ("ドラマ", "56"),
    ("ハーレム", "20"),
    ("ファンタジー", "1"),
    ("冒険", "54"),
    ("悪魔", "6820"),
    ("武道", "1064"),
    ("歴史的", "9600"),
    ("警察・特殊部隊", "6089"),
    ("車･バイク", "4329"),
    ("音楽", "473"),
    ("魔法", "1416"),
];

fn sort_filter_name(lang: &str) -> &'static str {
    if lang == "ja" { "選別" } else { "Sort" }
}

fn years_list(now_ms: i64) -> Vec<(String, String)> {
    let year = DateTime::from_timestamp_millis(now_ms).map_or(2026, |dt| dt.year());
    let next_year = year + 1;
    let mut out = vec![("Any".to_owned(), String::new())];
    for y in (1917..next_year).rev() {
        let s = y.to_string();
        out.push((s.clone(), s));
    }
    out
}

fn select_filter(name: &str, opts: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: opts.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    }
}

fn checkbox_group(name: &str, opts: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: opts
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn build_filters(site: &Site, now_ms: i64) -> Vec<Filter> {
    if site.has_quirk(Quirk::MangaNowFilters) {
        let years = years_list(now_ms);
        return vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            select_filter("Type", MANGANOW_TYPES),
            select_filter("Status", MANGANOW_STATUSES),
            select_filter("Score", MANGANOW_SCORES),
            Filter::Select {
                name: "Release Year".to_owned(),
                values: years.into_iter().map(|(label, _)| label).collect(),
                default: 0,
            },
            select_filter(sort_filter_name(&site.lang), DEFAULT_SORT_VALUES),
            checkbox_group("Genres", MANGANOW_GENRES),
        ];
    }
    if site.has_quirk(Quirk::JmangaFilters) {
        return vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            select_filter("タイプ", JMANGA_TYPES),
            select_filter(sort_filter_name(&site.lang), RAWOTAKU_SORT_VALUES),
        ];
    }
    if site.has_quirk(Quirk::RawOtakuFilters) {
        return vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            select_filter("タイプ", RAWOTAKU_TYPES),
            select_filter("地位", RAWOTAKU_STATUSES),
            select_filter("言語", RAWOTAKU_LANGUAGES),
            select_filter(sort_filter_name(&site.lang), RAWOTAKU_SORT_VALUES),
            checkbox_group("ジャンル", RAWOTAKU_GENRES),
        ];
    }
    vec![select_filter(
        sort_filter_name(&site.lang),
        DEFAULT_SORT_VALUES,
    )]
}

fn select_val<'a>(changes: &[FilterChange], pos: i32, opts: &'a [(&str, &str)]) -> &'a str {
    let idx = changes
        .iter()
        .find(|c| c.position == pos)
        .and_then(|c| c.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    opts.get(idx).map_or("", |(_, val)| *val)
}

fn checked_values<'a>(
    changes: &[FilterChange],
    pos: i32,
    opts: &'a [(&str, &str)],
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for ch in changes {
        if ch.position == pos
            && let Some(sub) = ch.group_change.as_deref()
            && sub.check_box_state == Some(true)
            && let Ok(idx) = usize::try_from(sub.position)
            && let Some((_, val)) = opts.get(idx)
        {
            out.push(*val);
        }
    }
    out
}

pub(crate) fn apply_filters(
    qp: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    site: &Site,
    now_ms: i64,
    changes: &[FilterChange],
) {
    if site.has_quirk(Quirk::MangaNowFilters) {
        qp.append_pair("type", select_val(changes, 2, MANGANOW_TYPES));
        qp.append_pair("status", select_val(changes, 3, MANGANOW_STATUSES));
        qp.append_pair("score", select_val(changes, 4, MANGANOW_SCORES));
        let years = years_list(now_ms);
        let y_idx = changes
            .iter()
            .find(|c| c.position == 5)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let y_val = years.get(y_idx).map_or("", |(_, v)| v.as_str());
        qp.append_pair("sy", y_val);
        qp.append_pair("sort", select_val(changes, 6, DEFAULT_SORT_VALUES));
        let genres = checked_values(changes, 7, MANGANOW_GENRES);
        qp.append_pair("genres", &genres.join(","));
    } else if site.has_quirk(Quirk::JmangaFilters) {
        qp.append_pair("type", select_val(changes, 1, JMANGA_TYPES));
        qp.append_pair("status", "all");
        qp.append_pair("language", "all");
        qp.append_pair("sort", select_val(changes, 2, RAWOTAKU_SORT_VALUES));
    } else if site.has_quirk(Quirk::RawOtakuFilters) {
        qp.append_pair("type", select_val(changes, 2, RAWOTAKU_TYPES));
        qp.append_pair("status", select_val(changes, 3, RAWOTAKU_STATUSES));
        qp.append_pair("language", select_val(changes, 4, RAWOTAKU_LANGUAGES));
        qp.append_pair("sort", select_val(changes, 5, RAWOTAKU_SORT_VALUES));
        for g in checked_values(changes, 6, RAWOTAKU_GENRES) {
            qp.append_pair("genre[]", g);
        }
    } else {
        qp.append_pair("sort", select_val(changes, 0, DEFAULT_SORT_VALUES));
    }
}
