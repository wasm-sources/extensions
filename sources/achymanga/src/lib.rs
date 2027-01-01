#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;
mod manifest;
mod parse;
mod scramble;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::parse::SelectDef;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://achymanga.online";
const ADULT_LABEL: &str = "+18";
const FILTER_HINT_EN: &str = "Tap 'Reset' to load filters";
const FILTER_HINT_ES: &str = "Pulse 'Restablecer' para cargar los filtros";

pub struct Achymanga {
    info: SourceInfo,
    net: Net,
    now: Clock,
    selects: Mutex<Option<Vec<SelectDef>>>,
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "es" => FILTER_HINT_ES,
        _ => FILTER_HINT_EN,
    }
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "es" => 9_124_545_289_113_350_724,
        _ => 2_311_891_545_723_109_443,
    }
}

impl Achymanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "AchyManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AchyManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            selects: Mutex::new(None),
        }
    }

    fn cached_selects(&self) -> Option<Vec<SelectDef>> {
        self.selects.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_selects(&self) -> Result<Vec<SelectDef>, SourceError> {
        if let Some(defs) = self.cached_selects() {
            return Ok(defs);
        }
        let url = catalogue_url(&self.info.lang, false, Vec::new());
        let (doc, _) = self.get_document(url).await?;
        let defs = parse::select_defs(&doc)?;
        if let Ok(mut guard) = self.selects.lock() {
            *guard = Some(defs.clone());
        }
        Ok(defs)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("response url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn series(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        parse::series_list(&doc, &base, &self.info.lang)
    }
}

fn catalogue_url(lang: &str, adult: bool, pairs: Vec<(String, String)>) -> String {
    let mut query = vec![
        ("idioma".to_owned(), lang.to_owned()),
        (
            "adulto".to_owned(),
            if adult { "1" } else { "0" }.to_owned(),
        ),
    ];
    query.extend(pairs);
    let encoded = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(query)
        .finish();
    format!("{BASE_URL}/catalogo?{encoded}")
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn adult_checked(filters: &[FilterChange]) -> bool {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false)
}

fn search_pairs(
    query: &str,
    defs: &[SelectDef],
    filters: &[FilterChange],
) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let term = query.trim();
    if !term.is_empty() {
        pairs.push(("q".to_owned(), term.to_owned()));
    }
    for (index, def) in defs.iter().enumerate() {
        let position = i32::try_from(index + 1).unwrap_or(i32::MAX);
        let state = select_state(filters, position);
        if let Some((value, _)) = def.options.get(state)
            && !value.is_empty()
        {
            pairs.push((def.param.clone(), value.clone()));
        }
    }
    pairs
}

fn select_filter(def: &SelectDef) -> Filter {
    Filter::Select {
        name: def.label.clone(),
        values: def.options.iter().map(|(_, label)| label.clone()).collect(),
        default: 0,
    }
}

fn split_permutation(raw: &str) -> Result<(String, Option<Vec<usize>>), SourceError> {
    let Some((request, fragment)) = raw.split_once('#') else {
        return Ok((raw.to_owned(), None));
    };
    let permutation = fragment
        .split(',')
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|error| SourceError::Other(format!("permutation {value}: {error}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((request.to_owned(), Some(permutation)))
}

#[async_trait]
impl Source for Achymanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::CheckBox {
            name: ADULT_LABEL.to_owned(),
            default: false,
        }];
        if let Some(defs) = self.cached_selects() {
            filters.extend(defs.iter().map(select_filter));
            return Ok(filters);
        }
        let _preload = self.load_selects().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: filter_hint(&self.info.lang).to_owned(),
        });
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = if self.info.lang == "es" {
            format!("{BASE_URL}/populares?adulto=0")
        } else {
            catalogue_url(&self.info.lang, false, Vec::new())
        };
        self.series(url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let pairs = vec![("orden".to_owned(), "actualizadas".to_owned())];
        self.series(catalogue_url(&self.info.lang, false, pairs))
            .await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let defs = self.load_selects().await?;
        let pairs = search_pairs(query, &defs, filters);
        let url = catalogue_url(&self.info.lang, adult_checked(filters), pairs);
        self.series(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, base) = self.get_document(url).await?;
        let chapters = parse::chapters(&doc, &base, (self.now)())?;
        let mut details = parse::details(&doc, &base)?;
        details.url = manga.url;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        parse::page_list(&doc)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let (request_url, permutation) = split_permutation(&raw)?;
        let response = self.net.send(Request::get(request_url)).await?.success()?;
        let fetched = match permutation {
            Some(permutation) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: scramble::descramble_jpeg(&response.body, &permutation)?,
            },
            None => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(json: serde_json::Value) -> Vec<FilterChange> {
        serde_json::from_value(json).unwrap_or_default()
    }

    fn def(param: &str, options: &[(&str, &str)]) -> SelectDef {
        SelectDef {
            param: param.to_owned(),
            label: param.to_owned(),
            options: options
                .iter()
                .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn default_search_keeps_the_site_parameter_order() {
        let defs = [
            def("genero", &[("", "Genre: all"), ("accion", "Action")]),
            def("orden", &[("titulo", "Title")]),
        ];
        let url = catalogue_url("en", false, search_pairs("  love ", &defs, &[]));
        assert_eq!(
            url,
            "https://achymanga.online/catalogo?idioma=en&adulto=0&q=love&orden=titulo"
        );
    }

    #[test]
    fn selected_genre_is_added_before_the_order() {
        let defs = [
            def("genero", &[("", "Genre: all"), ("accion", "Action")]),
            def("orden", &[("titulo", "Title")]),
        ];
        let filters = changes(serde_json::json!([{ "position": 1, "selectState": 1 }]));
        let url = catalogue_url(
            "en",
            adult_checked(&filters),
            search_pairs("", &defs, &filters),
        );
        assert_eq!(
            url,
            "https://achymanga.online/catalogo?idioma=en&adulto=0&genero=accion&orden=titulo"
        );
    }

    #[test]
    fn adult_checkbox_switches_the_catalogue() {
        let filters = changes(serde_json::json!([{ "position": 0, "checkBoxState": true }]));
        assert_eq!(
            catalogue_url("es", adult_checked(&filters), Vec::new()),
            "https://achymanga.online/catalogo?idioma=es&adulto=1"
        );
    }

    #[test]
    fn permutation_fragment_is_split_off_the_request() {
        let split = split_permutation("https://cdn.example/a.webp?s=1#3,1,2,0");
        assert!(matches!(
            split,
            Ok((ref request, Some(ref permutation)))
                if request == "https://cdn.example/a.webp?s=1" && *permutation == vec![3, 1, 2, 0]
        ));
    }
}
