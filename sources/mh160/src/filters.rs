use ext_common::api::{Filter, FilterChange};

pub(crate) const CATEGORY_NAME: &str = "分类";

const CATEGORY_OPTIONS: &[(&str, Option<&str>)] = &[
    ("全部分类", None),
    ("连载中", Some("lianzai")),
    ("完结", Some("wanjie")),
    ("日韩", Some("zaixian_rhmh")),
    ("内地", Some("zaixian_dlmh")),
    ("港台", Some("zaixian_gtmh")),
    ("欧美", Some("zaixian_ommh")),
    ("其他", Some("zaixian_qita")),
    ("少年", Some("shaonianqu")),
    ("少女", Some("shaonvqu")),
    ("青年", Some("qingnian")),
    ("少儿", Some("shaoer")),
    ("热血", Some("rexue")),
    ("格斗", Some("gedou")),
    ("科幻", Some("kehuan")),
    ("竞技", Some("jingji")),
    ("搞笑", Some("gaoxiao")),
    ("推理", Some("tuili")),
    ("恐怖", Some("kongbu")),
    ("耽美", Some("danmei")),
    ("恋爱", Some("lianai")),
    ("生活", Some("shenghuo")),
    ("战争", Some("zhanzheng")),
    ("故事", Some("gushi")),
    ("冒险", Some("maoxian")),
    ("魔幻", Some("mohuan")),
    ("玄幻", Some("xuanhuan")),
    ("校园", Some("xiaoyuan")),
    ("悬疑", Some("xuanyi")),
    ("萌系", Some("mengxi")),
    ("穿越", Some("chuanyue")),
    ("后宫", Some("hougong")),
    ("都市", Some("dushi")),
    ("武侠", Some("wuxia")),
    ("历史", Some("lishi")),
    ("同人", Some("tongren")),
    ("励志", Some("lizhi")),
    ("百合", Some("baihe")),
    ("治愈", Some("zhiyu")),
    ("机甲", Some("jijia")),
    ("纯爱", Some("chunai")),
    ("美食", Some("meishi")),
    ("血腥", Some("xuexing")),
    ("僵尸", Some("jiangshi")),
    ("恶搞", Some("egao")),
    ("虐心", Some("nuexin")),
    ("动作", Some("dongzuo")),
    ("惊险", Some("jingxian")),
    ("唯美", Some("weimei")),
    ("震撼", Some("zhenhan")),
    ("复仇", Some("fuchou")),
    ("侦探", Some("zhentan")),
    ("脑洞", Some("naodong")),
    ("奇幻", Some("qihuan")),
    ("宫斗", Some("gongdou")),
    ("爆笑", Some("baoxiao")),
    ("运动", Some("yundong")),
    ("青春", Some("qingchun")),
    ("灵异", Some("lingyi")),
    ("古风", Some("gufeng")),
    ("权谋", Some("quanmou")),
    ("节操", Some("jiecao")),
    ("明星", Some("mingxing")),
    ("暗黑", Some("anhei")),
    ("社会", Some("shehui")),
    ("浪漫", Some("langman")),
    ("仙侠", Some("xianxia")),
    ("伪娘", Some("weiniang")),
];

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![Filter::Select {
        name: CATEGORY_NAME.to_owned(),
        values: CATEGORY_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }]
}

#[must_use]
pub(crate) fn selected_slug(changes: &[FilterChange]) -> Option<&'static str> {
    let state = changes
        .iter()
        .filter(|change| change.position == 0)
        .find_map(|change| change.select_state)?;
    let index = usize::try_from(state).ok()?;
    CATEGORY_OPTIONS.get(index).and_then(|(_, slug)| *slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(state: i32) -> FilterChange {
        FilterChange {
            position: 0,
            text_state: None,
            check_box_state: None,
            tri_state: None,
            select_state: Some(state),
            sort_state: None,
            group_change: None,
        }
    }

    #[test]
    fn the_first_category_browses_the_hot_ranking() {
        assert_eq!(selected_slug(&[]), None);
        assert_eq!(selected_slug(&[select(0)]), None);
        assert_eq!(selected_slug(&[select(1)]), Some("lianzai"));
        assert_eq!(selected_slug(&[select(999)]), None);
        assert_eq!(selected_slug(&[select(-1)]), None);
    }
}
