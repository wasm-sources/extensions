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

pub(crate) const SEARCH_QUERY: &str = r"query Search($input: SearchInput!) {
  search(input: $input) {
    comicId
    slug
    title
    cover {
      url
    }
  }
}";

pub(crate) const COMIC_QUERY: &str = r"query FetchComicData($comicId: String!) {
  comicVolumes(comicId: $comicId) {
    comic {
      slug
      title
      synopsis
      rating
      creators
      publisher
      completed
      cover {
        url
      }
      genres {
        ... on Tag {
          name
        }
      }
    }
    volumes {
      comicId
      volumeNumber
      eisbn
      slug
      name
      trialPage
      purchased
      free
      releasesAt
    }
  }

  chapters(comicId: $comicId) {
    comicId
    chapterNumber
    name
    purchased
    free
    releasesAt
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
