use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Actualización", "latest"),
    ("Más vistos", "views"),
    ("Mejor valorados", "rating"),
    ("Título", "alphabet"),
    ("Nº de capítulos", "chapters"),
    ("Año", "year"),
    ("Relevancia", "relevance"),
];

const FIELDS: &[(&str, Option<&str>)] = &[
    ("Todo", None),
    ("Título", Some("title")),
    ("Autor", Some("author")),
    ("Artista", Some("artist")),
];

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
];

const STATUSES: &[(&str, &str)] = &[
    ("En emisión", "on-going"),
    ("Completo", "end"),
    ("En pausa", "on-hold"),
    ("Cancelado", "canceled"),
];

const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Josei", "josei"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
];

const GENRE_MODES: &[(&str, Option<&str>)] = &[("Cualquiera", None), ("Todos", Some("1"))];

const ADULTS: &[(&str, Option<&str>)] = &[
    ("Todo", None),
    ("Sin +18", Some("0")),
    ("Solo +18", Some("1")),
];

const GENRES: &[(&str, &str)] = &[
    ("+18", "manhwa-18"),
    ("Acción", "manhwa-accion"),
    ("Adulto", "manhwa-adulto"),
    ("Apocalíptico", "manhwa-apocaliptico"),
    ("Artes Marciales", "manhwa-artes-marciales"),
    ("Aventura", "manhwa-aventura"),
    ("Boys Love", "manhwa-bl"),
    ("Ciencia Ficción", "manhwa-ciencia-ficcion"),
    ("Comedia", "manhwa-comedia"),
    ("Cosas de la vida", "manhwa-cosas-de-la-vida"),
    ("Crimen", "manhwa-crimen"),
    ("Demonios", "manhwa-demonios"),
    ("Deporte", "manhwa-deporte"),
    ("Detective", "manhwa-detective"),
    ("Diferencia de edad", "manhwa-diferencia-de-edad"),
    ("Doujinshi", "manhwa-doujinshi"),
    ("Drama", "manhwa-drama"),
    ("Ecchi", "manhwa-ecchi"),
    ("Familia", "manhwa-familia"),
    ("Fantasía", "manhwa-fantasia"),
    ("Furros", "manhwa-furros"),
    ("Girls Love", "manhwa-gl"),
    ("Guerra", "manhwa-guerra"),
    ("Guideverse", "manhwa-guideverse"),
    ("Harem", "manhwa-harem"),
    ("Historia", "manhwa-historia"),
    ("Horror", "manhwa-horror"),
    ("Isekai", "manhwa-isekai"),
    ("Magia", "manhwa-magia"),
    ("Misterio", "manhwa-misterio"),
    ("Murim", "manhwa-murim"),
    ("Música", "manhwa-musica"),
    ("Niños", "manhwa-ninos"),
    ("Oficina", "manhwa-oficina"),
    ("Omegaverse", "manhwa-omegaverse"),
    ("One shot", "manhwa-one-shot"),
    ("Policiaco", "manhwa-policiaco"),
    ("Psicológico", "manhwa-psicologico"),
    ("Realidad", "manhwa-realidad"),
    ("Realidad virtual", "manhwa-realidad-virtual"),
    ("Recuentos de la vida", "manhwa-recuentos-de-la-vida"),
    ("Reencarnación", "manhwa-reencarnacion"),
    ("Regresión", "manhwa-regresion"),
    ("Romance", "manhwa-romance"),
    ("Sistema", "manhwa-sistema"),
    ("Sobrenatural", "manhwa-sobrenatural"),
    ("Superpoderes", "manhwa-superpoderes"),
    ("Supervivencia", "manhwa-supervivencia"),
    ("Thriller", "manhwa-thriller"),
    ("Tragedia", "manhwa-tragedia"),
    ("Vampiros", "manhwa-vampiros"),
    ("Vida Escolar", "manhwa-vida-escolar"),
    ("Yaoi", "manhwa-yaoi"),
    ("Yuri", "manhwa-yuri"),
];

const SORT: i32 = 0;
const FIELD: i32 = 1;
const TYPE: i32 = 2;
const STATUS: i32 = 3;
const DEMOGRAPHIC: i32 = 4;
const GENRE: i32 = 6;
const GENRE_MODE: i32 = 7;
const YEAR_MIN: i32 = 9;
const YEAR_MAX: i32 = 10;
const ADULT: i32 = 11;

fn select(name: &str, options: &[(&str, Option<&str>)], default: i32) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default,
    }
}

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn text(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(sort_selection(1, false)),
        },
        select("Buscar en", FIELDS, 0),
        checkbox_group("Tipo", TYPES),
        checkbox_group("Estado", STATUSES),
        checkbox_group("Demografía", DEMOGRAPHICS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Géneros".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::TriState {
                    name: (*label).to_owned(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
        select("Condición de los géneros incluidos", GENRE_MODES, 0),
        Filter::Separator {
            name: String::new(),
        },
        text("Año desde"),
        text("Año hasta"),
        select("Contenido +18", ADULTS, 0),
    ]
}

fn sort_selection(index: i32, ascending: bool) -> SortSelection {
    SortSelection { index, ascending }
}

pub(crate) fn popular_state() -> SearchState {
    SearchState::default()
}

pub(crate) fn latest_state() -> SearchState {
    SearchState {
        sort: Some(sort_selection(0, false)),
        ..SearchState::default()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SearchState {
    sort: Option<SortSelection>,
    field: usize,
    types: Vec<bool>,
    statuses: Vec<bool>,
    demographics: Vec<bool>,
    genres: Vec<TriState>,
    genre_mode: usize,
    year_min: String,
    year_max: String,
    adult: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            sort: Some(sort_selection(1, false)),
            field: 0,
            types: vec![false; TYPES.len()],
            statuses: vec![false; STATUSES.len()],
            demographics: vec![false; DEMOGRAPHICS.len()],
            genres: vec![TriState::Ignore; GENRES.len()],
            genre_mode: 0,
            year_min: String::new(),
            year_max: String::new(),
            adult: 0,
        }
    }
}

impl SearchState {
    #[must_use]
    pub(crate) fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            state.apply(change);
        }
        state
    }

    fn apply(&mut self, change: &FilterChange) {
        match change.position {
            SORT => {
                if let Some(sort) = change.sort_state {
                    self.sort = Some(sort);
                }
            }
            FIELD => set_index(&mut self.field, change.select_state),
            TYPE => set_checkbox(&mut self.types, change),
            STATUS => set_checkbox(&mut self.statuses, change),
            DEMOGRAPHIC => set_checkbox(&mut self.demographics, change),
            GENRE => set_tri_state(&mut self.genres, change),
            GENRE_MODE => set_index(&mut self.genre_mode, change.select_state),
            YEAR_MIN => {
                if let Some(text) = &change.text_state {
                    self.year_min.clone_from(text);
                }
            }
            YEAR_MAX => {
                if let Some(text) = &change.text_state {
                    self.year_max.clone_from(text);
                }
            }
            ADULT => set_index(&mut self.adult, change.select_state),
            _ => {}
        }
    }

    #[must_use]
    pub(crate) fn params(&self) -> Vec<(&'static str, &str)> {
        let mut params = Vec::new();
        if let Some(sort) = self.sort {
            let key = usize::try_from(sort.index)
                .ok()
                .and_then(|index| SORTS.get(index));
            if let Some((_, key)) = key {
                params.push(("m_orderby", *key));
            }
            if sort.ascending {
                params.push(("order", "asc"));
            }
        }
        if let Some(Some(value)) = FIELDS.get(self.field).map(|(_, value)| *value) {
            params.push(("field", value));
        }
        push_checked(&mut params, "type[]", &self.types, TYPES);
        push_checked(&mut params, "status[]", &self.statuses, STATUSES);
        push_checked(&mut params, "tag[]", &self.demographics, DEMOGRAPHICS);
        push_genres(&mut params, &self.genres);
        if let Some(Some(value)) = GENRE_MODES.get(self.genre_mode).map(|(_, value)| *value) {
            params.push(("op", value));
        }
        push_text(&mut params, "year_min", &self.year_min);
        push_text(&mut params, "year_max", &self.year_max);
        if let Some(Some(value)) = ADULTS.get(self.adult).map(|(_, value)| *value) {
            params.push(("adult", value));
        }
        params
    }
}

fn set_index(slot: &mut usize, select_state: Option<i32>) {
    if let Some(index) = select_state.and_then(|value| usize::try_from(value).ok()) {
        *slot = index;
    }
}

fn group_child(change: &FilterChange) -> Option<(usize, &FilterChange)> {
    let inner = change.group_change.as_deref()?;
    let index = usize::try_from(inner.position).ok()?;
    Some((index, inner))
}

fn set_checkbox(values: &mut [bool], change: &FilterChange) {
    if let Some((index, inner)) = group_child(change)
        && let Some(checked) = inner.check_box_state
        && let Some(slot) = values.get_mut(index)
    {
        *slot = checked;
    }
}

fn set_tri_state(values: &mut [TriState], change: &FilterChange) {
    if let Some((index, inner)) = group_child(change)
        && let Some(state) = inner.tri_state
        && let Some(slot) = values.get_mut(index)
    {
        *slot = state;
    }
}

fn push_checked<'a>(
    params: &mut Vec<(&'static str, &'a str)>,
    key: &'static str,
    checked: &[bool],
    options: &'a [(&'a str, &'a str)],
) {
    for (state, (_, value)) in checked.iter().zip(options) {
        if *state {
            params.push((key, *value));
        }
    }
}

fn push_genres(params: &mut Vec<(&'static str, &str)>, states: &[TriState]) {
    for (state, (_, value)) in states.iter().zip(GENRES) {
        match state {
            TriState::Include => params.push(("genre[]", *value)),
            TriState::Exclude => params.push(("genre_ex[]", *value)),
            TriState::Ignore => {}
        }
    }
}

fn push_text<'a>(params: &mut Vec<(&'static str, &'a str)>, key: &'static str, value: &'a str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        params.push((key, trimmed));
    }
}
