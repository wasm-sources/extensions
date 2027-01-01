use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    desc: String,
    #[serde(rename = "g_url")]
    pub url: String,
    #[serde(rename = "t_url")]
    pub thumbnail_url: String,
}

#[derive(Clone)]
pub(crate) struct Category {
    pub name: String,
    pub link: String,
}

impl MangaDto {
    pub(crate) fn title(&self) -> String {
        let trimmed = self.url.trim_end_matches('/');
        let tail = trimmed.rsplit_once('-').map_or(trimmed, |(_, id)| id);
        let id = if tail.chars().all(|c| c.is_ascii_digit()) {
            tail
        } else {
            ""
        };
        let desc = self.desc.strip_suffix(id).unwrap_or(self.desc.as_str());
        let desc = desc.trim();
        if desc.is_empty() {
            slug_to_title(&self.url)
        } else {
            desc.to_owned()
        }
    }
}

fn slug_to_title(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    let segment = trimmed.rsplit_once('/').map_or(trimmed, |(_, last)| last);
    let mut chars = segment.chars();
    let capitalized: String = chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    });
    capitalized
        .split('-')
        .filter(|part| !part.chars().all(|c| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join(" ")
}
