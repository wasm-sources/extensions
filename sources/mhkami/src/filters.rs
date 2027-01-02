use ext_common::api::{Filter, FilterChange};

pub(crate) const TAGS: &[&str] = &[
    "全部",
    "长条",
    "大女主",
    "百合",
    "耽美",
    "纯爱",
    "後宫",
    "韩漫",
    "奇幻",
    "轻小说",
    "生活",
    "悬疑",
    "格斗",
    "搞笑",
    "伪娘",
    "竞技",
    "职场",
    "萌系",
    "冒险",
    "治愈",
    "都市",
    "霸总",
    "神鬼",
    "侦探",
    "爱情",
    "古风",
    "欢乐向",
    "科幻",
    "穿越",
    "性转换",
    "校园",
    "美食",
    "剧情",
    "热血",
    "节操",
    "励志",
    "异世界",
    "历史",
    "战争",
    "恐怖",
];

pub(crate) const AREAS: &[(&str, &str)] = &[
    ("全部", "9"),
    ("日漫", "1"),
    ("港台", "2"),
    ("美漫", "3"),
    ("国漫", "4"),
    ("韩漫", "5"),
    ("未分类", "6"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[("全部", "3"), ("连载中", "4"), ("已完结", "1")];

pub(crate) fn list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "剧情".into(),
            values: TAGS.iter().map(|value| (*value).into()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "地区".into(),
            values: AREAS.iter().map(|(label, _)| (*label).into()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "进度".into(),
            values: STATUSES.iter().map(|(label, _)| (*label).into()).collect(),
            default: 0,
        },
    ]
}

fn select_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn selected_tag(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 0);
    TAGS.get(idx).copied().unwrap_or("全部")
}

pub(crate) fn selected_area(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 1);
    AREAS.get(idx).map_or("9", |(_, value)| *value)
}

pub(crate) fn selected_status(changes: &[FilterChange]) -> &'static str {
    let idx = select_index(changes, 2);
    STATUSES.get(idx).map_or("3", |(_, value)| *value)
}
