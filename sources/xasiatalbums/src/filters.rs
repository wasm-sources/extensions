const INITIAL_CATEGORIES: &[(&str, &str)] = &[
    ("None", ""),
    ("China & Taiwan", "albums/categories/china-taiwan"),
    ("South Korea", "albums/categories/korea"),
    ("JAV & AV Models", "albums/categories/jav"),
    ("Gravure Idols", "albums/categories/gravure-idols"),
    ("Amateur", "albums/categories/amateur3"),
    ("Western Girls", "albums/categories/western-girls"),
    ("Southeast Asia", "albums/categories/southeast-asia"),
    ("JAV Amateur", "albums/categories/jav-amateur"),
    ("Cosplay", "albums/tags/cosplay"),
    ("Japanese", "albums/tags/japanese"),
    ("Japan", "albums/tags/japan"),
    ("Photobook", "albums/tags/photobook"),
    ("Friday", "albums/tags/friday"),
    ("Korean", "albums/tags/korean"),
    (
        "Friday Digital Photobook",
        "albums/tags/friday-digital-photobook",
    ),
    ("Graphis", "albums/tags/graphis"),
    ("Lovepop", "albums/tags/lovepop"),
    ("Fantia", "albums/tags/fantia"),
    ("Gals", "albums/tags/gals"),
    ("Friday Gold", "albums/tags/friday-gold"),
    ("Girlz-High", "albums/tags/girlz-high"),
    ("Xiuren", "albums/tags/xiuren"),
    ("Weekly Playboy", "albums/tags/weekly-playboy"),
    ("Leehee Express", "albums/tags/leehee-express"),
    ("Flash", "albums/tags/flash"),
    ("Young Magazine", "albums/tags/young-magazine"),
    ("Bunny", "albums/tags/bunny"),
    ("Nude", "albums/tags/nude"),
    ("JVID", "albums/tags/jvid"),
    ("Maid", "albums/tags/maid"),
    ("Artgravia", "albums/tags/artgravia"),
    ("Onlyfans", "albums/tags/onlyfans"),
    ("Young Jump", "albums/tags/young-jump"),
    ("Young Champion", "albums/tags/young-champion"),
    ("Big Comic Spirits", "albums/tags/big-comic-spirits"),
    ("Uniform", "albums/tags/uniform"),
    ("Shonen Magazine", "albums/tags/shonen-magazine"),
    ("Xiaoyu", "albums/tags/xiaoyu"),
    ("Summertime", "albums/tags/summertime"),
    ("Patreon", "albums/tags/patreon"),
    ("Swimsuit", "albums/tags/swimsuit"),
    ("Tiny Body", "albums/tags/tiny-body"),
    ("Yuuhui", "albums/tags/yuuhui"),
    ("Yanmaga Web", "albums/tags/yanmaga-web"),
    ("Shonen Sunday", "albums/tags/shonen-sunday"),
    ("Bejean On Line", "albums/tags/bejean-on-line"),
    ("Djawa", "albums/tags/djawa"),
    ("Pure Media", "albums/tags/pure-media"),
    ("School", "albums/tags/school"),
    ("Night", "albums/tags/night"),
    ("Espacia Korea", "albums/tags/espacia-korea"),
    ("Bikini", "albums/tags/bikini"),
    ("Black", "albums/tags/black"),
    ("Bluecake", "albums/tags/bluecake"),
    ("Teen", "albums/tags/teen"),
    ("Loozy", "albums/tags/loozy"),
    ("Allgravure", "albums/tags/allgravure"),
    ("Girls", "albums/tags/girls"),
];

pub(crate) const PINNED: &str = "None";

pub(crate) struct Categories {
    entries: Vec<(String, String)>,
}

impl Categories {
    pub(crate) fn initial() -> Self {
        Self {
            entries: INITIAL_CATEGORIES
                .iter()
                .map(|(name, path)| ((*name).to_owned(), (*path).to_owned()))
                .collect(),
        }
    }

    pub(crate) fn register(&mut self, name: &str, path: &str) {
        match self.entries.iter_mut().find(|(known, _)| known == name) {
            Some(entry) => path.clone_into(&mut entry.1),
            None => self.entries.push((name.to_owned(), path.to_owned())),
        }
    }

    pub(crate) fn choices(&self) -> Vec<(String, String)> {
        let mut sorted: Vec<(String, String)> = self
            .entries
            .iter()
            .filter(|(name, _)| name != PINNED)
            .cloned()
            .collect();
        sorted.sort_by_key(|(name, _)| name.to_lowercase());
        let mut choices = vec![(PINNED.to_owned(), String::new())];
        choices.extend(sorted);
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_stays_first_and_the_rest_sort_case_insensitively() {
        let mut categories = Categories::initial();
        categories.register("alpha lower", "albums/tags/alpha-lower");
        let names: Vec<String> = categories
            .choices()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names.first().map(String::as_str), Some("None"));
        let rest = names.get(1..).unwrap();
        assert!(rest.windows(2).all(
            |pair| pair.first().unwrap().to_lowercase() <= pair.get(1).unwrap().to_lowercase()
        ));
        assert!(rest.iter().any(|name| name == "alpha lower"));
    }

    #[test]
    fn registering_a_known_name_keeps_its_position() {
        let mut categories = Categories::initial();
        let before = categories.entries.len();
        categories.register("Cosplay", "albums/tags/cosplay-2");
        assert_eq!(categories.entries.len(), before);
    }
}
