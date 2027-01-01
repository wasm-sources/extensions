pub(crate) const GENRES: &[(&str, &str)] = &[
    ("accion", "Acción"),
    ("aventura", "Aventura"),
    ("comedia", "Comedia"),
    ("drama", "Drama"),
    ("fantasia", "Fantasía"),
    ("romance", "Romance"),
    ("terror", "Terror"),
    ("ciencia-ficcion", "Ciencia ficción"),
    ("misterio", "Misterio"),
    ("suspenso", "Suspenso"),
    ("sobrenatural", "Sobrenatural"),
    ("psicologico", "Psicológico"),
    ("slice-of-life", "Slice of life"),
    ("vida-escolar", "Vida escolar"),
    ("deportes", "Deportes"),
    ("artes-marciales", "Artes marciales"),
    ("mecha", "Mecha"),
    ("isekai", "Isekai"),
    ("historico", "Histórico"),
    ("musica", "Música"),
    ("cocina", "Cocina"),
    ("magia", "Magia"),
    ("superheroes", "Superhéroes"),
    ("crimen", "Crimen"),
    ("post-apocaliptico", "Post-apocalíptico"),
    ("cyberpunk", "Cyberpunk"),
    ("steampunk", "Steampunk"),
    ("guerra", "Guerra"),
    ("parodia", "Parodia"),
    ("tragedia", "Tragedia"),
    ("reconfortante", "Reconfortante"),
    ("novela-grafica", "Novela gráfica"),
    ("informativo", "Informativo"),
    ("biografico", "Biográfico"),
    ("animales", "Animales"),
    ("supervivencia", "Supervivencia"),
    ("reencarnacion", "Reencarnación"),
    ("mitologia", "Mitología"),
    ("shonen", "Shonen"),
    ("shojo", "Shojo"),
    ("seinen", "Seinen"),
    ("josei", "Josei"),
    ("kodomo", "Kodomo"),
    ("boys-love", "Boys Love"),
    ("girls-love", "Girls Love"),
    ("nsfw", "NSFW"),
];

pub(crate) fn genres_of(value: &str) -> Option<&'static str> {
    GENRES
        .iter()
        .find(|(key, _)| *key == value)
        .map(|(_, label)| *label)
}

pub(crate) fn filter_genres() -> impl Iterator<Item = (&'static str, &'static str)> {
    GENRES.iter().copied().filter(|(key, _)| *key != "nsfw")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_map_both_ways() {
        assert_eq!(genres_of("slice-of-life"), Some("Slice of life"));
        assert_eq!(genres_of("unknown"), None);
        assert!(filter_genres().all(|(key, _)| key != "nsfw"));
        assert_eq!(filter_genres().count(), GENRES.len() - 1);
    }
}
