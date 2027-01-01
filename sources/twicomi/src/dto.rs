use chrono::NaiveDateTime;
use ext_common::api::{SManga, UpdateStrategy};
use serde::Deserialize;

const STATUS_COMPLETED: i32 = 2;

#[derive(Deserialize)]
pub(crate) struct TwicomiResponse<T> {
    pub response: T,
}

#[derive(Deserialize)]
pub(crate) struct MangaListWithCount {
    #[serde(rename = "total_count")]
    pub total_count: i32,
    #[serde(rename = "manga_list")]
    pub manga_list: Vec<MangaListItem>,
}

#[derive(Deserialize)]
pub(crate) struct MangaListItem {
    author: AuthorDto,
    pub tweet: TweetDto,
}

#[derive(Deserialize)]
pub(crate) struct AuthorListWithCount {
    #[serde(rename = "total_count")]
    pub total_count: i32,
    #[serde(rename = "author_list")]
    pub author_list: Vec<AuthorWrapperDto>,
}

#[derive(Deserialize)]
pub(crate) struct AuthorWrapperDto {
    pub author: AuthorDto,
}

#[derive(Deserialize)]
pub(crate) struct AuthorDto {
    #[serde(rename = "screen_name")]
    screen_name: String,
    name: String,
    description: Option<String>,
    #[serde(rename = "profile_image")]
    profile_image: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TweetDto {
    #[serde(rename = "tweet_id")]
    tweet_id: String,
    #[serde(rename = "tweet_text")]
    pub tweet_text: String,
    #[serde(rename = "attach_image_urls")]
    attach_image_urls: Vec<String>,
    tags: Vec<String>,
    #[serde(rename = "hash_tags")]
    hash_tags: Vec<String>,
    #[serde(rename = "tweet_create_time")]
    tweet_create_time: String,
}

impl MangaListItem {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        let timestamp = parse_date(&self.tweet.tweet_create_time);
        let extra = format!("{timestamp},{}", self.tweet.attach_image_urls.join(", "));
        let genre = self
            .tweet
            .hash_tags
            .iter()
            .chain(&self.tweet.tags)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            url: format!(
                "/manga/{}/{}#{extra}",
                self.author.screen_name, self.tweet.tweet_id
            ),
            title: Some(
                self.tweet
                    .tweet_text
                    .split('\n')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            thumbnail_url: self.tweet.attach_image_urls.first().cloned(),
            author: Some(format!(
                "{} (@{})",
                self.author.name, self.author.screen_name
            )),
            description: Some(self.tweet.tweet_text.clone()),
            genre: Some(genre),
            status: STATUS_COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        }
    }
}

impl AuthorDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/author/{}", self.screen_name),
            title: Some(self.name.clone()),
            thumbnail_url: self.profile_image.clone(),
            author: Some(self.screen_name.clone()),
            description: self.description.clone(),
            initialized: true,
            ..SManga::default()
        }
    }
}

#[must_use]
pub(crate) fn parse_date(value: &str) -> i64 {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map_or(0, |date| {
        date.and_utc().timestamp_millis() - 9 * 60 * 60 * 1000
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokyo_timestamps() {
        assert_eq!(parse_date("2026-07-16 19:39:47"), 1_784_198_387_000);
    }

    #[test]
    fn unparsed_timestamps_are_zero() {
        assert_eq!(parse_date("2026-07-16"), 0);
    }
}
