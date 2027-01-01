use ext_common::api::{Filter, FilterChange, Preference};
const OPTIONS: &[(&str, &[&str])] = &[
    (
        "作品主題",
        &[
            "不限",
            "奇幻",
            "冒險",
            "異世界",
            "龍傲天",
            "魔法",
            "仙俠",
            "戰爭",
            "熱血",
            "戰鬥",
            "競技",
            "懸疑",
            "驚悚",
            "獵奇",
            "神鬼",
            "偵探",
            "校園",
            "日常",
            "JK",
            "JC",
            "青梅竹馬",
            "妹妹",
            "大小姐",
            "女兒",
            "愛情",
            "耽美",
            "百合",
            "NTR",
            "後宮",
            "職場",
            "經營",
            "犯罪",
            "旅行",
            "群像",
            "女性視角",
            "歷史",
            "武俠",
            "東方",
            "勵志",
            "宅系",
            "科幻",
            "機戰",
            "遊戲",
            "異能",
            "腦洞",
            "病嬌",
            "人外",
            "復仇",
            "鬥智",
            "惡役",
            "間諜",
            "治癒",
            "歡樂",
            "萌系",
            "末日",
            "大逃殺",
            "音樂",
            "美食",
            "性轉",
            "偽娘",
            "穿越",
            "童話",
            "轉生",
            "黑暗",
            "溫馨",
            "超自然",
            "青春",
        ],
    ),
    (
        "作品分類",
        &[
            "全部",
            "奇幻冒險",
            "戰鬥熱血",
            "懸疑驚悚",
            "校園青春",
            "愛情浪漫",
            "職場都市",
            "歷史文化",
            "科幻未來",
            "奇異幻想",
            "治癒溫馨",
            "末日生存",
            "其他分類",
        ],
    ),
    (
        "作品地區",
        &["不限", "日本", "韓國", "港台", "歐美", "大陸"],
    ),
    (
        "發表年代",
        &[
            "不限", "2026年", "2025年", "2024年", "2023年", "2022年", "2021年", "2020年", "2019年",
            "2018年", "2017年", "2016年", "2015年", "2014年", "2013年", "2012年", "2011年",
            "2010年", "00年代", "90年代", "80年代", "更早",
        ],
    ),
    (
        "排序方式",
        &[
            "最近更新",
            "月點擊",
            "周點擊",
            "月推薦",
            "周推薦",
            "月鮮花",
            "周鮮花",
            "字數",
            "收藏數",
            "最新入庫",
        ],
    ),
    ("是否動畫", &["不限", "已動畫化", "未動畫化"]),
    ("是否輕改", &["不限", "輕改漫畫", "普通漫畫"]),
    (
        "這本漫畫真厲害",
        &[
            "不限", "2027", "2026", "2025", "2024", "2023", "2022", "2021", "2020", "2019", "2018",
            "2017", "2016", "2015", "2014", "2013", "2012", "2011", "2010", "2009", "2008", "2007",
            "2006",
        ],
    ),
    ("連載狀態", &["不限", "連載", "完結"]),
    (
        "更新時間",
        &["不限", "三日內", "七日內", "半月內", "一月內"],
    ),
];
const YEAR: &[&str; 22] = &[
    "0", "2026", "2025", "2024", "2023", "2022", "2021", "2020", "2019", "2018", "2017", "2016",
    "2015", "2014", "2013", "2012", "2011", "2010", "2000", "1990", "1980", "1970",
];
const SORT: &[&str; 10] = &[
    "lastupdate",
    "monthvisit",
    "weekvisit",
    "monthvote",
    "weekvote",
    "monthflower",
    "weekflower",
    "words",
    "goodnum",
    "postdate",
];
const AWARD: &[&str; 23] = &[
    "0", "2027", "2026", "2025", "2024", "2023", "2022", "2021", "2020", "2019", "2018", "2017",
    "2016", "2015", "2014", "2013", "2012", "2011", "2010", "2009", "2008", "2007", "2006",
];

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).into()).collect()
}

pub(crate) fn filters() -> Vec<Filter> {
    let mut list = vec![Filter::Header {
        name: "篩選條件（搜尋關鍵字時無效）".into(),
    }];
    list.extend(OPTIONS.iter().map(|(name, values)| Filter::Select {
        name: (*name).into(),
        values: strings(values),
        default: 0,
    }));
    list
}

pub(crate) fn path(page: i32, changes: &[FilterChange]) -> String {
    let state = |pos: i32| {
        changes
            .iter()
            .find(|c| c.position == pos)
            .and_then(|c| c.select_state)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|i| {
                OPTIONS
                    .get(usize::try_from(pos - 1).unwrap_or_default())
                    .is_some_and(|options| *i < options.1.len())
            })
            .unwrap_or_default()
    };
    format!(
        "/filter/{}_{}_{}_{}_{}_{}_{}_{}_{page}_0_{}_{}.html",
        (*SORT.get(state(5)).unwrap_or(&SORT[0])),
        state(1),
        state(9),
        state(6),
        state(3),
        state(2),
        state(10),
        state(7),
        (*YEAR.get(state(4)).unwrap_or(&YEAR[0])),
        (*AWARD.get(state(8)).unwrap_or(&AWARD[0]))
    )
}

const DEFAULT: &str = "/top/weekvisit/%d.html";
const SECTIONS: &[&str] = &["A", "B", "C"];

#[derive(Clone)]
pub(crate) struct Settings {
    pub popular: String,
    pub sections: Vec<String>,
    pub solve: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            popular: DEFAULT.into(),
            sections: strings(SECTIONS),
            solve: false,
        }
    }
}

impl Settings {
    pub(crate) fn preferences(&self) -> Vec<Preference> {
        vec![
            Preference::ListPreference {
                key: Some("POPULAR_MANGA_DISPLAY".into()),
                title: Some("熱門漫畫顯示内容".into()),
                summary: Some("%s".into()),
                visible: true,
                enabled: true,
                current_value: Some(self.popular.clone()),
                default: Some(DEFAULT.into()),
                entries: strings(&[
                    "月點擊榜",
                    "周點擊榜",
                    "月推薦榜",
                    "周推薦榜",
                    "月鮮花榜",
                    "周鮮花榜",
                    "月雞蛋榜",
                    "周雞蛋榜",
                    "最新入庫",
                    "收藏榜",
                    "新書榜",
                ]),
                entry_values: [
                    "monthvisit",
                    "weekvisit",
                    "monthvote",
                    "weekvote",
                    "monthflower",
                    "weekflower",
                    "monthegg",
                    "weekegg",
                    "postdate",
                    "goodnum",
                    "newhot",
                ]
                .map(|key| format!("/top/{key}/%d.html"))
                .into(),
            },
            Preference::MultiSelectListPreference {
                key: Some("DESCRIPTION".into()),
                title: Some("作品信息顯示偏好".into()),
                summary: Some("設定作品簡介中需要顯示的額外信息".into()),
                visible: true,
                enabled: true,
                current_value: Some(self.sections.clone()),
                default: Some(strings(SECTIONS)),
                dialog_title: Some("勾選需要顯示的信息".into()),
                dialog_message: None,
                entries: strings(&["作品公告", "作品别名", "跳轉連結"]),
                entry_values: strings(SECTIONS),
            },
            Preference::SwitchPreference {
                key: Some("SOLVE_CAPTCHA".into()),
                title: Some("自動輸入搜尋驗證碼".into()),
                summary: Some(
                    "搜尋需要驗證碼時自動識別並提交；關閉時需在 WebView 中手動驗證".into(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.solve),
                default: false,
            },
        ]
    }
}
