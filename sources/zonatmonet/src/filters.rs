use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Actualizado recientemente", "last_chapter_date"),
    ("Agregado recientemente", "manga_id"),
    ("Nombre", "title"),
    ("Puntuación", "score"),
    ("Capítulos", "total_chapters"),
    ("Total de imágenes", "total_images"),
    ("Año de inicio", "year_start"),
    ("Año de fin", "year_end"),
];

pub(crate) const TYPES: &[(&str, &[i32])] = &[
    ("Doujinshi", &[207]),
    ("Manga", &[14]),
    ("Manhua", &[31]),
    ("Manhwa", &[87]),
    ("Novela", &[214, 12920]),
    ("OEL", &[976]),
    ("One shot", &[12312, 12919]),
];

pub(crate) const DEMOGRAPHIES: &[(&str, &[i32])] = &[
    ("Josei", &[55]),
    ("Kodomo", &[633]),
    ("Seinen", &[45]),
    ("Shoujo", &[20]),
    ("Shounen", &[13]),
];

pub(crate) const STATUSES: &[(&str, &[i32])] = &[
    ("Publicándose", &[12, 12856, 12866, 12869]),
    ("Finalizado", &[19, 12874]),
    ("Pausado", &[174, 12922]),
    ("Cancelado", &[198]),
];

pub(crate) const GENRES: &[(&str, &[i32])] = &[
    ("+18", &[12870]),
    ("Academia", &[12915]),
    ("Acción", &[2]),
    ("Adulto", &[12871]),
    ("Amigos con derechos", &[12925]),
    ("Amigos de la infancia", &[12923]),
    ("Animación", &[6198]),
    ("Apocalíptico", &[861]),
    ("Artes Marciales", &[26]),
    ("AV", &[12928]),
    ("Aventura", &[3]),
    ("Boys Love", &[103]),
    ("Ciberpunk", &[356]),
    ("Ciencia Ficción", &[21]),
    ("Comedia", &[4]),
    ("Crimen", &[41]),
    ("Cultivo", &[12867]),
    ("Demonios", &[88]),
    ("Deporte", &[37]),
    ("Drama", &[15]),
    ("Ecchi", &[32]),
    ("Ejercito", &[12878]),
    ("Extranjero", &[1168]),
    ("Familia", &[1027]),
    ("Fantasia", &[5]),
    ("Género Bender", &[183]),
    ("Girls Love", &[22]),
    ("Gore", &[181]),
    ("Guerra", &[1109]),
    ("Harem", &[8]),
    ("Historia", &[81]),
    ("Historias cortas", &[12892]),
    ("Hombres lobo", &[12930]),
    ("Horror", &[82]),
    ("Isekai", &[12895]),
    ("Josei", &[12872]),
    ("Madrastra", &[12929]),
    ("Madre e hija", &[12932]),
    ("Magia", &[6]),
    ("Mecha", &[144]),
    ("Milf", &[12860]),
    ("Militar", &[342]),
    ("Misterio", &[40]),
    ("Mujer casada", &[12933]),
    ("Mujer mayor", &[12926]),
    ("Musica", &[403]),
    ("Niños", &[219]),
    ("NTR", &[12924]),
    ("Oeste", &[141]),
    ("Pareja casada", &[12931]),
    ("Parodia", &[820]),
    ("Policiaco", &[111]),
    ("Primer amor", &[12918]),
    ("Psicológico", &[36]),
    ("Realidad", &[147]),
    ("Realidad Virtual", &[27]),
    ("Recuentos de la vida", &[33]),
    ("Reencarnación", &[60]),
    ("Relacion secreta", &[12927]),
    ("Romance", &[16]),
    ("Samurái", &[99]),
    ("shōnen", &[12885]),
    ("Sin Censura", &[12863]),
    ("Sistema de Niveles", &[12868]),
    ("Smut", &[12904]),
    ("Sobrenatural", &[7]),
    ("Superpoderes", &[116]),
    ("Supervivencia", &[112]),
    ("Telenovela", &[470]),
    ("Thriller", &[49]),
    ("Tragedia", &[46]),
    ("Traps", &[1464]),
    ("Universidad", &[12921]),
    ("Vampiros", &[345]),
    ("Venganza", &[12891]),
    ("Vida Escolar", &[23]),
    ("Yaoi", &[12876]),
];

pub(crate) fn lookup_term(table: &[(&'static str, &[i32])], id: i32) -> Option<&'static str> {
    table
        .iter()
        .find_map(|(name, ids)| ids.contains(&id).then_some(*name))
}

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        term_group("Géneros", GENRES),
        term_group("Tipo", TYPES),
        term_group("Demografía", DEMOGRAPHIES),
        term_group("Estado", STATUSES),
        Filter::TriState {
            name: "Erótico".to_owned(),
            default: TriState::Ignore,
        },
    ]
}

fn term_group(name: &str, terms: &[(&str, &[i32])]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: terms
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn apply_filters(filters: &[FilterChange], params: &mut Vec<(String, String)>) {
    let sort_state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state.as_ref());
    let sort_index = sort_state
        .and_then(|state| usize::try_from(state.index).ok())
        .unwrap_or(0);
    let ascending = sort_state.is_some_and(|state| state.ascending);
    let order_by = SORTS
        .get(sort_index)
        .map_or("last_chapter_date", |(_, value)| *value);
    let order = if ascending { "asc" } else { "desc" };
    params.push(("orderBy".to_owned(), order_by.to_owned()));
    params.push(("order".to_owned(), order.to_owned()));

    apply_term_group(filters, 1, "genres[]", GENRES, params);
    apply_term_group(filters, 2, "type[]", TYPES, params);
    apply_term_group(filters, 3, "demography[]", DEMOGRAPHIES, params);
    apply_term_group(filters, 4, "status[]", STATUSES, params);

    if let Some(tri) = filters
        .iter()
        .find(|change| change.position == 5)
        .and_then(|change| change.tri_state)
    {
        match tri {
            TriState::Include => params.push(("erotic".to_owned(), "1".to_owned())),
            TriState::Exclude => params.push(("erotic".to_owned(), "0".to_owned())),
            TriState::Ignore => {}
        }
    }
}

fn apply_term_group(
    filters: &[FilterChange],
    position: i32,
    param_name: &str,
    terms: &[(&str, &[i32])],
    params: &mut Vec<(String, String)>,
) {
    let group_changes: Vec<&FilterChange> = filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .collect();
    if group_changes.is_empty() {
        return;
    }
    for (index, (_, ids)) in terms.iter().enumerate() {
        let checked = group_changes
            .iter()
            .find(|child| usize::try_from(child.position).ok() == Some(index))
            .and_then(|child| child.check_box_state)
            .unwrap_or(false);
        if checked {
            for id in *ids {
                params.push((param_name.to_owned(), id.to_string()));
            }
        }
    }
}
