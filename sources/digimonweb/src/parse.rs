use std::sync::LazyLock;

use ext_common::api::{Page, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::html::{
    abs_url, closest, document_title, jsoup_text, parse_selector, text_of, without_domain,
};
use crate::markdown::Builder;

const STATUS_COMPLETED: i32 = 2;

static COMIC_KEY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/comic/([^/]+)/ep_").ok());
static PAGE_NUMBER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/img_comic_(\d+)\.").ok());

pub(crate) struct Work {
    pub manga: SManga,
    pub chapters: Vec<SChapter>,
}

fn null() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn missing_element() -> SourceError {
    SourceError::Other(
        "java.util.NoSuchElementException: Collection contains no element matching the predicate."
            .to_owned(),
    )
}

fn chapter_from_link(link: ElementRef<'_>, base: &Url) -> SChapter {
    SChapter {
        url: without_domain(&abs_url(base, link, "href")),
        name: jsoup_text(link),
        ..SChapter::default()
    }
}

pub(crate) fn comic_works(doc: &Html, base: &Url, path: &str) -> Result<Vec<Work>, SourceError> {
    let wraps = parse_selector("div.pg-works__wrap")?;
    let marker = parse_selector("div.pg-works__kv")?;
    let episodes = parse_selector("ul.pg-ep_list a")?;
    let image = parse_selector("div.pg-works__kv img")?;
    let credit_selector = parse_selector("p.pg-works_tit__txt")?;
    let story = parse_selector(".pg-works_detail__txt")?;
    let mut works = Vec::new();
    for wrap in doc.select(&wraps) {
        if wrap.select(&marker).next().is_none() {
            continue;
        }
        let episode_links: Vec<ElementRef<'_>> = wrap.select(&episodes).collect();
        let first = episode_links.first().ok_or_else(missing_element)?;
        let first_href = abs_url(base, *first, "href");
        let key = COMIC_KEY
            .as_ref()
            .and_then(|regex| regex.captures(&first_href))
            .and_then(|captures| captures.get(1))
            .map_or_else(String::new, |value| value.as_str().to_owned());
        let cover = wrap.select(&image).next().ok_or_else(null)?;
        let credit = closest(wrap, &parse_selector("div.pg-works")?)
            .and_then(|parent| parent.select(&credit_selector).next())
            .map(jsoup_text);
        let author = credit.as_deref().map(|credit| {
            credit
                .split_once('（')
                .map_or(credit, |(before, _)| before)
                .trim()
                .to_owned()
        });
        let mut builder = Builder::new();
        builder
            .info(&[after_paren(credit.as_deref())])
            .description(text_of(wrap.select(&story).next()));
        let mut chapters: Vec<SChapter> = episode_links
            .iter()
            .map(|link| chapter_from_link(*link, base))
            .collect();
        chapters.reverse();
        works.push(Work {
            manga: SManga {
                url: format!("{path}comic/{key}/"),
                title: Some(cover.attr("alt").unwrap_or_default().to_owned()),
                thumbnail_url: Some(abs_url(base, cover, "src")).filter(|src| !src.is_empty()),
                author,
                description: builder.build(),
                ..SManga::default()
            },
            chapters,
        });
    }
    Ok(works)
}

fn after_paren(credit: Option<&str>) -> Option<String> {
    let credit = credit?;
    let rest = credit.split_once('（').map_or("", |(_, rest)| rest);
    Some(rest.strip_suffix('）').unwrap_or(rest).to_owned())
}

pub(crate) fn dreamers_work(doc: &Html, base: &Url, path: &str) -> Result<Work, SourceError> {
    let artist = text_of(
        doc.select(&parse_selector(".pg-tit__explanation--author dd")?)
            .next(),
    );
    let draft = text_of(
        doc.select(&parse_selector(".pg-tit__explanation--draft dd")?)
            .next(),
    );
    let volume = parse_selector("img[src*=img_comic_vol]")?;
    let logo = parse_selector("h3.pg-tit img")?;
    let cover = doc
        .select(&volume)
        .next()
        .or_else(|| doc.select(&logo).next());
    let thumbnail = cover
        .map(|image| abs_url(base, image, "src"))
        .filter(|src| !src.is_empty());
    let author = [draft, artist.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let mut builder = Builder::new();
    builder.description(text_of(
        doc.select(&parse_selector(".pg-intro__text--01")?).next(),
    ));
    let mut chapters: Vec<SChapter> = doc
        .select(&parse_selector("ul.pg-episodesList a")?)
        .map(|link| chapter_from_link(link, base))
        .collect();
    chapters.reverse();
    let title = document_title(doc);
    Ok(Work {
        manga: SManga {
            url: path.to_owned(),
            title: Some(
                title
                    .split_once(" | ")
                    .map_or(title.as_str(), |(before, _)| before)
                    .to_owned(),
            ),
            thumbnail_url: thumbnail,
            author: (!author.is_empty()).then_some(author),
            artist,
            description: builder.build(),
            ..SManga::default()
        },
        chapters,
    })
}

pub(crate) fn award_works(doc: &Html, base: &Url) -> Result<Vec<Work>, SourceError> {
    let items = parse_selector("li.pg-awardList__item")?;
    let marker = parse_selector("div.pg-awardList__kv a")?;
    let title_selector = parse_selector("div.pg-awardList__tit--01 h5")?;
    let author_selector = parse_selector("div.author")?;
    let story = parse_selector(".pg-story__content")?;
    let award_title = parse_selector("h4 img")?;
    let mut works = Vec::new();
    for item in doc.select(&items) {
        let Some(link) = item.select(&marker).next() else {
            continue;
        };
        let title = item.select(&title_selector).next().ok_or_else(null)?;
        let award = closest(item, &parse_selector("div.pg-award")?)
            .and_then(|parent| parent.select(&award_title).next())
            .map(|image| image.attr("alt").unwrap_or_default().to_owned())
            .map(|alt| {
                alt.split_once(' ')
                    .map_or(alt.as_str(), |(before, _)| before)
                    .to_owned()
            });
        let mut builder = Builder::new();
        builder
            .info(&[award])
            .description(text_of(item.select(&story).next()));
        let url = without_domain(&abs_url(base, link, "href"));
        works.push(Work {
            manga: SManga {
                url: url.clone(),
                title: Some(jsoup_text(title)),
                thumbnail_url: link
                    .select(&parse_selector("img")?)
                    .next()
                    .map(|image| abs_url(base, image, "src"))
                    .filter(|src| !src.is_empty()),
                author: text_of(item.select(&author_selector).next()),
                description: builder.build(),
                status: STATUS_COMPLETED,
                update_strategy: UpdateStrategy::OnlyFetchOnce,
                ..SManga::default()
            },
            chapters: vec![SChapter {
                url,
                name: "読切".to_owned(),
                ..SChapter::default()
            }],
        });
    }
    Ok(works)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = parse_selector("img[src*=\"/img_comic_\"]")?;
    let mut pages: Vec<(i32, String)> = Vec::new();
    for image in doc.select(&images) {
        let Some(number) = PAGE_NUMBER
            .as_ref()
            .and_then(|regex| regex.captures(image.value().attr("src").unwrap_or_default()))
            .and_then(|captures| captures.get(1))
            .and_then(|value| value.as_str().parse::<i32>().ok())
        else {
            continue;
        };
        pages.push((number, abs_url(base, image, "src")));
    }
    pages.sort_by_key(|(number, _)| *number);
    Ok(pages
        .into_iter()
        .enumerate()
        .map(|(index, (_, image_url))| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_split_on_the_full_width_paren() {
        assert_eq!(
            after_paren(Some("みなと歩（デジモン漫画大賞佳作）")),
            Some("デジモン漫画大賞佳作".to_owned())
        );
        assert_eq!(after_paren(Some("plain")), Some(String::new()));
        assert_eq!(after_paren(None), None);
    }

    #[test]
    fn comic_works_read_titles_authors_and_reversed_episodes() {
        let doc = Html::parse_document(
            "<div class='pg-works'>
               <p class='pg-works_tit__txt'>みなと歩（デジモン漫画大賞佳作）</p>
               <div class='pg-works__wrap'>
                 <div class='pg-works__kv'><a href='comic/paradox/ep_004/'>
                   <img src='images/img_mv_paradox.jpg?d=1' alt='デジモンパラドクス'>
                 </a></div>
                 <p class='pg-works_detail__txt'>あらすじ本文</p>
                 <ul class='pg-ep_list'>
                   <li><a href='comic/paradox/ep_001/'>1話</a></li>
                   <li><a href='comic/paradox/ep_004/'>4話</a></li>
                 </ul>
               </div>
             </div>",
        );
        let base = Url::parse("https://digimon.net/digimoncomic/").unwrap();
        let works = comic_works(&doc, &base, "/digimoncomic/").unwrap();
        assert_eq!(works.len(), 1);
        let work = works.first().unwrap();
        assert_eq!(work.manga.url, "/digimoncomic/comic/paradox/");
        assert_eq!(work.manga.title.as_deref(), Some("デジモンパラドクス"));
        assert_eq!(work.manga.author.as_deref(), Some("みなと歩"));
        assert_eq!(
            work.manga.description.as_deref(),
            Some("デジモン漫画大賞佳作\n\nあらすじ本文")
        );
        assert_eq!(
            work.manga.thumbnail_url.as_deref(),
            Some("https://digimon.net/digimoncomic/images/img_mv_paradox.jpg?d=1")
        );
        assert_eq!(work.chapters.len(), 2);
        assert_eq!(
            work.chapters.first().unwrap().url,
            "/digimoncomic/comic/paradox/ep_004/"
        );
        assert_eq!(work.chapters.first().unwrap().name, "4話");
    }

    #[test]
    fn wraps_without_a_key_visual_are_skipped() {
        let doc =
            Html::parse_document("<div class='pg-works__wrap'><span>back numbers</span></div>");
        let base = Url::parse("https://digimon.net/digimoncomic/").unwrap();
        assert!(
            comic_works(&doc, &base, "/digimoncomic/")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn page_images_sort_by_their_number() {
        let doc = Html::parse_document(
            "<div><img src='/x/img_comic_003.jpg?d=1'><img src='/x/img_comic_001.jpg'>
             <img src='/x/other.jpg'></div>",
        );
        let base = Url::parse("https://digimon.net/digimoncomic/comic/paradox/ep_004/").unwrap();
        let pages = parse_page_list(&doc, &base).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://digimon.net/x/img_comic_001.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://digimon.net/x/img_comic_003.jpg?d=1")
        );
    }
}
