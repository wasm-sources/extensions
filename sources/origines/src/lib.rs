mod date;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{
    is_known_path, parse_catalogue, parse_chapters, parse_details, parse_pages, to_chapter_slug,
    to_manga_slug,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const STATUSES: &[(&str, &str)] = &[
    ("Tous", "tous"),
    ("En cours", "en-cours"),
    ("Terminé", "termine"),
];

const RATINGS: &[(&str, &str)] = &[
    ("Toutes", "0"),
    ("1 étoile et plus", "1"),
    ("2 étoiles et plus", "2"),
    ("3 étoiles et plus", "3"),
    ("4 étoiles et plus", "4"),
    ("5 étoiles", "5"),
];

const SORTS: &[(&str, &str)] = &[
    ("Récents", "recents"),
    ("Populaire", "populaire"),
    ("Mieux notés", "notes"),
    ("A → Z", "az"),
];

#[derive(Deserialize)]
struct CatalogueResponse {
    data: CatalogueData,
}

#[derive(Deserialize)]
struct CatalogueData {
    #[serde(default)]
    html: String,
    #[serde(default)]
    more: bool,
}

struct CatalogueQuery<'a> {
    page: i32,
    query: &'a str,
    genres: String,
    status: &'a str,
    rating: &'a str,
    origin: String,
    sort: &'a str,
    chapter_min: String,
    chapter_max: String,
}

impl<'a> CatalogueQuery<'a> {
    fn new(page: i32, sort: &'a str) -> Self {
        Self {
            page,
            query: "",
            genres: String::new(),
            status: "tous",
            rating: "0",
            origin: String::new(),
            sort,
            chapter_min: "0".to_owned(),
            chapter_max: "0".to_owned(),
        }
    }
}

pub struct Origines {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Origines {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_slug(&self, raw: &str) -> String {
        to_manga_slug(
            raw,
            &self.config.manga_path,
            &self.config.legacy_manga_paths,
        )
    }

    fn chapter_slug(&self, raw: &str) -> String {
        to_chapter_slug(
            raw,
            &self.config.manga_path,
            &self.config.legacy_manga_paths,
        )
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!(
            "{}/{}/{}/",
            self.config.base_url,
            self.config.manga_path,
            self.manga_slug(&manga.url)
        )
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!(
            "{}/{}/{}/",
            self.config.base_url,
            self.config.manga_path,
            self.chapter_slug(&chapter.url)
        )
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_catalogue(&self, params: &CatalogueQuery<'_>) -> Result<MangasPage, SourceError> {
        let page = params.page.to_string();
        let pairs = [
            ("action", "madara_child_catalogue"),
            ("s", params.query),
            ("genres", params.genres.as_str()),
            ("statut", params.status),
            ("note", params.rating),
            ("origine", params.origin.as_str()),
            ("tri", params.sort),
            ("chmin", params.chapter_min.as_str()),
            ("chmax", params.chapter_max.as_str()),
            ("page", page.as_str()),
            ("auteur", ""),
            ("artiste", ""),
            ("annee", ""),
        ];
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let url = format!("{}/wp-admin/admin-ajax.php", self.config.base_url);
        let request = Request::post(url, body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let payload: CatalogueResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid catalogue json: {error}")))?;
        let base = self.base()?;
        let mangas = parse_catalogue(
            &payload.data.html,
            &base,
            &self.config.manga_path,
            &self.config.legacy_manga_paths,
        )?;
        Ok(MangasPage {
            mangas,
            has_next_page: payload.data.more,
        })
    }

    async fn get_chapter_list(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = format!(
            "{}/{}/{slug}/ajax/chapters/",
            self.config.base_url, self.config.manga_path
        );
        let request = Request::post(url, Vec::new())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        parse_chapters(
            &doc,
            &self.config.manga_path,
            &self.config.legacy_manga_paths,
            (self.now)(),
        )
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let first = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default();
        if !is_known_path(
            first,
            &self.config.manga_path,
            &self.config.legacy_manga_paths,
        ) {
            return Ok(None);
        }
        let manga = SManga {
            url: self.manga_slug(url.path()),
            ..SManga::default()
        };
        Ok(Some(
            self.manga_update(manga, Vec::new(), true, false)
                .await?
                .manga,
        ))
    }

    fn build_filters(&self) -> Vec<Filter> {
        let mut filters = Vec::new();
        if !self.config.origins.is_empty() {
            filters.push(checkbox_group("Origine", &self.config.origins));
        }
        filters.push(checkbox_group("Genres", &self.config.genres));
        filters.push(select_filter("Statut", STATUSES));
        filters.push(select_filter("Note minimum", RATINGS));
        filters.push(select_filter("Trier par", SORTS));
        filters.push(Filter::Text {
            name: "Chapitres (min)".to_owned(),
            default: String::new(),
        });
        filters.push(Filter::Text {
            name: "Chapitres (max)".to_owned(),
            default: String::new(),
        });
        filters
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn checkbox_group(name: &str, options: &[(String, String)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: label.clone(),
                default: false,
            })
            .collect(),
    }
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn last_change(filters: &[FilterChange], position: usize) -> Option<&FilterChange> {
    filters
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position) == Ok(position))
}

fn select_value<'a>(
    filters: &[FilterChange],
    position: usize,
    options: &'a [(&str, &str)],
) -> &'a str {
    let index = last_change(filters, position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    options
        .get(index)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

fn checked_slugs(
    filters: &[FilterChange],
    position: usize,
    options: &[(String, String)],
) -> String {
    options
        .iter()
        .enumerate()
        .filter(|(idx, _)| {
            filters
                .iter()
                .rev()
                .filter(|item| usize::try_from(item.position) == Ok(position))
                .filter_map(|item| item.group_change.as_deref())
                .find(|item| usize::try_from(item.position) == Ok(*idx))
                .and_then(|item| item.check_box_state)
                == Some(true)
        })
        .map(|(_, (_, slug))| slug.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn count_value(filters: &[FilterChange], position: usize) -> String {
    last_change(filters, position)
        .and_then(|change| change.text_state.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or("0")
        .to_owned()
}

#[async_trait]
impl Source for Origines {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_catalogue(&CatalogueQuery::new(page, "populaire"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_catalogue(&CatalogueQuery::new(page, "recents"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let has_origins = !self.config.origins.is_empty();
        let offset = usize::from(has_origins);
        let origin = if has_origins {
            checked_slugs(filters, 0, &self.config.origins)
        } else {
            String::new()
        };
        let params = CatalogueQuery {
            page,
            query,
            genres: checked_slugs(filters, offset, &self.config.genres),
            status: select_value(filters, offset + 1, STATUSES),
            rating: select_value(filters, offset + 2, RATINGS),
            origin,
            sort: select_value(filters, offset + 3, SORTS),
            chapter_min: count_value(filters, offset + 4),
            chapter_max: count_value(filters, offset + 5),
        };
        self.get_catalogue(&params).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters())
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = self.manga_slug(&manga.url);
        if fetch_details {
            let url = format!(
                "{}/{}/{slug}/",
                self.config.base_url, self.config.manga_path
            );
            let (doc, base) = self.get_doc(url).await?;
            parse_details(&doc, &base, &mut manga)?;
        }
        let chapter_list = if fetch_chapters {
            self.get_chapter_list(&slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}?style=list", self.chapter_url(chapter));
        let (doc, base) = self.get_doc(url).await?;
        parse_pages(&doc, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_and_chapter_urls_use_site_manga_path_and_strip_legacy() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Origines::new(sites::site("mangasoriginesfr").unwrap(), net, clock);
        let manga = SManga {
            url: "/catalogues/solo-leveling/".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "https://mangas-origines.fr/catalogues/solo-leveling/chapitre-1/".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://mangas-origines.fr/oeuvre/solo-leveling/"
        );
        assert_eq!(
            source.chapter_url(&chapter),
            "https://mangas-origines.fr/oeuvre/solo-leveling/chapitre-1/"
        );
    }

    #[test]
    fn count_value_accepts_digits_only() {
        let changes = vec![
            FilterChange {
                position: 5,
                text_state: Some(" 42 ".to_owned()),
                ..FilterChange::default()
            },
            FilterChange {
                position: 6,
                text_state: Some("12a".to_owned()),
                ..FilterChange::default()
            },
        ];
        assert_eq!(count_value(&changes, 5), "42");
        assert_eq!(count_value(&changes, 6), "0");
    }
}
