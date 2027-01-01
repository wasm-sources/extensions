mod date;
mod dto;
mod filters;
mod markdown;
mod prefs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_instant;
use crate::dto::{Pool, Post, UserMeResponse};
use crate::filters::{Selection, build_filter_list};
use crate::markdown::description;
use crate::prefs::Prefs;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://e621.net";
const USER_AGENT: &str = "E621/1.6.2 Keiyoushi (https://github.com/keiyoushi/extensions-source)";
const DELETED_PLACEHOLDER: &str =
    "https://placehold.co/256x256/cccccc/f66151.jpg?text=Post%20Deleted";
const BLOCKED_PLACEHOLDER: &str =
    "https://placehold.co/256x256/cccccc/f66151.jpg?text=Post%20Blocked";
const NO_IMAGE_PLACEHOLDER: &str = "https://placehold.co/256x256/cccccc/f66151.jpg?text=No%20Image";
const VIDEO_EXTENSIONS: [&str; 2] = ["webm", "mp4"];
const MANDATORY_TAGS: &str = "inpool:true -video status:any";
const POOL_PAGE_SIZE: usize = 24;
const POST_PAGE_SIZE: usize = 96;
const POST_BATCH: usize = 200;
const POOL_BATCH: usize = 100;

static TAG_FILTER: std::sync::LazyLock<HashSet<&'static str>> =
    std::sync::LazyLock::new(|| include_str!("tagfilter.txt").split_whitespace().collect());

pub struct E621 {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    prefs: Mutex<Prefs>,
    account_blocked_cache: Mutex<Option<(String, String)>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[must_use]
pub fn encode_query_component(raw: &str) -> String {
    const ENCODED: &str = " \"':;<=>@[]^`{}|/\\?#&!$(),~";
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if !(0x20..0x7f).contains(&byte) || ENCODED.as_bytes().contains(&byte) {
            use std::fmt::Write as _;
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[expect(
    clippy::indexing_slicing,
    reason = "Each nonempty chunk yields six-bit indices into the 64-character alphabet"
)]
fn base64(raw: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
    for chunk in raw.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(char::from(ALPHABET[usize::from(first >> 2)]));
        out.push(char::from(
            ALPHABET[usize::from(((first & 0x03) << 4) | (second >> 4))],
        ));
        out.push(if chunk.len() > 1 {
            char::from(ALPHABET[usize::from(((second & 0x0f) << 2) | (third >> 6))])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(ALPHABET[usize::from(third & 0x3f)])
        } else {
            '='
        });
    }
    out
}

impl E621 {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_580_576_879_040_377_475,
                name: "e621".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("e621 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            prefs: Mutex::new(Prefs::default()),
            account_blocked_cache: Mutex::new(None),
        }
    }

    fn prefs(&self) -> Prefs {
        lock(&self.prefs).clone()
    }

    fn api_request(&self, url: &str) -> Request {
        let prefs = self.prefs();
        let username = prefs.username.trim();
        let api_key = prefs.api_key.trim();
        let mut request = Request::get(url).header("User-Agent", USER_AGENT);
        if !username.is_empty() && !api_key.is_empty() {
            let credentials = base64(format!("{username}:{api_key}").as_bytes());
            request = request.header("Authorization", format!("Basic {credentials}"));
        }
        request
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(self.api_request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("{url}: {error}")))
    }

    fn build_url(&self, page: i32, query: &str, selection: &Selection) -> String {
        let mut url = format!("{BASE_URL}/{}?page={page}", selection.mode_path());
        if selection.mode_path() == "pools.json" {
            url.push_str("&search%5Border%5D=");
            url.push_str(selection.order_value());
            url.push_str("&limit=24");
            let category = selection.category_value();
            if !category.is_empty() {
                url.push_str("&search%5Bcategory%5D=");
                url.push_str(category);
            }
            if selection.active_only {
                url.push_str("&search%5Bis_active%5D=true");
            }
            if !query.is_empty() {
                url.push_str("&search%5Bname_matches%5D=");
                url.push_str(&encode_query_component(&format!(
                    "*{}*",
                    query.trim().replace(' ', "_")
                )));
            }
            if !selection.description.is_empty() {
                url.push_str("&search%5Bdescription_matches%5D=");
                url.push_str(&encode_query_component(&selection.description));
            }
            return url;
        }
        let prefs = self.prefs();
        let mut tags = format!(
            "{MANDATORY_TAGS} {} {} {}",
            prefs.required_tags_query(),
            prefs.blocked_tags_query(),
            selection.tags
        )
        .trim()
        .to_owned();
        if !query.is_empty() {
            let _formatted = write!(tags, " *{}*", query.trim().replace(' ', "_"));
        }
        let order_tag = selection.order_tag_value();
        if !order_tag.is_empty() {
            tags = format!("order:{order_tag} {tags}");
        }
        let date = selection.date_value();
        if !date.is_empty() {
            tags = format!("date:{date} {tags}");
        }
        if selection.first_page && selection.end_page {
            tags.push_str(" ( ~first_page ~end_page )");
        } else if selection.first_page {
            tags.push_str(" first_page");
        } else if selection.end_page {
            tags.push_str(" end_page");
        }
        url.push_str("&limit=96&tags=");
        url.push_str(&encode_query_component(&tags));
        url.push_str("&mode=extended");
        url
    }

    async fn get_manga_list(
        &self,
        page: i32,
        query: &str,
        selection: &Selection,
    ) -> Result<MangasPage, SourceError> {
        let url = self.build_url(page, query, selection);
        if selection.mode_path() == "pools.json" {
            let pools: Vec<Pool> = self.fetch_json(&url).await?;
            let has_next_page = pools.len() >= POOL_PAGE_SIZE;
            self.parse_pool_list(&pools, has_next_page).await
        } else {
            let posts: Vec<Post> = self.fetch_json(&url).await?;
            let pool_ids: Vec<i64> = posts
                .iter()
                .flat_map(|post| post.pool_ids.iter().copied())
                .collect();
            let pools = self.batch_fetch_pools(&pool_ids).await?;
            let has_next_page = posts.len() >= POST_PAGE_SIZE;
            self.parse_pool_list(&pools, has_next_page).await
        }
    }

    async fn parse_pool_list(
        &self,
        pools: &[Pool],
        has_next_page: bool,
    ) -> Result<MangasPage, SourceError> {
        let first_posts: Vec<i64> = pools
            .iter()
            .filter_map(|pool| pool.post_ids.first().copied())
            .collect();
        let thumbnails = self.batch_fetch_post_samples(&first_posts).await?;
        let mangas = pools
            .iter()
            .map(|pool| SManga {
                url: pool.id.to_string(),
                title: Some(pool.name.replace('_', " ")),
                thumbnail_url: pool
                    .post_ids
                    .first()
                    .and_then(|id| thumbnails.get(id).cloned()),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn batch_fetch_posts(&self, post_ids: &[i64]) -> Result<Vec<Post>, SourceError> {
        if post_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for chunk in post_ids.chunks(POST_BATCH) {
            let tag_query = format!("status:all id:{}", csv(chunk));
            let url = format!(
                "{BASE_URL}/posts.json?tags={}&limit={}&mode=extended",
                encode_query_component(&tag_query),
                chunk.len()
            );
            let mut posts: Vec<Post> = self.fetch_json(&url).await?;
            posts.sort_by_key(|post| position(chunk, post.id));
            out.extend(posts);
        }
        Ok(out)
    }

    async fn batch_fetch_pools(&self, pool_ids: &[i64]) -> Result<Vec<Pool>, SourceError> {
        if pool_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::new();
        let distinct: Vec<i64> = pool_ids
            .iter()
            .copied()
            .filter(|id| seen.insert(*id))
            .collect();
        let mut out = Vec::new();
        for chunk in distinct.chunks(POOL_BATCH) {
            let url = format!(
                "{BASE_URL}/pools.json?search%5Border%5D=id_desc&search%5Bid%5D={}&limit={}",
                encode_query_component(&csv(chunk)),
                chunk.len()
            );
            let mut pools: Vec<Pool> = self.fetch_json(&url).await?;
            pools.sort_by_key(|pool| position(chunk, pool.id));
            out.extend(pools);
        }
        Ok(out)
    }

    async fn batch_fetch_post_samples(
        &self,
        post_ids: &[i64],
    ) -> Result<HashMap<i64, String>, SourceError> {
        let mut map = HashMap::new();
        for post in self.batch_fetch_posts(post_ids).await? {
            if let Some(webp) = post.files.preview.webp {
                map.insert(post.id, webp);
            }
        }
        Ok(map)
    }

    async fn pool_details(&self, manga: &mut SManga, pool: &Pool) -> Result<(), SourceError> {
        let prefs = self.prefs();
        #[expect(clippy::cast_precision_loss, reason = "pool sizes are small")]
        #[expect(clippy::cast_possible_truncation, reason = "pool sizes are small")]
        #[expect(
            clippy::as_conversions,
            clippy::cast_sign_loss,
            reason = "pool sizes are positive"
        )]
        let cutoff = (pool.post_ids.len() as f64 * 0.2) as usize;
        let posts = if prefs.better_details {
            let start = cutoff.min(pool.post_ids.len());
            let selected: Vec<i64> = pool
                .post_ids
                .get(start..)
                .ok_or_else(|| SourceError::Other("invalid post_ids index".to_owned()))?
                .iter()
                .copied()
                .take(40)
                .collect();
            self.batch_fetch_posts(&selected).await?
        } else {
            Vec::new()
        };
        let mut artists: Vec<String> = Vec::new();
        for tag in posts
            .iter()
            .flat_map(|post| post.tags.get("artist").map_or(&[][..], Vec::as_slice))
        {
            let tag = tag.clone();
            if !artists.contains(&tag) {
                artists.push(tag);
            }
        }
        let rating = if posts.iter().any(|post| post.rating == "e") {
            "rating:Explicit, "
        } else if posts.iter().any(|post| post.rating == "q") {
            "rating:Questionable, "
        } else if posts.iter().any(|post| post.rating == "s") {
            "rating:Safe, "
        } else {
            ""
        };
        let mut scores: Vec<i64> = posts.iter().map(|post| post.stats.score.total).collect();
        scores.sort_unstable();
        let median = scores.get(posts.len() / 2).copied().unwrap_or(-99_999);
        let score = if median == -99_999 {
            String::new()
        } else {
            format!("score:>{}, ", median - 1)
        };
        let tags = genre_tags(&posts);
        let genre = format!("{rating}{score}{}", tags.join(", "));
        let author = artists
            .iter()
            .filter(|artist| !TAG_FILTER.contains(artist.as_str()))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");

        manga.url = pool.id.to_string();
        manga.title = Some(pool.name.replace('_', " "));
        manga.description = description(pool.description.as_deref());
        manga.status = match pool.is_active {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        };
        manga.genre = (!genre.is_empty()).then_some(genre);
        manga.author = (!author.is_empty()).then_some(author);
        Ok(())
    }

    async fn pool_chapters(&self, pool: &Pool) -> Result<Vec<SChapter>, SourceError> {
        let post_ids = &pool.post_ids;
        let title = pool.name.replace('_', " ");
        if post_ids.is_empty() {
            return Ok(Vec::new());
        }
        let prefs = self.prefs();
        let configured = prefs.split_chapters_value().to_owned();
        let split = if configured != "chapters" || prefs.better_details {
            configured
        } else {
            "merged".to_owned()
        };
        match split.as_str() {
            "chapters" => self.split_chapter_list(pool, &title).await,
            "posts" => {
                let mut chapters: Vec<SChapter> = post_ids
                    .iter()
                    .enumerate()
                    .map(|(index, post_id)| SChapter {
                        name: format!("Post #{post_id}"),
                        url: format!("/posts/{post_id}"),
                        #[expect(
                            clippy::as_conversions,
                            clippy::cast_precision_loss,
                            reason = "chapter_number is f32 (ADR-010)"
                        )]
                        chapter_number: (index + 1) as f32,
                        date_upload: parse_instant(&pool.updated_at),
                        ..SChapter::default()
                    })
                    .collect();
                chapters.reverse();
                Ok(chapters)
            }
            "merged" => Ok(vec![SChapter {
                name: format!("Pool #{} ({} pages)", pool.id, post_ids.len()),
                url: format!("/pools/{}", pool.id),
                chapter_number: 1.0,
                date_upload: parse_instant(&pool.updated_at),
                ..SChapter::default()
            }]),
            _ => Ok(Vec::new()),
        }
    }

    async fn split_chapter_list(
        &self,
        pool: &Pool,
        title: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let posts = self.batch_fetch_posts(&pool.post_ids).await?;
        let mut pool_ids: Vec<i64> = Vec::new();
        for post in &posts {
            for id in &post.pool_ids {
                if *id != pool.id && !pool_ids.contains(id) {
                    pool_ids.push(*id);
                }
            }
        }
        let sub_pools: HashMap<i64, Pool> = self
            .batch_fetch_pools(&pool_ids)
            .await?
            .into_iter()
            .filter(|sub| sub.post_ids.len() <= pool.post_ids.len())
            .map(|sub| (sub.id, sub))
            .collect();
        let mut used: HashSet<i64> = HashSet::new();
        let mut chapters: Vec<SChapter> = Vec::new();
        let mut count = 0;
        for post in &posts {
            if post.pool_ids.iter().any(|id| used.contains(id)) {
                continue;
            }
            let smallest = sub_pools
                .iter()
                .filter(|(id, sub)| {
                    !used.contains(id)
                        && sub
                            .post_ids
                            .iter()
                            .take(5)
                            .any(|candidate| *candidate == post.id)
                })
                .min_by_key(|(_, sub)| sub.post_ids.len())
                .map(|(id, _)| *id);
            let Some(sub_id) = smallest else {
                count += 1;
                chapters.push(SChapter {
                    name: format!("Post #{}", post.id),
                    url: format!("/posts/{}", post.id),
                    #[expect(
                        clippy::as_conversions,
                        clippy::cast_precision_loss,
                        reason = "chapter_number is f32 (ADR-010)"
                    )]
                    chapter_number: count as f32,
                    date_upload: parse_instant(&post.created_at),
                    ..SChapter::default()
                });
                continue;
            };
            let Some(sub) = sub_pools.get(&sub_id) else {
                continue;
            };
            let mut chapter_title = sub.name.replace('_', " ");
            if chapter_title == title {
                chapter_title = format!("Chapter {count}");
            }
            used.insert(sub.id);
            count += 1;
            chapters.push(SChapter {
                name: format!("{chapter_title} ({} pages)", sub.post_ids.len()),
                url: format!("/pools/{}", sub.id),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter_number is f32 (ADR-010)"
                )]
                chapter_number: count as f32,
                date_upload: parse_instant(&sub.updated_at),
                ..SChapter::default()
            });
        }
        chapters.reverse();
        if chapters.len() / 2 <= used.len() {
            Ok(chapters)
        } else {
            Ok(vec![SChapter {
                name: format!("\u{200b}{title} ({} pages)", pool.post_ids.len()),
                url: format!("/pools/{}", pool.id),
                chapter_number: 1.0,
                date_upload: parse_instant(&pool.updated_at),
                ..SChapter::default()
            }])
        }
    }

    fn extract_image_url(post: &Post, full_resolution: bool) -> Option<String> {
        if full_resolution && !VIDEO_EXTENSIONS.contains(&post.files.meta.ext.as_str()) {
            post.files.original.url.clone()
        } else {
            post.files.sample.webp.clone()
        }
    }

    async fn fetch_account_blocked_tags(&self, prefs: &Prefs) -> Result<String, SourceError> {
        let username = prefs.username.trim();
        let api_key = prefs.api_key.trim();
        if username.is_empty() || api_key.is_empty() {
            return Ok(String::new());
        }
        let credentials = format!("{username}:{api_key}");
        if let Some((cached_credentials, cached)) = lock(&self.account_blocked_cache).as_ref()
            && *cached_credentials == credentials
        {
            return Ok(cached.clone());
        }
        let response: UserMeResponse = self
            .fetch_json(&format!("{BASE_URL}/users/me.json"))
            .await?;
        let blocked = response.blocked_tags().unwrap_or_default().to_owned();
        *lock(&self.account_blocked_cache) = Some((credentials, blocked.clone()));
        Ok(blocked)
    }
}

fn position(chunk: &[i64], id: i64) -> i64 {
    chunk
        .iter()
        .position(|candidate| *candidate == id)
        .map_or(-1, |index| i64::try_from(index).unwrap_or(i64::MAX))
}

fn csv(values: &[i64]) -> String {
    values
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn genre_tags(posts: &[Post]) -> Vec<String> {
    const GENRES: [(&str, usize); 5] = [
        ("lore", 5),
        ("general", 15),
        ("species", 5),
        ("character", 5),
        ("copyright", 3),
    ];
    let mut tagged: Vec<(&str, Vec<String>)> = Vec::new();
    for post in posts {
        for genre in GENRES.iter().map(|(genre, _)| *genre) {
            if let Some(tags) = post.tags.get(genre) {
                for tag in tags {
                    match tagged.iter_mut().find(|(name, _)| *name == genre) {
                        Some((_, list)) => list.push(tag.clone()),
                        None => tagged.push((genre, vec![tag.clone()])),
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (genre, tags) in tagged {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for tag in tags {
            if TAG_FILTER.contains(tag.as_str()) {
                continue;
            }
            match counts.iter_mut().find(|(name, _)| *name == tag) {
                Some((_, count)) => *count += 1,
                None => counts.push((tag, 1)),
            }
        }
        counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let limit = GENRES
            .iter()
            .find(|(name, _)| *name == genre)
            .map_or(0, |(_, limit)| *limit);
        out.extend(counts.into_iter().take(limit).map(|(tag, _)| tag));
    }
    out
}

fn is_blocked(post: &Post, blocked_groups: &[Vec<String>]) -> bool {
    if blocked_groups.is_empty() {
        return false;
    }
    let all_tags: Vec<&String> = post.tags.values().flatten().collect();
    blocked_groups
        .iter()
        .any(|group| group.iter().all(|tag| all_tags.contains(&tag)))
}

#[async_trait]
impl Source for E621 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let prefs = self.prefs();
        Ok(build_filter_list(&prefs.category))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.prefs().build())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = lock(&self.prefs);
            match (position, value) {
                (0, PrefValue::Bool(value)) => prefs.full_resolution = value,
                (1, PrefValue::Bool(value)) => prefs.better_details = value,
                (2, PrefValue::Text(value)) => prefs.split_chapters = value,
                (3, PrefValue::Text(value)) => prefs.username = value,
                (4, PrefValue::Text(value)) => prefs.api_key = value,
                (5, PrefValue::Bool(value)) => prefs.account_blocked_tags = value,
                (6, PrefValue::Bool(value)) => prefs.tag_mode_enable = value,
                (7, PrefValue::Text(value)) => prefs.popular_mode = value,
                (8, PrefValue::Text(value)) => prefs.blocked_tags = value,
                (9, PrefValue::Text(value)) => prefs.required_tags = value,
                (10, PrefValue::Text(value)) => prefs.score_thresh = value,
                (11, PrefValue::Text(value)) => prefs.category = value,
                _ => {}
            }
        }
        Ok(lock(&self.prefs).build())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selection = Selection::popular(&self.prefs());
        self.get_manga_list(page, "", &selection).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let selection = Selection::latest(&self.prefs());
        self.get_manga_list(page, "", &selection).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs();
        let selection = Selection::from_changes(filters, &prefs.category);
        self.get_manga_list(page, query, &selection).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/pools/{}.json", manga.url);
        let pool: Pool = self.fetch_json(&url).await?;
        let mut updated_manga = manga.clone();
        if fetch_details {
            self.pool_details(&mut updated_manga, &pool).await?;
            updated_manga.initialized = true;
        }
        let updated_chapters = if fetch_chapters {
            self.pool_chapters(&pool).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/pools/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let prefs = self.prefs();
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let url =
            Url::parse(&chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let segments: Vec<String> = url
            .path_segments()
            .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
        let blocked_groups: Vec<Vec<String>> = if prefs.account_blocked_tags {
            self.fetch_account_blocked_tags(&prefs)
                .await?
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| line.split_whitespace().map(str::to_owned).collect())
                .collect()
        } else {
            Vec::new()
        };
        let post_ids: Vec<i64> = match segments.first().map(String::as_str) {
            Some("posts") => vec![
                segments
                    .last()
                    .and_then(|segment| segment.parse::<i64>().ok())
                    .unwrap_or_default(),
            ],
            Some("pools") => {
                let pool_id = segments.last().cloned().unwrap_or_default();
                let pool: Pool = self
                    .fetch_json(&format!("{BASE_URL}/pools/{pool_id}.json"))
                    .await?;
                pool.post_ids
            }
            _ => return Err(SourceError::Other("Unsupported chapter url".to_owned())),
        };
        if post_ids.is_empty() {
            return Ok(Vec::new());
        }
        let posts = self.batch_fetch_posts(&post_ids).await?;
        let post_map: HashMap<i64, Post> = posts.into_iter().map(|post| (post.id, post)).collect();
        Ok(post_ids
            .iter()
            .enumerate()
            .map(|(index, post_id)| {
                let image_url = match post_map.get(post_id) {
                    None => DELETED_PLACEHOLDER.to_owned(),
                    Some(post) if post.flags.deleted => DELETED_PLACEHOLDER.to_owned(),
                    Some(post) if is_blocked(post, &blocked_groups) => {
                        BLOCKED_PLACEHOLDER.to_owned()
                    }
                    Some(post) => Self::extract_image_url(post, prefs.full_resolution)
                        .unwrap_or_else(|| NO_IMAGE_PLACEHOLDER.to_owned()),
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Ok(page.url.clone()),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_pool_urls_in_the_recorded_order() {
        let source = E621::new("all", Net::Tape("unused".into()), Arc::new(|| 0));
        let selection = Selection::from_changes(&[], "series");
        assert_eq!(
            source.build_url(1, "love", &selection),
            "https://e621.net/pools.json?page=1&search%5Border%5D=updated_at&limit=24&search%5Bcategory%5D=series&search%5Bname_matches%5D=*love*"
        );
        let selection = Selection::popular(&Prefs::default());
        assert_eq!(
            source.build_url(2, "", &selection),
            "https://e621.net/posts.json?page=2&limit=96&tags=inpool%3Atrue%20-video%20status%3Aany%20score%3A%3E10%20-%28%20gore%20necrophilia%20%29%20-%28%20gore%20sex%20%29%20-mutilation%20-snuff%20-torture%20-gore_focus%20-character_prepared_as_food%20-castration%20-feces%20-urine%20-diaper%20-fart%20-burp_cloud%20order%3Ascore%20date%3Ayear&mode=extended"
        );
    }

    #[test]
    fn signs_in_with_basic_auth() {
        assert_eq!(base64(b"user:key"), "dXNlcjprZXk=");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }

    #[test]
    fn picks_the_sample_or_the_original_file() {
        let post: Post = serde_json::from_str(
            r#"{
                "id": 1,
                "flags": {"deleted": false},
                "files": {
                    "meta": {"ext": "png"},
                    "original": {"url": "https://e621.net/original.png"},
                    "preview": {"webp": "https://e621.net/preview.webp"},
                    "sample": {"webp": "https://e621.net/sample.webp"}
                },
                "stats": {"score": {"total": 1}},
                "pools": [],
                "created_at": "2024-03-05T04:07:08.000Z",
                "rating": "s"
            }"#,
        )
        .unwrap();
        assert_eq!(
            E621::extract_image_url(&post, false).as_deref(),
            Some("https://e621.net/sample.webp")
        );
        assert_eq!(
            E621::extract_image_url(&post, true).as_deref(),
            Some("https://e621.net/original.png")
        );
    }

    #[test]
    fn counts_blocked_tag_groups() {
        let post: Post = serde_json::from_str(
            r#"{
                "id": 1,
                "flags": {"deleted": false},
                "files": {"meta": {"ext": "png"}, "original": {"url": null},
                    "preview": {"webp": null}, "sample": {"webp": null}},
                "tags": {"general": ["gore", "sex"]},
                "stats": {"score": {"total": 1}},
                "pools": [],
                "created_at": "2024-03-05T04:07:08.000Z",
                "rating": "s"
            }"#,
        )
        .unwrap();
        assert!(is_blocked(
            &post,
            &[vec!["gore".to_owned(), "sex".to_owned()]]
        ));
        assert!(!is_blocked(
            &post,
            &[vec!["gore".to_owned(), "snuff".to_owned()]]
        ));
        assert!(!is_blocked(&post, &[]));
    }
}
