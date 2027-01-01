pub(crate) const RANKING_QUERY: &str = r"query SeriesOverallRankingPage {
  rankingFeedV2(rankingFeedType: OVERALL_V2) {
    seriesList(publishDestinationType: WEB, first: 30) {
      series {
        id
        name
        seriesThumbnailV2ImageUrl
      }
    }
  }
}";

pub(crate) const LATEST_QUERY: &str = r"query TopPageData {
  dailyUpdatedSeriesFeedList(publishDestinationType: WEB, type: UPDATED_SERIES_FEED) {
    rankedSeriesList {
      series {
        id
        name
        seriesThumbnailV2ImageUrl
      }
    }
  }
}";

pub(crate) const SEARCH_QUERY: &str = r"query SearchSeries($q: String!, $offset: Int, $first: Int) {
  searchSeries(q: $q, offset: $offset, first: $first, publishDestinationType: WEB) {
    totalCount
    seriesList {
      id
      name
      seriesThumbnailV2ImageUrl
      pairedSeries {
        id
        name
        seriesThumbnailV2ImageUrl
      }
    }
  }
}";

pub(crate) const DETAILS_QUERY: &str = r"query SeriesPageData($seriesId: ID!, $hasSession: Boolean!) {
  series(id: $seriesId) {
    name
    description
    copyright
    seriesThumbnailV2ImageUrl
    seriesStatusType
    isSuspended
    genreTypes
    authorList {
      author {
        name
      }
    }
  }
  seriesEpisodeList(seriesId: $seriesId, orderDirectionType: DESC) {
    edges {
      node {
        id
        seriesId
        number
        notation
        title
        publishStartDatetime
        offerType
        userSeriesEpisode @include(if: $hasSession) {
          isPurchased
          rentalFinishedAt
        }
      }
    }
  }
  seriesComicsList(seriesId: $seriesId, orderDirectionType: DESC) {
    edges {
      node {
        id
        seriesId
        number
        notation
        publishStartDatetime
        previewPageCount
        userSeriesComics {
          isPurchased
        }
      }
    }
  }
}";

pub(crate) const CONTENT_QUERY: &str = r"query SeriesEpisodePageData($seriesId: ID!, $id: IntID!) {
  content: seriesEpisodeContent(id: $id, seriesId: $seriesId) {
    seriesId
    number
    scrambleAlgorithmType
    pageList {
      width
      imageUrl
    }
  }
}";

pub(crate) const COMICS_QUERY: &str = r"query SeriesComicsViewerContent($seriesId: ID!, $id: IntID!) {
  content: seriesComicsContent(id: $id, seriesId: $seriesId) {
    seriesId
    number
    scrambleAlgorithmType
    pageList {
      width
      imageUrl
    }
  }
}";

pub(crate) const PREVIEW_QUERY: &str = r"query SeriesComicsTrialPreviewContent($seriesId: ID!, $id: IntID!) {
  content: seriesComicsPreviewContent(id: $id, seriesId: $seriesId) {
    seriesId
    number
    scrambleAlgorithmType
    pageList {
      width
      imageUrl
    }
  }
}";

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("BATTLE_ACTION", "バトル・アクション"),
    ("BOY", "少年"),
    ("BUSINESS", "お仕事もの"),
    ("COMEDY", "ギャグ・コメディ"),
    ("EVERYDAY", "日常"),
    ("FANTASY_SF", "ファンタジー・SF"),
    ("FEMALE", "女性"),
    ("GIRL", "少女"),
    ("GOURMET", "グルメ・料理"),
    ("HISTORY", "歴史・時代物"),
    ("HORROR", "ホラー・オカルト"),
    ("HUMAN_DRAMA", "ヒューマンドラマ"),
    ("LOVE", "恋愛"),
    ("LOVE_COMEDY", "ラブコメ"),
    ("MYSTERY_SUSPENSE", "ミステリー・サスペンス"),
    ("SCHOOL", "青春・学園"),
    ("SPORTS", "スポーツ"),
    ("UNDERGROUND_YANKEE", "アングラ・ヤンキー"),
    ("YOUTH", "青年"),
];
