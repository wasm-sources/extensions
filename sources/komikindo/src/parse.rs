use ext_common::api::{
    ContentRating, ExternalLink, ExtraInfo, MangaRating, MangaStats, MangasPage, Page, ReadingMode,
    SChapter, SManga, SourceError,
};
use ext_common::metadata::{
    chapter_number_string, comic_type_language, parse_trackers, rating_from_scale,
};
use scraper::{ElementRef, Html, Node};
use url::Url;

use crate::date::parse_chapter_date;
use crate::html::{
    abs_url, direct_child_elements, img_attr, jsoup_text, own_text, parse_selector, strip_domain,
};
use crate::markdown::build_description;

const GENRE_LABELS: &[&str] = &["Grafis:", "Tema:", "Konten:", "Jenis Komik:"];
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilterGroup {
    pub name: String,
    pub param: String,
    pub options: Vec<(String, String)>,
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let sel_post = parse_selector("div.animepost")?;
    let sel_link = parse_selector("div.animposx > a, h3 > a")?;
    let sel_title = parse_selector(".tt, h3")?;
    let sel_img = parse_selector("img")?;
    let sel_next = parse_selector("a.next.page-numbers")?;

    let mut mangas = Vec::new();
    for element in doc.select(&sel_post) {
        let link = element
            .select(&sel_link)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let title_el = element
            .select(&sel_title)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = element
            .select(&sel_img)
            .next()
            .map(|img| cover_url(base, img));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title_el)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&sel_next).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn cover_url(base: &Url, img: ElementRef<'_>) -> String {
    let raw = img_attr(base, img);
    let base_img = raw.split('?').next().unwrap_or(&raw);
    strip_cover_size(base_img)
}

fn strip_cover_size(url: &str) -> String {
    let Some((stem, ext)) = url.rsplit_once('.') else {
        return url.to_owned();
    };
    if ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return url.to_owned();
    }
    let Some((prefix, dims)) = stem.rsplit_once('-') else {
        return url.to_owned();
    };
    let Some((w, h)) = dims.split_once('x') else {
        return url.to_owned();
    };
    let is_match = (w == "236" && !h.is_empty() && h.bytes().all(|b| b.is_ascii_digit()))
        || (h == "319" && !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()));
    if is_match {
        format!("{prefix}.{ext}")
    } else {
        url.to_owned()
    }
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let sel_title = parse_selector("h1.entry-title")?;
    let sel_thumb = parse_selector(".thumb img, .ks-cover img")?;
    let sel_desc_p = parse_selector("div.desc > .entry-content-single p")?;
    let sel_sinopsis_p = parse_selector("#sinopsis > p")?;

    let raw_title = doc
        .select(&sel_title)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
    let title = raw_title
        .strip_prefix("Komik")
        .unwrap_or(&raw_title)
        .trim()
        .to_owned();

    let thumbnail_url = doc
        .select(&sel_thumb)
        .next()
        .map(|img| cover_url(base, img));
    let author = extract_info(doc, &["Author", "Pengarang"])?;
    let artist = extract_info(doc, &["Artis", "Ilustrator"])?;
    let genres = extract_genres(doc)?;
    let genre = Some(genres.join(", "));
    let manga_status = parse_status(extract_info(doc, &["Status"])?.as_deref());

    let raw_desc = doc
        .select(&sel_desc_p)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned_desc = raw_desc
        .split_once("bercerita tentang ")
        .map_or(raw_desc.as_str(), |(_, after)| after);
    let alt_raw = extract_info(doc, &["Judul Alternatif"])?;
    let alt_titles: Vec<String> = alt_raw.as_deref().map_or_default(|raw| {
        raw.split(", ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    });
    let sinopsis = doc
        .select(&sel_sinopsis_p)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let desc_text = if cleaned_desc.trim().is_empty() {
        sinopsis.as_str()
    } else {
        cleaned_desc
    };
    let description = build_description(Some(desc_text), alt_raw.as_deref(), "Judul Alternatif");

    let (external_links, extra_info, rating, content_rating, stats, reading_mode) =
        parse_extended_details(doc, base)?;
    let trackers = parse_trackers(external_links.iter().map(|link| link.url.as_str()));
    let original_language = extract_info(doc, &["Jenis Komik"])?
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);

    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        artist,
        genre,
        genres,
        status: manga_status,
        description,
        initialized: true,
        alt_titles,
        original_language,
        content_rating,
        rating,
        external_links,
        extra_info,
        trackers,
        stats,
        reading_mode,
        ..SManga::default()
    })
}

type ExtendedDetails = (
    Vec<ExternalLink>,
    Vec<ExtraInfo>,
    Option<MangaRating>,
    Option<ContentRating>,
    MangaStats,
    Option<ReadingMode>,
);

fn parse_extended_details(doc: &Html, base: &Url) -> Result<ExtendedDetails, SourceError> {
    let sel_links = parse_selector(".ks-facts .name a")?;
    let sel_age = parse_selector(".ks-date")?;
    let sel_rating = parse_selector("[itemprop=ratingValue], .ks-kicker strong")?;
    let sel_dir = parse_selector(".ks-direction")?;

    let external_links: Vec<ExternalLink> = doc
        .select(&sel_links)
        .map(|a| ExternalLink {
            label: jsoup_text(a),
            url: abs_url(base, a, "href"),
            language: None,
        })
        .collect();

    let age: String = doc
        .select(&sel_age)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let content_rating = if age.contains("18 Tahun") {
        Some(ContentRating::Adults)
    } else if age.contains("Semua umur") {
        Some(ContentRating::Everyone)
    } else {
        None
    };

    let rating = doc.select(&sel_rating).next().and_then(parse_rating);

    let mut extra_info = Vec::new();
    for label in ["Rilis", "Serialisasi"] {
        if let Some(value) = extract_info(doc, &[label])? {
            extra_info.push(ExtraInfo {
                label: label.to_owned(),
                value,
            });
        }
    }

    let views = extract_info(doc, &["Jumlah Pembaca"])?
        .as_deref()
        .and_then(parse_indonesian_count);
    let stats = MangaStats {
        views,
        likes: None,
        followers: None,
    };

    let dir_text: String = doc
        .select(&sel_dir)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let reading_mode = dir_text
        .contains("dari kanan ke kiri")
        .then_some(ReadingMode::RightToLeft);

    Ok((
        external_links,
        extra_info,
        rating,
        content_rating,
        stats,
        reading_mode,
    ))
}

fn parse_rating(element: ElementRef<'_>) -> Option<MangaRating> {
    let value = jsoup_text(element).parse::<f64>().ok()?;
    let votes = element
        .attr("title")
        .and_then(|title| title.split(' ').next())
        .and_then(|token| token.parse::<i32>().ok());
    #[expect(clippy::float_cmp, reason = "site displays literal 7 when unrated")]
    if value == 7.0 && votes.is_none() {
        return None;
    }
    rating_from_scale(value, 10.0, votes)
}

fn parse_indonesian_count(raw: &str) -> Option<i64> {
    let normalized = raw.replace("rb", "K").replace("jt", "M");
    let mut parts = normalized.split_whitespace();
    let num_part = parts.next()?;
    let suffix = parts.next().unwrap_or("");
    let combined = format!("{num_part}{suffix}");
    let (digits, mult) = if let Some(n) = combined
        .strip_suffix('K')
        .or_else(|| combined.strip_suffix('k'))
    {
        (n, 1_000.0)
    } else if let Some(n) = combined
        .strip_suffix('M')
        .or_else(|| combined.strip_suffix('m'))
    {
        (n, 1_000_000.0)
    } else if let Some(n) = combined
        .strip_suffix('B')
        .or_else(|| combined.strip_suffix('b'))
    {
        (n, 1_000_000_000.0)
    } else {
        (num_part, 1.0)
    };
    let clean = digits.replace(',', "");
    let value = clean.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "parsed view count fits in i64"
    )]
    Some((value * mult).round() as i64)
}

fn extract_info(doc: &Html, labels: &[&str]) -> Result<Option<String>, SourceError> {
    let sel_spans = parse_selector(".spe > span, .ks-facts > span")?;
    let spans: Vec<ElementRef<'_>> = doc.select(&sel_spans).collect();
    let matched = labels.iter().find_map(|label| {
        let needle = label.to_lowercase();
        spans.iter().copied().find(|span| {
            direct_child_elements(*span, "b").any(|b| own_text(b).to_lowercase().contains(&needle))
        })
    });
    Ok(matched.and_then(|span| {
        let text = jsoup_text(span);
        let after = text
            .split_once(':')
            .map_or(text.as_str(), |(_, rest)| rest)
            .trim();
        (!after.is_empty()).then(|| after.to_owned())
    }))
}

fn extract_genres(doc: &Html) -> Result<Vec<String>, SourceError> {
    let sel_links = parse_selector(".genre-info a, .ks-genres a, span a")?;
    let genres: Vec<String> = doc
        .select(&sel_links)
        .filter(|a| is_genre_link(*a))
        .map(jsoup_text)
        .collect();
    Ok(genres)
}

fn is_genre_link(link: ElementRef<'_>) -> bool {
    for ancestor in link.ancestors().filter_map(ElementRef::wrap) {
        let el = ancestor.value();
        if el.classes().any(|c| c == "genre-info" || c == "ks-genres") {
            return true;
        }
        if el.name() == "span"
            && direct_child_elements(ancestor, "b").any(|b| {
                let text = own_text(b);
                GENRE_LABELS.iter().any(|prefix| text.starts_with(prefix))
            })
        {
            return true;
        }
    }
    false
}

#[must_use]
pub(crate) fn parse_status(raw: Option<&str>) -> i32 {
    let Some(value) = raw else {
        return STATUS_UNKNOWN;
    };
    let lower = value.to_lowercase();
    if lower.contains("berjalan") || lower.contains("ongoing") {
        STATUS_ONGOING
    } else if lower.contains("tamat") || lower.contains("completed") {
        STATUS_COMPLETED
    } else if lower.contains("hiatus") {
        STATUS_ON_HIATUS
    } else {
        STATUS_UNKNOWN
    }
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let sel_items = parse_selector("#chapter_list li")?;
    let sel_link = parse_selector(".lchx a")?;
    let sel_date = parse_selector(".dt a")?;
    let sel_chapter = parse_selector("chapter")?;

    let mut chapters = Vec::new();
    for element in doc.select(&sel_items) {
        let link = element
            .select(&sel_link)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date_upload = element
            .select(&sel_date)
            .next()
            .map_or(0, |el| parse_chapter_date(&jsoup_text(el), now_ms));
        let number = link
            .select(&sel_chapter)
            .next()
            .and_then(|el| jsoup_text(el).parse::<f64>().ok())
            .map(chapter_number_string);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: text_without_small(link),
            date_upload,
            number,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn text_without_small(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    collect_text_excluding_small(el, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_text_excluding_small(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => out.push_str(text),
            Node::Element(tag) if tag.name() != "small" => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    collect_text_excluding_small(child_el, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

pub(crate) fn parse_pages(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let sel_div = parse_selector("div")?;
    let mut pages = Vec::new();
    for div in doc.select(&sel_div) {
        let has_chapter_img = direct_child_elements(div, "img")
            .any(|img| img.attr("alt").is_some_and(|alt| alt.contains("Chapter")));
        if !has_chapter_img {
            continue;
        }
        for img in direct_child_elements(div, "img") {
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(img_attr(base, img)),
                music_key: None,
            });
        }
    }
    Ok(pages)
}

pub(crate) fn parse_filter_groups(doc: &Html) -> Result<Vec<FilterGroup>, SourceError> {
    let sel_group = parse_selector("form.filters div.filter.dropdown")?;
    let sel_input = parse_selector("input")?;
    let sel_li = parse_selector("li")?;
    let sel_button = parse_selector("button")?;

    let mut groups = Vec::new();
    for group in doc.select(&sel_group) {
        let Some(first_input) = group.select(&sel_input).next() else {
            continue;
        };
        let param = first_input.attr("name").unwrap_or_default().to_owned();
        let options = group
            .select(&sel_li)
            .filter(|li| direct_child_elements(*li, "input").next().is_some())
            .filter_map(|li| {
                let input = li.select(&sel_input).next()?;
                let value = input.attr("value").unwrap_or_default().to_owned();
                Some((jsoup_text(li), value))
            })
            .collect();
        let name = group
            .select(&sel_button)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing filter button".to_owned()))?;
        groups.push(FilterGroup {
            name,
            param,
            options,
        });
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping_handles_indonesian_and_english() {
        assert_eq!(parse_status(Some("Berjalan")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Ongoing")), STATUS_ONGOING);
        assert_eq!(parse_status(Some("Tamat")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Completed")), STATUS_COMPLETED);
        assert_eq!(parse_status(Some("Hiatus")), STATUS_ON_HIATUS);
        assert_eq!(parse_status(Some("Other")), STATUS_UNKNOWN);
        assert_eq!(parse_status(None), STATUS_UNKNOWN);
    }

    #[test]
    fn details_preserves_genre_order_and_strips_prefixes() -> Result<(), Box<dyn std::error::Error>>
    {
        let html = Html::parse_document(
            r#"
            <h1 class="entry-title">Komik Solo Leveling</h1>
            <div class="thumb"><img src="https://komikindo.ch/cover.jpg?resize=200"></div>
            <div class="infox">
              <div class="spe">
                <span><b>Judul Alternatif:</b> Alt A, Alt B</span>
                <span><b>Status:</b> Tamat</span>
                <span><b>Pengarang:</b> Author X</span>
                <span><b>Ilustrator:</b> Artist Y</span>
                <span><b>Grafis:</b> <a href="/g/1">Shounen</a></span>
                <span><b>Tema:</b> <a href="/t/1">Magic</a></span>
                <span><b>Other:</b> <a href="/o/1">Ignored</a></span>
              </div>
              <div class="genre-info">
                <a href="/a">Action</a>
                <a href="/b">Fantasy</a>
              </div>
            </div>
            <div class="desc">
              <div class="entry-content-single">
                <p>Komik ini bercerita tentang Dunia monster.</p>
              </div>
            </div>
            "#,
        );
        let base = Url::parse("https://komikindo.ch/komik/solo-leveling/")?;
        let details = parse_details(&html, &base)?;
        assert_eq!(details.title.as_deref(), Some("Solo Leveling"));
        assert_eq!(
            details.thumbnail_url.as_deref(),
            Some("https://komikindo.ch/cover.jpg")
        );
        assert_eq!(details.author.as_deref(), Some("Author X"));
        assert_eq!(details.artist.as_deref(), Some("Artist Y"));
        assert_eq!(
            details.genre.as_deref(),
            Some("Shounen, Magic, Action, Fantasy")
        );
        assert_eq!(details.status, STATUS_COMPLETED);
        assert_eq!(
            details.description.as_deref(),
            Some("Dunia monster.\n\n**Judul Alternatif:**\n- Alt A\n- Alt B")
        );
        Ok(())
    }

    #[test]
    fn pages_selects_direct_imgs_of_chapter_container() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <div><img src="https://cdn.example/banner.jpg" alt="Banner"></div>
            <div class="chapter-image">
              <img src="https://cdn.example/1.jpg" alt="Solo Leveling Chapter 1">
              <img data-lazy-src="https://cdn.example/2.jpg" src="https://cdn.example/placeholder.jpg" alt="Page 2">
            </div>
            "#,
        );
        let base = Url::parse("https://komikindo.ch/solo-leveling-chapter-1/")?;
        let pages = parse_pages(&html, &base)?;
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages
                .first()
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/1.jpg")
        );
        assert_eq!(
            pages
                .get(1)
                .expect("expected test fixture entry")
                .image_url
                .as_deref(),
            Some("https://cdn.example/2.jpg")
        );
        Ok(())
    }

    #[test]
    fn filter_groups_parses_checkbox_and_select_groups() -> Result<(), Box<dyn std::error::Error>> {
        let html = Html::parse_document(
            r#"
            <form class="filters">
              <div class="filter dropdown">
                <button>Genre <span>All</span></button>
                <ul>
                  <li><input type="checkbox" name="genre[]" value="action"> Action</li>
                  <li><input type="checkbox" name="genre[]" value="drama"> Drama</li>
                </ul>
              </div>
              <div class="filter dropdown">
                <button>Order</button>
                <ul>
                  <li><input type="radio" name="order" value=""> Default</li>
                  <li><input type="radio" name="order" value="popular"> Popular</li>
                </ul>
              </div>
            </form>
            "#,
        );
        let groups = parse_filter_groups(&html)?;
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups.first().expect("expected test fixture entry").name,
            "Genre"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").param,
            "genre[]"
        );
        assert_eq!(
            groups.first().expect("expected test fixture entry").options,
            vec![
                ("Action".to_owned(), "action".to_owned()),
                ("Drama".to_owned(), "drama".to_owned()),
            ]
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").name,
            "Order"
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").param,
            "order"
        );
        assert_eq!(
            groups.get(1).expect("expected test fixture entry").options,
            vec![
                ("Default".to_owned(), String::new()),
                ("Popular".to_owned(), "popular".to_owned()),
            ]
        );
        Ok(())
    }
}
