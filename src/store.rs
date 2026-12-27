use std::fs;
use std::path::PathBuf;

use directories::ProjectDirs;

use crate::models::{AppSettings, CommonTextItem, HistoryItem, APP_NAME};

pub struct DataStore {
    dir: PathBuf,
}

impl DataStore {
    pub fn new() -> Self {
        let dir = if let Some(proj) = ProjectDirs::from("", "", "Paste2Typing") {
            // On Windows, config_dir() is %APPDATA%\Paste2Typing — matches the C# version.
            // On macOS, config_dir() is ~/Library/Application Support/Paste2Typing.
            let base = proj.config_dir().to_path_buf();
            // ProjectDirs::from("","","Paste2Typing") appends "config" on Linux/some targets;
            // normalize so the folder name is directly Paste2Typing.
            if base.file_name().and_then(|n| n.to_str()) == Some("config") {
                base.parent().map(PathBuf::from).unwrap_or(base)
            } else {
                base
            }
        } else {
            PathBuf::from("Paste2TypingData")
        };

        let _ = fs::create_dir_all(&dir);
        Self { dir }
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    fn history_path(&self) -> PathBuf {
        self.dir.join("history.json")
    }

    fn snippets_path(&self) -> PathBuf {
        self.dir.join("snippets.json")
    }

    pub fn load_settings(&self) -> AppSettings {
        self.read_json(&self.settings_path()).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        self.write_json(&self.settings_path(), settings);
    }

    pub fn load_history(&self) -> Vec<HistoryItem> {
        self.read_json(&self.history_path()).unwrap_or_default()
    }

    pub fn save_history(&self, history: &[HistoryItem]) {
        self.write_json(&self.history_path(), history);
    }

    pub fn load_snippets(&self) -> Vec<CommonTextItem> {
        if let Some(list) = self.read_json::<Vec<CommonTextItem>>(&self.snippets_path()) {
            if !list.is_empty() {
                return list;
            }
        }

        let defaults = vec![
            CommonTextItem::new("个人".to_string(), "user@example.com".to_string()),
            CommonTextItem::new(
                "测试".to_string(),
                format!("{APP_NAME} 智能模拟键盘输入测试文本！"),
            ),
            CommonTextItem::new("快捷命令".to_string(), "clear && cls".to_string()),
        ];
        self.save_snippets(&defaults);
        defaults
    }

    pub fn save_snippets(&self, snippets: &[CommonTextItem]) {
        self.write_json(&self.snippets_path(), snippets);
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, path: &PathBuf) -> Option<T> {
        let content = fs::read_to_string(path).ok()?;
        serde_json::from_str(&content).ok()
    }

    fn write_json<T: serde::Serialize + ?Sized>(&self, path: &PathBuf, value: &T) {
        if let Ok(json) = serde_json::to_string_pretty(value) {
            let _ = fs::write(path, json);
        }
    }
}
