use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct FilterOption {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Deserialize)]
pub struct FilterData {
    pub classifications: Vec<FilterOption>,
    pub genres: Vec<FilterOption>,
    pub doujinshi: Vec<FilterOption>,
    pub authors: Vec<FilterOption>,
}

#[derive(Deserialize)]
pub struct ChapterListResponse {
    pub data: ChapterListData,
}

#[derive(Deserialize)]
pub struct ChapterListData {
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub struct ChapterDto {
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
        assert_eq!(data.classifications[0].name, "Hot");
        assert_eq!(data.genres[0].path, "/genre/adult");
        assert!(data.doujinshi.is_empty());
    }

    #[test]
    fn chapter_lists_nest_the_chapters_under_data() {
        let json = r#"{"data":{"chapters":[{"title":"Truyện &#8220;Tống Ngọc","link":"https://lxmanga.org/a.html"}]}}"#;
        let response: ChapterListResponse = serde_json::from_str(json).unwrap();
        assert_eq!(response.data.chapters.len(), 1);
        assert_eq!(response.data.chapters[0].link, "https://lxmanga.org/a.html");
        assert!(response.data.chapters[0].title.contains("&#8220;"));
    }
}
