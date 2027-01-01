#[derive(serde::Deserialize)]
pub(crate) struct TermDto {
    pub id: i64,
    pub name: String,
    pub slug: String,
}

#[derive(serde::Deserialize)]
pub(crate) struct PostDto {
    #[serde(rename = "date_gmt")]
    pub date_gmt: String,
    pub title: RenderedDto,
    #[serde(rename = "class_list")]
    pub class_list: Vec<String>,
}

impl PostDto {
    pub(crate) fn is_locked(&self) -> bool {
        self.class_list
            .iter()
            .any(|class| class == "post-password-required")
    }

    pub(crate) fn date(&self) -> i64 {
        crate::parse_instant(&format!("{}Z", self.date_gmt))
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct PageDto {
    pub content: RenderedDto,
}

#[derive(serde::Deserialize)]
pub(crate) struct RenderedDto {
    pub rendered: String,
}
