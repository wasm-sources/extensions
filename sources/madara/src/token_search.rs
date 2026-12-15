use ext_common::api::{MangasPage, SourceError};
use unicode_normalization::UnicodeNormalization;

use crate::{Madara, error, parse};

impl Madara {
    pub(crate) async fn token_search(
        &self,
        page: i32,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let slug = search_slug(query);
        if slug.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let token = self.search_token(page).await?;
        let mut path = format!("search/{token}/{slug}/");
        if page > 1 {
            path = format!("{path}page/{page}/");
        }
        let doc = self.get_doc(self.resolve(&path)?.to_string()).await?;
        Ok(MangasPage {
            mangas: parse::archive(&doc, &self.site),
            has_next_page: doc.first(&self.site.next_page_selector).is_some(),
        })
    }

    async fn search_token(&self, page: i32) -> Result<String, SourceError> {
        if page > 1
            && let Some(token) = self.cached_search_token()
        {
            return Ok(token);
        }
        let home = self.get_doc(self.base()?.to_string()).await?;
        let token = home
            .first("input[name=mbk_token]")
            .and_then(|input| input.attr("value"))
            .ok_or_else(|| error("Missing search token on the home page"))?
            .to_owned();
        if let Ok(mut cached) = self.search_token.lock() {
            *cached = Some(token.clone());
        }
        Ok(token)
    }

    fn cached_search_token(&self) -> Option<String> {
        self.search_token
            .lock()
            .ok()
            .and_then(|cached| cached.clone())
    }
}

fn search_slug(query: &str) -> String {
    let stripped: String = query
        .trim()
        .to_lowercase()
        .nfd()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .collect();
    let mut slug = String::new();
    for c in stripped.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}
