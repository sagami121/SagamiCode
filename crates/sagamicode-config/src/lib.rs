//! 設定の保存（TOML形式、設定ディレクトリ配下）。
//!
//! Windows では `%APPDATA%/SagamiCode/config.toml`、
//! 非 Windows では `~/.config/SagamiCode/config.toml` に保存する。
//! 旧形式の `config.txt`（key=value）が残っていて `config.toml` が無い場合は、
//! 読み込んで TOML へ移行する（旧ファイルは残すが、以降は TOML が優先）。
//!
//! SagamiNote から SagamiCode への改名に伴い、新しい設定ディレクトリに
//! `config.toml` / `session.toml` / `recovery.toml`（および旧形式の
//! `*.txt`）が無く、旧 `SagamiNote` ディレクトリにあれば、そちらを
//! 読み込んで新しいディレクトリへコピーして引き継ぐ（旧側は残す。
//! ただし復旧ファイルは消費・破棄時に新旧両方を消す。残すと次回起動時に
//! 再び引き継がれて復旧提案が繰り返されるため）。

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

/// ターミナルパネルの既定の高さ（px）。
pub const TERMINAL_HEIGHT_DEFAULT: f32 = 240.0;
/// ターミナルパネル高さの最小値（px）。
pub const TERMINAL_HEIGHT_MIN: f32 = 100.0;
/// ターミナルパネル高さの最大値（px）。
pub const TERMINAL_HEIGHT_MAX: f32 = 900.0;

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
    /// ターミナルのシェル選択（"auto" / "pwsh" / "powershell" / "cmd"。
    /// "auto" は Windows では pwsh があれば pwsh、なければ powershell、
    /// Unix では $SHELL か /bin/sh）
    pub terminal_shell: String,
    /// ターミナルパネルの高さ（px）
    pub terminal_height: f32,
    /// Windows のファイル関連付け（「プログラムから開く」候補への登録）を
    /// 有効にするか。起動時に exe の場所へ合わせて再登録する
    pub file_associations: bool,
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
            terminal_shell: "auto".to_string(),
            terminal_height: TERMINAL_HEIGHT_DEFAULT,
            file_associations: false,
            recent_commands: Vec::new(),
            recent: Vec::new(),
        }
    }
}

fn config_base_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config"))
        .unwrap_or_else(|| PathBuf::from("."));
    base
}

/// 設定ディレクトリ（復旧ファイルの置き場としても使う）。
pub fn config_dir() -> PathBuf {
    config_base_dir().join("SagamiCode")
}

/// 改名前（SagamiNote）の設定ディレクトリ。引き継ぎ元としてだけ使う。
pub fn legacy_config_dir() -> PathBuf {
    config_base_dir().join("SagamiNote")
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
    if !matches!(
        config.terminal_shell.as_str(),
        "auto" | "pwsh" | "powershell" | "cmd"
    ) {
        config.terminal_shell = "auto".to_string();
    }
    if !config.terminal_height.is_finite() {
        config.terminal_height = TERMINAL_HEIGHT_DEFAULT;
    }
    config.terminal_height = config
        .terminal_height
        .clamp(TERMINAL_HEIGHT_MIN, TERMINAL_HEIGHT_MAX);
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
    load_from(&config_dir(), &legacy_config_dir())
}

/// `dir`（SagamiCode）の設定を読む。無ければ `legacy_dir`（SagamiNote）の
/// 設定を引き継いで `dir` へコピーする。優先順位は
/// 新 config.toml → 新 config.txt → 旧 config.toml → 旧 config.txt。
/// 新側の config.toml が壊れていたら .bak に退避したうえで次の候補へ
/// フォールバックし、設定が既定値にリセットされないようにする
/// （旧側のファイルは書き換えない）。
fn load_from(dir: &std::path::Path, legacy_dir: &std::path::Path) -> Config {
    if let Some(config) = read_config_toml(&config_path_in(dir), true) {
        return config;
    }
    if let Some(config) = read_legacy_config_txt(dir) {
        let _ = save_to(dir, &config);
        return config;
    }
    if legacy_dir != dir {
        if let Some(config) = read_config_toml(&config_path_in(legacy_dir), false) {
            let _ = save_to(dir, &config);
            return config;
        }
        if let Some(config) = read_legacy_config_txt(legacy_dir) {
            let _ = save_to(dir, &config);
            return config;
        }
    }
    Config::default()
}

/// config.toml を読む。無ければ None。壊れていて `backup_broken` なら
/// .bak に退避して None（呼び出し側が次の候補へフォールバックする）。
fn read_config_toml(path: &std::path::Path, backup_broken: bool) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    match toml::from_str::<Config>(&text) {
        Ok(config) => Some(normalize(config)),
        Err(_) => {
            if backup_broken {
                let _ = std::fs::rename(path, path.with_extension("toml.bak"));
            }
            None
        }
    }
}

/// 旧 config.txt（key=value）を読む。無ければ None。
fn read_legacy_config_txt(dir: &std::path::Path) -> Option<Config> {
    let text = std::fs::read_to_string(legacy_config_path_in(dir)).ok()?;
    Some(parse_legacy_config_txt(&text))
}

fn parse_legacy_config_txt(text: &str) -> Config {
    let mut config = Config::default();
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
                "file_associations" => config.file_associations = value == "true",
                "language" => {
                    if matches!(value, "system" | "ja" | "en" | "zh-CN" | "ko") {
                        config.language = value.to_string();
                    }
                }
                "terminal_shell" => {
                    if matches!(value, "auto" | "pwsh" | "powershell" | "cmd") {
                        config.terminal_shell = value.to_string();
                    }
                }
                "terminal_height" => {
                    if let Ok(height) = value.parse::<f32>() {
                        if height.is_finite() {
                            config.terminal_height =
                                height.clamp(TERMINAL_HEIGHT_MIN, TERMINAL_HEIGHT_MAX);
                        }
                    }
                }
                "recent_command"
                    if !value.is_empty() && config.recent_commands.len() < RECENT_MAX =>
                {
                    config.recent_commands.push(value.to_string())
                }
                "save_encoding" if !value.is_empty() => config.save_encoding = value.to_string(),
                "recent" if !value.is_empty() && config.recent.len() < RECENT_MAX => {
                    config.recent.push(value.to_string())
                }
                _ => {}
            }
        }
    }
    normalize(config)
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

/// 一時ファイルへ書いてから置き換える（途中で落ちても壊れない）。
fn write_text_atomic(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temp, text).is_ok() {
        if std::fs::rename(&temp, path).is_err() {
            // Windowsで既存ファイルへのrenameが失敗する場合は直接書く
            let _ = std::fs::write(path, text);
            let _ = std::fs::remove_file(&temp);
        }
    }
}

/// セッション／復旧ファイルの読み込み＋移行。
/// 優先順位は 新 `{name}.toml` → 新 `{name}.txt`（旧形式）→
/// 旧ディレクトリの `{name}.toml` → 旧ディレクトリの `{name}.txt`。
/// 新側のTOMLが壊れていたら .bak に退避して次の候補へフォールバックする。
/// 旧形式・旧ディレクトリから読めた場合は新側のTOMLへコピーして保存する
/// （移行元ファイルは残す）。
fn load_with_migration<T>(
    dir: &std::path::Path,
    legacy_dir: &std::path::Path,
    name: &str,
    parse_toml: impl Fn(&str) -> Option<T>,
    parse_legacy: impl Fn(&str) -> Option<T>,
    to_toml: impl Fn(&T) -> String,
) -> Option<T> {
    let new_toml = dir.join(format!("{name}.toml"));
    if let Ok(text) = std::fs::read_to_string(&new_toml) {
        if let Some(value) = parse_toml(&text) {
            return Some(value);
        }
        let _ = std::fs::rename(&new_toml, new_toml.with_extension("toml.bak"));
    }
    // (パス, 旧txt形式か)
    let mut candidates = vec![(dir.join(format!("{name}.txt")), true)];
    if legacy_dir != dir {
        candidates.push((legacy_dir.join(format!("{name}.toml")), false));
        candidates.push((legacy_dir.join(format!("{name}.txt")), true));
    }
    for (path, is_legacy_format) in candidates {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let parsed = if is_legacy_format {
            parse_legacy(&text)
        } else {
            parse_toml(&text)
        };
        if let Some(value) = parsed {
            write_text_atomic(&new_toml, &to_toml(&value));
            return Some(value);
        }
        // 読めない候補はそのまま残して次を試す（旧側は書き換えない）
    }
    None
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

/// セッションを読み込む。新ディレクトリに無ければ旧 session.txt や
/// 旧SagamiNoteディレクトリの session.toml / session.txt から引き継ぐ。
pub fn load_session() -> Option<SessionData> {
    load_session_from(&config_dir(), &legacy_config_dir())
}

fn load_session_from(dir: &std::path::Path, legacy_dir: &std::path::Path) -> Option<SessionData> {
    load_with_migration(
        dir,
        legacy_dir,
        "session",
        session_from_toml,
        session_from_legacy,
        session_to_toml,
    )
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

/// 復旧ファイルを読み込む。新ディレクトリに無ければ旧 recovery.txt や
/// 旧SagamiNoteディレクトリの recovery.toml / recovery.txt から引き継ぐ。
pub fn load_recovery() -> Option<RecoveryData> {
    load_recovery_from(&config_dir(), &legacy_config_dir())
}

fn load_recovery_from(dir: &std::path::Path, legacy_dir: &std::path::Path) -> Option<RecoveryData> {
    load_with_migration(
        dir,
        legacy_dir,
        "recovery",
        recovery_from_toml,
        |text| {
            let recovery = recovery_from_legacy(text);
            (!recovery.tabs.is_empty()).then_some(recovery)
        },
        recovery_to_toml,
    )
}

fn recovery_file_paths(dir: &std::path::Path, legacy_dir: &std::path::Path) -> Vec<PathBuf> {
    let mut paths = vec![dir.join("recovery.toml"), dir.join("recovery.txt")];
    if legacy_dir != dir {
        paths.push(legacy_dir.join("recovery.toml"));
        paths.push(legacy_dir.join("recovery.txt"));
    }
    paths
}

/// 復旧ファイル（新旧ディレクトリ・新旧形式のいずれか）があるか。
pub fn has_recovery_file() -> bool {
    has_recovery_in(&config_dir(), &legacy_config_dir())
}

fn has_recovery_in(dir: &std::path::Path, legacy_dir: &std::path::Path) -> bool {
    recovery_file_paths(dir, legacy_dir)
        .iter()
        .any(|path| path.exists())
}

/// 復旧ファイルを新旧ディレクトリとも消す。旧側を残すと、引き継ぎ済みの
/// 復旧内容が次回起動時に再び提案されてしまうため。
pub fn clear_recovery_files() {
    clear_recovery_in(&config_dir(), &legacy_config_dir());
}

fn clear_recovery_in(dir: &std::path::Path, legacy_dir: &std::path::Path) {
    for path in recovery_file_paths(dir, legacy_dir) {
        let _ = std::fs::remove_file(path);
    }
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
            terminal_shell: "pwsh".to_string(),
            terminal_height: 320.0,
            file_associations: true,
            explorer_root: r"D:\dev\sagamicode".to_string(),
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
            std::env::temp_dir().join(format!("sagamicode-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.txt"),
            "dark=false\nfont_size=18\nlanguage=ko\nrecent=D:\\メモ.txt\n",
        )
        .unwrap();
        let config = load_from(&dir, &dir);
        assert!(!config.dark);
        assert_eq!(config.font_size, 18.0);
        assert_eq!(config.language, "ko");
        assert_eq!(config.recent, vec![r"D:\メモ.txt".to_string()]);
        // TOMLが書かれ、次回はTOML優先（旧txtを書き換えても戻らない）
        assert!(dir.join("config.toml").exists());
        std::fs::write(dir.join("config.txt"), "dark=true\n").unwrap();
        assert!(!load_from(&dir, &dir).dark);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_toml_falls_back_and_backs_up() {
        let dir =
            std::env::temp_dir().join(format!("sagamicode-config-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "dark = [broken").unwrap();
        let config = load_from(&dir, &dir);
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
            terminal_shell: "fish".to_string(),
            terminal_height: f32::INFINITY,
            ..Config::default()
        });
        assert_eq!(config.panel_width, PANEL_WIDTH_MAX);
        assert_eq!(config.terminal_shell, "auto");
        assert_eq!(config.terminal_height, TERMINAL_HEIGHT_DEFAULT);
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
            "D:\\dev\\sagamicode\\LICENSE\tLICENSE\t11\t15\t0\t0\tUTF-8\tLF\t0\n",
            "D:\\dev\\sagamicode\\Cargo.lock\tCargo.lock\t0\t0\t0\t0\tUTF-8\tCRLF\t0\n",
            "D:\\dev\\sagamicode\\Cargo.toml\tCargo.toml\t0\t0\t0\t0\tUTF-8\tCRLF\t0\n",
            "D:\\dev\\sagamicode\\crates\\sagamicode-core\\src\\lib.rs\tlib.rs\t3\t9\t0\t0\tUTF-8\tLF\t0\n",
        );
        let session = session_from_legacy(legacy).unwrap();
        assert_eq!(session.active, 3);
        assert_eq!(session.tabs.len(), 4);
        assert_eq!(
            session.tabs[0].path.as_deref(),
            Some(r"D:\dev\sagamicode\LICENSE")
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

    /// (SagamiCode側, SagamiNote側) の一時ディレクトリ対を作る。
    fn migration_dirs(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "sagamicode-migration-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("SagamiCode");
        let legacy_dir = base.join("SagamiNote");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&legacy_dir).unwrap();
        (dir, legacy_dir)
    }

    fn remove_migration_dirs(dir: &std::path::Path) {
        if let Some(base) = dir.parent() {
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn config_migrates_from_legacy_dir_toml() {
        let (dir, legacy_dir) = migration_dirs("config-toml");
        let legacy_text = "dark = false\nfont_size = 18.0\nlanguage = \"ko\"\n";
        std::fs::write(legacy_dir.join("config.toml"), legacy_text).unwrap();

        let config = load_from(&dir, &legacy_dir);
        assert!(!config.dark);
        assert_eq!(config.font_size, 18.0);
        assert_eq!(config.language, "ko");
        // 新側へコピーされ、旧側はそのまま残る
        assert!(dir.join("config.toml").exists());
        assert_eq!(
            std::fs::read_to_string(legacy_dir.join("config.toml")).unwrap(),
            legacy_text
        );
        // 以降は新側が優先（旧側を書き換えても戻らない）
        std::fs::write(legacy_dir.join("config.toml"), "dark = true\n").unwrap();
        assert!(!load_from(&dir, &legacy_dir).dark);
        remove_migration_dirs(&dir);
    }

    #[test]
    fn config_migrates_from_legacy_dir_txt_only() {
        let (dir, legacy_dir) = migration_dirs("config-txt");
        std::fs::write(
            legacy_dir.join("config.txt"),
            "dark=false\nfont_size=20\nrecent=D:\\メモ.txt\n",
        )
        .unwrap();
        // 新側のconfig.tomlが壊れていても、既定値にリセットされず旧側から引き継ぐ
        std::fs::write(dir.join("config.toml"), "dark = [broken").unwrap();

        let config = load_from(&dir, &legacy_dir);
        assert!(!config.dark);
        assert_eq!(config.font_size, 20.0);
        assert_eq!(config.recent, vec![r"D:\メモ.txt".to_string()]);
        assert!(dir.join("config.toml.bak").exists());
        // 引き継いだ内容が新側のconfig.tomlに保存されている
        let saved = read_config_toml(&dir.join("config.toml"), false).unwrap();
        assert_eq!(saved, config);
        remove_migration_dirs(&dir);
    }

    #[test]
    fn session_migrates_from_legacy_dir() {
        let session = SessionData {
            active: 1,
            tabs: vec![
                SessionTabData {
                    path: Some(r"D:\dev\memo.txt".to_string()),
                    title: "memo.txt".to_string(),
                    encoding: "UTF-8".to_string(),
                    newline: "LF".to_string(),
                    ..Default::default()
                },
                SessionTabData {
                    path: None,
                    title: "無題 1".to_string(),
                    encoding: "UTF-8".to_string(),
                    newline: "LF".to_string(),
                    dirty_text: Some("未保存メモ".to_string()),
                    ..Default::default()
                },
            ],
        };

        // 旧ディレクトリの session.toml から引き継ぐ
        let (dir, legacy_dir) = migration_dirs("session-toml");
        std::fs::write(legacy_dir.join("session.toml"), session_to_toml(&session)).unwrap();
        assert_eq!(load_session_from(&dir, &legacy_dir), Some(session.clone()));
        assert!(dir.join("session.toml").exists());
        assert!(legacy_dir.join("session.toml").exists());
        // 以降は新側が優先
        std::fs::write(
            legacy_dir.join("session.toml"),
            session_to_toml(&SessionData::default()),
        )
        .unwrap();
        assert_eq!(load_session_from(&dir, &legacy_dir), Some(session));
        remove_migration_dirs(&dir);

        // 旧ディレクトリに旧形式 session.txt しか無い場合も引き継ぐ
        let (dir, legacy_dir) = migration_dirs("session-txt");
        let body = "未保存メモ";
        std::fs::write(
            legacy_dir.join("session.txt"),
            format!(
                "active=0\n\t無題 1\t0\t2\t0\t0\tUTF-8\tLF\t{}\n{body}",
                body.len()
            ),
        )
        .unwrap();
        let loaded = load_session_from(&dir, &legacy_dir).unwrap();
        assert_eq!(loaded.tabs.len(), 1);
        assert_eq!(loaded.tabs[0].dirty_text.as_deref(), Some(body));
        assert!(dir.join("session.toml").exists());
        remove_migration_dirs(&dir);
    }

    #[test]
    fn recovery_migrates_from_legacy_dir_and_clears_both() {
        let recovery = RecoveryData {
            tabs: vec![RecoveryTabData {
                path: None,
                encoding: "UTF-8".to_string(),
                newline: "LF".to_string(),
                text: "復旧するメモ".to_string(),
            }],
        };

        // 旧ディレクトリの recovery.toml から引き継ぐ
        let (dir, legacy_dir) = migration_dirs("recovery-toml");
        std::fs::write(
            legacy_dir.join("recovery.toml"),
            recovery_to_toml(&recovery),
        )
        .unwrap();
        assert!(has_recovery_in(&dir, &legacy_dir));
        assert_eq!(
            load_recovery_from(&dir, &legacy_dir),
            Some(recovery.clone())
        );
        assert!(dir.join("recovery.toml").exists());
        // 消費・破棄時は新旧両方を消す（旧側が残ると次回再提案される）
        std::fs::write(dir.join("recovery.txt"), "").unwrap();
        std::fs::write(legacy_dir.join("recovery.txt"), "").unwrap();
        clear_recovery_in(&dir, &legacy_dir);
        assert!(!has_recovery_in(&dir, &legacy_dir));
        assert_eq!(load_recovery_from(&dir, &legacy_dir), None);
        remove_migration_dirs(&dir);

        // 旧ディレクトリに旧形式 recovery.txt しか無い場合も引き継ぐ
        let (dir, legacy_dir) = migration_dirs("recovery-txt");
        let body = "復旧するメモ";
        std::fs::write(
            legacy_dir.join("recovery.txt"),
            format!("\tUTF-8\tLF\t{}\n{body}", body.len()),
        )
        .unwrap();
        assert_eq!(load_recovery_from(&dir, &legacy_dir), Some(recovery));
        assert!(dir.join("recovery.toml").exists());
        remove_migration_dirs(&dir);
    }
}
