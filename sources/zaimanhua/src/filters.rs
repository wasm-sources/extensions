use ext_common::api::Filter;

pub(crate) const TIMES: &[(&str, &str)] = &[
    ("不查看榜单", ""),
    ("日排行", "0"),
    ("周排行", "1"),
    ("月排行", "2"),
    ("总排行", "3"),
];

pub(crate) const RANK_TYPES: &[(&str, &str)] = &[("人气", "0"), ("吐槽", "1"), ("订阅", "2")];

pub(crate) const SORT_TYPES: &[(&str, &str)] = &[("更新排序", "1"), ("人气排序", "2")];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("全部", "0"),
    ("连载中", "2309"),
    ("已完结", "2310"),
    ("短篇", "29205"),
];

pub(crate) const CATES: &[(&str, &str)] = &[
    ("全部", "0"),
    ("少年漫画", "3262"),
    ("少女漫画", "3263"),
    ("青年漫画", "3264"),
    ("女青漫画", "13626"),
];

pub(crate) const ZONES: &[(&str, &str)] = &[
    ("全部", "0"),
    ("日本", "2304"),
    ("韩国", "2305"),
    ("欧美", "2306"),
    ("港台", "2307"),
    ("内地", "2308"),
    ("其他", "8435"),
];

pub(crate) const THEMES: &[(&str, &str)] = &[
    ("全部", "0"),
    ("冒险", "4"),
    ("欢乐向", "5"),
    ("格斗", "6"),
    ("科幻", "7"),
    ("爱情", "8"),
    ("侦探", "9"),
    ("竞技", "10"),
    ("魔法", "11"),
    ("神鬼", "12"),
    ("校园", "13"),
    ("惊悚", "14"),
    ("其他", "16"),
    ("四格", "17"),
    ("亲情", "3242"),
    ("ゆり", "3243"),
    ("秀吉", "3244"),
    ("悬疑", "3245"),
    ("纯爱", "3246"),
    ("热血", "3248"),
    ("泛爱", "3249"),
    ("历史", "3250"),
    ("战争", "3251"),
    ("萌系", "3252"),
    ("宅系", "3253"),
    ("治愈", "3254"),
    ("励志", "3255"),
    ("武侠", "3324"),
    ("机战", "3325"),
    ("音乐舞蹈", "3326"),
    ("美食", "3327"),
    ("职场", "3328"),
    ("西方魔幻", "3365"),
    ("高清单行", "4459"),
    ("TS", "4518"),
    ("东方", "5077"),
    ("魔幻", "5806"),
    ("奇幻", "5848"),
    ("节操", "6219"),
    ("轻小说", "6316"),
    ("颜艺", "6437"),
    ("搞笑", "7568"),
    ("仙侠", "7900"),
    ("舰娘", "13627"),
    ("动画", "17192"),
    ("AA", "18522"),
    ("福瑞", "23323"),
    ("生存", "23388"),
    ("日常", "30788"),
    ("画集", "31137"),
];

fn select(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::CheckBox {
            name: "启用ID跳转（搜索纯数字时）".to_owned(),
            default: false,
        },
        Filter::Group {
            name: "排行榜（搜索时无效）".to_owned(),
            filters: vec![select("榜单", TIMES), select("排序", RANK_TYPES)],
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "分类(搜索/查看排行榜时无效)".to_owned(),
        },
        Filter::Group {
            name: "筛选出满足以下所有条件的漫画".to_owned(),
            filters: vec![
                select("排序", SORT_TYPES),
                select("进度", STATUSES),
                select("读者群", CATES),
                select("地区", ZONES),
                select("题材", THEMES),
            ],
        },
    ]
}

#[must_use]
pub(crate) fn value_at(values: &[(&'static str, &'static str)], index: usize) -> &'static str {
    values.get(index).map_or("", |(_, value)| *value)
}
