use ext_common::api::{PrefValue, Preference};

pub const BASE: &str = "https://manwa.me";

const MIRRORS: &[&str] = &[
    BASE,
    "https://manwass.cc",
    "https://manwatg.cc",
    "https://manwast.cc",
    "https://manwasy.cc",
];

#[derive(Default)]
pub struct Prefs {
    pub mirror: Option<String>,
    pub custom: Option<String>,
    pub image_host: String,
    pub redirect: Option<String>,
    pub updated_mirrors: Option<Vec<String>>,
    pub image_hosts: Vec<(String, String)>,
}

impl Prefs {
    pub fn base(&self) -> &str {
        self.custom
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .or(self.mirror.as_deref())
            .unwrap_or(BASE)
    }

    pub fn redirect(&self) -> &str {
        self.redirect
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or("https://fuwt.cc/mw666")
    }

    pub fn set(&mut self, position: usize, value: PrefValue) {
        if let PrefValue::Text(value) = value {
            match position {
                0 => self.mirror = Some(value),
                1 => self.custom = Some(value),
                2 => self.image_host = value,
                3 => self.redirect = Some(value),
                _ => {}
            }
        }
    }

    pub fn screen(&self) -> Vec<Preference> {
        let mirrors: Vec<String> = self.updated_mirrors.as_ref().map_or_else(
            || MIRRORS.iter().map(|url| (*url).to_owned()).collect(),
            |mirrors| {
                std::iter::once(BASE.to_owned())
                    .chain(mirrors.iter().cloned())
                    .collect()
            },
        );
        let mut hosts = vec![("None".to_owned(), String::new())];
        hosts.extend(self.image_hosts.iter().cloned());
        let (host_names, host_values) = hosts.into_iter().unzip();
        vec![
            list(
                "MIRROR",
                "使用镜像网址",
                None,
                self.mirror.as_deref().unwrap_or(BASE),
                BASE,
                mirrors.clone(),
                mirrors,
            ),
            edit(
                "APP_CUSTOMIZATION_URL_KEY",
                "自定义URL",
                "指定访问的目标URL，优先级高于选择的镜像URL",
                self.custom.clone(),
            ),
            list(
                "IMG_HOST",
                "图源",
                Some(
                    "图源列表在打开任一章节后加载。切换图源能使一些无法加载的图片进行优化加载，但对于已经缓存了章节图片信息的章节只是修改图源是不会重新加载的，你需要手动在应用设置里<清除章节缓存>",
                ),
                &self.image_host,
                "",
                host_names,
                host_values,
            ),
            edit(
                "APP_REDIRECT_URL_KEY",
                "重定向URL",
                "该URL期望能够获取动态的目标URL列表",
                self.redirect.clone(),
            ),
        ]
    }
}

fn list(
    key: &str,
    title: &str,
    summary: Option<&str>,
    current: &str,
    default: &str,
    entries: Vec<String>,
    entry_values: Vec<String>,
) -> Preference {
    Preference::ListPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: summary.map(str::to_owned),
        visible: true,
        enabled: true,
        current_value: Some(current.to_owned()),
        default: Some(default.to_owned()),
        entries,
        entry_values,
    }
}

fn edit(key: &str, title: &str, summary: &str, value: Option<String>) -> Preference {
    Preference::EditTextPreference {
        key: Some(key.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: value.clone(),
        default: None,
        dialog_title: None,
        dialog_message: None,
        text: value,
    }
}
