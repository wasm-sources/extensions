#[derive(Clone, Copy, Debug)]
pub(crate) struct Strings {
    pub sort_by: &'static str,
    pub status: &'static str,
    pub sort_name: &'static str,
    pub sort_views: &'static str,
    pub sort_updated: &'static str,
    pub sort_created: &'static str,
    pub status_all: &'static str,
    pub status_ongoing: &'static str,
    pub status_hiatus: &'static str,
    pub status_dropped: &'static str,
    pub status_completed: &'static str,
    pub search_length_error: &'static str,
    pub alternative_names: &'static str,
    pub chapter: &'static str,
}

const EN: Strings = Strings {
    sort_by: "Sort by",
    status: "Status",
    sort_name: "Name",
    sort_views: "Views",
    sort_updated: "Updated",
    sort_created: "Created",
    status_all: "All",
    status_ongoing: "Ongoing",
    status_hiatus: "Hiatus",
    status_dropped: "Dropped",
    status_completed: "Completed",
    search_length_error: "The search query must contain at least 2 characters",
    alternative_names: "Alternative names",
    chapter: "Chapter",
};

const ES: Strings = Strings {
    sort_by: "Ordenar por",
    status: "Estado",
    sort_name: "Nombre",
    sort_views: "Vistas",
    sort_updated: "Actualizaci\u{FFFD}n",
    sort_created: "Agregado",
    status_all: "Todos",
    status_ongoing: "En curso",
    status_hiatus: "En pausa",
    status_dropped: "Abandonado",
    status_completed: "Finalizado",
    search_length_error: "La b\u{FFFD}squeda debe tener al menos 2 caracteres",
    alternative_names: "Nombres alternativos",
    chapter: "Capítulo",
};

#[must_use]
pub(crate) fn for_lang(lang: &str) -> &'static Strings {
    if lang.eq_ignore_ascii_case("es")
        || lang
            .split('-')
            .next()
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("es"))
    {
        &ES
    } else {
        &EN
    }
}
