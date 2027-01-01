use std::sync::LazyLock;

use regex::Regex;

static TITLE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:\s*(?:\([^()]*\)|\{[^{}]*\}|\[[^\]\r\n]*\]|«[^»]*»|〘[^〙]*〙|「[^」]*」|『[^』]*』|≪[^≫]*≫|﹛[^﹜]*﹜|〖[^〖〗]*〗|𖤍.+?𖤍|《[^》]*》|⌜.+?⌝|⟨[^⟩]*⟩)\s*)+|(?:\s*(?:\([^()]*\)|\{[^{}]*\}|\[[^\]\r\n]*\]|«[^»]*»|〘[^〙]*〙|「[^」]*」|『[^』]*』|≪[^≫]*≫|﹛[^﹜]*﹜|〖[^〖〗]*〗|𖤍.+?𖤍|《[^》]*》|⌜.+?⌝|⟨[^⟩]*⟩|/\s*Official)\s*)+$",
    )
    .ok()
});

pub(crate) fn clean_title(title: &str, custom_regex: &str, remove_version: bool) -> String {
    let mut temp = title.to_owned();
    if !custom_regex.is_empty()
        && let Ok(re) = Regex::new(custom_regex)
    {
        temp = re.replace_all(&temp, "").into_owned();
    }
    if remove_version && let Some(re) = TITLE_RE.as_ref() {
        temp = re.replace_all(&temp, "").into_owned();
    }
    temp.trim().to_owned()
}

pub(crate) fn is_valid_regex(pattern: &str) -> bool {
    Regex::new(pattern).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_version_tags_and_custom_regex() {
        assert_eq!(
            clean_title("My Manga (Official) [Uncensored]", "", true),
            "My Manga"
        );
        assert_eq!(
            clean_title("[Scan] My Manga / Official", "", true),
            "My Manga"
        );
        assert_eq!(
            clean_title("My Manga - Raw", r"\s*-\s*Raw$", false),
            "My Manga"
        );
    }
}
