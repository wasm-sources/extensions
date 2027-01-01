use std::collections::BTreeMap;

use ext_common::api::{Filter, FilterChange, SChapter};

pub(crate) const GENRES: &[(&str, Option<&str>)] = &[
    ("すべて", None),
    ("アクション", Some("1")),
    ("ファンタジー", Some("2")),
    ("グルメ", Some("10")),
    ("ホラー・サスペンス", Some("8")),
    ("ミステリー", Some("11")),
    ("歴史", Some("5")),
    ("恋愛", Some("3")),
    ("ドラマ", Some("6")),
    ("ギャグ・コメディ", Some("7")),
    ("学園", Some("4")),
    ("日常・ショート", Some("12")),
    ("仕事・スポーツ", Some("9")),
];

pub(crate) const GENRE_FILTER: usize = 1;

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Ignored when searching by keyword".to_owned(),
        },
        Filter::Select {
            name: "ジャンル".to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

pub(crate) fn genre_id(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position) == Ok(GENRE_FILTER))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    GENRES.get(state).and_then(|(_, id)| *id)
}

pub(crate) const ARTIST_ROLES: &[&str] = &["漫画", "作画"];
pub(crate) const LOCKED_MEMO: &str = "locked";

pub(crate) fn split_creators(raw: &str) -> Vec<(String, String)> {
    raw.split(['\u{3000}', '、'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once(['／', '：']) {
            Some((role, name)) => (role.to_owned(), name.to_owned()),
            None => (String::new(), part.to_owned()),
        })
        .collect()
}

pub(crate) fn creator_names(creators: &[(String, String)], artists: bool) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    for (role, name) in creators {
        let is_artist = ARTIST_ROLES.contains(&role.as_str());
        if is_artist != artists || names.iter().any(|seen| seen == name) {
            continue;
        }
        names.push(name.clone());
    }
    (!names.is_empty()).then(|| names.join(", "))
}

pub(crate) fn locked_memo() -> serde_json::Map<String, serde_json::Value> {
    let mut memo = serde_json::Map::new();
    memo.insert(LOCKED_MEMO.to_owned(), serde_json::Value::Bool(true));
    memo
}

pub(crate) fn is_locked(chapter: &SChapter) -> bool {
    chapter
        .memo
        .get(LOCKED_MEMO)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn merge_windows(windows: Vec<Vec<(i32, String)>>) -> Vec<String> {
    let mut merged: BTreeMap<i32, String> = BTreeMap::new();
    for window in windows {
        for (index, file) in window {
            merged.insert(index, file);
        }
    }
    merged.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_creator_roles() {
        let creators = split_creators("原作／須賀千夏　作画／おいば花歩");
        assert_eq!(creator_names(&creators, false).as_deref(), Some("須賀千夏"));
        assert_eq!(
            creator_names(&creators, true).as_deref(),
            Some("おいば花歩")
        );
        let single = split_creators("原作者：だれか");
        assert_eq!(creator_names(&single, false).as_deref(), Some("だれか"));
        assert_eq!(creator_names(&single, true), None);
    }

    #[test]
    fn reads_the_genre_filter() {
        let changes = [FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(genre_id(&changes), Some("2"));
        let changes = [FilterChange {
            position: 1,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(genre_id(&changes), None);
        assert_eq!(genre_id(&[]), None);
    }

    #[test]
    fn merges_page_windows_in_order() {
        let merged = merge_windows(vec![
            vec![(1, "a".to_owned()), (2, "b".to_owned())],
            vec![(6, "f".to_owned()), (7, "g".to_owned())],
        ]);
        assert_eq!(merged, vec!["a", "b", "f", "g"]);
    }

    #[test]
    fn formats_the_manga_details() {
        let creators = split_creators("原作／須賀千夏　作画／おいば花歩");
        assert_eq!(creator_names(&creators, false).as_deref(), Some("須賀千夏"));
        let locked = is_locked(&SChapter {
            memo: locked_memo(),
            ..SChapter::default()
        });
        assert!(locked);
    }
}
