mod dto;
mod filters;
mod i18n;
mod prefs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Duration};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use url::Url;

use crate::dto::{
    ARTIST, AUTHOR, AggregateDto, AggregateVolumeDto, AtHomeDto, AuthorDto, COVER_ART, ChapterDto,
    CoverDto, CustomListDto, DataDto, LocalizedString, MANGA, MangaAttributesDto, MangaDto,
    PagedDto, RelationshipDto, SCANLATION_GROUP, USER,
};
use crate::filters::{
    ALL_LANGUAGES, apply_filters, author_filter_text, create_filter_list, tag_name_map,
};
use crate::i18n::{Intl, language_display_name};
use crate::prefs::{
    ALL_CONTENT_RATINGS, Prefs, TITLE_PREF_VAL_EXTENSION, TITLE_PREF_VAL_ROMANIZED,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangadex.org";
const API_URL: &str = "https://api.mangadex.org";
const MANGA_LIMIT: i32 = 20;
const MANGA_IDS_LIMIT: usize = 100;
const LATEST_CHAPTER_LIMIT: i32 = 100;
const AT_HOME_TOKEN_LIFESPAN_MS: i64 = 5 * 60 * 1000;
const MEMO_UNAVAILABLE: &str = "unavailable";

const PREFIX_ID_SEARCH: &str = "id:";
const PREFIX_CH_SEARCH: &str = "ch:";
const PREFIX_GRP_SEARCH: &str = "grp:";
const PREFIX_AUTHOR_SEARCH: &str = "author:";
const PREFIX_USER_SEARCH: &str = "usr:";
const PREFIX_LIST_SEARCH: &str = "list:";

const DEFAULT_BLOCKED_GROUPS: &[&str] = &[
    "5fed0576-8b94-4f9a-b6a7-08eecd69800d",
    "06a9fecb-b608-4f19-b93c-7caab06b7f44",
    "8d8ecf83-8d42-4f8c-add8-60963f9f28d9",
    "caa63201-4a17-4b7f-95ff-ed884a2b7e60",
    "319c1b10-cbd0-4f55-a46e-c4ee17e65139",
    "4f1de6a2-f0c5-4ac5-bce5-02c7dbb67deb",
];

const NO_GROUP_UUID: &str = "00e03853-1b96-4f41-9542-c71b8692033b";
const ONESHOT_TAG_ID: &str = "0234a31e-a729-4e28-9d6a-3f87c4966b9e";
const ANTHOLOGY_TAG_ID: &str = "51d83883-4103-437c-b4b1-731cb73d786c";

pub const IDS: &[(&str, i64)] = &[
    ("all", 6_404_943_692_147_160_087),
    ("af", 4_638_673_959_522_768_501),
    ("sq", 987_803_387_023_224_960),
    ("ar", 3_339_599_426_223_341_161),
    ("az", 9_127_464_796_236_242_233),
    ("eu", 1_553_736_397_938_752_611),
    ("be", 3_601_180_820_582_582_605),
    ("bn", 4_150_470_519_566_206_911),
    ("bg", 5_463_447_640_980_279_236),
    ("my", 1_347_402_746_269_051_958),
    ("ca", 5_860_541_308_324_630_662),
    ("zh-Hans", 5_148_895_169_070_562_838),
    ("zh-Hant", 1_493_666_528_525_752_601),
    ("cv", 2_072_928_884_077_964_642),
    ("hr", 8_548_374_501_079_910_130),
    ("cs", 3_578_612_018_159_256_808),
    ("da", 425_785_191_804_166_217),
    ("nl", 6_750_440_049_024_086_587),
    ("en", 2_499_283_573_021_220_255),
    ("eo", 2_819_252_027_406_613_931),
    ("et", 8_773_024_089_257_004_344),
    ("fil", 8_578_871_918_181_236_609),
    ("fi", 8_254_121_249_433_835_847),
    ("fr", 4_505_830_566_611_664_829),
    ("ka", 8_952_567_078_513_962_586),
    ("de", 5_098_537_545_549_490_547),
    ("el", 3_260_701_926_561_129_943),
    ("he", 1_424_273_154_577_029_558),
    ("hi", 6_840_513_937_945_146_538),
    ("hu", 4_284_949_320_785_450_865),
    ("ga", 3_686_775_439_235_747_344),
    ("id", 3_807_502_156_582_598_786),
    ("it", 1_952_071_260_038_453_057),
    ("ja", 1_411_768_577_036_936_240),
    ("jv", 1_573_550_798_452_063_564),
    ("kk", 8_884_149_958_776_527_952),
    ("ko", 3_285_208_643_537_017_688),
    ("la", 764_587_568_075_398_530),
    ("lt", 737_986_167_355_114_438),
    ("ms", 1_471_784_905_273_036_181),
    ("mn", 5_967_745_367_608_513_818),
    ("ne", 954_368_055_061_084_457),
    ("no", 4_872_213_291_993_424_667),
    ("fa", 3_781_216_447_842_245_147),
    ("pl", 8_033_579_885_162_383_068),
    ("pt-BR", 2_655_149_515_337_070_132),
    ("pt", 5_189_216_366_882_819_742),
    ("ro", 4_774_459_486_579_224_459),
    ("ru", 2_098_905_203_823_335_614),
    ("sr", 3_507_378_005_483_435_886),
    ("sk", 2_875_503_798_326_600_410),
    ("es-419", 4_938_773_340_256_184_018),
    ("es", 6_400_665_728_063_187_402),
    ("sv", 1_145_824_452_519_314_725),
    ("ta", 4_273_071_356_706_429_527),
    ("te", 6_886_894_829_142_702_925),
    ("th", 1_713_554_459_881_080_228),
    ("tr", 3_846_770_256_925_560_569),
    ("uk", 5_779_037_855_201_976_894),
    ("ur", 72_800_122_520_214_493),
    ("uz", 2_838_715_564_514_827_672),
    ("vi", 9_194_073_792_736_219_759),
];

struct AtHomeHost {
    url: String,
    fetched_at: i64,
}

pub struct MangaDex {
    info: SourceInfo,
    dex_lang: String,
    intl: Intl,
    tag_names: HashMap<&'static str, String>,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    author_ids: Mutex<HashMap<String, String>>,
    at_home_hosts: Mutex<HashMap<String, AtHomeHost>>,
    uuid_regex: Regex,
}

impl MangaDex {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        let dex_lang = map_dex_lang(lang).to_owned();
        let intl = Intl::new(lang);
        let tag_names = tag_name_map(&intl);
        Self {
            info: SourceInfo {
                id,
                name: "MangaDex".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaDex ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            dex_lang,
            intl,
            tag_names,
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            author_ids: Mutex::new(HashMap::new()),
            at_home_hosts: Mutex::new(HashMap::new()),
            #[expect(clippy::expect_used, reason = "constant valid uuid regex")]
            uuid_regex: Regex::new(
                "[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
            )
            .expect("static uuid regex"),
        }
    }

    fn prefs_snapshot(&self) -> Result<Prefs, SourceError> {
        self.prefs
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(api_request(url)).await?.success()?;
        parse_json(&response)
    }

    fn latest_updates_url(
        &self,
        page: i32,
        uploader: Option<&str>,
        prefs: &Prefs,
    ) -> Result<Url, SourceError> {
        let mut url = parse_url(&format!("{API_URL}/chapter"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("offset", &(LATEST_CHAPTER_LIMIT * (page - 1)).to_string());
            pairs.append_pair("limit", &LATEST_CHAPTER_LIMIT.to_string());
            if self.dex_lang != ALL_LANGUAGES {
                pairs.append_pair("translatedLanguage[]", &self.dex_lang);
            }
            pairs.append_pair("order[publishAt]", "desc");
            pairs.append_pair("includeFutureUpdates", "0");
            pairs.append_pair("includeFuturePublishAt", "0");
            pairs.append_pair("includeEmptyPages", "0");
            if let Some(user) = uploader {
                pairs.append_pair("uploader", user);
            }
            for orig in prefs.expanded_original_languages() {
                pairs.append_pair("originalLanguage[]", &orig);
            }
            for rating in prefs.content_ratings() {
                pairs.append_pair("contentRating[]", rating);
            }
            for group in DEFAULT_BLOCKED_GROUPS {
                pairs.append_pair("excludedGroups[]", group);
            }
            for group in prefs.blocked_group_uuids() {
                if !DEFAULT_BLOCKED_GROUPS.contains(&group.as_str()) {
                    pairs.append_pair("excludedGroups[]", &group);
                }
            }
            for blocked in prefs.blocked_uploader_uuids() {
                pairs.append_pair("excludedUploaders[]", &blocked);
            }
        }
        Ok(url)
    }

    async fn chapters_to_mangas_page(
        &self,
        url: &str,
        prefs: &Prefs,
    ) -> Result<MangasPage, SourceError> {
        let chapters: PagedDto<ChapterDto> = self.get_json(url).await?;
        let has_next_page = chapters.has_next_page();
        let mut manga_ids = Vec::new();
        for chapter in &chapters.data {
            if let Some(id) = chapter.manga_id()
                && !manga_ids.iter().any(|existing: &String| existing == id)
            {
                manga_ids.push(id.to_owned());
            }
        }
        let mangas = self.get_manga_by_ids(&manga_ids, prefs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_by_ids(
        &self,
        manga_ids: &[String],
        prefs: &Prefs,
    ) -> Result<Vec<SManga>, SourceError> {
        if manga_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut url = parse_url(&format!("{API_URL}/manga"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("includes[]", COVER_ART);
            pairs.append_pair("limit", &manga_ids.len().to_string());
            for rating in prefs.content_ratings() {
                pairs.append_pair("contentRating[]", rating);
            }
            for id in manga_ids {
                pairs.append_pair("ids[]", id);
            }
        }
        let page: PagedDto<MangaDto> = self.get_json(url.as_str()).await?;
        let mut by_id: HashMap<String, MangaDto> = page
            .data
            .into_iter()
            .map(|manga| (manga.id.clone(), manga))
            .collect();
        let ordered: Vec<MangaDto> = manga_ids.iter().filter_map(|id| by_id.remove(id)).collect();
        self.to_smanga_list(&ordered, prefs).await
    }

    async fn to_smanga_list(
        &self,
        manga_list: &[MangaDto],
        prefs: &Prefs,
    ) -> Result<Vec<SManga>, SourceError> {
        let covers = self.fetch_first_volume_covers(manga_list, prefs).await;
        Ok(manga_list
            .iter()
            .map(|dto| self.to_smanga(dto, covers.get(&dto.id).map(String::as_str), prefs))
            .collect())
    }

    fn to_smanga(&self, dto: &MangaDto, first_volume_cover: Option<&str>, prefs: &Prefs) -> SManga {
        let cover = first_volume_cover.or_else(|| dto.cover_file_name());
        SManga {
            url: format!("/manga/{}", dto.id),
            title: Some(unescape_entities(
                &self.resolve_title(&dto.attributes, prefs),
            )),
            thumbnail_url: cover.map(|file| {
                format!(
                    "https://uploads.mangadex.org/covers/{}/{file}{}",
                    dto.id, prefs.cover_quality
                )
            }),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn resolve_title(&self, attr: &MangaAttributesDto, prefs: &Prefs) -> String {
        if prefs.preferred_title == TITLE_PREF_VAL_ROMANIZED
            && let Some(romanized_code) = romanized_lang_code(&attr.original_language)
            && let Some(title) = attr
                .title
                .get(romanized_code)
                .or_else(|| find_title_by_lang(&attr.alt_titles, romanized_code))
        {
            return title.to_owned();
        }
        if let Some(title) = attr.title.get(&self.dex_lang) {
            return title.to_owned();
        }
        let main_title = attr.title.first_value();
        let lang_title = find_title_by_lang(&attr.alt_titles, &self.dex_lang);
        let en_title = find_title_by_lang(&attr.alt_titles, "en");
        let chosen = if prefs.preferred_title == TITLE_PREF_VAL_EXTENSION {
            lang_title.or(main_title).or(en_title)
        } else {
            main_title.or(lang_title).or(en_title)
        };
        chosen.unwrap_or_default().to_owned()
    }

    async fn fetch_first_volume_covers(
        &self,
        manga_list: &[MangaDto],
        prefs: &Prefs,
    ) -> HashMap<String, String> {
        if !prefs.try_using_first_volume_cover || manga_list.is_empty() {
            return HashMap::new();
        }
        let mut original_languages = HashMap::new();
        let mut locales = Vec::new();
        for manga in manga_list {
            original_languages.insert(
                manga.id.as_str(),
                manga.attributes.original_language.as_str(),
            );
            if !locales.contains(&manga.attributes.original_language.as_str()) {
                locales.push(manga.attributes.original_language.as_str());
            }
        }
        let Ok(mut url) = parse_url(&format!("{API_URL}/cover")) else {
            return HashMap::new();
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("order[volume]", "asc");
            for manga in manga_list {
                pairs.append_pair("manga[]", &manga.id);
            }
            for locale in &locales {
                pairs.append_pair("locales[]", locale);
            }
            let limit = (manga_list.len() * locales.len()).min(MANGA_IDS_LIMIT);
            pairs.append_pair("limit", &limit.to_string());
        }
        let Ok(response) = self.net.send(api_request(url.as_str())).await else {
            return HashMap::new();
        };
        if !(200..300).contains(&response.code) {
            return HashMap::new();
        }
        let Ok(page) = parse_json::<PagedDto<CoverDto>>(&response) else {
            return HashMap::new();
        };
        let mut out = HashMap::new();
        for cover in page.data {
            if let Some(manga_id) = cover.manga_id()
                && cover.attributes.locale.as_deref() == original_languages.get(manga_id).copied()
            {
                out.entry(manga_id.to_owned())
                    .or_insert(cover.attributes.file_name);
            }
        }
        out
    }

    fn require_uuid(&self, input: &str, error_key: &str) -> Result<String, SourceError> {
        self.uuid_regex
            .find(input)
            .map(|matched| matched.as_str().to_owned())
            .ok_or_else(|| SourceError::Other(self.intl.get(error_key)))
    }

    async fn get_author_id(&self, name: &str) -> Result<String, SourceError> {
        let key = name.to_lowercase();
        if let Ok(cache) = self.author_ids.lock()
            && let Some(cached) = cache.get(&key)
        {
            return Ok(cached.clone());
        }
        let mut url = parse_url(&format!("{API_URL}/author"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("name", name);
            pairs.append_pair("limit", "10");
        }
        let page: PagedDto<AuthorDto> = self.get_json(url.as_str()).await?;
        let author = page
            .data
            .iter()
            .find(|item| {
                item.attributes
                    .name
                    .as_deref()
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
            })
            .or_else(|| page.data.first())
            .ok_or_else(|| SourceError::Other(self.intl.format_str("author_not_found", name)))?;
        let id = author.id.clone();
        if let Ok(mut cache) = self.author_ids.lock() {
            cache.insert(key, id.clone());
        }
        Ok(id)
    }

    async fn get_manga_by_id_page(
        &self,
        manga_id: &str,
        prefs: &Prefs,
    ) -> Result<MangasPage, SourceError> {
        let uuid = self.require_uuid(manga_id, "invalid_manga_id")?;
        let mut url = parse_url(&format!("{API_URL}/manga"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("ids[]", &uuid);
            pairs.append_pair("includes[]", COVER_ART);
            for rating in ALL_CONTENT_RATINGS {
                pairs.append_pair("contentRating[]", rating);
            }
        }
        let page: PagedDto<MangaDto> = self.get_json(url.as_str()).await?;
        let has_next_page = page.has_next_page();
        let mangas = self.to_smanga_list(&page.data, prefs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_id_from_chapter_id(&self, id: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(api_request(&format!("{API_URL}/chapter/{id}")))
            .await?;
        if !(200..300).contains(&response.code) {
            return Err(SourceError::Other(
                self.intl
                    .format_int("unable_to_process_chapter_request", response.code),
            ));
        }
        let chapter: DataDto<ChapterDto> = parse_json(&response)?;
        chapter
            .data
            .manga_id()
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing manga relationship".to_owned()))
    }

    async fn get_list_page(
        &self,
        list_id: &str,
        page: i32,
        filters: &[FilterChange],
        prefs: &Prefs,
    ) -> Result<MangasPage, SourceError> {
        let list: DataDto<CustomListDto> =
            self.get_json(&format!("{API_URL}/list/{list_id}")).await?;
        let manga_ids: Vec<String> = list
            .data
            .relationships
            .into_iter()
            .filter(|rel| rel.rel_type == MANGA)
            .map(|rel| rel.id)
            .collect();
        if manga_ids.is_empty() {
            return Err(SourceError::Other(self.intl.get("no_series_in_list")));
        }
        let offset = usize::try_from((page - 1).max(0) * MANGA_LIMIT).unwrap_or(0);
        let limit = usize::try_from(MANGA_LIMIT).unwrap_or(20);
        let mut url = parse_url(&format!("{API_URL}/manga"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("limit", &MANGA_LIMIT.to_string());
            pairs.append_pair("includes[]", COVER_ART);
            for id in manga_ids.iter().skip(offset).take(limit) {
                pairs.append_pair("ids[]", id);
            }
        }
        if let Some(author_name) = author_filter_text(filters) {
            let author_id = self.get_author_id(&author_name).await?;
            url.query_pairs_mut()
                .append_pair("authorOrArtist", &author_id);
        }
        apply_filters(
            &mut url,
            filters,
            &self.dex_lang,
            &self.intl,
            &prefs.original_languages,
            &prefs.content_ratings(),
            (self.now)(),
        );
        let result: PagedDto<MangaDto> = self.get_json(url.as_str()).await?;
        let mangas = self.to_smanga_list(&result.data, prefs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page: offset + limit < manga_ids.len(),
        })
    }

    async fn fetch_details(&self, manga: &SManga, prefs: &Prefs) -> Result<SManga, SourceError> {
        let manga_id = self.require_uuid(&manga.url, "migrate_warning")?;
        let mut agg_url = parse_url(&format!("{API_URL}/manga/{manga_id}/aggregate"))?;
        if self.dex_lang != ALL_LANGUAGES {
            agg_url
                .query_pairs_mut()
                .append_pair("translatedLanguage[]", &self.dex_lang);
        }
        let aggregate: AggregateDto = self.get_json(agg_url.as_str()).await?;

        let mut detail_url = parse_url(&format!("{API_URL}/manga/{manga_id}"))?;
        {
            let mut pairs = detail_url.query_pairs_mut();
            pairs.append_pair("includes[]", COVER_ART);
            pairs.append_pair("includes[]", AUTHOR);
            pairs.append_pair("includes[]", ARTIST);
        }
        let manga_dto = self
            .get_json::<DataDto<MangaDto>>(detail_url.as_str())
            .await?
            .data;
        let first_covers = self
            .fetch_first_volume_covers(std::slice::from_ref(&manga_dto), prefs)
            .await;
        let mut details = self.to_detailed_smanga(
            &manga_dto,
            &aggregate.volumes,
            first_covers.get(&manga_dto.id).map(String::as_str),
            prefs,
        );
        if let Ok(response) = self
            .get_json::<dto::StatisticsResponse>(&format!("{API_URL}/statistics/manga/{manga_id}"))
            .await
            && let Some(stats) = response.statistics.get(&manga_id)
        {
            details.stats.followers = Some(stats.follows);
            let votes = stats
                .rating
                .distribution
                .values()
                .copied()
                .fold(0_i32, i32::saturating_add);
            if votes > 0 {
                details.rating = ext_common::metadata::rating_from_scale(
                    stats.rating.bayesian,
                    10.0,
                    Some(votes),
                );
            }
        }
        Ok(details)
    }
    fn to_detailed_smanga(
        &self,
        dto: &MangaDto,
        volumes: &HashMap<String, AggregateVolumeDto>,
        first_volume_cover: Option<&str>,
        prefs: &Prefs,
    ) -> SManga {
        let attr = &dto.attributes;
        let mut non_genres = Vec::new();
        if let Some(demo) = &attr.publication_demographic {
            non_genres.push(self.intl.get(&format!("publication_demographic_{demo}")));
        }
        if attr.content_rating != "safe" {
            let rating_name = self
                .intl
                .get(&format!("content_rating_{}", attr.content_rating));
            non_genres.push(self.intl.format_str("content_rating_genre", &rating_name));
        }
        non_genres.push(language_display_name(
            &attr.original_language,
            &self.dex_lang,
        ));

        let mut grouped: HashMap<&str, Vec<String>> = HashMap::new();
        for tag in &attr.tags {
            if let Some(name) = self.tag_names.get(tag.id.as_str()) {
                grouped
                    .entry(tag.attributes.group.as_str())
                    .or_default()
                    .push(name.clone());
            }
        }
        for values in grouped.values_mut() {
            values.sort_by_key(|a| a.to_lowercase());
        }
        let mut genres = Vec::new();
        for group in ["content", "format", "genre", "theme"] {
            if let Some(list) = grouped.remove(group) {
                genres.extend(list);
            }
        }
        genres.extend(non_genres);
        genres.retain(|v| !v.is_empty());

        let alt_titles: Vec<String> = attr
            .title
            .values()
            .chain(attr.alt_titles.iter().flat_map(LocalizedString::values))
            .map(unescape_entities)
            .collect();
        let raw_desc = attr
            .description
            .get(&self.dex_lang)
            .or_else(|| attr.description.get("en"))
            .map(|text| escape_html_tags(&unescape_entities(text)));
        let final_chapter =
            format_number(attr.last_volume.as_deref(), attr.last_chapter.as_deref());
        let description = build_description(
            raw_desc.as_deref(),
            &alt_titles,
            &self.intl.get("alternative_titles"),
            &self.intl.get("final_chapter"),
            &final_chapter,
        );

        let mut base = self.to_smanga(dto, first_volume_cover, prefs);
        base.description = description;
        base.author = relationship_names(&dto.relationships, AUTHOR);
        base.artist = relationship_names(&dto.relationships, ARTIST);
        base.status = publication_status(attr, volumes);
        base.genre = Some(genres.join(", "));
        base.genres = genres;
        base.alt_titles = alt_titles;
        self.apply_metadata(&mut base, attr, final_chapter);
        base.initialized = true;
        base
    }

    fn apply_metadata(&self, manga: &mut SManga, attr: &MangaAttributesDto, final_chapter: String) {
        use ext_common::api::{ContentRating, ExtraInfo, ReadingMode};
        manga.original_language = Some(language_tag(&attr.original_language));
        if self.dex_lang == ALL_LANGUAGES {
            let tags: Vec<_> = attr
                .available_translated_languages
                .iter()
                .flatten()
                .map(|s| language_tag(s))
                .collect();
            manga.language =
                ext_common::metadata::to_manga_language(tags.iter().map(String::as_str));
        }
        manga.content_rating = match attr.content_rating.as_str() {
            "safe" => Some(ContentRating::Everyone),
            "suggestive" => Some(ContentRating::Teen),
            "erotica" => Some(ContentRating::Mature),
            "pornographic" => Some(ContentRating::Adults),
            _ => None,
        };
        if attr
            .tags
            .iter()
            .any(|t| t.id == "3e2b8dae-350e-4ab8-a8ce-016e844b9f0d")
        {
            manga.reading_mode = Some(ReadingMode::LongStrip);
        }
        manga.extra_info = [
            ("sort_year", attr.year.map(|v| v.to_string())),
            ("final_chapter", Some(final_chapter)),
        ]
        .into_iter()
        .filter_map(|(key, value)| {
            Some(ExtraInfo {
                label: self.intl.get(key),
                value: value.filter(|s| !s.is_empty())?,
            })
        })
        .collect();
        if let Some(links) = &attr.links {
            self.apply_links(manga, links);
        }
    }
    fn apply_links(&self, manga: &mut SManga, links: &LocalizedString) {
        use ext_common::api::{ExternalLink, MangaTracker};
        manga.external_links = [
            ("raw", self.intl.get("official_raw")),
            ("engtl", self.intl.get("official_english")),
            ("bw", "BookWalker".into()),
            ("amz", "Amazon".into()),
            ("cdj", "CDJapan".into()),
            ("ebj", "eBookJapan".into()),
        ]
        .into_iter()
        .filter_map(|(key, label)| {
            let value = links.get(key).filter(|v| !v.is_empty())?;
            let url = if key == "bw" {
                format!("https://bookwalker.jp/{value}")
            } else {
                value.to_owned()
            };
            Some(ExternalLink {
                label,
                url,
                language: None,
            })
        })
        .collect();
        manga.trackers = [
            ("al", MangaTracker::AniList),
            ("mal", MangaTracker::MyAnimeList),
            ("kt", MangaTracker::Kitsu),
            ("mu", MangaTracker::MangaUpdates),
            ("ap", MangaTracker::AnimePlanet),
            ("nu", MangaTracker::NovelUpdates),
        ]
        .into_iter()
        .filter_map(|(key, tracker)| {
            let value = links.get(key).filter(|v| !v.is_empty())?;
            let id = match key {
                "kt" if value.parse::<i32>().is_err() => return None,
                "mu" => i64::from_str_radix(value, 36).ok()?.to_string(),
                _ => value.to_owned(),
            };
            Some((tracker, id))
        })
        .collect();
    }

    async fn fetch_chapters(
        &self,
        manga: &SManga,
        prefs: &Prefs,
    ) -> Result<Vec<SChapter>, SourceError> {
        let manga_id = self.require_uuid(&manga.url, "migrate_warning")?;
        let first_url = self.chapter_feed_url(&manga_id, 0, prefs)?;
        let first_page: PagedDto<ChapterDto> = self.get_json(first_url.as_str()).await?;
        let limit = first_page.limit.max(1);
        let total = first_page.total;
        let mut all_chapters = first_page.data;
        let mut offset = limit;
        while offset < total {
            let url = self.chapter_feed_url(&manga_id, offset, prefs)?;
            let next_page: PagedDto<ChapterDto> = self.get_json(url.as_str()).await?;
            all_chapters.extend(next_page.data);
            offset += limit;
        }
        Ok(all_chapters
            .into_iter()
            .filter(|chapter| !chapter.attributes.is_invalid())
            .map(|chapter| self.to_schapter(&chapter))
            .collect())
    }

    fn chapter_feed_url(
        &self,
        manga_id: &str,
        offset: i32,
        prefs: &Prefs,
    ) -> Result<Url, SourceError> {
        let mut url = parse_url(&format!("{API_URL}/manga/{manga_id}/feed"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("includes[]", SCANLATION_GROUP);
            pairs.append_pair("includes[]", USER);
            pairs.append_pair("limit", "500");
            pairs.append_pair("offset", &offset.to_string());
            pairs.append_pair("order[volume]", "desc");
            pairs.append_pair("order[chapter]", "desc");
            pairs.append_pair("includeFuturePublishAt", "0");
            if self.dex_lang != ALL_LANGUAGES {
                pairs.append_pair("translatedLanguage[]", &self.dex_lang);
            }
            for rating in ALL_CONTENT_RATINGS {
                pairs.append_pair("contentRating[]", rating);
            }
            for group in prefs.blocked_group_uuids() {
                pairs.append_pair("excludedGroups[]", &group);
            }
            for uploader in prefs.blocked_uploader_uuids() {
                pairs.append_pair("excludedUploaders[]", &uploader);
            }
            pairs.append_pair(
                "includeUnavailable",
                if prefs.include_unavailable { "1" } else { "0" },
            );
        }
        Ok(url)
    }

    fn to_schapter(&self, dto: &ChapterDto) -> SChapter {
        let attr = &dto.attributes;
        let groups = dto
            .relationships
            .iter()
            .filter(|rel| rel.rel_type == SCANLATION_GROUP && rel.id != NO_GROUP_UUID)
            .filter_map(|rel| rel.attributes.as_ref()?.name.as_deref())
            .collect::<Vec<_>>();
        let uploaders = dto
            .relationships
            .iter()
            .filter(|rel| rel.rel_type == USER)
            .filter_map(|rel| rel.attributes.as_ref()?.username.as_deref())
            .collect::<Vec<_>>();
        let credits = if !groups.is_empty() {
            groups.join(" & ")
        } else if !uploaders.is_empty() {
            self.intl.format_str("uploaded_by", &uploaders.join(" & "))
        } else {
            self.intl.get("no_group")
        };
        let scanlators = if !groups.is_empty() {
            groups.into_iter().map(str::to_owned).collect()
        } else if !uploaders.is_empty() {
            uploaders
                .into_iter()
                .map(|u| self.intl.format_str("uploaded_by", u))
                .collect()
        } else {
            vec![self.intl.get("no_group")]
        };
        let unavailable_prefix = if attr.is_unavailable {
            format!("{} - ", self.intl.get("chapter_unavailable_prefix"))
        } else {
            String::new()
        };
        let language_prefix = if self.dex_lang == ALL_LANGUAGES {
            format!("[{}] ", attr.translated_language)
        } else {
            String::new()
        };

        let number = format_number(attr.volume.as_deref(), attr.chapter.as_deref());
        let title = attr.title.as_deref().unwrap_or_default();
        let parts: Vec<&str> = [number.as_str(), title]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let name = if parts.is_empty() {
            "Oneshot".to_owned()
        } else {
            unescape_entities(&parts.join(" - "))
        };
        let date_upload =
            DateTime::parse_from_rfc3339(&attr.publish_at).map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        if attr.is_unavailable {
            memo.insert(MEMO_UNAVAILABLE.to_owned(), Value::Bool(true));
        }

        SChapter {
            url: format!("/chapter/{}", dto.id),
            name,
            chapter_number: -1.0,
            scanlators,
            volume: attr
                .volume
                .as_deref()
                .and_then(|s| s.parse::<i32>().ok())
                .map(|v| v.to_string()),
            number: attr
                .chapter
                .as_deref()
                .and_then(|s| s.parse().ok())
                .map(ext_common::metadata::chapter_number_string),
            language: (self.dex_lang == ALL_LANGUAGES)
                .then(|| language_tag(&attr.translated_language)),
            note: attr
                .is_unavailable
                .then(|| self.intl.get("chapter_unavailable")),
            content_access: if attr.is_unavailable {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            scanlator: Some(format!("{language_prefix}{unavailable_prefix}{credits}")),
            date_upload,
            memo,
            ..Default::default()
        }
    }

    async fn resolve_at_home_host(&self, at_home_url: &str) -> Result<String, SourceError> {
        let now = (self.now)();
        if let Ok(cache) = self.at_home_hosts.lock()
            && let Some(entry) = cache.get(at_home_url)
            && now - entry.fetched_at < AT_HOME_TOKEN_LIFESPAN_MS
        {
            return Ok(entry.url.clone());
        }
        let at_home: AtHomeDto = self.get_json(at_home_url).await?;
        if let Ok(mut cache) = self.at_home_hosts.lock() {
            cache.insert(
                at_home_url.to_owned(),
                AtHomeHost {
                    url: at_home.base_url.clone(),
                    fetched_at: now,
                },
            );
        }
        Ok(at_home.base_url)
    }

    async fn resolve_page_image_url(&self, page: &Page) -> Result<String, SourceError> {
        let path = page.image_url.as_deref().unwrap_or_default();
        let mut parts = page.url.splitn(3, ',');
        let (Some(host), Some(at_home_url), Some(fetched_at_str)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Ok(format!("{}{path}", page.url));
        };
        let fetched_at = fetched_at_str.parse::<i64>().unwrap_or(0);
        let valid_host = if (self.now)() - fetched_at < AT_HOME_TOKEN_LIFESPAN_MS {
            host.to_owned()
        } else {
            self.resolve_at_home_host(at_home_url).await?
        };
        Ok(format!("{valid_host}{path}"))
    }
}

#[async_trait]
impl Source for MangaDex {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs_snapshot()?;
        let mut url = manga_list_url(page)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("order[followedCount]", "desc");
            pairs.append_pair("hasAvailableChapters", "true");
            if self.dex_lang != ALL_LANGUAGES {
                pairs.append_pair("availableTranslatedLanguage[]", &self.dex_lang);
            }
            for rating in prefs.content_ratings() {
                pairs.append_pair("contentRating[]", rating);
            }
            for orig in prefs.expanded_original_languages() {
                pairs.append_pair("originalLanguage[]", &orig);
            }
            if let Some(now) = DateTime::from_timestamp_millis((self.now)()) {
                let since = now.date_naive() - Duration::days(30);
                pairs.append_pair("createdAtSince", &format!("{since}T00:00:00"));
            }
        }
        let result: PagedDto<MangaDto> = self.get_json(url.as_str()).await?;
        let has_next_page = result.has_next_page();
        let mangas = self.to_smanga_list(&result.data, &prefs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs_snapshot()?;
        let url = self.latest_updates_url(page, None, &prefs)?;
        self.chapters_to_mangas_page(url.as_str(), &prefs).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let prefs = self.prefs_snapshot()?;
        if let Some(id) = query.strip_prefix(PREFIX_ID_SEARCH) {
            return self.get_manga_by_id_page(id, &prefs).await;
        }
        if let Some(ch_id) = query.strip_prefix(PREFIX_CH_SEARCH) {
            let manga_id = self.get_manga_id_from_chapter_id(ch_id).await?;
            return self.get_manga_by_id_page(&manga_id, &prefs).await;
        }
        if let Some(user_id) = query.strip_prefix(PREFIX_USER_SEARCH) {
            let url = self.latest_updates_url(page, Some(user_id), &prefs)?;
            return self.chapters_to_mangas_page(url.as_str(), &prefs).await;
        }
        if let Some(list_id) = query.strip_prefix(PREFIX_LIST_SEARCH) {
            return self.get_list_page(list_id, page, filters, &prefs).await;
        }

        let mut url = manga_list_url(page)?;
        if let Some(group) = query.strip_prefix(PREFIX_GRP_SEARCH) {
            let uuid = self.require_uuid(group, "invalid_group_id")?;
            url.query_pairs_mut().append_pair("group", &uuid);
        } else if let Some(author) = query.strip_prefix(PREFIX_AUTHOR_SEARCH) {
            let uuid = self.require_uuid(author, "invalid_author_id")?;
            url.query_pairs_mut().append_pair("authorOrArtist", &uuid);
        } else {
            let normalized: String = query
                .chars()
                .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
                .collect();
            if !normalized.trim().is_empty() {
                url.query_pairs_mut().append_pair("title", &normalized);
            }
        }
        if !query.starts_with(PREFIX_AUTHOR_SEARCH)
            && let Some(author_name) = author_filter_text(filters)
        {
            let author_id = self.get_author_id(&author_name).await?;
            url.query_pairs_mut()
                .append_pair("authorOrArtist", &author_id);
        }
        apply_filters(
            &mut url,
            filters,
            &self.dex_lang,
            &self.intl,
            &prefs.original_languages,
            &prefs.content_ratings(),
            (self.now)(),
        );
        let result: PagedDto<MangaDto> = self.get_json(url.as_str()).await?;
        let has_next_page = result.has_next_page();
        let mangas = self.to_smanga_list(&result.data, &prefs).await?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let prefs = self.prefs_snapshot()?;
        Ok(create_filter_list(
            &self.intl,
            &prefs.original_languages,
            &prefs.content_ratings(),
        ))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let prefs = self.prefs_snapshot()?;
        let updated_manga = if details {
            self.fetch_details(&manga, &prefs).await?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.fetch_chapters(&updated_manga, &prefs).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url =
            manga.map(|item| format!("{BASE_URL}{}", item.url.replace("/manga/", "/title/")));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.memo.get(MEMO_UNAVAILABLE).and_then(Value::as_bool) == Some(true) {
            return Err(SourceError::Other(self.intl.get("chapter_unavailable")));
        }
        let prefs = self.prefs_snapshot()?;
        let uuid = self.require_uuid(&chapter.url, "migrate_warning")?;
        let suffix = if prefs.force_standard_https {
            "?forcePort443=true"
        } else {
            ""
        };
        let at_home_url = format!("{API_URL}/at-home/server/{uuid}{suffix}");
        let at_home: AtHomeDto = self.get_json(&at_home_url).await?;
        let now = (self.now)();
        if let Ok(mut cache) = self.at_home_hosts.lock() {
            cache.insert(
                at_home_url.clone(),
                AtHomeHost {
                    url: at_home.base_url.clone(),
                    fetched_at: now,
                },
            );
        }
        let hash = &at_home.chapter.hash;
        let (mode, files) = if prefs.use_data_saver {
            ("data-saver", &at_home.chapter.data_saver)
        } else {
            ("data", &at_home.chapter.data)
        };
        let page_url = format!("{},{at_home_url},{now}", at_home.base_url);
        Ok(files
            .iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: page_url.clone(),
                image_url: Some(format!("/{mode}/{hash}/{file}")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        self.resolve_page_image_url(page).await
    }

    async fn fetch_image(
        &self,
        page: &Page,
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.resolve_page_image_url(page).await?;
        let response = self.net.send(api_request(&url)).await?.success()?;
        Ok(Fetched {
            content_type: content_type(&response),
            body: response.body,
        })
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(api_request(url)).await?.success()?;
        Ok(Fetched {
            content_type: content_type(&response),
            body: response.body,
        })
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self.prefs_snapshot()?;
        Ok(prefs.to_preferences(&self.dex_lang, &self.intl))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut guard = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            guard.apply(position, value)?;
        }
        self.preferences().await
    }
}

fn api_request(url: &str) -> Request {
    Request::get(url)
        .header("User-Agent", "Tachiyomi")
        .header("Extra", "Android/14 Tachiyomi/1.0 MangaDex/1.4.7 Keiyoushi")
}

fn language_tag(code: &str) -> String {
    match code {
        "zh-hk" => "zh-Hant".into(),
        "es-la" => "es-419".into(),
        "ja-ro" | "ko-ro" | "zh-ro" => format!("{}-Latn", code.split('-').next().unwrap_or(code)),
        _ => code.split_once('-').map_or_else(
            || code.to_lowercase(),
            |(lang, region)| format!("{}-{}", lang.to_lowercase(), region.to_uppercase()),
        ),
    }
}

fn manga_list_url(page: i32) -> Result<Url, SourceError> {
    let mut url = parse_url(&format!("{API_URL}/manga"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("limit", &MANGA_LIMIT.to_string());
        pairs.append_pair("offset", &(MANGA_LIMIT * (page - 1)).to_string());
        pairs.append_pair("includes[]", COVER_ART);
    }
    Ok(url)
}

fn map_dex_lang(lang: &str) -> &str {
    match lang {
        "zh-Hans" => "zh",
        "zh-Hant" => "zh-hk",
        "fil" => "tl",
        "pt-BR" => "pt-br",
        "es-419" => "es-la",
        other => other,
    }
}

fn romanized_lang_code(original_lang: &str) -> Option<&'static str> {
    match original_lang {
        "ja" => Some("ja-ro"),
        "ko" => Some("ko-ro"),
        "zh" | "zh-hk" => Some("zh-ro"),
        _ => None,
    }
}

fn find_title_by_lang<'a>(alt_titles: &'a [LocalizedString], lang: &str) -> Option<&'a str> {
    alt_titles.iter().find_map(|entry| entry.get(lang))
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, SourceError> {
    serde_json::from_slice(&response.body).map_err(|error| SourceError::Other(error.to_string()))
}

fn content_type(response: &Response) -> String {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        .map_or_else(|| "image/jpeg".to_owned(), |(_, value)| value.clone())
}

fn relationship_names(relationships: &[RelationshipDto], rel_type: &str) -> Option<String> {
    let mut names = Vec::new();
    for rel in relationships {
        if rel.rel_type == rel_type
            && let Some(name) = rel
                .attributes
                .as_ref()
                .and_then(|attr| attr.name.as_deref())
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

fn publication_status(
    attr: &MangaAttributesDto,
    volumes: &HashMap<String, AggregateVolumeDto>,
) -> i32 {
    let has_last_chapter = attr.last_chapter.as_deref().is_some_and(|last| {
        volumes
            .values()
            .any(|vol| vol.chapters.values().any(|ch| ch.chapter == last))
    });
    let is_ended = attr.status == "completed" || attr.status == "cancelled";
    let is_oneshot = attr.tags.iter().any(|tag| tag.id == ONESHOT_TAG_ID)
        && !attr.tags.iter().any(|tag| tag.id == ANTHOLOGY_TAG_ID);
    let has_oneshot_chapter = volumes
        .get("none")
        .and_then(|vol| vol.chapters.get("none"))
        .is_some();

    if (has_last_chapter && is_ended) || (is_oneshot && has_oneshot_chapter) {
        2
    } else {
        match attr.status.as_str() {
            "ongoing" => 1,
            "cancelled" => 5,
            "completed" => 4,
            "hiatus" => 6,
            _ => 0,
        }
    }
}

fn format_number(volume: Option<&str>, chapter: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(vol) = volume
        && !vol.is_empty()
    {
        parts.push(format!("Vol.{vol}"));
    }
    if let Some(ch) = chapter
        && !ch.is_empty()
    {
        parts.push(format!("Ch.{ch}"));
    }
    parts.join(" ")
}

fn build_description(
    markdown: Option<&str>,
    alt_titles: &[String],
    alt_titles_label: &str,
    final_chapter_label: &str,
    final_chapter: &str,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(text) = markdown {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            sections.push(trimmed.to_owned());
        }
    }
    let mut unique_alts = Vec::new();
    for title in alt_titles {
        let trimmed = title.trim();
        if !trimmed.is_empty() && !unique_alts.iter().any(|existing| existing == trimmed) {
            unique_alts.push(trimmed.to_owned());
        }
    }
    if !unique_alts.is_empty() {
        let mut block = format!("**{alt_titles_label}:**");
        for title in unique_alts {
            block.push_str("\n- ");
            block.push_str(&title);
        }
        sections.push(block);
    }
    if !final_chapter.trim().is_empty() {
        sections.push(format!(
            "**{final_chapter_label}:** {}",
            final_chapter.trim()
        ));
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn escape_html_tags(input: &str) -> String {
    if !input.contains('<') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len() + 8);
    let mut rest = input;
    while let Some(pos) = rest.find('<') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if after.starts_with("http://") || after.starts_with("https://") {
            out.push('<');
        } else {
            out.push_str("\\<");
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        if let Some(decoded) = decode_entity(&tail[1..end]) {
            out.push(decoded);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code);
    }
    let ch = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "hearts" => '♥',
        "times" => '×',
        "deg" => '°',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        _ => return None,
    };
    Some(ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::api::{ContentAccess, MangaTracker, ReadingMode};
    fn source() -> MangaDex {
        MangaDex::new("all", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }
    #[test]
    fn links_languages_and_reading_mode() {
        let attr: MangaAttributesDto = serde_json::from_value(serde_json::json!({
            "title": {},
            "altTitles": [],
            "description": {},
            "originalLanguage": "zh-hk",
            "availableTranslatedLanguages": [
                "es-la",
                null,
                "en"
            ],
            "year": 2026,
            "status": "ongoing",
            "contentRating": "safe",
            "links": {
                "mu": "1z",
                "kt": "slug",
                "bw": "series/1",
                "mal": "42"
            },
            "tags": [
                {
                    "id": "3e2b8dae-350e-4ab8-a8ce-016e844b9f0d",
                    "attributes": {
                        "group": "format"
                    }
                }
            ]
        }))
        .unwrap();
        let mut manga = SManga::default();
        source().apply_metadata(&mut manga, &attr, String::new());
        assert_eq!(manga.original_language.as_deref(), Some("zh-Hant"));
        assert_eq!(manga.language.as_deref(), Some("mul"));
        assert_eq!(manga.reading_mode, Some(ReadingMode::LongStrip));
        assert_eq!(
            manga
                .trackers
                .get(&MangaTracker::MangaUpdates)
                .map(String::as_str),
            Some("71")
        );
        assert!(!manga.trackers.contains_key(&MangaTracker::Kitsu));
        assert_eq!(
            manga.external_links.first().unwrap().url,
            "https://bookwalker.jp/series/1"
        );
        assert_eq!(manga.extra_info.len(), 1);
    }
    #[test]
    fn unavailable_chapter_keeps_language_number_and_credits() {
        let dto: ChapterDto = serde_json::from_value(serde_json::json!({
            "id": "example",
            "attributes": {
                "volume": "2",
                "chapter": "4.50",
                "translatedLanguage": "es-la",
                "isUnavailable": true,
                "pages": 0,
                "publishAt": "",
                "updatedAt": "",
                "readableAt": ""
            },
            "relationships": [
                {
                    "id": "group",
                    "type": "scanlation_group",
                    "attributes": {
                        "name": "Team"
                    }
                }
            ]
        }))
        .unwrap();
        let chapter = source().to_schapter(&dto);
        assert_eq!(chapter.language.as_deref(), Some("es-419"));
        assert_eq!(chapter.scanlators, ["Team"]);
        assert_eq!(chapter.number.as_deref(), Some("4.5"));
        assert_eq!(chapter.volume.as_deref(), Some("2"));
        assert!(matches!(chapter.content_access, ContentAccess::Locked));
        assert!(chapter.note.is_some());
    }
}
