use std::sync::LazyLock;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::aes::Aes192;
use aes_gcm::{Aes128Gcm, Aes256Gcm, AesGcm, Nonce, aead::consts::U12};
use ext_common::api::{FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, SourceError};
use ext_common::{Request, Response};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use url::Url;

use crate::date::parse_date;
use crate::filters::{self, Genres};
use crate::goonscans;
use crate::html::{abs, error, first, select, strip_domain, text};
use crate::lector;
use crate::parse::{
    self, captured, decode64, decode64_bytes, pages, parse_chapters, parse_details, parse_pages,
};
use crate::sites::{BaseUrlLookup, Quirk, Site};
use crate::{Cached, Document, MangaThemesia, form_post, query_component};

impl MangaThemesia {
    pub(crate) async fn resolve_base(&self) {
        if let Some(lookup) = &self.site.base_url_lookup {
            self.discovered_base
                .get_or_init(|| self.lookup_base(lookup))
                .await;
        }
    }

    async fn lookup_base(&self, lookup: &BaseUrlLookup) -> Option<String> {
        let response = self.net.send(Request::get(&lookup.url)).await.ok()?;
        let mut url = if let Some(selector) = &lookup.selector {
            let doc = Document::new(&response.success().ok()?).ok()?;
            let link = first(doc.html.root_element(), selector).ok()??;
            doc.base.join(link.attr("href")?).ok()?
        } else {
            let hub = Url::parse(&lookup.url).ok()?;
            let dest = hub
                .join(response_header(&response, "location").unwrap_or(&response.url))
                .ok()?;
            if hub.host_str() == dest.host_str() {
                return None;
            }
            dest
        };
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        url.set_path("/");
        url.set_query(None);
        url.set_fragment(None);
        Some(url.as_str().trim_end_matches('/').to_owned())
    }

    pub(crate) fn special_list_url(
        &self,
        page: i32,
        query: &str,
        order: Option<&str>,
        changes: &[FilterChange],
        genres: &Genres,
    ) -> Result<Option<String>, SourceError> {
        let site = &self.site;
        if site.has(Quirk::LectorHentaiListing) {
            let base = self.base_url();
            return lector::list_url(site, &base, page, query, order, changes).map(Some);
        }
        if site.has(Quirk::TitleOrderBrowse) && query.trim().is_empty() {
            return goonscans::title_list_url(&self.base_url(), page, order).map(Some);
        }
        let project =
            site.has(Quirk::ProjectPathPagination) && filters::project(site, changes, genres);
        let paged_search = site.has(Quirk::PagedTextSearch) && !query.is_empty() && order.is_none();
        if !(project || paged_search || site.has(Quirk::SearchPathAndGenreLinks)) {
            return Ok(None);
        }
        let mut url = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
        if site.has(Quirk::SearchPathAndGenreLinks) && query.trim().is_empty() {
            let genre = filters::genre_link(changes, genres);
            let mut path = url
                .path_segments_mut()
                .map_err(|()| error("cannot extend site URL"))?;
            path.clear().extend(genre.split('/'));
        } else {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| error("cannot extend site URL"))?;
            path.clear();
            if project {
                path.push(site.project_page_string.trim_start_matches('/'));
                if page > 1 {
                    path.extend(["page", &page.to_string()]);
                }
                path.push("");
            } else if paged_search {
                path.extend(["page", &page.to_string(), ""]);
            } else {
                let slug = query
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join("-")
                    .to_lowercase();
                path.extend(["cari", &slug, &format!("{page}.html")]);
            }
        }
        if paged_search {
            url.set_query(Some(&format!("s={}", query_component(query))));
        }
        Ok(Some(url.into()))
    }

    pub(crate) async fn homepage_browse(
        &self,
        page: i32,
        heading: &str,
    ) -> Result<MangasPage, SourceError> {
        let base = self.base_url();
        let url = if page == 1 {
            format!("{base}/")
        } else {
            format!("{base}/page/{page}/")
        };
        let doc = self.get_doc(url).await?;
        let root = doc.html.root_element();
        let mut mangas = Vec::new();
        for section in select(root, ".bixbox")? {
            if first(section, &format!("h2:contains({heading})"))?.is_none() {
                continue;
            }
            for item in select(section, ".bs .bsx")? {
                let link = first(item, "a")?;
                let thumbnail_url = first(item, "img")?.map(|img| {
                    ["data-lazy-src", "data-src", "src"]
                        .into_iter()
                        .map(|key| abs(&doc.base, img.attr(key).unwrap_or_default()))
                        .find(|value| !value.is_empty())
                        .unwrap_or_default()
                });
                mangas.push(SManga {
                    url: link
                        .map_or_default(|link| strip_domain(link.attr("href").unwrap_or_default())),
                    title: link.map(|link| link.attr("title").unwrap_or_default().to_owned()),
                    thumbnail_url,
                    ..SManga::default()
                });
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: heading == "Latest"
                && first(root, "div.hpage .r, div.pagination .next")?.is_some(),
        })
    }

    pub(crate) fn document_chapters(&self, doc: &Document) -> Result<Vec<SChapter>, SourceError> {
        if self.site.has(Quirk::LectorHentaiChapter) {
            return lector::chapters(&doc.html, &doc.base);
        }
        if !self.site.has(Quirk::ScriptLockedChapters) {
            return parse_chapters(&doc.html, &doc.base, &self.site, self.hide_paid());
        }
        let base = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
        let raw = doc.html.html();
        let locked = captured(LOCKED_URLS.as_ref(), &raw).unwrap_or_default();
        let locked_paths = locked
            .split(',')
            .filter_map(|part| {
                base.join(&part.trim().trim_matches(['\'', '"']).replace("\\/", "/"))
                    .ok()
            })
            .collect::<Vec<_>>();
        let show = self.prefs.lock().is_ok_and(|pref| pref.show_script_locked);
        let mut chapters = Vec::new();
        for el in select(doc.html.root_element(), &self.site.chapter_list_selector)? {
            let mut chapter = parse::chapter(el, &self.site, false)?;
            if locked_paths
                .iter()
                .any(|url| url.path().trim_end_matches('/') == chapter.url.trim_end_matches('/'))
            {
                if !show {
                    continue;
                }
                chapter.name.insert_str(0, "\u{1f512} ");
            }
            chapters.push(chapter);
        }
        Ok(chapters)
    }

    pub(crate) async fn encoded_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = self.manga_url(&manga);
        if fetch_details {
            let doc = self.get_doc(url.clone()).await?;
            manga = parse_details(&doc.html, &doc.location, &doc.base, &self.site)?;
        }
        if fetch_chapters {
            let request = form_post(url.clone(), &[("asx_req", "chapters")])
                .header("X-Alt-Auth", "1")
                .header("Referer", url);
            let response = self.send(request).await?;
            let body = response.text();
            let base = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
            chapters = if let Some(encoded) = body.strip_prefix("ASX_") {
                encoded_chapters(encoded, &self.site)?
            } else {
                parse_chapters(
                    &Html::parse_document(&body),
                    &base,
                    &self.site,
                    self.hide_paid(),
                )?
            };
        }
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    pub(crate) async fn post_reader(&self, url: String) -> Result<Document, SourceError> {
        let request = form_post(url, &[])
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate");
        let response = self.send(request).await?;
        Document::new(&response)
    }

    pub(crate) async fn fetch_reader_image(
        &self,
        request: Request,
    ) -> Result<Response, SourceError> {
        let parsed = Url::parse(&request.url).map_err(|err| error(err.to_string()))?;
        let segments = parsed
            .path_segments()
            .map_or_default(Iterator::collect::<Vec<_>>);
        let ["reader-image", chapter, _, file] = segments.as_slice() else {
            return self.send(request).await;
        };
        let mut cache = self.refreshed_images.lock().await;
        let now = (self.now)();
        if let Some(recent) = cache.as_ref().filter(|entry| {
            entry.data.chapter == *chapter && now.saturating_sub(entry.loaded_at) < 60_000
        }) && let Some(url) = matching_image(&recent.data.urls, file)
        {
            drop(cache);
            return self.send(Request { url, ..request }).await;
        }
        match self.send(request.clone()).await {
            Err(SourceError::Http { code: 404 }) => {}
            other => return other,
        }
        let mut url = Url::parse(&self.base_url()).map_err(|err| error(err.to_string()))?;
        url.query_pairs_mut().append_pair("p", chapter);
        let images: Vec<Url> = {
            let doc = self.post_reader(url.into()).await?;
            parse_pages(&doc.html, &doc.base, &self.site, &self.base_url())?
                .into_iter()
                .filter_map(|page| Url::parse(page.image_url.as_deref()?).ok())
                .collect()
        };
        let url = matching_image(&images, file);
        *cache = Some(Cached {
            data: crate::ReaderImages {
                chapter: (*chapter).to_owned(),
                urls: images,
            },
            loaded_at: (self.now)(),
        });
        drop(cache);
        let url = url.ok_or_else(|| {
            error(format!(
                "Imagen no encontrada en el cap\u{ed}tulo {chapter}"
            ))
        })?;
        self.send(Request { url, ..request }).await
    }
}

fn matching_image(images: &[Url], file: &str) -> Option<String> {
    images
        .iter()
        .find(|url| url.path_segments().and_then(Iterator::last) == Some(file))
        .map(ToString::to_string)
}

pub(crate) fn same_host(url: &str, base: &str) -> bool {
    Url::parse(url)
        .ok()
        .zip(Url::parse(base).ok())
        .is_some_and(|(url, base)| url.host_str() == base.host_str())
}

pub(crate) fn same_lookup_domain(url: &Url, lookup: Option<&BaseUrlLookup>) -> bool {
    let domain = lookup.and_then(|lookup| Url::parse(&lookup.url).ok());
    url.host_str()
        .zip(domain.as_ref().and_then(Url::host_str))
        .is_some_and(|(host, domain)| {
            host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
}

pub(crate) fn response_header<'a>(response: &'a Response, header: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(header))
        .map(|(_, value)| value.as_str())
}

pub(crate) fn widget_genres(doc: &Html) -> Result<Genres, SourceError> {
    let mut genres = vec![("All".to_owned(), String::new())];
    genres.extend(
        select(doc.root_element(), ".textwidget.custom-html-widget a")?
            .into_iter()
            .map(|el| (text(el), el.attr("href").unwrap_or_default().to_owned())),
    );
    Ok(genres)
}

static LOCKED_URLS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"lockedUrls\s*=\s*\[([^\]]*)]").ok());

fn ordered_text(span: scraper::ElementRef<'_>) -> Result<String, SourceError> {
    static ORDER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"order:\s*(\d+)").ok());
    let mut fragments = select(span, "i")?;
    fragments.sort_by_key(|el| {
        ORDER
            .as_ref()
            .and_then(|re| re.captures(el.attr("style")?))
            .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
            .unwrap_or_default()
    });
    Ok(fragments
        .iter()
        .flat_map(scraper::ElementRef::text)
        .collect::<String>()
        .replace('\u{a0}', " ")
        .trim()
        .to_owned())
}

fn encoded_chapters(data: &str, site: &Site) -> Result<Vec<SChapter>, SourceError> {
    let rot: String = data
        .chars()
        .map(|c| match c {
            'a'..='m' | 'A'..='M' => char::from_u32(u32::from(c) + 13).unwrap_or(c),
            'n'..='z' | 'N'..='Z' => char::from_u32(u32::from(c) - 13).unwrap_or(c),
            _ => c,
        })
        .collect();
    let decoded = decode64(&rot)?.chars().rev().collect::<String>();
    let mut parts = decoded.split("|||");
    let html = parts.next().unwrap_or_default();
    let Some(attribute) = parts.next() else {
        return Ok(Vec::new());
    };
    let doc = Html::parse_document(html);
    let mut chapters = Vec::new();
    for item in doc
        .root_element()
        .descendent_elements()
        .filter(|el| el.attr(attribute).is_some())
    {
        let url = decode64(item.attr(attribute).unwrap_or_default())?;
        let mut spans = select(item, "span")?.into_iter().map(ordered_text);
        let name = spans
            .next()
            .transpose()?
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Chapter".to_owned());
        let date_upload = spans
            .next()
            .transpose()?
            .map_or(0, |date| parse_date(&date, &site.date_pattern, "en"));
        chapters.push(SChapter {
            url: strip_domain(&url),
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

static PACKED_WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?-u:\w+)").ok());
static BLOB: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"ReaderBlob\.start\((\{.+?\})\)").ok());
static IMAGES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"["']?(?:images|imageUrls)["']?\s*[:=]\s*(\[.*?])"#).ok());
static TRAILING_COMMA: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r",\s+]").ok());

fn unpack(script: &str) -> Option<String> {
    let (_, packed) = script.split_once("}('")?;
    let (packed, _) = packed.split_once(".split('|'),0,{}))")?;
    let packed = packed.replace("\\'", "\"");
    let (data, tail) = packed.split_once("',")?;
    let (_, tail) = tail.split_once('\'')?;
    let (dictionary, _) = tail.split_once('\'')?;
    let dictionary: Vec<_> = dictionary.split('|').collect();
    Some(
        PACKED_WORD
            .as_ref()?
            .replace_all(data, |captures: &regex::Captures<'_>| {
                let word = captures.get(0).map_or("", |m| m.as_str());
                radix62(word)
                    .and_then(|index| dictionary.get(index).copied())
                    .filter(|entry| !entry.is_empty())
                    .unwrap_or(word)
                    .to_owned()
            })
            .into_owned(),
    )
}

fn radix62(word: &str) -> Option<usize> {
    word.bytes().try_fold(0_usize, |acc, byte| {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'z' => byte - b'a' + 10,
            b'A'..=b'Z' => byte - b'A' + 36,
            _ => return None,
        };
        acc.checked_mul(62)?.checked_add(usize::from(digit))
    })
}

#[derive(Deserialize)]
struct ReaderBlob {
    k: String,
    iv: String,
    c: String,
}

#[derive(Deserialize)]
struct ReaderImages {
    #[serde(default)]
    p: Vec<String>,
    #[serde(default)]
    s: Vec<usize>,
}

fn decrypt_images(blob: &str) -> Result<Vec<String>, SourceError> {
    let blob: ReaderBlob = serde_json::from_str(blob).map_err(|err| error(err.to_string()))?;
    let key = decode64_bytes(&blob.k)?;
    let iv: [u8; 12] = decode64_bytes(&blob.iv)?
        .try_into()
        .map_err(|_error| error("invalid reader nonce length"))?;
    let nonce = Nonce::from(iv);
    let cipher = decode64_bytes(&blob.c)?;
    let plaintext = match key.len() {
        16 => Aes128Gcm::new_from_slice(&key)
            .ok()
            .and_then(|aes| aes.decrypt(&nonce, cipher.as_slice()).ok()),
        24 => AesGcm::<Aes192, U12>::new_from_slice(&key)
            .ok()
            .and_then(|aes| aes.decrypt(&nonce, cipher.as_slice()).ok()),
        32 => Aes256Gcm::new_from_slice(&key)
            .ok()
            .and_then(|aes| aes.decrypt(&nonce, cipher.as_slice()).ok()),
        _ => None,
    }
    .ok_or_else(|| error("could not decrypt reader images"))?;
    let images: ReaderImages =
        serde_json::from_slice(&plaintext).map_err(|err| error(err.to_string()))?;
    Ok(images
        .p
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !images.s.contains(i))
        .map(|(_, url)| url)
        .collect())
}

pub(crate) fn packed_pages(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let code = select(doc.root_element(), "script")?
        .into_iter()
        .map(|script| script.text().collect::<String>())
        .find(|code| code.contains("eval"))
        .ok_or_else(|| error("missing packed reader script"))?;
    let code = unpack(&code).unwrap_or_default();
    if let Some(blob) = captured(BLOB.as_ref(), &code) {
        return Ok(pages(decrypt_images(blob)?));
    }
    let images = captured(IMAGES.as_ref(), &code).unwrap_or_default();
    let images = TRAILING_COMMA
        .as_ref()
        .map_or_else(|| images.into(), |regex| regex.replace_all(images, "]"));
    let urls: Vec<String> = serde_json::from_str(&images).unwrap_or_default();
    let decoded = urls
        .into_iter()
        .map(|url| decode64(&url).map(|url| format!("https:{url}")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(pages(decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_css_order() {
        let doc = Html::parse_fragment(
            r#"<span><i style="order: 2">7</i><i style="order:1">Chapter&nbsp;</i></span>"#,
        );
        let span = *select(doc.root_element(), "span").unwrap().first().unwrap();
        assert_eq!(ordered_text(span).unwrap(), "Chapter 7");
    }

    #[test]
    fn unpack_keeps_words_outside_the_dictionary() {
        assert_eq!(
            unpack("function(){ }('0 1 2',62,2,'hello|'.split('|'),0,{}))").as_deref(),
            Some("hello 1 2")
        );
    }
}
