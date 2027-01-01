#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.sandraandwoo.com";
const WRITER: &str = "Oliver Knörzer";
const ILLUSTRATOR: &str = "Powree";
const GENRES: &str = "Comedy";
const STATUS_ON_HIATUS: i32 = 6;
const THUMBNAIL: &str = "https://www.sandraandwoo.com/images/fanart/fanart-contest-2014/pictures/zheng-qu-01-color-corrected.jpg";
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

const SYNOPSIS_DE: &str = "Sandra und Woo ist ein Comedy-Webcomic mit dem zwölfjährigen Mädchen Sandra North und ihrem Waschbären Woo in den Hauptrollen. Zwar sollen die meisten Strips einfach nur lustig oder gewitzt sein, gelegentlich werden aber auch ernste Themen wie die Missachtung von Menschenrechten in Burma oder die Zerstörung der Natur angesprochen. Wir wollen außerdem zeigen, was es für Sandra und ihre Schulfreunde Cloud und Larisa bedeutet, erwachsen zu werden. Nicht vergessen werden sollten außerdem Woos Ausflüge in den nahen Wald um dort seine tierischen Freunde Shadow, ein Fuchs, und Sid, ein Eichhörnchen, zu treffen. Als weiteres Alleinstellungsmerkmal des Comics darf gelten, dass sich immer wieder einzelne Strips oder sogar längere Geschichten um die Nebenfiguren drehen.";
const SYNOPSIS_EN: &str = "Sandra and Woo is a comedy comic strip featuring the 13-year-old girl Sandra North and her mischievous pet raccoon Woo. While most strips are just supposed to be funny or tell an exciting story, some also deal with more serious topics. We also want to show what growing up means for Sandra and her best friends in middle school, Cloud and Larisa. Another regular feature of the comic are Woo’s trips to the forest to meet his furry friends Shadow (a fox) and Sid (a squirrel) and his love interest Lily.";

static CHAPTER_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^.*/(\d+)/(\d+)/(\d+)/[^/]*/$").ok());

static CHAPTER_TITLE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^Permanent Link:\s*((?:\[(\d{4})\])?\s*(?:\[[^]]*(\d{4})\])?.*)$").ok()
});

pub struct SandraAndWoo {
    info: SourceInfo,
    archive: &'static str,
    synopsis: &'static str,
    net: Net,
}

impl SandraAndWoo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, name, archive, synopsis) = if lang == "de" {
            (
                8_111_958_912_268_118_735,
                "Sandra und Woo",
                "/woode/archiv",
                SYNOPSIS_DE,
            )
        } else {
            (
                8_566_345_145_646_340_492,
                "Sandra and Woo",
                "/archive",
                SYNOPSIS_EN,
            )
        };
        Self {
            info: SourceInfo {
                id,
                name: name.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{name} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            archive,
            synopsis,
            net,
        }
    }

    fn manga(&self) -> SManga {
        SManga {
            url: self.archive.to_owned(),
            title: Some(self.info.name.clone()),
            artist: Some(ILLUSTRATOR.to_owned()),
            author: Some(WRITER.to_owned()),
            description: Some(self.synopsis.to_owned()),
            genre: Some(GENRES.to_owned()),
            status: STATUS_ON_HIATUS,
            thumbnail_url: Some(THUMBNAIL.to_owned()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        parse_chapters(&doc)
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

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link = selector("#column a")?;
    let mut elements: Vec<ElementRef<'_>> = doc.select(&link).collect();
    elements.reverse();
    let mut previous = 0f32;
    let mut chapters = Vec::with_capacity(elements.len());
    for element in elements {
        let (number, chapter) = parse_chapter(element, previous);
        previous = number;
        chapters.push(chapter);
    }
    chapters.reverse();
    Ok(chapters)
}

fn parse_chapter(element: ElementRef<'_>, last_number: f32) -> (f32, SChapter) {
    let path = href_path(element.attr("href").unwrap_or_default());
    let hover = element.attr("title").unwrap_or_default();
    let (title, number, backup) = chapter_title(hover);
    let chapter_number = if !number.is_empty() {
        number.parse().unwrap_or_default()
    } else if !backup.is_empty() {
        backup.parse().unwrap_or_default()
    } else {
        round_halfway_up(last_number)
    };
    let chapter = SChapter {
        url: path.clone(),
        name: title.to_owned(),
        chapter_number,
        date_upload: chapter_date(&path),
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    };
    (chapter_number, chapter)
}

fn href_path(href: &str) -> String {
    Url::parse(href).map_or_else(
        |_| {
            href.split('#')
                .next()
                .unwrap_or_default()
                .split('?')
                .next()
                .unwrap_or_default()
                .to_owned()
        },
        |url| url.path().to_owned(),
    )
}

fn chapter_date(path: &str) -> i64 {
    let Some(regex) = CHAPTER_DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = regex.captures(path) else {
        return 0;
    };
    let (Some(year), Some(month), Some(day)) = (captures.get(1), captures.get(2), captures.get(3))
    else {
        return 0;
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.as_str().parse::<i32>(),
        month.as_str().parse::<u32>(),
        day.as_str().parse::<u32>(),
    ) else {
        return 0;
    };
    let Some(midnight) =
        NaiveDate::from_ymd_opt(year, month, day).and_then(|date| date.and_hms_opt(0, 0, 0))
    else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    zone.from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn chapter_title(hover: &str) -> (&str, &str, &str) {
    let Some(regex) = CHAPTER_TITLE_RE.as_ref() else {
        return (hover, "", "");
    };
    let Some(captures) = regex.captures(hover) else {
        return (hover, "", "");
    };
    let group = |index: usize| captures.get(index).map_or("", |value| value.as_str());
    (group(1), group(2), group(3))
}

fn round_halfway_up(number: f32) -> f32 {
    number.midpoint((number + 1.0).floor())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[async_trait]
impl Source for SandraAndWoo {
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
        Ok(MangasPage {
            mangas: vec![self.manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
        } else {
            chapters
        };
        let mut details = self.manga();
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        let image = doc
            .select(&selector("#comic img")?)
            .next()
            .map_or_default(|element| abs_url(&base, element, "src"));
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.clone().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_come_from_absolute_and_relative_hrefs() {
        assert_eq!(
            href_path("https://www.sandraandwoo.com/2024/01/29/first-page/"),
            "/2024/01/29/first-page/"
        );
        assert_eq!(href_path("/about#legal"), "/about");
        assert_eq!(href_path("/viewer?articleId=1&page=1"), "/viewer");
        assert_eq!(href_path(""), "");
    }

    #[test]
    fn dates_are_read_as_midnight_in_the_host_zone() {
        assert_eq!(chapter_date("/2024/01/29/first-page/"), 1_706_461_200_000);
        assert_eq!(
            chapter_date("/woode/2023/08/12/1340-mh370/"),
            1_691_773_200_000
        );
        assert_eq!(chapter_date("/2000/01/01/welcome/"), 946_659_600_000);
        assert_eq!(chapter_date("/welcome/"), 0);
        assert_eq!(chapter_date("/2024/02/30/bad-day/"), 0);
    }

    #[test]
    fn titles_split_off_the_number_prefix() {
        assert_eq!(
            chapter_title("Permanent Link: [1340] MH370 until proven otherwise"),
            ("[1340] MH370 until proven otherwise", "1340", "")
        );
        assert_eq!(
            chapter_title("Permanent Link: First Page of Scarlet Published!"),
            ("First Page of Scarlet Published!", "", "")
        );
        assert_eq!(
            chapter_title("Permanent Link: [Artwork] In The Forest"),
            ("[Artwork] In The Forest", "", "")
        );
        assert_eq!(chapter_title("no permalink"), ("no permalink", "", ""));
    }

    #[test]
    fn unnumbered_chapters_round_up_from_the_previous_number() {
        assert_eq!(round_halfway_up(0.0), 0.5);
        assert_eq!(round_halfway_up(1336.0), 1336.5);
        assert_eq!(round_halfway_up(1340.5), 1340.75);
    }

    #[test]
    fn chapters_are_listed_newest_first_with_inherited_numbers() {
        let doc = Html::parse_document(
            r#"<div id="column">
                <a href="https://www.sandraandwoo.com/2022/07/08/1338-best-ending/" title="Permanent Link: [1338] Best Ending">b</a>
                <a href="https://www.sandraandwoo.com/2022/06/17/artwork-in-the-forest/" title="Permanent Link: [Artwork] In The Forest">a</a>
            </div>"#,
        );
        let chapters = parse_chapters(&doc).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().name, "[1338] Best Ending");
        assert_eq!(chapters.first().unwrap().chapter_number, 1338.0);
        assert_eq!(chapters.get(1).unwrap().name, "[Artwork] In The Forest");
        assert_eq!(chapters.get(1).unwrap().chapter_number, 0.5);
        assert_eq!(
            chapters.first().unwrap().url,
            "/2022/07/08/1338-best-ending/"
        );
    }
}
