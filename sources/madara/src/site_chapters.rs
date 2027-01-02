use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::{MangaUpdate, MangasPage, SChapter, SManga, SourceError};
use regex::Regex;
use serde::Deserialize;

use crate::html::{Document, text};
use crate::parse;
use crate::site_parse::{chapter_date, joined, joined_list};
use crate::sites::{Quirk, Site};
use crate::{Form, Madara, error, manga_id, url};

static NONCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"nonce"[^"]+"([^"]+)"#).ok());

enum ChapterRequest {
    Page,
    Rows {
        nonce: String,
    },
    ReadMore {
        total: usize,
        offset: usize,
        post: String,
    },
}

impl ChapterRequest {
    fn from_page(doc: &Document, site: &Site, id: &str, count: usize) -> Result<Self, SourceError> {
        if site.has(Quirk::NonceChapterRows) {
            let script: String = doc
                .first("#mt-header-js-js-extra")
                .ok_or_else(|| error("Missing chapter nonce script"))?
                .text()
                .collect();
            let nonce = NONCE
                .as_ref()
                .and_then(|regex| regex.captures(&script))
                .and_then(|capture| capture.get(1))
                .ok_or_else(|| error("Missing chapter nonce"))?;
            return Ok(Self::Rows {
                nonce: nonce.as_str().to_owned(),
            });
        }
        if !site.has(Quirk::AppendReadMoreChapters) {
            return Ok(Self::ReadMore {
                total: usize::MAX,
                offset: 0,
                post: id.to_owned(),
            });
        }
        let Some(button) = doc.first(".chapter-readmore") else {
            return Ok(Self::Page);
        };
        let Some(total) = button.attr("data-total").and_then(|v| v.parse().ok()) else {
            return Ok(Self::Page);
        };
        let post = button
            .attr("data-manga-id")
            .filter(|id| !id.is_empty())
            .unwrap_or(id)
            .to_owned();
        let offset = button
            .attr("data-offset")
            .and_then(|v| v.parse().ok())
            .unwrap_or(count);
        Ok(Self::ReadMore {
            total,
            offset,
            post,
        })
    }
}

impl Madara {
    pub(crate) fn clean_list_titles(&self, result: &mut MangasPage) {
        if self.site.has(Quirk::ImageQualityPreference)
            && let Ok(settings) = self.settings.lock()
        {
            for manga in &mut result.mangas {
                settings.clean_title(manga, &self.site, true);
            }
        }
    }

    pub(crate) async fn special_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (manga, chapters, plan, path, id) = {
            let doc = self.details_document(&manga).await?;
            let path = doc.location.path().to_owned();
            let id = manga_id(&manga)
                .map(str::to_owned)
                .or_else(|| parse::manga_id(&doc, &self.site))
                .ok_or_else(|| error("Missing Madara post ID"))?;
            let plan_and_chapters = if fetch_chapters {
                let initial = if self.site.has(Quirk::AppendReadMoreChapters) {
                    parse::chapters(&doc, &self.site, &path, (self.now)(), self.hide_premium())
                } else {
                    Vec::new()
                };
                (
                    ChapterRequest::from_page(&doc, &self.site, &id, initial.len())?,
                    initial,
                )
            } else {
                (ChapterRequest::Page, chapters)
            };
            let details = if fetch_details {
                parse::details(&doc, &self.site, &id, Some(&manga.url))?
            } else {
                manga
            };
            (details, plan_and_chapters.1, plan_and_chapters.0, path, id)
        };
        let chapters = match plan {
            ChapterRequest::Page => chapters,
            ChapterRequest::Rows { nonce } => self.nonce_chapters(&path, &id, &nonce).await?,
            ChapterRequest::ReadMore {
                total,
                offset,
                post,
            } => {
                self.read_more_chapters(&path, &post, chapters, total, offset)
                    .await?
            }
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn nonce_chapters(
        &self,
        path: &str,
        id: &str,
        nonce: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut form = Form::new();
        form.add("action", "mt_get_summary_chapters");
        form.add("nonce", nonce);
        form.add("manga_id", id);
        let response = self
            .post(self.admin_ajax(), form, Some(path))
            .await?
            .success()?;
        let rows: RowsResponse =
            serde_json::from_slice(&response.body).map_err(|err| error(err.to_string()))?;
        rows.data
            .rows
            .into_iter()
            .map(|row| {
                Ok(SChapter {
                    url: url(&row.url)?.path().to_owned(),
                    name: row.title,
                    date_upload: chapter_date(&row.meta, &self.site, (self.now)()),
                    number: Some("nan".to_owned()),
                    ..SChapter::default()
                })
            })
            .collect()
    }

    async fn read_more_chapters(
        &self,
        path: &str,
        post: &str,
        mut chapters: Vec<SChapter>,
        total: usize,
        mut offset: usize,
    ) -> Result<Vec<SChapter>, SourceError> {
        if post.is_empty() {
            return Ok(chapters);
        }
        let single_page = !self.site.has(Quirk::AppendReadMoreChapters);
        let mut seen: HashSet<_> = chapters.iter().map(|chapter| chapter.url.clone()).collect();
        while chapters.len() < total {
            let response = self.read_more_request(path, post, offset).await;
            let html = match response {
                Ok(data) => data,
                Err(err) if single_page => return Err(err),
                Err(_) => break,
            };
            let doc = parse::document(&html, self.base()?, &self.site);
            let extra = parse::chapters(&doc, &self.site, path, (self.now)(), self.hide_premium());
            offset = offset.saturating_add(extra.len());
            let before = chapters.len();
            chapters.extend(
                extra
                    .into_iter()
                    .filter(|chapter| seen.insert(chapter.url.clone())),
            );
            if single_page || before == chapters.len() {
                break;
            }
        }
        Ok(chapters)
    }

    async fn read_more_request(
        &self,
        path: &str,
        post: &str,
        offset: usize,
    ) -> Result<String, SourceError> {
        let mut form = Form::new();
        form.add("action", "wp-manga-get-chapters");
        form.add("manga_id", post);
        form.add("offset", offset.to_string());
        let response = self
            .post(self.admin_ajax(), form, Some(path))
            .await?
            .success()?;
        let result: serde_json::Value =
            serde_json::from_slice(&response.body).map_err(|err| error(err.to_string()))?;
        result
            .pointer("/data/html")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .filter(|html| !html.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| error("Missing chapter HTML"))
    }

    pub(crate) async fn fill_card_metadata(
        &self,
        resolved: &mut SManga,
        original: &SManga,
    ) -> Result<(), SourceError> {
        resolved.genres.clone_from(&original.genres);
        resolved.status = original.status;
        let title = resolved.title.as_deref().unwrap_or_default();
        let query = title
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .take(9)
            .collect::<Vec<_>>()
            .join(" ");
        let mut form = Form::new();
        form.add("s", query);
        form.add("post_type", "wp-manga");
        let mut url = self.base()?;
        url.set_query(Some(form.as_str()));
        let doc = self.get_doc(url.into()).await?;
        let card = doc
            .all(&self.site.search_card_selector)
            .into_iter()
            .find(|card| {
                doc.inside_link(*card, ".post-title a")
                    .and_then(|link| doc.url(link, "href"))
                    .is_some_and(|url| url.path() == resolved.url)
            });
        let Some(card) = card else {
            return Ok(());
        };
        resolved.author = joined(card, ".mg_author .summary-content a");
        resolved.artist = joined(card, ".mg_artists .summary-content a");
        let genres = joined_list(card, ".mg_genres a");
        if !genres.is_empty() {
            resolved.genres = genres;
        }
        if let Some(status) = doc.inside(card, ".mg_status .summary-content").map(text) {
            resolved.status = parse::status(&status, &self.site);
        }
        if let Some(alt) = doc
            .inside(card, ".mg_alternative .summary-content")
            .map(text)
            .filter(|alt| alt != title && !alt.to_lowercase().contains("updating"))
            && !resolved.alt_titles.contains(&alt)
        {
            resolved.alt_titles.push(alt);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct RowsResponse {
    data: ChapterRows,
}

#[derive(Deserialize)]
struct ChapterRows {
    rows: Vec<ChapterRow>,
}

#[derive(Deserialize)]
struct ChapterRow {
    url: String,
    title: String,
    meta: String,
}
