use ext_common::api::{Filter, FilterChange, SortSelection};

const SORTS: &[(&str, &str); 2] = &[("更新時間", "datetime_updated"), ("熱度", "popular")];

const THEMES: &[(&str, Option<&str>)] = &[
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

pub(crate) struct FilterState {
    sort: SortSelection,
    theme: usize,
}

impl Default for FilterState {
    fn default() -> Self {
        Self {
            sort: SortSelection {
                index: 0,
                ascending: false,
            },
            theme: 0,
        }
    }
}

impl FilterState {
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                1 => {
                    if let Some(sort) = change.sort_state {
                        state.sort = sort;
                    }
                }
                2 => {
                    if let Some(theme) = change
                        .select_state
                        .and_then(|theme| usize::try_from(theme).ok())
                    {
                        state.theme = theme;
                    }
                }
                _ => {}
            }
        }
        state
    }

    pub(crate) fn ordering(&self) -> String {
        let name = SORTS
            .get(usize::try_from(self.sort.index).unwrap_or(usize::MAX))
            .map_or(SORTS[0].1, |(_, name)| *name);
        format!("{}{name}", if self.sort.ascending { "" } else { "-" })
    }

    pub(crate) fn theme(&self) -> Option<&'static str> {
        THEMES.get(self.theme).and_then(|(_, theme)| *theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sort_filter_defaults_to_newest_first() {
        assert_eq!(FilterState::default().ordering(), "-datetime_updated");
        let changes = [FilterChange {
            position: 1,
            sort_state: Some(SortSelection {
                index: 1,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        assert_eq!(FilterState::from_changes(&changes).ordering(), "popular");
    }

    #[test]
    fn the_first_theme_is_every_theme() {
        assert_eq!(FilterState::default().theme(), None);
        let changes = [FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(FilterState::from_changes(&changes).theme(), Some("aiqing"));
    }

    #[test]
    fn the_filter_list_has_its_header_sort_and_theme() {
        let filters = filter_list();
        assert_eq!(filters.len(), 3);
        match filters.get(1).unwrap() {
            Filter::Sort { values, .. } => assert_eq!(values.len(), 2),
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
        match filters.get(2).unwrap() {
            Filter::Select { values, .. } => assert_eq!(values.len(), 21),
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }
}
