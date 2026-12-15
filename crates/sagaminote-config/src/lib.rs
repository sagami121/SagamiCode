//! 設定の保存（TOML形式、設定ディレクトリ配下）。
//!
//! Windows では `%APPDATA%/SagamiNote/config.toml`、
//! 非 Windows では `~/.config/SagamiNote/config.toml` に保存する。
//! 旧形式の `config.txt`（key=value）が残っていて `config.toml` が無い場合は、
//! 読み込んで TOML へ移行する（旧ファイルは残すが、以降は TOML が優先）。

use std::io::Write;
use std::path::PathBuf;

/// 最近開いたファイルの保持件数。
const RECENT_MAX: usize = 10;

/// 左パネル（エクスプローラー／ソース管理／履歴で共通）の既定幅（px）。
pub const PANEL_WIDTH_DEFAULT: f32 = 280.0;
/// 左パネル幅の最小値（px）。
pub const PANEL_WIDTH_MIN: f32 = 160.0;
/// 左パネル幅の最大値（px）。
pub const PANEL_WIDTH_MAX: f32 = 600.0;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// ダークテーマか
    pub dark: bool,
    /// エディタのフォントサイズ（pt）
    pub font_size: f32,
    /// 行番号を表示するか
    pub show_line_numbers: bool,
    /// 行を折り返すか
    pub word_wrap: bool,
    /// 自動保存するか
    pub autosave: bool,
    /// 自動保存の間隔（秒）
    pub autosave_secs: u64,
    /// 保存時に Git へ自動コミットするか
    pub git_auto_commit: bool,
    /// 保存時の文字エンコーディング（例: "utf-8"）
    pub save_encoding: String,
    /// ソース管理パネルを表示するか
    pub show_source_control: bool,
    /// ファイルエクスプローラーパネルを表示するか
    pub show_explorer: bool,
    /// エクスプローラーのルートフォルダ（空なら現在のファイルから決める）
    pub explorer_root: String,
    /// 左パネル（エクスプローラー／ソース管理／履歴で共通）の幅（px）
    pub panel_width: f32,
    /// 起動時に前回開いていたタブを復元するか
    pub restore_session: bool,
    /// シンタックスハイライトを有効にするか
    pub syntax_highlight: bool,
    /// UIアニメーション（パネル・メニュー等の開閉）を有効にするか
    pub animations: bool,
    /// ミニマップ（エディタ右端の縮小表示）を表示するか
    pub show_minimap: bool,
    /// UI言語（"system" / "ja" / "en" / "zh-CN" / "ko"。"system" はシステム言語に従う）
    pub language: String,
    /// 最近使ったコマンドパレットのコマンドID（新しい順、最大10件）
    pub recent_commands: Vec<String>,
    /// 最近開いたファイル（新しい順、最大10件）
    pub recent: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dark: true,
            font_size: 14.0,
            show_line_numbers: true,
            word_wrap: true,
            autosave: false,
            autosave_secs: 60,
            git_auto_commit: false,
            save_encoding: "utf-8".to_string(),
            show_source_control: false,
            show_explorer: false,
            explorer_root: String::new(),
            panel_width: PANEL_WIDTH_DEFAULT,
            restore_session: true,
            syntax_highlight: true,
            animations: true,
            show_minimap: true,
            language: "system".to_string(),
            recent_commands: Vec::new(),
            recent: Vec::new(),
        }
    }
}

/// 設定ディレクトリ（復旧ファイルの置き場としても使う）。
pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config"))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("SagamiNote")
}

fn config_path_in(dir: &std::path::Path) -> PathBuf {
    dir.join("config.toml")
}

fn legacy_config_path_in(dir: &std::path::Path) -> PathBuf {
    dir.join("config.txt")
}

/// 読み込んだ値を安全な範囲に整える（手編集されたTOMLでも壊れないように）。
fn normalize(mut config: Config) -> Config {
    if !config.font_size.is_finite() || config.font_size <= 0.0 {
        config.font_size = Config::default().font_size;
    }
    if !config.panel_width.is_finite() {
        config.panel_width = PANEL_WIDTH_DEFAULT;
    }
    config.panel_width = config.panel_width.clamp(PANEL_WIDTH_MIN, PANEL_WIDTH_MAX);
    if !matches!(
        config.language.as_str(),
        "system" | "ja" | "en" | "zh-CN" | "ko"
    ) {
        config.language = "system".to_string();
    }
    if config.save_encoding.is_empty() {
        config.save_encoding = "utf-8".to_string();
    }
    config.recent_commands.retain(|c| !c.is_empty());
    config.recent_commands.truncate(RECENT_MAX);
    config.recent.retain(|r| !r.is_empty());
    config.recent.truncate(RECENT_MAX);
    config
}

pub fn load() -> Config {
    load_from(&config_dir())
}

fn load_from(dir: &std::path::Path) -> Config {
    // TOMLがあればそれを優先する。壊れていたら .bak に退避して既定値で起動する。
    if let Ok(text) = std::fs::read_to_string(config_path_in(dir)) {
        return match toml::from_str::<Config>(&text) {
            Ok(config) => normalize(config),
            Err(_) => {
                let _ = std::fs::rename(
                    config_path_in(dir),
                    config_path_in(dir).with_extension("toml.bak"),
                );
                Config::default()
            }
        };
    }
    // 旧txt形式からの移行: 読み込んでTOMLに書き出す（旧ファイルは残す）。
    let mut config = Config::default();
    let mut migrated = false;
    if let Ok(text) = std::fs::read_to_string(legacy_config_path_in(dir)) {
        migrated = true;
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=') {
                let value = value.trim();
                match key.trim() {
                    "dark" => config.dark = value == "true",
                    "font_size" => {
                        if let Ok(size) = value.parse::<f32>() {
                            if size.is_finite() && size > 0.0 {
                                config.font_size = size;
                            }
                        }
                    }
                    "show_line_numbers" => config.show_line_numbers = value == "true",
                    "word_wrap" => config.word_wrap = value == "true",
                    "autosave" => config.autosave = value == "true",
                    "autosave_secs" => {
                        if let Ok(secs) = value.parse::<u64>() {
                            config.autosave_secs = secs;
                        }
                    }
                    "git_auto_commit" => config.git_auto_commit = value == "true",
                    "show_source_control" => config.show_source_control = value == "true",
                    "show_explorer" => config.show_explorer = value == "true",
                    "explorer_root" => config.explorer_root = value.to_string(),
                    "panel_width" => {
                        if let Ok(width) = value.parse::<f32>() {
                            if width.is_finite() {
                                config.panel_width = width.clamp(PANEL_WIDTH_MIN, PANEL_WIDTH_MAX);
                            }
                        }
                    }
                    "restore_session" => config.restore_session = value == "true",
                    "syntax_highlight" => config.syntax_highlight = value == "true",
                    "animations" => config.animations = value == "true",
                    "show_minimap" => config.show_minimap = value == "true",
                    "language" => {
                        if matches!(value, "system" | "ja" | "en" | "zh-CN" | "ko") {
                            config.language = value.to_string();
                        }
                    }
                    "recent_command"
                        if !value.is_empty() && config.recent_commands.len() < RECENT_MAX =>
                    {
                        config.recent_commands.push(value.to_string())
                    }
                    "save_encoding" if !value.is_empty() => {
                        config.save_encoding = value.to_string()
                    }
                    "recent" if !value.is_empty() && config.recent.len() < RECENT_MAX => {
                        config.recent.push(value.to_string())
                    }
                    _ => {}
                }
            }
        }
    }
    let config = normalize(config);
    if migrated {
        let _ = save_to(dir, &config);
    }
    config
}

pub fn save(config: &Config) -> std::io::Result<()> {
    save_to(&config_dir(), config)
}

fn save_to(dir: &std::path::Path, config: &Config) -> std::io::Result<()> {
    let path = config_path_in(dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(config)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // 途中で失敗しても既存の設定が壊れないよう、一時ファイルへ書いてから置き換える。
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

impl Config {
    /// 最近開いたファイルの先頭に追加する（重複除去・最大10件）。
    /// 最近使ったコマンドの先頭に追加する（重複除去・最大10件）。
    pub fn push_recent_command(&mut self, id: &str) {
        self.recent_commands.retain(|c| c != id);
        self.recent_commands.insert(0, id.to_string());
        self.recent_commands.truncate(RECENT_MAX);
    }

    pub fn push_recent(&mut self, path: &str) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_string());
        self.recent.truncate(RECENT_MAX);
    }
}

// ---------- セッション（session.toml） ----------

/// セッションに保存するタブ1枚分（session.toml の `[[tabs]]`）。
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionTabData {
    /// ファイルパス（無題タブは省略）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub title: String,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub scroll_line: usize,
    pub scroll_col: usize,
    pub encoding: String,
    pub newline: String,
    /// 未保存内容（保存済みタブは省略。空文字も区別して保持する）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dirty_text: Option<String>,
}

/// セッション全体（session.toml）。
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SessionData {
    pub active: usize,
    pub tabs: Vec<SessionTabData>,
}

pub fn session_to_toml(session: &SessionData) -> String {
    toml::to_string_pretty(session).unwrap_or_default()
}

pub fn session_from_toml(text: &str) -> Option<SessionData> {
    toml::from_str(text).ok()
}

fn unescape_legacy_field(text: &str) -> String {
    text.replace("%09", "\t")
        .replace("%0A", "\n")
        .replace("%0D", "\r")
        .replace("%25", "%")
}

/// 旧 session.txt 形式のパース（移行用）。
/// 1行目 `active=<index>`、以降タブごとに
/// `path\ttitle\tcursor_line\tcursor_col\tscroll_line\tscroll_col\tencoding\tnewline\tdirty_byte_len\n本文`
pub fn session_from_legacy(text: &str) -> Option<SessionData> {
    let (first, mut rest) = text.split_once('\n')?;
    let active: usize = first.strip_prefix("active=")?.trim().parse().ok()?;
    let mut tabs = Vec::new();
    while !rest.is_empty() {
        let Some(newline_at) = rest.find('\n') else {
            break;
        };
        let parts: Vec<&str> = rest[..newline_at].split('\t').collect();
        if parts.len() != 9 {
            break;
        }
        let len: usize = parts[8].parse().ok()?;
        let body_start = newline_at + 1;
        if body_start + len > rest.len() || !rest.is_char_boundary(body_start + len) {
            break;
        }
        let body = &rest[body_start..body_start + len];
        let path = unescape_legacy_field(parts[0]);
        tabs.push(SessionTabData {
            dirty_text: if len > 0 || path.is_empty() {
                Some(body.to_string())
            } else {
                None
            },
            path: if path.is_empty() { None } else { Some(path) },
            title: unescape_legacy_field(parts[1]),
            cursor_line: parts[2].parse().unwrap_or(0),
            cursor_col: parts[3].parse().unwrap_or(0),
            scroll_line: parts[4].parse().unwrap_or(0),
            scroll_col: parts[5].parse().unwrap_or(0),
            encoding: parts[6].to_string(),
            newline: parts[7].to_string(),
        });
        rest = &rest[body_start + len..];
    }
    Some(SessionData { active, tabs })
}

// ---------- クラッシュ復旧（recovery.toml） ----------

/// 復旧ファイルに保存する未保存タブ1枚分（recovery.toml の `[[tabs]]`）。
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RecoveryTabData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub encoding: String,
    pub newline: String,
    /// 未保存ドキュメント本文（TOML文字列としてエスケープ保存される）
    pub text: String,
}

/// 復旧ファイル全体（recovery.toml）。
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RecoveryData {
    pub tabs: Vec<RecoveryTabData>,
}

pub fn recovery_to_toml(recovery: &RecoveryData) -> String {
    toml::to_string_pretty(recovery).unwrap_or_default()
}

pub fn recovery_from_toml(text: &str) -> Option<RecoveryData> {
    toml::from_str(text).ok()
}

/// 旧 recovery.txt 形式のパース（移行用）。
/// タブごとに `path\tencoding\tnewline\tbyte_len\n本文`。
pub fn recovery_from_legacy(text: &str) -> RecoveryData {
    let mut tabs = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let Some(newline_at) = rest.find('\n') else {
            break;
        };
        let parts: Vec<&str> = rest[..newline_at].split('\t').collect();
        if parts.len() != 4 {
            break;
        }
        let len: usize = parts[3].parse().unwrap_or(0);
        let body_start = newline_at + 1;
        if body_start + len > rest.len() || !rest.is_char_boundary(body_start + len) {
            break;
        }
        tabs.push(RecoveryTabData {
            path: if parts[0].is_empty() {
                None
            } else {
                Some(parts[0].to_string())
            },
            encoding: parts[1].to_string(),
            newline: parts[2].to_string(),
            text: rest[body_start..body_start + len].to_string(),
        });
        rest = &rest[body_start + len..];
    }
    RecoveryData { tabs }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_round_trip() {
        let mut config = Config {
            dark: false,
            font_size: 16.0,
            language: "en".to_string(),
            explorer_root: r"D:\dev\sagaminote".to_string(),
            ..Config::default()
        };
        config.push_recent(r"D:\dev\メモ.txt");
        config.push_recent_command("toggle-minimap");
        let text = toml::to_string_pretty(&config).unwrap();
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(normalize(loaded), config);
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let loaded: Config = toml::from_str("dark = false\n").unwrap();
        assert!(!loaded.dark);
        assert_eq!(loaded.font_size, Config::default().font_size);
    }

    #[test]
    fn legacy_txt_migrates_to_toml() {
        let dir =
            std::env::temp_dir().join(format!("sagaminote-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.txt"),
            "dark=false\nfont_size=18\nlanguage=ko\nrecent=D:\\メモ.txt\n",
        )
        .unwrap();
        let config = load_from(&dir);
        assert!(!config.dark);
        assert_eq!(config.font_size, 18.0);
        assert_eq!(config.language, "ko");
        assert_eq!(config.recent, vec![r"D:\メモ.txt".to_string()]);
        // TOMLが書かれ、次回はTOML優先（旧txtを書き換えても戻らない）
        assert!(dir.join("config.toml").exists());
        std::fs::write(dir.join("config.txt"), "dark=true\n").unwrap();
        assert!(!load_from(&dir).dark);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_toml_falls_back_and_backs_up() {
        let dir =
            std::env::temp_dir().join(format!("sagaminote-config-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "dark = [broken").unwrap();
        let config = load_from(&dir);
        assert_eq!(config, Config::default());
        assert!(dir.join("config.toml.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_clamps_and_fixes() {
        let config = normalize(Config {
            panel_width: 9999.0,
            language: "xx".to_string(),
            font_size: f32::NAN,
            ..Config::default()
        });
        assert_eq!(config.panel_width, PANEL_WIDTH_MAX);
        assert_eq!(config.language, "system");
        assert_eq!(config.font_size, Config::default().font_size);
    }
    #[test]
    fn session_toml_round_trip() {
        let session = SessionData {
            active: 1,
            tabs: vec![
                SessionTabData {
                    path: Some(r"D:\dev\memo\a b.txt".to_string()),
                    title: "a b.txt".to_string(),
                    cursor_line: 10,
                    cursor_col: 3,
                    scroll_line: 5,
                    scroll_col: 2,
                    encoding: "Shift_JIS".to_string(),
                    newline: "CRLF".to_string(),
                    dirty_text: Some("未保存\n本文\tタブ入り \"引用\" \\".to_string()),
                },
                SessionTabData {
                    path: None,
                    title: "無題 2".to_string(),
                    cursor_col: 4,
                    encoding: "UTF-8".to_string(),
                    newline: "LF".to_string(),
                    dirty_text: Some(String::new()),
                    ..Default::default()
                },
                SessionTabData {
                    path: Some("/tmp/clean.txt".to_string()),
                    title: "clean.txt".to_string(),
                    encoding: "UTF-8".to_string(),
                    newline: "LF".to_string(),
                    dirty_text: None,
                    ..Default::default()
                },
            ],
        };
        let text = session_to_toml(&session);
        assert_eq!(session_from_toml(&text), Some(session));
        // 壊れたTOMLは None（起動を妨げない）
        assert!(session_from_toml("active = [broken").is_none());
        assert!(session_from_toml("").is_some());
    }

    #[test]
    fn session_legacy_sample_migrates() {
        // Miの実ファイル例（session.txt）
        let legacy = concat!(
            "active=3\n",
            "D:\\dev\\sagaminote\\LICENSE\tLICENSE\t11\t15\t0\t0\tUTF-8\tLF\t0\n",
            "D:\\dev\\sagaminote\\Cargo.lock\tCargo.lock\t0\t0\t0\t0\tUTF-8\tCRLF\t0\n",
            "D:\\dev\\sagaminote\\Cargo.toml\tCargo.toml\t0\t0\t0\t0\tUTF-8\tCRLF\t0\n",
            "D:\\dev\\sagaminote\\crates\\sagaminote-core\\src\\lib.rs\tlib.rs\t3\t9\t0\t0\tUTF-8\tLF\t0\n",
        );
        let session = session_from_legacy(legacy).unwrap();
        assert_eq!(session.active, 3);
        assert_eq!(session.tabs.len(), 4);
        assert_eq!(
            session.tabs[0].path.as_deref(),
            Some(r"D:\dev\sagaminote\LICENSE")
        );
        assert_eq!(session.tabs[0].cursor_line, 11);
        assert_eq!(session.tabs[0].cursor_col, 15);
        assert_eq!(session.tabs[1].newline, "CRLF");
        assert_eq!(session.tabs[3].title, "lib.rs");
        assert!(session.tabs.iter().all(|t| t.dirty_text.is_none()));
        // TOML化しても同じ内容に戻る
        assert_eq!(session_from_toml(&session_to_toml(&session)), Some(session));
        assert!(session_from_legacy("garbage").is_none());
        assert!(session_from_legacy("").is_none());
    }

    #[test]
    fn session_legacy_dirty_and_untitled() {
        let body = "未保存\n本文";
        let legacy = format!(
            "active=0\n\t無題 1\t0\t2\t0\t0\tUTF-8\tLF\t{}\n{body}",
            body.len()
        );
        let session = session_from_legacy(&legacy).unwrap();
        assert_eq!(session.tabs[0].path, None);
        assert_eq!(session.tabs[0].dirty_text.as_deref(), Some(body));
    }

    #[test]
    fn recovery_toml_round_trip_and_legacy() {
        let big = "行です。\t\"引用\" \\\n".repeat(50_000);
        let recovery = RecoveryData {
            tabs: vec![
                RecoveryTabData {
                    path: Some(r"D:\dev\メモ.txt".to_string()),
                    encoding: "UTF-8".to_string(),
                    newline: "LF".to_string(),
                    text: big.clone(),
                },
                RecoveryTabData {
                    path: None,
                    encoding: "Shift_JIS".to_string(),
                    newline: "CRLF".to_string(),
                    text: String::new(),
                },
            ],
        };
        let text = recovery_to_toml(&recovery);
        assert_eq!(recovery_from_toml(&text), Some(recovery));
        assert!(recovery_from_toml("tabs = [broken").is_none());

        let legacy = format!(
            "D:\\a.txt\tUTF-8\tCRLF\t{}\n{big}\tShift_JIS\tLF\t0\n",
            big.len()
        );
        let parsed = recovery_from_legacy(&legacy);
        assert_eq!(parsed.tabs.len(), 2);
        assert_eq!(parsed.tabs[0].path.as_deref(), Some(r"D:\a.txt"));
        assert_eq!(parsed.tabs[0].text, big);
        assert_eq!(parsed.tabs[1].path, None);
        assert_eq!(parsed.tabs[1].text, "");
    }
}
