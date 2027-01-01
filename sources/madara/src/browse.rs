use std::collections::{HashMap, HashSet};

use ext_common::api::{Filter, FilterChange, MangasPage, SManga, SourceError};
use url::Url;

use crate::filter_labels::local;
use crate::parse::{self, GenreRoute};
use crate::site_browse;
use crate::sites::Quirk;
use crate::{Form, Madara};

pub(crate) const SORT: [(&str, &str); 7] = [
    ("Relevance", ""),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Rating", "rating"),
    ("Trending", "trending"),
    ("Most Views", "views"),
    ("New", "new-manga"),
];
pub(crate) const STATUS: [(&str, &str); 5] = [
    ("Completed", "end"),
    ("Ongoing", "on-going"),
    ("Canceled", "canceled"),
    ("On Hold", "on-hold"),
    ("Upcoming", "upcoming"),
];
const TAXONOMIES: [&str; 3] = ["wp-manga-author", "wp-manga-artist", "wp-manga-release"];

pub(crate) enum Browse {
    Popular,
    Latest,
    Search,
}

pub(crate) fn select(name: &str, labels: impl IntoIterator<Item = impl Into<String>>) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: labels.into_iter().map(Into::into).collect(),
        default: 0,
    }
}

pub(crate) fn group(name: &str, labels: impl IntoIterator<Item = impl Into<String>>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .into_iter()
            .map(|name| Filter::CheckBox {
                name: name.into(),
                default: false,
            })
            .collect(),
    }
}

impl Madara {
    pub(crate) fn html_archive(&self) -> bool {
        self.site.quirks.contains(&Quirk::HtmlArchive)
    }

    pub(crate) async fn load_genres(&self) -> Result<Vec<GenreRoute>, SourceError> {
        if !self.site.supports_filter_fetching {
            return Ok(Vec::new());
        }
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let genres = self.load_site_genres().await?;
        if let Ok(mut cache) = self.genres.lock() {
            *cache = Some(genres.clone());
        }
        Ok(genres)
    }

    pub(crate) fn cached_genres(&self) -> Option<Vec<GenreRoute>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    pub(crate) async fn build_filters(&self) -> Vec<Filter> {
        let genres = self.cached_genres();
        if let Some(mut filters) = site_browse::filters(&self.site, genres.as_deref()) {
            self.append_filter_hint(genres.is_none(), &mut filters)
                .await;
            return filters;
        }
        let label = |text| local(&self.site.lang, text);
        let mut filters = if self.html_archive() {
            Vec::new()
        } else {
            let mut filters: Vec<_> = ["Author", "Artist", "Year of Released"]
                .into_iter()
                .map(|name| Filter::Text {
                    name: label(name).to_owned(),
                    default: String::new(),
                })
                .collect();
            filters.push(group(label("Status"), STATUS.map(|(name, _)| label(name))));
            filters
        };
        filters.push(select(label("Order By"), SORT.map(|(name, _)| label(name))));
        if !self.html_archive() {
            filters.push(select(
                label("Adult Content"),
                ["All", "None", "Only"].map(label),
            ));
        }
        if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
            if self.html_archive() {
                filters.push(select(
                    label("Genres"),
                    std::iter::once(label("All").to_owned())
                        .chain(genres.into_iter().map(|genre| genre.name)),
                ));
            } else {
                filters.push(Filter::Separator {
                    name: String::new(),
                });
                filters.push(Filter::Header {
                    name: label("Genres filter may not work for all sources").to_owned(),
                });
                filters.push(select(label("Genre condition"), ["OR", "AND"].map(label)));
                filters.push(group(
                    label("Genres"),
                    genres.into_iter().map(|genre| genre.name),
                ));
            }
        } else {
            self.append_filter_hint(self.cached_genres().is_none(), &mut filters)
                .await;
        }
        filters
    }

    async fn append_filter_hint(&self, missing: bool, filters: &mut Vec<Filter>) {
        if self.site.supports_filter_fetching && missing {
            let _preload = self.load_genres().await;
            if !self.site.has(Quirk::RecommendationArchive) {
                filters.push(Filter::Separator {
                    name: String::new(),
                });
            }
            filters.push(Filter::Header {
                name: filter_hint(&self.site.lang).to_owned(),
            });
        }
    }

    pub(crate) async fn browse(
        &self,
        page: i32,
        mode: Browse,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(result) = self.site_browse(page, &mode, query, filters).await {
            return result;
        }
        if self.html_archive() {
            return self.html_browse(page, &mode, query, filters).await;
        }
        if query.trim().is_empty() {
            return self.ajax_list(page, &mode, "", filters, false).await;
        }
        let (primary, alternative) = tokio::join!(
            self.ajax_list(page, &mode, query, filters, false),
            self.ajax_list(page, &mode, query, filters, true)
        );
        let mut primary = primary?;
        let alternative = alternative?;
        let mut seen = HashSet::new();
        primary.mangas.extend(alternative.mangas);
        primary
            .mangas
            .retain(|manga| seen.insert(manga.url.clone()));
        primary.has_next_page |= alternative.has_next_page;
        Ok(primary)
    }

    async fn ajax_list(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        filters: &[FilterChange],
        alternative: bool,
    ) -> Result<MangasPage, SourceError> {
        let mut form = Form::new();
        form.add("action", "madara_load_more");
        form.add("page", page.wrapping_sub(1).to_string());
        form.add("template", &self.site.ajax_template);
        form.add("vars[paged]", "1");
        form.add("vars[template]", "archive");
        form.add("vars[posts_per_page]", self.site.page_size.to_string());
        form.add("vars[post_type]", "wp-manga");
        form.add("vars[post_status]", "publish");
        form.add("vars[manga_archives_item_layout]", "big_thumbnail");
        if self.site.filter_non_manga_items {
            form.add("vars[meta_query][0][key]", "_wp_manga_chapter_type");
            form.add("vars[meta_query][0][value]", "manga");
        }
        match mode {
            Browse::Popular => add_sort(&mut form, "views"),
            Browse::Latest => add_sort(&mut form, "latest"),
            Browse::Search => {
                let genres = if change(filters, 9).is_some() {
                    self.load_genres().await?
                } else {
                    Vec::new()
                };
                Self::add_filters(&mut form, filters, &genres);
            }
        }
        if alternative {
            form.add(
                "vars[meta_query][alternative][key]",
                "_wp_manga_alternative",
            );
            form.add("vars[meta_query][alternative][value]", query);
            form.add("vars[meta_query][alternative][compare]", "LIKE");
        } else if !query.trim().is_empty() {
            form.add("vars[s]", query);
        }
        let doc = self.post_doc(self.admin_ajax(), form, None).await?;
        let mut mangas = parse::archive(&doc, &self.site);
        let has_next_page = mangas.len() == self.site.page_size;
        if self.site.has(Quirk::FilterListingLanguage) && self.site.lang != "all" {
            mangas.retain(|manga| {
                let raw = manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.ends_with(" Raw"));
                raw == (self.site.lang == "ko")
            });
        }
        Ok(MangasPage {
            has_next_page,
            mangas,
        })
    }

    fn add_filters(form: &mut Form, filters: &[FilterChange], genres: &[GenreRoute]) {
        let mut tax = 0;
        for (i, taxonomy) in TAXONOMIES.into_iter().enumerate() {
            if let Some(value) = change(filters, i)
                .and_then(|change| change.text_state.as_ref())
                .filter(|text| !text.trim().is_empty())
            {
                form.add(&format!("vars[tax_query][{tax}][taxonomy]"), taxonomy);
                form.add(&format!("vars[tax_query][{tax}][field]"), "name");
                form.add(&format!("vars[tax_query][{tax}][terms]"), value);
                tax += 1;
            }
        }
        let statuses = selected(filters, 3, STATUS.len());
        if !statuses.is_empty() {
            form.add("vars[meta_query][status][key]", "_wp_manga_status");
            form.add("vars[meta_query][status][compare]", "IN");
            for (i, status) in statuses.into_iter().enumerate() {
                form.add(
                    &format!("vars[meta_query][status][value][{i}]"),
                    STATUS.get(status).unwrap_or(&STATUS[0]).1,
                );
            }
        }
        add_sort(form, sort(filters, 4));
        match index(filters, 5) {
            1 => {
                form.add("vars[meta_query][adult][relation]", "OR");
                form.add("vars[meta_query][adult][0][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][0][compare]", "NOT EXISTS");
                form.add("vars[meta_query][adult][1][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][1][value]", "yes");
                form.add("vars[meta_query][adult][1][compare]", "NOT LIKE");
            }
            2 => {
                form.add("vars[meta_query][adult][key]", "manga_adult_content");
                form.add("vars[meta_query][adult][value]", "yes");
                form.add("vars[meta_query][adult][compare]", "LIKE");
            }
            _ => {}
        }
        let selected_genres = selected(filters, 9, genres.len());
        if !selected_genres.is_empty() {
            if index(filters, 8) == 1 {
                form.add(&format!("vars[tax_query][{tax}][operator]"), "AND");
            }
            form.add(
                &format!("vars[tax_query][{tax}][taxonomy]"),
                "wp-manga-genre",
            );
            form.add(&format!("vars[tax_query][{tax}][field]"), "slug");
            for (i, genre) in selected_genres
                .into_iter()
                .filter_map(|idx| genres.get(idx))
                .enumerate()
            {
                form.add(&format!("vars[tax_query][{tax}][terms][{i}]"), &genre.slug);
            }
        }
    }

    async fn html_browse(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let popular_from_home =
            matches!(mode, Browse::Popular) && self.site.quirks.contains(&Quirk::PopularFromHome);
        let order = match mode {
            Browse::Popular if popular_from_home => "",
            Browse::Popular => self.site.popular_order.as_deref().unwrap_or("views"),
            Browse::Latest => self.site.latest_order.as_deref().unwrap_or("latest"),
            Browse::Search => sort(filters, 0),
        };
        let genre_index = index(filters, 1);
        let genre_path = if genre_index == 0 {
            None
        } else {
            self.load_genres()
                .await?
                .get(genre_index - 1)
                .map(|genre| genre.path.clone())
        };
        let direct_search = genre_path.is_none() && !query.trim().is_empty();
        if direct_search && page > 1 && self.site.supports_post_id {
            return Ok(MangasPage::default());
        }
        let url = if direct_search || popular_from_home {
            self.base()?
        } else if let Some(path) = genre_path {
            self.resolve(&path)?
        } else {
            crate::url(&self.archive_root().await?)?
        };
        let mut url = if self.site.archive_page_parameter.is_some()
            || (direct_search && self.site.has(Quirk::SearchQueryPage))
        {
            url
        } else {
            html_page_url(url, page)
        };
        self.set_browse_query(&mut url, order, query, direct_search, page);
        let (mangas, has_next_page, cards) = {
            let doc = match self.get_doc(url.to_string()).await {
                Err(SourceError::Http { code: 404 })
                    if self.site.has(Quirk::ArchivePageThreshold) && !direct_search =>
                {
                    return Ok(MangasPage::default());
                }
                result => result?,
            };
            if self.site.has(Quirk::HomeRedirectMissing)
                && doc.location.path() == "/"
                && doc.location.query().is_none()
            {
                return Ok(MangasPage::default());
            }
            let mangas = parse::archive(&doc, &self.site);
            let next =
                html_browse_has_next(&doc, &self.site, mode, direct_search, page, mangas.len());
            let cards = if direct_search && mangas.is_empty() {
                parse::search_cards(&doc, &self.site)
            } else {
                Vec::new()
            };
            (mangas, next, cards)
        };
        if direct_search && mangas.is_empty() {
            if !self.site.supports_post_id {
                return Ok(MangasPage {
                    mangas: cards,
                    has_next_page,
                });
            }
            return Ok(MangasPage {
                mangas: self.resolve_cards(query, cards).await?,
                has_next_page: false,
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn set_browse_query(
        &self,
        url: &mut Url,
        order: &str,
        query: &str,
        direct_search: bool,
        page: i32,
    ) {
        let mut form = Form::new();
        if !direct_search && !order.is_empty() {
            form.add(&self.site.order_query_parameter, order);
        }
        if !query.trim().is_empty() {
            form.add(&self.site.search_query_parameter, query);
        }
        if direct_search {
            form.add("post_type", "wp-manga");
        }
        if page > 1
            && let Some(param) = self.site.archive_page_parameter.as_deref().or_else(|| {
                (direct_search && self.site.has(Quirk::SearchQueryPage)).then_some("page")
            })
        {
            form.add(param, page.to_string());
        }
        if !form.is_empty() {
            url.set_query(Some(form.as_str()));
        }
    }

    async fn resolve_cards(
        &self,
        query: &str,
        cards: Vec<SManga>,
    ) -> Result<Vec<SManga>, SourceError> {
        let mut ids = HashMap::new();
        for page in 1..=20 {
            let feed = self.feed_ids(query, page).await;
            let Ok(feed) = feed else {
                break;
            };
            let empty = feed.is_empty();
            ids.extend(feed);
            if empty || cards.iter().all(|card| ids.contains_key(&card.url)) {
                break;
            }
        }
        let complete = cards.iter().all(|card| ids.contains_key(&card.url));
        let mut mangas = Vec::new();
        for mut card in cards {
            let id = if complete {
                ids.remove(&card.url)
            } else {
                self.resolve_post_id(&card.url).await?
            };
            if let Some(id) = id {
                card.url = id;
                mangas.push(card);
            }
        }
        Ok(mangas)
    }

    async fn feed_ids(
        &self,
        query: &str,
        page: i32,
    ) -> Result<HashMap<String, String>, SourceError> {
        let mut url = self.base()?;
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().push("feed");
        }
        let mut form = Form::new();
        form.add("post_type", "wp-manga");
        form.add("s", query);
        form.add("paged", page.to_string());
        url.set_query(Some(form.as_str()));
        let response = self
            .net
            .send(
                ext_common::Request::get(url.to_string())
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        rss_items(&response.text())
    }

    async fn resolve_post_id(&self, path: &str) -> Result<Option<String>, SourceError> {
        let url = self.resolve(path)?.to_string();
        let mut request = ext_common::Request::get(&url);
        "HEAD".clone_into(&mut request.method);
        let response = self.net.send(request).await?;
        for (key, value) in response.headers {
            if key.eq_ignore_ascii_case("link")
                && let Some(id) = shortlink(&value)
            {
                return Ok(Some(id));
            }
        }
        Ok(parse::manga_id(&self.get_doc(url).await?, &self.site))
    }
}

fn html_browse_has_next(
    doc: &crate::Document,
    site: &crate::Site,
    mode: &Browse,
    direct_search: bool,
    page: i32,
    count: usize,
) -> bool {
    if site.has(Quirk::ArchiveTotalCount) {
        archive_total_has_next(doc, page)
    } else if site.has(Quirk::ArchivePageThreshold) && !matches!(mode, Browse::Search) {
        count >= site.page_size
    } else {
        (!direct_search || !site.supports_post_id) && doc.first(&site.next_page_selector).is_some()
    }
}

fn archive_total_has_next(doc: &crate::Document, page: i32) -> bool {
    let total = doc
        .first(".c-blog__heading .h4")
        .map(|el| el.text().collect::<String>())
        .and_then(|text| {
            let re = regex::Regex::new(r"\d[\d,.]*").ok()?;
            let digits: String = re
                .find(&text)?
                .as_str()
                .chars()
                .filter(char::is_ascii_digit)
                .collect();
            digits.parse::<i32>().ok()
        });
    let per_page = regex::Regex::new(r#""posts_per_page":(\d+)"#)
        .ok()
        .and_then(|re| {
            doc.all("script").into_iter().find_map(|script| {
                let data: String = script.text().collect();
                if !data.contains("posts_per_page") {
                    return None;
                }
                re.captures(&data)?.get(1)?.as_str().parse::<i32>().ok()
            })
        });
    total
        .zip(per_page)
        .is_some_and(|(total, per_page)| page.saturating_mul(per_page) < total)
}

pub(crate) fn html_page_url(mut url: Url, page: i32) -> Url {
    if page > 1
        && let Ok(mut path) = url.path_segments_mut()
    {
        path.pop_if_empty()
            .push("page")
            .push(&page.to_string())
            .push("");
    }
    url
}

fn rss_items(value: &str) -> Result<HashMap<String, String>, SourceError> {
    let doc = roxmltree::Document::parse(value).map_err(|err| crate::error(err.to_string()))?;
    Ok(doc
        .descendants()
        .filter(|el| el.has_tag_name("item"))
        .filter_map(|item| {
            let link = item.children().find(|el| el.has_tag_name("link"))?.text()?;
            let guid = item.children().find(|el| el.has_tag_name("guid"))?.text()?;
            let link = Url::parse(link).ok()?;
            let id = post_id(guid)?;
            Some((link.path().to_owned(), id))
        })
        .collect())
}

fn post_id(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "p")
        .map(|(_, id)| id.into_owned())
}

fn shortlink(header: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    if !lower.contains("rel=shortlink") && !lower.contains("rel=\"shortlink\"") {
        return None;
    }
    let (_, link) = header.split_once('<')?;
    post_id(link.split_once('>')?.0)
}

pub(crate) fn change(filters: &[FilterChange], position: usize) -> Option<&FilterChange> {
    filters
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position) == Ok(position))
}

pub(crate) fn index(filters: &[FilterChange], position: usize) -> usize {
    change(filters, position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

pub(crate) fn selected(filters: &[FilterChange], position: usize, size: usize) -> Vec<usize> {
    (0..size)
        .filter(|&i| {
            filters
                .iter()
                .rev()
                .filter(|item| usize::try_from(item.position) == Ok(position))
                .filter_map(|item| item.group_change.as_deref())
                .find(|item| usize::try_from(item.position) == Ok(i))
                .and_then(|item| item.check_box_state)
                == Some(true)
        })
        .collect()
}

fn sort(filters: &[FilterChange], position: usize) -> &'static str {
    SORT.get(index(filters, position))
        .map_or("", |(_, value)| value)
}

fn add_sort(form: &mut Form, sort: &str) {
    let key = match sort {
        "latest" => "_latest_update",
        "views" => "_wp_manga_views",
        "trending" => "_wp_manga_week_views_value",
        "alphabet" => {
            form.add("vars[orderby]", "post_title");
            form.add("vars[order]", "ASC");
            return;
        }
        "new-manga" => {
            form.add("vars[orderby]", "date");
            form.add("vars[order]", "DESC");
            return;
        }
        "rating" => {
            form.add(
                "vars[meta_query][query_average_reviews][key]",
                "_manga_avarage_reviews",
            );
            form.add("vars[meta_query][query_average_reviews][compare]", "EXISTS");
            form.add(
                "vars[meta_query][query_total_reviews][key]",
                "_manga_total_votes",
            );
            form.add("vars[meta_query][query_total_reviews][compare]", "EXISTS");
            form.add("vars[orderby][query_average_reviews]", "DESC");
            form.add("vars[orderby][query_total_reviews]", "DESC");
            return;
        }
        _ => return,
    };
    form.add("vars[orderby]", "meta_value_num");
    form.add("vars[meta_key]", key);
    form.add("vars[order]", "DESC");
}

pub(crate) fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        _ => "Tap 'Reset' to load filters",
    }
}
