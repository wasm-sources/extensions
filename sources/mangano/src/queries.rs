pub(crate) const POPULAR_QUERY: &str = r"query RankingsMonthly {
  ranking {
    monthly2(first: 100) {
      edges {
        node {
          id
          title
          coverImage {
            url
          }
        }
      }
    }
  }
}";

pub(crate) const LATEST_QUERY: &str = r"query NewWorks($after: String) {
  newWorks2(first: 50, after: $after) {
    edges {
      node {
        id
        title
        coverImage {
          url
        }
      }
    }
    pageInfo {
      endCursor
      hasNextPage
    }
  }
}";

pub(crate) const SEARCH_QUERY: &str = r"query Search($keyword: String!, $after: String) {
  search(
    keyword: $keyword
    first: 50
    after: $after
  ) {
    edges {
      node {
        ... on Work {
          id
          title
          coverImage {
            url
          }
        }
      }
    }
    pageInfo {
      endCursor
      hasNextPage
    }
  }
}";

pub(crate) const TAG_QUERY: &str = r"query Tag($title: String!, $first: Int!, $after: String) {
  tag(title: $title) {
    works(first: $first, after: $after) {
      edges {
        node {
          id
          title
          coverImage {
            url
          }
        }
      }
      pageInfo {
        endCursor
        hasNextPage
      }
    }
  }
}";

pub(crate) const DETAILS_QUERY: &str = r"query MangaDetails($id: ID!) {
  node(id: $id) {
    ... on Work {
      id
      title
      description
      isCompleted
      coverImage {
        url
      }
      user {
        displayName
      }
      tags {
        title
      }
      episodes(first: 1000) {
        edges {
          node {
            id
            title
            number
            publishedAt
            salesInfo {
              pagesChargedFrom
            }
            purchasedByViewer
            canViewerSkipPaywall
          }
        }
      }
    }
  }
}";

pub(crate) const VIEWER_QUERY: &str = r"query GetEpisode($id: ID!) {
  node(id: $id) {
    ... on Episode {
      allPagesConnection: pages(first: 2000) {
        edges {
          node {
            image {
              url
            }
          }
        }
      }
    }
  }
}";

pub(crate) const TAGS: &[&str; 16] = &[
    "日常",
    "コメディ・ギャグ",
    "ファンタジー",
    "恋愛",
    "ヒューマンドラマ",
    "学園",
    "ラブコメ",
    "バトル",
    "SF",
    "ホラー",
    "BL",
    "カラー",
    "サスペンス・ミステリー",
    "異世界",
    "縦読み",
    "エッセイ",
];
