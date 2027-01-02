pub(crate) const SERIES_QUERY: &str = r"query FetchHomeSection($slug: String!, $mangaAfter: String) {
  homeSection(slug: $slug) {
    mangaConn(first: 40, after: $mangaAfter) {
      edges {
        node {
          comic {
            comicId
            slug
            title
            cover {
              url
            }
          }
        }
      }
      pageInfo {
        hasNextPage
        endCursor
      }
    }
  }
}";

pub(crate) const SEARCH_QUERY: &str = r"query SearchResultComics($input: SearchInput!) {
  searchComics(input: $input) {
    comics {
      comicId
      slug
      title
      cover {
        url
      }
    }
    hasNextPage
  }
}";

pub(crate) const COMIC_QUERY: &str = r"query FetchComicData($comicId: String!) {
  comicVolumes(comicId: $comicId) {
    comic {
      ...ComicDetails
    }
    volumes {
      comicId
      volumeNumber
      eisbn
      slug
      name
      cover {
        url
      }
      trialPage
      purchased
      free
      releasesAt
    }
  }

  chapters(comicId: $comicId) {
    comicId
    chapterNumber
    linkVolumeNumber
    name
    cover {
      url
    }
    purchased
    free
    releasesAt
  }
}
fragment ComicDetails on Comic {
  comicId
  slug
  title
  titleJa
  titleSearchLatin
  synopsis
  rating
  creators
  publisher
  completed
  totalLikes
  cover {
    url
  }
  genres {
    ... on Tag {
      name
    }
  }
}";

pub(crate) const CHAPTER_QUERY: &str = r"query FetchChapterContents($comicId: String!, $chapterNumber: Int!) {
  chapter(comicId: $comicId, chapterNumber: $chapterNumber) {
    contents {
      pages {
        url
      }
      hash
    }
  }
}";

pub(crate) const VOLUME_QUERY: &str = r"query FetchMangaContents($comicId: String!, $volumeNumber: Int!) {
  manga(comicId: $comicId, volumeNumber: $volumeNumber) {
    contents {
      pages {
        url
      }
      hash
    }
  }
}";
