use md5::{Digest, Md5};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MangaUrl {
    Path,
    MangaSegment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    pub name: &'static str,
    pub lang: &'static str,
    pub base_url: &'static str,
    pub version_id: i32,
    pub id: Option<i64>,
    pub manga_url: MangaUrl,
}

const fn site(
    name: &'static str,
    lang: &'static str,
    base_url: &'static str,
    version_id: i32,
    manga_url: MangaUrl,
) -> Site {
    Site {
        name,
        lang,
        base_url,
        version_id,
        id: None,
        manga_url,
    }
}

pub const TUTTOANIMEMANGA: Site = site(
    "TuttoAnimeManga",
    "it",
    "https://tuttoanimemanga.net",
    1,
    MangaUrl::Path,
);
pub const GTO: Site = site(
    "GTO The Great Site",
    "it",
    "https://reader.gtothegreatsite.net",
    2,
    MangaUrl::Path,
);
pub const PHOENIXSCANS: Site = site(
    "Phoenix Scans",
    "it",
    "https://www.phoenixscans.com",
    2,
    MangaUrl::Path,
);
pub const LUPITEAM: Site = site("LupiTeam", "it", "https://lupiteam.net", 2, MangaUrl::Path);
pub const HNISCANTRAD: Site = site(
    "HNI-Scantrad",
    "all",
    "https://hni-scantrad.net",
    1,
    MangaUrl::Path,
);
pub const FMTEAM: Site = Site {
    manga_url: MangaUrl::MangaSegment,
    ..site("FMTEAM", "fr", "https://fmteam.fr", 2, MangaUrl::Path)
};
pub const BLUESOLO: Site = site("Blue Solo", "fr", "https://bluesolo.org", 1, MangaUrl::Path);
pub const MANGACORPORATION: Site = site(
    "Manga-Corporation",
    "fr",
    "https://manga-corporation.com",
    1,
    MangaUrl::Path,
);

#[must_use]
pub fn source_id(name: &str, lang: &str, version_id: i32) -> i64 {
    let key = format!("{}/{}/{}", name.to_lowercase(), lang, version_id);
    let digest = Md5::digest(key.as_bytes());
    let mut id: i64 = 0;
    for byte in &digest[..8] {
        id = (id << 8) | i64::from(*byte);
    }
    id & i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_site_has_the_expected_identity() {
        let sites = [
            (TUTTOANIMEMANGA, "it", 1),
            (GTO, "it", 2),
            (PHOENIXSCANS, "it", 2),
            (LUPITEAM, "it", 2),
            (HNISCANTRAD, "all", 1),
            (FMTEAM, "fr", 2),
            (BLUESOLO, "fr", 1),
            (MANGACORPORATION, "fr", 1),
        ];
        for (site, lang, version) in sites {
            assert_eq!(site.lang, lang);
            assert_eq!(site.version_id, version);
            assert!(site.base_url.starts_with("https://"));
            assert!(site.id.is_none());
        }
    }

    #[test]
    fn fmtteam_uses_the_manga_path_override() {
        assert_eq!(FMTEAM.manga_url, MangaUrl::MangaSegment);
        assert_eq!(PHOENIXSCANS.manga_url, MangaUrl::Path);
    }
}
