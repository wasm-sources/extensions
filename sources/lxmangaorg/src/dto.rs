use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub(crate) struct FilterOption {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct FilterData {
    pub classifications: Vec<FilterOption>,
    pub genres: Vec<FilterOption>,
    pub doujinshi: Vec<FilterOption>,
    pub authors: Vec<FilterOption>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListResponse {
    pub data: ChapterListData,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListData {
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub title: String,
    pub link: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_data_parses_the_recorded_shape() {
        let json = r#"{"classifications":[{"name":"Hot","path":"/truyen-tranh-hot"}],"genres":[{"name":"Adult","path":"/genre/adult"}],"doujinshi":[],"authors":[]}"#;
        let data: FilterData = serde_json::from_str(json).unwrap();
        assert_eq!(data.classifications.first().unwrap().name, "Hot");
        assert_eq!(data.genres.first().unwrap().path, "/genre/adult");
        assert!(data.doujinshi.is_empty());
    }

    #[test]
    fn chapter_lists_nest_the_chapters_under_data() {
        let json = r#"{"data":{"chapters":[{"title":"Truyện &#8220;Tống Ngọc","link":"https://lxmanga.org/a.html"}]}}"#;
        let response: ChapterListResponse = serde_json::from_str(json).unwrap();
        assert_eq!(response.data.chapters.len(), 1);
        assert_eq!(
            response.data.chapters.first().unwrap().link,
            "https://lxmanga.org/a.html"
        );
        assert!(
            response
                .data
                .chapters
                .first()
                .unwrap()
                .title
                .contains("&#8220;")
        );
    }
}
