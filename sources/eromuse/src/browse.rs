use std::collections::VecDeque;

use ext_common::api::{FilterChange, MangasPage, Page, SChapter, SManga, SourceError};
use url::Url;

use crate::EroMuse;
use crate::doc::Doc;
use crate::html::strip_domain;
use crate::parse::album_type;
use crate::sites::{AlbumKind, Quirk};

fn push_albums(doc: &Doc, pager: &mut Pager, kind: AlbumKind) {
    for (url, _) in doc.albums.iter().rev() {
        pager.push(url.clone(), kind);
    }
}

pub(crate) enum Browse<'a> {
    Popular,
    Latest,
    Search {
        query: &'a str,
        filters: &'a [FilterChange],
    },
}

struct StackItem {
    url: String,
    page_type: AlbumKind,
}

#[derive(Default)]
struct Pager {
    stack: VecDeque<StackItem>,
    current: Option<AlbumKind>,
    sorting: String,
}

impl Pager {
    fn push(&mut self, url: String, page_type: AlbumKind) {
        self.stack.push_back(StackItem { url, page_type });
    }

    fn current_type(&self) -> Option<AlbumKind> {
        self.current
    }

    fn pop_url(&mut self) -> Result<String, SourceError> {
        let item = self
            .stack
            .pop_back()
            .ok_or_else(|| SourceError::Other("the page stack is empty".to_owned()))?;
        let sorted = item.page_type == AlbumKind::Author
            && !self.sorting.is_empty()
            && !item.url.contains("sort");
        let url = if sorted {
            with_query(&item.url, "sort", &self.sorting)?
        } else {
            item.url.clone()
        };
        self.current = Some(item.page_type);
        Ok(url)
    }

    fn add_next_page(&mut self, page_url: Option<String>) {
        if let Some(url) = page_url
            && let Some(page_type) = self.current
        {
            self.push(url, page_type);
        }
    }
}

fn with_query(url: &str, key: &str, value: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(url)
        .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
    url.query_pairs_mut().append_pair(key, value);
    Ok(url.into())
}

impl EroMuse {
    pub(crate) async fn browse(
        &self,
        kind: Browse<'_>,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let mut pager = Pager::default();
        let mut result = MangasPage::default();
        for step in 0..page.max(1) {
            result = self.advance(&kind, step == 0, &mut pager).await?;
        }
        Ok(result)
    }

    async fn advance(
        &self,
        kind: &Browse<'_>,
        first: bool,
        pager: &mut Pager,
    ) -> Result<MangasPage, SourceError> {
        if first {
            self.seed(kind, pager)?;
        }
        let url = pager.pop_url()?;
        let doc = self.load(&url).await?;
        self.parse_manga(doc, pager).await
    }

    fn seed(&self, kind: &Browse<'_>, pager: &mut Pager) -> Result<(), SourceError> {
        pager.stack.clear();
        match kind {
            Browse::Popular => {
                pager.sorting.clone_from(&self.config.popular_sort);
                pager.push(
                    self.site_url(&self.config.popular_url)?,
                    AlbumKind::VariousAuthors,
                );
            }
            Browse::Latest => {
                pager.sorting.clone_from(&self.config.latest_sort);
                pager.push(
                    self.site_url(&self.config.latest_url)?,
                    AlbumKind::VariousAuthors,
                );
            }
            Browse::Search { query, filters } => self.seed_search(query, filters, pager)?,
        }
        Ok(())
    }

    fn seed_search(
        &self,
        query: &str,
        filters: &[FilterChange],
        pager: &mut Pager,
    ) -> Result<(), SourceError> {
        let erofus = self.config.quirks.contains(&Quirk::ErofusSearch);
        pager.sorting = self.sort_value(filters);
        let sorting = pager.sorting.clone();
        if !query.trim().is_empty() {
            let mut url = if erofus {
                self.base()?
            } else {
                self.base()?
                    .join("search")
                    .map_err(|error| SourceError::Other(error.to_string()))?
            };
            {
                let mut pairs = url.query_pairs_mut();
                if erofus {
                    pairs.append_pair("search", query);
                } else {
                    pairs.append_pair("q", query);
                }
                if !sorting.is_empty() {
                    pairs.append_pair("sort", &sorting);
                }
                pairs.append_pair("page", "1");
            }
            pager.push(url.into(), AlbumKind::SearchResultsOrBase);
            return Ok(());
        }
        let album = self.album_selection(filters);
        let mut url = if erofus {
            Url::parse(&format!("{}{}", self.config.base_url, album.path))
        } else {
            Url::parse(&format!("{}/porn/{}", self.config.base_url, album.path))
        }
        .map_err(|error| SourceError::Other(format!("invalid album url: {error}")))?;
        let add_sort = erofus || !sorting.is_empty();
        let add_page = erofus || album.kind != AlbumKind::Author;
        if add_sort || add_page {
            let mut pairs = url.query_pairs_mut();
            if add_sort {
                pairs.append_pair("sort", &sorting);
            }
            if add_page {
                pairs.append_pair("page", "1");
            }
        }
        pager.push(url.into(), album.kind);
        Ok(())
    }

    fn sort_value(&self, filters: &[FilterChange]) -> String {
        let state = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        self.config
            .sorts
            .get(state)
            .map_or_else(String::new, |sort| sort.value.clone())
    }

    fn album_selection(&self, filters: &[FilterChange]) -> crate::sites::Album {
        let state = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        self.config
            .albums
            .get(state)
            .cloned()
            .unwrap_or_else(|| crate::sites::Album {
                name: String::new(),
                path: String::new(),
                kind: AlbumKind::SearchResultsOrBase,
            })
    }

    async fn parse_manga(&self, doc: Doc, pager: &mut Pager) -> Result<MangasPage, SourceError> {
        let page_type = pager
            .current_type()
            .ok_or_else(|| SourceError::Other("no current page type".to_owned()))?;
        if matches!(
            page_type,
            AlbumKind::VariousAuthors | AlbumKind::SearchResultsOrBase
        ) {
            pager.add_next_page(doc.next.clone());
        }
        let mangas = match page_type {
            AlbumKind::VariousAuthors => {
                push_albums(&doc, pager, AlbumKind::Author);
                self.internal_parse(&doc, pager).await?
            }
            AlbumKind::Author => self.internal_parse(&doc, pager).await?,
            AlbumKind::SearchResultsOrBase => self.parse_search(&doc, pager).await?,
        };
        Ok(MangasPage {
            mangas,
            has_next_page: !pager.stack.is_empty(),
        })
    }

    async fn internal_parse(
        &self,
        doc: &Doc,
        pager: &mut Pager,
    ) -> Result<Vec<SManga>, SourceError> {
        if pager.current_type() == Some(AlbumKind::VariousAuthors) {
            push_albums(doc, pager, AlbumKind::Author);
            let url = pager.pop_url()?;
            let author = self.load(&url).await?;
            pager.add_next_page(author.next.clone());
            Ok(author.mangas())
        } else {
            pager.add_next_page(doc.next.clone());
            Ok(doc.mangas())
        }
    }

    async fn parse_search(&self, doc: &Doc, pager: &mut Pager) -> Result<Vec<SManga>, SourceError> {
        let prefix = format!(
            "{}/{}/",
            self.config.base_url, self.config.top_level_path_segment
        );
        let mut mangas = Vec::new();
        for (url, manga) in &doc.albums {
            let depth = url.strip_prefix(&prefix).unwrap_or(url).split('/').count();
            match album_type(&self.config, url) {
                AlbumKind::VariousAuthors => match depth {
                    1 => {
                        self.expand(url, AlbumKind::VariousAuthors, &mut mangas, pager)
                            .await?;
                    }
                    2 => {
                        self.expand(url, AlbumKind::Author, &mut mangas, pager)
                            .await?;
                    }
                    _ => mangas.push(manga.clone()),
                },
                AlbumKind::Author => {
                    if depth == 1 {
                        self.expand(url, AlbumKind::Author, &mut mangas, pager)
                            .await?;
                    } else {
                        mangas.push(manga.clone());
                    }
                }
                AlbumKind::SearchResultsOrBase => {}
            }
        }
        Ok(mangas)
    }

    async fn expand(
        &self,
        url: &str,
        kind: AlbumKind,
        mangas: &mut Vec<SManga>,
        pager: &mut Pager,
    ) -> Result<(), SourceError> {
        pager.push(url.to_owned(), kind);
        if mangas.is_empty() {
            let inner = pager.pop_url()?;
            let inner_doc = self.load(&inner).await?;
            mangas.extend(self.internal_parse(&inner_doc, pager).await?);
        }
        Ok(())
    }

    pub(crate) async fn chapters_from(&self, first: Doc) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut current = Some(first);
        let mut first_page = true;
        while let Some(doc) = current {
            for (name, url) in &doc.linked {
                chapters.insert(
                    0,
                    SChapter {
                        name: name.clone(),
                        url: url.clone(),
                        ..SChapter::default()
                    },
                );
            }
            if first_page {
                if doc.has_thumbnails {
                    chapters.push(SChapter {
                        name: "Chapter".to_owned(),
                        url: strip_domain(&doc.location),
                        ..SChapter::default()
                    });
                }
                first_page = false;
            }
            current = match doc.next.clone() {
                Some(url) => Some(self.load(&url).await?),
                None => None,
            };
        }
        Ok(chapters)
    }

    pub(crate) async fn page_list_from(
        &self,
        chapter: &SChapter,
    ) -> Result<Vec<Page>, SourceError> {
        self.collect_pages(self.chapter_url(chapter)).await
    }

    async fn collect_pages(&self, first_url: String) -> Result<Vec<Page>, SourceError> {
        let mut pages = Vec::new();
        let mut nested = VecDeque::new();
        let mut chain = Vec::new();
        let mut url = Some(first_url);
        while let Some(page_url) = url {
            let doc = self.load(&page_url).await?;
            for (_, linked_url) in &doc.linked {
                nested.push_back(linked_url.clone());
            }
            let last = pages.len();
            for (offset, image) in doc.thumbnails.iter().enumerate() {
                pages.push(Page {
                    index: i32::try_from(last + offset).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image.clone()),
                    music_key: None,
                });
            }
            chain.push(doc.next.is_some());
            url = doc.next;
        }
        while let Some(inner) = nested.pop_front() {
            pages.extend(Box::pin(self.collect_pages(inner)).await?);
        }
        for had_next in chain.iter().rev() {
            if *had_next {
                let snapshot = pages.clone();
                pages.extend(snapshot);
            }
        }
        Ok(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;
    use ext_common::Net;
    use std::sync::Arc;

    fn source(stem: &str) -> EroMuse {
        EroMuse::new(
            site(stem).unwrap(),
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        )
    }

    #[test]
    fn search_seeds_the_site_routes() -> Result<(), SourceError> {
        let eightmuses = source("eightmuses");
        let mut pager = Pager::default();
        eightmuses.seed(
            &Browse::Search {
                query: "love",
                filters: &[],
            },
            &mut pager,
        )?;
        assert_eq!(
            pager.pop_url()?,
            "https://comics.8muses.com/search?q=love&page=1"
        );

        let erofus = source("erofus");
        let mut pager = Pager::default();
        erofus.seed(
            &Browse::Search {
                query: "love",
                filters: &[],
            },
            &mut pager,
        )?;
        assert_eq!(
            pager.pop_url()?,
            "https://www.erofus.com/?search=love&sort=viewed&page=1"
        );
        Ok(())
    }

    #[test]
    fn album_selection_seeds_the_album_routes() -> Result<(), SourceError> {
        let eightmuses = source("eightmuses");
        let filters = [FilterChange {
            position: 2,
            select_state: Some(8),
            ..FilterChange::default()
        }];
        let mut pager = Pager::default();
        eightmuses.seed(
            &Browse::Search {
                query: "",
                filters: &filters,
            },
            &mut pager,
        )?;
        assert_eq!(
            pager.pop_url()?,
            "https://comics.8muses.com/porn/album/ZZZ-Comics"
        );

        let erofus = source("erofus");
        let mut pager = Pager::default();
        erofus.seed(
            &Browse::Search {
                query: "",
                filters: &filters,
            },
            &mut pager,
        )?;
        assert_eq!(
            pager.pop_url()?,
            "https://www.erofus.com/comics/palcomix-comics?sort=viewed&page=1"
        );
        Ok(())
    }
}
