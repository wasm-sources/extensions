#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://babesrater.com";
const NAME: &str = "Babes Rater";
const LANG: &str = "en";
const ID: i64 = 3_304_965_214_527_977_054;

pub struct BabesRater {
    info: SourceInfo,
    net: Net,
    dispatches: Mutex<VecDeque<Instant>>,
}

impl BabesRater {
    #[must_use]
    pub fn new(net: Net) -> Self {
        Self {
            info: SourceInfo {
                id: ID,
                name: NAME.to_owned(),
                lang: LANG.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", LANG.to_ascii_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            dispatches: Mutex::default(),
        }
    }

    async fn send(&self, url: &str) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_))
            && parse_url(url).is_ok_and(|url| url.host_str() == Some("babesrater.com"))
        {
            self.wait_for_slot()?;
        }
        self.net
            .send(Request::get(url).header("Referer", format!("{BASE}/")))
            .await
    }

    fn wait_for_slot(&self) -> Result<(), SourceError> {
        let period = Duration::from_secs(1);
        loop {
            let wait = {
                let mut dispatches = self
                    .dispatches
                    .lock()
                    .map_err(|_error| error("rate limiter unavailable"))?;
                let now = Instant::now();
                while dispatches
                    .front()
                    .is_some_and(|first| now.duration_since(*first) >= period)
                {
                    dispatches.pop_front();
                }
                if dispatches.len() < 3 {
                    dispatches.push_back(now);
                    return Ok(());
                }
                dispatches
                    .front()
                    .map(|first| period.saturating_sub(now.duration_since(*first)))
            };
            if let Some(wait) = wait {
                std::thread::sleep(wait);
            }
        }
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        let base = first(doc.root_element(), "base[href]")
            .and_then(|node| node.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((doc, base))
    }

    async fn download(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url).await?.success()?.into_fetched())
    }
}

fn error(message: impl Into<String>) -> SourceError {
    SourceError::Other(message.into())
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|err| error(err.to_string()))
}

fn elements<'a>(root: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map_or_else(|_| Vec::new(), |selector| root.select(&selector).collect())
}

fn first<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    root.select(&Selector::parse(css).ok()?).next()
}

fn text(node: ElementRef<'_>) -> String {
    node.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(node: ElementRef<'_>, key: &str, base: &Url) -> String {
    resolve(base, node.attr(key).unwrap_or_default())
}

fn resolve(base: &Url, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    base.join(raw).map_or_else(|_| String::new(), Into::into)
}

fn relative(raw: &str) -> String {
    let path = parse_url(raw).map_or_else(
        |_| raw.to_owned(),
        |url| url[url::Position::BeforePath..].to_owned(),
    );
    percent_encoding::percent_decode_str(&path)
        .decode_utf8_lossy()
        .into_owned()
}

fn make_pages(images: impl IntoIterator<Item = String>) -> Vec<Page> {
    images
        .into_iter()
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            image_url: Some(url),
            ..Page::default()
        })
        .collect()
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE}{}", chapter.url)
}

mod markdown;

impl BabesRater {
    async fn hottest(&self, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(&format!("{BASE}/hottest/{path}")).await?;
        Ok(MangasPage {
            mangas: parse_listing(
                doc.root_element(),
                &base,
                ".hottestLeft ol > li",
                "h2 a",
                ".hottestPic img",
            )?,
            has_next_page: false,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(segments) = url.path_segments() else {
            return Ok(None);
        };
        let segments: Vec<_> = segments.collect();
        if url.host_str() != Some("babesrater.com") || segments.len() != 3 {
            return Ok(None);
        }
        let path = match *segments.first().ok_or(SourceError::NotFound)? {
            "person" => url.path().to_owned(),
            "infinite-scroll" => format!(
                "/person/{}/{}",
                *segments.get(1).ok_or(SourceError::NotFound)?,
                *segments.get(2).ok_or(SourceError::NotFound)?
            ),
            "gallery" | "picture" => {
                let (doc, base) = self.document(url.as_str()).await?;
                let Some(link) = first(doc.root_element(), ".allLink a[href^='/person/']") else {
                    return Ok(None);
                };
                parse_url(&absolute(link, "href", &base))?.path().to_owned()
            }
            _ => return Ok(None),
        };
        let manga = SManga {
            url: path,
            ..SManga::default()
        };
        Ok(Some(
            self.manga_update(manga, Vec::new(), true, false)
                .await?
                .manga,
        ))
    }
}

fn own_text(node: ElementRef<'_>) -> String {
    node.children()
        .filter_map(|child| child.value().as_text())
        .flat_map(|text| text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_listing(
    root: ElementRef<'_>,
    base: &Url,
    cards: &str,
    links: &str,
    images: &str,
) -> Result<Vec<SManga>, SourceError> {
    elements(root, cards)
        .into_iter()
        .map(|card| {
            let link = first(card, links).ok_or_else(|| error("missing person link"))?;
            Ok(SManga {
                url: relative(&absolute(link, "href", base)),
                title: Some(text(link)),
                thumbnail_url: first(card, images).map(|img| absolute(img, "data-src", base)),
                ..SManga::default()
            })
        })
        .collect()
}

fn score(root: ElementRef<'_>) -> Option<(f64, i32)> {
    let votes = first(root, "#bio [itemprop=ratingExplanation]").map(own_text)?;
    let votes = votes
        .split(|ch: char| !ch.is_ascii_digit())
        .find(|part| !part.is_empty())?
        .parse::<i32>()
        .ok()?;
    let value = first(root, "#rating [itemprop=ratingValue]")
        .map(text)?
        .parse::<f64>()
        .ok()?;
    if votes <= 0 || !value.is_finite() {
        return None;
    }
    Some((value, votes))
}
fn rating(root: ElementRef<'_>) -> Option<String> {
    let (value, votes) = score(root)?;
    let halves = (value - 0.5).ceil();
    let stars: String = (0..5)
        .map(|index| {
            let lower = f64::from(index * 2);
            if halves > lower + 1.0 {
                '★'
            } else if halves > lower {
                '✬'
            } else {
                '☆'
            }
        })
        .collect();
    let number = format!("{:.2}", (value * 100.0).round() / 100.0);
    let number = number.trim_end_matches('0').trim_end_matches('.');
    Some(format!("{stars} {number} ({votes})"))
}

fn aliases(root: ElementRef<'_>) -> Vec<String> {
    if let Some(alias) = first(root, "#nudePictures p.alias").map(text) {
        let aliases = alias
            .split_once(" is also known as ")
            .map_or(alias.as_str(), |(_, rest)| rest);
        let mut seen = std::collections::HashSet::new();
        return aliases
            .split(", ")
            .map(str::trim)
            .filter(|alias| !alias.is_empty() && seen.insert(*alias))
            .map(str::to_owned)
            .collect::<Vec<_>>();
    }
    Vec::new()
}
fn description(root: ElementRef<'_>) -> Option<String> {
    let mut sections = Vec::new();
    let facts = first(root, "#nudePictures .numpics")
        .map(text)
        .filter(|part| !part.is_empty())
        .map(|part| markdown::escape_markdown(&part));
    let headline = rating(root)
        .into_iter()
        .chain(facts)
        .collect::<Vec<_>>()
        .join("\n");
    if !headline.is_empty() {
        sections.push(headline);
    }
    let stats = elements(root, "#bio .person-bio-div tr")
        .into_iter()
        .filter_map(|row| {
            let cells = elements(row, "td");
            let [label, value] = cells.as_slice() else {
                return None;
            };
            Some(format!(
                "- **{}:** {}",
                markdown::escape_markdown(&text(*label)),
                markdown::escape_markdown(&text(*value))
            ))
        })
        .collect::<Vec<_>>();
    if !stats.is_empty() {
        sections.push(format!("**Bio:**\n{}", stats.join("\n")));
    }
    let names = aliases(root)
        .iter()
        .map(|s| markdown::escape_markdown(s))
        .collect::<Vec<_>>();
    if !names.is_empty() {
        sections.push(format!("**Alternative Names:**\n- {}", names.join("\n- ")));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn picture_chapters(
    root: ElementRef<'_>,
    url: &Url,
    section: &str,
    parameter: &str,
    label: &str,
) -> Result<Vec<SChapter>, SourceError> {
    let section = first(root, section).ok_or_else(|| error("missing picture section"))?;
    if first(section, "li").is_none() {
        return Ok(Vec::new());
    }
    let count = elements(section, ".pagination div")
        .into_iter()
        .map(own_text)
        .find_map(|text| {
            let (page, count) = text.strip_prefix("Page ")?.split_once(" of ")?;
            page.parse::<u32>().ok()?;
            count.parse::<u32>().ok()
        })
        .ok_or_else(|| error("missing picture page count"))?;
    Ok((1..=count)
        .map(|page| {
            let mut url = url.clone();
            url.query_pairs_mut()
                .append_pair(parameter, &page.to_string());
            SChapter {
                url: relative(url.as_str()),
                name: format!("{label}, page {page}"),
                scanlator: Some(label.to_owned()),
                ..SChapter::default()
            }
        })
        .collect())
}

fn parse_chapters(
    root: ElementRef<'_>,
    url: &Url,
    base: &Url,
) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = picture_chapters(root, url, "#nudePictures", "page", "Nude pictures")?;
    chapters.extend(picture_chapters(
        root,
        url,
        "#hrPictures",
        "pageHot",
        "HotnessRater pictures",
    )?);
    chapters.extend(
        elements(root, "#galleriesContainer li.galleries a")
            .into_iter()
            .map(|link| SChapter {
                url: relative(&absolute(link, "href", base)),
                name: text(link),
                scanlator: Some("Galleries".to_owned()),
                ..SChapter::default()
            }),
    );
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers use the upstream f32 representation"
    )]
    for (index, chapter) in chapters.iter_mut().enumerate() {
        chapter.chapter_number = (index + 1) as f32;
        chapter.number = Some((index + 1).to_string());
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for BabesRater {
    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.hottest("girls").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let selection = filters
            .iter()
            .rev()
            .filter(|change| change.position == 1)
            .find_map(|change| change.select_state)
            .unwrap_or_default();
        let url = if query.is_empty() {
            match selection {
                0 => return self.hottest("girls").await,
                1 => return self.hottest("girlpictures").await,
                2..=27 => {
                    let offset =
                        u8::try_from(selection - 2).map_err(|_error| error("invalid letter"))?;
                    let letter = char::from(b'a' + offset);
                    parse_url(&format!("{BASE}/list-all-babes/{letter}/{page}"))?
                }
                _ => return Err(error("invalid list selection")),
            }
        } else {
            let mut url = parse_url(&format!("{BASE}/search/searchbyname"))?;
            url.query_pairs_mut().append_pair("name", query);
            url
        };
        let (doc, base) = self.document(url.as_str()).await?;
        let root = doc.root_element();
        let mangas = parse_listing(root, &base, "li.picListAll", ".picListAllName a", "img")?;
        let has_next_page = elements(root, "ul.pagination:not(.alphabet) li.active + li a")
            .into_iter()
            .map(own_text)
            .any(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let values = ["Hottest babes".to_owned(), "Hottest pictures".to_owned()]
            .into_iter()
            .chain(('A'..='Z').map(|letter| letter.to_string()))
            .collect();
        Ok(vec![
            Filter::Header {
                name: "Text search ignores the list".to_owned(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values,
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = parse_url(&manga_url(&manga))?;
        let (doc, base) = self.document(url.as_str()).await?;
        let root = doc.root_element();
        let chapters = parse_chapters(root, &url, &base)?;
        manga.title = Some(
            first(root, "h1 [itemprop=name]")
                .map(text)
                .ok_or_else(|| error("missing person name"))?,
        );
        manga.thumbnail_url =
            first(root, "meta[property='og:image']").map(|img| absolute(img, "content", &base));
        manga.description = description(root);
        manga.rating = score(root).and_then(|(value, votes)| {
            ext_common::metadata::rating_from_scale(value, 10.0, Some(votes))
        });
        manga.alt_titles = aliases(root);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = parse_url(&chapter_url(chapter))?;
        let selector =
            if url.path_segments().and_then(|mut segments| segments.next()) == Some("gallery") {
                ".galleryPics img"
            } else if url.query_pairs().any(|(key, _)| key == "pageHot") {
                "#hrPictures li.getMorePartialLiHot a > img"
            } else {
                "#nudePictures li.getMorePartialLi a > img"
            };
        let (doc, base) = self.document(url.as_str()).await?;
        let images = elements(doc.root_element(), selector)
            .into_iter()
            .map(|img| {
                let mut image = parse_url(&absolute(img, "data-src", &base))?;
                image.set_query(None);
                Ok(image.into())
            })
            .collect::<Result<Vec<String>, SourceError>>()?;
        Ok(make_pages(images))
    }

    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| error("missing image URL"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.download(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(result)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.download(url).await
    }
}
