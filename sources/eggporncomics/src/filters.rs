pub(crate) type UriPart = Option<&'static str>;

pub(crate) const CATEGORIES: &[(&str, UriPart)] = &[
    ("Any", None),
    ("3d comics", Some("7/3d-comics")),
    ("Anime Comics", Some("1/anime-comics")),
    ("Cartoon", Some("2/cartoon")),
    ("Dickgirls & Shemale", Some("6/dickgirls-shemale")),
    ("Doujinshi", Some("19/doujinshi")),
    ("Furry", Some("4/furry")),
    ("Games comics", Some("3/games-comics")),
    ("Hentai manga", Some("10/hentai-manga")),
    ("Interracial", Some("14/interracial")),
    ("Milf", Some("11/milf")),
    ("Mindcontrol", Some("15/mindcontrol")),
    ("Western", Some("12/western")),
    ("Yaoi and Gay", Some("8/yaoi-and-gay")),
    ("Yuri and Lesbian", Some("9/yuri-and-lesbian")),
];

pub(crate) const COMICS: &[(&str, UriPart)] = &[
    ("Any", None),
    ("3d", Some("85/3d")),
    ("Adventure Time", Some("2950/adventure-time")),
    ("Anal", Some("13/anal")),
    ("Ben 10", Some("641/ben10")),
    ("Big boobs", Some("3025/big-boobs")),
    ("Big breasts", Some("6/big-breasts")),
    ("Big cock", Some("312/big-cock")),
    ("Bigass", Some("604/big-ass-porn-comics-new")),
    ("Black cock", Some("2990/black-cock")),
    ("Blowjob", Some("7/blowjob")),
    ("Bondage", Some("24/bondage")),
    ("Breast expansion hentai", Some("102/breast-expansion-new")),
    ("Cumshot", Some("427/cumshot")),
    ("Dark skin", Some("29/dark-skin")),
    ("Dofantasy", Some("1096/dofantasy")),
    ("Double penetration", Some("87/double-penetration")),
    ("Doujin moe", Some("3028/doujin-moe")),
    ("Erotic", Some("602/erotic")),
    ("Fairy tail porn", Some("3036/fairy-tail")),
    ("Fakku", Some("1712/Fakku-Comics-new")),
    ("Fakku comics", Some("1712/fakku-comics-new")),
    ("Family Guy porn", Some("774/family-guy")),
    ("Fansadox", Some("1129/fansadox-collection")),
    ("Feminization", Some("385/feminization")),
    ("Forced", Some("315/forced")),
    ("Full color", Some("349/full-color")),
    ("Furry", Some("19/furry")),
    ("Futanari", Some("2994/futanari")),
    ("Group", Some("58/group")),
    ("Hardcore", Some("304/hardcore")),
    ("Harry Potter porn", Some("338/harry-potter")),
    ("Hentai", Some("321/hentai")),
    ("Incest", Some("3007/incest")),
    (
        "Incest - Family Therapy Top",
        Some("3007/family-therapy-top"),
    ),
    ("Incognitymous", Some("545/incognitymous")),
    ("Interracical", Some("608/interracical")),
    ("Jab Comix", Some("1695/JAB-Comics-NEW-2")),
    ("Kaos comics", Some("467/kaos")),
    ("Kim Possible porn", Some("788/kim-possible")),
    ("Lesbian", Some("313/lesbian")),
    ("Locofuria", Some("343/locofuria")),
    ("Milf", Some("48/milf")),
    ("Milftoon", Some("1678/milftoon-comics")),
    ("Muscle", Some("2/muscle")),
    ("Nakadashi", Some("10/nakadashi")),
    ("PalComix", Some("373/palcomix")),
    ("Pokemon hentai", Some("657/pokemon")),
    ("Shadbase", Some("1717/shadbase-comics")),
    ("Shemale", Some("126/shemale")),
    ("Slut", Some("301/slut")),
    ("Sparrow hentai", Some("3035/sparrow-hentai")),
    ("Star Wars hentai", Some("1344/star-wars")),
    ("Stockings", Some("51/stockings")),
    ("Superheroine Central", Some("615/superheroine-central")),
    ("The Cummoner", Some("3034/the-cummoner")),
    ("The Rock Cocks", Some("3031/the-rock-cocks")),
    ("ZZZ Comics", Some("1718/zzz-comics")),
];

#[must_use]
pub(crate) fn category_part(state: usize) -> UriPart {
    CATEGORIES.get(state).and_then(|(_, part)| *part)
}

#[must_use]
pub(crate) fn comics_part(state: usize) -> UriPart {
    COMICS.get(state).and_then(|(_, part)| *part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_parts_match_the_selected_label() {
        assert_eq!(CATEGORIES.get(1).unwrap().0, "3d comics");
        assert_eq!(category_part(0), None);
        assert_eq!(category_part(13), Some("8/yaoi-and-gay"));
        assert_eq!(category_part(99), None);
        assert_eq!(COMICS.len(), CATEGORIES.len() + 43);
    }
}
