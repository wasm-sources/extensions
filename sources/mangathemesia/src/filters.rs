use ext_common::api::{Filter, FilterChange, TriState};

use crate::sites::{Quirk, Site};

pub(crate) type Genres = Vec<(String, String)>;
type Options<'a> = &'a [(&'a str, &'a str)];

const TYPES: Options<'static> = &[
    ("All", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Comic", "Comic"),
];
const STATUS: Options<'static> = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Dropped", "dropped"),
];
pub(crate) const ORDER: Options<'static> = &[
    ("Default", ""),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
    ("Latest Update", "update"),
    ("Latest Added", "latest"),
    ("Popular", "popular"),
];
pub(crate) const LECTOR_TYPES: Options<'static> = &[
    ("All", "all"),
    ("Hentai", "hentai"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
];

fn statuses(site: &Site) -> Options<'static> {
    if site.has(Quirk::SummerToon) {
        &[
            ("All", ""),
            ("Devam Ediyor", "ongoing"),
            ("Güncel", "current"),
            ("Tamamlandı", "completed"),
            ("Sezon Finali", "season_final"),
            ("Bırakıldı", "dropped"),
        ]
    } else if site.has(Quirk::MihentaiFilters) {
        &[
            ("All", ""),
            ("Publishing", "publishing"),
            ("Finished", "finished"),
            ("Dropped", "drop"),
        ]
    } else {
        STATUS
    }
}

fn types(site: &Site) -> Options<'static> {
    if site.has(Quirk::MihentaiFilters) {
        &[
            ("Default", ""),
            ("Manga", "Manga"),
            ("Manhwa", "Manhwa"),
            ("Manhua", "Manhua"),
            ("Webtoon", "webtoon"),
            ("One-Shot", "One-Shot"),
            ("Doujin", "doujin"),
        ]
    } else {
        TYPES
    }
}

fn orders(site: &Site) -> Options<'static> {
    if site.has(Quirk::AdvancedSearch) {
        &[
            ("Default", ""),
            ("Z-A", "name_desc"),
            ("Latest Update", "latest"),
            ("Popular", "rating"),
        ]
    } else {
        ORDER
    }
}

pub(crate) fn local(site: &Site, en: &str) -> String {
    let value = if site.lang == "es" {
        match en {
            "Author" => "Autor",
            "Year" => "Año",
            "Status" => "Estado",
            "Type" => "Tipo",
            "Sort By" => "Ordenar por",
            "Default" => "Por defecto",
            "All" => "Todos",
            "Ongoing" => "En curso",
            "Completed" => "Completado",
            "Hiatus" => "En pausa",
            "Dropped" => "Abandonado",
            "Latest Update" => "Última actualización",
            "Latest Added" => "Último añadido",
            "Filter Project" => "Filtrar proyectos",
            "Show all manga" => "Mostrar todos los mangas",
            "Show only project manga" => "Mostrar solo los proyectos",
            "Genre" => "Género",
            "Genre exclusion is not available for all sources" => {
                "La exclusión de géneros puede no funcionar correctamente"
            }
            "NOTE: Can't be used with other filter!" => {
                "NOTA: ¡No se puede usar con otros filtros!"
            }
            _ => en,
        }
    } else {
        en
    };
    value.to_owned()
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

fn header(name: impl Into<String>) -> Filter {
    Filter::Header { name: name.into() }
}

fn text(site: &Site, name: &str) -> Filter {
    Filter::Text {
        name: local(site, name),
        default: String::new(),
    }
}

fn select(site: &Site, name: &str, options: Options<'_>) -> Filter {
    Filter::Select {
        name: local(site, name),
        values: options
            .iter()
            .map(|(label, _)| local(site, label))
            .collect(),
        default: 0,
    }
}

fn hint(site: &Site) -> &str {
    match site.lang.as_str() {
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        _ => "Tap 'Reset' to load filters",
    }
}

fn genre_group(site: &Site, genres: &Genres) -> Filter {
    Filter::Group {
        name: local(site, "Genre"),
        filters: genres
            .iter()
            .map(|(name, _)| Filter::TriState {
                name: name.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn build(site: &Site, genres: Option<&Genres>) -> Vec<Filter> {
    if site.has(Quirk::CatalogQuerySearch) {
        return crate::mangatv::filters(genres);
    }
    if site.has(Quirk::EmptyFilterList) {
        return Vec::new();
    }
    if site.has(Quirk::SearchPathAndGenreLinks) {
        return match genres.filter(|genres| !genres.is_empty()) {
            Some(genres) => vec![
                header(local(
                    site,
                    "Genre exclusion is not available for all sources",
                )),
                Filter::Select {
                    name: local(site, "Genre"),
                    values: genres.iter().map(|(name, _)| name.clone()).collect(),
                    default: 0,
                },
            ],
            None if genres.is_none() => vec![header(hint(site))],
            None => Vec::new(),
        };
    }
    let mut filters = if site.has(Quirk::LectorHentaiListing) {
        vec![
            separator(),
            select(site, "Type", LECTOR_TYPES),
            select(site, "Sort By", orders(site)),
        ]
    } else if site.has(Quirk::MihentaiFilters) {
        vec![
            select(site, "Status", statuses(site)),
            select(site, "Type", types(site)),
            select(site, "Sort By", orders(site)),
        ]
    } else {
        vec![
            separator(),
            text(site, "Author"),
            text(site, "Year"),
            select(site, "Status", statuses(site)),
            select(site, "Type", types(site)),
            select(site, "Sort By", orders(site)),
        ]
    };
    if site.has(Quirk::OmitAuthorYearFilters) {
        filters.drain(1..3);
    }
    if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
        if !site.has(Quirk::MihentaiFilters) {
            filters.push(header(local(
                site,
                "Genre exclusion is not available for all sources",
            )));
        }
        filters.push(genre_group(site, genres));
    }
    if site.has_project_page {
        filters.extend([
            separator(),
            header(local(site, "NOTE: Can't be used with other filter!")),
            header(if site.lang == "es" {
                format!("{} Página de proyectos", site.name)
            } else {
                format!("{} Project List page", site.name)
            }),
            select(
                site,
                "Filter Project",
                &[
                    ("Show all manga", ""),
                    ("Show only project manga", "project-filter-on"),
                ],
            ),
        ]);
    }
    if genres.is_none() && site.supports_filter_fetching {
        filters.extend([separator(), header(hint(site))]);
    }
    filters
}

fn change(changes: &[FilterChange], position: i32) -> Option<&FilterChange> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
}

pub(crate) fn selected<'a>(
    changes: &[FilterChange],
    position: i32,
    options: Options<'a>,
) -> &'a str {
    change(changes, position)
        .and_then(|c| c.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| options.get(index))
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
}

pub(crate) fn project(site: &Site, changes: &[FilterChange], genres: &Genres) -> bool {
    site.has_project_page
        && change(changes, if genres.is_empty() { 9 } else { 11 })
            .and_then(|change| change.select_state)
            == Some(1)
}

pub(crate) fn pairs(
    site: &Site,
    changes: &[FilterChange],
    genres: &Genres,
) -> Vec<(String, String)> {
    let mihentai = site.has(Quirk::MihentaiFilters);
    let advanced = site.has(Quirk::AdvancedSearch);
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut add = |key: &str, value: &str| pairs.push((key.to_owned(), value.to_owned()));
    let shift = i32::from(site.has(Quirk::OmitAuthorYearFilters)) * 2;
    if !advanced && !mihentai && shift == 0 {
        for (position, key) in [(1, "author"), (2, "yearx")] {
            if let Some(value) = change(changes, position)
                .and_then(|c| c.text_state.as_deref())
                .filter(|s| !s.is_empty())
            {
                add(key, value);
            }
        }
    }
    if !mihentai {
        add("status", selected(changes, 3 - shift, statuses(site)));
        let kind = selected(changes, 4 - shift, types(site));
        add(
            "type",
            &if advanced {
                kind.to_lowercase()
            } else {
                kind.to_owned()
            },
        );
    }
    add(
        if advanced { "sort" } else { "order" },
        selected(changes, if mihentai { 2 } else { 5 - shift }, orders(site)),
    );
    if !genres.is_empty() {
        let position = if mihentai { 3 } else { 7 - shift };
        let mut active = changes
            .iter()
            .filter(|c| c.position == position)
            .filter_map(|c| c.group_change.as_deref())
            .filter_map(|c| {
                let (_, value) = genres.get(usize::try_from(c.position).ok()?)?;
                match c.tri_state {
                    Some(TriState::Include) => Some(value.clone()),
                    Some(TriState::Exclude) if advanced => Some(value.clone()),
                    Some(TriState::Exclude) => Some(format!("-{value}")),
                    _ => None,
                }
                .map(|value| (c.position, value))
            })
            .collect::<Vec<_>>();
        active.sort_by_key(|(pos, _)| *pos);
        if advanced {
            add(
                "genres",
                &active
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>()
                    .join("_"),
            );
        } else {
            for (_, val) in active {
                add("genre[]", &val);
            }
        }
    } else if advanced {
        add("genres", "");
    }
    pairs
}

pub(crate) fn genre_link<'a>(changes: &[FilterChange], genres: &'a Genres) -> &'a str {
    change(changes, 1)
        .and_then(|change| usize::try_from(change.select_state?).ok())
        .and_then(|index| genres.get(index))
        .map_or("", |(_, value)| value.as_str())
}
