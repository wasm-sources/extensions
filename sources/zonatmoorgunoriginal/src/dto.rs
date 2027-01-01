use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct LibraryPageDto {
    pub html: String,
}

#[derive(Deserialize)]
pub(crate) struct SearchSuggestionDto {
    pub title: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

impl SearchSuggestionDto {
    pub(crate) fn manga_url(
        &self,
        expected_title: &str,
        expected_kind: Option<&str>,
    ) -> Option<&str> {
        let url = self.url.as_deref()?;
        let title_matches = self.title.as_deref().is_some_and(|title| {
            title.trim().to_lowercase() == expected_title.trim().to_lowercase()
        });
        let kind_matches = expected_kind.is_none_or(|expected| {
            self.kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case(expected))
        });
        (title_matches && kind_matches && url.contains("/library/")).then_some(url)
    }
}
