#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterDto, ChapterPagesResponse, PagedResponse, SeriesDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangaportali.com";
const CHAPTER_PAGE_SIZE: i32 = 100;
const QUERY_ENCODED: &[u8] = b" !\"#$&'(),/:;<=>?@[]\\^`{|}~";

const SORTS: &[(&str, &str)] = &[
    ("En Yeni", "new"),
    ("Son Güncellenen", "updated"),
    ("Trend", "trending"),
    ("Popüler", "popular"),
    ("Puan", "rating"),
    ("A-Z", "alpha"),
];

const TYPES: &[(&str, &str)] = &[
    ("Hepsi", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Hepsi", ""),
    ("Devam Ediyor", "ONGOING"),
    ("Tamamlandı", "COMPLETED"),
];

const GENRES: &[(&str, &str)] = &[
    ("Hepsi", ""),
    ("Adaptasyon", "adaptasyon"),
    ("Aile", "aile"),
    ("Akademi", "akademi"),
    ("Aksiyon", "aksiyon"),
    ("Baba & Cocuk", "baba-cocuk"),
    ("Bilim Kurgu", "bilim-kurgu"),
    ("Buyu", "buyu"),
    ("Canavar", "canavar"),
    ("Cok Guclu", "cok-guclu"),
    ("Dahi", "dahi"),
    ("Deha", "deha"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Eglence", "eglence"),
    ("Fantastik", "fantastik"),
    ("Fantazi", "fantazi"),
    ("Geri Donen", "geri-donen"),
    ("Gerileme", "gerileme"),
    ("Gerilim", "gerilim"),
    ("Gizem", "gizem"),
    ("Gunluk Hayat", "gunluk-hayat"),
    ("Harem", "harem"),
    ("Hayatta Kalma", "hayatta-kalma"),
    ("Hayattan Kesitler", "hayattan-kesitler"),
    ("Hayvanlar", "hayvanlar"),
    ("Intikam", "intikam"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Karanlik", "karanlik"),
    ("Komedi", "komedi"),
    ("Korku", "korku"),
    ("Kule", "kule"),
    ("Macera", "macera"),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Meka", "meka"),
    ("Modern", "modern"),
    ("Modern Hayat", "modern-hayat"),
    ("Murim", "murim"),
    ("Muzik", "muzik"),
    ("Okul", "okul"),
    ("Okul Hayati", "okul-hayati"),
    ("Psikoloji", "psikoloji"),
    ("Psikolojik", "psikolojik"),
    ("Reenkarnasyon", "reenkarnasyon"),
    ("Romantik", "romantik"),
    ("Romantizm", "romantizm"),
    ("Sanal Gerceklik", "sanal-gerceklik"),
    ("Seinen", "seinen"),
    ("Seytan", "seytan"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Sihir", "sihir"),
    ("Sistem", "sistem"),
    ("Superkahraman", "superkahraman"),
    ("Supernatural", "supernatural"),
    ("Tarihi", "tarihi"),
    ("Trajedi", "trajedi"),
    ("Vampir", "vampir"),
    ("Video Oyunlari", "video-oyunlari"),
    ("Villain", "villain"),
    ("Yandere", "yandere"),
    ("Zindan", "zindan"),
];

const TAGS: &[(&str, &str)] = &[
    ("Hepsi", ""),
    ("Aksiyon", "aksiyon"),
    ("Asiri Guclu", "asiri-guclu"),
    ("Avci", "avci"),
    ("Buyu", "buyu"),
    ("Buyucu", "buyucu"),
    ("Buyulu", "buyulu"),
    ("Canavar", "canavar"),
    ("Dahi Mc", "dahi-mc"),
    ("Dogaustu", "dogaustu"),
    ("Dovus Sanatlari", "dovus-sanatlari"),
    ("Fantastik", "fantastik"),
    ("Fantazi", "fantazi"),
    ("Gunluk Hayat", "gunluk-hayat"),
    ("Harem", "harem"),
    ("Isekai", "isekai"),
    ("Komedi", "komedi"),
    ("Korku", "korku"),
    ("Manga", "manga"),
    ("Manga Turkce", "manga-turkce"),
    ("Manhwa", "manhwa"),
    ("Manhwa Turkce", "manhwa-turkce"),
    ("Okul Hayati", "okul-hayati"),
    ("Psikolojik", "psikolojik"),
    ("Reenkarnasyon", "reenkarnasyon"),
    ("Romantik", "romantik"),
    ("Seviye Atlama", "seviye-atlama"),
    ("Sistem", "sistem"),
    ("Supernatural", "supernatural"),
    ("Trajedi", "trajedi"),
    ("Zindan", "zindan"),
    ("Zombi", "zombi"),
];

const SORT: i32 = 0;
const TYPE: i32 = 1;
const STATUS: i32 = 2;
const GENRE: i32 = 3;
const TAG: i32 = 4;

pub struct Mangaportali {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Mangaportali {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_022_032_978_410_218_674,
                name: "Manga Portalı".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga Portalı ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn series_page(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        extra: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        if !query.is_empty() {
            pairs.push(("search", query));
        }
        pairs.push(("sort", sort));
        pairs.extend(extra.iter().copied().filter(|(_, value)| !value.is_empty()));
        let page_text = page.to_string();
        pairs.push(("page", &page_text));
        let url = format!("{BASE_URL}/api/series?{}", encode_pairs(&pairs));
        let response: PagedResponse<SeriesDto> = self.get_json(&url).await?;
        let has_next_page = response.has_next_page();
        Ok(MangasPage {
            mangas: response
                .items
                .into_iter()
                .map(SeriesDto::into_manga)
                .collect(),
            has_next_page,
        })
    }

    async fn chapters(&self, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{BASE_URL}/api/series/{slug}/chapters?pageSize={CHAPTER_PAGE_SIZE}&page={page}"
            );
            let response: PagedResponse<ChapterDto> = self.get_json(&url).await?;
            let has_next = response.has_next_page();
            chapters.extend(
                response
                    .items
                    .into_iter()
                    .filter(|chapter| !chapter.is_chapter_locked)
                    .map(|chapter| chapter.into_chapter(slug)),
            );
            page += 1;
            if !has_next {
                break;
            }
        }
        Ok(chapters)
    }
}

fn encode_pairs(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte <= 0x20 || byte >= 0x7f || QUERY_ENCODED.contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn selected_value(filters: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position && change.select_state.is_some())
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_default();
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[async_trait]
impl Source for Mangaportali {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select("Sıralama", SORTS),
            select("Tür", TYPES),
            select("Durum", STATUSES),
            select("Kategori", GENRES),
            select("Etiket", TAGS),
        ])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "", "popular", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_page(page, "", "updated", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selected_value(filters, SORT, SORTS);
        let kind = selected_value(filters, TYPE, TYPES);
        let status = selected_value(filters, STATUS, STATUSES);
        let genre = selected_value(filters, GENRE, GENRES);
        let tag = selected_value(filters, TAG, TAGS);
        self.series_page(
            page,
            query.trim(),
            &sort,
            &[
                ("type", kind.as_str()),
                ("status", status.as_str()),
                ("genre", genre.as_str()),
                ("tag", tag.as_str()),
            ],
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let url = format!("{BASE_URL}/api/series/{}", manga.url);
            let dto: SeriesDto = self.get_json(&url).await?;
            dto.into_manga()
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.chapters(&manga.url).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/api/chapters/{}", chapter.url);
        let response: ChapterPagesResponse = self.get_json(&url).await?;
        let mut pages = response.pages;
        pages.sort_by_key(|page| page.index);
        let reader = chapter_url(chapter);
        let site = url::Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("url: {error}")))?;
        let mut out = Vec::with_capacity(pages.len());
        for (index, page) in pages.into_iter().enumerate() {
            let image = site
                .join(&page.image_url)
                .map_err(|error| SourceError::Other(format!("url: {error}")))?;
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: reader.clone(),
                image_url: Some(image.into()),
                music_key: None,
            });
        }
        Ok(out)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page without image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch(&self.image_url(page).await?).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

fn chapter_url(chapter: &SChapter) -> String {
    let series = chapter
        .memo
        .get("series")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let slug = chapter
        .memo
        .get("slug")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    format!("{BASE_URL}/reader/{series}/{slug}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_queries_skip_blank_filters_and_encode_values() {
        let pairs = [
            ("search", "a b"),
            ("sort", "new"),
            ("tag", ""),
            ("page", "2"),
        ];
        let kept: Vec<(&str, &str)> = pairs
            .iter()
            .copied()
            .filter(|(_, value)| !value.is_empty())
            .collect();
        assert_eq!(encode_pairs(&kept), "search=a%20b&sort=new&page=2");
    }

    #[test]
    fn reader_urls_come_from_the_chapter_memo() {
        let mut chapter = SChapter {
            url: "c1".to_owned(),
            name: String::new(),
            date_upload: 0,
            chapter_number: 1.0,
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        };
        chapter.memo.insert("series".to_owned(), "one-piece".into());
        chapter.memo.insert("slug".to_owned(), "1".into());
        assert_eq!(
            chapter_url(&chapter),
            "https://www.mangaportali.com/reader/one-piece/1"
        );
    }
}
