use ext_common::api::Filter;

const SORT_TITLE: &str = "Ordenar por";
const GENRE_TITLE: &str = "Género (Ignorado si hay texto en la búsqueda)";

pub(crate) const SORT_VALUES: &[(&str, &str)] = &[
    ("Recientes", "newest"),
    ("Populares", "popular"),
    ("Valorados", "rating"),
    ("A - Z", "az"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Acción", "accion"),
    ("Artes Marciales", "artes-marciales"),
    ("Aventura", "aventura"),
    ("BL", "bl"),
    ("Ciencia Ficción", "ciencia-ficcion"),
    ("Comedia", "comedia"),
    ("Deportes", "deportes"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Escolar", "escolar"),
    ("Fantasía", "fantasia"),
    ("Harem", "harem"),
    ("HFY", "humanity-fvck-yeah"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Kingdom building", "kingdom-building"),
    ("Mecha", "mecha"),
    ("Misterio", "misterio"),
    ("Murim", "murim"),
    ("Psicológico", "psicologico"),
    ("Reencarnación", "reencarnacion"),
    ("Romance", "romance"),
    ("Seinen", "seinen"),
    ("Shounen", "shounen"),
    ("Sistemas", "sistemas"),
    ("Slice of Life", "slice-of-life"),
    ("Sobrenatural", "sobrenatural"),
    ("Tragedia", "tragedia"),
    ("Xianxia", "xianxia"),
    ("Xuanhuan", "xuanhuan"),
    ("Yuri", "yuri"),
];

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: SORT_TITLE.to_owned(),
            values: SORT_VALUES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: GENRE_TITLE.to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

pub(crate) fn sort_slug(state: usize) -> &'static str {
    SORT_VALUES.get(state).map_or("popular", |(_, slug)| slug)
}

pub(crate) fn genre_slug(state: usize) -> Option<&'static str> {
    GENRES
        .get(state)
        .map(|(_, slug)| *slug)
        .filter(|slug| !slug.is_empty())
}
