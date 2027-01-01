use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::{Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use url::{Position, Url};

use crate::sites::{Quirk, Site};

#[expect(
    clippy::expect_used,
    reason = "The regular expression is a fixed literal"
)]
static CHAPTER_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Chapter(?-u:\s)+([0-9]+(?:\.[0-9]+)?)").expect("chapter number regex")
});
#[expect(
    clippy::expect_used,
    reason = "The regular expression is a fixed literal"
)]
static KAIJI_CHAPTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/manga/(.+)-chapter-([0-9]+)/?$").expect("Kaiji chapter regex"));
#[expect(
    clippy::expect_used,
    reason = "The regular expression is a fixed literal"
)]
static MAID_SAMA_SPECIAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Oneshot Special ([0-9]+)").expect("Maid Sama special regex"));

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn document_base(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let url = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid response URL: {error}")))?;
    let base = doc
        .select(&selector("base[href]")?)
        .filter_map(|element| element.attr("href"))
        .find_map(|href| url.join(href).ok());
    Ok(base.unwrap_or(url))
}

fn absolute_attr(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<Url> {
    let value = element.attr(attr)?.trim();
    (!value.is_empty()).then_some(())?;
    base.join(value).ok()
}

fn text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(value) => raw.push_str(value),
            Node::Element(value) if value.name() == "br" => raw.push(' '),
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

fn meta_content(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&selector(css)?)
        .next()
        .map(|element| element.attr("content").unwrap_or_default().to_owned()))
}

pub(crate) fn parse_details(
    doc: &Html,
    site: &Site,
    mut manga: SManga,
) -> Result<SManga, SourceError> {
    manga.initialized = true;
    manga.thumbnail_url = meta_content(doc, "meta[property='og:image']")?;
    manga.description = meta_content(doc, "meta[property='og:description']")?;
    if site.quirks.contains(&Quirk::OnePunchManDetails) {
        manga.author = Some("ONE".to_owned());
        manga.artist = Some("Murata Yusuke".to_owned());
        manga.status = 1;
        manga.genre = Some("Action, Comedy, Superhero, Seinen".to_owned());
        manga.description = Some("One-Punch Man is a superhero who has trained so hard that his hair has fallen out, and who can overcome any enemy with one punch.".to_owned());
    }
    if site.quirks.contains(&Quirk::ExiledHeavyKnightDescription) {
        let paragraphs = selector(".right-content > p.wp-block-paragraph")?;
        let strong = selector("strong")?;
        manga.description = Some(
            doc.select(&paragraphs)
                .filter(|paragraph| paragraph.select(&strong).next().is_none())
                .map(text)
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
    }
    Ok(manga)
}

fn kaiji_number(url: &str) -> Option<f32> {
    let captures = KAIJI_CHAPTER.captures(url)?;
    let number: f32 = captures.get(2)?.as_str().parse().ok()?;
    if number == 0.0 {
        return Some(0.0);
    }
    let offset = match captures.get(1)?.as_str() {
        "tobaku-mokushiroku-kaiji" => 0.0,
        "tobaku-hakairoku-kaiji" => 38.0,
        "tobaku-datenroku-kaiji" => 172.0,
        "kaiji" => 303.0,
        _ => return Some(-1.0),
    };
    Some(offset + number)
}

fn captured_number(regex: &Regex, name: &str) -> Option<f32> {
    regex.captures(name)?.get(1)?.as_str().parse().ok()
}

fn chapter_number(site: &Site, name: &str, url: &str) -> f32 {
    if site.quirks.contains(&Quirk::KaijiArcOffsets)
        && let Some(number) = kaiji_number(url)
    {
        return number;
    }
    if site.quirks.contains(&Quirk::MaidSamaSpecialNumbers)
        && let Some(number) = captured_number(&MAID_SAMA_SPECIAL, name)
    {
        return 86.0 + number / 100.0;
    }
    captured_number(&CHAPTER_NUMBER, name).unwrap_or(-1.0)
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    site: &Site,
) -> Result<Vec<SChapter>, SourceError> {
    let list = selector(&site.chapter_list_selector)?;
    let span = site
        .quirks
        .contains(&Quirk::ChapterNameFromSpan)
        .then(|| selector("span"))
        .transpose()?;
    doc.select(&list)
        .map(|element| {
            let name_element = match &span {
                Some(span) => element.select(span).next().ok_or_else(|| {
                    SourceError::Other("chapter link is missing its title span".to_owned())
                })?,
                None => element,
            };
            let name = text(name_element);
            let url = absolute_attr(base, element, "href")
                .map_or_else(String::new, |url| url[Position::BeforePath..].to_owned());
            Ok(SChapter {
                chapter_number: chapter_number(site, &name, &url),
                url,
                name,
                ..SChapter::default()
            })
        })
        .collect()
}

fn image_url(base: &Url, image: ElementRef<'_>) -> Option<String> {
    let srcset = image
        .attr("srcset")
        .and_then(|value| value.split([',', ' ']).next())
        .map(str::trim);
    [image.attr("data-src"), image.attr("data-lazy-src"), srcset]
        .into_iter()
        .flatten()
        .find(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| absolute_attr(base, image, "src").map(Into::into))
}

pub(crate) fn parse_pages(
    doc: &Html,
    base: &Url,
    site: &Site,
    site_host: &str,
) -> Result<Vec<Page>, SourceError> {
    let images = selector(".entry-content img, .post-single-content img")?;
    let domain = site_host
        .split_once('.')
        .map_or(site_host, |(_, rest)| rest);
    let allowed_hosts = ["blogger.googleusercontent.com", "bp.blogspot.com", domain]
        .into_iter()
        .chain(site.image_hosts.iter().map(String::as_str));
    let mut seen = HashSet::new();
    Ok(doc
        .select(&images)
        .filter_map(|image| image_url(base, image))
        .filter(|url| {
            url.starts_with("http")
                && !url.contains("cropped-")
                && allowed_hosts.clone().any(|host| url.contains(host))
                && seen.insert(url.clone())
        })
        .enumerate()
        .map(|(index, url)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(url),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::site;

    #[test]
    fn kaiji_uses_arc_offsets_and_keeps_the_prologue_at_zero() {
        let kaiji = site("kaijimangaonline").unwrap();
        for (arc, expected) in [
            ("tobaku-mokushiroku-kaiji", 1.0_f32),
            ("tobaku-hakairoku-kaiji", 39.0),
            ("tobaku-datenroku-kaiji", 173.0),
            ("kaiji", 304.0),
            ("unknown-arc", -1.0),
        ] {
            let chapter = format!("/manga/{arc}-chapter-1/");
            assert_eq!(
                chapter_number(&kaiji, "Chapter 9", &chapter).to_bits(),
                expected.to_bits()
            );
        }
        assert_eq!(
            chapter_number(&kaiji, "Chapter 9", "/manga/kaiji-chapter-0/").to_bits(),
            0.0_f32.to_bits()
        );
        assert_eq!(
            chapter_number(&kaiji, "Chapter 9", "/manga/kaiji-special/").to_bits(),
            9.0_f32.to_bits()
        );
    }

    #[test]
    fn maid_sama_uses_link_text_and_places_specials_after_regular_chapters() {
        let maid_sama = site("maidsamamangaonline").unwrap();
        let doc = Html::parse_document(
            r#"<base href="https://mirror.example/manga/">
            <div id="ceo_latest_comics_widget-3">
              <a href="maid-sama-chapter-59-5/?view=1#read">Maid Sama, Chapter <b>60</b></a>
              <a href="maid-sama-chapter-85-2/">Chapter 85.2</a>
              <a href="maid-sama-special-5/">Oneshot Special 5</a>
              <a href="maid-sama-extra/">Extra</a>
            </div>"#,
        );
        let base = document_base(&doc, "https://example.test/").unwrap();
        let chapters = parse_chapters(&doc, &base, &maid_sama).unwrap();
        assert_eq!(
            chapters.first().unwrap().url,
            "/manga/maid-sama-chapter-59-5/?view=1#read"
        );
        assert_eq!(chapters.first().unwrap().name, "Maid Sama, Chapter 60");
        assert_eq!(
            chapters
                .iter()
                .map(|chapter| chapter.chapter_number.to_bits())
                .collect::<Vec<_>>(),
            [60.0_f32, 85.2, 86.05, -1.0].map(f32::to_bits)
        );
    }

    #[test]
    fn exiled_heavy_knight_uses_summary_paragraphs_and_chapter_spans() {
        let exiled = site("theexiledheavyknightmangaonline").unwrap();
        let doc = Html::parse_document(
            r#"<meta property="og:image" content="cover.webp">
            <meta property="og:description" content="Replaced">
            <div class="right-content">
              <p class="wp-block-paragraph">First &amp; foremost.</p>
              <p class="wp-block-paragraph"><em><strong>Metadata</strong></em></p>
              <p class="wp-block-paragraph">Second<br>line.</p>
            </div>
            <ul class="scroll-sm"><li><a href="/chapter-12/">
              <span>Chapter 12</span><span>Today</span>
            </a></li></ul>"#,
        );
        let manga = parse_details(&doc, &exiled, SManga::default()).unwrap();
        assert_eq!(manga.thumbnail_url.as_deref(), Some("cover.webp"));
        assert_eq!(
            manga.description.as_deref(),
            Some("First & foremost.\n\nSecond line.")
        );
        let base = Url::parse(&exiled.base_url).unwrap();
        let chapters = parse_chapters(&doc, &base, &exiled).unwrap();
        assert_eq!(chapters.first().unwrap().name, "Chapter 12");
    }

    #[test]
    fn pages_follow_lazy_attribute_priority_and_keep_first_occurrences() {
        let one_punch = site("onepunchmanonline").unwrap();
        let base = Url::parse(&one_punch.base_url).unwrap();
        let doc = Html::parse_document(
            r#"<main class="entry-content">
              <img data-src="https://images.mangafreak.me/1.jpg" src="ignored.jpg">
              <img data-src=" " data-lazy-src="https://blogger.googleusercontent.com/2.jpg">
              <img srcset="https://2.bp.blogspot.com/3.jpg 1x, ignored.jpg 2x">
              <img src="/4.jpg">
              <img src="/4.jpg">
              <img src="/cropped-site-logo.jpg">
              <img data-src="/unresolved.jpg" src="/ignored.jpg">
              <img src="https://elsewhere.example/ignored.jpg">
            </main>
            <div class="post-single-content"><img src="/5.jpg"></div>
            <img src="/outside.jpg">"#,
        );
        let pages = parse_pages(&doc, &base, &one_punch, base.host_str().unwrap()).unwrap();
        assert_eq!(
            pages
                .iter()
                .map(|page| page.image_url.as_deref().unwrap())
                .collect::<Vec<_>>(),
            [
                "https://images.mangafreak.me/1.jpg",
                "https://blogger.googleusercontent.com/2.jpg",
                "https://2.bp.blogspot.com/3.jpg",
                "https://w21.1punchman.com/4.jpg",
                "https://w21.1punchman.com/5.jpg",
            ]
        );
        assert_eq!(
            pages.iter().map(|page| page.index).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn one_punch_man_preserves_the_cover_and_supplies_its_own_details() {
        let one_punch = site("onepunchmanonline").unwrap();
        let doc = Html::parse_document(
            r#"<meta property="og:image" content="cover.webp">
            <meta property="og:description" content="Replaced">"#,
        );
        let manga = parse_details(&doc, &one_punch, SManga::default()).unwrap();
        assert_eq!(manga.thumbnail_url.as_deref(), Some("cover.webp"));
        assert_eq!(manga.author.as_deref(), Some("ONE"));
        assert_eq!(manga.artist.as_deref(), Some("Murata Yusuke"));
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.genre.as_deref(),
            Some("Action, Comedy, Superhero, Seinen")
        );
        assert!(
            manga
                .description
                .unwrap()
                .starts_with("One-Punch Man is a superhero")
        );
    }
}
