use ext_common::api::SourceError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub(crate) const SEARCH_QUERY: &str = "
query searchTachiyomiManga(
  $query: String,
  $type: MangaTachiyomiSearchTypeFilter,
  $status: MangaTachiyomiSearchStatusFilter,
  $rating: MangaTachiyomiSearchRatingFilter,
  $format: MangaTachiyomiSearchFormatFilter,
  $translationStatus: MangaTachiyomiSearchTranslationStatusFilter,
  $label: MangaTachiyomiSearchLabelFilter,
  $orderBy: MangaTachiyomiOrder,
  $offset: Int
) {
  mangaTachiyomiSearch(
    query: $query,
    type: $type,
    status: $status,
    rating: $rating,
    format: $format,
    translationStatus: $translationStatus,
    label: $label,
    orderBy: $orderBy,
    offset: $offset
  ) {
    mangas {
      id
      slug
      originalName {
        lang
        content
      }
      titles {
        lang
        content
      }
      alternativeNames {
        lang
        content
      }
      cover {
        original {
          url
        }
      }
    }
  }
}
";

pub(crate) const FILTERS_QUERY: &str = "
query fetchTachiyomiSearchFilters {
  mangaTachiyomiSearchFilters {
    labels {
      id
      rootId
      slug
      titles {
        lang
        content
      }
    }
  }
}
";

pub(crate) const DETAILS_QUERY: &str = "
query fetchTachiyomiManga($mangaId: ID!) {
  mangaTachiyomiInfo(mangaId: $mangaId) {
    id
    slug
    originalName {
      lang
      content
    }
    titles {
      lang
      content
    }
    alternativeNames {
      lang
      content
    }
    localizations {
      lang
      description
    }
    type
    rating
    status
    formats
    labels {
      id
      rootId
      slug
      titles {
        lang
        content
      }
    }
    translationStatus
    cover {
      original {
        url
      }
    }
    mainStaff {
      roles
      person {
        name
      }
    }
  }
}
";

pub(crate) const CHAPTERS_QUERY: &str = "
query fetchTachiyomiChapters(
  $mangaId: ID!
) {
  mangaTachiyomiChapters(
    mangaId: $mangaId
  ) {
    message
    chapters {
      id
      slug
      branchId
      name
      teamIds
      number
      volume
      createdAt
      updatedAt
    }
    teams {
      id
      slug
      name
    }
  }
}
";

pub(crate) const PAGES_QUERY: &str = "
query fetchTachiyomiChapterPages(
  $mangaId: ID!,
  $chapterId: ID!
) {
  mangaTachiyomiChapterPages(
    mangaId: $mangaId,
    chapterId: $chapterId
  ) {
    pages {
      url
    }
  }
}
";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphQlRequest<'a, V: Serialize> {
    operation_name: &'a str,
    query: &'a str,
    variables: V,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchTachiyomiMangaVariables {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "type")]
    pub manga_type: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation_status: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<ExcludeInclude>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_by: Option<OrderByDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i32>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ExcludeInclude {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

impl ExcludeInclude {
    #[must_use]
    pub(crate) fn into_non_empty(self) -> Option<Self> {
        (!self.include.is_empty() || !self.exclude.is_empty()).then_some(self)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct OrderByDto {
    pub direction: &'static str,
    pub field: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FetchTachiyomiMangaVariables<'a> {
    pub manga_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FetchTachiyomiChaptersVariables<'a> {
    pub manga_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FetchTachiyomiChapterPagesVariables<'a> {
    pub manga_id: &'a str,
    pub chapter_id: &'a str,
}

#[derive(Serialize)]
pub(crate) struct EmptyObject {}

#[derive(Deserialize)]
struct GraphQlResponse<T> {
    data: Option<T>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

pub(crate) fn graphql_body<V: Serialize>(
    operation_name: &str,
    query: &str,
    variables: V,
) -> Result<Vec<u8>, SourceError> {
    serde_json::to_vec(&GraphQlRequest {
        operation_name,
        query,
        variables,
    })
    .map_err(|error| SourceError::Other(format!("serialize graphql request: {error}")))
}

pub(crate) fn parse_graphql<T: DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    let envelope: GraphQlResponse<T> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("parse graphql response: {error}")))?;
    if let Some(errors) = envelope.errors
        && !errors.is_empty()
    {
        let message = errors
            .into_iter()
            .map(|error| error.message)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SourceError::Other(message));
    }
    envelope.data.ok_or_else(|| {
        SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
    })
}
