use ext_common::api::{Filter, FilterChange, SortSelection};

pub(crate) const SORTS: &[(&str, &str)] = &[("更新時間", "datetime_updated"), ("熱度", "popular")];

pub(crate) const THEMES: &[(&str, Option<&str>)] = &[
    ("全部", None),
    ("愛情", Some("aiqing")),
    ("歡樂向", Some("huanlexiang")),
    ("冒險", Some("maoxian")),
    ("奇幻", Some("qihuan")),
    ("百合", Some("baihe")),
    ("校园", Some("xiaoyuan")),
    ("科幻", Some("kehuan")),
    ("東方", Some("dongfang")),
    ("耽美", Some("danmei")),
    ("格鬥", Some("gedou")),
    ("TL", Some("teenslove")),
    ("生活", Some("shenghuo")),
    ("轻小说", Some("qingxiaoshuo")),
    ("其他", Some("qita")),
    ("悬疑", Some("xuanyi")),
    ("萌系", Some("mengxi")),
    ("神鬼", Some("shengui")),
    ("职场", Some("zhichang")),
    ("治愈", Some("zhiyu")),
    ("节操", Some("jiecao")),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "輸入關鍵字搜尋時，篩選不會生效".to_owned(),
        },
        Filter::Sort {
            name: "排序".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Select {
            name: "題材".to_owned(),
            values: THEMES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

pub(crate) fn ordering(changes: &[FilterChange]) -> String {
    let selection = changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    let index = usize::try_from(selection.index).unwrap_or(0);
    let field = SORTS
        .get(index)
        .map_or("datetime_updated", |(_, field)| *field);
    if selection.ascending {
        field.to_owned()
    } else {
        format!("-{field}")
    }
}

pub(crate) fn theme(changes: &[FilterChange]) -> Option<String> {
    let index = changes
        .iter()
        .find(|change| change.position == 2)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    THEMES
        .get(index)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascension_drops_the_descending_dash() {
        let descending = FilterChange {
            position: 1,
            sort_state: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
            ..FilterChange::default()
        };
        let ascending = FilterChange {
            position: 1,
            sort_state: Some(SortSelection {
                index: 0,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        assert_eq!(ordering(&[descending]), "-popular");
        assert_eq!(ordering(&[ascending]), "datetime_updated");
        assert_eq!(ordering(&[]), "-datetime_updated");
    }

    #[test]
    fn the_all_theme_has_no_value() {
        let all = FilterChange {
            position: 2,
            select_state: Some(0),
            ..FilterChange::default()
        };
        let romance = FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(theme(&[all]), None);
        assert_eq!(theme(&[romance]), Some("aiqing".to_owned()));
        assert_eq!(theme(&[]), None);
    }
}
