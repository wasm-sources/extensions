use ext_common::api::{ExternalLink, ExtraInfo, ReadingMode, SManga, UpdateStrategy};

const COMPLETED: i32 = 2;

pub(crate) struct Edition {
    pub(crate) title: &'static str,
    pub(crate) author: &'static str,
    pub(crate) artist: &'static str,
}

impl Edition {
    const fn same(title: &'static str, author: &'static str) -> Self {
        Self {
            title,
            author,
            artist: author,
        }
    }

    const fn split(title: &'static str, author: &'static str, artist: &'static str) -> Self {
        Self {
            title,
            author,
            artist,
        }
    }
}

pub(crate) struct Work {
    pub(crate) id: &'static str,
    pub(crate) publisher: &'static str,
    pub(crate) video_id: &'static str,
    pub(crate) ja: Edition,
    pub(crate) en: Edition,
    pub(crate) zh: Edition,
    pub(crate) page_count: usize,
}

impl Work {
    fn editions(&self) -> [&Edition; 3] {
        [&self.ja, &self.en, &self.zh]
    }

    pub(crate) fn matches(&self, query: &str) -> bool {
        let needle = query.to_lowercase();
        self.editions().into_iter().any(|edition| {
            [edition.title, edition.author, edition.artist]
                .into_iter()
                .any(|field| field.to_lowercase().contains(&needle))
        })
    }

    pub(crate) fn to_manga(&self, base_url: &str, lang: &str) -> SManga {
        let edition = match lang {
            "ja" => &self.ja,
            "en" => &self.en,
            _ => &self.zh,
        };
        let mut alt_titles = Vec::new();
        for other in self.editions() {
            if other.title != edition.title && !alt_titles.iter().any(|t| t == other.title) {
                alt_titles.push(other.title.to_owned());
            }
        }
        let padded = if self.id.len() < 2 {
            format!("0{}", self.id)
        } else {
            self.id.to_owned()
        };
        SManga {
            url: self.id.to_owned(),
            title: Some(edition.title.to_owned()),
            alt_titles,
            thumbnail_url: Some(format!(
                "{base_url}/closed-assets/img/manga_thumb_{padded}.jpg"
            )),
            author: Some(edition.author.to_owned()),
            artist: Some(edition.artist.to_owned()),
            status: COMPLETED,
            original_language: Some("ja".to_owned()),
            reading_mode: Some(ReadingMode::RightToLeft),
            extra_info: vec![ExtraInfo {
                label: if lang == "en" {
                    "Publisher".to_owned()
                } else {
                    "出版社".to_owned()
                },
                value: self.publisher.to_owned(),
            }],
            external_links: vec![ExternalLink {
                label: "YouTube".to_owned(),
                url: format!("https://www.youtube.com/watch?v={}", self.video_id),
                language: Some("ja".to_owned()),
            }],
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..Default::default()
        }
    }
}

pub(crate) const WORKS: &[Work] = &[
    Work {
        id: "1",
        publisher: "Shueisha",
        video_id: "rw8vOmharus",
        ja: Edition::same(
            "マンガ家勇者よ立ち上がれ！ 海賊版撲滅の戦いは始まったばかり！",
            "暁月あきら",
        ),
        en: Edition::same(
            "Stand and Fight, Manga Hero! The Fight to End Online Piracy Has Only Just Begun!",
            "Akira Akatsuki",
        ),
        zh: Edition::same("漫画家勇士啊 快站起来！消灭盗版的战斗刚刚开始！", "晓月明"),
        page_count: 4,
    },
    Work {
        id: "2",
        publisher: "Kodansha",
        video_id: "QO1sBRf3i4g",
        ja: Edition::same("ノラガミ STOP! 海賊版編", "あだちとか"),
        en: Edition::same("Noragami: Stop Pirating!", "Adachitoka"),
        zh: Edition::same("ノラガミ STOP! 盗版", "安达渡嘉"),
        page_count: 4,
    },
    Work {
        id: "3",
        publisher: "Shogakukan",
        video_id: "DGnY7knwiwc",
        ja: Edition::same("違法サイトと×野郎", "新井理恵"),
        en: Edition::same("違法サイトと×野郎", "Rie Arai"),
        zh: Edition::same("違法サイトと×野郎", "新井理惠"),
        page_count: 4,
    },
    Work {
        id: "4",
        publisher: "Kodansha",
        video_id: "Crjl6E-Jxkg",
        ja: Edition::same("高嶺の蘭さん STOP! 海賊版編", "餡蜜"),
        en: Edition::same("Ran the Peerless Beauty: Stop Pirating!", "Ammitsu"),
        zh: Edition::same("高岭之兰 STOP! 盗版篇", "馅蜜"),
        page_count: 4,
    },
    Work {
        id: "5",
        publisher: "Shogakukan",
        video_id: "6vvZyHp6D3M",
        ja: Edition::same("プリプリちぃちゃん!! ～STOP! 海ぞく版でち～", "篠塚ひろむ"),
        en: Edition::same("PriPri Chi-chan!! Stop Piracy!", "Hiromu Shinozuka"),
        zh: Edition::same("プリプリちぃちゃん!! ~STOP! 盗版漫画~", "篠塚宏"),
        page_count: 4,
    },
    Work {
        id: "6",
        publisher: "Shogakukan",
        video_id: "9x5vDrc7xxA",
        ja: Edition::same(
            "なんと！でんぢゃらすじーさん ドロボーはダメじゃの巻",
            "曽山一寿",
        ),
        en: Edition::same(
            "なんと！でんぢゃらすじーさん \"Theft Is Bad\" Edition",
            "Kazutoshi Soyama",
        ),
        zh: Edition::same("なんと！でんぢゃらすじーさん 偷窃行为不可取篇", "曾山一寿"),
        page_count: 4,
    },
    Work {
        id: "7",
        publisher: "Kadokawa",
        video_id: "t44xxFLPpiU",
        ja: Edition::split(
            "トリニティセブン 7人の魔書使い 違法行為と禁忌読書",
            "サイトウケンジ",
            "奈央晃徳",
        ),
        en: Edition::split(
            "Trinity Seven: Illegal Actions and Contraindications",
            "Kenji Saito",
            "Akinari Nao",
        ),
        zh: Edition::split(
            "トリニティセブン 违法行为与非法阅读",
            "齐藤健二",
            "奈央晃德",
        ),
        page_count: 4,
    },
    Work {
        id: "8",
        publisher: "Kadokawa",
        video_id: "uPDpDbUTShA",
        ja: Edition::split(
            "ニーチェ先生～コンビニに、さとり世代の新人が舞い降りた～ ダメ、絶対。",
            "松駒",
            "ハシモト",
        ),
        en: Edition::split(
            "Mr. Nietzsche in the Convenience Store",
            "Matsukoma",
            "Hashimoto",
        ),
        zh: Edition::split("尼采老师 领悟世代降临便利店 绝对不行", "松驹", "hashimoto"),
        page_count: 4,
    },
    Work {
        id: "9",
        publisher: "Shueisha",
        video_id: "9BiQBWKp2ko",
        ja: Edition::same(
            "ミタマセキュ霊ティ 特別編「海賊版あっちに行ってく霊」",
            "鳩胸つるん",
        ),
        en: Edition::same(
            "Mitama Security Special Chapter: Go A-Rei, Pirates!",
            "Tsurun Hatomune",
        ),
        zh: Edition::same(
            "ミタマセキュ霊ティ 特别篇《盗版恶灵给我走开》",
            "hatomune tsurun",
        ),
        page_count: 4,
    },
    Work {
        id: "10",
        publisher: "Shueisha",
        video_id: "VtXgSKRjOGk",
        ja: Edition::same("ドロ刑", "福田秀"),
        en: Edition::same("Dorokei", "Shu Fukuda"),
        zh: Edition::same("ドロ刑", "福田秀"),
        page_count: 4,
    },
    Work {
        id: "11",
        publisher: "Shueisha",
        video_id: "gcCNjttzhQo",
        ja: Edition::same("GALS!! STOP!!海賊版", "藤井みほな"),
        en: Edition::same("GALS!! Stop Piracy!!", "Mihona Fujii"),
        zh: Edition::same("GALS!! STOP!! 盗版", "藤井三穗南"),
        page_count: 4,
    },
    Work {
        id: "12",
        publisher: "Kodansha",
        video_id: "sRSXinFHt34",
        ja: Edition::split(
            "金田一少年外伝 特別編「海賊版サイト（利用は間接的に漫画家を）殺人（することになる）事件」",
            "天樹征丸, 金成陽三郎, さとうふみや",
            "船津紳平",
        ),
        en: Edition::split(
            "Young Kindaichi Gaiden Special Edition: Piracy Site (Use Indirectly Leads to the) Murder (of Manga Artists) Case",
            "Seimaru Amagi, Youzaburou Kanari, Fumiya Sato",
            "Shinpei Funatsu",
        ),
        zh: Edition::split(
            "金田一少年外传 特别篇 盗版网站杀人事件（使用盗版网站等于间接谋杀漫画家）",
            "天树征丸, 金成阳三郎, 佐藤文也",
            "船津绅平",
        ),
        page_count: 4,
    },
    Work {
        id: "13",
        publisher: "Kodansha",
        video_id: "11OnNh1PHxY",
        ja: Edition::same("STOP! 海賊版 ぼくらの手で未来を守れ", "松本ひで吉"),
        en: Edition::same(
            "Stop Pirating Manga! We Can Protect the Future!",
            "Hidekichi Matsumoto",
        ),
        zh: Edition::same("STOP! 盗版 让我们捍卫自己的未来", "松本英吉"),
        page_count: 4,
    },
    Work {
        id: "14",
        publisher: "Kadokawa",
        video_id: "yAVaC85QywU",
        ja: Edition::same("ボクらのラブを正しく応援★", "みなみ遥"),
        en: Edition::same("ボクらのラブを正しく応援★", "Haruka Minami"),
        zh: Edition::same("ボクらのラブを正しく応援★", "みなみ遥"),
        page_count: 4,
    },
    Work {
        id: "15",
        publisher: "Kadokawa",
        video_id: "TTy3OjedIuw",
        ja: Edition::same("ケロロ軍曹 ウマイ侵略、おしえます", "吉崎観音"),
        en: Edition::same("Keroro Gunso: A Conning Invasion", "Mine Yoshizaki"),
        zh: Edition::same("ケロロ軍曹 让我来教你如何侵略", "吉崎观音"),
        page_count: 4,
    },
    Work {
        id: "16",
        publisher: "Shogakukan",
        video_id: "Jw008J6yUV0",
        ja: Edition::same("重版出来！－出張版－ ABJマークってなあに？", "松田奈緒子"),
        en: Edition::same("重版出来！ ABJ: What Is It?", "Naoko Mazda"),
        zh: Edition::same("重版出来！ ABJ这是什么？", "松田奈绪子"),
        page_count: 3,
    },
];
