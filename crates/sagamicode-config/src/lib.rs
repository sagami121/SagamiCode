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
//!
//! 移行が成功したら `{name}.migrated` マーカーを新しいディレクトリに
//! 残す。あとで `*.toml` を消しても旧形式・旧ディレクトリの内容が
//! 亡霊のように復活しないため（マーカーも消せば再移行される）。
//! ただし `*.toml` が存在するのに壊れている（空・非 UTF-8・パース失敗）
//! 場合は、`.bak` に退避したうえで次の候補へフォールバックする。
//! 空・空白のみのファイルは「壊れている」ものとして扱い、
//! 旧候補を遮蔽しない。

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

/// エディタのフォントサイズ最小値（pt）。UI のズーム範囲と合わせる。
pub const FONT_SIZE_MIN: f32 = 8.0;
/// エディタのフォントサイズ最大値（pt）。UI のズーム範囲と合わせる。
pub const FONT_SIZE_MAX: f32 = 32.0;
/// 自動保存間隔の最小値（秒）。
pub const AUTOSAVE_SECS_MIN: u64 = 5;
/// 自動保存間隔の最大値（秒）。
pub const AUTOSAVE_SECS_MAX: u64 = 86_400;

/// アクセント色のプリセットID（`accent_color` に保存される値）。
/// 実際の色（ライト／ダーク別の明度調整）は UI 側で決める。
pub const ACCENT_PRESET_IDS: &[&str] = &["blue", "green", "purple", "pink", "orange", "teal"];

/// 既定のアクセント色（従来の青）。
pub const ACCENT_COLOR_DEFAULT: &str = "blue";

/// アクセント色の指定を正規化する。
/// プリセットID（大文字小文字不問）はそのID、カスタム色は
/// `#rrggbb`（小文字）にそろえる。`#RGB` 短縮形と `#` 無しの
/// 16進数も受け付ける。不正な値は None。
pub fn normalize_accent_color(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if ACCENT_PRESET_IDS.contains(&value.as_str()) {
        return Some(value);
    }
    parse_accent_hex(&value).map(|rgb| format!("#{rgb:06x}"))
}

/// `#RRGGBB` / `RRGGBB` / `#RGB` 形式の色を 0xRRGGBB に変換する。
/// プリセットIDや不正な値は None。
pub fn parse_accent_hex(value: &str) -> Option<u32> {
    let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
    let expanded;
    let hex = if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        expanded = hex.bytes().flat_map(|b| [b, b]).collect::<Vec<_>>();
        // SAFETY: ASCII16進数字だけなので UTF-8 として正しい
        std::str::from_utf8(&expanded).ok()?
    } else {
        hex
    };
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// ウィンドウの位置・サイズ・最大化状態（config.toml の `[window]`）。
/// `x` / `y` / `width` / `height` は最大化を解除したときの
/// 通常（復元）サイズ。最大化したまま終了しても通常サイズを保持し、
/// 次回は最大化で起動、最大化解除でこの位置・サイズに戻る。
/// 初回起動（キー無し）は最大化・通常サイズ 1000x700・位置は中央。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// 通常時の左端（px、論理座標）。None なら画面中央に置く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    /// 通常時の上端（px、論理座標）。None なら画面中央に置く
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    /// 通常時の幅（px）
    pub width: f32,
    /// 通常時の高さ（px）
    pub height: f32,
    /// 最大化状態か（次回起動時に最大化で開く）
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1000.0,
            height: 700.0,
            maximized: true,
        }
    }
}

/// ウィンドウ通常サイズの最小値（px）。これより小さい保存値は壊れた値として丸める。
pub const WINDOW_WIDTH_MIN: f32 = 480.0;
/// ウィンドウ通常サイズの最小値（px）。
pub const WINDOW_HEIGHT_MIN: f32 = 320.0;
/// ウィンドウ通常サイズの最大値（px）。異常値で画面外に飛ばないための上限。
pub const WINDOW_SIZE_MAX: f32 = 16_384.0;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// ダークテーマか
    pub dark: bool,
    /// アクセント色（プリセットID: "blue" / "green" / "purple" /
    /// "pink" / "orange" / "teal"、またはカスタム色 "#rrggbb"）。
    /// キーが無い既存設定では既定の青になる
    pub accent_color: String,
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
    /// インデントガイド（VSCode風の縦線）を表示するか
    pub show_indent_guides: bool,
    /// UI言語（"system" / "ja" / "en" / "zh-CN" / "ko"。"system" はシステム言語に従う）
    pub language: String,
    /// ターミナルのシェル選択（"auto" / "pwsh" / "powershell" / "cmd" /
    /// "bash" / "zsh" / "fish"。
    /// "auto" は Windows では pwsh があれば pwsh、なければ powershell、
    /// Unix では $SHELL か /bin/sh）
    pub terminal_shell: String,
    /// ターミナルパネルの高さ（px）
    pub terminal_height: f32,
    /// 実行中ターミナルがある状態で終了するときに確認するか。
    /// 確認ダイアログの「次回から表示しない」で false になり、
    /// 設定画面のトグルで戻せる。キーが無い既存設定では true
    pub confirm_quit_with_running_terminal: bool,
    /// Windows のファイル関連付け（「プログラムから開く」候補への登録）を
    /// 有効にするか。起動時に exe の場所へ合わせて再登録する
    pub file_associations: bool,
    /// 最近使ったコマンドパレットのコマンドID（新しい順、最大10件）
    pub recent_commands: Vec<String>,
    /// 最近開いたファイル（新しい順、最大10件）
    pub recent: Vec<String>,
    /// 初回起動セットアップ（ウェルカムウィザード）を完了／スキップしたか。
    /// 設定ファイルが無い初回起動では false。既存ユーザーの設定
    /// （このキーが無い config.toml、旧 config.txt、旧 SagamiNote
    /// ディレクトリからの移行）では読み込み時に true にされるので、
    /// ウィザードは出ない。ウィザード表示中に設定が保存されると
    /// false のままファイルに残り、次回起動でもう一度表示される
    /// （完了・スキップ・閉じる操作で true にして保存する）。
    pub setup_completed: bool,
    /// 起動時と定期（数時間おき）に GitHub Releases で
    /// アップデートを確認するか
    pub check_updates: bool,
    /// 新しいバージョンが見つかったら自動でダウンロードし、
    /// MSIインストーラーを自動実行して更新するか（Windowsのみ）。
    /// 未保存タブ・実行中ターミナルがある間は終了せず、安全に
    /// なってから実行する。キーが無い既存設定では true
    pub auto_update: bool,
    /// アップデート後の再起動で Changelog を表示する対象バージョン。
    /// 空なら表示しない。インストーラー起動直前に書き込み、
    /// 次回起動時に表示してから空に戻す
    pub pending_changelog_version: String,
    /// 上記の表示に使うリリースノート本文（Markdown）。
    /// 同梱の CHANGELOG.md が見つからない場合のフォールバック
    pub pending_changelog_notes: String,
    /// ウィンドウの位置・サイズ・最大化状態（`[window]` テーブル。
    /// TOMLではテーブルをスカラーの後ろに置く必要があるため末尾）
    pub window: WindowState,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dark: true,
            accent_color: ACCENT_COLOR_DEFAULT.to_string(),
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
            show_indent_guides: true,
            language: "system".to_string(),
            terminal_shell: "auto".to_string(),
            terminal_height: TERMINAL_HEIGHT_DEFAULT,
            confirm_quit_with_running_terminal: true,
            file_associations: false,
            recent_commands: Vec::new(),
            recent: Vec::new(),
            setup_completed: false,
            check_updates: true,
            auto_update: true,
            pending_changelog_version: String::new(),
            pending_changelog_notes: String::new(),
            window: WindowState::default(),
        }
    }
}

fn config_base_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
        })
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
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
    if !config.font_size.is_finite() {
        config.font_size = Config::default().font_size;
    }
    config.font_size = config.font_size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
    config.autosave_secs = config
        .autosave_secs
        .clamp(AUTOSAVE_SECS_MIN, AUTOSAVE_SECS_MAX);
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
        "auto" | "pwsh" | "powershell" | "cmd" | "bash" | "zsh" | "fish"
    ) {
        config.terminal_shell = "auto".to_string();
    }
    if !config.terminal_height.is_finite() {
        config.terminal_height = TERMINAL_HEIGHT_DEFAULT;
    }
    config.terminal_height = config
        .terminal_height
        .clamp(TERMINAL_HEIGHT_MIN, TERMINAL_HEIGHT_MAX);
    // 保存時の文字コードは新規ファイル用なので UTF-8 / Shift_JIS のみ。
    // 表記揺れは正規化し、不正値は UTF-8 に戻す（黙って壊れた保存をしない）。
    config.save_encoding = match config.save_encoding.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => "utf-8".to_string(),
        "shift_jis" | "shift-jis" | "shiftjis" | "sjis" => "shift_jis".to_string(),
        _ => "utf-8".to_string(),
    };
    // アクセント色はプリセットIDか #rrggbb にそろえ、不正値は既定の青に戻す
    config.accent_color = normalize_accent_color(&config.accent_color)
        .unwrap_or_else(|| ACCENT_COLOR_DEFAULT.to_string());
    config.pending_changelog_version = config.pending_changelog_version.trim().to_string();
    // リリースノートは表示用フォールバックなので上限を設ける
    // （手編集や異常に長い本文で設定ファイルが膨らまないように）
    const PENDING_NOTES_MAX: usize = 64 * 1024;
    if config.pending_changelog_notes.len() > PENDING_NOTES_MAX {
        let mut end = PENDING_NOTES_MAX;
        while !config.pending_changelog_notes.is_char_boundary(end) {
            end -= 1;
        }
        config.pending_changelog_notes.truncate(end);
    }
    if config.pending_changelog_version.is_empty() {
        config.pending_changelog_notes.clear();
    }
    // ウィンドウ状態: 異常値（NaN・極端なサイズ・画面外の位置）は
    // 既定へ戻す。位置が片方だけ不正なら両方捨てて中央配置にする
    // （モニター構成が変わって画面外に開く事故を避けるため、
    // 位置は保存値のまま使うが有限で常識的な範囲に限る）。
    let window = &mut config.window;
    if !window.width.is_finite() {
        window.width = WindowState::default().width;
    }
    if !window.height.is_finite() {
        window.height = WindowState::default().height;
    }
    window.width = window.width.clamp(WINDOW_WIDTH_MIN, WINDOW_SIZE_MAX);
    window.height = window.height.clamp(WINDOW_HEIGHT_MIN, WINDOW_SIZE_MAX);
    let position_ok = |value: &Option<f32>| {
        value.is_none_or(|v| v.is_finite() && (-WINDOW_SIZE_MAX..=WINDOW_SIZE_MAX).contains(&v))
    };
    if !position_ok(&window.x) || !position_ok(&window.y) {
        window.x = None;
        window.y = None;
    }
    config.recent_commands.retain(|c| !c.is_empty());
    config.recent_commands.truncate(RECENT_MAX);
    config.recent.retain(|r| !r.is_empty());
    config.recent.truncate(RECENT_MAX);
    config
}

/// 壊れたファイルを `.bak`（既にあれば `.bak.1`, `.bak.2`, ...）へ退避する。
/// 既存の退避ファイルを上書きで失わないため、空いている名前を使う。
fn backup_broken_file(path: &std::path::Path) {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    for index in 0..100 {
        let backup_name = if index == 0 {
            format!("{file_name}.bak")
        } else {
            format!("{file_name}.bak.{index}")
        };
        let backup = path.with_file_name(backup_name);
        if !backup.exists() && std::fs::rename(path, &backup).is_ok() {
            return;
        }
    }
    // 空きが無ければ従来の .bak へ上書き退避する（元ファイルを残すよりはよい）。
    let _ = std::fs::rename(path, path.with_file_name(format!("{file_name}.bak")));
}

/// ファイルをテキストとして読む結果。
enum ReadText {
    /// 読めた（空・空白のみではない）。
    Text(String),
    /// ファイルが無い。
    Missing,
    /// 空・空白のみ、または非 UTF-8（壊れている）。
    Broken,
}

fn read_text_file(path: &std::path::Path) -> ReadText {
    match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) if !text.trim().is_empty() => ReadText::Text(text),
            _ => ReadText::Broken,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ReadText::Missing,
        Err(_) => ReadText::Broken,
    }
}

/// 移行済みマーカーのパス（`{name}.migrated`）。
fn migration_marker_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.migrated"))
}

fn write_migration_marker(dir: &std::path::Path, name: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(
        migration_marker_path(dir, name),
        "旧形式・旧ディレクトリからの移行済みマーカー。         このファイルと対応する .toml を両方消すと再移行されます。\n",
    );
}

/// 旧候補（新側の旧形式 txt、または旧ディレクトリの toml / txt）が残っているか。
fn has_legacy_candidate(dir: &std::path::Path, legacy_dir: &std::path::Path, name: &str) -> bool {
    dir.join(format!("{name}.txt")).exists()
        || (legacy_dir != dir
            && (legacy_dir.join(format!("{name}.toml")).exists()
                || legacy_dir.join(format!("{name}.txt")).exists()))
}

/// 新側 TOML が有効に読めたとき、旧候補が残っていれば移行済み
/// マーカーを残しておく（マーカー導入前に移行済みの環境でも、
/// あとで TOML を消したときに旧候補が復活しないように）。
fn note_migrated_if_legacy_remains(
    dir: &std::path::Path,
    legacy_dir: &std::path::Path,
    name: &str,
) {
    if !migration_marker_path(dir, name).exists() && has_legacy_candidate(dir, legacy_dir, name) {
        write_migration_marker(dir, name);
    }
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
    // 新 config.toml が読めればそれを使う。壊れていれば退避して
    // 次の候補へフォールバックする（既定値にリセットしない）。
    let new_toml_broken = match read_config_toml(&config_path_in(dir), true) {
        (Some(mut config), _) => {
            // setup_completed キーが無い config.toml は、この機能より前から
            // 使っている既存ユーザーのもの。ウィザードは出さず完了扱いにする
            // （明示的に false が書かれている場合はウィザード未完了として出す）。
            if !config_toml_has_setup_key(&config_path_in(dir)) {
                config.setup_completed = true;
            }
            note_migrated_if_legacy_remains(dir, legacy_dir, "config");
            return config;
        }
        (None, broken) => broken,
    };
    // config.toml が単に無く、移行済みマーカーがある場合は旧候補を
    // 復活させない（意図的に消した設定の亡霊防止）。
    if !new_toml_broken && migration_marker_path(dir, "config").exists() {
        return Config::default();
    }
    if let Some(mut config) = read_legacy_config_txt(dir, true) {
        // 旧形式からの移行は既存ユーザーなのでウィザードは出さない
        config.setup_completed = true;
        if save_to(dir, &config).is_ok() {
            write_migration_marker(dir, "config");
        }
        return config;
    }
    if legacy_dir != dir {
        if let Some(mut config) = read_config_toml(&config_path_in(legacy_dir), false).0 {
            config.setup_completed = true;
            if save_to(dir, &config).is_ok() {
                write_migration_marker(dir, "config");
            }
            return config;
        }
        if let Some(mut config) = read_legacy_config_txt(legacy_dir, false) {
            config.setup_completed = true;
            if save_to(dir, &config).is_ok() {
                write_migration_marker(dir, "config");
            }
            return config;
        }
    }
    Config::default()
}

/// config.toml を読む。戻り値は（設定, 存在したが壊れていたか）。
/// 空・空白のみ・非 UTF-8・パース失敗はすべて「壊れている」として扱い、
/// `backup_broken` なら .bak に退避する（上書きで失わないため）。
fn read_config_toml(path: &std::path::Path, backup_broken: bool) -> (Option<Config>, bool) {
    match read_text_file(path) {
        ReadText::Text(text) => match toml::from_str::<Config>(&text) {
            Ok(config) => (Some(normalize(config)), false),
            Err(_) => {
                if backup_broken {
                    backup_broken_file(path);
                }
                (None, true)
            }
        },
        ReadText::Missing => (None, false),
        ReadText::Broken => {
            if backup_broken {
                backup_broken_file(path);
            }
            (None, true)
        }
    }
}

/// config.toml に `setup_completed` キーが書かれているか。
/// キーが無いファイルは初回セットアップ機能より前の既存ユーザーの
/// ものとみなす（読み込み側で完了扱いにする）。
fn config_toml_has_setup_key(path: &std::path::Path) -> bool {
    match read_text_file(path) {
        ReadText::Text(text) => text
            .parse::<toml::Table>()
            .map(|table| table.contains_key("setup_completed"))
            .unwrap_or(false),
        _ => false,
    }
}

/// 旧 config.txt（key=value）を読む。無ければ None。
/// 空・非 UTF-8・認識できる項目が 1 つも無い場合は壊れているものとして
/// None を返し、`backup_broken` なら退避する（部分的に読めたふりをして
/// 既定値で上書きしないため）。
fn read_legacy_config_txt(dir: &std::path::Path, backup_broken: bool) -> Option<Config> {
    let path = legacy_config_path_in(dir);
    match read_text_file(&path) {
        ReadText::Text(text) => match parse_legacy_config_txt(&text) {
            Some(config) => Some(config),
            None => {
                if backup_broken {
                    backup_broken_file(&path);
                }
                None
            }
        },
        ReadText::Missing => None,
        ReadText::Broken => {
            if backup_broken {
                backup_broken_file(&path);
            }
            None
        }
    }
}

/// 旧 config.txt をパースする。認識できた項目が 1 つも無ければ None
/// （壊れたファイルを既定値として移行し、本物の設定を上書きしないため）。
/// 真偽値は `true` / `false` 以外を受け付けない（`dark=yes` のような
/// 値を黙って false にしない）。未知のキーは将来互換のため読み飛ばす。
fn parse_legacy_config_txt(text: &str) -> Option<Config> {
    fn parse_bool(value: &str) -> Option<bool> {
        match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
    let mut config = Config::default();
    let mut recognized = 0usize;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        macro_rules! set_bool {
            ($field:ident) => {
                if let Some(parsed) = parse_bool(value) {
                    config.$field = parsed;
                    recognized += 1;
                }
            };
        }
        match key.trim() {
            "dark" => set_bool!(dark),
            "font_size" => {
                if let Ok(size) = value.parse::<f32>()
                    && size.is_finite()
                    && size > 0.0
                {
                    config.font_size = size;
                    recognized += 1;
                }
            }
            "show_line_numbers" => set_bool!(show_line_numbers),
            "word_wrap" => set_bool!(word_wrap),
            "autosave" => set_bool!(autosave),
            "autosave_secs" => {
                if let Ok(secs) = value.parse::<u64>() {
                    config.autosave_secs = secs;
                    recognized += 1;
                }
            }
            "git_auto_commit" => set_bool!(git_auto_commit),
            "show_source_control" => set_bool!(show_source_control),
            "show_explorer" => set_bool!(show_explorer),
            "explorer_root" => {
                config.explorer_root = value.to_string();
                recognized += 1;
            }
            "panel_width" => {
                if let Ok(width) = value.parse::<f32>()
                    && width.is_finite()
                {
                    config.panel_width = width.clamp(PANEL_WIDTH_MIN, PANEL_WIDTH_MAX);
                    recognized += 1;
                }
            }
            "restore_session" => set_bool!(restore_session),
            "syntax_highlight" => set_bool!(syntax_highlight),
            "animations" => set_bool!(animations),
            "show_minimap" => set_bool!(show_minimap),
            "show_indent_guides" => set_bool!(show_indent_guides),
            "file_associations" => set_bool!(file_associations),
            "setup_completed" => set_bool!(setup_completed),
            "check_updates" => set_bool!(check_updates),
            "auto_update" => set_bool!(auto_update),
            "confirm_quit_with_running_terminal" => {
                set_bool!(confirm_quit_with_running_terminal)
            }
            "accent_color" => {
                if let Some(color) = normalize_accent_color(value) {
                    config.accent_color = color;
                    recognized += 1;
                }
            }
            "language" => {
                if matches!(value, "system" | "ja" | "en" | "zh-CN" | "ko") {
                    config.language = value.to_string();
                    recognized += 1;
                }
            }
            "terminal_shell" => {
                if matches!(
                    value,
                    "auto" | "pwsh" | "powershell" | "cmd" | "bash" | "zsh" | "fish"
                ) {
                    config.terminal_shell = value.to_string();
                    recognized += 1;
                }
            }
            "terminal_height" => {
                if let Ok(height) = value.parse::<f32>()
                    && height.is_finite()
                {
                    config.terminal_height = height.clamp(TERMINAL_HEIGHT_MIN, TERMINAL_HEIGHT_MAX);
                    recognized += 1;
                }
            }
            "recent_command" if !value.is_empty() => {
                if config.recent_commands.len() < RECENT_MAX {
                    config.recent_commands.push(value.to_string());
                }
                recognized += 1;
            }
            "save_encoding" if !value.is_empty() => {
                config.save_encoding = value.to_string();
                recognized += 1;
            }
            "recent" if !value.is_empty() => {
                if config.recent.len() < RECENT_MAX {
                    config.recent.push(value.to_string());
                }
                recognized += 1;
            }
            _ => {}
        }
    }
    (recognized > 0).then(|| normalize(config))
}

pub fn save(config: &Config) -> std::io::Result<()> {
    save_to(&config_dir(), config)
}

fn save_to(dir: &std::path::Path, config: &Config) -> std::io::Result<()> {
    let path = config_path_in(dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // 保存する値も正規化しておく（手編集や異常値がファイルに残らないように）。
    // シリアライズに失敗した場合は書かずにエラーを返す（空で上書きしない）。
    let normalized = normalize(config.clone());
    let text = toml::to_string_pretty(&normalized)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if text.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "設定のシリアライズ結果が空です",
        ));
    }
    // 途中で失敗しても既存の設定が壊れないよう、一時ファイルへ書いてから置き換える。
    let temp = temp_path_for(&path);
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

/// 一時ファイルのパス（プロセス内でも衝突しないよう連番を付ける）。
fn temp_path_for(path: &std::path::Path) -> std::path::PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_extension(format!("tmp.{}.{serial}", std::process::id()))
}

/// 一時ファイルへ書いてから置き換える（途中で落ちても壊れない）。
/// 空・空白のみの内容は書かない（シリアライズ失敗時の空上書き防止）。
/// 書けたら true。
fn write_text_atomic(path: &std::path::Path, text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let temp = temp_path_for(path);
    if std::fs::write(&temp, text).is_ok() {
        if std::fs::rename(&temp, path).is_ok() {
            return true;
        }
        // Windowsで既存ファイルへのrenameが失敗する場合は直接書く
        let written = std::fs::write(path, text).is_ok();
        let _ = std::fs::remove_file(&temp);
        return written;
    }
    false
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
    to_toml: impl Fn(&T) -> Option<String>,
) -> Option<T> {
    let new_toml = dir.join(format!("{name}.toml"));
    // 新側 TOML: 読めれば使う。壊れていれば退避して候補へフォールバック。
    let new_toml_broken = match read_text_file(&new_toml) {
        ReadText::Text(text) => match parse_toml(&text) {
            Some(value) => {
                note_migrated_if_legacy_remains(dir, legacy_dir, name);
                return Some(value);
            }
            None => {
                backup_broken_file(&new_toml);
                true
            }
        },
        ReadText::Missing => false,
        ReadText::Broken => {
            backup_broken_file(&new_toml);
            true
        }
    };
    // TOML が単に無く移行済みなら、旧候補を復活させない。
    if !new_toml_broken && migration_marker_path(dir, name).exists() {
        return None;
    }
    // (パス, 旧txt形式か, 新ディレクトリ側か)
    let mut candidates = vec![(dir.join(format!("{name}.txt")), true, true)];
    if legacy_dir != dir {
        candidates.push((legacy_dir.join(format!("{name}.toml")), false, false));
        candidates.push((legacy_dir.join(format!("{name}.txt")), true, false));
    }
    for (path, is_legacy_format, in_new_dir) in candidates {
        let text = match read_text_file(&path) {
            ReadText::Text(text) => text,
            ReadText::Missing => continue,
            ReadText::Broken => {
                // 新側の壊れた候補は退避して次へ（上書きで失わない）。
                // 旧ディレクトリ側は書き換えない。
                if in_new_dir {
                    backup_broken_file(&path);
                }
                continue;
            }
        };
        let parsed = if is_legacy_format {
            parse_legacy(&text)
        } else {
            parse_toml(&text)
        };
        match parsed {
            Some(value) => {
                // 移行先への書き込みが成功した場合だけマーカーを残す。
                // シリアライズ失敗時は書かず、値はメモリ上でのみ使う。
                if let Some(serialized) = to_toml(&value)
                    && write_text_atomic(&new_toml, &serialized)
                {
                    write_migration_marker(dir, name);
                }
                return Some(value);
            }
            None => {
                // 部分的にしか読めない候補は全体を退避して次を試す
                // （残りを黙って捨てて移行済みにしない）。
                if in_new_dir {
                    backup_broken_file(&path);
                }
            }
        }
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

/// セッションを TOML 化する。失敗時は None（空文字列を書いて
/// 既存セッションを消さないため、書き込み側は必ずこちらを使うこと）。
pub fn session_to_toml_checked(session: &SessionData) -> Option<String> {
    toml::to_string_pretty(session)
        .ok()
        .filter(|text| !text.trim().is_empty())
}

/// 従来互換の TOML 化。失敗時は空文字列になるので、
/// ファイルへ書く場合は [`session_to_toml_checked`] を使うこと。
pub fn session_to_toml(session: &SessionData) -> String {
    session_to_toml_checked(session).unwrap_or_default()
}

/// セッション TOML を読む。空・空白のみは壊れているものとして None。
pub fn session_from_toml(text: &str) -> Option<SessionData> {
    if text.trim().is_empty() {
        return None;
    }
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
///
/// 途中で壊れている（項目不足・数値不正・本文長オーバーフロー・
/// 末尾に余分なデータ等）場合は全体を None とし、部分的に読めた
/// タブだけを移行して残りを黙って捨てることはしない。
pub fn session_from_legacy(text: &str) -> Option<SessionData> {
    let (first, mut rest) = match text.split_once('\n') {
        Some((first, rest)) => (first, rest),
        None => (text, ""),
    };
    let active: usize = first.strip_prefix("active=")?.trim().parse().ok()?;
    let mut tabs = Vec::new();
    while !rest.is_empty() {
        let newline_at = rest.find('\n')?;
        let parts: Vec<&str> = rest[..newline_at].split('\t').collect();
        if parts.len() != 9 {
            return None;
        }
        let len: usize = parts[8].parse().ok()?;
        let body_start = newline_at + 1;
        let body_end = body_start.checked_add(len)?;
        if body_end > rest.len() || !rest.is_char_boundary(body_end) {
            return None;
        }
        let body = &rest[body_start..body_end];
        let path = unescape_legacy_field(parts[0]);
        tabs.push(SessionTabData {
            dirty_text: if len > 0 || path.is_empty() {
                Some(body.to_string())
            } else {
                None
            },
            path: if path.is_empty() { None } else { Some(path) },
            title: unescape_legacy_field(parts[1]),
            cursor_line: parts[2].parse().ok()?,
            cursor_col: parts[3].parse().ok()?,
            scroll_line: parts[4].parse().ok()?,
            scroll_col: parts[5].parse().ok()?,
            encoding: parts[6].to_string(),
            newline: parts[7].to_string(),
        });
        rest = &rest[body_end..];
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
        session_to_toml_checked,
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

/// 復旧データを TOML 化する。失敗時は None（空文字列を書いて
/// 既存の復旧データを消さないため、書き込み側は必ずこちらを使うこと）。
pub fn recovery_to_toml_checked(recovery: &RecoveryData) -> Option<String> {
    toml::to_string_pretty(recovery)
        .ok()
        .filter(|text| !text.trim().is_empty())
}

/// 従来互換の TOML 化。失敗時は空文字列になるので、
/// ファイルへ書く場合は [`recovery_to_toml_checked`] を使うこと。
pub fn recovery_to_toml(recovery: &RecoveryData) -> String {
    recovery_to_toml_checked(recovery).unwrap_or_default()
}

/// 復旧 TOML を読む。空・空白のみは壊れているものとして None。
pub fn recovery_from_toml(text: &str) -> Option<RecoveryData> {
    if text.trim().is_empty() {
        return None;
    }
    toml::from_str(text).ok()
}

/// 旧 recovery.txt 形式のパース（移行用、厳格版）。
/// タブごとに `path\tencoding\tnewline\tbyte_len\n本文`。
/// 途中で壊れている場合は全体を None とし、部分的に読めたタブだけを
/// 移行して残りの未保存本文を黙って捨てることはしない。
pub fn recovery_from_legacy_checked(text: &str) -> Option<RecoveryData> {
    let mut tabs = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let newline_at = rest.find('\n')?;
        let parts: Vec<&str> = rest[..newline_at].split('\t').collect();
        if parts.len() != 4 {
            return None;
        }
        let len: usize = parts[3].parse().ok()?;
        let body_start = newline_at + 1;
        let body_end = body_start.checked_add(len)?;
        if body_end > rest.len() || !rest.is_char_boundary(body_end) {
            return None;
        }
        tabs.push(RecoveryTabData {
            path: if parts[0].is_empty() {
                None
            } else {
                Some(parts[0].to_string())
            },
            encoding: parts[1].to_string(),
            newline: parts[2].to_string(),
            text: rest[body_start..body_end].to_string(),
        });
        rest = &rest[body_end..];
    }
    Some(RecoveryData { tabs })
}

/// 旧 recovery.txt 形式のパース（従来互換のベストエフォート版）。
/// 壊れている場合は空の復旧データを返す。移行判定には
/// [`recovery_from_legacy_checked`] を使うこと。
pub fn recovery_from_legacy(text: &str) -> RecoveryData {
    recovery_from_legacy_checked(text).unwrap_or_default()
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
            let recovery = recovery_from_legacy_checked(text)?;
            (!recovery.tabs.is_empty()).then_some(recovery)
        },
        recovery_to_toml_checked,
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
    // 新側 recovery.toml があれば（壊れていてもフォールバックで読める
    // 可能性があるため）復旧ありとみなす。
    if dir.join("recovery.toml").exists() {
        return true;
    }
    // 移行済みで新側 TOML が無い場合、残っている旧候補は亡霊なので
    // 復旧提案をしない（load_recovery も None を返す）。
    if migration_marker_path(dir, "recovery").exists() {
        return false;
    }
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
    // 将来また旧形式の復旧ファイルが現れた場合に移行できるよう、
    // 消費・破棄時には移行済みマーカーも消す。
    let _ = std::fs::remove_file(migration_marker_path(dir, "recovery"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_fields_round_trip_and_normalize() {
        // 既定は更新確認ON・Changelog表示待ちなし
        let default = Config::default();
        assert!(default.check_updates);
        assert!(default.auto_update);
        assert!(default.pending_changelog_version.is_empty());
        // キーが無い既存設定でも既定値になる
        let loaded: Config = toml::from_str("dark = true\n").unwrap();
        assert!(loaded.check_updates);
        assert!(loaded.auto_update);
        // 表示待ちフラグとノートは保存・復元できる
        let config = Config {
            check_updates: false,
            auto_update: false,
            pending_changelog_version: "0.2.0".to_string(),
            pending_changelog_notes: "## v0.2.0\n- 変更点".to_string(),
            ..Config::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(normalize(loaded), config);
        // バージョンが空ならノートも消える（表示待ちでないのに残さない）
        let orphan = Config {
            pending_changelog_notes: "notes".to_string(),
            ..Config::default()
        };
        assert!(normalize(orphan).pending_changelog_notes.is_empty());
    }

    #[test]
    fn window_state_round_trip_and_defaults() {
        // 初回（キー無し）は最大化で起動する
        let loaded: Config = toml::from_str("dark = true\n").unwrap();
        assert!(loaded.window.maximized);
        assert_eq!(loaded.window.width, 1000.0);
        assert_eq!(loaded.window.x, None);
        // 最大化＋通常サイズ・位置は [window] として保存・復元できる
        let config = Config {
            window: WindowState {
                x: Some(120.0),
                y: Some(80.0),
                width: 1280.0,
                height: 800.0,
                maximized: true,
            },
            ..Config::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("[window]"), "{text}");
        let loaded: Config = toml::from_str(&text).unwrap();
        assert_eq!(normalize(loaded), config);
        // 最大化解除状態も保持する
        let config = Config {
            window: WindowState {
                maximized: false,
                ..WindowState::default()
            },
            ..Config::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        let loaded: Config = toml::from_str(&text).unwrap();
        assert!(!normalize(loaded).window.maximized);
        // 異常値は既定・範囲内へ丸める（位置は中央配置に戻す）
        let broken = Config {
            window: WindowState {
                x: Some(f32::NAN),
                y: Some(10.0),
                width: 10.0,
                height: f32::INFINITY,
                maximized: false,
            },
            ..Config::default()
        };
        let normalized = normalize(broken);
        assert_eq!(normalized.window.x, None);
        assert_eq!(normalized.window.y, None);
        assert_eq!(normalized.window.width, WINDOW_WIDTH_MIN);
        assert_eq!(normalized.window.height, WindowState::default().height);
    }

    #[test]
    fn toml_round_trip() {
        let mut config = Config {
            dark: false,
            accent_color: "#7c3aed".to_string(),
            font_size: 16.0,
            language: "en".to_string(),
            terminal_shell: "pwsh".to_string(),
            terminal_height: 320.0,
            confirm_quit_with_running_terminal: false,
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
        // 後から追加されたキーが無い既存設定でも既定ONになる
        assert!(loaded.show_indent_guides);
        // 終了確認キーも既存設定では既定ON
        assert!(loaded.confirm_quit_with_running_terminal);
        // アクセント色キーが無い既存設定は既定の青
        assert_eq!(loaded.accent_color, "blue");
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
    fn setup_completed_first_run_detection() {
        // 設定ファイルが無ければ初回起動（ウィザード表示）
        let (dir, legacy_dir) = migration_dirs("setup-fresh");
        assert!(!load_from(&dir, &legacy_dir).setup_completed);
        remove_migration_dirs(&dir);

        // キーが無い既存 config.toml は既存ユーザー（表示しない）
        let (dir, legacy_dir) = migration_dirs("setup-existing");
        std::fs::write(dir.join("config.toml"), "dark = false\n").unwrap();
        assert!(load_from(&dir, &legacy_dir).setup_completed);
        remove_migration_dirs(&dir);

        // 明示的に false なら未完了（ウィザード表示中に保存された状態）
        let (dir, legacy_dir) = migration_dirs("setup-incomplete");
        std::fs::write(dir.join("config.toml"), "setup_completed = false\n").unwrap();
        assert!(!load_from(&dir, &legacy_dir).setup_completed);
        // true なら完了
        std::fs::write(dir.join("config.toml"), "setup_completed = true\n").unwrap();
        assert!(load_from(&dir, &legacy_dir).setup_completed);
        remove_migration_dirs(&dir);

        // 旧 config.txt からの移行は完了扱いで、移行先にも true が書かれる
        let (dir, legacy_dir) = migration_dirs("setup-legacy-txt");
        std::fs::write(dir.join("config.txt"), "dark=false\n").unwrap();
        assert!(load_from(&dir, &legacy_dir).setup_completed);
        let saved = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(saved.contains("setup_completed = true"), "{saved}");
        remove_migration_dirs(&dir);

        // 旧 SagamiNote ディレクトリからの移行も完了扱い
        let (dir, legacy_dir) = migration_dirs("setup-legacy-dir");
        std::fs::write(legacy_dir.join("config.toml"), "dark = false\n").unwrap();
        assert!(load_from(&dir, &legacy_dir).setup_completed);
        remove_migration_dirs(&dir);
    }

    #[test]
    fn accent_color_normalize_and_legacy() {
        // プリセットID（大文字小文字・前後空白は吸収）
        assert_eq!(normalize_accent_color(" Blue "), Some("blue".to_string()));
        assert_eq!(normalize_accent_color("teal"), Some("teal".to_string()));
        // カスタム色は #rrggbb 小文字にそろう（短縮形・#無しも可）
        assert_eq!(
            normalize_accent_color("#7C3AED"),
            Some("#7c3aed".to_string())
        );
        assert_eq!(normalize_accent_color("f0a"), Some("#ff00aa".to_string()));
        assert_eq!(parse_accent_hex("#ff00aa"), Some(0xff00aa));
        // 不正値は None（normalize では既定の青に戻る）
        for invalid in ["", "red", "#12345", "#gggggg", "#1234567", "blue-ish"] {
            assert_eq!(normalize_accent_color(invalid), None, "{invalid}");
        }
        let config = normalize(Config {
            accent_color: "not-a-color".to_string(),
            ..Config::default()
        });
        assert_eq!(config.accent_color, "blue");
        // 旧 config.txt でも accent_color を読める（不正値は既定のまま）
        let legacy = parse_legacy_config_txt("dark=false\naccent_color=#F0A35E\n").unwrap();
        assert_eq!(legacy.accent_color, "#f0a35e");
        let legacy = parse_legacy_config_txt("dark=false\naccent_color=purple\n").unwrap();
        assert_eq!(legacy.accent_color, "purple");
        let legacy = parse_legacy_config_txt("dark=false\naccent_color=zzz\n").unwrap();
        assert_eq!(legacy.accent_color, "blue");
    }

    #[test]
    fn normalize_clamps_and_fixes() {
        let config = normalize(Config {
            panel_width: 9999.0,
            language: "xx".to_string(),
            font_size: f32::NAN,
            terminal_shell: "tcsh".to_string(),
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
        assert!(session_from_toml("").is_none()); // 空は壊れている扱い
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
        let saved = read_config_toml(&dir.join("config.toml"), false).0.unwrap();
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
    #[test]
    fn empty_and_non_utf8_config_fall_back_and_back_up() {
        // 空の config.toml が旧候補を遮蔽しない
        let (dir, legacy_dir) = migration_dirs("config-empty");
        std::fs::write(dir.join("config.toml"), "  \n").unwrap();
        std::fs::write(legacy_dir.join("config.txt"), "dark=false\nfont_size=18\n").unwrap();
        let config = load_from(&dir, &legacy_dir);
        assert!(!config.dark);
        assert_eq!(config.font_size, 18.0);
        assert!(dir.join("config.toml.bak").exists());
        remove_migration_dirs(&dir);

        // 非 UTF-8 の config.toml は退避してからフォールバックし、
        // 元のバイト列が上書きで失われない
        let (dir, legacy_dir) = migration_dirs("config-nonutf8");
        let broken = [0x82, 0xB1, 0x82, 0xF1, 0xFF, 0xFE];
        std::fs::write(dir.join("config.toml"), broken).unwrap();
        std::fs::write(legacy_dir.join("config.toml"), "dark = false\n").unwrap();
        let config = load_from(&dir, &legacy_dir);
        assert!(!config.dark);
        assert_eq!(std::fs::read(dir.join("config.toml.bak")).unwrap(), broken);
        remove_migration_dirs(&dir);
    }

    #[test]
    fn backup_does_not_overwrite_existing_bak() {
        let (dir, legacy_dir) = migration_dirs("config-bak-keep");
        std::fs::write(dir.join("config.toml.bak"), "previous backup").unwrap();
        std::fs::write(dir.join("config.toml"), "dark = [broken").unwrap();
        let _ = load_from(&dir, &legacy_dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml.bak")).unwrap(),
            "previous backup"
        );
        assert!(dir.join("config.toml.bak.1").exists());
        remove_migration_dirs(&dir);
    }

    #[test]
    fn empty_session_toml_falls_back_to_legacy() {
        let (dir, legacy_dir) = migration_dirs("session-empty");
        std::fs::write(dir.join("session.toml"), "").unwrap();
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
        assert_eq!(loaded.tabs[0].dirty_text.as_deref(), Some(body));
        assert!(dir.join("session.toml.bak").exists());
        remove_migration_dirs(&dir);
    }

    #[test]
    fn migrated_legacy_does_not_resurrect_after_toml_deleted() {
        // config: 移行後に config.toml を消しても旧 txt は復活しない
        let (dir, legacy_dir) = migration_dirs("config-ghost");
        std::fs::write(dir.join("config.txt"), "dark=false\n").unwrap();
        assert!(!load_from(&dir, &legacy_dir).dark);
        assert!(dir.join("config.migrated").exists());
        std::fs::remove_file(dir.join("config.toml")).unwrap();
        assert_eq!(load_from(&dir, &legacy_dir), Config::default());
        // マーカーも消せば再移行される
        std::fs::remove_file(dir.join("config.migrated")).unwrap();
        assert!(!load_from(&dir, &legacy_dir).dark);
        remove_migration_dirs(&dir);

        // session: 同様に亡霊復活しない
        let (dir, legacy_dir) = migration_dirs("session-ghost");
        let body = "メモ";
        std::fs::write(
            dir.join("session.txt"),
            format!(
                "active=0\n\t無題 1\t0\t0\t0\t0\tUTF-8\tLF\t{}\n{body}",
                body.len()
            ),
        )
        .unwrap();
        assert!(load_session_from(&dir, &legacy_dir).is_some());
        std::fs::remove_file(dir.join("session.toml")).unwrap();
        assert_eq!(load_session_from(&dir, &legacy_dir), None);
        remove_migration_dirs(&dir);
    }

    #[test]
    fn legacy_parsers_reject_partial_and_overflow() {
        // 2 タブ目が壊れている session.txt は全体を無効にする
        let partial = concat!(
            "active=0\n",
            "\t無題 1\t0\t0\t0\t0\tUTF-8\tLF\t3\nabc",
            "broken-header-without-tabs\n",
        );
        assert!(session_from_legacy(partial).is_none());
        // 本文長のオーバーフロー
        let overflow = format!(
            "active=0\n\t無題 1\t0\t0\t0\t0\tUTF-8\tLF\t{}\nabc",
            usize::MAX
        );
        assert!(session_from_legacy(&overflow).is_none());
        // 数値項目が壊れている
        assert!(session_from_legacy("active=0\n\t無題 1\tx\t0\t0\t0\tUTF-8\tLF\t0\n").is_none());
        // 末尾の余分なデータ
        assert!(session_from_legacy("active=0\ntrailing").is_none());

        // recovery も同様（部分受理で残りを捨てない）
        let partial = "D:\\a.txt\tUTF-8\tLF\t3\nabcbroken\n";
        assert!(recovery_from_legacy_checked(partial).is_none());
        let overflow = format!("\tUTF-8\tLF\t{}\nabc", usize::MAX);
        assert!(recovery_from_legacy_checked(&overflow).is_none());
        assert!(recovery_from_legacy_checked("\tUTF-8\tLF\t3\nabc").is_some());

        // config.txt: 認識項目ゼロ・不正な真偽値は移行しない
        assert!(parse_legacy_config_txt("garbage\nfoo=bar\n").is_none());
        assert!(parse_legacy_config_txt("dark=yes\n").is_none());
        let config = parse_legacy_config_txt("dark=false\nunknown_key=1\n").unwrap();
        assert!(!config.dark);
    }

    #[test]
    fn broken_legacy_txt_is_backed_up_and_falls_back() {
        let (dir, legacy_dir) = migration_dirs("session-broken-txt");
        std::fs::write(dir.join("session.txt"), "active=0\nbroken\n").unwrap();
        let body = "旧側メモ";
        std::fs::write(
            legacy_dir.join("session.txt"),
            format!(
                "active=0\n\t無題 1\t0\t0\t0\t0\tUTF-8\tLF\t{}\n{body}",
                body.len()
            ),
        )
        .unwrap();
        let loaded = load_session_from(&dir, &legacy_dir).unwrap();
        assert_eq!(loaded.tabs[0].dirty_text.as_deref(), Some(body));
        assert!(dir.join("session.txt.bak").exists());
        remove_migration_dirs(&dir);
    }

    #[test]
    fn normalize_font_size_and_save_encoding() {
        let config = normalize(Config {
            font_size: 1000.0,
            save_encoding: "SJIS".to_string(),
            autosave_secs: 0,
            ..Config::default()
        });
        assert_eq!(config.font_size, FONT_SIZE_MAX);
        assert_eq!(config.save_encoding, "shift_jis");
        assert_eq!(config.autosave_secs, AUTOSAVE_SECS_MIN);

        let config = normalize(Config {
            font_size: 1.0,
            save_encoding: "euc-jp".to_string(),
            autosave_secs: u64::MAX,
            ..Config::default()
        });
        assert_eq!(config.font_size, FONT_SIZE_MIN);
        // 新規保存用として不正な文字コードは UTF-8 に戻す
        assert_eq!(config.save_encoding, "utf-8");
        assert_eq!(config.autosave_secs, AUTOSAVE_SECS_MAX);
    }

    #[test]
    fn checked_serializers_and_empty_toml() {
        assert!(session_to_toml_checked(&SessionData::default()).is_some());
        assert!(recovery_to_toml_checked(&RecoveryData::default()).is_some());
        assert!(session_from_toml("  \n").is_none());
        assert!(recovery_from_toml("").is_none());
        // 空内容の書き込みは行わない
        let (dir, _legacy_dir) = migration_dirs("write-empty");
        let path = dir.join("session.toml");
        assert!(!write_text_atomic(&path, ""));
        assert!(!path.exists());
        remove_migration_dirs(&dir);
    }
}
