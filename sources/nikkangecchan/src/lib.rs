#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://nikkangecchan.jp";
const SOURCE_ID: i64 = 5_200_293_225_675_847_390;
const SCANLATOR: &str = "Akita Publishing";

pub struct Nikkangecchan {
    info: SourceInfo,
    net: Net,
}

impl Nikkangecchan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Nikkangecchan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Nikkangecchan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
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

#[async_trait]
impl Source for Nikkangecchan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        parse_popular(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let popular = self.popular(page).await?;
        let needle = query.to_lowercase();
        let mangas = popular
            .mangas
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        Ok(vec![Page {
            index: 0,
            url: chapter.url.clone(),
            image_url: Some(format!("{BASE_URL}{}/image", chapter.url)),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let referer = format!(
            "{BASE_URL}{}",
            page.url.rsplit_once('/').map_or("", |(head, _)| head)
        );
        let fetched = self
            .net
            .send(Request::get(url).header("Referer", referer))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let figures = selector(".contentInner > figure")?;
    let image_box = selector(".imgBox")?;
    let detail_box = selector(".detailBox")?;
    let heading = selector("h3")?;
    let link = selector("a")?;
    let thumbnail = selector("a > img")?;
    let mangas: Vec<SManga> = doc
        .select(&figures)
        .filter_map(|figure| {
            let image = figure.select(&image_box).next()?;
            let detail = figure.select(&detail_box).last()?;
            let title = detail.select(&heading).next().map(jsoup_text)?;
            let href = image
                .select(&link)
                .next()
                .and_then(|a| abs_url(base, a, "href"))?;
            Some(SManga {
                url: strip_domain(&href),
                title: non_empty(title),
                thumbnail_url: image
                    .select(&thumbnail)
                    .next()
                    .and_then(|img| abs_url(base, img, "src"))
                    .and_then(non_empty),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let detail = selector("#comicDetail .detailBox")?;
    let heading = selector("h3")?;
    let author = selector(".author")?;
    let description = selector(".description")?;
    let detail = doc
        .select(&detail)
        .next()
        .ok_or_else(|| SourceError::Other("Detail box not found".to_owned()))?;
    let title = detail.select(&heading).next().map(jsoup_text);
    let author = detail.select(&author).next().map(jsoup_text);
    Ok(SManga {
        url: String::new(),
        title: title.and_then(non_empty),
        thumbnail_url: None,
        artist: author.clone().and_then(non_empty),
        author: author.and_then(non_empty),
        description: doc
            .select(&description)
            .next()
            .map(jsoup_text)
            .and_then(non_empty),
        genre: None,
        status: 1,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let boxes = selector(".episodeBox")?;
    let page = selector(".episode-page")?;
    let title = selector("h4.episodeTitle")?;
    let mut chapters: Vec<SChapter> = doc
        .select(&boxes)
        .filter_map(|element| {
            let episode_page = element.select(&page).next()?;
            let title = element.select(&title).next().map(jsoup_text)?;
            let data_title = episode_page
                .attr("data-title")
                .and_then(|value| value.split('|').next())
                .map_or("", str::trim);
            let data_src = abs_url(base, episode_page, "data-src")
                .or_else(|| {
                    episode_page
                        .attr("data-src")
                        .map(|src| format!("{BASE_URL}{src}"))
                })
                .unwrap_or_default();
            let directory = data_src
                .rsplit_once('/')
                .map_or_else(|| data_src.clone(), |(head, _)| head.to_owned());
            Some(SChapter {
                url: strip_domain(&directory),
                name: if data_title.is_empty() {
                    title.clone()
                } else {
                    format!("{title} - {data_title}")
                },
                chapter_number: title.trim().parse::<f32>().unwrap_or(-1.0),
                scanlator: Some(SCANLATOR.to_owned()),
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let value = element.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://nikkangecchan.jp/").unwrap()
    }

    #[test]
    fn parse_popular_reads_the_lineup() {
        let html = Html::parse_document(
            r#"<div class="contentInner">
                 <figure>
                   <div class="detailBox"><h3>作品</h3></div>
                   <div class="imgBox"><a href="/comics/sample"><img src="/comics/sample/image" /></a></div>
                   <div class="detailBox"><h3>サンプル作品</h3><div class="author">盆ノ木至</div></div>
                 </figure>
               </div>"#,
        );
        let page = parse_popular(&html, &base()).unwrap();
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/comics/sample");
        assert_eq!(
            page.mangas.first().unwrap().title.as_deref(),
            Some("サンプル作品")
        );
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://nikkangecchan.jp/comics/sample/image")
        );
    }

    #[test]
    fn parse_chapters_reads_episode_boxes() {
        let html = Html::parse_document(
            r#"<section>
                 <div class="content episodeBox">
                   <h4 class="episodeTitle">001</h4>
                   <div class="contentInner">
                     <img class="episode-page" data-src="/comics/sample/1/image" data-title="第1話 | サンプル作品" />
                   </div>
                 </div>
                 <div class="content episodeBox">
                   <h4 class="episodeTitle">370</h4>
                   <div class="contentInner">
                     <img class="episode-page" data-src="/comics/sample/725/image" data-title="第370話 | サンプル作品" />
                   </div>
                 </div>
               </section>"#,
        );
        let chapters = parse_chapters(&html, &base()).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/comics/sample/725");
        assert_eq!(chapters.first().unwrap().name, "370 - 第370話");
        assert_eq!(chapters.first().unwrap().chapter_number, 370.0);
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some(SCANLATOR)
        );
        assert_eq!(chapters.get(1).unwrap().url, "/comics/sample/1");
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://nikkangecchan.jp/comics/sample/725"),
            "/comics/sample/725"
        );
    }
}
