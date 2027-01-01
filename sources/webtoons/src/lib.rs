#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{Datelike, Local, TimeZone, Weekday};
use ext_common::api::{
    ChapterThumbnail, ContentRating, Fetched, Filter, FilterChange, MangaStats, MangaUpdate,
    MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.webtoons.com";
const MOBILE_URL: &str = "https://m.webtoons.com";
const THUMBNAIL_HOST: &str = "https://webtoon-phinf.pstatic.net";
const AUDIO_TOKEN_BASE: &str = "https://apis.naver.com/audiocweb/audiocplayogwweb/play/audio";
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";

const PREF_AUTHORS_NOTES: &str = "showAuthorsNotes";
const PREF_MAX_QUALITY: &str = "useMaxQuality";
const PREF_SEQUENTIAL: &str = "useSequentialNumbering";

const IDS: &[(&str, i64)] = &[
    ("de", 1_486_822_823_904_297_379),
    ("en", 2_522_335_540_328_470_744),
    ("es", 8_664_735_734_660_636_295),
    ("fr", 8_251_758_253_314_457_060),
    ("id", 8_749_627_068_478_740_298),
    ("th", 3_330_861_233_813_615_504),
    ("zh-Hant", 2_959_982_438_613_576_472),
];

#[derive(Default)]
struct Prefs {
    authors_notes: bool,
    max_quality: bool,
    sequential: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpisodeBgm {
    audio_id: String,
    play_image_url: String,
    stop_image_url: String,
}

#[derive(Deserialize)]
struct ResultDto<T> {
    result: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AudioToken {
    play_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayToken {
    audio_info: AudioInfo,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AudioInfo {
    url: String,
    expire_time: i64,
}

pub struct Webtoons {
    info: SourceInfo,
    lang: String,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    audio_urls: Mutex<HashMap<String, AudioInfo>>,
    episode_regex: Regex,
    bgm_list_regex: Regex,
}

#[derive(Deserialize)]
struct EpisodeListResponse {
    result: EpisodeList,
}

#[derive(Deserialize)]
struct EpisodeList {
    #[serde(rename = "episodeList")]
    list: Vec<Episode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    #[serde(rename = "episodeTitle")]
    title: String,
    viewer_link: String,
    exposure_date_millis: i64,
    thumbnail: Option<String>,
    #[serde(default)]
    has_bgm: bool,
    #[serde(skip)]
    chapter_number: f32,
    #[serde(skip)]
    season_number: i32,
}

#[derive(Deserialize)]
struct MotionToonResponse {
    assets: MotionToonAssets,
}

#[derive(Deserialize)]
struct MotionToonAssets {
    images: HashMap<String, String>,
}

impl Webtoons {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: "Webtoons.com".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Webtoons.com ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            audio_urls: Mutex::new(HashMap::new()),
            #[expect(clippy::expect_used, reason = "constant valid episode regex")]
            episode_regex: Regex::new(
                r"(?i)(?:(s(eason)?|saison|part|vol(ume)?)\s*\.?\s*(\d+).*?)?(.*?(mini|bonus|special).*?)?(e(p(isode)?)?|ch(apter)?)\s*\.?\s*(\d+(\.\d+)?)",
            )
            .expect("static episode regex"),
            #[expect(clippy::expect_used, reason = "constant valid bgm list regex")]
            bgm_list_regex: Regex::new(r"episodeBgmList:\s*(\[(?:\{.*?\})?\])")
                .expect("static bgm list regex"),
        }
    }

    fn prefs(&self) -> Result<MutexGuard<'_, Prefs>, SourceError> {
        self.prefs
            .lock()
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    fn filter_hint(&self) -> &'static str {
        match self.lang.as_str() {
            "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
            "es" => "Pulse 'Restablecer' para cargar los filtros",
            _ => "Tap 'Reset' to load filters",
        }
    }

    fn lang_code(&self) -> &str {
        if self.lang == "zh-Hant" {
            "zh-hant"
        } else {
            &self.lang
        }
    }

    fn locale_for_cookie(&self) -> &str {
        if self.lang == "zh-Hant" {
            "zh_TW"
        } else {
            &self.lang
        }
    }

    fn mobile_request(&self, url: &str) -> Request {
        Request::get(url)
            .header("Referer", format!("{MOBILE_URL}/"))
            .header(
                "Cookie",
                format!(
                    "ageGatePass=true; locale={}; needGDPR=false",
                    self.locale_for_cookie()
                ),
            )
            .header("X-Requested-With", "XMLHttpRequest")
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn popular_ranking(&self, page: i32) -> Result<MangasPage, SourceError> {
        let ranking = match page {
            1 => "trending",
            2 => "popular",
            3 => "originals",
            4 => "canvas",
            _ => {
                return Err(SourceError::Other("page > 4 not available".to_owned()));
            }
        };
        let url = format!("{BASE_URL}/{}/{}{}", self.lang_code(), "ranking/", ranking);
        let (document, base) = self.get_document(url).await?;
        let mangas = parse_mangas(&document, &base, ".webtoon_list li a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: ranking != "canvas",
        })
    }

    async fn browse(
        &self,
        path: &str,
        sort_order: Option<&str>,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/{}/{path}", self.lang_code()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            if let Some(sort) = sort_order {
                pairs.append_pair("sortOrder", sort);
            }
            if page > 1 {
                pairs.append_pair("page", &page.to_string());
            }
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let document = Html::parse_document(&response.text());
        let mangas = parse_mangas(&document, &base, ".webtoon_list li a, .challenge_lst li a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector(".paginate a[aria-current=true] + a"))
                .next()
                .is_some(),
        })
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (document, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        let detail = document.select(&selector(".detail_header .info")).next();
        let info = document.select(&selector("#_asideDetail")).next();
        let title = document
            .select(&selector("h1.subj, h3.subj"))
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;

        let author = detail
            .and_then(|element| element.select(&selector(".author:nth-of-type(1)")).next())
            .map(own_text)
            .or_else(|| {
                detail
                    .and_then(|element| element.select(&selector(".author_area")).next())
                    .map(own_text)
            });
        let artist = detail
            .and_then(|element| element.select(&selector(".author:nth-of-type(2)")).next())
            .map(own_text)
            .or_else(|| {
                detail
                    .and_then(|element| element.select(&selector(".author_area")).next())
                    .map(own_text)
            })
            .or_else(|| author.clone());
        let genres: Vec<String> = detail.map_or_else(Vec::new, |element| {
            element
                .select(&selector(".genre"))
                .map(jsoup_text)
                .collect()
        });
        let genre = genres.join(", ");
        let description = info
            .and_then(|element| element.select(&selector("p.summary")).next())
            .map(jsoup_text);
        let day_info = info
            .and_then(|element| element.select(&selector("p.day_info")).next())
            .map_or_default(jsoup_text);
        let status = if day_info.contains("UP")
            || day_info.contains("EVERY")
            || day_info.contains("NOUVEAU")
        {
            1
        } else if day_info.contains("END")
            || day_info.contains("COMPLETED")
            || day_info.contains("TERMINÉ")
        {
            2
        } else {
            0
        };
        let thumbnail = {
            let banner_file = document
                .select(&selector(".detail_header .thmb img"))
                .next()
                .map(|image| abs_url(&base, image, "src"))
                .and_then(|url| last_path_segment(&url));
            let old_thumb = manga.thumbnail_url.as_deref().and_then(last_path_segment);
            let og_image = document
                .select(&selector("head meta[property=\"og:image\"]"))
                .next()
                .and_then(|meta| meta.attr("content").map(str::to_owned));
            if old_thumb.is_some() && old_thumb != banner_file {
                manga.thumbnail_url.clone()
            } else {
                og_image
            }
        };

        let mut updated = SManga {
            url: strip_domain(base.as_str()),
            title: Some(title),
            artist,
            author,
            description,
            genre: Some(genre),
            genres,
            status,
            thumbnail_url: thumbnail,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        };
        apply_extra_details(&mut updated, &document, info, &self.info.lang);
        Ok(updated)
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let webtoon = Url::parse(&format!("{BASE_URL}{}", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let title_id = webtoon
            .query_pairs()
            .find(|(key, _)| key == "title_no" || key == "titleNo")
            .map(|(_, value)| value.into_owned())
            .ok_or_else(|| {
                SourceError::Other("Migrate from Webtoons.com to Webtoons.com".to_owned())
            })?;
        let kind = episode_kind(&webtoon)?;
        let mut url = format!("{MOBILE_URL}/api/v1/{kind}/{title_id}/episodes?pageSize=99999");
        if kind == "canvas" {
            url.push_str("&readingLanguageCode=");
            url.push_str(self.lang_code());
        }
        let response = self.net.send(self.mobile_request(&url)).await?.success()?;
        let parsed: EpisodeListResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;

        let mut chapters = parsed.result.list;
        self.renumber(&mut chapters)?;

        let mut result: Vec<SChapter> = chapters
            .into_iter()
            .map(|episode| SChapter {
                url: episode.viewer_link,
                name: format!(
                    "{} (ch. {})",
                    unescape_html_entities(&episode.title),
                    format_number(episode.chapter_number),
                ),
                chapter_number: episode.chapter_number,
                number: Some(format_number(episode.chapter_number)),
                scanlator: None,
                date_upload: episode.exposure_date_millis,
                memo: serde_json::Map::new(),
                thumbnail: episode.thumbnail.as_deref().and_then(|path| {
                    ChapterThumbnail::clamped(
                        format!("{THUMBNAIL_HOST}{path}?type=f160_151"),
                        160.0 / 151.0,
                    )
                }),
                has_music: episode.has_bgm,
                ..Default::default()
            })
            .collect();
        result.reverse();
        Ok(result)
    }

    fn renumber(&self, chapters: &mut [Episode]) -> Result<(), SourceError> {
        let mut recognized = 0;
        let mut unrecognized = 0;
        for episode in chapters.iter_mut() {
            let (number, season) = self.parse_episode(&episode.title);
            if let Some(number) = number {
                episode.chapter_number = number;
                episode.season_number = season;
                recognized += 1;
            } else {
                episode.chapter_number = -1.0;
                episode.season_number = 1;
                unrecognized += 1;
            }
        }

        if self.prefs()?.sequential || unrecognized > recognized {
            for (index, chapter) in chapters.iter_mut().enumerate() {
                chapter.chapter_number = chapter_number(index + 1);
            }
            return Ok(());
        }

        let mut max_chapter = 0.0_f32;
        let mut current_season = 1;
        let mut season_offset = 0.0_f32;
        for index in 0..chapters.len() {
            if is_known(
                chapters
                    .get(index)
                    .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                    .chapter_number,
            ) {
                let original = chapters
                    .get(index)
                    .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                    .chapter_number;
                if chapters
                    .get(index)
                    .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                    .season_number
                    > current_season
                {
                    current_season = chapters
                        .get(index)
                        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                        .season_number;
                    if original <= max_chapter {
                        season_offset = max_chapter;
                    }
                }
                chapters
                    .get_mut(index)
                    .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                    .chapter_number = season_offset + original;
                max_chapter = max_chapter.max(
                    chapters
                        .get(index)
                        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                        .chapter_number,
                );
            } else {
                chapters
                    .get_mut(index)
                    .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                    .chapter_number = if index == 0 {
                    0.0
                } else {
                    chapters
                        .get_mut(index - 1)
                        .ok_or_else(|| SourceError::Other("invalid chapters index".to_owned()))?
                        .chapter_number
                        + 0.01
                };
            }
        }
        Ok(())
    }

    fn parse_episode(&self, title: &str) -> (Option<f32>, i32) {
        let Some(captures) = self.episode_regex.captures(title) else {
            return (None, 1);
        };
        let special = captures.get(6).is_some_and(|m| !m.as_str().is_empty());
        if special {
            return (None, 1);
        }
        let number = captures
            .get(11)
            .and_then(|m| m.as_str().parse::<f32>().ok());
        let season = captures
            .get(4)
            .and_then(|m| m.as_str().parse::<i32>().ok())
            .unwrap_or(1);
        (number, season)
    }

    fn day(&self) -> Result<&'static str, SourceError> {
        let timestamp = (self.now)();
        let weekday = Local
            .timestamp_millis_opt(timestamp)
            .single()
            .map(|date| date.weekday())
            .ok_or_else(|| SourceError::Other("Unknown day of week".to_owned()))?;
        Ok(match weekday {
            Weekday::Mon => "monday",
            Weekday::Tue => "tuesday",
            Weekday::Wed => "wednesday",
            Weekday::Thu => "thursday",
            Weekday::Fri => "friday",
            Weekday::Sat => "saturday",
            Weekday::Sun => "sunday",
        })
    }

    async fn read_page(
        &self,
        url: String,
    ) -> Result<(Vec<String>, String, String, String, Url), SourceError> {
        let (document, base) = self.get_document(url).await?;
        let max_quality = self.prefs()?.max_quality;
        let mut images = Vec::new();
        for element in document.select(&selector("div#_imageList > img")) {
            let image = element.attr("data-url").unwrap_or_default();
            let mut image_url =
                Url::parse(image).map_err(|error| SourceError::Other(error.to_string()))?;
            if max_quality
                && image_url
                    .query_pairs()
                    .any(|(key, value)| key == "type" && value == "q90")
            {
                let kept: Vec<(String, String)> = image_url
                    .query_pairs()
                    .filter(|(key, _)| key != "type")
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect();
                image_url.query_pairs_mut().clear().extend_pairs(kept);
            }
            images.push(image_url.to_string());
        }
        let text = document.html();
        let note = elements_text(document.select(&selector("div.creator_note p.author_text")));
        let creator =
            elements_text(document.select(&selector("div.creator_note .author_name span")))
                .trim()
                .to_owned();
        Ok((images, text, note, creator, base))
    }

    async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (images, text, note, creator, base) =
            self.read_page(format!("{BASE_URL}{}", chapter.url)).await?;
        let mut pages: Vec<Page> = images
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
                music_key: None,
            })
            .collect();

        if pages.is_empty() {
            pages.extend(self.motion_toon_pages(&text, &base).await?);
        }

        if self.prefs()?.authors_notes && !note.is_empty() {
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(text_interceptor_url(
                    &format!("Author's Notes from {creator}"),
                    &note,
                )),
                music_key: None,
            });
        }

        if let Some(bgms) = extract_bgm_list(&text, &self.bgm_list_regex) {
            let tracks = track_per_page(&bgms, &images, pages.len());
            for (page, track) in pages.iter_mut().zip(tracks) {
                page.music_key = track;
            }
        }
        Ok(pages)
    }

    async fn resolve_audio_url(&self, audio_id: &str) -> Result<String, SourceError> {
        let now_secs = (self.now)() / 1000;
        if let Ok(cache) = self.audio_urls.lock()
            && let Some(info) = cache.get(audio_id)
            && info.expire_time - now_secs > 300
        {
            return Ok(info.url.clone());
        }
        let mut token_url =
            Url::parse(AUDIO_TOKEN_BASE).map_err(|error| SourceError::Other(error.to_string()))?;
        token_url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid audio token url".to_owned()))?
            .push(audio_id)
            .push("audio")
            .push("token");
        token_url
            .query_pairs_mut()
            .append_pair("quality", "MIDDLE")
            .append_pair("acceptCodecs", "AAC,MP3");
        let response = self
            .net
            .send(self.mobile_request(token_url.as_str()))
            .await?
            .success()?;
        let token: ResultDto<AudioToken> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(token.result.play_token.trim_end_matches('='))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let play_token: PlayToken = serde_json::from_slice(&decoded)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let audio = play_token.audio_info;
        if let Ok(mut cache) = self.audio_urls.lock() {
            if cache.len() >= 10 {
                cache.clear();
            }
            cache.insert(audio_id.to_owned(), audio.clone());
        }
        Ok(audio.url)
    }

    async fn motion_toon_pages(&self, text: &str, base: &Url) -> Result<Vec<Page>, SourceError> {
        let doc_url = Regex::new(r"documentURL:.*?'(.*?)'")
            .ok()
            .and_then(|regex| regex.captures(text))
            .and_then(|captures| captures.get(1).map(|m| m.as_str().to_owned()))
            .ok_or_else(|| SourceError::Other("null".to_owned()))?;
        let path = Regex::new(r"jpg:.*?'(.*?)\{")
            .ok()
            .and_then(|regex| regex.captures(text))
            .and_then(|captures| captures.get(1).map(|m| m.as_str().to_owned()))
            .ok_or_else(|| SourceError::Other("null".to_owned()))?;
        let absolute = base
            .join(&doc_url)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(Request::get(absolute.as_str()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let parsed: MotionToonResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed
            .assets
            .images
            .into_iter()
            .filter(|(key, _)| key.contains("layer"))
            .enumerate()
            .map(|(index, (_, value))| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{path}{value}")),
                music_key: None,
            })
            .collect())
    }
}

fn parse_mangas(document: &Html, base: &Url, css: &str) -> Result<Vec<SManga>, SourceError> {
    document
        .select(&selector(css))
        .map(|element| {
            let url = strip_domain(&abs_url(base, element, "href"));
            let title = element
                .select(&selector(".title, .subj"))
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
            let thumbnail = element
                .select(&selector("img"))
                .next()
                .map(|image| abs_url(base, image, "src"));
            Ok(SManga {
                url,
                title: Some(title),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url: thumbnail,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: serde_json::Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn selector(css: &str) -> Selector {
    #[expect(clippy::expect_used, reason = "constant valid selector")]
    Selector::parse(css).expect("static selector")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element.attr(attr).map(str::trim) else {
        return String::new();
    };
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    if value.starts_with('/') {
        let host = base.host_str().unwrap_or_default();
        let port = base
            .port()
            .map_or_else(String::new, |port| format!(":{port}"));
        return format!("{}://{host}{port}{value}", base.scheme());
    }
    base.join(value)
        .map_or_else(|_| value.to_owned(), Into::into)
}

fn extract_bgm_list(html: &str, regex: &Regex) -> Option<Vec<EpisodeBgm>> {
    let document = Html::parse_document(html);
    let script = document
        .select(&selector("script"))
        .map(|el| el.text().collect::<String>())
        .find(|data| data.contains("__audioProperties__"))?;
    let json_array = regex.captures(&script)?.get(1)?.as_str();
    serde_json::from_str::<Vec<EpisodeBgm>>(json_array).ok()
}

fn track_per_page(
    bgms: &[EpisodeBgm],
    image_urls: &[String],
    page_count: usize,
) -> Vec<Option<String>> {
    let anchor = |image: &str| -> Option<usize> {
        if image.is_empty() {
            return None;
        }
        image_urls.iter().position(|url| url.contains(image))
    };
    if let Some(first) = bgms.first()
        && anchor(&first.play_image_url).is_none()
        && anchor(&first.stop_image_url).is_none()
    {
        return vec![Some(first.audio_id.clone()); page_count];
    }
    let tracks: Vec<(&str, usize, Option<usize>)> = bgms
        .iter()
        .map(|bgm| {
            (
                bgm.audio_id.as_str(),
                anchor(&bgm.play_image_url).unwrap_or(0),
                anchor(&bgm.stop_image_url),
            )
        })
        .collect();
    let mut playing: Option<&str> = None;
    (0..page_count)
        .map(|page| {
            for &(audio_id, play, stop) in &tracks {
                if play == page && playing != Some(audio_id) {
                    playing = Some(audio_id);
                    break;
                }
                if stop == Some(page) && playing == Some(audio_id) {
                    playing = None;
                }
            }
            playing.map(str::to_owned)
        })
        .collect()
}

fn strip_domain(raw_url: &str) -> String {
    let relative = if let Some(rest) = raw_url.strip_prefix(BASE_URL)
        && rest.starts_with('/')
    {
        rest.to_owned()
    } else if let Some(position) = raw_url.find("://")
        && let Some(slash) = raw_url[position + 3..].find('/')
    {
        raw_url[position + 3 + slash..].to_owned()
    } else {
        raw_url.to_owned()
    };
    percent_decode(&relative)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_digit),
                bytes.get(index + 2).copied().and_then(hex_digit),
            )
        {
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_owned())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn last_path_segment(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.path_segments()?.next_back().map(str::to_owned))
}

fn append_normalized(out: &mut String, text: &str) {
    let mut in_space = out.is_empty();
    for character in text.chars() {
        if character.is_ascii_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(character);
            in_space = false;
        }
    }
}

fn push_space(out: &mut String) {
    if !out.ends_with(' ') && !out.is_empty() {
        out.push(' ');
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalized(&mut raw, &text.text),
            Node::Element(inner) if inner.name() == "br" || is_block(inner.name()) => {
                push_space(&mut raw);
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.trim().to_owned()
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(inner) if inner.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    Html::parse_fragment(input).root_element().text().collect()
}

fn format_number(value: f32) -> String {
    let mut text = format!("{value:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text.replace('.', ",")
}

fn is_known(number: f32) -> bool {
    number.to_bits() != (-1.0_f32).to_bits()
}

fn episode_kind(webtoon: &Url) -> Result<&'static str, SourceError> {
    if webtoon.path().contains("episodeList") {
        return match webtoon
            .path_segments()
            .and_then(|mut segments| segments.next())
        {
            Some("episodeList") => Ok("webtoon"),
            Some("challenge") => Ok("canvas"),
            _ => Err(SourceError::Other(
                "Migrate from Webtoons.com to Webtoons.com".to_owned(),
            )),
        };
    }
    let segments: Vec<&str> = webtoon.path_segments().map_or_else(Vec::new, |segments| {
        segments.filter(|segment| !segment.is_empty()).collect()
    });
    if segments.get(1) == Some(&"canvas") {
        Ok("canvas")
    } else {
        Ok("webtoon")
    }
}

fn chapter_number(number: usize) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small counts"
    )]
    let value = number as f32;
    value
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'-' | b'!' | b'.' | b'~' | b'\'' | b'(' | b')' | b'*'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_interceptor_url(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        encode_uri_component(title),
        encode_uri_component(text)
    )
}

fn search_type(filters: &[FilterChange]) -> Option<&'static str> {
    match select_state(filters, 1)? {
        1 => Some("originals"),
        2 => Some("canvas"),
        _ => None,
    }
}

fn update_day(filters: &[FilterChange]) -> Option<&'static str> {
    const DAYS: &[&str] = &[
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "complete",
    ];
    let state = select_state(filters, 3)?;
    state
        .checked_sub(1)
        .and_then(|index| DAYS.get(index))
        .copied()
}

fn sort_order(filters: &[FilterChange]) -> Option<&'static str> {
    const SORTS: &[&str] = &["MANA", "LIKEIT", "UPDATE"];
    SORTS.get(select_state(filters, 6).unwrap_or(0)).copied()
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

#[async_trait]
impl Source for Webtoons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search uses Type only".to_owned(),
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: vec![
                    "All".to_owned(),
                    "Originals".to_owned(),
                    "Canvas".to_owned(),
                ],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Update day (Originals)".to_owned(),
                values: [
                    "Any",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                    "Sunday",
                    "Completed",
                ]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: vec!["Any".to_owned()],
                default: 0,
            },
            Filter::Header {
                name: "Update day is used instead of Genre when both are set".to_owned(),
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: vec![
                    "Popularity".to_owned(),
                    "Likes".to_owned(),
                    "Date updated".to_owned(),
                ],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: self.filter_hint().to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self.prefs()?;
        Ok(vec![
            Preference::SwitchPreference {
                key: Some(PREF_AUTHORS_NOTES.to_owned()),
                title: Some("Show author's notes".to_owned()),
                summary: Some(
                    "Enable to see the author's notes at the end of chapters (if they're there)."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.authors_notes),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(PREF_MAX_QUALITY.to_owned()),
                title: Some("Use maximum quality images".to_owned()),
                summary: Some("Enable to load images in maximum quality.".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.max_quality),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(PREF_SEQUENTIAL.to_owned()),
                title: Some("Use sequential chapter numbering".to_owned()),
                summary: Some(
                    "Enable to use sequential numbering instead of official episode numbers."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(prefs.sequential),
                default: false,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Bool(enabled) = value {
            let mut prefs = self.prefs()?;
            match position {
                0 => prefs.authors_notes = enabled,
                1 => prefs.max_quality = enabled,
                2 => prefs.sequential = enabled,
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular_ranking(page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let day = self.day()?;
        let url = format!(
            "{BASE_URL}/{}/originals/{day}?sortOrder=UPDATE",
            self.lang_code()
        );
        let (document, base) = self.get_document(url).await?;
        let mangas = parse_mangas(&document, &base, ".webtoon_list li a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let kind = search_type(filters);
            let path = if let Some(day) = update_day(filters) {
                Some(format!("originals/{day}"))
            } else if let Some("canvas") = kind {
                Some("canvas/list?genreTab=ALL".to_owned())
            } else if let Some("originals") = kind {
                Some("ranking/originals".to_owned())
            } else {
                None
            };
            return match path {
                Some(path) => self.browse(&path, sort_order(filters), page).await,
                None => self.popular_ranking(page).await,
            };
        }
        let mut url = format!("{BASE_URL}/{}/search", self.lang_code());
        if let Some(kind) = search_type(filters) {
            url.push('/');
            url.push_str(kind);
        }
        url.push_str("?keyword=");
        url.push_str(&encode_query_value(query));
        if page > 1 && search_type(filters).is_some() {
            let _formatted = write!(url, "&page={page}");
        }
        let (document, _) = self.get_document(url).await?;
        let base = Url::parse(&format!("{BASE_URL}/"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = parse_mangas(&document, &base, ".webtoon_list li a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("a.pagination[aria-current=true] + a"))
                .next()
                .is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (updated_manga, updated_chapters) = tokio::join!(
            async {
                if fetch_details {
                    self.details(&manga).await
                } else {
                    Ok(manga.clone())
                }
            },
            async {
                if fetch_chapters {
                    self.chapters(&manga).await
                } else {
                    Ok(chapters)
                }
            }
        );
        Ok(MangaUpdate {
            manga: updated_manga?,
            chapters: updated_chapters?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(chapter).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        if url.starts_with("http://tachiyomi-lib-textinterceptor/") {
            return Err(SourceError::Other(
                "Author's notes images are rendered by the host".to_owned(),
            ));
        }
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

    async fn fetch_music(&self, page: &Page) -> Result<Fetched, SourceError> {
        let audio_id = page
            .music_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .ok_or(SourceError::NotFound)?;
        let url = self.resolve_audio_url(audio_id).await?;
        let req = Request::get(url).header("Referer", format!("{MOBILE_URL}/"));
        Ok(self.net.send(req).await?.success()?.into_fetched())
    }
}

fn apply_extra_details(
    manga: &mut SManga,
    document: &Html,
    info: Option<ElementRef<'_>>,
    lang: &str,
) {
    let state = extract_episode_list_state(document);
    manga.banner = document
        .select(&selector(".detail_bg"))
        .next()
        .and_then(|element| element.attr("style"))
        .and_then(|style| style.split_once("url('"))
        .and_then(|(_, rest)| rest.split_once("')"))
        .map(|(url, _)| url.to_owned())
        .filter(|url| !url.is_empty());
    manga.original_language = extract_source_language(&state);
    manga.content_rating = extract_content_rating(&state);
    manga.stats = MangaStats {
        views: info
            .and_then(|element| element.select(&selector(".ico_view + .cnt")).next())
            .and_then(|element| parse_site_count(&jsoup_text(element), lang)),
        likes: None,
        followers: info
            .and_then(|element| element.select(&selector(".ico_subscribe + .cnt")).next())
            .and_then(|element| parse_site_count(&jsoup_text(element), lang)),
    };
}

fn extract_episode_list_state(document: &Html) -> String {
    document
        .select(&selector("script"))
        .map(|script| script.text().collect::<String>())
        .find(|text| text.contains("episodeListParam"))
        .unwrap_or_default()
}

fn extract_source_language(state: &str) -> Option<String> {
    let re = regex::Regex::new(r#"sourceLanguageCode:\s*"([^"]+)""#).ok()?;
    re.captures(state)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().replace('_', "-"))
        .filter(|s| !s.is_empty())
}

fn extract_content_rating(state: &str) -> Option<ContentRating> {
    let re = regex::Regex::new(r"regionalContentRatingMap:\s*(\{.*?\})").ok()?;
    let ratings: Vec<String> = re
        .captures(state)
        .and_then(|caps| caps.get(1))
        .and_then(|m| {
            serde_json::from_str::<std::collections::HashMap<String, String>>(m.as_str()).ok()
        })
        .map_or_default(|map| map.into_values().collect());
    if state.contains("isMatureTitle: true") || ratings.iter().any(|r| r == "MATURE") {
        Some(ContentRating::Mature)
    } else if ratings.iter().any(|r| r == "YOUNG_ADULT" || r == "TEEN") {
        Some(ContentRating::Teen)
    } else if ratings.iter().any(|r| r == "ALL_AGES") {
        Some(ContentRating::Everyone)
    } else {
        None
    }
}

fn parse_site_count(raw: &str, lang: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let last = trimmed.chars().last()?;
    if last == '萬' || last == '億' {
        let multiplier = if last == '萬' {
            10_000.0
        } else {
            100_000_000.0
        };
        let prefix: String = trimmed
            .chars()
            .take(trimmed.chars().count().saturating_sub(1))
            .filter(|ch| *ch != ',')
            .collect();
        let value = prefix.parse::<f64>().ok()?;
        let scaled = (value * multiplier).round();
        if !scaled.is_finite() {
            return None;
        }
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "scaled count is finite and fits in i64"
        )]
        return Some(scaled as i64);
    }
    let normalized = if lang == "id" {
        trimmed.replace('M', "B").replace("JT", "M")
    } else {
        trimmed.to_owned()
    };
    let compact = normalized.replace(' ', "");
    let upper = compact.to_ascii_uppercase();
    let (digits, mult) = if let Some(s) = upper.strip_suffix('B') {
        (s, 1_000_000_000.0)
    } else if let Some(s) = upper.strip_suffix('M') {
        (s, 1_000_000.0)
    } else if let Some(s) = upper.strip_suffix('K') {
        (s, 1_000.0)
    } else {
        (upper.as_str(), 1.0)
    };
    let cleaned = if mult > 1.0 && digits.contains(',') && !digits.contains('.') {
        digits.replace(',', ".")
    } else {
        digits.replace(',', "")
    };
    let value = cleaned.parse::<f64>().ok()?;
    let scaled = (value * mult).round();
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled count is finite and fits in i64"
    )]
    Some(scaled as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Webtoons {
        Webtoons::new("en", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn reads_episode_numbers_and_seasons() {
        let webtoons = source();
        assert_eq!(webtoons.parse_episode("Episode 1"), (Some(1.0), 1));
        assert_eq!(
            webtoons.parse_episode("(S3) Episode 1 (Season 3 Premiere)"),
            (Some(1.0), 3)
        );
        assert_eq!(webtoons.parse_episode("Ep. 26"), (Some(26.0), 1));
        assert_eq!(webtoons.parse_episode("Prolog"), (None, 1));
        assert_eq!(webtoons.parse_episode("Bonus Episode 2"), (None, 1));
    }

    #[test]
    fn formats_chapter_numbers_with_the_recorded_decimal_separator() {
        assert_eq!(format_number(121.0), "121");
        assert_eq!(format_number(60.01), "60,01");
        assert_eq!(format_number(123.050_01), "123,05");
        assert_eq!(format_number(0.5), "0,5");
    }

    #[test]
    fn builds_relative_urls_and_decodes_escapes() {
        assert_eq!(
            strip_domain("https://www.webtoons.com/en/action/list?title_no=1"),
            "/en/action/list?title_no=1"
        );
        assert_eq!(
            strip_domain("https://www.webtoons.com/de/canvas/h%C3%BCndchen/list"),
            "/de/canvas/hündchen/list"
        );
        assert_eq!(percent_decode("no escapes"), "no escapes");
    }

    #[test]
    fn keeps_html_escapes_in_query_values() {
        assert_eq!(encode_query_value("love"), "love");
        assert_eq!(encode_query_value("a b&c"), "a%20b%26c");
        assert_eq!(encode_query_value("a/b"), "a/b");
    }

    #[test]
    fn joins_inline_text_without_spaces_and_breaks_with_one() {
        let html = Html::parse_fragment("<h1>A<br>B <b>C</b></h1>");
        let element = html.select(&selector("h1")).next().unwrap();
        assert_eq!(jsoup_text(element), "A B C");
    }

    #[test]
    fn maps_episode_bgm_tracks_per_page() {
        let images = vec![
            "https://cdn.example/img0.jpg".to_owned(),
            "https://cdn.example/img1.jpg".to_owned(),
            "https://cdn.example/img2.jpg".to_owned(),
            "https://cdn.example/img3.jpg".to_owned(),
        ];
        let full_episode = vec![EpisodeBgm {
            audio_id: "track-a".to_owned(),
            play_image_url: String::new(),
            stop_image_url: String::new(),
        }];
        assert_eq!(
            track_per_page(&full_episode, &images, 4),
            vec![Some("track-a".to_owned()); 4]
        );
        let anchored = vec![EpisodeBgm {
            audio_id: "track-1".to_owned(),
            play_image_url: "img1.jpg".to_owned(),
            stop_image_url: "img3.jpg".to_owned(),
        }];
        assert_eq!(
            track_per_page(&anchored, &images, 4),
            vec![
                None,
                Some("track-1".to_owned()),
                Some("track-1".to_owned()),
                None,
            ]
        );
    }
}
