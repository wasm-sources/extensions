use ext_common::api::{Filter, FilterChange};

const SORT_OPTIONS: &[(&str, &str, &str); 4] = &[
    ("Mais Popular", "views", "desc"),
    ("Últimas Atualizações", "ultimo_capitulo", "desc"),
    ("Mais Recente", "data", "desc"),
    ("Título (A-Z)", "titulo", "asc"),
];

const TYPES: &[(&str, &str)] = &[
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Manga", "manga"),
    ("Webtoon", "webtoon"),
    ("Comic", "comic"),
];

const GENRES: &[(&str, &str)] = &[
    ("4-koma", "4-koma"),
    ("Ação", "ação"),
    ("Adaptação", "adaptação"),
    ("Adaptation", "adaptation"),
    ("Adulto", "adulto"),
    ("Aliens", "aliens"),
    ("Animais", "animais"),
    ("Animals", "animals"),
    ("Anthology", "anthology"),
    ("Apocalipse", "apocalipse"),
    ("Argos", "argos"),
    ("Artes Marciais", "artes marciais"),
    ("Ativo", "ativo"),
    ("Atualização", "atualização"),
    ("Auto-publicado", "auto-publicado"),
    ("Aventura", "aventura"),
    ("Award Winning", "award winning"),
    ("BL", "bl"),
    ("Bizarro", "bizarro"),
    ("Comédia", "comédia"),
    ("Completo", "completo"),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Crossdressing", "crossdressing"),
    ("Culinária", "culinária"),
    ("Cultivo", "cultivo"),
    ("Delinquents", "delinquents"),
    ("Demônios", "demônios"),
    ("Deuses", "deuses"),
    ("Doujinshi", "doujinshi"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Escola", "escola"),
    ("Esporte", "esporte"),
    ("Esportes", "esportes"),
    ("FKscan", "fkscan"),
    ("Familia", "familia"),
    ("Fantasia", "fantasia"),
    ("Ficção Científica", "ficção científica"),
    ("Filosófico", "filosófico"),
    ("Full Color", "full color"),
    ("Genérico", "genérico"),
    ("Gender Bender", "gender bender"),
    ("Ghosts", "ghosts"),
    ("Gore", "gore"),
    ("Guerra", "guerra"),
    ("Gyaru", "gyaru"),
    ("Harém", "harém"),
    ("Histórico", "histórico"),
    ("Horror", "horror"),
    ("Incest", "incest"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Kamen Rider", "kamen rider"),
    ("Linha do Tempo", "linha do tempo"),
    ("Loli", "loli"),
    ("Long Strip", "long strip"),
    ("Luta", "luta"),
    ("Médico", "médico"),
    ("Música", "música"),
    ("Mafia", "mafia"),
    ("Magia", "magia"),
    ("Mecha", "mecha"),
    ("Mechas", "mechas"),
    ("Militar", "militar"),
    ("Mistério", "mistério"),
    ("Moderno", "moderno"),
    ("Monster Girls", "monster girls"),
    ("Monstros", "monstros"),
    ("Murim", "murim"),
    ("Music", "music"),
    ("NextSakura Scan", "nextsakura scan"),
    ("Ninja", "ninja"),
    ("Nitury Scan", "nitury scan"),
    ("Office Workers", "office workers"),
    ("Official Colored", "official colored"),
    ("One Shot", "one shot"),
    ("Oneshot", "oneshot"),
    ("Police", "police"),
    ("Policial", "policial"),
    ("Post-Apocalyptic", "post-apocalyptic"),
    ("Psicológico", "psicológico"),
    ("Reencarnação", "reencarnação"),
    ("Regressão", "regressão"),
    ("Reincarnation", "reincarnation"),
    ("Reverse Harem", "reverse harem"),
    ("Romance", "romance"),
    (
        "Sagrado Império da Britannia",
        "sagrado império da britannia",
    ),
    ("Saint Seiya", "saint seiya"),
    ("Samurai", "samurai"),
    ("School Life", "school life"),
    ("Seinen", "seinen"),
    ("Sempre ao seu lado Scan", "sempre ao seu lado scan"),
    ("Shota", "shota"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen ai"),
    ("Sistema", "sistema"),
    ("Slice of Life", "slice of life"),
    ("Sobrenatural", "sobrenatural"),
    ("Sobrevivência", "sobrevivência"),
    ("Super Poderes", "super poderes"),
    ("Super-herói", "super-herói"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("Suspense", "suspense"),
    ("Terror", "terror"),
    ("Thriller", "thriller"),
    ("Time Travel", "time travel"),
    ("Tokusatsu", "tokusatsu"),
    ("Tragédia", "tragédia"),
    ("Vampires", "vampires"),
    ("Vampiros", "vampiros"),
    ("Vida Escolar", "vida escolar"),
    ("Video Games", "video games"),
    ("Villainess", "villainess"),
    ("Vingança", "vingança"),
    ("Volta no Tempo", "volta no tempo"),
    ("Wuxia", "wuxia"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("Zombies", "zombies"),
    ("jogos", "jogos"),
    ("shonen ai", "shonen ai"),
];

pub(crate) const SORT_POSITION: usize = 0;
pub(crate) const TYPE_POSITION: usize = 3;
pub(crate) const GENRE_POSITION: usize = 6;

fn check_boxes(table: &[(&str, &str)]) -> Vec<Filter> {
    table
        .iter()
        .map(|(label, _)| Filter::CheckBox {
            name: (*label).to_owned(),
            default: false,
        })
        .collect()
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tipo".to_owned(),
        },
        Filter::Group {
            name: "Tipos".to_owned(),
            filters: check_boxes(TYPES),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Gêneros".to_owned(),
        },
        Filter::Group {
            name: "Gêneros".to_owned(),
            filters: check_boxes(GENRES),
        },
    ]
}

#[must_use]
pub(crate) fn sort_value(index: usize) -> (&'static str, &'static str) {
    match SORT_OPTIONS.get(index) {
        Some((_, sort, order)) => (sort, order),
        None => (SORT_OPTIONS[0].1, SORT_OPTIONS[0].2),
    }
}

fn checked_values(
    changes: &[FilterChange],
    position: usize,
    table: &'static [(&'static str, &'static str)],
) -> Vec<&'static str> {
    let mut checked: Vec<(usize, &'static str)> = Vec::new();
    for change in changes {
        if usize::try_from(change.position).ok() != Some(position) {
            continue;
        }
        let Some(group) = change.group_change.as_deref() else {
            continue;
        };
        if group.check_box_state != Some(true) {
            continue;
        }
        let Ok(index) = usize::try_from(group.position) else {
            continue;
        };
        if let Some((_, value)) = table.get(index) {
            checked.push((index, value));
        }
    }
    checked.sort_by_key(|(index, _)| *index);
    checked.dedup_by_key(|(index, _)| *index);
    checked.into_iter().map(|(_, value)| value).collect()
}

#[must_use]
pub(crate) fn type_values(changes: &[FilterChange]) -> Vec<&'static str> {
    checked_values(changes, TYPE_POSITION, TYPES)
}

#[must_use]
pub(crate) fn genre_values(changes: &[FilterChange]) -> Vec<&'static str> {
    checked_values(changes, GENRE_POSITION, GENRES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::api::FilterChange;

    fn group(position: i32, child: i32, checked: bool) -> FilterChange {
        FilterChange {
            position,
            group_change: Some(Box::new(FilterChange {
                position: child,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn sort_defaults_to_the_first_option() {
        assert_eq!(sort_value(0), ("views", "desc"));
        assert_eq!(sort_value(3), ("titulo", "asc"));
        assert_eq!(sort_value(9), ("views", "desc"));
    }

    #[test]
    fn only_checked_group_children_are_collected_in_table_order() {
        let changes = vec![group(6, 4, true), group(6, 1, true), group(6, 2, false)];
        assert_eq!(genre_values(&changes), vec!["ação", "adulto"]);
        assert_eq!(type_values(&changes), Vec::<&str>::new());
        let types = vec![group(3, 2, true)];
        assert_eq!(type_values(&types), vec!["manga"]);
    }

    #[test]
    fn the_filter_list_matches_the_original_layout() {
        let list = filters();
        assert_eq!(list.len(), 7);
        assert!(
            matches!(list.first().unwrap(), Filter::Select { name, .. } if name == "Ordenar por")
        );
        assert!(
            matches!(list.get(3).unwrap(), Filter::Group { name, filters } if name == "Tipos" && filters.len() == 5)
        );
        assert!(
            matches!(list.get(6).unwrap(), Filter::Group { name, filters } if name == "Gêneros" && filters.len() == GENRES.len())
        );
    }
}
