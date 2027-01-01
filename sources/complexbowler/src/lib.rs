mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, attr_or_none, host_of, selector, strip_domain};
use crate::markdown::{Builder, element_to_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://complexbowler.neocities.org";
const BASE_HOST: &str = "complexbowler.neocities.org";
const NAME: &str = "Complex Bowler";
const SOURCE_ID: i64 = 6_359_307_016_277_841_551;
const CHAPTER_SELECTOR: &str = ".chapter-list li a";
const HOME_PATHS: &[&str] = &["/", "/index"];

pub struct ComplexBowler {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct ImgchestPage {
    props: ImgchestProps,
}

#[derive(Deserialize)]
struct ImgchestProps {
    post: ImgchestPost,
}

#[derive(Deserialize)]
struct ImgchestPost {
    files: Vec<ImgchestFile>,
}

#[derive(Deserialize)]
struct ImgchestFile {
    link: String,
    position: i64,
}

impl ComplexBowler {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    async fn get_projects(&self) -> Result<Vec<SManga>, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let section_selector = selector(".project-section")?;
        let heading_selector = selector("h2")?;
        let image_selector = selector("img")?;
        let link_selector = selector("a")?;
        let mut projects = Vec::new();
        for section in document.select(&section_selector) {
            let Some(link) = section.select(&link_selector).find(|link| {
                link.children()
                    .filter_map(ElementRef::wrap)
                    .any(|child| child.value().name() == "img")
            }) else {
                continue;
            };
            let status = section
                .select(&heading_selector)
                .next()
                .map(jsoup_text)
                .map(|heading| heading.to_lowercase())
                .map_or(0, |heading| match heading.as_str() {
                    "ongoing projects" => 1,
                    "completed projects" => 2,
                    _ => 0,
                });
            if let Some(cover) = link.select(&image_selector).next() {
                projects.push(SManga {
                    url: strip_domain(&abs_url(&base, link, "href")),
                    title: attr_or_none(cover, "alt"),
                    thumbnail_url: Some(abs_url(&base, cover, "src")),
                    status,
                    ..SManga::default()
                });
            }
        }
        Ok(projects)
    }

    async fn imgchest_pages(&self, album: &str) -> Result<Vec<Page>, SourceError> {
        let (page, _) = self
            .get_doc(&format!("https://imgchest.com/p/{album}"))
            .await?;
        let app_selector = selector("#app")?;
        let data = page
            .select(&app_selector)
            .next()
            .and_then(|app| app.attr("data-page"))
            .ok_or_else(|| SourceError::Other("missing imgchest page data".to_owned()))?;
        let parsed: ImgchestPage = serde_json::from_str(data)
            .map_err(|error| SourceError::Other(format!("invalid imgchest data: {error}")))?;
        let mut files = parsed.props.post.files;
        files.sort_by_key(|file| file.position);
        Ok(files
            .into_iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(file.link),
                music_key: None,
            })
            .collect())
    }

    async fn get_project_section(&self, manga: &SManga) -> Result<Html, SourceError> {
        let (document, _) = self.get_doc(&Self::manga_url(manga)).await?;
        Ok(document)
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let path = url.path().trim_end_matches(".html").to_owned();
        let projects = self.get_projects().await?;
        let mut project = projects
            .iter()
            .find(|project| project.url.trim_end_matches(".html") == path)
            .cloned();
        if project.is_none() {
            for candidate in &projects {
                let document = self.get_project_section(candidate).await?;
                let chapter_selector = selector(CHAPTER_SELECTOR)?;
                let found = document
                    .select(&chapter_selector)
                    .any(|link| to_schapter(link).is_ok_and(|chapter| chapter.url == path));
                if found {
                    project = Some(candidate.clone());
                    break;
                }
            }
        }
        let Some(project) = project else {
            return Ok(None);
        };
        let update = self.manga_update(project, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    pub async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        if url.host_str() == Some(BASE_HOST)
            && HOME_PATHS.contains(&url.path().trim_end_matches(".html"))
        {
            return self.popular(page).await;
        }
        Ok(empty_page())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        if chapter.url.starts_with("http") {
            chapter.url.clone()
        } else {
            format!("{BASE_URL}{}", chapter.url)
        }
    }
}

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn to_schapter(link: ElementRef<'_>) -> Result<SChapter, SourceError> {
    let href = link
        .attr("href")
        .ok_or_else(|| SourceError::Other("missing chapter href".to_owned()))?;
    let base = Url::parse(&format!("{BASE_URL}/"))
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let absolute = base.join(href).map_or_else(|_| href.to_owned(), Into::into);
    let url = if host_of(&absolute).as_deref() == Some(BASE_HOST) {
        strip_domain(&absolute)
    } else {
        absolute
    };
    Ok(SChapter {
        url,
        name: jsoup_text(link),
        ..SChapter::default()
    })
}

fn chapter_list(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let chapter_selector = selector(CHAPTER_SELECTOR)?;
    document
        .select(&chapter_selector)
        .map(to_schapter)
        .collect()
}

fn project_section(document: &Html) -> Result<ElementRef<'_>, SourceError> {
    let section_selector = selector(".project-section")?;
    document
        .select(&section_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing project section".to_owned()))
}

fn project_description(
    section: ElementRef<'_>,
    base: &Url,
    title: Option<&str>,
) -> Result<Option<String>, SourceError> {
    let mut builder = Builder::new();
    for child in section.children().filter_map(ElementRef::wrap) {
        if child.value().name() == "p" {
            builder.description(Some(element_to_markdown(child, base)));
        }
    }
    let heading_selector = selector("h2")?;
    if let Some(heading) = section.select(&heading_selector).next() {
        let heading = jsoup_text(heading);
        if Some(heading.as_str()) != title {
            builder.alt_titles(&[heading]);
        }
    }
    Ok(builder.build())
}

#[async_trait]
impl Source for ComplexBowler {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.get_projects().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.trim().to_lowercase();
        let mangas = self
            .get_projects()
            .await?
            .into_iter()
            .filter(|project| {
                project
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let listed = if fetch_details {
            self.get_projects()
                .await?
                .into_iter()
                .find(|project| project.url == manga.url)
        } else {
            None
        };
        let document = self.get_project_section(&manga).await?;
        let base = Url::parse(&Self::manga_url(&manga))
            .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
        let section = project_section(&document)?;
        let project = listed.unwrap_or_else(|| manga.clone());
        let details = SManga {
            url: manga.url.clone(),
            title: project.title.clone(),
            alt_titles: section
                .select(&selector("h2")?)
                .next()
                .map(jsoup_text)
                .filter(|t| Some(t) != project.title.as_ref())
                .into_iter()
                .collect(),
            description: project_description(section, &base, project.title.as_deref())?,
            thumbnail_url: project.thumbnail_url.clone(),
            status: project.status,
            update_strategy: if project.status == 2 {
                UpdateStrategy::OnlyFetchOnce
            } else {
                UpdateStrategy::AlwaysUpdate
            },
            initialized: true,
            ..SManga::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list(&document)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&Self::chapter_url(chapter))
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        if url.host_str() != Some(BASE_HOST) {
            let segments: Vec<&str> = url.path_segments().map_or_default(|segments| {
                segments.filter(|segment| !segment.is_empty()).collect()
            });
            let album = segments.get(2).copied().unwrap_or_default();
            return self.imgchest_pages(album).await;
        }
        let (document, _) = self.get_doc(url.as_str()).await?;
        let script_selector = selector("script")?;
        let script = document
            .select(&script_selector)
            .map(|script| script.text().collect::<String>())
            .find(|script| script.contains("input_images"));
        let Some(script) = script else {
            return Ok(Vec::new());
        };
        let images = extract_images(&script);
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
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
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
}

fn extract_images(script: &str) -> Vec<String> {
    static IMAGES_RE: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"input_images\s*=\s*\[([^\]]*)]").ok());
    static URL_RE: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#""(https?://[^"]+)""#).ok());
    let Some(list) = IMAGES_RE
        .as_ref()
        .and_then(|re| re.captures(script))
        .and_then(|captures| captures.get(1))
    else {
        return Vec::new();
    };
    URL_RE.as_ref().map_or_else(Vec::new, |re| {
        re.captures_iter(list.as_str())
            .filter_map(|captures| captures.get(1))
            .map(|group| group.as_str().to_owned())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_urls_are_read_from_the_page_script() {
        let script = "const input_images = [\n\"https://cdn.imgchest.com/files/a.png\",\n\"https://cdn.imgchest.com/files/b.png\"];";
        assert_eq!(
            extract_images(script),
            vec![
                "https://cdn.imgchest.com/files/a.png",
                "https://cdn.imgchest.com/files/b.png"
            ]
        );
        assert_eq!(extract_images("no images here"), Vec::<String>::new());
    }

    #[test]
    fn chapter_urls_keep_external_hosts() {
        let document = Html::parse_fragment(
            r#"<ul class="chapter-list"><li><a href="/tsubasa/rsf1">Ch. 1</a></li><li><a href="https://other.example/ch/2">Ch. 2</a></li></ul>"#,
        );
        let chapters = chapter_list(&document).unwrap();
        assert_eq!(chapters.first().unwrap().url, "/tsubasa/rsf1");
        assert_eq!(chapters.get(1).unwrap().url, "https://other.example/ch/2");
        assert_eq!(chapters.first().unwrap().name, "Ch. 1");
    }
}
