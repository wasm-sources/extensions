use ext_common::api::Filter;

const FILTER_HINT: &str = "Doesn't work with text search";

const TAGS: &[(i64, &str)] = &[
    (-1, ""),
    (7, "日曜日"),
    (12, "オリジナル"),
    (38, "グルメ"),
    (138, "FUZコミックス"),
    (288, "広告で人気の作品"),
    (462, "オリジナル作品の最新話が無料化！"),
    (540, "ギャグ・コメディ"),
    (552, "日常"),
    (23, "学園"),
    (26, "SF・ファンタジー"),
    (29, "恋愛"),
    (13, "男性向け"),
    (549, "百合"),
    (41, "お仕事・趣味"),
    (56, "週刊漫画TIMES"),
    (150, "芳文社コミックス"),
    (537, "スポーツ"),
    (68, "まんがタイムきららフォワード"),
    (141, "まんがタイムKRコミックス"),
    (291, "新規連載作品"),
    (204, "まんがタイムオリジナル"),
    (6, "土曜日"),
    (1274, "6/3発売 FUZオリジナル作品新刊"),
    (2, "火曜日"),
    (14, "女性向け"),
    (44, "バトル・アクション"),
    (47, "ミステリー・サスペンス"),
    (83, "BL"),
    (32, "メディア化"),
    (50, "歴史・時代"),
    (20, "４コマ"),
    (147, "まんがタイムコミックス"),
    (5, "金曜日"),
    (543, "異世界"),
    (35, "ヒューマンドラマ"),
    (65, "まんがタイムきららキャラット"),
    (4, "木曜日"),
    (59, "まんがタイムきらら"),
    (153, "ラバココミックス"),
    (201, "まんがタイム"),
    (3, "水曜日"),
    (62, "まんがタイムきららMAX"),
    (17, "読切"),
    (1, "月曜日"),
    (74, "ゆるキャン△"),
    (207, "コミックトレイル"),
    (77, "城下町のダンデライオン"),
    (156, "トレイルコミックス"),
    (198, "まんがホーム"),
    (71, "魔法少女まどか☆マギカ"),
    (177, "花音コミックス"),
    (1175, "価格改定対象作品"),
];

pub(crate) const TAG_POSITION: usize = 0;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Tags".to_owned(),
            values: TAGS.iter().map(|(_, name)| (*name).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn selected_tag(changes: &[ext_common::api::FilterChange]) -> Option<i64> {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(TAG_POSITION))?
        .select_state?;
    let index = usize::try_from(state).ok()?;
    if index == 0 {
        return None;
    }
    TAGS.get(index).map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::api::FilterChange;

    fn change(state: i32) -> FilterChange {
        FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_first_option_selects_nothing() {
        assert_eq!(selected_tag(&[]), None);
        assert_eq!(selected_tag(&[change(0)]), None);
        assert_eq!(selected_tag(&[change(1)]), Some(7));
        assert_eq!(selected_tag(&[change(51)]), Some(177));
        assert_eq!(selected_tag(&[change(52)]), Some(1175));
        assert_eq!(selected_tag(&[change(53)]), None);
    }

    #[test]
    fn the_filter_list_is_the_tag_select_plus_hints() {
        let list = filters();
        assert_eq!(list.len(), 3);
        assert!(
            matches!(list.first().unwrap(), Filter::Select { name, values, .. } if name == "Tags" && values.len() == 53)
        );
    }
}
