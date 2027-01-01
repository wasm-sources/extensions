#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{DateTime, Months, Utc};
use ext_common::api::{
    ExtraInfo, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://gafeland.com";
const SOURCE_ID: i64 = 3_266_930_735_690_843_593;

const GENRES: &[(&str, &str)] = &[
    ("Tüm Türler", ""),
    ("Adaptasyon", "adaptasyon"),
    ("Aksiyon", "aksiyon"),
    ("Baba-kız serisi", "baba-kiz-serisi"),
    ("BilimKurgu", "bilimkurgu"),
    ("Büyü", "buyu"),
    ("Çocukluk aşkı", "cocukluk-aski"),
    ("Çok yakında", "yakinda"),
    ("Doğaüstü", "dogaustu"),
    ("Dövüş sanatları", "dovus-sanatlari"),
    ("Dram", "dram"),
    ("Drama", "drama"),
    ("Fantastik", "fantastik"),
    ("Fantezi", "fantezi"),
    ("Gerilim", "gerilim"),
    ("Gizem", "gizem"),
    ("Hayatta kalma", "hayatta-kalma"),
    ("Hayattan kesitler", "hayattan-kesitler"),
    ("İsekai", "isekai"),
    ("Komedi", "komedi"),
    ("Comedy", "comedy"),
    ("Macera", "macera"),
    ("Modern", "modern"),
    ("Murim", "murim"),
    ("Okul hayatı", "okul-hayati"),
    ("Oneshot", "oneshot"),
    ("Psikolojik", "psikolojik"),
    ("Reenkarnasyon", "reenkarnasyon"),
    ("Reverse Harem", "reverse-harem"),
    ("Romantik", "romantik"),
    ("Romantizm", "romantizm"),
    ("Sahte Evlilik", "sahte-evlilik"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Shoujo", "shoujo"),
    ("Shouju", "shouju"),
    ("Sistem", "sistem"),
    ("Slice of Life", "slice-of-life"),
    ("Tarihî", "tarihi"),
    ("Ters Harem", "ters-harem"),
    ("Trajedi", "trajedi"),
    ("Webtoon", "webtoon"),
    ("Zamanda Yolculuk", "zamanda-yolculuk"),
    ("Zindan / Kule", "zindan"),
];

static REL_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s+(saniye|dakika|saat|gün|hafta|ay|yıl)").ok());

fn sel(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|err| SourceError::Other(format!("selector {s}: {err}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| base.join(v).ok())
        .map_or_default(String::from)
}

fn url_without_domain(abs: &str) -> String {
    Url::parse(abs).map_or_else(
        |_| abs.to_owned(),
        |u| {
            let mut out = u.path().to_owned();
            if let Some(q) = u.query() {
                out.push('?');
                out.push_str(q);
            }
            out
        },
    )
}

fn cover_from_img(base: &Url, img: ElementRef<'_>) -> String {
    let srcset = img
        .value()
        .attr("data-srcset")
        .or_else(|| img.value().attr("srcset"))
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if let Some(ss) = srcset {
        let last = ss.rsplit_once(", ").map_or(ss, |(_, r)| r);
        let url = last.split(' ').next().unwrap_or(last);
        if !url.is_empty() {
            return url.to_owned();
        }
    }
    if let Some(ds) = img
        .value()
        .attr("data-src")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return ds.to_owned();
    }
    abs_url(base, img, "src")
}

fn parse_relative_date(raw: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Some(re) = REL_DATE_RE.as_ref() else {
        return 0;
    };
    let Some(caps) = re.captures(text) else {
        return 0;
    };
    let Ok(amount) = caps[1].parse::<i64>() else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    match &caps[2] {
        "saniye" => now_ms - amount * 1_000,
        "dakika" => now_ms - amount * 60_000,
        "saat" => now_ms - amount * 3_600_000,
        "gün" => now_ms - amount * 86_400_000,
        "hafta" => now_ms - amount * 604_800_000,
        "ay" => u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
            .map_or(0, |dt| dt.timestamp_millis()),
        _ => u32::try_from(amount * 12)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
            .map_or(0, |dt| dt.timestamp_millis()),
    }
}

fn info_value(info: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let div_sel = sel("div")?;
    let span_sel = sel("span")?;
    let strong_sel = sel("strong")?;
    for div in info.select(&div_sel) {
        let has_label = div
            .select(&span_sel)
            .any(|s| s.parent().map(|p| p.id()) == Some(div.id()) && jsoup_text(s).contains(label));
        if !has_label {
            continue;
        }
        if let Some(strong) = div
            .select(&strong_sel)
            .find(|s| s.parent().map(|p| p.id()) == Some(div.id()))
        {
            let val = jsoup_text(strong);
            if !val.is_empty() && val != "Belirtilmedi" && val != "—" {
                return Ok(Some(val));
            }
        }
    }
    Ok(None)
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some("Devam Ediyor" | "Yeni Başladı" | "Güncel") => 1,
        Some("Tamamlandı") => 2,
        Some("Ara Verildi" | "Sezon Finali") => 6,
        Some("Bırakıldı") => 5,
        _ => 0,
    }
}

fn digits_count(el: ElementRef<'_>) -> Option<i64> {
    let digits: String = jsoup_text(el)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse::<i64>().ok()
}

struct InfoTab {
    author: Option<String>,
    artist: Option<String>,
    extra_info: Vec<ExtraInfo>,
}

fn parse_info_tab(doc: &Html) -> Result<InfoTab, SourceError> {
    let info = doc.select(&sel("#ymkSeriesTab-info")?).next();
    let author = info
        .map(|el| info_value(el, "Yazar"))
        .transpose()?
        .flatten();
    let artist = info
        .map(|el| info_value(el, "Çizer"))
        .transpose()?
        .flatten();
    let year = info
        .map(|el| info_value(el, "Yayın Yılı"))
        .transpose()?
        .flatten()
        .map(|y| y.split(" •").next().unwrap_or(&y).trim().to_owned())
        .filter(|y| !y.is_empty());
    let fansub = info
        .map(|el| info_value(el, "Fansub"))
        .transpose()?
        .flatten()
        .map(|f| f.strip_suffix(" →").unwrap_or(&f).trim().to_owned())
        .filter(|f| !f.is_empty());
    let mut extra_info = Vec::new();
    if let Some(value) = year {
        extra_info.push(ExtraInfo {
            label: "Yayın Yılı".to_owned(),
            value,
        });
    }
    if let Some(value) = fansub {
        extra_info.push(ExtraInfo {
            label: "Fansub".to_owned(),
            value,
        });
    }
    Ok(InfoTab {
        author,
        artist,
        extra_info,
    })
}

fn parse_status_text(doc: &Html) -> Result<Option<String>, SourceError> {
    let label_sel = sel(".ymk-qm-label")?;
    let val_sel = sel(".ymk-qm-value")?;
    for item in doc.select(&sel(".ymk-qm-item")?) {
        if item
            .select(&label_sel)
            .any(|l| jsoup_text(l).contains("Durum"))
        {
            return Ok(item.select(&val_sel).next().map(jsoup_text));
        }
    }
    Ok(None)
}

fn parse_manga(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let hero = doc
        .select(&sel(".ymk-series-hero-card")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing hero card".to_owned()))?;
    let h1 = hero
        .select(&sel("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let title = jsoup_text(h1);
    let badges = h1.prev_sibling_element();
    let span_sel = sel("span")?;
    let star_sel = sel("i.fa-star")?;
    let kind = badges
        .and_then(|b| b.select(&span_sel).next())
        .map(jsoup_text)
        .filter(|s| !s.is_empty());
    let rating = badges
        .and_then(|b| {
            b.select(&span_sel)
                .find(|s| s.select(&star_sel).next().is_some())
        })
        .and_then(|s| jsoup_text(s).replace(',', ".").parse::<f64>().ok())
        .and_then(|v| rating_from_scale(v, 10.0, None));
    let thumbnail_url = hero
        .select(&sel("img.ymk-card-poster-img")?)
        .next()
        .map(|img| cover_from_img(base, img));
    let InfoTab {
        author,
        artist,
        extra_info,
    } = parse_info_tab(doc)?;
    let globe_sel = sel("i.fa-globe")?;
    let alt_titles: Vec<String> = hero
        .select(&sel("h1 + div")?)
        .find(|d| d.select(&globe_sel).next().is_some())
        .map(jsoup_text)
        .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case(title.trim()))
        .into_iter()
        .collect();
    let status_text = parse_status_text(doc)?;
    let mut genres: Vec<String> = Vec::new();
    if let Some(ref k) = kind {
        genres.push(k.clone());
    }
    for g in doc
        .select(&sel(".ymk-series-genre-pill span")?)
        .map(jsoup_text)
        .filter(|g| !g.is_empty())
    {
        if !genres.contains(&g) {
            genres.push(g);
        }
    }
    let mut md = MarkdownDescription::default();
    if let Some(syn) = doc.select(&sel(".ymk-series-synopsis-content")?).next() {
        md.description_html(&syn.inner_html(), base.as_str(), false);
    }
    let views = doc
        .select(&sel("#ymkSeriesTotalViewsBadge")?)
        .next()
        .and_then(digits_count);
    let followers = doc
        .select(&sel("#ymkFollowCount")?)
        .next()
        .and_then(digits_count);
    let genre_joined = genres.join(", ");
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        artist,
        status: parse_status(status_text.as_deref()),
        original_language: kind
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned),
        rating,
        genre: (!genre_joined.is_empty()).then_some(genre_joined),
        genres,
        extra_info,
        stats: MangaStats {
            views,
            likes: None,
            followers,
        },
        description: md.build(),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel("#ymkSeriesChapterListContainer a.ymk-chapter-item")?;
    let label_sel = sel(".ymk-ch-num-label")?;
    let title_sel = sel(".ymk-ch-read-pill + span")?;
    let mut out = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(label) = item.select(&label_sel).next() else {
            continue;
        };
        let label_text = jsoup_text(label);
        let title_opt = item
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .map(|t| t.strip_prefix("— ").unwrap_or(&t).trim().to_owned())
            .filter(|t| !t.is_empty());
        let name = match title_opt {
            Some(ref t) if !label_text.contains(t.as_str()) => format!("{label_text} - {t}"),
            _ => label_text,
        };
        let parsed_num = item
            .value()
            .attr("data-ch-num")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = parsed_num.map_or(-1.0_f32, |v| v as f32);
        let date_text = label
            .parent()
            .and_then(ElementRef::wrap)
            .and_then(|p| p.next_siblings().find_map(ElementRef::wrap))
            .map(jsoup_text);
        out.push(SChapter {
            url: url_without_domain(&abs_url(base, item, "href")),
            name,
            chapter_number,
            number: parsed_num.map(chapter_number_string),
            date_upload: parse_relative_date(date_text.as_deref(), now_ms),
            ..SChapter::default()
        });
    }
    Ok(out)
}

pub struct Gafeland {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Gafeland {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "gafeland".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("gafeland ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&resp.url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    async fn archive(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut page_url = url.clone();
        if page > 1 {
            page_url
                .query_pairs_mut()
                .append_pair("pg", &page.to_string());
        }
        let (doc, base) = self.get_doc(page_url.as_str()).await?;
        let card_sel = sel("article.ymk-card-view")?;
        let link_sel = sel("a.ymk-card-title-link")?;
        let img_sel = sel("img.ymk-card-poster-img")?;
        let next_sel = sel("a.next.page-numbers")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let Some(link) = card.select(&link_sel).next() else {
                continue;
            };
            let manga_url = url_without_domain(&abs_url(&base, link, "href"));
            if !seen.insert(manga_url.clone()) {
                continue;
            }
            let thumbnail_url = card
                .select(&img_sel)
                .next()
                .map(|img| cover_from_img(&base, img));
            mangas.push(SManga {
                url: manga_url,
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }
}

#[async_trait]
impl Source for Gafeland {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/siralamalar/?rank_tab=views"))
            .await?;
        let row_sel = sel("li.ymk-rank-row")?;
        let link_sel = sel("h2 a")?;
        let img_sel = sel("a.ymk-rank-cover img")?;
        let mut mangas = Vec::new();
        let fmt_sel = sel(".ymk-rank-format")?;
        for row in doc.select(&row_sel) {
            if row.select(&fmt_sel).next().map(jsoup_text).as_deref() == Some("Novel") {
                continue;
            }
            let Some(link) = row.select(&link_sel).next() else {
                continue;
            };
            let thumbnail_url = row
                .select(&img_sel)
                .next()
                .map(|img| cover_from_img(&base, img));
            mangas.push(SManga {
                url: url_without_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/manga/"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        self.archive(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = filters
            .iter()
            .rev()
            .find(|c| c.position == 1)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|i| GENRES.get(i))
            .map_or("", |(_, val)| *val);
        let trimmed = query.trim();
        let url = if !trimmed.is_empty() {
            let mut u = Url::parse(&format!("{BASE_URL}/"))
                .map_err(|err| SourceError::Other(err.to_string()))?;
            u.query_pairs_mut().append_pair("s", trimmed);
            u
        } else if !genre.is_empty() {
            Url::parse(&format!("{BASE_URL}/genres/{genre}/"))
                .map_err(|err| SourceError::Other(err.to_string()))?
        } else {
            Url::parse(&format!("{BASE_URL}/manga/"))
                .map_err(|err| SourceError::Other(err.to_string()))?
        };
        self.archive(&url, page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Arama metni türü yok sayar".to_owned(),
            },
            Filter::Select {
                name: "Tür".to_owned(),
                values: GENRES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
        ])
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

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let updated = parse_manga(&doc, &base, &manga.url)?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE_URL}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}{}", c.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let img_sel = sel("#ymkReaderPages img.ymk-chapter-img")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(i, img)| {
                let image_url = img
                    .value()
                    .attr("data-src")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map_or_else(|| abs_url(&base, img, "src"), str::to_owned);
                Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
