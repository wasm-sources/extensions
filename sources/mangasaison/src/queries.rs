pub(crate) const POPULAR_QUERY: &str = r"query storeLatestWeeklySalesRankings($genreIds: [String], $limit: Int!) {
  storeLatestWeeklySalesRankings(genreIds: $genreIds, limit: $limit) {
    ranking {
      titleId
      title {
        titleName
        compressedTitleThumbnailPath
      }
    }
  }
}";

pub(crate) const LATEST_QUERY: &str = r"query newArrivalContents($layoutId: ID!, $limit: Int!, $offset: Int) {
  newArrivalContents(layoutId: $layoutId, limit: $limit, offset: $offset) {
    titleId
    contentName
    compressedContentThumbnailPath
  }
}";

pub(crate) const DETAILS_QUERY: &str = r"query bookTitleDetail($titleId: Int!, $limit: Int!, $sortType: String) {
  bookTitle(titleId: $titleId) {
    titleName
    titleNameKana
    compressedTitleThumbnailPath
    publisherName
    magazineName
    longDescription
    authorNames
    genres {
      genre {
        name
      }
    }
    hasLastVolume
  }
  bookContents(titleId: $titleId, limit: $limit, sortType: $sortType) {
    distributionId
    contentName
    volumeNo
    salesStartAt
    sampleDistributionId
    currentPrice
    limitedReadPeriodBookContent {
      distributionId
    }
    isPurchased
  }
}";

pub(crate) const SEARCH_ATTRIBUTES: &[&str] = &[
    "titleName",
    "titleNameHira",
    "titleNameKana",
    "authors.authorName",
    "authors.authorNameHira",
    "authors.authorNameKana",
    "publisherName",
    "longDescription",
];

pub(crate) const SEARCH_RETURNED: &[&str] =
    &["titleId", "titleName", "compressedTitleThumbnailPath"];
