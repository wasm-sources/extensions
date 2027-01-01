use ext_common::api::Page;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ReaderData {
    images: Vec<String>,
}

impl ReaderData {
    pub(crate) fn to_page_list(&self) -> Vec<Page> {
        self.images
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
                music_key: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_data_becomes_indexed_pages() {
        let data: ReaderData =
            serde_json::from_str(r#"{"images":["https://a/1.jpg","https://a/2.jpg"]}"#).unwrap();
        let pages = data.to_page_list();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages.get(1).unwrap().index, 1);
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://a/2.jpg")
        );
    }
}
