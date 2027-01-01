use ext_common::api::{PrefValue, Preference};

pub(crate) const BASE: &str = "https://manwa.me";

#[derive(Default)]
pub(crate) struct Prefs {
    pub mirror: Option<String>,
    pub custom: Option<String>,
    pub image_host: String,
    pub redirect: Option<String>,
    pub updated_mirrors: Option<Vec<String>>,
    pub image_hosts: Vec<(String, String)>,
}

impl Prefs {
    pub(crate) fn base(&self) -> &str {
        self.custom
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .or(self.mirror.as_deref())
            .unwrap_or(BASE)
    }

    pub(crate) fn redirect(&self) -> &str {
        self.redirect
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or("https://fuwt.cc/mw666")
    }

    pub(crate) fn set(&mut self, position: usize, value: PrefValue) {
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

    pub(crate) fn screen(&self) -> Vec<Preference> {
        let mut hosts = vec![("None".to_owned(), String::new())];
        hosts.extend(self.image_hosts.iter().cloned());
        let (host_names, host_values) = hosts.into_iter().unzip();
        let current_base = self.base().to_owned();
        vec![
            Preference::EditTextPreference {
                key: Some("overrideBaseUrl".to_owned()),
                title: Some("自定义基础 URL".to_owned()),
                summary: Some(current_base.clone()),
                visible: true,
                enabled: true,
                current_value: Some(current_base),
                default: Some(BASE.to_owned()),
                dialog_title: Some("自定义基础 URL".to_owned()),
                dialog_message: Some("留空则使用默认 URL".to_owned()),
                text: None,
            },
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
