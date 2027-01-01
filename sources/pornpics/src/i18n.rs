const EN: &[(&str, &str)] = &[
    ("chapter.name.default", "Gallery"),
    ("config-category-title", "Categories"),
    (
        "config-category-summary",
        "Categories for popular and recently updated lists",
    ),
    ("config-category-option-default", "Default"),
    ("config-category-option-asian", "Asian"),
    ("config-category-option-chinese", "Chinese"),
    ("config-category-option-korean", "Korean"),
    ("config-category-option-japanese", "Japanese"),
    ("config-category-option-russian", "Russian"),
    ("config-category-option-ukrainian", "Ukrainian"),
    ("config-category-option-big-tits", "Big tits"),
    ("config-category-option-natural-tits", "Natural tits"),
    ("config-category-option-cosplay", "Cosplay"),
    ("config-category-option-cute", "Cute"),
    ("config-category-option-glasses", "Glasses"),
    ("config-category-option-maid", "Maid"),
    ("config-category-option-nurse", "Nurse"),
    ("config-category-option-nun", "Nun"),
    ("config-category-option-stockings", "Stockings"),
    ("config-category-option-twins", "Twins"),
    (
        "filter.header.ignored-when-search",
        "These filters will be ignored when text search is active!",
    ),
    (
        "filter.header.select-active-category-type",
        "Set activate category",
    ),
    (
        "filter.header.select-category-type-param",
        "Set category parameters",
    ),
    ("filter.time.title", "Sort"),
    ("filter.time.option.popular", "Most Popular"),
    ("filter.time.option.recent", "Most Recent"),
    ("filter.active-category-type.title", "Active categories"),
    (
        "filter.active-category-type.option.categories",
        "Categories",
    ),
    ("filter.active-category-type.option.tags", "Tags"),
    ("filter.active-category-type.option.porn-star", "Porn Star"),
    ("filter.active-category-type.option.channels", "Channels"),
    ("filter.category-type.categories.title", "Categories"),
    ("filter.category-type.tags.title", "Tags"),
    ("filter.category-type.porn-star.title", "Porn Star"),
    ("filter.category-type.channels.title", "Channels"),
];

const ZH: &[(&str, &str)] = &[
    ("chapter.name.default", "画廊"),
    ("config-category-title", "分类"),
    ("config-category-summary", "分类用于热门和最近更新列表"),
    ("config-category-option-default", "默认"),
    ("config-category-option-asian", "亚洲人"),
    ("config-category-option-chinese", "中国人"),
    ("config-category-option-korean", "韩国人"),
    ("config-category-option-japanese", "日本人"),
    ("config-category-option-russian", "俄罗斯人"),
    ("config-category-option-ukrainian", "乌克兰人"),
    ("config-category-option-big-tits", "巨乳"),
    ("config-category-option-natural-tits", "天然巨乳"),
    ("config-category-option-cosplay", "角色扮演"),
    ("config-category-option-cute", "可爱"),
    ("config-category-option-glasses", "眼镜"),
    ("config-category-option-maid", "女仆"),
    ("config-category-option-nurse", "护士"),
    ("config-category-option-nun", "修女"),
    ("config-category-option-stockings", "丝袜"),
    ("config-category-option-twins", "双胞胎"),
    (
        "filter.header.ignored-when-search",
        "以下过滤在文本搜索时会被忽略！",
    ),
    (
        "filter.header.select-active-category-type",
        "选择激活分类类型",
    ),
    (
        "filter.header.select-category-type-param",
        "选择分类类型参数",
    ),
    ("filter.time.title", "排序"),
    ("filter.time.option.popular", "最受欢迎"),
    ("filter.time.option.recent", "最近更新"),
    ("filter.active-category-type.title", "激活分类类型"),
    ("filter.active-category-type.option.categories", "分类"),
    ("filter.active-category-type.option.tags", "标签"),
    ("filter.active-category-type.option.porn-star", "色情明星"),
    ("filter.active-category-type.option.channels", "频道"),
    ("filter.category-type.categories.title", "分类"),
    ("filter.category-type.tags.title", "标签"),
    ("filter.category-type.porn-star.title", "色情明星"),
    ("filter.category-type.channels.title", "频道"),
];

pub(crate) fn text(zh: bool, key: &str) -> &'static str {
    let table = if zh { ZH } else { EN };
    table
        .iter()
        .chain(EN)
        .find(|(name, _)| *name == key)
        .map_or("", |&(_, value)| value)
}
