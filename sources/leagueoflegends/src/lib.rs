#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const UNIVERSE_URL: &str = "https://universe.leagueoflegends.com";
const MEEPS_URL: &str = "https://universe-meeps.leagueoflegends.com/v1";
const COMICS_URL: &str = "https://universe-comics.leagueoflegends.com/comics";
const SOURCE_NAME: &str = "League of Legends";

const SOURCES: &[(&str, &str, i64)] = &[
    ("cs", "cs_cz", 241_129_525_014_815_798),
    ("de", "de_de", 380_479_987_909_263_478),
    ("el", "el_gr", 3_431_750_855_616_467_337),
    ("en", "en_us", 5_421_383_187_922_044_761),
    ("es", "es_es", 2_505_034_801_993_260_082),
    ("es-419", "es_mx", 3_236_903_197_935_016_602),
    ("fr", "fr_fr", 8_921_189_687_191_630_727),
    ("hu", "hu_hu", 8_553_752_347_472_368_081),
    ("it", "it_it", 2_993_141_237_027_207_546),
    ("ja", "ja_jp", 1_617_144_019_668_124_895),
    ("ko", "ko_kr", 1_822_275_077_186_160_208),
    ("pl", "pl_pl", 4_102_855_915_741_272_173),
    ("pt-BR", "pt_br", 7_646_731_134_152_168_219),
    ("ro", "ro_ro", 8_175_862_906_648_984_382),
    ("ru", "ru_ru", 6_359_895_141_227_528_344),
    ("tr", "tr_tr", 4_983_763_186_502_997_670),
];

pub struct LOLUniverse {
    info: SourceInfo,
    net: Net,
    locale: &'static str,
}

#[derive(Deserialize)]
struct Hub {
    sections: Sections,
}

#[derive(Deserialize)]
struct Sections {
    series: Data,
    #[serde(rename = "one-shots")]
    one_shots: Data,
}

#[derive(Deserialize)]
struct Data {
    data: Vec<Comic>,
}

#[derive(Deserialize)]
struct Comic {
    title: Option<String>,
    subtitle: Option<String>,
    index: Option<f32>,
    url: Option<String>,
    description: Option<String>,
    background: Option<Image>,
    #[serde(rename = "featured-champions")]
    champions: Option<Vec<Champion>>,
}

#[derive(Deserialize)]
struct Image {
    uri: String,
}

#[derive(Deserialize)]
struct Champion {
    name: String,
}

#[derive(Deserialize)]
struct Issues {
    issues: Vec<Comic>,
}

#[derive(Deserialize)]
struct Pages {
    #[serde(rename = "staging-date")]
    date: String,
    #[serde(rename = "desktop-pages")]
    pages: Vec<Vec<Image>>,
}

fn source_info(lang: &str) -> (SourceInfo, &'static str) {
    let (locale, id) = SOURCES
        .iter()
        .find(|(code, _, _)| *code == lang)
        .map_or(("en_us", 0), |(_, locale, id)| (*locale, *id));
    let base_url = format!("{UNIVERSE_URL}/{locale}/comic/");
    let info = SourceInfo {
        id,
        name: SOURCE_NAME.to_owned(),
        lang: lang.to_owned(),
        supports_latest: false,
        is_configurable: false,
        display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
        base_url: Some(base_url.clone()),
        home_url: Some(base_url),
    };
    (info, locale)
}

impl LOLUniverse {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (info, locale) = source_info(lang);
        Self { info, net, locale }
    }

    fn request(url: String) -> Request {
        Request::get(url)
            .header("Origin", UNIVERSE_URL)
            .header("Referer", format!("{UNIVERSE_URL}/"))
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Self::request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn hub(&self) -> Result<MangasPage, SourceError> {
        let hub: Hub = self
            .get(format!("{MEEPS_URL}/{}/comics/index.json", self.locale))
            .await?;
        let mangas = hub
            .sections
            .series
            .data
            .iter()
            .chain(hub.sections.one_shots.data.iter())
            .filter_map(|comic| comic.to_manga().transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn pages(&self, path: &str) -> Result<Pages, SourceError> {
        self.get(format!("{COMICS_URL}/{}/{path}/index.json", self.locale))
            .await
    }

    async fn fetch_date(&self, path: &str) -> Result<i64, SourceError> {
        let pages = self.pages(path).await?;
        Ok(parse_instant(&pages.date))
    }

    async fn issues(&self, path: &str) -> Result<Vec<Comic>, SourceError> {
        let issues: Issues = self
            .get(format!(
                "{MEEPS_URL}/{}/comics/{path}/index.json",
                self.locale
            ))
            .await?;
        Ok(issues.issues)
    }
}

fn parse_instant(date: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(date).map_or(0, |datetime| datetime.timestamp_millis())
}

impl Comic {
    fn path(&self) -> Result<String, SourceError> {
        self.url
            .as_deref()
            .map(|url| {
                url.split_once("/comic/")
                    .map_or(url, |(_, path)| path)
                    .to_owned()
            })
            .ok_or_else(|| SourceError::Other("Empty URL".to_owned()))
    }

    fn to_manga(&self) -> Result<Option<SManga>, SourceError> {
        let Some(title) = &self.title else {
            return Ok(None);
        };
        let description = self
            .description
            .as_deref()
            .map(clean)
            .ok_or_else(|| SourceError::Other("missing description".to_owned()))?;
        let thumbnail_url = Some(
            self.background
                .as_ref()
                .map_or_else(|| "null".to_owned(), |image| image.uri.clone()),
        );
        let genre = self.subtitle.clone().or_else(|| {
            self.champions.as_ref().map(|champions| {
                champions
                    .iter()
                    .map(|champion| champion.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
        });
        Ok(Some(SManga {
            url: self.path()?,
            title: Some(title.clone()),
            description: Some(description),
            thumbnail_url,
            genre,
            ..SManga::default()
        }))
    }
}

fn clean(description: &str) -> String {
    description
        .replace("</p> ", "</p>")
        .replace("</p>", "\n")
        .replace("<p>", "")
}

fn chapter(number: f32) -> SChapter {
    SChapter {
        chapter_number: number,
        ..SChapter::default()
    }
}

#[async_trait]
impl Source for LOLUniverse {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.hub().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut page = self.hub().await?;
        page.mangas.retain(|manga| {
            manga
                .title
                .as_ref()
                .is_some_and(|title| title.to_lowercase().contains(&query.to_lowercase()))
                || manga
                    .genre
                    .as_ref()
                    .is_some_and(|genre| genre.to_lowercase().contains(&query.to_lowercase()))
        });
        Ok(page)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        if !manga.url.contains('/') {
            let issues = self.issues(&manga.url).await?;
            let mut updated = Vec::with_capacity(issues.len());
            for issue in issues.iter().rev() {
                let name = issue
                    .title
                    .clone()
                    .ok_or_else(|| SourceError::Other("missing issue title".to_owned()))?;
                let url = issue.path()?;
                let date_upload = self.fetch_date(&url).await?;
                updated.push(SChapter {
                    url,
                    name,
                    date_upload,
                    ..chapter(issue.index.unwrap_or(-1.0))
                });
            }
            return Ok(MangaUpdate {
                manga,
                chapters: updated,
                related: None,
            });
        }
        let date_upload = self.fetch_date(&manga.url).await?;
        let one_shot = SChapter {
            url: manga.url.clone(),
            name: "One Shot".to_owned(),
            date_upload,
            ..chapter(0.0)
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![one_shot],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.info.base_url.as_deref().unwrap_or_default();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let pages = self.pages(&chapter.url).await?;
        Ok(pages
            .pages
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.uri.clone()),
                music_key: None,
            })
            .collect())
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
        let fetched = self
            .net
            .send(Self::request(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comic_paths_are_relative_to_the_comic_segment() {
        let comic = Comic {
            title: Some("t".to_owned()),
            subtitle: None,
            index: None,
            url: Some("/en_us/comic/star-guardian".to_owned()),
            description: None,
            background: None,
            champions: None,
        };
        assert_eq!(comic.path().unwrap(), "star-guardian");
    }

    #[test]
    fn descriptions_render_paragraphs_as_newlines() {
        assert_eq!(clean("<p>a</p> <p>b</p>"), "a\nb\n");
        assert_eq!(clean("<p>a</p>b"), "a\nb");
    }

    #[test]
    fn instants_parse_with_their_offset() {
        assert_eq!(parse_instant("2022-08-04T00:00:00.000Z"), 1_659_571_200_000);
        assert_eq!(parse_instant("nope"), 0);
    }

    #[test]
    fn every_language_has_a_locale_and_an_id() {
        for (lang, locale, id) in SOURCES {
            let (info, found_locale) = source_info(lang);
            assert_eq!(found_locale, *locale);
            assert_eq!(info.lang, *lang);
            assert_eq!(info.id, *id);
            assert_eq!(
                info.base_url.as_deref(),
                Some(format!("https://universe.leagueoflegends.com/{locale}/comic/").as_str())
            );
        }
    }
}
