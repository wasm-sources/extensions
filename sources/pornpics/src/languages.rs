use ext_common::api::SourceInfo;
const IDS: &[(&str, i64)] = &[
    ("zh", 7_079_014_519_404_224_786),
    ("es", 2_780_049_974_046_464_526),
    ("de", 7_525_122_656_976_466_135),
    ("fr", 1_811_020_652_695_548_403),
    ("it", 5_665_224_319_388_354_154),
    ("ru", 6_286_909_977_307_030_053),
    ("ja", 1_918_812_460_576_284_253),
];
pub(super) fn info(code: &str) -> SourceInfo {
    let (lang, name, id) = {
        let id = IDS
            .iter()
            .find(|(lang, _)| *lang == code)
            .map_or(1_459_635_082_044_256_286, |(_, id)| *id);
        (code, "PornPics", id)
    };
    let base = "https://www.pornpics.com";
    SourceInfo {
        id,
        name: name.into(),
        lang: lang.into(),
        display_name: format!("{name} ({})", lang.to_uppercase()),
        supports_latest: true,
        is_configurable: true,
        base_url: Some(base.into()),
        home_url: Some(base.into()),
    }
}
