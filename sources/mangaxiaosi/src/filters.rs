pub(crate) const GENRES: &[&str] = &[
    "全部", "青春", "性感", "长腿", "多人", "御姐", "巨乳", "新婚", "媳妇", "暧昧", "清纯", "调教",
    "少妇", "风骚", "同居", "淫乱", "好友", "女神", "诱惑", "偷情", "出轨", "正妹", "家教",
];

pub(crate) const AREAS: &[(&str, &str)] =
    &[("全部", "-1"), ("韩国", "1"), ("日本", "2"), ("台湾", "3")];

pub(crate) const STATUSES: &[(&str, &str)] = &[("全部", "-1"), ("连载", "0"), ("完结", "1")];

#[must_use]
pub(crate) fn genre_part(state: usize) -> &'static str {
    GENRES.get(state).map_or("全部", |genre| *genre)
}

#[must_use]
pub(crate) fn area_part(state: usize) -> &'static str {
    AREAS.get(state).map_or("-1", |(_, part)| *part)
}

#[must_use]
pub(crate) fn status_part(state: usize) -> &'static str {
    STATUSES.get(state).map_or("-1", |(_, part)| *part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_default_to_everything() {
        assert_eq!(genre_part(0), "全部");
        assert_eq!(genre_part(1), "青春");
        assert_eq!(genre_part(999), "全部");
        assert_eq!(area_part(1), "1");
        assert_eq!(area_part(999), "-1");
        assert_eq!(status_part(2), "1");
        assert_eq!(status_part(999), "-1");
    }
}
