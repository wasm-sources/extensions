pub(crate) struct UriFilter {
    pub name: &'static str,
    pub pairs: &'static [(&'static str, &'static str)],
}

pub(crate) const RANK_PREFIX: &str = "rank_";

pub(crate) const SORT: UriFilter = UriFilter {
    name: "排序方式",
    pairs: &[
        ("人气最旺", "view"),
        ("最新发布", ""),
        ("最新更新", "update"),
        ("评分最高", "rate"),
        ("日排行", "rank_"),
        ("周排行", "rank_week"),
        ("月排行", "rank_month"),
        ("总排行", "rank_total"),
    ],
};

pub(crate) const LOCALE: UriFilter = UriFilter {
    name: "按地区",
    pairs: &[
        ("全部", ""),
        ("日本", "japan"),
        ("港台", "hongkong"),
        ("其它", "other"),
        ("欧美", "europe"),
        ("内地", "china"),
        ("韩国", "korea"),
    ],
};

pub(crate) const GENRE: UriFilter = UriFilter {
    name: "按剧情",
    pairs: &[
        ("全部", ""),
        ("热血", "rexue"),
        ("冒险", "maoxian"),
        ("魔幻", "mohuan"),
        ("神鬼", "shengui"),
        ("搞笑", "gaoxiao"),
        ("萌系", "mengxi"),
        ("爱情", "aiqing"),
        ("科幻", "kehuan"),
        ("魔法", "mofa"),
        ("格斗", "gedou"),
        ("武侠", "wuxia"),
        ("机战", "jizhan"),
        ("战争", "zhanzheng"),
        ("竞技", "jingji"),
        ("体育", "tiyu"),
        ("校园", "xiaoyuan"),
        ("生活", "shenghuo"),
        ("励志", "lizhi"),
        ("历史", "lishi"),
        ("伪娘", "weiniang"),
        ("宅男", "zhainan"),
        ("腐女", "funv"),
        ("耽美", "danmei"),
        ("百合", "baihe"),
        ("后宫", "hougong"),
        ("治愈", "zhiyu"),
        ("美食", "meishi"),
        ("推理", "tuili"),
        ("悬疑", "xuanyi"),
        ("恐怖", "kongbu"),
        ("四格", "sige"),
        ("职场", "zhichang"),
        ("侦探", "zhentan"),
        ("社会", "shehui"),
        ("音乐", "yinyue"),
        ("舞蹈", "wudao"),
        ("杂志", "zazhi"),
        ("黑道", "heidao"),
    ],
};

pub(crate) const READER: UriFilter = UriFilter {
    name: "按受众",
    pairs: &[
        ("全部", ""),
        ("少女", "shaonv"),
        ("少年", "shaonian"),
        ("青年", "qingnian"),
        ("儿童", "ertong"),
        ("通用", "tongyong"),
    ],
};

pub(crate) const PUBLISH_DATE: UriFilter = UriFilter {
    name: "按年份",
    pairs: &[
        ("全部", ""),
        ("2025年", "2025"),
        ("2024年", "2024"),
        ("2023年", "2023"),
        ("2022年", "2022"),
        ("2021年", "2021"),
        ("2020年", "2020"),
        ("2019年", "2019"),
        ("2018年", "2018"),
        ("2017年", "2017"),
        ("2016年", "2016"),
        ("2015年", "2015"),
        ("2014年", "2014"),
        ("2013年", "2013"),
        ("2012年", "2012"),
        ("2011年", "2011"),
        ("2010年", "2010"),
        ("00年代", "200x"),
        ("90年代", "199x"),
        ("80年代", "198x"),
        ("更早", "197x"),
    ],
};

pub(crate) const FIRST_LETTER: UriFilter = UriFilter {
    name: "按字母",
    pairs: &[
        ("全部", ""),
        ("A", "a"),
        ("B", "b"),
        ("C", "c"),
        ("D", "d"),
        ("E", "e"),
        ("F", "f"),
        ("G", "g"),
        ("H", "h"),
        ("I", "i"),
        ("J", "j"),
        ("K", "k"),
        ("L", "l"),
        ("M", "m"),
        ("N", "n"),
        ("O", "o"),
        ("P", "p"),
        ("Q", "q"),
        ("R", "r"),
        ("S", "s"),
        ("T", "t"),
        ("U", "u"),
        ("V", "v"),
        ("W", "w"),
        ("X", "x"),
        ("Y", "y"),
        ("Z", "z"),
        ("0-9", "0-9"),
    ],
};

pub(crate) const STATUS: UriFilter = UriFilter {
    name: "按进度",
    pairs: &[("全部", ""), ("连载", "lianzai"), ("完结", "wanjie")],
};

pub(crate) const FILTERS: [&UriFilter; 6] = [
    &LOCALE,
    &GENRE,
    &READER,
    &PUBLISH_DATE,
    &FIRST_LETTER,
    &STATUS,
];

#[must_use]
pub(crate) fn uri_part(filter: &UriFilter, state: usize) -> &'static str {
    filter.pairs.get(state).map_or("", |pair| pair.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_values_match_the_uri_parts() {
        assert_eq!(uri_part(&SORT, 0), "view");
        assert_eq!(uri_part(&SORT, 1), "");
        assert_eq!(uri_part(&SORT, 4), "rank_");
        assert_eq!(uri_part(&SORT, 7), "rank_total");
        assert_eq!(uri_part(&SORT, 99), "");
    }

    #[test]
    fn every_filter_starts_with_the_default_entry() {
        assert_eq!(*SORT.pairs.first().unwrap(), ("人气最旺", "view"));
        for filter in FILTERS {
            assert_eq!(filter.pairs.first().unwrap().1, "");
            assert_eq!(filter.pairs.first().unwrap().0, "全部");
        }
    }
}
