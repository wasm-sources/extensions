use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, UpdateStrategy};
use regex::Regex;
use scraper::Html;
use serde_json::{Map, json};
use url::Url;

use crate::date::parse_date;
use crate::dto::Post;
use crate::html::{abs_url, canonical_key, html_to_text, percent_decode, selector};

static IMAGE_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\.(?:jpe?g|png|webp|gif|avif)(?:$|\?)").ok());

const IMAGE_KEYS: &[&str] = &["data-src", "data-lazy-src", "src"];

pub(crate) fn link_path(link: &str) -> String {
    let path = Url::parse(link).map_or_else(|_| String::new(), |url| url.path().to_owned());
    let path = percent_decode(&path);
    if path.trim().is_empty() {
        "/".to_owned()
    } else {
        path
    }
}

pub(crate) fn list_manga_from_post(post: &Post, base_url: &str) -> Option<SManga> {
    (link_path(&post.link) != "/").then(|| manga_from_post(post, base_url))
}

pub(crate) fn manga_from_post(post: &Post, base_url: &str) -> SManga {
    let mut memo = Map::new();
    memo.insert("post_id".to_owned(), json!(post.id));
    SManga {
        url: link_path(&post.link),
        title: Some(title_text(post)),
        artist: None,
        author: None,
        description: None,
        genre: genre_text(post),
        status: 2,
        thumbnail_url: thumbnail_url(post, base_url),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo,
        ..Default::default()
    }
}

pub(crate) fn chapter_from_post(post: &Post) -> SChapter {
    let mut memo = Map::new();
    memo.insert("post_id".to_owned(), json!(post.id));
    SChapter {
        url: link_path(&post.link),
        name: "Gallery".to_owned(),
        chapter_number: 1.0,
        scanlator: None,
        date_upload: parse_date(&post.date),
        memo,
        ..Default::default()
    }
}

pub(crate) fn title_text(post: &Post) -> String {
    html_to_text(&post.title.rendered)
}

fn genre_text(post: &Post) -> Option<String> {
    let terms = post.embedded.as_ref()?.terms.as_ref()?;
    let mut names: Vec<String> = Vec::new();
    for name in terms
        .iter()
        .flatten()
        .map(|term| term.name.clone())
        .filter(|name| !name.trim().is_empty())
    {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let joined = names.join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn thumbnail_url(post: &Post, base_url: &str) -> Option<String> {
    post.jetpack_featured_media_url
        .clone()
        .or_else(|| {
            post.embedded
                .as_ref()?
                .featured_media
                .as_ref()?
                .first()
                .map(|media| media.source_url.clone())
        })
        .or_else(|| {
            image_urls(&post.content.rendered, base_url)
                .into_iter()
                .next()
        })
}

pub(crate) fn image_urls(html: &str, base_url: &str) -> Vec<String> {
    if html.trim().is_empty() {
        return Vec::new();
    }
    let Ok(base) = Url::parse(base_url) else {
        return Vec::new();
    };
    let document = Html::parse_document(html);
    let root = selector(".entry-content.wp-block-post-content, .entry-content")
        .ok()
        .and_then(|css| document.select(&css).next())
        .unwrap_or_else(|| document.root_element());
    let mut urls = Vec::new();
    if let Ok(css) = selector("img[data-src], img[data-lazy-src], img[src]") {
        for image in root.select(&css) {
            if let Some(value) = IMAGE_KEYS
                .iter()
                .map(|key| abs_url(&base, image, key))
                .find(|value| is_image_url(value))
            {
                urls.push(value);
            }
        }
    }
    if !urls.is_empty() {
        return distinct_by_canonical_key(urls);
    }
    let mut anchors = Vec::new();
    if let Ok(css) = selector("a[href]") {
        for anchor in root.select(&css) {
            let value = abs_url(&base, anchor, "href");
            if is_image_url(&value) {
                anchors.push(value);
            }
        }
    }
    distinct_by_canonical_key(anchors)
}

fn distinct_by_canonical_key(urls: Vec<String>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    for url in urls {
        let key = canonical_key(&url);
        if !keys.contains(&key) {
            keys.push(key);
            kept.push(url);
        }
    }
    kept
}

fn is_image_url(url: &str) -> bool {
    IMAGE_URL_RE
        .as_ref()
        .is_some_and(|regex| regex.is_match(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_encoded_link_path() {
        assert_eq!(
            link_path("https://www.4khd.com/content/06/a-b.html"),
            "/content/06/a-b.html"
        );
        assert_eq!(link_path("not a url"), "/");
    }

    #[test]
    fn keeps_one_url_per_image() {
        let html = r#"
            <div class="entry-content">
              <img src="https://cdn.example/a.webp?w=1">
              <img src="https://cdn.example/a.webp?w=2">
              <img data-lazy-src="https://cdn.example/b.jpg">
              <img src="data:image/gif;base64,R0lGOD">
            </div>
        "#;
        let urls = image_urls(html, "https://www.4khd.com");
        assert_eq!(
            urls,
            vec![
                "https://cdn.example/a.webp?w=1".to_owned(),
                "https://cdn.example/b.jpg".to_owned(),
            ]
        );
    }

    #[test]
    fn falls_back_to_image_links() {
        let html = r#"
            <div class="entry-content">
              <a href="/pic/001.png">one</a>
              <a href="https://www.4khd.com/pic/002.png">two</a>
              <a href="/contact">no</a>
            </div>
        "#;
        let urls = image_urls(html, "https://www.4khd.com");
        assert_eq!(
            urls,
            vec![
                "https://www.4khd.com/pic/001.png".to_owned(),
                "https://www.4khd.com/pic/002.png".to_owned(),
            ]
        );
    }

    #[test]
    fn reads_the_title_as_text() {
        let post = Post {
            title: crate::dto::Rendered {
                rendered: "A &amp; B <span>C</span>".to_owned(),
            },
            ..Post::default()
        };
        assert_eq!(title_text(&post), "A & B C");
    }

    #[test]
    fn joins_and_deduplicates_genres() {
        let post: Post = serde_json::from_str(
            r#"{"_embedded":{"wp:term":[[{"name":"photo"},{"name":"cosplay"}],[{"name":"photo"}]]}}"#,
        )
        .expect("post");
        assert_eq!(genre_text(&post).as_deref(), Some("photo, cosplay"));
        let empty: Post = serde_json::from_str(r#"{"_embedded":{"wp:term":[]}}"#).expect("post");
        assert_eq!(genre_text(&empty), None);
    }
}
