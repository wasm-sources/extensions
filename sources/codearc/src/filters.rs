const CONTENT: &[(&str, &str)] = &[
    ("Todo tipo de contenido", ""),
    ("Doujinshi", "1"),
    ("Manga", "2"),
    ("Manhwa", "3"),
    ("Manhua", "4"),
    ("Comic", "5"),
    ("Recopilación", "6"),
    ("Artista CG", "7"),
];
const FORMAT: &[(&str, &str)] = &[
    ("Serie y One-shot", ""),
    ("Solo Serie", "serie"),
    ("Solo One-shot", "oneshot"),
];
const SORT: &[(&str, &str)] = &[
    ("Mas recientes", ""),
    ("Mas popular del dia", "popular_day"),
    ("Mas popular de la semana", "popular_week"),
    ("Mas popular del mes", "popular_month"),
    ("Mas popular desde siempre", "popular_all"),
];
const GENRES: &[(&str, &str)] = &[
    ("Acción", "accion"),
    ("Adulto", "adulto"),
    ("Age Gap", "age-gap"),
    ("Ahegao", "ahegao"),
    ("Amiga de la Infancia", "amiga-de-la-infancia"),
    ("Anal", "anal"),
    ("Asfixia", "asfixia"),
    ("BDSM", "bdsm"),
    ("BL", "bl"),
    ("Bbw", "bbw"),
    ("Besos", "besos"),
    ("Big Breasts", "big-breasts"),
    ("Big Penis", "big-penis"),
    ("Bikini", "bikini"),
    ("Blowjob", "blowjob"),
    ("Bronceada", "bronceada"),
    ("Bruja", "bruja"),
    ("Bukkake", "bukkake"),
    ("Cabello claro", "cabello-claro"),
    ("Cabello corto", "cabello-corto"),
    ("Cheating", "cheating"),
    ("Chica alta", "chica-alta"),
    ("Coletas", "coletas"),
    ("Collar", "collar"),
    ("Comedia", "comedia"),
    ("Condón", "condon"),
    ("Control mental", "control-mental"),
    ("Corrupción", "corrupcion"),
    ("Cosplay", "cosplay"),
    ("Creampie", "creampie"),
    ("Culo grande", "culo-grande"),
    ("Dark skin", "dark-skin"),
    ("Deformación de estomago", "deformacion-de-estomago"),
    ("Diferencia de edad", "diferencia-de-edad"),
    ("Dilf", "dilf"),
    ("Doble penetraciòn", "doble-penetracion"),
    ("Dominación", "dominacion"),
    ("Drama", "drama"),
    ("Drogas", "drogas"),
    ("Ecchi", "ecchi"),
    ("Elfa", "elfa"),
    ("Embarazo", "embarazo"),
    ("Enfermera", "enfermera"),
    ("Escuela", "escuela"),
    ("Exhibicionismo", "exhibicionismo"),
    ("Fantasía", "fantasia"),
    ("Femboy", "femboy"),
    ("Feminization", "feminization"),
    ("Filming", "filming"),
    ("Full Color", "full-color"),
    ("Furry", "furry"),
    ("Futanari", "futanari"),
    ("Garganta Profunda", "garganta-profunda"),
    ("Gender Change", "gender-change"),
    ("Gilf", "gilf"),
    ("Goblin", "goblin"),
    ("Grabación", "grabacion"),
    ("Guantes", "guantes"),
    ("Gyaru", "gyaru"),
    ("Harem", "harem"),
    ("Hidden Sex", "hidden-sex"),
    ("Hipnosis", "hipnosis"),
    ("Idol", "idol"),
    ("Incesto", "incesto"),
    ("Infidelidad", "infidelidad"),
    ("Interracial", "interracial"),
    ("Kissing", "kissing"),
    ("Lamer Pies", "lamer-pies"),
    ("Lenceria", "lenceria"),
    ("Lentes", "lentes"),
    ("MILF", "milf"),
    ("Madre x Hijo", "madre-x-hijo"),
    ("Maid", "maid"),
    ("Mascara", "mascara"),
    ("Masturbacion", "masturbacion"),
    ("Matrimonio", "matrimonio"),
    ("Mature", "mature"),
    ("Mind Break", "mind-break"),
    ("Monster Girls", "monster-girls"),
    ("Musculos", "musculos"),
    ("NTR", "ntr"),
    ("Nakadashi", "nakadashi"),
    ("Netori", "netori"),
    ("Ninfomana", "ninfomana"),
    ("Nipple Piercing", "nipple-piercing"),
    ("Noona", "noona"),
    ("Nurse", "nurse"),
    ("Nympho", "nympho"),
    ("Oficina", "oficina"),
    ("Orgía", "orgia"),
    ("Oyakodon", "oyakodon"),
    ("Paizuri", "paizuri"),
    ("Parodia", "parodia"),
    ("Pechos grandes", "pechos-grandes"),
    ("Pechos pequeños", "pechos-pequenos"),
    ("Personality Excretion", "personality-excretion"),
    ("Piel Oscura", "piel-oscura"),
    ("Piercing", "piercing"),
    ("Possession", "possession"),
    ("Profesora", "profesora"),
    ("Prostitución", "prostitucion"),
    ("Reverse Harem", "reverse-harem"),
    ("Romance", "romance"),
    ("Roommates", "roommates"),
    ("Secretary", "secretary"),
    ("Seducción", "seduccion"),
    ("Sex Toys", "sex-toys"),
    ("Shota", "shota"),
    ("Sin Censura", "sin-censura"),
    ("Sin Penetración", "sin-penetracion"),
    ("Sister", "sister"),
    ("SkinSuit", "skinsuit"),
    ("Slice of Life", "slice-of-life"),
    ("Sobrenatural", "sobrenatural"),
    ("Solo Hombres", "solo-hombres"),
    ("Squirting", "squirting"),
    ("Stockings", "stockings"),
    ("Stomach Deformation", "stomach-deformation"),
    ("Story Arc", "story-arc"),
    ("Succubus", "succubus"),
    ("Sucubo", "sucubo"),
    ("SuperHéroe", "superheroe"),
    ("Swinging", "swinging"),
    ("Tankoubon", "tankoubon"),
    ("Teacher", "teacher"),
    ("Tetas grandes", "tetas-grandes"),
    ("Tomboy", "tomboy"),
    ("Tomgirl", "tomgirl"),
    ("Trio", "trio"),
    ("Triángulo Amoroso", "triangulo-amoroso"),
    ("Tsundere", "tsundere"),
    ("Universidad", "universidad"),
    ("Vainilla", "vainilla"),
    ("Vecinos", "vecinos"),
    ("Venganza", "venganza"),
    ("Virgen", "virgen"),
    ("Voyeurismo", "voyeurismo"),
    ("X-Ray", "x-ray"),
    ("Yaoi", "yaoi"),
    ("Yuri", "yuri"),
    ("assjob", "assjob"),
    ("beauty mark", "beauty-mark"),
    ("big areolae", "big-areolae"),
    ("big ass", "big-ass"),
    ("big nipples", "big-nipples"),
    ("blowjob face", "blowjob-face"),
    ("bondage", "bondage"),
    ("cervix penetration", "cervix-penetration"),
    ("corset", "corset"),
    ("estimilacion de pezones", "estimilacion-de-pezones"),
    ("extra", "extra"),
    ("femdom", "femdom"),
    ("fishnets", "fishnets"),
    ("focus anal", "focus-anal"),
    ("footjob", "footjob"),
    ("fundoshi", "fundoshi"),
    ("garter belt", "garter-belt"),
    ("glasses", "glasses"),
    ("hairy", "hairy"),
    ("hairy armpits", "hairy-armpits"),
    ("hotpants", "hotpants"),
    ("huge breasts", "huge-breasts"),
    ("incest", "incest"),
    ("inflation", "inflation"),
    ("inseki", "inseki"),
    ("lactation", "lactation"),
    ("lingerie", "lingerie"),
    ("medias", "medias"),
    ("mother", "mother"),
    ("multiple orgasms", "multiple-orgasms"),
    ("ncensored", "ncensored"),
    ("rape", "rape"),
    ("ryona", "ryona"),
    ("sleeping", "sleeping"),
    ("sweating", "sweating"),
    ("swimsuit", "swimsuit"),
    ("tall girl", "tall-girl"),
    ("traje de baño", "traje-de-bano"),
    ("twintails", "twintails"),
    ("uncensored", "uncensored"),
    ("virginity", "virginity"),
    ("vomit", "vomit"),
];
use super::{BASE, Filter, FilterChange, SourceError, Url, error};

type Options = &'static [(&'static str, &'static str)];
const SELECTS: [(&str, &str, Options); 3] = [
    ("Tipo de contenido", "tipo", CONTENT),
    ("Formato de publicación", "formato", FORMAT),
    ("Ordenar por", "sort", SORT),
];

pub(crate) fn all() -> Vec<Filter> {
    let mut filters: Vec<_> = SELECTS
        .iter()
        .map(|(name, _, opts)| Filter::Select {
            name: (*name).into(),
            values: opts.iter().map(|p| p.0.into()).collect(),
            default: 0,
        })
        .collect();
    filters.push(Filter::Group {
        name: "Géneros".into(),
        filters: GENRES
            .iter()
            .map(|p| Filter::CheckBox {
                name: p.0.into(),
                default: false,
            })
            .collect(),
    });
    filters
}

pub(crate) fn search(
    page: i32,
    query: &str,
    changes: &[FilterChange],
) -> Result<(String, bool), SourceError> {
    let mut selected = [""; 3];
    let mut genres = [false; GENRES.len()];
    for change in changes {
        if change.position == 3 {
            if let Some(inner) = &change.group_change
                && let Ok(index) = usize::try_from(inner.position)
                && let Some(slot) = genres.get_mut(index)
            {
                *slot = inner.check_box_state == Some(true);
            }
        } else if let Ok(i) = usize::try_from(change.position)
            && let Some((_, _, opts)) = SELECTS.get(i)
            && let Some(index) = change.select_state.and_then(|n| usize::try_from(n).ok())
            && let Some((_, value)) = opts.get(index)
            && let Some(slot) = selected.get_mut(i)
        {
            *slot = value;
        }
    }
    let genres = GENRES
        .iter()
        .zip(genres)
        .filter_map(|(p, on)| on.then_some(p.1))
        .collect::<Vec<_>>()
        .join(",");
    let api = !query.is_empty() && selected == [""; 3] && genres.is_empty();
    let path = if api { "/api/mangas/search" } else { "/list" };
    let mut url = Url::parse(&format!("{BASE}{path}")).map_err(error)?;
    {
        let mut params = url.query_pairs_mut();
        if !api {
            params.append_pair("page", &page.to_string());
        }
        if !query.is_empty() {
            params.append_pair("q", query);
        }
        if api {
            params.append_pair("limit", "50");
        }
        for ((_, key, _), value) in SELECTS.iter().zip(selected) {
            if !value.is_empty() {
                params.append_pair(key, value);
            }
        }
        if !genres.is_empty() {
            params.append_pair("generos", &genres);
        }
    }
    Ok((url.as_str().replace('+', "%20"), api))
}
