use ext_common::api::{SManga, SourceError};
use scraper::Html;
use url::Url;

use crate::EroMuse;
use crate::html::{abs_url, jsoup_text, select_jsoup, strip_domain};
use crate::parse::{img_attr, manga_from_element, next_page_url};

pub(crate) struct Doc {
    pub location: String,
    pub albums: Vec<(String, SManga)>,
    pub linked: Vec<(String, String)>,
    pub thumbnails: Vec<String>,
    pub has_thumbnails: bool,
    pub next: Option<String>,
}

impl Doc {
    pub(crate) fn mangas(&self) -> Vec<SManga> {
        self.albums.iter().map(|(_, manga)| manga.clone()).collect()
    }
}

impl EroMuse {
    pub(crate) async fn load(&self, url: &str) -> Result<Doc, SourceError> {
        let (doc, base, location) = self.get_doc(url).await?;
        self.extract(&doc, &base, location)
    }

    pub(crate) fn extract(
        &self,
        html: &Html,
        base: &Url,
        location: String,
    ) -> Result<Doc, SourceError> {
        let root = html.root_element();
        let mut albums = Vec::new();
        for el in select_jsoup(root, &self.config.album_selector)? {
            albums.push((abs_url(base, el, "href"), manga_from_element(el, base)?));
        }
        let mut linked = Vec::new();
        for el in select_jsoup(root, &self.config.linked_chapter_selector)? {
            linked.push((jsoup_text(el), strip_domain(&abs_url(base, el, "href"))));
        }
        let mut thumbnails = Vec::new();
        for el in select_jsoup(root, &self.config.page_thumbnail_selector)? {
            thumbnails.push(img_attr(base, el).replace(
                &self.config.page_thumbnail_path_segment,
                &self.config.page_full_size_path_segment,
            ));
        }
        let has_thumbnails = !thumbnails.is_empty();
        let next = next_page_url(root, &location)?;
        Ok(Doc {
            location,
            albums,
            linked,
            thumbnails,
            has_thumbnails,
            next,
        })
    }
}
