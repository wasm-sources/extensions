use ext_common::api::{Filter, FilterChange, MangasPage, SourceError, TriState};
use url::Url;

use crate::browse::{Browse, SORT, STATUS, change, group, html_page_url, index, select, selected};
use crate::parse::{self, GenreRoute};
use crate::sites::{Quirk, Site};
use crate::{Form, Madara};

const AQUA_SORT: &[(&str, &str)] = &[
    ("Latest", "latest"),
    ("Rating", "views"),
    ("New", "new-manga"),
    ("A-Z", "alphabet"),
];
const VIP_SORT: &[(&str, &str)] = &[
    ("Relevance", ""),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Trending", "trending"),
    ("Most views", "views"),
    ("New", "new-manga"),
    ("Bookmarks", "bookmarks"),
];
const WORK_SORT: &[(&str, &str)] = &[
    ("Atualiza\u{e7}\u{f5}es", ""),
    ("Adicionadas recentemente", "newest"),
    ("Nome: A\u{2013}Z", "alphabet"),
    ("Nota", "rating"),
];
const WORK_TYPE: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Manhwa", "Manhwa"),
    ("Pornhwa", "Pornhwa"),
    ("Doujin", "Doujin"),
    ("Doujinshi", "Doujinshi"),
];
const WORK_STATUS: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Em andamento", "on-going"),
    ("Completa", "end"),
    ("Cancelada", "canceled"),
    ("Em espera", "on-hold"),
    ("Em breve", "upcoming"),
];
const WORK_CHAPTERS: &[(&str, &str)] = &[
    ("Qualquer quantidade", ""),
    ("De 1 a 50", "short"),
    ("De 51 a 100", "medium"),
    ("Mais de 100", "long"),
];
const ONGOING_FIRST: [(&str, &str); 5] = [STATUS[1], STATUS[0], STATUS[2], STATUS[3], STATUS[4]];
const QUERY_STATUS: [(&str, &str); 3] = [
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Canceled", "drop"),
];

fn dropdown(name: &str, values: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

fn header(name: &str) -> Filter {
    Filter::Header {
        name: name.to_owned(),
    }
}

pub(crate) fn filters(site: &Site, genres: Option<&[GenreRoute]>) -> Option<Vec<Filter>> {
    let order = || dropdown("Order By", &SORT, 0);
    let groups = |options: &[(&str, &str)]| group("Status", options.iter().map(|(name, _)| *name));
    let routes = genres.unwrap_or_default();
    let partition = |kind| route_labels(routes, kind);
    let genre_labels = || partition(primary_routes(site));
    let has_genres = genre_labels().next().is_some();
    let adult = || select("Adult Content", ["All", "None", "Only"]);
    let authors = || [text("Author"), text("Artist"), text("Year of Released")];
    if site.has(Quirk::EmptyFilters) {
        return Some(if site.has(Quirk::RecommendationArchive) && has_genres {
            vec![select(
                "Genres",
                std::iter::once("All").chain(genre_labels()),
            )]
        } else {
            Vec::new()
        });
    }
    if site.has(Quirk::BlazeArchive) {
        let mut filters = vec![
            select("Sort", ["Latest", "Popular", "Top rated", "Newest", "A-Z"]),
            select("Status", ["All", "Ongoing", "Completed"]),
        ];
        if has_genres {
            filters.push(select(
                "Genre",
                std::iter::once("All").chain(genre_labels()),
            ));
        }
        return Some(filters);
    }
    if site.has(Quirk::LanguageArchiveFilters)
        || site.has(Quirk::MatureCookie)
        || site.has(Quirk::TagPageFilters)
    {
        return Some(extended_filters(site, routes));
    }
    let out = if site.has(Quirk::QueryGenreArchive) {
        let mut filters = vec![dropdown("Order By", AQUA_SORT, 1)];
        if has_genres {
            filters.push(select("Genres", genre_labels()));
        }
        filters
    } else if site.has(Quirk::VipEarlyAccess) {
        let mut filters = vec![
            text("Artist"),
            text("Year of Released"),
            groups(&STATUS),
            dropdown("Order By", VIP_SORT, 0),
        ];
        if has_genres {
            filters.extend([
                select("Genre condition", ["OR", "AND"]),
                group("Genres", genre_labels()),
            ]);
        }
        filters
    } else if site.has(Quirk::QueryPageArchive) && !site.has(Quirk::WorkCatalogueFilters) {
        let mut filters = vec![order(), groups(&QUERY_STATUS), adult()];
        filters.extend(authors());
        if has_genres {
            filters.extend([
                select("Genre condition", ["OR", "AND"]),
                group("Genres", genre_labels()),
            ]);
        }
        filters
    } else if site.has(Quirk::WorkCatalogueFilters) {
        work_filters(genres.unwrap_or_default())
    } else if site.has(Quirk::AdvancedSearchOnly) {
        let mut filters = vec![
            order(),
            groups(&ONGOING_FIRST),
            separator(),
            group("Genres", genre_labels()),
            Filter::CheckBox {
                name: "Match all selected genres".to_owned(),
                default: true,
            },
            select(
                "Content Rating",
                ["All (include 18+)", "Exclude 18+", "Only 18+"],
            ),
            separator(),
        ];
        filters.extend(authors());
        filters
    } else {
        return None;
    };
    Some(out)
}

fn primary_routes(site: &Site) -> Option<&str> {
    if site.has(Quirk::TagPageFilters) {
        Some("comic-genre")
    } else if site.has(Quirk::LanguageArchiveFilters) {
        Some("manga-genre")
    } else if site.has(Quirk::MatureCookie) {
        Some("genre")
    } else {
        None
    }
}

fn route_labels<'a>(routes: &'a [GenreRoute], kind: Option<&str>) -> impl Iterator<Item = &'a str> {
    kind_routes(routes, kind)
        .into_iter()
        .map(|route| route.name.as_str())
}

fn kind_routes<'a>(routes: &'a [GenreRoute], kind: Option<&str>) -> Vec<&'a GenreRoute> {
    routes
        .iter()
        .filter(|route| {
            kind.is_none_or(|kind| {
                route.path.trim_start_matches('/').split('/').next() == Some(kind)
            })
        })
        .collect()
}

fn extended_filters(site: &Site, routes: &[GenreRoute]) -> Vec<Filter> {
    let labels = || route_labels(routes, primary_routes(site));
    let has_genres = labels().next().is_some();
    if site.has(Quirk::LanguageArchiveFilters) {
        let mut filters = vec![dropdown("Order By", &SORT, 0)];
        let mut languages = route_labels(routes, Some("manga-author")).peekable();
        if languages.peek().is_some() {
            filters.push(select("Language", std::iter::once("All").chain(languages)));
        }
        if has_genres {
            filters.push(select("Genres", std::iter::once("All").chain(labels())));
        }
        filters.push(header(
            "With a search text, the site ignores the genre when a language is chosen",
        ));
        return filters;
    }
    if site.has(Quirk::TagPageFilters) {
        let mut filters = vec![dropdown("Order By", &SORT[..6], 1)];
        if has_genres {
            filters.push(group("Genres", labels()));
        }
        filters.extend([
            group("Status", ONGOING_FIRST.map(|(name, _)| name)),
            text("Characters"),
            text("Artists"),
        ]);
        let mut parodies = route_labels(routes, Some("comic-tag")).peekable();
        if parodies.peek().is_some() {
            filters.push(select("Parodies", std::iter::once("Any").chain(parodies)));
        }
        return filters;
    }
    let mut filters = vec![
        text("Author"),
        text("Artist"),
        text("Year of Released"),
        group("Status", STATUS.map(|(name, _)| name)),
        dropdown("Order By", &SORT, 0),
        select("Adult Content", ["All", "None", "Only"]),
    ];
    if has_genres {
        filters.extend([
            separator(),
            select("Genre condition", ["OR", "AND"]),
            group("Genres", labels()),
        ]);
    }
    let mut tags = route_labels(routes, Some("tag")).peekable();
    if tags.peek().is_some() {
        filters.extend([
            separator(),
            header("Tag ignores the search text and other filters, except Order By"),
            select("Tag", std::iter::once("All").chain(tags)),
        ]);
    }
    filters
}

fn work_filters(genres: &[GenreRoute]) -> Vec<Filter> {
    let mut filters = vec![
        dropdown("Ordenar por", WORK_SORT, 0),
        dropdown("Tipo", WORK_TYPE, 0),
        dropdown("Status", WORK_STATUS, 0),
        dropdown("Quantidade de cap\u{ed}tulos", WORK_CHAPTERS, 0),
        text("Ano de lan\u{e7}amento"),
    ];
    if !genres.is_empty() {
        filters.push(Filter::Group {
            name: "G\u{ea}neros".to_owned(),
            filters: genres
                .iter()
                .map(|genre| genre.name.as_str())
                .map(|name| Filter::TriState {
                    name: name.to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        });
    }
    filters
}

fn value<'a>(options: &[(&str, &'a str)], state: usize) -> &'a str {
    options.get(state).map_or("", |(_, value)| value)
}

fn selection(changes: &[FilterChange], position: usize, default: usize) -> usize {
    change(changes, position).map_or(default, |_| index(changes, position))
}

fn add(form: &mut Form, key: &str, val: &str) {
    if !val.is_empty() {
        form.add(key, val);
    }
}

fn texts(form: &mut Form, changes: &[FilterChange], fields: &[(usize, &str)]) {
    for &(pos, key) in fields {
        if let Some(text) = change(changes, pos).and_then(|c| c.text_state.as_deref()) {
            add(form, key, text.trim());
        }
    }
}

fn statuses(form: &mut Form, changes: &[FilterChange], pos: usize, options: &[(&str, &str)]) {
    for state in selected(changes, pos, options.len()) {
        form.add("status[]", value(options, state));
    }
}

fn genres(form: &mut Form, routes: &[GenreRoute], changes: &[FilterChange], pos: usize) {
    for index in selected(changes, pos, routes.len()) {
        if let Some(route) = routes.get(index) {
            form.add("genre[]", &route.slug);
        }
    }
}

fn advanced_params(site: &Site, changes: &[FilterChange], routes: &[GenreRoute], form: &mut Form) {
    let sorting = |position| value(&SORT, index(changes, position));
    let adult = |position| {
        value(
            &[("All", ""), ("None", "0"), ("Only", "1")],
            index(changes, position),
        )
    };
    if site.has(Quirk::VipEarlyAccess) {
        texts(form, changes, &[(0, "artist"), (1, "release")]);
        statuses(form, changes, 2, &STATUS);
        add(form, "m_orderby", value(VIP_SORT, index(changes, 3)));
        genres(form, routes, changes, 6);
    } else if site.has(Quirk::MatureCookie) {
        texts(
            form,
            changes,
            &[(0, "author"), (1, "artist"), (2, "release")],
        );
        statuses(form, changes, 3, &STATUS);
        add(form, "m_orderby", sorting(4));
        add(form, "adult", adult(5));
        genres(form, routes, changes, 8);
    } else if site.has(Quirk::QueryPageArchive) {
        add(form, "orderby", sorting(0));
        statuses(form, changes, 1, &QUERY_STATUS);
        add(form, "adult", adult(2));
        texts(
            form,
            changes,
            &[(3, "author"), (4, "artist"), (5, "release")],
        );
        genres(form, routes, changes, 7);
    } else {
        add(form, "m_orderby", sorting(0));
        statuses(form, changes, 1, &ONGOING_FIRST);
        genres(form, routes, changes, 3);
        if change(changes, 4).and_then(|c| c.check_box_state) == Some(true)
            && !selected(changes, 3, routes.len()).is_empty()
        {
            form.add("op", "1");
        }
        add(form, "adult", adult(5));
        texts(
            form,
            changes,
            &[(7, "author"), (8, "artist"), (9, "release")],
        );
    }
}

impl Madara {
    pub(crate) async fn load_site_genres(&self) -> Result<Vec<GenreRoute>, SourceError> {
        let site = &self.site;
        if site.has(Quirk::JsonGenreRoutes) {
            let response = self
                .send(
                    ext_common::Request::get(format!(
                        "{}/wp-json/madara-child/v1/genres",
                        self.base_url()
                    ))
                    .header("X-Requested-With", "XMLHttpRequest"),
                )
                .await?
                .success()?;
            let rows: Vec<Vec<serde_json::Value>> = serde_json::from_slice(&response.body)
                .map_err(|err| crate::error(err.to_string()))?;
            return Ok(rows
                .iter()
                .filter_map(|row| {
                    Some(genre_route(
                        row.get(1)?.as_str()?.to_owned(),
                        crate::url(row.get(3)?.as_str()?).ok()?.path(),
                    ))
                })
                .collect());
        }
        if site.has(Quirk::TagPageFilters) {
            let (genres, parodies) = tokio::join!(
                self.tag_page("all-genres2", "comic-genre"),
                self.tag_page("all-parodies", "comic-tag")
            );
            let mut genres = genres?;
            genres.extend(parodies?);
            return Ok(genres);
        }
        let url = if site.has(Quirk::FilterFromHome) || site.has(Quirk::RecommendationArchive) {
            self.base_url()
        } else if site.has(Quirk::FilterFromSearch) {
            format!("{}/?s=&post_type=wp-manga", self.base_url())
        } else {
            self.archive_root().await?
        };
        let response = self.send(ext_common::Request::get(url)).await?.success()?;
        let mut genres = self.parse_site_genres(&self.document(&response)?);
        if site.has(Quirk::MatureCookie) {
            genres.extend(self.sitemap_tags().await?);
        }
        Ok(genres)
    }

    fn parse_site_genres(&self, doc: &crate::html::Document) -> Vec<GenreRoute> {
        let site = &self.site;
        if site.has(Quirk::RecommendationArchive) {
            return doc
                .all("button.genre[data-genre]")
                .into_iter()
                .filter_map(|el| {
                    let slug = el.attr("data-genre")?.to_owned();
                    let name = crate::html::text(el);
                    (!slug.is_empty() && !name.is_empty()).then(|| GenreRoute {
                        name,
                        path: format!("/{}/{slug}/", site.genre_directory),
                        slug,
                    })
                })
                .collect();
        }
        if site.has(Quirk::LanguageArchiveFilters) {
            let mut genres = parse::filter_genres(doc, site);
            genres.extend(
                doc.all(".second-menu a[href*='/manga-author/']")
                    .into_iter()
                    .filter_map(|el| parse::genre_route(doc, el)),
            );
            return genres;
        }
        if site.has(Quirk::QueryGenreArchive) {
            return doc
                .all("div.aqua-genre-pills a.aqua-filter-pill")
                .into_iter()
                .filter_map(|el| {
                    let href = doc.url(el, "href")?;
                    let slug = href
                        .query_pairs()
                        .find(|(key, _)| key == "genre")
                        .map_or_else(String::new, |(_, slug)| slug.into_owned());
                    Some(GenreRoute {
                        name: crate::html::text(el),
                        slug,
                        path: String::new(),
                    })
                })
                .collect();
        }
        if site.has(Quirk::WorkCatalogueFilters) {
            return doc
                .all("input[name='genero[]']")
                .into_iter()
                .filter_map(|el| {
                    let name = crate::html::text(scraper::ElementRef::wrap(el.parent()?)?);
                    Some(GenreRoute {
                        name,
                        slug: el.attr("value")?.to_owned(),
                        path: String::new(),
                    })
                })
                .collect();
        }
        if site.has(Quirk::CatalogueViaSearch) {
            return doc
                .all("input[name='genre[]']")
                .into_iter()
                .filter_map(|el| {
                    let slug = el.attr("value")?;
                    let name = crate::html::text(scraper::ElementRef::wrap(el.parent()?)?);
                    Some(genre_route(
                        name,
                        &format!("/{}/{slug}/", site.genre_directory),
                    ))
                })
                .collect();
        }
        if site.has(Quirk::FilterFromSearch) && site.has(Quirk::AdvancedSearchOnly) {
            return doc
                .all("form.search-advanced-form input[name='genre[]'], input[name='genre[]']")
                .into_iter()
                .filter_map(|el| {
                    let name =
                        crate::html::text(el.next_siblings().find_map(scraper::ElementRef::wrap)?);
                    Some(GenreRoute {
                        name,
                        slug: el.attr("value")?.to_owned(),
                        path: String::new(),
                    })
                })
                .collect();
        }
        parse::filter_genres(doc, site)
    }

    async fn tag_page(&self, path: &str, folder: &str) -> Result<Vec<GenreRoute>, SourceError> {
        let doc = self.get_doc(format!("{}/{path}/", self.base_url())).await?;
        let prefix = format!("/{folder}/");
        let mut seen = std::collections::HashSet::new();
        let mut results: Vec<_> = doc
            .all("a[href]")
            .into_iter()
            .filter_map(|el| {
                let url = doc.url(el, "href")?;
                if !url.path().starts_with(&prefix) {
                    return None;
                }
                let name = crate::html::text(el);
                let name = name
                    .rsplit_once('(')
                    .filter(|(_, count)| {
                        count
                            .strip_suffix(')')
                            .is_some_and(|count| count.bytes().all(|byte| byte.is_ascii_digit()))
                    })
                    .map_or(name.as_str(), |(label, _)| label.trim_end())
                    .to_owned();
                let route = genre_route(name, url.path());
                (!route.slug.is_empty()
                    && !route.name.is_empty()
                    && seen.insert(route.slug.clone()))
                .then_some(route)
            })
            .collect();
        results.sort_by_cached_key(|route| route.name.to_lowercase());
        Ok(results)
    }

    async fn sitemap_tags(&self) -> Result<Vec<GenreRoute>, SourceError> {
        let response = self
            .send(ext_common::Request::get(format!(
                "{}/wp-manga-tag-sitemap.xml",
                self.base_url()
            )))
            .await?
            .success()?;
        let body = response.text();
        let xml = roxmltree::Document::parse(&body).map_err(|err| crate::error(err.to_string()))?;
        let mut tags: Vec<_> = xml
            .descendants()
            .filter(|node| node.has_tag_name("loc"))
            .filter_map(|node| {
                let url = crate::url(node.text()?).ok()?;
                let mut segments = url.path_segments()?;
                if segments.next()? != "tag" {
                    return None;
                }
                let tag = segments.next()?.to_owned();
                (!tag.is_empty()).then(|| genre_route(tag, url.path()))
            })
            .collect();
        tags.sort_by(|a, b| a.slug.cmp(&b.slug));
        tags.dedup_by(|a, b| a.slug == b.slug);
        Ok(tags)
    }

    pub(crate) async fn taxonomy_deeplink(
        &self,
        incoming: &Url,
        page: i32,
    ) -> Result<Option<MangasPage>, SourceError> {
        let site = &self.site;
        let localized = site.has(Quirk::LocalizedArchivePath);
        if !localized && !site.has(Quirk::LanguageArchiveFilters) {
            return Ok(None);
        }
        let base = self.base()?;
        let matches_host = match (incoming.host_str(), base.host_str()) {
            (Some(left), Some(right)) => {
                left.trim_start_matches("www.") == right.trim_start_matches("www.")
            }
            _ => false,
        };
        if !matches_host {
            return Ok(None);
        }
        let mut path = incoming.path().trim_matches('/').split('/');
        let first = path.next().unwrap_or_default();
        if localized && first != site.lang {
            return Ok(None);
        }
        let folder = if localized {
            path.next().unwrap_or_default()
        } else {
            first
        };
        let valid = matches!(folder, "manga-genre" | "manga-tag")
            || (!localized && matches!(folder, "manga-author" | "manga-artist"));
        let Some(slug) = path.next().filter(|slug| valid && !slug.is_empty()) else {
            return Ok(None);
        };
        let prefix = if localized { base.path() } else { "" };
        let archive = self.resolve(&format!("{prefix}/{folder}/{slug}/"))?;
        let doc = self.get_doc(html_page_url(archive, page).into()).await?;
        Ok(Some(MangasPage {
            mangas: parse::archive(&doc, site),
            has_next_page: doc.first(&site.next_page_selector).is_some(),
        }))
    }

    pub(crate) async fn site_browse(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        changes: &[FilterChange],
    ) -> Option<Result<MangasPage, SourceError>> {
        let site = &self.site;
        let search = matches!(mode, Browse::Search);
        let override_browse = site.has(Quirk::RecommendationArchive)
            || site.has(Quirk::WorkCatalogueFilters)
            || site.has(Quirk::QueryPageArchive)
            || site.has(Quirk::CatalogueViaSearch)
            || site.has(Quirk::LocalizedArchivePath)
            || (site.has(Quirk::HtmlBrowseOnly) && !search)
            || (search
                && [
                    Quirk::QueryGenreArchive,
                    Quirk::AdvancedSearchOnly,
                    Quirk::TagPageFilters,
                    Quirk::SearchQueryPage,
                    Quirk::LanguageArchiveFilters,
                    Quirk::BlazeArchive,
                ]
                .into_iter()
                .any(|quirk| site.has(quirk)));
        if !override_browse {
            return None;
        }
        Some(self.fetch_site_archive(page, mode, query, changes).await)
    }

    async fn fetch_site_archive(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let routes = self.cached_genres().unwrap_or_default();
        let url = self
            .site_archive_url(page, mode, query, changes, &routes)
            .await?;
        let use_cards = self.site.has(Quirk::SearchQueryPage) && !query.trim().is_empty();
        let (mangas, has_next_page) = {
            let doc = self.get_doc(url.into()).await?;
            if self.site.has(Quirk::HomeRedirectMissing)
                && doc.location.path() == "/"
                && doc.location.query().is_none()
            {
                return Ok(MangasPage::default());
            }
            let mangas = parse::archive(&doc, &self.site);
            let has_next_page = if self.site.has(Quirk::HtmlBrowseOnly) {
                doc.first(&format!(
                    "a[href*='/porncomic/page/{}/']",
                    page.saturating_add(1)
                ))
                .is_some()
            } else {
                (!self.site.has(Quirk::QueryPageArchive) || page < 100)
                    && doc.first(&self.site.next_page_selector).is_some()
            };

            (
                if use_cards {
                    parse::search_cards(&doc, &self.site)
                } else {
                    mangas
                },
                has_next_page,
            )
        };
        if use_cards {
            if let Ok(mut first) = self.first_search_path.lock() {
                let path = mangas.first().map(|card| card.url.clone());
                if page == 1 {
                    *first = Some(crate::FirstSearchPage {
                        query: query.to_owned(),
                        first_path: path,
                    });
                } else if first
                    .as_ref()
                    .is_some_and(|initial| initial.query == query && initial.first_path == path)
                {
                    return Ok(MangasPage::default());
                }
            }
            return self
                .search_card_details(mangas, has_next_page && page < 100)
                .await;
        }

        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search_card_details(
        &self,
        cards: Vec<ext_common::api::SManga>,
        has_next_page: bool,
    ) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        for card in cards {
            let url = self.resolve(&card.url)?;
            if let Some(manga) = self.manga_at(&url).await? {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn site_archive_url(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        changes: &[FilterChange],
        routes: &[GenreRoute],
    ) -> Result<Url, SourceError> {
        let site = &self.site;
        let search = matches!(mode, Browse::Search);
        let order = listing_order(site, mode, changes);
        let mut form = Form::new();
        let mut url = if site.has(Quirk::RecommendationArchive) {
            if page > 1 {
                form.add("pg", page.to_string());
            }
            add(&mut form, &site.search_query_parameter, query);
            let route = if query.trim().is_empty() {
                index(changes, 0)
                    .checked_sub(1)
                    .and_then(|index| routes.get(index))
            } else {
                None
            };
            self.resolve(if matches!(mode, Browse::Popular) {
                "/recommend/"
            } else {
                route.map_or("/", |route| route.path.as_str())
            })?
        } else if site.has(Quirk::WorkCatalogueFilters) {
            work_params(&mut form, changes, routes, order, search);
            add(&mut form, &site.search_query_parameter, query);
            append_page(
                &mut form,
                site.archive_page_parameter.as_deref().unwrap_or("page"),
                page,
            );
            crate::url(&self.archive_root().await?)?
        } else if search && site.has(Quirk::BlazeArchive) {
            const BLAZE_SORTS: &[&str] = &["", "popular", "rating", "new", "alphabet"];
            const BLAZE_STATUSES: &[&str] = &["", "ongoing", "completed"];
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                form.add(&site.search_query_parameter, trimmed);
            }
            if let Some(sort) = BLAZE_SORTS.get(index(changes, 0)).copied()
                && !sort.is_empty()
            {
                form.add(&site.order_query_parameter, sort);
            }
            if let Some(status) = BLAZE_STATUSES.get(index(changes, 1)).copied()
                && !status.is_empty()
            {
                form.add("status", status);
            }
            if let Some(genre_idx) = index(changes, 2).checked_sub(1)
                && let Some(route) = routes.get(genre_idx)
                && !route.slug.is_empty()
            {
                form.add("genre", &route.slug);
            }
            let base_path = format!("/{}/", site.manga_sub_string);
            html_page_url(self.resolve(&base_path)?, page)
        } else if search && site.has(Quirk::MatureCookie) {
            self.slug_search_url(page, query, changes, routes, &mut form)?
        } else if site.has(Quirk::QueryPageArchive) {
            let url = if search {
                form.add("post_type", "wp-manga");
                form.add(&site.search_query_parameter, query.trim());
                advanced_params(site, changes, routes, &mut form);
                self.resolve("/")?
            } else {
                add(&mut form, &site.order_query_parameter, order);
                crate::url(self.archive_root().await?.trim_end_matches('/'))?
            };
            append_page(
                &mut form,
                site.archive_page_parameter.as_deref().unwrap_or("page"),
                page,
            );
            url
        } else if site.has(Quirk::QueryGenreArchive) {
            add(
                &mut form,
                &site.order_query_parameter,
                value(AQUA_SORT, selection(changes, 0, 1)),
            );
            if let Some(route) = routes.get(index(changes, 1)) {
                add(&mut form, "genre", &route.slug);
            }
            add(&mut form, &site.search_query_parameter, query);
            html_page_url(crate::url(&self.archive_root().await?)?, page)
        } else {
            self.other_archive_url(page, mode, query, changes, routes, &mut form)
                .await?
        };
        if !form.is_empty() {
            url.set_query(Some(form.as_str()));
        }
        Ok(url)
    }

    fn slug_search_url(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        routes: &[GenreRoute],
        form: &mut Form,
    ) -> Result<Url, SourceError> {
        let genres = kind_routes(routes, Some("genre"));
        let tags = kind_routes(routes, Some("tag"));
        let tag_filter = if genres.is_empty() { 8 } else { 11 };
        if let Some(tag) = index(changes, tag_filter)
            .checked_sub(1)
            .and_then(|i| tags.get(i))
        {
            add(form, "m_orderby", value(&SORT, index(changes, 4)));
            return Ok(html_page_url(self.resolve(&tag.path)?, page));
        }
        let genres = genres.into_iter().cloned().collect::<Vec<_>>();
        let slug = query
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase();
        let path = if slug.is_empty() {
            "/search/".to_owned()
        } else {
            format!("/search/{slug}/")
        };
        advanced_params(&self.site, changes, &genres, form);
        Ok(html_page_url(self.resolve(&path)?, page))
    }

    async fn other_archive_url(
        &self,
        page: i32,
        mode: &Browse,
        query: &str,
        changes: &[FilterChange],
        routes: &[GenreRoute],
        form: &mut Form,
    ) -> Result<Url, SourceError> {
        let site = &self.site;
        let search = matches!(mode, Browse::Search);
        let order = listing_order(site, mode, changes);
        let direct = !query.trim().is_empty();
        let archive = crate::url(&self.archive_root().await?)?;
        if search && site.has(Quirk::TagPageFilters) {
            return self
                .tag_search_url(page, query, changes, routes, form)
                .await;
        }
        if search && site.has(Quirk::LanguageArchiveFilters) {
            return self
                .language_search_url(page, query, changes, routes, form)
                .await;
        }
        let mut url = if site.has(Quirk::AdvancedSearchOnly) && search {
            form.add(&site.search_query_parameter, query);
            form.add("post_type", "wp-manga");
            advanced_params(site, changes, routes, form);
            self.resolve("/")?
        } else if site.has(Quirk::CatalogueViaSearch) || direct {
            form.add(&site.search_query_parameter, query);
            form.add("post_type", "wp-manga");
            if !direct {
                add(form, &site.order_query_parameter, order);
            }
            if site.has(Quirk::CatalogueViaSearch)
                && !direct
                && let Some(route) = index(changes, 1).checked_sub(1).and_then(|i| routes.get(i))
            {
                let mut genre_form = Form::new();
                add(&mut genre_form, &site.order_query_parameter, order);
                *form = genre_form;
                return Ok(html_page_url(self.resolve(&route.path)?, page));
            }
            if site.has(Quirk::SearchQueryPage) {
                append_page(form, "page", page);
            }
            self.base()?
        } else {
            let order = if site.has(Quirk::TagPageFilters) && order.is_empty() {
                "latest"
            } else {
                order
            };
            add(form, &site.order_query_parameter, order);
            if site.has(Quirk::HtmlBrowseOnly) && matches!(order, "views") {
                form.add("m_order", "desc");
            }
            if let Some(route) = index(changes, 1).checked_sub(1).and_then(|i| routes.get(i)) {
                self.resolve(&route.path)?
            } else {
                archive
            }
        };
        if !direct || !site.has(Quirk::SearchQueryPage) {
            url = html_page_url(url, page);
        }
        Ok(url)
    }

    async fn tag_search_url(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        routes: &[GenreRoute],
        form: &mut Form,
    ) -> Result<Url, SourceError> {
        let categories = kind_routes(routes, Some("comic-genre"));
        let parodies = kind_routes(routes, Some("comic-tag"));
        let shift = usize::from(!categories.is_empty());
        let order = value(&SORT[..6], selection(changes, 0, 1));
        if let Some(parody) = index(changes, 4 + shift)
            .checked_sub(1)
            .and_then(|index| parodies.get(index))
        {
            add(form, "m_orderby", order);
            return Ok(html_page_url(self.resolve(&parody.path)?, page));
        }
        let selected_genres = selected(changes, 1, categories.len());
        let has_filters = !selected_genres.is_empty()
            || !selected(changes, 1 + shift, ONGOING_FIRST.len()).is_empty()
            || [2 + shift, 3 + shift].into_iter().any(|pos| {
                change(changes, pos)
                    .and_then(|c| c.text_state.as_ref())
                    .is_some_and(|text| !text.trim().is_empty())
            });
        if query.trim().is_empty() && !has_filters {
            add(
                form,
                "m_orderby",
                if order.is_empty() { "latest" } else { order },
            );
            return Ok(html_page_url(
                crate::url(&self.archive_root().await?)?,
                page,
            ));
        }
        form.add("s", query);
        form.add("post_type", "wp-manga");
        for index in selected_genres {
            form.add(
                "genre[]",
                &categories
                    .get(index)
                    .ok_or_else(|| SourceError::Other("invalid categories index".to_owned()))?
                    .slug,
            );
        }
        statuses(form, changes, 1 + shift, &ONGOING_FIRST);
        texts(
            form,
            changes,
            &[(2 + shift, "author"), (3 + shift, "artist")],
        );
        add(form, "m_orderby", order);
        Ok(html_page_url(self.base()?, page))
    }

    async fn language_search_url(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        routes: &[GenreRoute],
        form: &mut Form,
    ) -> Result<Url, SourceError> {
        let languages = kind_routes(routes, Some("manga-author"));
        let genres = kind_routes(routes, Some("manga-genre"));
        let language = index(changes, 1)
            .checked_sub(1)
            .and_then(|i| languages.get(i));
        let genre = index(changes, 1 + usize::from(!languages.is_empty()))
            .checked_sub(1)
            .and_then(|i| genres.get(i));
        let order = value(&SORT, index(changes, 0));
        let base = if query.trim().is_empty() {
            add(form, "m_orderby", order);
            if let Some(language) = language {
                form.add("wp-manga-author", &language.slug);
            }
            match genre {
                Some(genre) => self.resolve(&genre.path)?,
                None => crate::url(&self.archive_root().await?)?,
            }
        } else {
            form.add("s", query);
            form.add("post_type", "wp-manga");
            add(form, "m_orderby", order);
            if let Some(language) = language {
                form.add("author", &language.name);
            } else if let Some(genre) = genre {
                form.add("genre[]", &genre.slug);
            }
            self.base()?
        };
        Ok(html_page_url(base, page))
    }
}

fn append_page(form: &mut Form, key: &str, page: i32) {
    if page > 1 {
        form.add(key, page.to_string());
    }
}

fn work_params(
    form: &mut Form,
    changes: &[FilterChange],
    routes: &[GenreRoute],
    order: &str,
    search: bool,
) {
    if !search {
        add(form, "ordem", order);
        return;
    }
    for (position, (key, options)) in [
        ("ordem", WORK_SORT),
        ("tipo", WORK_TYPE),
        ("status", WORK_STATUS),
        ("capitulos", WORK_CHAPTERS),
    ]
    .into_iter()
    .enumerate()
    {
        add(form, key, value(options, index(changes, position)));
    }
    texts(form, changes, &[(4, "ano")]);
    for group in changes
        .iter()
        .filter(|change| change.position == 5)
        .filter_map(|change| change.group_change.as_deref())
    {
        if let Some(route) = usize::try_from(group.position)
            .ok()
            .and_then(|pos| routes.get(pos))
        {
            match group.tri_state {
                Some(TriState::Include) => form.add("genero[]", &route.slug),
                Some(TriState::Exclude) => form.add("sem-genero[]", &route.slug),
                _ => {}
            }
        }
    }
}

fn listing_order<'a>(site: &'a Site, mode: &Browse, changes: &[FilterChange]) -> &'a str {
    match mode {
        Browse::Popular => site.popular_order.as_deref().unwrap_or("views"),
        Browse::Latest => site.latest_order.as_deref().unwrap_or("latest"),
        Browse::Search => value(&SORT, index(changes, 0)),
    }
}

fn genre_route(name: String, path: &str) -> GenreRoute {
    let slug = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    GenreRoute {
        name,
        slug,
        path: path.to_owned(),
    }
}
