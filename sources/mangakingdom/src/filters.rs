use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str); 5] = &[
    ("人気順", "popular"),
    ("新着順", "new"),
    ("まんがレポの多い順", "report_num"),
    ("連載時期の新しい順", "publish"),
    ("50音順", "kana"),
];
const FINISHED: &[(&str, &str); 3] = &[("指定しない", "0"), ("完結のみ", "1"), ("未完結のみ", "2")];
const FREE: &[(&str, &str); 6] = &[
    ("指定しない", ""),
    ("じっくり試し読み", "1"),
    ("期間限定", "2"),
    ("1冊以上無料", "3"),
    ("2冊以上無料", "4"),
    ("3冊以上無料", "5"),
];
const MANGA_REPO: &[(&str, &str); 4] = &[
    ("指定しない", ""),
    ("10件以上", "10"),
    ("50件以上", "50"),
    ("100件以上", "100"),
];
const DISTRIBUTION: &[(&str, &str); 3] = &[
    ("指定しない", "0"),
    ("巻配信有り", "1"),
    ("コマ配信有り", "2"),
];
const CATEGORIES: &[(&str, &str)] = &[
    ("女性", "34"),
    ("少女", "3"),
    ("青年", "1"),
    ("少年", "2"),
    ("オトナ", "104"),
    ("ＴＬ", "31"),
    ("ＢＬ", "20"),
];
const GENRES: &[(&str, &str)] = &[
    ("恋愛", "7"),
    ("ヒューマンドラマ", "35"),
    ("サスペンス・ミステリー", "15"),
    ("ホラー", "9"),
    ("ギャグ・コメディ", "14"),
    ("職業・ビジネス", "4"),
    ("医療・病院系", "49"),
    ("ネオン", "59"),
    ("グルメ", "11"),
    ("歴史・時代劇", "8"),
    ("アクション・アドベンチャー", "13"),
    ("SF・ファンタジー", "17"),
    ("ヤンキー・任侠", "5"),
    ("ギャンブル", "16"),
    ("スポーツ", "12"),
];
const KEYWORDS: &[(&str, &str)] = &[
    ("出産・育児", "42"),
    ("くらし・生活", "26"),
    ("感動", "23"),
    ("純愛", "560"),
    ("ラブコメ", "47"),
    ("日常", "579"),
    ("ツンデレ", "573"),
    ("学園", "110"),
    ("三角関係", "557"),
    ("オフィス", "111"),
    ("愛憎劇", "63"),
    ("復讐", "334"),
    ("ミステリー", "60"),
    ("教育", "550"),
    ("4コマ", "170"),
    ("エッセイ", "171"),
    ("映画化", "597"),
    ("ドラマ化", "578"),
    ("アニメ化", "57"),
];
const MAGAZINES: &[(&str, &str)] = &[
    ("週刊少年サンデー", "1"),
    ("週刊少年ジャンプ", "43"),
    ("週刊少年マガジン", "82"),
    ("ビッグコミックオリジナル", "27"),
    ("ウルトラジャンプ", "62"),
    ("モーニング", "106"),
    ("ベツコミ", "16"),
    ("マーガレット", "51"),
    ("デザート", "94"),
    ("プチコミック", "37"),
    ("FEEL YOUNG", "469"),
    ("Kiss", "119"),
];

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn checkbox(name: &str) -> Filter {
    Filter::CheckBox {
        name: name.to_owned(),
        default: false,
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

fn header(name: &str) -> Filter {
    Filter::Header {
        name: name.to_owned(),
    }
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        header("Note: Search and active filters are applied together"),
        select("並べ替え", SORTS),
        group("カテゴリ", CATEGORIES),
        group("ジャンル", GENRES),
        group("キーワード", KEYWORDS),
        group("掲載誌", MAGAZINES),
        select("完結形式", FINISHED),
        select("無料キャンペーン", FREE),
        checkbox("割引あり"),
        checkbox("オトナ・TL・BL作品を除く"),
        select("まんがレポ", MANGA_REPO),
        select("配信形式", DISTRIBUTION),
        separator(),
        header("価格 (空欄で無指定 / pt)"),
        text("コマ最大価格 (pt)"),
        text("巻最大価格 (pt)"),
        separator(),
        header("配信巻数・話数 (空欄で無指定)"),
        text("コマ最小話数"),
        text("コマ最大話数"),
        text("巻最小数"),
        text("巻最大数"),
    ]
}

#[derive(Default)]
pub(crate) struct SearchState {
    sort: usize,
    categories: Vec<bool>,
    genres: Vec<bool>,
    keywords: Vec<bool>,
    magazines: Vec<bool>,
    finished: usize,
    free: usize,
    discount: bool,
    without_sexy: bool,
    manga_repo: usize,
    distribution: usize,
    point_fv_max: String,
    point_pv_max: String,
    volume_fv_min: String,
    volume_fv_max: String,
    volume_pv_min: String,
    volume_pv_max: String,
}

impl SearchState {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            categories: vec![false; CATEGORIES.len()],
            genres: vec![false; GENRES.len()],
            keywords: vec![false; KEYWORDS.len()],
            magazines: vec![false; MAGAZINES.len()],
            ..Self::default()
        }
    }

    pub(crate) fn apply(&mut self, change: &FilterChange) {
        let index = usize::try_from(change.position).ok();
        match index {
            Some(1) => self.sort = select_index(change, SORTS.len()),
            Some(2) => apply_group(&mut self.categories, change),
            Some(3) => apply_group(&mut self.genres, change),
            Some(4) => apply_group(&mut self.keywords, change),
            Some(5) => apply_group(&mut self.magazines, change),
            Some(6) => self.finished = select_index(change, FINISHED.len()),
            Some(7) => self.free = select_index(change, FREE.len()),
            Some(8) => {
                if let Some(value) = change.check_box_state {
                    self.discount = value;
                }
            }
            Some(9) => {
                if let Some(value) = change.check_box_state {
                    self.without_sexy = value;
                }
            }
            Some(10) => self.manga_repo = select_index(change, MANGA_REPO.len()),
            Some(11) => self.distribution = select_index(change, DISTRIBUTION.len()),
            Some(14) => set_text(&mut self.point_fv_max, change),
            Some(15) => set_text(&mut self.point_pv_max, change),
            Some(18) => set_text(&mut self.volume_fv_min, change),
            Some(19) => set_text(&mut self.volume_fv_max, change),
            Some(20) => set_text(&mut self.volume_pv_min, change),
            Some(21) => set_text(&mut self.volume_pv_max, change),
            _ => {}
        }
    }
}

fn select_index(change: &FilterChange, len: usize) -> usize {
    change
        .select_state
        .and_then(|state| usize::try_from(state).ok())
        .filter(|&index| index < len)
        .unwrap_or_default()
}

fn set_text(target: &mut String, change: &FilterChange) {
    if let Some(text) = &change.text_state {
        target.clone_from(text);
    }
}

fn apply_group(target: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(value) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = value;
    }
}

fn push_checked(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    options: &[(&str, &str)],
    states: &[bool],
) {
    for ((_, value), checked) in options.iter().zip(states) {
        if *checked {
            params.push((key, (*value).to_owned()));
        }
    }
}

#[must_use]
pub(crate) fn search_url(page: i32, query: &str, state: &SearchState) -> String {
    let mut params: Vec<(&'static str, String)> = Vec::new();
    if !query.trim().is_empty() {
        params.push(("search_option[search_word]", query.to_owned()));
    }
    params.push((
        "search_option[sort]",
        SORTS.get(state.sort).unwrap_or(&SORTS[0]).1.to_owned(),
    ));
    push_checked(
        &mut params,
        "search_option[categories][]",
        CATEGORIES,
        &state.categories,
    );
    push_checked(
        &mut params,
        "search_option[genres][]",
        GENRES,
        &state.genres,
    );
    push_checked(
        &mut params,
        "search_option[keywords][]",
        KEYWORDS,
        &state.keywords,
    );
    push_checked(
        &mut params,
        "search_option[magazines][]",
        MAGAZINES,
        &state.magazines,
    );
    params.push((
        "search_option[finished_flag]",
        FINISHED
            .get(state.finished)
            .unwrap_or(&FINISHED[0])
            .1
            .to_owned(),
    ));
    let free = FREE.get(state.free).unwrap_or(&FREE[0]).1;
    if !free.is_empty() {
        params.push(("search_option[free_campaign_type]", free.to_owned()));
    }
    if state.discount {
        params.push(("search_option[discount_chapter][]", "1".to_owned()));
    }
    if state.without_sexy {
        params.push(("search_option[without_sexy_title][]", "1".to_owned()));
    }
    let manga_repo = MANGA_REPO.get(state.manga_repo).unwrap_or(&MANGA_REPO[0]).1;
    if !manga_repo.is_empty() {
        params.push(("search_option[mangarepo_num]", manga_repo.to_owned()));
    }
    params.push((
        "search_option[pvfv_flag]",
        DISTRIBUTION
            .get(state.distribution)
            .unwrap_or(&DISTRIBUTION[0])
            .1
            .to_owned(),
    ));
    for (key, value) in [
        ("search_option[point_fv_max]", &state.point_fv_max),
        ("search_option[point_pv_max]", &state.point_pv_max),
        ("search_option[volume_fv_min]", &state.volume_fv_min),
        ("search_option[volume_fv_max]", &state.volume_fv_max),
        ("search_option[volume_pv_min]", &state.volume_pv_min),
        ("search_option[volume_pv_max]", &state.volume_pv_max),
    ] {
        if !value.trim().is_empty() {
            params.push((key, value.clone()));
        }
    }
    if page > 1 {
        params.push(("page", page.to_string()));
    }
    build_url("https://comic.k-manga.jp/search/detail", &params)
}

#[must_use]
pub(crate) fn latest_url(page: i32) -> String {
    let params = [
        ("search_option[category]", "0".to_owned()),
        ("search_option[new]", "0".to_owned()),
        ("search_option[pvfv_flag]", "0".to_owned()),
        ("search_option[finished_flag]", "0".to_owned()),
        ("page", page.to_string()),
    ];
    build_url("https://comic.k-manga.jp/search/new/", &params)
}

fn build_url(base: &str, params: &[(&str, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&crate::html::encode_query(key));
        url.push('=');
        url.push_str(&crate::html::encode_query(value));
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_change(position: i32, child: i32, checked: bool) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn default_search_uses_the_first_options() {
        assert_eq!(
            search_url(1, "love", &SearchState::new()),
            "https://comic.k-manga.jp/search/detail?search_option%5Bsearch_word%5D=love\
             &search_option%5Bsort%5D=popular&search_option%5Bfinished_flag%5D=0\
             &search_option%5Bpvfv_flag%5D=0"
        );
    }

    #[test]
    fn search_appends_checked_groups_and_page() {
        let mut state = SearchState::new();
        state.apply(&FilterChange {
            position: 1,
            select_state: Some(2),
            ..FilterChange::default()
        });
        state.apply(&group_change(2, 0, true));
        state.apply(&group_change(3, 14, true));
        assert_eq!(
            search_url(2, "", &state),
            "https://comic.k-manga.jp/search/detail?search_option%5Bsort%5D=report_num\
             &search_option%5Bcategories%5D%5B%5D=34&search_option%5Bgenres%5D%5B%5D=12\
             &search_option%5Bfinished_flag%5D=0&search_option%5Bpvfv_flag%5D=0&page=2"
        );
    }

    #[test]
    fn latest_always_sends_the_page() {
        assert_eq!(
            latest_url(1),
            "https://comic.k-manga.jp/search/new/?search_option%5Bcategory%5D=0\
             &search_option%5Bnew%5D=0&search_option%5Bpvfv_flag%5D=0\
             &search_option%5Bfinished_flag%5D=0&page=1"
        );
    }
}
