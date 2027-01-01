use ext_common::api::{Filter, FilterChange};

pub(crate) const THEMES: usize = 1;

const SERIES: &[(&str, &str)] = &[
    ("Adventure Time", "adventure-time-hentai"),
    ("Akame Ga Kill !", "akame-ga-kill-hentai"),
    ("Alien", "alien-hentai"),
    ("Animal Crossing", "animal-crossing-hentai"),
    ("Apex Legends", "apex-legends-hentai"),
    ("Arknights", "arknights-hentai"),
    ("Assassination Classroom", "assassination-classroom-hentai"),
    ("Avatar", "avatar-hentai"),
    ("Azur Lane", "azur-lane-hentai"),
    ("Batman", "batman-hentai"),
    ("Beastars", "beastars-hentai"),
    ("Ben 10", "ben-10-hentai"),
    (
        "Bienvenue Chez Les Loud (The Loud House)",
        "bienvenue-chez-les-loud-hentai",
    ),
    ("Black Clover", "black-clover-hentai"),
    ("Bleach", "bleach-hentai"),
    ("Boruto", "boruto-hentai"),
    ("Bunny Girl Senpai", "bunny-girl-senpai-hentai"),
    ("Chainsaw Man", "chainsaw-man-hentai"),
    ("Danganronpa", "danganronpa-hentai"),
    ("DanMachi", "danmachi-hentai"),
    ("Darling In The Franxx", "darling-in-the-franxx-hentai"),
    ("Date A Live", "date-a-live-hentai"),
    ("Death Note", "death-note-hentai"),
    ("Demon Slayer", "demon-slayer-hentai"),
    ("Digimon", "digimon-hentai"),
    ("Dr. Stone", "dr-stone-hentai"),
    ("Dragon Ball", "dragon-ball-hentai"),
    ("Dragon Maid", "dragon-maid-hentai"),
    ("Edens Zero", "edens-zero-hentai"),
    ("Fairy Tail", "fairy-tail-hentai"),
    ("Family Guy (Les Griffin)", "family-guy-hentai"),
    ("Fate", "fate-hentai"),
    ("Final Fantasy", "final-fantasy-hentai"),
    ("Fire Emblem", "fire-emblem-hentai"),
    ("Fire Force", "fire-force-hentai"),
    ("Food Wars", "food-wars-hentai"),
    ("Fortnite", "fortnite-hentai"),
    ("Futurama", "futurama-hentai"),
    ("Gate", "gate-hentai"),
    ("Genshin Impact", "genshin-impact-hentai"),
    ("Goblin Slayer", "goblin-slayer-hentai"),
    ("Gravity Falls", "gravity-falls-hentai"),
    ("Haikyu", "haikyu-hentai"),
    ("Harry Potter", "harry-potter-hentai"),
    ("Helluva Boss", "helluva-boss-hentai"),
    ("Hentai Heroes", "hentai-heroes-hentai"),
    ("High School DxD", "high-school-dxd-hentai"),
    ("Hokuto No Ken", "hokuto-no-ken-hentai"),
    ("Hololive", "hololive-hentai"),
    ("Hunter x Hunter", "hunter-x-hunter-hentai"),
    ("Ijiranaide, Nagatoro-san", "ijiranaide-nagatoro-san-hentai"),
    (
        "Jojo's Bizarre Adventure",
        "jojo-s-bizarre-adventure-hentai",
    ),
    ("Jujutsu Kaisen", "jujutsu-kaisen-hentai"),
    ("Kill la Kill", "kill-la-kill-hentai"),
    ("Kim Possible", "kim-possible-hentai"),
    ("Komi Can’t Communicate", "komi-can-t-communicate-hentai"),
    ("KonoSuba", "konosuba-hentai"),
    ("L'Attaque Des Titans", "l-attaque-des-titans-hentai"),
    ("La Légende de Korra", "la-legende-de-korra-hentai"),
    ("La Reine des Neiges", "la-reine-des-neiges-hentai"),
    ("League Of Legends", "league-of-legends-hentai"),
    ("Les Simpson", "les-simpson-hentai"),
    ("ME!ME!ME!", "me-me-me-hentai"),
    ("Metamorphosis (Henshin)", "metamorphosis-hentai"),
    ("Monster Musume", "monster-musume-hentai"),
    ("Mortal Kombat", "mortal-kombat-hentai"),
    ("Mushoku Tensei", "mushoku-tensei-hentai"),
    ("My Hero Academia", "my-hero-academia-hentai"),
    ("My Little Pony", "my-little-pony-hentai"),
    ("Naruto", "naruto-hentai"),
    ("Neon Genesis Evangelion", "neon-genesis-evangelion-hentai"),
    ("One Piece", "one-piece-hentai"),
    ("One-Punch Man", "one-punch-man-hentai"),
    ("Overlord", "overlord-hentai"),
    ("Overwatch", "overwatch-hentai"),
    ("Persona", "persona-hentai"),
    ("Pokemon", "pokemon-hentai"),
    ("Prison School", "prison-school-hentai"),
    ("Re:Zero", "re-zero-hentai"),
    ("Rent-A-Girlfriend", "rent-a-girlfriend-hentai"),
    ("Resident Evil", "resident-evil-hentai"),
    ("Rick et Morty", "rick-et-morty-hentai"),
    ("RWBY", "rwby-hentai"),
    ("Sailor Moon", "sailor-moon-hentai"),
    ("Scooby-Doo", "scooby-doo-hentai"),
    ("Seven Deadly Sins", "seven-deadly-sins-hentai"),
    ("Sonic The Hedgehog", "sonic-the-hedgehog-hentai"),
    ("Star Wars", "star-wars-hentai"),
    ("Steven Universe", "steven-universe-hentai"),
    ("Street Fighter", "street-fighter-hentai"),
    ("Super Mario", "super-mario-hentai"),
    ("Sword Art Online", "sword-art-online-hentai"),
    ("Teen Titans", "teen-titans-hentai"),
    (
        "The Quintessential Quintuplets",
        "the-quintessential-quintuplets-hentai",
    ),
    ("To Love-ru", "to-love-ru-hentai"),
    ("Tokyo Ghoul", "tokyo-ghoul-hentai"),
    ("Tokyo Revengers", "tokyo-revengers-hentai"),
    ("Valorant", "valorant-hentai"),
    ("Zelda", "zelda-hentai"),
    ("Zootopia", "zootopia-hentai"),
];

pub(crate) fn series_slug(state: usize) -> Option<&'static str> {
    state
        .checked_sub(2)
        .and_then(|index| SERIES.get(index))
        .map(|(_, slug)| *slug)
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![Filter::Select {
        name: "Catégorie".to_owned(),
        values: std::iter::once("Héroïnes")
            .chain(std::iter::once("Thèmes"))
            .chain(SERIES.iter().map(|(label, _)| *label))
            .map(ToOwned::to_owned)
            .collect(),
        default: 0,
    }]
}

pub(crate) fn selected_state(changes: &[FilterChange]) -> usize {
    changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_two_options_are_the_lists_not_series() {
        assert_eq!(series_slug(0), None);
        assert_eq!(series_slug(1), None);
        assert_eq!(series_slug(2), Some("adventure-time-hentai"));
        assert_eq!(series_slug(101), Some("zootopia-hentai"));
        assert_eq!(series_slug(102), None);
    }

    #[test]
    fn the_category_filter_lists_every_option() {
        let filters = filter_list();
        assert_eq!(filters.len(), 1);
        match filters.first().unwrap() {
            Filter::Select {
                values, default, ..
            } => {
                assert_eq!(values.len(), 102);
                assert_eq!(*values.first().unwrap(), "Héroïnes");
                assert_eq!(*values.get(1).unwrap(), "Thèmes");
                assert_eq!(*values.get(101).unwrap(), "Zootopia");
                assert_eq!(*default, 0);
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. }) => panic!("unexpected filter {other:?}"),
        }
    }

    #[test]
    fn the_selected_category_comes_from_position_zero() {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(14),
            ..FilterChange::default()
        }];
        assert_eq!(selected_state(&changes), 14);
        assert_eq!(selected_state(&[]), 0);
    }
}
