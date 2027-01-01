use ext_common::api::{Filter, FilterChange, TriState};

const MANGA_TYPES: &[(&str, &str)] = &[("oneshot", "One-shots"), ("serialized", "Serialitzats")];

const STATES: &[(i32, &str)] = &[
    (1, "Completat"),
    (2, "En procés"),
    (3, "Parcialment completat"),
    (4, "Abandonat"),
    (5, "Cancel·lat"),
];

const DEMOGRAPHIES: &[(i32, &str)] = &[
    (35, "Infantil"),
    (27, "Josei"),
    (12, "Seinen"),
    (16, "Shōjo"),
    (1, "Shōnen"),
    (-1, "No definida"),
];

const GENRES_BEFORE_HENTAI: &[(i32, &str)] = &[
    (4, "Acció"),
    (7, "Amor"),
    (38, "Amor entre noies"),
    (23, "Amor entre nois"),
    (31, "Avantguardisme"),
    (6, "Aventura"),
    (10, "Ciència-ficció"),
    (2, "Comèdia"),
    (47, "De prestigi"),
    (3, "Drama"),
    (19, "Ecchi"),
    (46, "Erotisme"),
    (20, "Esports"),
    (5, "Fantasia"),
    (48, "Gastronomia"),
];

const GENRE_HENTAI: (i32, &str) = (34, "Hentai");

const GENRES_AFTER_HENTAI: &[(i32, &str)] = &[
    (11, "Misteri"),
    (8, "Sobrenatural"),
    (17, "Suspens"),
    (21, "Terror"),
    (42, "Vida quotidiana"),
];

const THEMES: &[(i32, &str)] = &[
    (71, "Animals de companyia"),
    (50, "Antropomorfisme"),
    (70, "Arts escèniques"),
    (18, "Arts marcials"),
    (81, "Arts visuals"),
    (64, "Canvi de gènere màgic"),
    (56, "Comèdia de gags"),
    (68, "Crim organitzat"),
    (69, "Cultura otaku"),
    (30, "Curses"),
    (54, "Delinqüència"),
    (43, "Detectivesc"),
    (55, "Educatiu"),
    (9, "Escolar"),
    (39, "Espai"),
    (77, "Esports d’equip"),
    (53, "Esports de combat"),
    (25, "Harem"),
    (73, "Harem invers"),
    (15, "Històric"),
    (59, "Idols femenines"),
    (60, "Idols masculins"),
    (75, "Indústria de l’entreteniment"),
    (61, "Isekai"),
    (58, "Joc d’alt risc"),
    (33, "Joc d’estratègia"),
    (82, "Laboral"),
    (29, "Mecha"),
    (66, "Medicina"),
    (67, "Memòries"),
    (22, "Militar"),
    (32, "Mitologia"),
    (26, "Música"),
    (65, "Noies màgiques"),
    (36, "Paròdia"),
    (49, "Personatges adults"),
    (51, "Personatges bufons"),
    (63, "Polígon amorós"),
    (13, "Psicològic"),
    (52, "Puericultura"),
    (72, "Reencarnació"),
    (62, "Relaxant"),
    (74, "Rerefons romàntic"),
    (37, "Samurais"),
    (57, "Sang i fetge"),
    (40, "Superpoders"),
    (76, "Supervivència"),
    (80, "Tirana"),
    (45, "Transformisme"),
    (41, "Vampirs"),
    (78, "Viatges en el temps"),
    (79, "Videojocs"),
];

fn genres(is_hentai_site: bool) -> Vec<(i32, &'static str)> {
    let mut list = Vec::with_capacity(
        GENRES_BEFORE_HENTAI.len() + GENRES_AFTER_HENTAI.len() + usize::from(is_hentai_site),
    );
    list.extend_from_slice(GENRES_BEFORE_HENTAI);
    if is_hentai_site {
        list.push(GENRE_HENTAI);
    }
    list.extend_from_slice(GENRES_AFTER_HENTAI);
    list
}

fn checkbox_group(name: &str, labels: impl IntoIterator<Item = &'static str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .into_iter()
            .map(|label| Filter::CheckBox {
                name: label.to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn tristate_group(name: &str, labels: impl IntoIterator<Item = &'static str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .into_iter()
            .map(|label| Filter::TriState {
                name: label.to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn build_filter_list(is_hentai_site: bool) -> Vec<Filter> {
    let mut filters = Vec::with_capacity(if is_hentai_site { 4 } else { 5 });
    filters.push(checkbox_group(
        "Tipus",
        MANGA_TYPES.iter().map(|(_, name)| *name),
    ));
    filters.push(checkbox_group(
        "Estat",
        STATES.iter().map(|(_, name)| *name),
    ));
    if !is_hentai_site {
        filters.push(checkbox_group(
            "Demografies",
            DEMOGRAPHIES.iter().map(|(_, name)| *name),
        ));
    }
    filters.push(tristate_group(
        "Gèneres (inclou/exclou)",
        genres(is_hentai_site).into_iter().map(|(_, name)| name),
    ));
    filters.push(tristate_group(
        "Temàtiques (inclou/exclou)",
        THEMES.iter().map(|(_, name)| *name),
    ));
    filters
}

pub(crate) fn search_query_pairs(
    is_hentai_site: bool,
    query: &str,
    changes: &[FilterChange],
) -> Vec<(String, String)> {
    let genre_list = genres(is_hentai_site);
    let mut manga_types = vec![false; MANGA_TYPES.len()];
    let mut states = vec![false; STATES.len()];
    let mut demographies = vec![false; DEMOGRAPHIES.len()];
    let mut genre_states = vec![TriState::Ignore; genre_list.len()];
    let mut theme_states = vec![TriState::Ignore; THEMES.len()];

    let genre_pos = if is_hentai_site { 2 } else { 3 };
    let theme_pos = genre_pos + 1;

    for change in changes {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if change.position == 0 {
            apply_bool_group(&mut manga_types, inner);
        } else if change.position == 1 {
            apply_bool_group(&mut states, inner);
        } else if !is_hentai_site && change.position == 2 {
            apply_bool_group(&mut demographies, inner);
        } else if change.position == genre_pos {
            apply_tri_group(&mut genre_states, inner);
        } else if change.position == theme_pos {
            apply_tri_group(&mut theme_states, inner);
        }
    }

    let mut pairs = Vec::new();
    let oneshot = manga_types.first().copied().unwrap_or(false);
    let serialized = manga_types.get(1).copied().unwrap_or(false);
    let type_value = match (oneshot, serialized) {
        (true, false) => "oneshot",
        (false, true) => "serialized",
        _ => "all",
    };
    pairs.push(("type".to_owned(), type_value.to_owned()));

    for ((id, _), &selected) in STATES.iter().zip(&states) {
        if selected {
            pairs.push(("status[]".to_owned(), id.to_string()));
        }
    }
    if !is_hentai_site {
        for ((id, _), &selected) in DEMOGRAPHIES.iter().zip(&demographies) {
            if selected {
                pairs.push(("demographies[]".to_owned(), id.to_string()));
            }
        }
    }
    for ((id, _), &state) in genre_list.iter().zip(&genre_states) {
        match state {
            TriState::Include => pairs.push(("genres_include[]".to_owned(), id.to_string())),
            TriState::Exclude => pairs.push(("genres_exclude[]".to_owned(), id.to_string())),
            TriState::Ignore => {}
        }
    }
    for ((id, _), &state) in THEMES.iter().zip(&theme_states) {
        match state {
            TriState::Include => pairs.push(("themes_include[]".to_owned(), id.to_string())),
            TriState::Exclude => pairs.push(("themes_exclude[]".to_owned(), id.to_string())),
            TriState::Ignore => {}
        }
    }
    if !query.trim().is_empty() {
        pairs.push(("query".to_owned(), query.to_owned()));
    }
    pairs
}

fn apply_bool_group(target: &mut [bool], inner: &FilterChange) {
    if let Some(val) = inner.check_box_state
        && let Ok(pos) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(pos)
    {
        *slot = val;
    }
}

fn apply_tri_group(target: &mut [TriState], inner: &FilterChange) {
    if let Some(val) = inner.tri_state
        && let Ok(pos) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(pos)
    {
        *slot = val;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_bool(group: i32, item: i32, checked: bool) -> FilterChange {
        FilterChange {
            position: group,
            group_change: Some(Box::new(FilterChange {
                position: item,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    fn group_tri(group: i32, item: i32, state: TriState) -> FilterChange {
        FilterChange {
            position: group,
            group_change: Some(Box::new(FilterChange {
                position: item,
                tri_state: Some(state),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn manga_type_filter_combines_checkboxes_into_type_param() {
        assert_eq!(
            search_query_pairs(false, "", &[]),
            vec![("type".to_owned(), "all".to_owned())]
        );
        assert_eq!(
            search_query_pairs(false, "", &[group_bool(0, 0, true)]),
            vec![("type".to_owned(), "oneshot".to_owned())]
        );
        assert_eq!(
            search_query_pairs(false, "", &[group_bool(0, 1, true)]),
            vec![("type".to_owned(), "serialized".to_owned())]
        );
        assert_eq!(
            search_query_pairs(false, "", &[group_bool(0, 0, true), group_bool(0, 1, true)]),
            vec![("type".to_owned(), "all".to_owned())]
        );
    }

    #[test]
    fn non_hentai_and_hentai_filter_positions_and_query_params_match() {
        let non_hentai = search_query_pairs(
            false,
            "love",
            &[
                group_bool(1, 0, true),
                group_bool(2, 5, true),
                group_tri(3, 0, TriState::Include),
                group_tri(3, 1, TriState::Exclude),
                group_tri(4, 0, TriState::Include),
            ],
        );
        assert_eq!(
            non_hentai,
            vec![
                ("type".to_owned(), "all".to_owned()),
                ("status[]".to_owned(), "1".to_owned()),
                ("demographies[]".to_owned(), "-1".to_owned()),
                ("genres_include[]".to_owned(), "4".to_owned()),
                ("genres_exclude[]".to_owned(), "7".to_owned()),
                ("themes_include[]".to_owned(), "71".to_owned()),
                ("query".to_owned(), "love".to_owned()),
            ]
        );

        let hentai = search_query_pairs(
            true,
            "  ",
            &[
                group_tri(2, 15, TriState::Include),
                group_tri(3, 1, TriState::Exclude),
            ],
        );
        assert_eq!(
            hentai,
            vec![
                ("type".to_owned(), "all".to_owned()),
                ("genres_include[]".to_owned(), "34".to_owned()),
                ("themes_exclude[]".to_owned(), "50".to_owned()),
            ]
        );
    }
}
