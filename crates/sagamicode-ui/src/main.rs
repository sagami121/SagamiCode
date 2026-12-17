#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! SagamiCode — git連動のメモ帳／軽量コードエディタ。Rust + GPUI、自前UI。

mod accent;
mod anim;
mod branch_ui;
mod explorer;
mod file_assoc;
mod file_dialog;
mod github_ui;
mod image_tab;
mod line_input;
mod minimap;
mod palette;
mod preview;
mod project;
mod scrollbar;
mod setup_ui;
mod split;
mod stash_ui;
mod terminal_panel;
mod titlebar;
mod tooltip;
mod translations;
mod ui;
mod update_ui;

use sagamicode_config as config;
use sagamicode_core::width::{
    active_indent_guide, adjusted_scroll_col, char_display_width, char_width_px,
    char_width_px_measured, col_for_text_width_px, detect_indent_unit, display_width,
    indent_guide_positions, leading_indent_units, text_width_px_up_to, wrap_segment_count,
    wrap_segment_for_col, wrap_segments_from,
};
use sagamicode_core::{editor, textio};
use sagamicode_git as git;
use sagamicode_md as markdown;

use config::Config;
use editor::{Buffer, Pos};
use git::DiffKind;
#[cfg(not(windows))]
use gpui::PathPromptOptions;
use gpui::{
    App, AppContext, Application, AssetSource, Bounds, Context, ElementInputHandler,
    EntityInputHandler, ExternalPaths, FocusHandle, Font, FontFallbacks, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, ScrollDelta, ScrollWheelEvent, SharedString, Styled, StyledText, TextRun,
    TitlebarOptions, UTF16Selection, UnderlineStyle, Window, WindowBounds, WindowControlArea,
    WindowDecorations, WindowOptions, canvas, div, point, prelude::*, px, rgb, size, svg,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use textio::{Encoding, Newline};
use translations::{apply_language_pref, format_commit_date, localize_git_message, t, tf};

// ---------- アイコン（SVG） ----------
//
// GPUIの `svg()` 要素で描画する。表示サイズ × ウィンドウのDPIスケール
// × 2倍（SMOOTH_SVG_SCALE_FACTOR）でラスタライズされるので、
// 11pxの小さいアイコンでも、24pxを150%表示で拡大してもぼやけない。
//
// 以前は `img(Image::from_bytes(ImageFormat::Svg, ..))` 方式だったが、
// これはSVGの固有サイズ（24x24）で1回だけラスタライズした画像を
// 拡大縮小して貼るため、DPIスケーリングや非整数倍の表示サイズで
// 輪郭が汚くなっていた（SagamiArchive / SagamiKyoshinViewも同じ方式）。
//
// `svg()` 要素はアルファマスクとして描かれ、色は text_color で決まる。
// そのためSVG側の色指定（fill / stroke の白）は色としては使われず、
// 形だけが使われる。fill注入（colorize）は不要になった。

/// Material Symbols アイコン（assets/icons/*.svg、Apache-2.0）と
/// 自作の線画アイコン（branch / check 等）。
const ICONS: &[(&str, &[u8])] = &[
    ("close", include_bytes!("../assets/icons/close.svg")),
    ("remove", include_bytes!("../assets/icons/remove.svg")),
    (
        "crop_square",
        include_bytes!("../assets/icons/crop_square.svg"),
    ),
    (
        "filter_none",
        include_bytes!("../assets/icons/filter_none.svg"),
    ),
    ("settings", include_bytes!("../assets/icons/settings.svg")),
    ("search", include_bytes!("../assets/icons/search.svg")),
    ("history", include_bytes!("../assets/icons/history.svg")),
    (
        "folder_open",
        include_bytes!("../assets/icons/folder_open.svg"),
    ),
    (
        "description",
        include_bytes!("../assets/icons/description.svg"),
    ),
    ("tune", include_bytes!("../assets/icons/tune.svg")),
    ("info", include_bytes!("../assets/icons/info.svg")),
    (
        "check_circle",
        include_bytes!("../assets/icons/check_circle.svg"),
    ),
    ("add", include_bytes!("../assets/icons/add.svg")),
    ("edit", include_bytes!("../assets/icons/edit.svg")),
    ("delete", include_bytes!("../assets/icons/delete.svg")),
    ("north", include_bytes!("../assets/icons/north.svg")),
    ("south", include_bytes!("../assets/icons/south.svg")),
    ("save", include_bytes!("../assets/icons/save.svg")),
    ("note_add", include_bytes!("../assets/icons/note_add.svg")),
    (
        "find_replace",
        include_bytes!("../assets/icons/find_replace.svg"),
    ),
    ("wrap_text", include_bytes!("../assets/icons/wrap_text.svg")),
    ("dark_mode", include_bytes!("../assets/icons/dark_mode.svg")),
    (
        "text_fields",
        include_bytes!("../assets/icons/text_fields.svg"),
    ),
    ("sync", include_bytes!("../assets/icons/sync.svg")),
    ("branch", include_bytes!("../assets/icons/branch.svg")),
    ("check", include_bytes!("../assets/icons/check.svg")),
    (
        "chevron_down",
        include_bytes!("../assets/icons/chevron_down.svg"),
    ),
    ("refresh", include_bytes!("../assets/icons/refresh.svg")),
    (
        "unfold_less",
        include_bytes!("../assets/icons/unfold_less.svg"),
    ),
    ("undo", include_bytes!("../assets/icons/undo.svg")),
    ("diff", include_bytes!("../assets/icons/diff.svg")),
    ("folder", include_bytes!("../assets/icons/folder.svg")),
    ("language", include_bytes!("../assets/icons/language.svg")),
    (
        "chevron_right",
        include_bytes!("../assets/icons/chevron_right.svg"),
    ),
    (
        "visibility",
        include_bytes!("../assets/icons/visibility.svg"),
    ),
    (
        "split_screen",
        include_bytes!("../assets/icons/split_screen.svg"),
    ),
    // GitHubアラート（Markdownプレビュー）用
    ("lightbulb", include_bytes!("../assets/icons/lightbulb.svg")),
    ("warning", include_bytes!("../assets/icons/warning.svg")),
    (
        "chat_alert",
        include_bytes!("../assets/icons/chat_alert.svg"),
    ),
    (
        "octagon_alert",
        include_bytes!("../assets/icons/octagon_alert.svg"),
    ),
    ("terminal", include_bytes!("../assets/icons/terminal.svg")),
];

/// 埋め込みアイコンSVGを `icons/<名前>.svg` としてGPUIに渡す。
struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let name = path
            .strip_prefix("icons/")
            .and_then(|rest| rest.strip_suffix(".svg"));
        Ok(name
            .and_then(|name| ICONS.iter().find(|(key, _)| *key == name))
            .map(|(_, bytes)| std::borrow::Cow::Borrowed(*bytes)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .map(|(name, _)| SharedString::from(format!("icons/{name}.svg")))
            .collect())
    }
}

/// パネル境界のドラッグハンドルの当たり判定幅（px）。
const PANEL_HANDLE_WIDTH: f32 = 6.0;

/// パネル境界ドラッグ中の状態。
struct PanelDrag {
    /// ドラッグ開始時のマウスX座標（px）
    start_x: f32,
    /// ドラッグ開始時のパネル幅（px）
    start_width: f32,
    /// 右側パネル（履歴）ではドラッグ方向と幅の増減が逆になる
    invert: bool,
}

/// タブのドラッグ並び替え状態。
struct TabDrag {
    /// ドラッグ中タブの安定ID（ドラッグ中にタブが閉じられた場合の照合用）
    id: u64,
    /// ドラッグ中タブの所属ペイン（並び替えはペイン内だけ）
    pane: usize,
    /// そのペインのタブバーの左端X（ウィンドウ座標。マウス位置を
    /// タブバー内の相対座標へ直すため）
    bar_left: f32,
    /// ドラッグ中タブの現在のindex（並び替えのたびに更新される）
    index: usize,
    /// マウスダウン位置（px）
    start_x: f32,
    /// 現在のマウス位置（px）
    current_x: f32,
    /// タブ左端から掴んだ位置までの距離（px）
    grab_offset: f32,
    /// 移動量しきい値を超えてドラッグとして確定したか
    active: bool,
}

fn icon(name: &str, light: bool, size_px: f32) -> impl IntoElement {
    icon_colored(name, if light { 0x1b1b1b } else { 0xffffff }, size_px)
}

/// 色を指定してアイコンを描く（.gitignore対象の灰色表示など）。
fn icon_colored(name: &str, color: u32, size_px: f32) -> impl IntoElement {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(rgb(color))
}

// ---------- エディタフォント ----------
//
// 英語（半角）はConsolas、日本語（全角）はメイリオ。どちらもWindows標準
// フォントなので同梱しない。GPUIのフォールバックで、Consolasにない
// グリフ（日本語等）はメイリオで描かれる。非Windowsでは等幅＋日本語
// フォントの組み合わせに落とす。タブ・メニュー等のUIは対象外。

/// エディタ本文（プレビュー・差分表示含む）のフォント。
pub(crate) fn editor_font() -> Font {
    #[cfg(target_os = "windows")]
    let (family, fallbacks) = (
        "Consolas",
        vec!["Meiryo", "Microsoft YaHei", "Malgun Gothic", "Courier New"],
    );
    #[cfg(target_os = "macos")]
    let (family, fallbacks) = (
        "Menlo",
        vec!["Hiragino Sans", "PingFang SC", "Apple SD Gothic Neo"],
    );
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let (family, fallbacks) = (
        "DejaVu Sans Mono",
        vec![
            "Noto Sans CJK JP",
            "Noto Sans CJK SC",
            "Noto Sans CJK KR",
            "monospace",
        ],
    );
    let mut font = gpui::font(family);
    font.fallbacks = Some(FontFallbacks::from_fonts(
        fallbacks.into_iter().map(str::to_string).collect(),
    ));
    font
}

#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    /// 下段タブバーの背景
    tab_bar: u32,
    /// 非アクティブタブの背景
    tab_inactive: u32,
    /// 編集領域（アクティブタブと同色でつながって見せる）
    editor: u32,
    /// 上段（メニューバー＋タイトルバー）背景
    menu_bar: u32,
    /// ドロップダウンメニュー背景
    menu: u32,
    /// ソース管理パネル背景
    panel: u32,
    /// 入力欄背景
    input: u32,
    /// 主要ボタン（コミット・ログイン・次へ等）の背景。
    /// accent（カーソル・リンク用）より落とした落ち着いた青で、
    /// 白文字とのコントラストを確保する
    button: u32,
    /// 主要ボタンのホバー背景（少しだけ明るく）
    button_hover: u32,
    surface: u32,
    card: u32,
    hover: u32,
    text: u32,
    muted: u32,
    /// .gitignore対象のファイル／フォルダ（エクスプローラーで灰色表示）
    ignored: u32,
    accent: u32,
    border: u32,
    selection: u32,
    gutter: u32,
    /// インデントガイド（縦線）
    indent_guide: u32,
    /// カーソル行が属するブロックのインデントガイド（少し濃い）
    indent_guide_active: u32,
}

impl Palette {
    /// アクセント色（プリセットID or `#rrggbb`）を反映したパレット。
    /// accent / button / button_hover / selection がアクセント系で、
    /// ボタン・選択・カーソル・バッジ・トグル・チップ等はすべて
    /// この4色経由なので、ここを差し替えるだけで全体に反映される。
    fn for_dark_accent(dark: bool, accent_color: &str) -> Self {
        let mut palette = Self::base_for_dark(dark);
        let colors = accent::colors_for(accent_color, dark);
        palette.accent = colors.accent;
        palette.button = colors.button;
        palette.button_hover = colors.button_hover;
        // 既定の青は従来の選択色をそのまま使う（見た目を変えない）。
        // 他の色はエディタ背景にアクセントを混ぜて選択色を作る
        if accent_color != "blue"
            && (accent::preset(accent_color).is_some()
                || config::parse_accent_hex(accent_color).is_some())
        {
            palette.selection = if dark {
                anim::blend_rgb(palette.editor, colors.button, 0.62)
            } else {
                anim::blend_rgb(palette.editor, colors.accent, 0.20)
            };
        }
        palette
    }

    fn base_for_dark(dark: bool) -> Self {
        if dark {
            Self {
                bg: 0x202020,
                tab_bar: 0x1a1a1a,
                tab_inactive: 0x222222,
                editor: 0x272727,
                menu_bar: 0x272727,
                menu: 0x2b2b2b,
                panel: 0x232323,
                input: 0x1e1e1e,
                button: 0x2a72ac,
                button_hover: 0x3583c2,
                surface: 0x2b2b2b,
                card: 0x2d2d2d,
                hover: 0x3a3a3a,
                text: 0xf0f0f0,
                muted: 0x9d9d9d,
                ignored: 0x6f6f6f,
                accent: 0x4cc2ff,
                border: 0x3d3d3d,
                selection: 0x264f78,
                gutter: 0x6e6e6e,
                indent_guide: 0x404040,
                indent_guide_active: 0x707070,
            }
        } else {
            Self {
                bg: 0xf3f3f3,
                tab_bar: 0xe6e6e6,
                tab_inactive: 0xefefef,
                editor: 0xffffff,
                menu_bar: 0xffffff,
                menu: 0xffffff,
                panel: 0xf3f3f3,
                input: 0xffffff,
                button: 0x1f6fb8,
                button_hover: 0x2a7cc4,
                surface: 0xffffff,
                card: 0xffffff,
                hover: 0xe9e9e9,
                text: 0x1b1b1b,
                muted: 0x605e5c,
                ignored: 0xa19f9d,
                accent: 0x0067c0,
                border: 0xe0e0e0,
                selection: 0xcce8ff,
                gutter: 0x9a9a9a,
                indent_guide: 0xe3e3e3,
                indent_guide_active: 0xa8a8a8,
            }
        }
    }
}

/// git状態の表示用スナップショット。
#[derive(Clone)]
struct GitState {
    branch: String,
    dirty: bool,
    untracked: bool,
}

/// Markdown表示モード。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum MdMode {
    #[default]
    Edit,
    Preview,
    Split,
}

/// タブ1枚分。
struct Tab {
    /// 並び替え・要素ID用の安定ID（indexは並び替えで変わるため）。
    id: u64,
    /// 作成時刻（出現アニメーションを新規タブだけに限定するため。
    /// ドラッグで要素が付け替わっても再生しない）
    born: Instant,
    buffer: Buffer,
    path: Option<PathBuf>,
    title: String,
    /// 無題タブの番号（表示名は現在の言語で組み立てる。ファイルタブは None）
    untitled_number: Option<usize>,
    encoding: Encoding,
    newline: Newline,
    dirty: bool,
    scroll_line: usize,
    scroll_col: usize,
    /// 折り返し表示で scroll_line 内の何番目の視覚行から表示するか
    scroll_sub: usize,
    git: Option<GitState>,
    diff: HashMap<usize, DiffKind>,
    /// ファイルをバックグラウンドで読み込み中か（プレースホルダタブ）
    loading: bool,
    /// 非同期git取得の世代番号（古い結果を捨てるため）
    git_seq: u64,
    /// Markdown表示モード（.mdファイルのみ意味を持つ）
    md_mode: MdMode,
    /// 最後に把握したディスク上の状態（更新時刻・サイズ）。
    /// 外部変更検知の基準。自分の保存でも更新する。
    disk_stamp: Option<(std::time::SystemTime, u64)>,
    /// 外部変更ダイアログで「保持」を選んだ時点のディスク状態
    /// （同じ変更で繰り返し聞かないため）
    external_ack_stamp: Option<(std::time::SystemTime, u64)>,
    /// 削除通知を済ませたか（繰り返し通知しない）
    deleted_notified: bool,
    /// 外部変更による再読込の世代番号
    reload_seq: u64,
    /// 外部変更による再読込を実行中か（多重起動・読み込み中編集の防止）
    reloading: bool,
    /// UTF-8 BOM付きで開いたか（保存時にBOMを保持する）
    has_bom: bool,
    /// 最後に把握したディスク内容のハッシュ（touchだけの変更を弾く）
    disk_hash: Option<u64>,
    /// diffタブならその状態（読み取り専用、pathはNone）
    diff_tab: Option<DiffTabState>,
    /// 画像プレビュータブならその状態（読み取り専用、bufferは空のまま）
    image_tab: Option<image_tab::ImageTabState>,
    /// 所属ペイン（0=左、1=右）。分割していないときは全タブ0。
    pane: usize,
    /// 同一文書の複製タブ同士を結ぶID（分割で複製したタブは元の値を共有し、
    /// 編集・保存を同期する）。0は未採番で、normalize_panes が tab id を入れる。
    sync_id: u64,
    /// 同期済みのバッファ個体IDと版番号（他ペインの複製へ伝播済みの状態）。
    /// 0は未初期化。
    synced_buffer_id: u64,
    synced_version: u64,
}

/// ファイルを開くときの復元オプション（セッション復元用）。
#[derive(Clone, Default)]
struct OpenOpts {
    cursor: Pos,
    scroll_line: usize,
    scroll_col: usize,
    /// 未保存内容（あればファイル内容の代わりにこれを表示し dirty にする）
    dirty_text: Option<String>,
    encoding: Option<Encoding>,
    newline: Option<Newline>,
}

/// タブの安定ID採番（プロセス内で単調増加）。
fn next_tab_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Tab {
    fn new_untitled(number: usize, encoding: Encoding) -> Self {
        Self {
            id: next_tab_id(),
            born: Instant::now(),
            buffer: Buffer::new(),
            path: None,
            title: tf("common.untitled", &[("number", &number.to_string())]),
            untitled_number: Some(number),
            encoding,
            newline: Newline::Lf,
            dirty: false,
            scroll_line: 0,
            scroll_col: 0,
            scroll_sub: 0,
            git: None,
            diff: HashMap::new(),
            loading: false,
            git_seq: 0,
            md_mode: MdMode::Edit,
            disk_stamp: None,
            external_ack_stamp: None,
            deleted_notified: false,
            reload_seq: 0,
            reloading: false,
            has_bom: false,
            disk_hash: None,
            diff_tab: None,
            image_tab: None,
            pane: 0,
            sync_id: 0,
            synced_buffer_id: 0,
            synced_version: 0,
        }
    }

    /// 表示用タイトル（無題タブは現在の言語で組み立てるので、
    /// 言語を切り替えると既存タブの名前も追従する）。
    fn display_title(&self) -> String {
        if let Some(diff) = &self.diff_tab {
            let name = diff
                .rel_path
                .rsplit('/')
                .next()
                .unwrap_or(&diff.rel_path)
                .to_string();
            return tf(
                if diff.staged {
                    "diff.tab_title_staged"
                } else {
                    "diff.tab_title"
                },
                &[("name", &name)],
            );
        }
        if let Some(number) = self.untitled_number {
            return tf("common.untitled", &[("number", &number.to_string())]);
        }
        // クラッシュ復旧で作られた「復旧したメモ」タブも言語に追従させる
        if self.path.is_none()
            && sagamicode_i18n::Language::ALL.iter().any(|lang| {
                translations::lookup_in(*lang, "msg.recovered_note") == Some(&self.title)
            })
        {
            return t("msg.recovered_note").to_string();
        }
        self.title.clone()
    }

    fn is_diff(&self) -> bool {
        self.diff_tab.is_some()
    }

    fn is_image(&self) -> bool {
        self.image_tab.is_some()
    }

    /// 読み取り専用タブか（diff／画像プレビュー）。
    fn is_readonly(&self) -> bool {
        self.is_diff() || self.is_image()
    }

    /// Markdownファイルか（拡張子判定）。
    fn is_markdown(&self) -> bool {
        self.path
            .as_ref()
            .and_then(|p| p.extension())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusTarget {
    Editor,
    Search,
    Replace,
    /// ソース管理パネルのコミットメッセージ欄
    Commit,
    /// エクスプローラーの名前入力欄（新規作成・名前変更）
    ExplorerInput,
    /// コマンドパレット／ファイル検索の入力欄
    Palette,
    /// ターミナルパネル（キー入力はシェルへ送る）
    Terminal,
    /// 「新しいプロジェクトを作成」ダイアログの名前入力欄
    NewProject,
    /// ブランチダイアログの新規ブランチ名入力欄
    BranchName,
    /// ソース管理パネルのスタッシュメッセージ欄
    StashMessage,
    /// 設定／セットアップのアクセント色カスタム入力欄（#RRGGBB）
    AccentColor,
    /// 設定画面の検索欄
    SettingsSearch,
}

/// メニューバーのメニュー種別。
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    File,
    Edit,
    View,
    /// 上部バーのGitHubアカウントボタンから開く小メニュー
    Github,
}

/// メニュー項目の動作。
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    NewTab,
    NewProject,
    Open,
    Save,
    SaveAs,
    Recent,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
    Find,
    Replace,
    DuplicateLines,
    MoveLineUp,
    MoveLineDown,
    ToggleComment,
    DeleteLines,
    InsertLineBelow,
    InsertLineAbove,
    ToggleLineNumbers,
    ToggleWordWrap,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleDark,
    ToggleSourceControl,
    ToggleExplorer,
    MdEdit,
    MdPreview,
    MdSplit,
    FileHistory,
    Settings,
    ToggleHighlight,
    ToggleAnimations,
    ToggleMinimap,
    ToggleIndentGuides,
    ToggleTerminal,
    NewTerminal,
    /// 現在のタブを反対側のペインへ複製（分割）
    SplitEditor,
    FocusLeftPane,
    FocusRightPane,
    MoveTabToOtherPane,
    CloseSplit,
    CommandPalette,
    FilePalette,
    GithubGist,
    GithubIssues,
    GithubSettings,
    GithubLogout,
    /// 言語切替（設定値: "system" / "ja" / "en" / "zh-CN" / "ko"）
    SetLanguage(&'static str),
}

/// ソース管理パネルの表示用スナップショット。
#[derive(Clone)]
struct ScmState {
    status: git::RepoStatus,
    log: Vec<git::LogEntry>,
    log_error: Option<String>,
    /// スタッシュ一覧（新しい順）
    stashes: Vec<git::StashEntry>,
    /// スタッシュ一覧の取得失敗（パネル内表示用）
    stash_list_error: Option<String>,
}

/// diffタブの状態（読み取り専用）。
struct DiffTabState {
    /// リポジトリルート
    root: PathBuf,
    /// ルートからの相対パス（`/`区切り）
    rel_path: String,
    /// ステージ済み（HEAD vs index）か、未ステージ（index vs 作業ツリー）か
    staged: bool,
    /// 表示行（上限で切り詰め済み）。ハイライト状態の後計算と共有する
    lines: Arc<Vec<git::DiffLine>>,
    /// 各行のシンタックスハイライト開始状態（linesと同数）。
    /// 行の表示後にバックグラウンドで計算するため、空の間は
    /// 表示範囲内だけ状態を辿る近似描画になる。
    states: Vec<sagamicode_syntax::State>,
    /// 未追跡ファイルか（ソース管理の変更一覧から得た既知状態。
    /// 全体statusを再実行せずdiff取得するためのヒント）
    untracked: bool,
    /// リネーム旧パス（同上）
    orig_path: Option<String>,
    /// 取得時点の `.git/index` の状態（キャッシュ再利用の判定用）
    index_stamp: Option<(std::time::SystemTime, u64)>,
    /// 切り詰める前の総行数
    total_lines: usize,
    /// 表示行の最大文字数（上限付き）。横スクロールバーのつまみ計算用に
    /// 取得時に1回だけ数える（描画のたびに全行を数え直さない）。
    max_cols: usize,
    /// 追加/削除行数（統計表示用）
    added: usize,
    deleted: usize,
    /// 取得中か
    loading: bool,
    /// 非同期取得の世代番号
    seq: u64,
    /// 最後に把握したファイルのディスク状態（外部変更で再取得するため）
    stamp: Option<(std::time::SystemTime, u64)>,
}

/// diffタブに保持する最大行数（メモリ爆発防止）。
const MAX_DIFF_LINES: usize = 5000;

/// コミット後の追加動作。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterGitOp {
    None,
    ClearCommitMessage,
    ReloadActive,
}

/// 確認ダイアログ。タブはindexではなく安定IDで指す
/// （ダイアログ表示中にタブが自動で閉じても別タブを操作しない）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    CloseTab(u64),
    Quit,
    /// 未保存タブの再読込（パレット等からの明示操作）
    ReloadTab(u64),
    /// ステージ済みがない状態での全変更コミット（mode付き）
    CommitAll(u8),
}

/// エラーダイアログ（git/GitHub等の失敗を明確に表示する）。
/// ステータスバーは6秒で消えるため、失敗はここに残してコピーできる
/// ようにする。複数同時に起きた場合はキューに積んで順に表示する。
struct ErrorDialog {
    title: String,
    message: String,
    copied: bool,
}

/// git操作の結果。コミット成功＋push失敗のような部分失敗を
/// 成功扱いで握りつぶさないための区別。
enum GitOpOutcome {
    Done(String),
    Partial { done: String, error: String },
}

/// コミット履歴パネル。
struct HistoryPanel {
    commits: Vec<git::Commit>,
    selected: Option<usize>,
    /// 履歴対象タブの安定IDとパス（タブ切替後の残留防止）
    tab_id: u64,
    path: PathBuf,
}

/// 過去版プレビュー（タイトル、本文、復元用ハッシュ）。
struct CommitPreview {
    title: String,
    text: String,
    hash: String,
    /// プレビュー対象タブの安定ID（別ファイルへ復元しないため）
    tab_id: u64,
    path: PathBuf,
}

/// ハイライトの行開始状態キャッシュ。
/// 全行分は保持せず、256 行ごとのチェックポイントと直近表示範囲の
/// ウィンドウだけを持つ（10 万行でも数百件）。遠くへスクロールしたら
/// 最寄りのチェックポイント（またはウィンドウ末尾）から再計算し、
/// 途中のチェックポイントを埋める。
/// ハイライト行ランキャッシュ。キーは（行番号, 行テキストのハッシュ,
/// 開始状態のハッシュ, 長大行の窓開始列）。
type LineRunsCache = std::collections::HashMap<
    (usize, u64, u64, usize),
    Rc<Vec<(usize, usize, sagamicode_syntax::TokenKind)>>,
>;

/// ミニマップ描画用シェイプ済み行列のキャッシュ値
/// （データ, フォントビット, 文字色, 行列）。
type MinimapShapedOut = (
    Rc<minimap::MinimapData>,
    u32,
    u32,
    Rc<Vec<Option<gpui::ShapedLine>>>,
);

/// Markdownパース結果キャッシュの1件（キー, ブロック列, 取得時刻）。
type MdCacheEntry = (
    (u64, u64, String, String),
    std::rc::Rc<Vec<markdown::Block>>,
    Instant,
);

/// インデント走査キャッシュの1件（キー, 行ごとのガイド位置）。
type IndentScanCacheEntry = ((u64, u64, usize, usize), Rc<Vec<Option<f32>>>);

/// アクティブインデントガイドキャッシュの1件（キー, ガイド情報）。
type IndentActiveCacheEntry = ((u64, u64, usize, u32), Option<(f32, usize, usize)>);

/// ミニマップの描画データとマーカー（データ, 検索行, diff行）。
type MinimapRenderData = (
    Rc<minimap::MinimapData>,
    Rc<Vec<usize>>,
    Rc<Vec<(usize, DiffKind)>>,
);

struct HighlightCache {
    /// （バッファ ID, 言語）。再読込・タブ切替で作り直す。
    key: (u64, sagamicode_syntax::Language),
    version: u64,
    /// `checkpoints[i]` は `i * HIGHLIGHT_CHECKPOINT_LINES` 行目の開始状態。
    checkpoints: Vec<sagamicode_syntax::State>,
    window_start: usize,
    /// `window_start` 行目からの開始状態。末尾に次行の分を 1 件含む。
    window: Vec<sagamicode_syntax::State>,
    /// 行ごとのトークンラン（文字範囲, 種別）のキャッシュ。
    /// キーは（行番号, 行テキストのハッシュ, 開始状態のハッシュ,
    /// 長大行の窓開始列）。編集で変わっていない行は、点滅・ホバー・
    /// スクロール等の再描画で再トークン化しない。色は描画時に
    /// 種別から引くのでテーマ／アクセント変更でも捨てなくてよい。
    line_runs: LineRunsCache,
}

const HIGHLIGHT_CHECKPOINT_LINES: usize = 256;

/// 折り返しレイアウトのキャッシュ。行ごとのセグメント数を持ち、
/// 編集時は編集ジャーナルで影響行だけ数え直す（全行走査は
/// バッファ切替・幅変更・ジャーナルが途切れたときだけ）。
/// 大きなファイルでは全行走査が数msかかり、打鍵ごとに走ると
/// 分割時に2ペイン分重なって体感の重さになるため。
struct WrapLayoutCache {
    /// （バッファID, 折り返し幅px丸め）
    key: (u64, i32),
    version: u64,
    /// 行ごとの視覚行数（長さは行数と一致）
    counts: Vec<u32>,
    /// 累積視覚行数（counts から再構築、長さは行数+1）
    cumulative: Rc<Vec<usize>>,
}

/// ミニマップの幅（px）。左端のマーカー帯を含む。
const MINIMAP_WIDTH: f32 = 88.0;
/// ミニマップ内のコード文字の開始X（px、マーカー帯の右）。
const MINIMAP_CODE_X: f32 = 10.0;
/// ミニマップ右端で縦スクロールバー用に空ける幅（px）。
/// コード文字はこの手前でクリップし、つまみと重ならないようにする。
const MINIMAP_SCROLLBAR_RESERVE: f32 = 13.0;

/// ミニマップのシェイプ済み行キャッシュ（行ごと）。
/// 行の内容ハッシュが同じ行は再シェイプしない。編集でデータが
/// 作り直されても、変わっていない行（大半）はシェイプ済みのまま使える。
/// 以前はデータ全体が変わるたび最大900行を再シェイプしていた。
struct MinimapShaped {
    font_bits: u32,
    text_color: u32,
    /// 行ごとの（内容ハッシュ, シェイプ済み行）。空行は None。
    lines: Vec<Option<(u64, gpui::ShapedLine)>>,
    /// 直近の描画用シェイプ済み行列（データRc・フォント・色が同じ間は
    /// ハッシュ計算と868行分のcloneをせずRcをそのまま使う）。
    /// データRc自体を保持してポインタ再利用による誤判定を防ぐ。
    out: Option<MinimapShapedOut>,
}

/// ミニマップ1行分の内容ハッシュ（テキスト＋色ラン）。
fn minimap_row_hash(row: &minimap::Row) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    row.text.hash(&mut hasher);
    for run in row.runs.iter() {
        run.len.hash(&mut hasher);
        run.color.hash(&mut hasher);
    }
    hasher.finish()
}

/// ミニマップの描画データとマーカーのキャッシュ。
/// データはバッファ版番号、検索マーカーはクエリ、diffマーカーは
/// 変更行集合の指紋で再利用を判定する。
struct MinimapCache {
    /// （バッファID, 版番号, ダークか, ハイライトONか, 言語）
    data_key: (u64, u64, bool, bool, Option<sagamicode_syntax::Language>),
    data: Rc<minimap::MinimapData>,
    /// （バッファID, 版番号, クエリ, 大文字小文字区別, 検索バー表示中か）
    search_key: (u64, u64, String, bool, bool),
    search_lines: Rc<Vec<usize>>,
    /// （バッファID, 変更行数, 指紋）
    diff_key: (u64, usize, u64),
    diff_markers: Rc<Vec<(usize, DiffKind)>>,
    /// データを最後に作り直した時刻（連続打鍵中の再構築デバウンス用）
    built_at: Instant,
}

/// これより長い行は「長大行」として扱い、ハイライトは表示範囲だけを
/// 切り出して行う（行全体のトークン化をしない）。改行なし1行JSON
/// （16万文字・トークン約4.8万個）を毎フレーム全描画すると、セグメント
/// ごとにGPUI要素が作られてメモリ数百MB・CPU高負荷になるため。
const LONG_LINE_CHARS: usize = 4_000;
/// 1行あたり描画する最大文字数（表示幅予算とは別に絶対上限）。
const MAX_RENDER_LINE_CHARS: usize = 1_000;

/// 行テキストの表示窓（文字単位の列範囲と、その範囲の文字列）。
/// `col_offset` から表示幅 `width_budget`（半角=1単位）分だけ切り出す。
/// 戻り値は (開始列, 終了列, 窓テキスト, 行全体の文字数)。
/// 行全体の文字数は、窓が末尾まで届いた場合だけ正確で、届かない場合は
/// 「終了列より大きい」ことだけが分かる下限値（usize::MAX ではない）。
fn line_window(
    text: &str,
    scroll_units: usize,
    width_budget: f32,
) -> (usize, usize, String, bool, f32) {
    // scroll_units は表示幅単位（半角=1）。その位置を含む文字から窓を始め、
    // 開始文字の左端との差（skipped_width - scroll_units、0以下）を
    // 描画側の左マージン補正に使う。全行が同じ量だけ動く。
    let mut start_byte = text.len();
    let mut start_col = 0usize;
    let mut skipped_width = 0.0f32;
    let mut width = 0.0f32;
    let mut found = false;
    for (col, (byte, ch)) in text.char_indices().enumerate() {
        let w = char_display_width(ch, width);
        if width + w > scroll_units as f32 {
            start_byte = byte;
            start_col = col;
            skipped_width = width;
            found = true;
            break;
        }
        width += w;
        start_col = col + 1;
    }
    if !found {
        skipped_width = width;
    }
    if scroll_units == 0 {
        start_byte = 0;
        start_col = 0;
        skipped_width = 0.0;
    }
    // 窓の終了位置: 表示幅予算か文字数上限まで
    let mut width = 0.0f32;
    let mut end_byte = start_byte;
    let mut end_col = start_col;
    let mut reached_end = true;
    for (byte, ch) in text[start_byte..].char_indices() {
        if end_col - start_col >= MAX_RENDER_LINE_CHARS || width > width_budget {
            reached_end = false;
            break;
        }
        width += char_display_width(ch, skipped_width + width);
        end_byte = start_byte + byte + ch.len_utf8();
        end_col += 1;
    }
    if reached_end && end_byte < text.len() {
        reached_end = false;
    }
    (
        start_col,
        end_col,
        text[start_byte..end_byte].to_string(),
        reached_end,
        skipped_width,
    )
}

/// 行ごとの視覚行数から累積（各行の開始視覚行番号、末尾は総数）を作る。
fn cumulative_from_counts(counts: &[u32]) -> Vec<usize> {
    let mut cumulative = Vec::with_capacity(counts.len() + 1);
    let mut total = 0usize;
    cumulative.push(0);
    for count in counts {
        total += *count as usize;
        cumulative.push(total);
    }
    cumulative
}

impl HighlightCache {
    fn new(key: (u64, sagamicode_syntax::Language), version: u64) -> Self {
        Self {
            key,
            version,
            checkpoints: vec![sagamicode_syntax::State::normal()],
            window_start: 0,
            window: Vec::new(),
            line_runs: std::collections::HashMap::new(),
        }
    }

    /// `from_line` 行目以降の状態を捨てる（その行の開始状態自体は
    /// 編集で変わらないので残す）。
    fn invalidate_from(&mut self, from_line: usize) {
        self.checkpoints
            .truncate(from_line / HIGHLIGHT_CHECKPOINT_LINES + 1);
        if self.window_start > from_line {
            self.window.clear();
            self.window_start = 0;
        } else {
            self.window.truncate(from_line - self.window_start + 1);
            if self.window.is_empty() {
                self.window_start = 0;
            }
        }
    }

    fn store_checkpoint(&mut self, line: usize, state: &sagamicode_syntax::State) {
        if !line.is_multiple_of(HIGHLIGHT_CHECKPOINT_LINES) {
            return;
        }
        let index = line / HIGHLIGHT_CHECKPOINT_LINES;
        if index == self.checkpoints.len() {
            self.checkpoints.push(state.clone());
        } else if index < self.checkpoints.len() {
            self.checkpoints[index] = state.clone();
        }
        // index が先にある場合は間が空くので保存しない
        // （次回は手前のチェックポイントから計算し直す）。
    }

    /// `start..end` 行の開始状態を返す。
    fn states_for(
        &mut self,
        buffer: &Buffer,
        language: sagamicode_syntax::Language,
        start: usize,
        end: usize,
    ) -> Vec<sagamicode_syntax::State> {
        if start >= end {
            return Vec::new();
        }
        // ウィンドウで足りる場合。
        if !self.window.is_empty()
            && self.window_start <= start
            && end <= self.window_start + self.window.len()
        {
            return self.window[start - self.window_start..end - self.window_start].to_vec();
        }
        // ウィンドウの続きから伸ばせる場合（通常のスクロール）。
        if !self.window.is_empty()
            && self.window_start <= start
            && start < self.window_start + self.window.len()
        {
            let line = self.window_start + self.window.len() - 1;
            let mut state = self.window.last().unwrap().clone();
            buffer.for_each_line(line, end, &mut |line_index, text| {
                self.store_checkpoint(line_index, &state);
                // 長大行はトークン化せず状態を持ち越す（近似。次行以降の
                // 色がずれる場合はあるが、数万トークン生成を避ける）
                if text.len() <= LONG_LINE_CHARS * 4 {
                    let (_, next) = sagamicode_syntax::highlight_line(language, text, &state);
                    state = next;
                }
                self.window.push(state.clone());
                true
            });
            // ウィンドウが育ちすぎたら前を捨てる（表示範囲は残す）。
            if self.window.len() > 2048 {
                let drop = (self.window.len() - 1024).min(start - self.window_start);
                self.window.drain(..drop);
                self.window_start += drop;
            }
            return self.window[start - self.window_start..end - self.window_start].to_vec();
        }
        // 最寄りのチェックポイント（またはウィンドウ末尾）から再計算する。
        let checkpoint_index = (start / HIGHLIGHT_CHECKPOINT_LINES).min(self.checkpoints.len() - 1);
        let checkpoint_line = checkpoint_index * HIGHLIGHT_CHECKPOINT_LINES;
        let (line, mut state) = if !self.window.is_empty() {
            let window_end_line = self.window_start + self.window.len() - 1;
            if window_end_line <= start && window_end_line > checkpoint_line {
                (window_end_line, self.window.last().unwrap().clone())
            } else {
                (checkpoint_line, self.checkpoints[checkpoint_index].clone())
            }
        } else {
            (checkpoint_line, self.checkpoints[checkpoint_index].clone())
        };
        let mut window = Vec::with_capacity(end - start + 1);
        buffer.for_each_line(line, end, &mut |line_index, text| {
            self.store_checkpoint(line_index, &state);
            if line_index >= start {
                window.push(state.clone());
            }
            if text.len() <= LONG_LINE_CHARS * 4 {
                let (_, next) = sagamicode_syntax::highlight_line(language, text, &state);
                state = next;
            }
            true
        });
        window.push(state);
        self.window_start = start;
        self.window = window;
        self.window[..end - start].to_vec()
    }
}

struct NoteApp {
    config: Config,
    tabs: Vec<Tab>,
    /// フォーカスペインのアクティブタブindex。
    /// 既存の編集・検索・IME等はすべてこのタブに対して動く。
    /// 分割描画時はペインごとに一時的に切り替えて要素を構築する。
    active: usize,
    /// フォーカス中のペイン（0=左、1=右）
    focused_pane: usize,
    /// ペインごとのアクティブタブ（安定ID。右ペインが無ければ None）
    pane_active: [Option<u64>; 2],
    /// 分割時の左ペイン幅の割合（0.15〜0.85）
    split_ratio: f32,
    /// 分割境界のドラッグ状態
    split_drag: Option<split::SplitDrag>,
    /// タブ右クリックメニュー（表示位置、対象タブの安定ID）
    tab_context: Option<(Point<Pixels>, u64)>,
    untitled_counter: usize,
    focus: FocusHandle,
    target: FocusTarget,
    /// IME変換中の範囲（UTF-16オフセット、入力対象テキスト全体に対して）
    marked_utf16: Option<Range<usize>>,
    /// IME変換中の挿入でUndoを記録済みか（変換中は1回だけ記録する）
    marked_undo_recorded: bool,
    show_settings: bool,
    settings_tab: usize,
    /// 設定画面の検索クエリ（空ならカテゴリ表示、入力中は全カテゴリから絞り込み）
    settings_query: String,
    /// ウィンドウ状態（位置・サイズ・最大化）が config に反映済みだが
    /// まだファイルへ保存していない（定期処理・終了時に保存する）
    window_state_dirty: bool,
    show_recent: bool,
    /// 開いているドロップダウンメニュー
    open_menu: Option<MenuKind>,
    /// ソース管理パネル（左サイドバー）を表示するか
    show_scm: bool,
    /// ファイルエクスプローラーパネルを表示するか（ソース管理とは排他）
    show_explorer: bool,
    /// エクスプローラーの状態（ルート・展開・キャッシュ等）
    explorer: explorer::ExplorerState,
    /// Markdownプレビューのスクロール位置
    /// Markdownプレビューのスクロール位置（ペインごと）
    md_scroll: [gpui::ScrollHandle; 2],
    /// ソース管理パネルのスクロール位置（スクロールバー表示用）
    scm_scroll: gpui::ScrollHandle,
    /// 履歴パネルのスクロール位置（スクロールバー表示用）
    history_scroll: gpui::ScrollHandle,
    /// 設定画面のスクロール位置（スクロールバー表示用）
    settings_scroll: gpui::ScrollHandle,
    /// 過去版プレビューのスクロール位置（スクロールバー表示用）
    commit_preview_scroll: gpui::ScrollHandle,
    /// ドロップダウンメニューのスクロール位置（表示メニュー等の長いメニュー用）
    menu_scroll: gpui::ScrollHandle,
    /// menu_scroll が属するメニュー（開閉・切替で先頭へ戻す判定用）
    menu_scroll_kind: Option<MenuKind>,
    /// タブ右クリックメニューのスクロール位置
    tab_menu_scroll: gpui::ScrollHandle,
    /// スクロールバーのつまみをドラッグ中か
    scrollbar_drag: Option<scrollbar::ScrollbarDrag>,
    /// Markdownパース結果キャッシュ（ペインごと。バッファID・版番号・パス・タイトルで判定）
    md_cache: std::cell::RefCell<[Option<MdCacheEntry>; 2]>,
    /// ソース管理パネルのスナップショット（None=リポジトリなし／未取得）
    scm: Option<ScmState>,
    scm_loading: bool,
    /// パネル再取得が必要（タブ切替・保存などで立てる）
    scm_stale: bool,
    /// 古い非同期取得結果を捨てるための世代番号
    scm_generation: u64,
    /// 取得中に再取得が要求された（完了後にもう一度取得する）。
    /// 取得開始前の状態で完了してしまう競合を防ぐ。
    scm_refresh_queued: bool,
    /// 最後に把握したgit状態スタンプ（外部git操作の検知用）
    scm_stamp: Option<u64>,
    /// 実測した半角1文字の送り幅px（0=未計測。描画時にシェイプして更新）
    measured_half_px: f32,
    /// フォント送り幅を実測したときのフォントサイズ（同じなら再計測しない）
    measured_font_size: f32,
    /// 実測した全角1文字の送り幅px（0=未計測）
    measured_full_px: f32,
    commit_message: String,
    /// コミットボタンの∨ドロップダウンを開いているか
    commit_menu_open: bool,
    /// 実行中のgit操作ラベル（ボタン無効化・表示用）
    git_busy: Option<&'static str>,
    /// 破棄確認中の変更ファイル（相対パス）
    /// 破棄確認中の変更（相対パス、状態、ステージ済みか）。文言を破壊範囲に合わせる
    discard_confirm: Option<(String, char, bool)>,
    /// git操作後にdiffタブ再取得が保留中か（ソース管理の再取得完了時に、
    /// 新しい変更一覧のヒントでまとめて再取得する）
    diff_refresh_pending: bool,
    /// グラフで詳細表示中のコミット（logのindex）
    /// グラフで詳細表示中のコミット（indexではなくハッシュで保持）
    selected_commit: Option<String>,
    find_open: bool,
    replace_open: bool,
    search_query: String,
    replace_query: String,
    case_sensitive: bool,
    status: String,
    /// ステータス表示の変化検知用（一定時間で既定表示に戻す）
    status_last: String,
    status_since: Instant,
    confirm: Option<Confirm>,
    /// 終了確認ダイアログの「次回から表示しない」チェック状態。
    /// 「終了」を押したときだけ設定へ保存し、キャンセルでは保存しない
    quit_terminal_dont_ask_again: bool,
    history: Option<HistoryPanel>,
    preview: Option<CommitPreview>,
    /// 起動時に復旧ファイルがあった（復元提案中）
    recovery_offer: bool,
    /// 最後に書き出したセッション内容（変化がなければ書き直さない）
    last_session_sig: Option<String>,
    /// 最後に書き出した復旧ファイルの署名（タブごとの版番号等）
    last_recovery_sig: Option<String>,
    /// ソース管理パネル取得中の対象パス（重複取得の抑止）
    scm_loading_path: Option<PathBuf>,
    /// 過去版プレビュー取得の世代番号
    preview_generation: u64,
    last_autosave: Instant,
    /// カーソル点滅の表示フェーズ（true=表示）
    caret_blink_on: bool,
    /// 最後の入力・カーソル移動時刻（点滅はここから表示状態で始まる）
    caret_activity: Instant,
    mouse_selecting: bool,
    /// パネル境界をドラッグ中か（幅変更中）
    panel_drag: Option<PanelDrag>,
    /// エディタ領域のbounds（ペインごと。マウス→カーソル位置変換用、canvasで更新）
    editor_bounds: [Rc<Cell<Bounds<Pixels>>>; 2],
    /// 直近のウィンドウ高さ（表示行数の見積もり用）
    viewport_height: f32,
    /// コマンドパレット／ファイル検索（開いているときだけ Some）
    palette_state: Option<palette::PaletteState>,
    /// パレットのファイル走査世代
    palette_generation: u64,
    /// 外部変更の確認ダイアログ対象タブ
    /// 外部変更の確認ダイアログ対象タブ（安定ID）
    external_confirm: Option<u64>,
    /// 左パネル（エクスプローラー／ソース管理）の幅アニメーション
    left_panel_anim: Option<anim::Tween>,
    /// 左パネルを閉じるアニメーション中か（終わるまで表示を残す）
    left_panel_closing: bool,
    /// 履歴パネルの幅アニメーション
    right_panel_anim: Option<anim::Tween>,
    /// 閉じるアニメーション中の履歴パネル（内容を残して縮める）
    history_closing: Option<HistoryPanel>,
    /// セグメント選択インジケーターの移動（x位置・不透明度）
    segment_anim: Option<(anim::Tween, anim::Tween, anim::Tween)>,
    /// 前フレームの左パネル選択（0=フォルダ、1=ソース管理、None=なし）
    prev_segment: Option<usize>,
    /// 前フレームのセグメント幅（言語切替・バッジ桁数の変化検知用）
    prev_segment_widths: Option<[f32; 3]>,
    /// 履歴セグメントの背景フェード（0.0〜1.0）
    history_segment_anim: Option<anim::Tween>,
    prev_history_open: bool,
    /// タブ切替の背景フェード（切替元・切替先・進行度）
    tab_anim: Option<(usize, usize, anim::Tween)>,
    prev_active: usize,
    /// ボタンごとのホバーフェード（id→進行度 0.0〜1.0）
    hover_anims: HashMap<String, anim::Tween>,
    /// 設定トグルのつまみ移動（ラベル→位置 0.0〜1.0）
    toggle_anims: HashMap<&'static str, anim::Tween>,
    /// アニメーション用ティッカーが動いているか
    anim_ticker_running: bool,
    /// ハイライトの行開始状態キャッシュ（チェックポイント＋表示ウィンドウ）
    highlight_cache: std::cell::RefCell<[Option<HighlightCache>; 2]>,
    /// ミニマップの描画データ／マーカーのキャッシュ
    minimap_cache: std::cell::RefCell<[Option<MinimapCache>; 2]>,
    /// インデント走査のキャッシュ（ペインごと）。
    /// キー: （バッファID, 版番号, 走査開始行, 走査終了行）
    indent_scan_cache: std::cell::RefCell<[Option<IndentScanCacheEntry>; 2]>,
    /// アクティブインデントガイドのキャッシュ（ペインごと）。
    /// キー: （バッファID, 版番号, カーソル行, 単位ビット）
    indent_active_cache: std::cell::RefCell<[Option<IndentActiveCacheEntry>; 2]>,
    /// 折り返しレイアウトのキャッシュ（ペインごと、編集は差分更新）
    wrap_layout_cache: std::cell::RefCell<[Option<WrapLayoutCache>; 2]>,
    /// ミニマップ領域のbounds（ペインごと。クリック位置→行変換用、canvasで更新）
    minimap_bounds: [Rc<Cell<Bounds<Pixels>>>; 2],
    /// ミニマップのシェイプ済み行（ペインごと。canvasのpaint側で更新する）
    minimap_shaped: [Rc<std::cell::RefCell<Option<MinimapShaped>>>; 2],
    /// ミニマップをドラッグ中か（枠先頭からの掴み位置オフセットpx）
    minimap_drag: Option<f32>,
    /// 直近のウィンドウ幅（タブ幅の計算用）
    viewport_width: f32,
    /// タブのドラッグ並び替え状態
    tab_drag: Option<TabDrag>,
    /// 並び替えでずれたタブのスライドアニメーション（タブID→左オフセットpx）
    tab_shift_anims: HashMap<u64, anim::Tween>,
    /// 実測したタブタイトルの描画幅px（タブID→(タイトル, 幅)）。
    /// UIフォントはプロポーショナルで大文字等が半角7px概算より広いため、
    /// 概算だけだと「README.m」のように途中で見切れる。描画時に実測する。
    tab_title_px: HashMap<u64, (String, f32)>,
    /// タブに実際に描くラベル（タブID→文字列）。幅に収まらない場合は
    /// 「…」付きで省略済みの文字列が入る。
    tab_labels: HashMap<u64, String>,
    /// ターミナルパネル（下部パネル）の状態
    terminal: terminal_panel::TerminalPanelState,
    /// 「新しいプロジェクトを作成」ダイアログ（開いているときだけ Some）
    new_project: Option<project::NewProjectState>,
    /// ファイル引数起動／他インスタンス検出時はセッション・復旧を書き出さない
    /// （前回セッションや他インスタンスの状態を上書きしないため）
    session_suppressed: bool,
    /// セッション／復旧書き出しの世代（古い非同期書き出しの後勝ち防止）
    session_write_gen: u64,
    recovery_write_gen: u64,
    /// 自動コミット待ち（git_busy直列化の外で競合させない）
    pending_auto_commits: Vec<(PathBuf, String)>,
    /// should-closeハンドラを通過させる（確認済み終了時）
    allow_close: bool,
    /// SCM定期ポーリングの最終時刻（外部編集の反映用）
    last_scm_poll: Instant,
    /// エクスプローラールート消失の通知済みフラグ
    explorer_root_missing_notified: bool,
    /// 単一インスタンス用ロック（保持するだけでよい）
    _instance_lock: Option<std::fs::File>,
    /// GitHubログイン状態
    github_state: github_ui::GithubState,
    /// ログイン処理の世代（キャンセル／ログアウトで古い処理を止める）
    github_generation: u64,
    /// GitHubダイアログ（Gist選択／Issue・PR一覧）
    github_dialog: Option<github_ui::GithubDialog>,
    /// 認証コード専用ダイアログの表示中フラグ（設定／セットアップより前面）
    github_login_dialog: bool,
    /// ログイン失敗・期限切れのメッセージ（ダイアログ内に表示）
    github_login_error: Option<String>,
    /// 認証コードをコピー済みか（ダイアログのボタン表示用）
    github_code_copied: bool,
    branch_dialog: Option<branch_ui::BranchDialog>,
    /// スタッシュ退避フォームを開いているか（ソース管理パネル内）
    stash_form_open: bool,
    /// スタッシュメッセージ入力（IME対象）
    stash_message: String,
    /// 退避時に未追跡ファイルも含めるか
    stash_include_untracked: bool,
    /// スタッシュ操作の失敗理由（競合詳細含む。セクション内に表示）
    stash_error: Option<String>,
    /// 削除確認中のスタッシュ（参照, ハッシュ）
    stash_drop_confirm: Option<(String, String)>,
    /// 初回起動セットアップ（ウェルカムウィザード。表示中だけ Some）
    setup: Option<setup_ui::SetupState>,
    /// アクセント色カスタム入力欄の文字列（IME対象、未適用でも保持する）
    accent_input: String,
    /// カスタム入力が不正だった（エラー表示用。入力し直すと消える）
    accent_input_error: bool,
    /// コミット作者アバターのキャッシュ（メール小文字→画像。
    /// Noneは取得中／失敗で頭文字丸表示）
    github_avatar_cache: std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>,
    /// Markdownプレビューのリモート画像キャッシュ（URL→取得状態）
    md_image_cache: std::cell::RefCell<std::collections::HashMap<String, preview::MdImageState>>,
    /// ソフトのアップデート確認・ダウンロード状態
    update: update_ui::UpdateUi,
    /// 単一行入力欄のカーソル・選択状態（全欄共通）
    line_input: line_input::LineInput,
    /// 表示中のエラーダイアログ（先頭が表示中、残りはキュー）
    error_dialogs: std::collections::VecDeque<ErrorDialog>,
    /// ソース管理の状態取得エラー（パネル内に常時表示する）
    scm_error: Option<String>,
}

impl NoteApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let config = config::load();
        // 設定の言語（既定はシステム言語に従う）を最初に適用する
        apply_language_pref(&config.language);
        // ファイル関連付けが有効なら、exe の現在の場所で再登録する
        // （exe を移動しても「プログラムから開く」が追従する。失敗しても
        // 起動は止めない）
        #[cfg(windows)]
        if config.file_associations {
            let _ = file_assoc::set_enabled(
                true,
                t("settings.file_assoc_type_name"),
                t("settings.file_assoc_app_desc"),
            );
        }
        // 初回起動（設定ファイルが無かった場合）だけセットアップを出す。
        // 既存ユーザーは読み込み時に setup_completed = true になっている。
        let show_setup = !config.setup_completed;
        let show_scm = config.show_source_control && !config.show_explorer;
        let show_explorer = config.show_explorer;
        let encoding = Encoding::from_name(&config.save_encoding).unwrap_or(Encoding::Utf8);
        // カスタム色が設定済みなら入力欄にも表示しておく
        let accent_input = if config.accent_color.starts_with('#') {
            config.accent_color.clone()
        } else {
            String::new()
        };
        let mut app = Self {
            config,
            tabs: vec![Tab::new_untitled(1, encoding)],
            active: 0,
            focused_pane: 0,
            pane_active: [None, None],
            split_ratio: 0.5,
            split_drag: None,
            tab_context: None,
            untitled_counter: 1,
            focus: cx.focus_handle(),
            target: FocusTarget::Editor,
            marked_utf16: None,
            marked_undo_recorded: false,
            show_settings: false,
            settings_tab: 0,
            settings_query: String::new(),
            window_state_dirty: false,
            show_recent: false,
            open_menu: None,
            show_scm,
            show_explorer,
            explorer: explorer::ExplorerState::default(),
            md_scroll: [gpui::ScrollHandle::new(), gpui::ScrollHandle::new()],
            scm_scroll: gpui::ScrollHandle::new(),
            history_scroll: gpui::ScrollHandle::new(),
            settings_scroll: gpui::ScrollHandle::new(),
            commit_preview_scroll: gpui::ScrollHandle::new(),
            menu_scroll: gpui::ScrollHandle::new(),
            menu_scroll_kind: None,
            tab_menu_scroll: gpui::ScrollHandle::new(),
            scrollbar_drag: None,
            md_cache: std::cell::RefCell::new([None, None]),
            scm: None,
            scm_loading: false,
            scm_stale: true,
            scm_generation: 0,
            scm_refresh_queued: false,
            scm_stamp: None,
            measured_half_px: 0.0,
            measured_font_size: 0.0,
            measured_full_px: 0.0,
            commit_message: String::new(),
            commit_menu_open: false,
            git_busy: None,
            discard_confirm: None,
            diff_refresh_pending: false,
            selected_commit: None,
            find_open: false,
            replace_open: false,
            search_query: String::new(),
            replace_query: String::new(),
            case_sensitive: false,
            status: "SagamiCode".to_string(),
            status_last: "SagamiCode".to_string(),
            status_since: Instant::now(),
            confirm: None,
            quit_terminal_dont_ask_again: false,
            history: None,
            preview: None,
            recovery_offer: false,
            last_session_sig: None,
            last_recovery_sig: None,
            scm_loading_path: None,
            preview_generation: 0,
            last_autosave: Instant::now(),
            caret_blink_on: true,
            caret_activity: Instant::now(),
            mouse_selecting: false,
            panel_drag: None,
            editor_bounds: [
                Rc::new(Cell::new(Bounds::default())),
                Rc::new(Cell::new(Bounds::default())),
            ],
            viewport_height: 700.0,
            palette_state: None,
            palette_generation: 0,
            external_confirm: None,
            left_panel_anim: None,
            left_panel_closing: false,
            right_panel_anim: None,
            history_closing: None,
            segment_anim: None,
            prev_segment: if show_explorer {
                Some(0)
            } else if show_scm {
                Some(1)
            } else {
                None
            },
            prev_segment_widths: None,
            history_segment_anim: None,
            prev_history_open: false,
            tab_anim: None,
            prev_active: 0,
            hover_anims: HashMap::new(),
            toggle_anims: HashMap::new(),
            anim_ticker_running: false,
            highlight_cache: std::cell::RefCell::new([None, None]),
            minimap_cache: std::cell::RefCell::new([None, None]),
            indent_scan_cache: std::cell::RefCell::new([None, None]),
            indent_active_cache: std::cell::RefCell::new([None, None]),
            wrap_layout_cache: std::cell::RefCell::new([None, None]),
            minimap_bounds: [
                Rc::new(Cell::new(Bounds::default())),
                Rc::new(Cell::new(Bounds::default())),
            ],
            minimap_shaped: [
                Rc::new(std::cell::RefCell::new(None)),
                Rc::new(std::cell::RefCell::new(None)),
            ],
            minimap_drag: None,
            viewport_width: 1280.0,
            tab_drag: None,
            tab_shift_anims: HashMap::new(),
            tab_title_px: HashMap::new(),
            tab_labels: HashMap::new(),
            terminal: terminal_panel::TerminalPanelState::default(),
            new_project: None,
            session_suppressed: false,
            session_write_gen: 0,
            recovery_write_gen: 0,
            pending_auto_commits: Vec::new(),
            allow_close: false,
            last_scm_poll: Instant::now(),
            explorer_root_missing_notified: false,
            _instance_lock: None,
            github_state: github_ui::GithubState::LoggedOut,
            github_generation: 0,
            github_dialog: None,
            github_login_dialog: false,
            github_login_error: None,
            github_code_copied: false,
            branch_dialog: None,
            stash_form_open: false,
            stash_message: String::new(),
            stash_include_untracked: false,
            stash_error: None,
            stash_drop_confirm: None,
            setup: show_setup.then(setup_ui::SetupState::new),
            accent_input,
            accent_input_error: false,
            github_avatar_cache: std::collections::HashMap::new(),
            md_image_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            update: update_ui::UpdateUi::default(),
            line_input: line_input::LineInput::default(),
            error_dialogs: std::collections::VecDeque::new(),
            scm_error: None,
        };
        // 非Unicodeパスでもパニックしないよう args_os を使う。
        // 先頭が '-' のものは将来のオプション用に無視する（実在ファイルは開く）。
        let args: Vec<PathBuf> = std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .filter(|path| path.exists() || !path.to_string_lossy().starts_with('-'))
            .collect();
        // 単一インスタンス用ロック。他インスタンスが居ればセッションを
        // 上書きしないよう書き出しを止めて警告する（起動自体は止めない）。
        match acquire_instance_lock() {
            Some(lock) => app._instance_lock = Some(lock),
            None => {
                app.session_suppressed = true;
                app.status = t("msg.another_instance").to_string();
            }
        }
        // 前回開いていたタブを復元する（引数指定がある場合はそちらを優先し、
        // セッションは復元しない。Win11メモ帳／VSCodeの単一ファイル起動に合わせる。
        // その場合、定期書き出しで前回セッションを消さないよう抑制する）
        if !args.is_empty() {
            app.session_suppressed = true;
        }
        if args.is_empty() && app.config.restore_session {
            app.restore_session(cx);
        }
        // セッション復元がなければ、旧形式のクラッシュ復旧ファイルを提案する
        if args.is_empty()
            && app.tabs.len() == 1
            && app.tabs[0].path.is_none()
            && !app.tabs[0].dirty
        {
            app.recovery_offer = config::has_recovery_file();
        }
        for arg in args {
            if arg.is_dir() {
                app.explorer_set_root(arg, cx);
                if !app.show_explorer {
                    app.show_explorer = true;
                    app.show_scm = false;
                }
            } else {
                app.open_path(arg, cx);
            }
        }
        // アップデート後の再起動なら Changelog をタブで表示する
        app.show_pending_changelog(cx);
        app.start_background_loop(cx);
        app.github_restore(cx);
        // 起動時のアップデート確認（設定でOFFにできる）
        if app.config.check_updates {
            app.update_check(false, cx);
        }
        if app.show_scm {
            app.refresh_scm(cx);
        }
        if app.show_explorer {
            // 起動時にエクスプローラーが開いていたら、git状態・履歴も
            // 先読みしておく（ソース管理を開いたとき即表示できる）
            app.ensure_explorer_root(cx);
            app.preload_scm(cx);
        }
        app
    }

    fn palette(&self) -> Palette {
        Palette::for_dark_accent(self.config.dark, &self.config.accent_color)
    }

    /// アクセント色を選ぶ（プリセットID or `#rrggbb`）。即時反映＋保存。
    fn set_accent_color(&mut self, value: &str) {
        if let Some(normalized) = config::normalize_accent_color(value) {
            self.config.accent_color = normalized;
            self.accent_input_error = false;
            // プリセット選択時は入力欄のフォーカスを外す
            // （カスタム適用時は入力欄に留まってよいので呼び出し側で戻す）
            if self.target == FocusTarget::AccentColor {
                self.target = FocusTarget::Editor;
            }
            self.save_config();
        }
    }

    /// カスタム入力欄の文字列をアクセント色として適用する。
    /// 不正な形式ならエラー表示にして現在の色は変えない。
    fn apply_accent_input(&mut self) {
        match config::normalize_accent_color(&self.accent_input) {
            // プリセット名を打った場合も受け付けるが、保存は正規化後の値
            Some(normalized) if normalized.starts_with('#') => {
                self.accent_input = normalized.clone();
                self.set_accent_color(&normalized);
                // 適用後も入力欄に留まる（続けて色を変えられるように）
                self.target = FocusTarget::AccentColor;
            }
            Some(normalized) => {
                self.set_accent_color(&normalized);
            }
            None => {
                self.accent_input_error = true;
            }
        }
    }

    /// アクセント色入力欄が実際に表示されているか
    /// （設定／セットアップが閉じたら背後のエディタ入力に戻す）。
    fn accent_input_active(&self) -> bool {
        self.target == FocusTarget::AccentColor && (self.show_settings || self.setup.is_some())
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        let index = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[index]
    }

    fn line_height(&self) -> f32 {
        (self.config.font_size * 1.5).max(16.0)
    }

    /// エディタフォントの実測送り幅（半角px, 全角px）。
    /// 未計測時は想定比率（半角0.55em・全角1.0em）で代用する。
    fn editor_char_widths(&self) -> (f32, f32) {
        let font_size = self.config.font_size;
        let half = if self.measured_half_px > 0.0 {
            self.measured_half_px
        } else {
            char_width_px(font_size)
        };
        let full = if self.measured_full_px > 0.0 {
            self.measured_full_px
        } else {
            font_size
        };
        (half, full)
    }

    /// 実際のフォント送り幅をシェイプして計測する（描画のたびに呼ぶ。
    /// GPUIの行レイアウトキャッシュに乗るので実質無料）。
    /// 想定比率とずれる環境でも、カーソル・クリック・IME候補位置が
    /// 描画と一致するようにするため。
    fn measure_editor_font(&mut self, window: &mut Window) {
        let font_size = self.config.font_size;
        if self.measured_font_size == font_size && self.measured_half_px > 0.0 {
            return;
        }
        self.measured_font_size = font_size;
        let measure = |text: &str| -> f32 {
            let run = TextRun {
                len: text.len(),
                font: editor_font(),
                color: rgb(0xffffff).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(
                SharedString::from(text.to_string()),
                px(font_size),
                &[run],
                None,
            );
            f32::from(shaped.width) / text.chars().count() as f32
        };
        let half = measure("MMMMMMMMMM");
        let full = measure("ああああああああああ");
        // ありえない値（フォント解決失敗等）は想定比率に落とす
        self.measured_half_px = if (font_size * 0.3..=font_size * 0.9).contains(&half) {
            half
        } else {
            0.0
        };
        self.measured_full_px = if (font_size * 0.7..=font_size * 1.3).contains(&full) {
            full
        } else {
            0.0
        };
    }

    /// 画面に見える行数の見積もり。
    fn visible_lines(&self) -> usize {
        // タブバー40 + メニューバー32 + ステータスバー28（検索バー分は概算）
        // ターミナルパネルが開いている分もエディタは縮む
        let chrome = 40.0
            + 32.0
            + 28.0
            + if self.find_open { 76.0 } else { 0.0 }
            + self.terminal_panel_height();
        (((self.viewport_height - chrome) / self.line_height()) as usize).max(5)
    }

    /// 折り返し表示が有効か（diffタブは従来の横スクロールのまま）。
    fn wrap_enabled(&self) -> bool {
        self.config.word_wrap && !self.tab().is_readonly()
    }

    /// 折り返し表示を切り替える。スクロール位置を整合させて保存する。
    pub fn toggle_word_wrap(&mut self) {
        self.config.word_wrap = !self.config.word_wrap;
        for tab in &mut self.tabs {
            tab.scroll_sub = 0;
            if self.config.word_wrap {
                tab.scroll_col = 0;
            }
        }
        self.save_config();
        self.ensure_cursor_visible();
    }

    fn gutter_width(&self) -> f32 {
        if self.config.show_line_numbers {
            64.0
        } else {
            16.0
        }
    }

    /// 折り返し幅（px）。エディタ領域から行番号ガターと
    /// スクロールバー分の余白を引く。bounds未確定の初回は
    /// ウィンドウ幅からの概算（次のフレームで正しくなる）。
    fn wrap_budget_px(&self) -> f32 {
        let bounds_width = f32::from(self.editor_bounds[self.tab().pane].get().size.width);
        let editor_width = if bounds_width > 0.0 {
            bounds_width
        } else {
            // ペイン幅からミニマップ分を引いた概算
            // （分割していないときはパネル分も引く）
            let panel = if !self.is_split() && (self.show_scm || self.show_explorer) {
                self.panel_width()
            } else {
                0.0
            };
            let minimap = if self.config.show_minimap { 88.0 } else { 0.0 };
            (self.pane_width_px(self.tab().pane) - panel - minimap).max(200.0)
        };
        (editor_width - self.gutter_width() - 16.0).max(40.0)
    }

    /// 指定行のセグメント総数（折り返し時）。通常行は安いが、
    /// 長大行では全走査になるため呼ぶ箇所を限定すること。
    fn line_segment_count(&self, line: usize) -> usize {
        let (half_px, full_px) = self.editor_char_widths();
        wrap_segment_count(
            self.tab().buffer.line(line),
            self.wrap_budget_px(),
            half_px,
            full_px,
        )
    }

    /// カーソル位置の視覚行（行, セグメント番号, セグメント開始列,
    /// セグメント内のカーソルx px）。
    fn cursor_visual(&self) -> (usize, usize, usize, f32) {
        let tab = self.tab();
        let cursor = tab.buffer.cursor();
        let (half_px, full_px) = self.editor_char_widths();
        let line_text = tab.buffer.line(cursor.line);
        let segment = wrap_segment_for_col(
            line_text,
            self.wrap_budget_px(),
            half_px,
            full_px,
            cursor.col,
        );
        let segment_text = &line_text[segment.start_byte..segment.end_byte];
        let x = text_width_px_up_to(
            segment_text,
            cursor.col - segment.start_col,
            half_px,
            full_px,
        );
        (cursor.line, segment.index, segment.start_col, x)
    }

    /// スクロール位置（scroll_line/scroll_sub）から表示する視覚行を
    /// 最大 `max_rows` 件列挙する。(行, セグメント番号, 開始列,
    /// セグメントテキスト, 行末まで届くか) の列。
    /// scroll_sub が行のセグメント数を超えている場合（リサイズ・編集後）は
    /// 次の行から表示する（描画・クリックで同じ判定を使う）。
    fn visual_rows(&self, max_rows: usize) -> Vec<(usize, usize, String, bool, f32, usize)> {
        let tab = self.tab();
        let (half_px, full_px) = self.editor_char_widths();
        let budget = self.wrap_budget_px();
        let line_count = tab.buffer.line_count();
        let mut rows = Vec::new();
        let mut line = tab.scroll_line.min(line_count.saturating_sub(1));
        let mut start_segment = tab.scroll_sub;
        while rows.len() < max_rows && line < line_count {
            let text = tab.buffer.line(line);
            let segments = wrap_segments_from(
                text,
                budget,
                half_px,
                full_px,
                start_segment,
                max_rows - rows.len(),
            );
            if segments.is_empty() {
                // scroll_sub が範囲外。次の行の先頭から
                line += 1;
                start_segment = 0;
                continue;
            }
            for segment in segments {
                let reached_end = segment.end_byte >= text.len();
                rows.push((
                    line,
                    segment.start_col,
                    text[segment.start_byte..segment.end_byte].to_string(),
                    reached_end,
                    0.0,
                    segment.index,
                ));
            }
            line += 1;
            start_segment = 0;
        }
        rows
    }

    /// 折り返しレイアウト（各行の開始視覚行番号の累積、末尾は総数）。
    /// スクロールバー・ミニマップ・IME位置の換算用。編集時は
    /// 編集ジャーナルで影響行だけ数え直し、全行走査はバッファ切替・
    /// 幅変更・ジャーナルが途切れた場合だけ行う。
    fn wrap_layout(&self) -> Rc<Vec<usize>> {
        let tab = self.tab();
        let budget = self.wrap_budget_px();
        let key = (tab.buffer.id(), budget.round() as i32);
        let version = tab.buffer.version();
        let (half_px, full_px) = self.editor_char_widths();
        let count_line = |text: &str| -> u32 {
            // 明らかに1行に収まる行は数えずに済ませる
            // （タブは最大で半角4文字分になるため別扱い）
            if !text.contains('\t') && text.len() as f32 * full_px <= budget {
                1
            } else {
                wrap_segment_count(text, budget, half_px, full_px) as u32
            }
        };
        let mut cache = self.wrap_layout_cache.borrow_mut();
        let entry = &mut cache[tab.pane];
        if let Some(entry) = entry.as_ref()
            && entry.key == key
            && entry.version == version
        {
            return entry.cumulative.clone();
        }
        // 差分更新を試みる: 同じバッファ・同じ幅で、ジャーナルが
        // キャッシュ版から現在版まで連続している場合。
        let mut updated = true;
        if let Some(entry) = entry.as_mut()
            && entry.key == key
            && let Some(journal) = tab.buffer.edit_journal_since(entry.version)
            // 複数編集の間に描画が挟まらなかった場合、行数が変わる編集が
            // 混ざると中間状態の行位置で最終テキストを数えてしまうため、
            // その場合は全再計算に落とす（通常の打鍵は1編集ごとに描画される）
            && (journal.len() <= 1 || journal.iter().all(|edit| edit.line_delta == 0))
        {
            for edit in &journal {
                let first = edit.first_line;
                if first > entry.counts.len() {
                    updated = false;
                    break;
                }
                if edit.last_line == usize::MAX {
                    // 影響が散らばる編集: first_line 以降を数え直す。
                    // 行数の増減はジャーナルの delta で合わせる。
                    let new_len = (entry.counts.len() as isize + edit.line_delta).max(0) as usize;
                    entry.counts.truncate(first);
                    let mut counts = Vec::with_capacity(new_len.saturating_sub(first));
                    tab.buffer.for_each_line(first, new_len, &mut |_, text| {
                        counts.push(count_line(text));
                        true
                    });
                    while first + counts.len() < new_len {
                        counts.push(1);
                    }
                    entry.counts.extend(counts);
                } else {
                    // 編集前の影響範囲 [first, last_before] を、
                    // 編集後の [first, last_line] の数え直しで置き換える。
                    let last_before =
                        (edit.last_line as isize - edit.line_delta).max(first as isize) as usize;
                    if last_before >= entry.counts.len() && !entry.counts.is_empty() {
                        // キャッシュと行数が食い違っている（想定外）→全再計算へ
                        if last_before + 1 != entry.counts.len() {
                            updated = false;
                            break;
                        }
                    }
                    let remove_end = (last_before + 1).min(entry.counts.len());
                    let mut counts = Vec::with_capacity(edit.last_line - first + 1);
                    tab.buffer
                        .for_each_line(first, edit.last_line + 1, &mut |_, text| {
                            counts.push(count_line(text));
                            true
                        });
                    while first + counts.len() <= edit.last_line {
                        counts.push(1);
                    }
                    entry.counts.splice(first..remove_end, counts);
                }
            }
            if entry.counts.len() != tab.buffer.line_count() {
                updated = false;
            }
            if updated {
                entry.version = version;
                entry.cumulative = Rc::new(cumulative_from_counts(&entry.counts));
                return entry.cumulative.clone();
            }
        }
        // 全再計算
        let line_count = tab.buffer.line_count();
        let mut counts = Vec::with_capacity(line_count);
        tab.buffer.for_each_line(0, line_count, &mut |_, text| {
            counts.push(count_line(text));
            true
        });
        while counts.len() < line_count {
            counts.push(1);
        }
        let cumulative = Rc::new(cumulative_from_counts(&counts));
        *entry = Some(WrapLayoutCache {
            key,
            version,
            counts,
            cumulative: cumulative.clone(),
        });
        cumulative
    }

    /// 現在のスクロール位置の視覚行番号（折り返し時）。
    fn scroll_visual_index(&self) -> usize {
        let layout = self.wrap_layout();
        let tab = self.tab();
        let line = tab.scroll_line.min(layout.len().saturating_sub(2));
        (layout[line] + tab.scroll_sub).min(layout.last().copied().unwrap_or(0))
    }

    /// 視覚行番号へスクロールする（折り返し時、スクロールバー／
    /// ミニマップのドラッグ用）。
    pub fn scroll_to_visual_index(&mut self, index: usize) {
        let layout = self.wrap_layout();
        let total = layout.last().copied().unwrap_or(0);
        let index = index.min(total.saturating_sub(1));
        // layout[line] <= index < layout[line+1] となる行を探す
        let line = match layout.binary_search(&index) {
            Ok(line) => line.min(layout.len().saturating_sub(2)),
            Err(insert) => insert.saturating_sub(1),
        };
        let tab = self.tab_mut();
        tab.scroll_line = line;
        tab.scroll_sub = index - layout[line];
    }

    /// 視覚行単位でスクロール位置を `delta` 行分動かす（折り返し時）。
    /// 正で下方向。文書の末尾・先頭でクランプする。
    fn scroll_visual_rows(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        let line_count = self.tab().buffer.line_count();
        if delta > 0 {
            let mut remaining = delta as usize;
            loop {
                let (line, sub) = (self.tab().scroll_line, self.tab().scroll_sub);
                if line + 1 >= line_count {
                    // 最終行内では最後のセグメントまで
                    let count = self.line_segment_count(line);
                    let tab = self.tab_mut();
                    tab.scroll_sub = (sub + remaining).min(count.saturating_sub(1));
                    return;
                }
                let count = self.line_segment_count(line);
                let available = count.saturating_sub(sub);
                if remaining < available {
                    self.tab_mut().scroll_sub = sub + remaining;
                    return;
                }
                remaining -= available;
                let tab = self.tab_mut();
                tab.scroll_line = line + 1;
                tab.scroll_sub = 0;
                if remaining == 0 {
                    return;
                }
            }
        } else {
            let mut remaining = (-delta) as usize;
            loop {
                let (line, sub) = (self.tab().scroll_line, self.tab().scroll_sub);
                if remaining <= sub {
                    self.tab_mut().scroll_sub = sub - remaining;
                    return;
                }
                if line == 0 {
                    self.tab_mut().scroll_sub = 0;
                    return;
                }
                remaining -= sub + 1;
                let count = self.line_segment_count(line - 1);
                let tab = self.tab_mut();
                tab.scroll_line = line - 1;
                tab.scroll_sub = count.saturating_sub(1);
                if remaining == 0 {
                    return;
                }
            }
        }
    }

    /// 折り返し時の上下移動（視覚行単位、PageUp/Down含む）。
    /// x位置をできるだけ保つ。
    fn move_visual_vertical(&mut self, delta: isize, extend: bool) {
        let (_, _, _, x) = self.cursor_visual();
        for _ in 0..delta.unsigned_abs() {
            if !self.move_visual_step(delta.signum(), x, extend) {
                break;
            }
        }
        self.ensure_cursor_visible();
    }

    /// 視覚行を1つ上下する。移動できたら true。
    fn move_visual_step(&mut self, delta: isize, x: f32, extend: bool) -> bool {
        let (line, segment_index, _start_col, _) = self.cursor_visual();
        let line_count = self.tab().buffer.line_count();
        let (half_px, full_px) = self.editor_char_widths();
        let budget = self.wrap_budget_px();
        let target = if delta > 0 {
            // 同じ行の次セグメント、なければ次行の先頭セグメント
            let segments = wrap_segments_from(
                self.tab().buffer.line(line),
                budget,
                half_px,
                full_px,
                segment_index + 1,
                1,
            );
            if let Some(segment) = segments.first() {
                Some((line, *segment))
            } else if line + 1 < line_count {
                let segments = wrap_segments_from(
                    self.tab().buffer.line(line + 1),
                    budget,
                    half_px,
                    full_px,
                    0,
                    1,
                );
                segments.first().map(|segment| (line + 1, *segment))
            } else {
                None
            }
        } else if segment_index > 0 {
            let segments = wrap_segments_from(
                self.tab().buffer.line(line),
                budget,
                half_px,
                full_px,
                segment_index - 1,
                1,
            );
            segments.first().map(|segment| (line, *segment))
        } else if line > 0 {
            let count = self.line_segment_count(line - 1);
            let segments = wrap_segments_from(
                self.tab().buffer.line(line - 1),
                budget,
                half_px,
                full_px,
                count.saturating_sub(1),
                1,
            );
            segments.first().map(|segment| (line - 1, *segment))
        } else {
            None
        };
        match target {
            Some((target_line, segment)) => {
                let text = self.tab().buffer.line(target_line);
                let segment_text = &text[segment.start_byte..segment.end_byte];
                let col =
                    segment.start_col + col_for_text_width_px(segment_text, x, half_px, full_px);
                self.tab_mut().buffer.set_cursor(
                    Pos {
                        line: target_line,
                        col,
                    },
                    extend,
                );
            }
            None => {
                // 文書の先頭／末尾では従来どおり行頭／行末へ
                if delta > 0 {
                    self.tab_mut().buffer.move_down(extend);
                } else {
                    self.tab_mut().buffer.move_up(extend);
                }
                return false;
            }
        }
        true
    }

    /// UI言語を切り替える（即時反映・設定に永続化）。
    fn set_language(&mut self, pref: &'static str) {
        self.config.language = pref.to_string();
        apply_language_pref(pref);
        // トグル等のラベル依存アニメーションは言語が変わるとキーがずれるので捨てる
        self.toggle_anims.clear();
        self.hover_anims.clear();
        self.save_config();
    }

    /// 現在タブの文字コードを切り替える。変われば未保存扱いにし、
    /// 損失が出る場合はその場で警告する（保存時にもブロックする）。
    fn set_tab_encoding(&mut self, encoding: Encoding) {
        if self.tab().is_readonly() || self.tab().loading {
            return;
        }
        if self.tab().encoding != encoding {
            self.tab_mut().encoding = encoding;
            self.tab_mut().dirty = true;
            // 同一文書の複製タブにも文字コードと未保存状態を揃える
            let sync_id = self.tab().sync_id;
            if sync_id != 0 {
                for tab in &mut self.tabs {
                    if tab.sync_id == sync_id && !tab.is_readonly() {
                        tab.encoding = encoding;
                        tab.dirty = true;
                    }
                }
            }
            let text = self.tab().buffer.text();
            self.status = if encoding_would_lose(&text, encoding) {
                tf(
                    "msg.encoding_lossy_blocked",
                    &[("encoding", encoding.name())],
                )
            } else {
                t("msg.encoding_changed_dirty").to_string()
            };
        }
    }

    /// 設定画面を開く（検索欄にフォーカスする。Zed風）。
    fn open_settings(&mut self, tab: usize) {
        self.settings_tab = tab;
        self.show_settings = true;
        self.focus_field_end(FocusTarget::SettingsSearch);
    }

    /// 現在のウィンドウ状態（最大化＋通常時の位置・サイズ）を
    /// config へ反映する。変化があれば保存待ちフラグを立てる
    /// （実際の保存は定期処理と終了時。リサイズドラッグ中の
    /// 毎フレーム書き込みを避けるため）。
    /// GPUI の window_bounds は最大化中でも通常時の矩形を返す
    /// （Windows では rcNormalPosition）ので、そのまま復元サイズになる。
    fn sync_window_state(&mut self, window: &Window) {
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (bounds, false),
            WindowBounds::Maximized(bounds) => (bounds, true),
            // フルスクリーン中は直前の状態を保持する
            WindowBounds::Fullscreen(_) => return,
        };
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        // 生成直後など矩形が未確定のフレームでは触らない
        if width < 200.0 || height < 150.0 {
            return;
        }
        let next = config::WindowState {
            x: Some(f32::from(bounds.origin.x)),
            y: Some(f32::from(bounds.origin.y)),
            width,
            height,
            maximized,
        };
        let current = &self.config.window;
        let changed = current.maximized != next.maximized
            || (current.width - next.width).abs() > 1.0
            || (current.height - next.height).abs() > 1.0
            || current.x.is_none_or(|x| (x - next.x.unwrap()).abs() > 1.0)
            || current.y.is_none_or(|y| (y - next.y.unwrap()).abs() > 1.0);
        if changed {
            self.config.window = next;
            self.window_state_dirty = true;
        }
    }

    fn save_config(&mut self) {
        if let Err(e) = config::save(&self.config) {
            self.status = tf("msg.settings_save_failed", &[("error", &e.to_string())]);
        }
    }

    /// Windows のファイル関連付けトグル。レジストリ登録／解除に成功した
    /// ときだけ設定値を切り替える（失敗時は元の状態のまま理由を表示）。
    fn toggle_file_associations(&mut self) {
        let enabled = !self.config.file_associations;
        match file_assoc::set_enabled(
            enabled,
            t("settings.file_assoc_type_name"),
            t("settings.file_assoc_app_desc"),
        ) {
            Ok(()) => {
                self.config.file_associations = enabled;
                self.status = t(if enabled {
                    "msg.file_assoc_on"
                } else {
                    "msg.file_assoc_off"
                })
                .to_string();
            }
            Err(e) => {
                self.status = tf("msg.file_assoc_failed", &[("error", &e)]);
            }
        }
    }

    /// Windows の「既定のアプリ」設定画面を開く。
    fn open_default_apps_settings(&mut self) {
        if let Err(e) = file_assoc::open_default_apps_settings() {
            self.status = tf("msg.file_assoc_failed", &[("error", &e)]);
        }
    }

    /// パネル（エクスプローラー／ソース管理／履歴で共通）の現在の幅（px）。
    fn panel_width(&self) -> f32 {
        let configured = self
            .config
            .panel_width
            .clamp(config::PANEL_WIDTH_MIN, config::PANEL_WIDTH_MAX);
        // 狭いウィンドウではエディタを潰さないよう上限を下げる
        if self.viewport_width > 0.0 {
            configured.min((self.viewport_width * 0.7).max(140.0))
        } else {
            configured
        }
    }

    /// パネル境界のドラッグ開始。ダブルクリックで既定幅に戻す。
    /// `invert` は右側パネル（履歴）用で、左へドラッグすると広がる。
    fn on_panel_handle_down(
        &mut self,
        event: &MouseDownEvent,
        invert: bool,
        cx: &mut Context<Self>,
    ) {
        if event.click_count >= 2 {
            self.panel_drag = None;
            self.config.panel_width = config::PANEL_WIDTH_DEFAULT;
            self.save_config();
            cx.notify();
            return;
        }
        self.panel_drag = Some(PanelDrag {
            start_x: f32::from(event.position.x),
            start_width: self.panel_width(),
            invert,
        });
        cx.notify();
    }

    /// パネル境界ドラッグ中のマウス移動（ルートで受けるので、
    /// ポインタがパネルやエディタの上へ出ても追従する）。
    fn on_panel_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &self.panel_drag else {
            return;
        };
        // ウィンドウ外でボタンを離した場合も、次にポインタが戻った時点で確定する
        if event.pressed_button != Some(MouseButton::Left) {
            self.on_panel_drag_end(cx);
            return;
        }
        let delta = f32::from(event.position.x) - drag.start_x;
        let delta = if drag.invert { -delta } else { delta };
        self.config.panel_width =
            (drag.start_width + delta).clamp(config::PANEL_WIDTH_MIN, config::PANEL_WIDTH_MAX);
        cx.notify();
    }

    /// パネル境界ドラッグの確定（幅を設定に保存する）。
    fn on_panel_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.panel_drag.take().is_some() {
            self.save_config();
            cx.notify();
        }
    }

    /// 指定ペインのタブ幅一覧（タイトルから計算し、はみ出す場合は縮める）。
    /// 戻り値は `pane_indices(pane)` と同じ順序。
    /// 描画とドラッグ判定で同じジオメトリを使うため、ここで一元化する。
    fn tab_widths(&self, pane: usize) -> Vec<f32> {
        let natural: Vec<f32> = self
            .pane_indices(pane)
            .iter()
            .map(|&index| {
                let tab = &self.tabs[index];
                let title = tab.display_title();
                // 実測値があればそれを、なければ文字種ごとの概算を使う
                match self.tab_title_px.get(&tab.id) {
                    Some((cached, px)) if *cached == title => {
                        tab_natural_width_from_title_px(*px, tab.dirty)
                    }
                    _ => tab_natural_width(&title, tab.dirty),
                }
            })
            .collect();
        fit_tab_widths(&natural, self.pane_width_px(pane))
    }

    /// タブタイトルの実描画幅をシェイプして計測し、描画用ラベルを決める
    /// （描画のたびに呼ぶ。GPUIの行レイアウトキャッシュに乗るので実質無料）。
    /// 幅に収まらないタイトルは「…」付きで省略し、中途半端な見切れを防ぐ。
    fn measure_tab_titles(&mut self, window: &mut Window) {
        let measure = |window: &mut Window, text: &str| -> f32 {
            let run = TextRun {
                len: text.len(),
                font: gpui::font(".SystemUIFont"),
                color: rgb(0xffffff).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(
                SharedString::from(text.to_string()),
                px(TAB_LABEL_FONT_PX),
                &[run],
                None,
            );
            f32::from(shaped.width)
        };
        // 閉じたタブのキャッシュを捨てる
        let live_ids: Vec<u64> = self.tabs.iter().map(|tab| tab.id).collect();
        self.tab_title_px.retain(|id, _| live_ids.contains(id));
        self.tab_labels.retain(|id, _| live_ids.contains(id));
        for tab in &self.tabs {
            let title = tab.display_title();
            let fresh = self
                .tab_title_px
                .get(&tab.id)
                .is_some_and(|(cached, _)| *cached == title);
            if !fresh {
                let width = measure(window, &title);
                // ありえない値（フォント解決失敗等）は概算に落とす
                let sane = width.is_finite()
                    && width > 0.0
                    && width <= title.chars().count() as f32 * TAB_LABEL_FONT_PX * 2.0;
                if sane {
                    self.tab_title_px.insert(tab.id, (title, width));
                } else {
                    self.tab_title_px.remove(&tab.id);
                }
            }
        }
        // 確定したタブ幅に対して、ラベルが収まるか判定して省略する
        // （タブ幅はペインごとに決まる）
        let mut width_by_id: HashMap<u64, f32> = HashMap::new();
        for pane in 0..2 {
            for (index, width) in self.pane_indices(pane).iter().zip(self.tab_widths(pane)) {
                width_by_id.insert(self.tabs[*index].id, width);
            }
        }
        for tab in &self.tabs {
            let width = &width_by_id.get(&tab.id).copied().unwrap_or(90.0);
            let title = tab.display_title();
            let title_px = match self.tab_title_px.get(&tab.id) {
                Some((cached, px)) if *cached == title => *px,
                _ => estimate_tab_title_px(&title),
            };
            let available = tab_label_available(*width, tab.dirty);
            let label = if title_px <= available + 0.5 {
                title
            } else if measure(window, "…") > available {
                // 省略記号すら入らない極端な狭さでは、文字を出さない
                String::new()
            } else {
                // 「prefix…」が収まる最大のprefixを二分探索する
                let chars: Vec<char> = title.chars().collect();
                let (mut lo, mut hi) = (0usize, chars.len());
                while lo < hi {
                    let mid = (lo + hi).div_ceil(2);
                    let candidate: String = chars[..mid].iter().collect::<String>() + "…";
                    if measure(window, &candidate) <= available {
                        lo = mid;
                    } else {
                        hi = mid - 1;
                    }
                }
                chars[..lo].iter().collect::<String>() + "…"
            };
            self.tab_labels.insert(tab.id, label);
        }
    }

    /// タブを `from` から `to` へ移動し、indexを保持する状態を追従させる。
    /// 並び替えは同じペイン内だけ（ペイン間移動はメニュー／パレットで行う）。
    fn reorder_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let pane = self.tabs[from].pane;
        if self.tabs[to].pane != pane {
            return;
        }
        // ずれるタブのスライドアニメーション用に、移動前の左位置を控える
        let widths = self.tab_widths(pane);
        let old_lefts = tab_lefts(&widths);
        let old_left_by_id: HashMap<u64, f32> = self
            .pane_indices(pane)
            .iter()
            .zip(&old_lefts)
            .map(|(&index, left)| (self.tabs[index].id, *left))
            .collect();
        let dragged_id = self.tabs[from].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = remap_tab_index(self.active, from, to);
        self.prev_active = remap_tab_index(self.prev_active, from, to);
        // confirm / external_confirm は安定ID保持なので並び替えでずれない
        if let Some((anim_from, anim_to, _)) = &mut self.tab_anim {
            *anim_from = remap_tab_index(*anim_from, from, to);
            *anim_to = remap_tab_index(*anim_to, from, to);
        }
        if self.animations_enabled() {
            let widths = self.tab_widths(pane);
            let new_lefts = tab_lefts(&widths);
            for (&index, new_left) in self.pane_indices(pane).iter().zip(&new_lefts) {
                let tab = &self.tabs[index];
                if tab.id == dragged_id {
                    continue;
                }
                let Some(old_left) = old_left_by_id.get(&tab.id) else {
                    continue;
                };
                // アニメーション途中のタブは現在の見た目の位置から続ける
                let current_offset = self
                    .tab_shift_anims
                    .get(&tab.id)
                    .map(|tween| tween.value())
                    .unwrap_or(0.0);
                let start_offset = old_left + current_offset - new_left;
                if start_offset.abs() > 0.5 {
                    self.tab_shift_anims.insert(
                        tab.id,
                        anim::Tween::new(start_offset, 0.0, anim::DUR_FAST).ease_in_out(),
                    );
                }
            }
        }
    }

    /// タブドラッグ中のマウス移動（ルートで受ける）。
    /// しきい値を超えたらドラッグ確定とし、挿入位置が変わるたびに
    /// 実際に並び替える（他のタブはスライドして空きを作る）。
    fn on_tab_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &self.tab_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.on_tab_drag_end(cx);
            return;
        }
        let x = f32::from(event.position.x);
        // ドラッグ中にキーボード等でタブ構成が変わっていたらIDで追い直す
        let Some(index) = self.tabs.iter().position(|tab| tab.id == drag.id) else {
            self.tab_drag = None;
            return;
        };
        let grab_offset = drag.grab_offset;
        let bar_left = drag.bar_left;
        let pane = drag.pane;
        let was_active = drag.active;
        if !was_active && (x - drag.start_x).abs() < TAB_DRAG_THRESHOLD {
            return;
        }
        if let Some(drag) = &mut self.tab_drag {
            drag.current_x = x;
            drag.active = true;
            drag.index = index;
        }
        // ジオメトリはペイン内の位置で判定する
        let indices = self.pane_indices(pane);
        let Some(position) = indices.iter().position(|&i| i == index) else {
            self.tab_drag = None;
            return;
        };
        let widths = self.tab_widths(pane);
        let visual_left = tab_drag_visual_left(&widths, position, x - bar_left, grab_offset);
        let target_position = tab_drag_target(&widths, position, visual_left);
        let target = indices[target_position];
        if target != index {
            self.reorder_tab(index, target);
            if let Some(drag) = &mut self.tab_drag {
                drag.index = target;
            }
        }
        cx.notify();
    }

    /// タブをアクティブ化する（クリック確定時）。
    fn activate_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = index;
        self.focused_pane = self.tabs[index].pane;
        self.pane_active[self.focused_pane] = Some(self.tabs[index].id);
        self.target = FocusTarget::Editor;
        self.close_history();
        self.open_menu = None;
        self.scm_stale = true;
        if self.show_scm {
            self.refresh_scm(cx);
        }
    }

    /// タブドラッグの確定。並び替え済みなので、セッションへ順序を保存する。
    /// ドラッグに至らなかった場合は通常のクリックとして、そのタブを開く。
    /// ドラッグ確定時はアクティブタブを切り替えない（掴んだタブも
    /// 通過・ドロップ先のタブも開かない）。
    fn on_tab_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.tab_drag.take() {
            if drag.active {
                self.write_session(cx, false);
            } else if let Some(index) = self.tabs.iter().position(|tab| tab.id == drag.id) {
                self.activate_tab(index, cx);
            }
            cx.notify();
        }
    }

    /// パネル境界のドラッグハンドル（数pxの当たり判定、ホバーでハイライト）。
    fn render_panel_handle(
        &self,
        invert: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dragging = self
            .panel_drag
            .as_ref()
            .is_some_and(|drag| drag.invert == invert);
        div()
            .id(if invert {
                "panel-resize-right"
            } else {
                "panel-resize-left"
            })
            .w(px(PANEL_HANDLE_WIDTH))
            .flex_shrink_0()
            .bg(rgb(palette.bg))
            .cursor_ew_resize()
            .when(dragging, |el| el.bg(rgb(palette.accent)))
            .hover(|style| style.bg(rgb(palette.accent)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.on_panel_handle_down(event, invert, cx);
                }),
            )
    }

    /// ズーム（フォントサイズ連動、14pt=100%）。
    fn zoom_percent(&self) -> i32 {
        (self.config.font_size / 14.0 * 100.0).round() as i32
    }

    fn set_zoom(&mut self, font_size: f32) {
        self.config.font_size = font_size.clamp(8.0, 32.0);
        self.save_config();
        self.ensure_cursor_visible();
    }

    /// UIアニメーションが有効か（設定）。
    fn animations_enabled(&self) -> bool {
        self.config.animations
    }

    /// 左パネルの表示幅（開閉アニメーション中は補間値）。
    fn left_panel_width(&self) -> f32 {
        match &self.left_panel_anim {
            Some(tween) => tween.value().max(0.0),
            None => self.panel_width(),
        }
    }

    /// 左パネルの不透明度（スライドと連動したフェード）。
    fn left_panel_opacity(&self) -> f32 {
        match &self.left_panel_anim {
            Some(tween) => {
                let t = tween.progress();
                if self.left_panel_closing { 1.0 - t } else { t }
            }
            None => 1.0,
        }
    }

    /// 履歴パネルの表示幅（開閉アニメーション中は補間値）。
    fn right_panel_width(&self) -> f32 {
        match &self.right_panel_anim {
            Some(tween) => tween.value().max(0.0),
            None => self.panel_width(),
        }
    }

    fn right_panel_opacity(&self) -> f32 {
        match &self.right_panel_anim {
            Some(tween) => {
                let t = tween.progress();
                if self.history_closing.is_some() {
                    1.0 - t
                } else {
                    t
                }
            }
            None => 1.0,
        }
    }

    /// ソース管理の変更件数（セグメントのバッジ・幅計算用）。
    fn change_count(&self) -> usize {
        self.scm
            .as_ref()
            .map(|scm| scm.status.changes.len())
            .unwrap_or(0)
    }

    /// 左パネルの現在の選択（セグメント表示用。閉じる途中は「なし」）。
    fn left_segment(&self) -> Option<usize> {
        if self.left_panel_closing {
            None
        } else if self.show_explorer {
            Some(0)
        } else if self.show_scm {
            Some(1)
        } else {
            None
        }
    }

    /// ボタンのホバー進行度（0.0=通常、1.0=ホバー中）。
    fn hover_factor(&self, id: &str) -> f32 {
        self.hover_anims
            .get(id)
            .map(|tween| tween.value().clamp(0.0, 1.0))
            .unwrap_or(0.0)
    }

    /// ホバー開始／終了を記録し、背景色をなめらかに遷移させる。
    fn set_hover(&mut self, id: &str, hovered: bool) {
        let current = self.hover_factor(id);
        let duration = if self.animations_enabled() {
            anim::DUR_FAST
        } else {
            Duration::ZERO
        };
        self.hover_anims.insert(
            id.to_string(),
            anim::Tween::new(current, if hovered { 1.0 } else { 0.0 }, duration),
        );
    }

    /// ホバー遷移を反映した背景色。`base` が None なら透明からフェードイン。
    fn hover_bg(&self, id: &str, base: Option<u32>, hover: u32) -> gpui::Rgba {
        let factor = self.hover_factor(id);
        match base {
            Some(base) => rgb(anim::blend_rgb(base, hover, factor)),
            None => gpui::rgba(anim::rgba(hover, factor)),
        }
    }

    /// 設定トグルのつまみ位置（0.0=オフ、1.0=オン。移動中は補間値）。
    fn toggle_value(&self, label: &'static str, value: bool) -> f32 {
        match self.toggle_anims.get(label) {
            Some(tween) => tween.value().clamp(0.0, 1.0),
            None => {
                if value {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    /// トグルが切り替わったことを記録し、つまみを移動させる。
    /// `was` は切替前の値。
    fn note_toggle_anim(&mut self, label: &'static str, was: bool) {
        // 「アニメーション」自身のトグルは、オンにした瞬間も動かす
        if !self.animations_enabled() && label != t("common.animations") {
            self.toggle_anims.remove(label);
            return;
        }
        let current = self.toggle_value(label, was);
        self.toggle_anims.insert(
            label,
            anim::Tween::new(current, if was { 0.0 } else { 1.0 }, anim::DUR_FAST).ease_in_out(),
        );
    }

    /// 履歴パネルを閉じる（アニメーション中は内容を残して縮める）。
    fn close_history(&mut self) {
        if self.history.is_none() {
            return;
        }
        if self.animations_enabled() {
            self.history_closing = self.history.take();
            let current = self.right_panel_width();
            self.right_panel_anim = Some(anim::Tween::new(current, 0.0, anim::DUR_PANEL));
        } else {
            self.history = None;
            self.history_closing = None;
            self.right_panel_anim = None;
        }
    }

    /// 何らかのアニメーションが進行中か。
    fn anim_active(&self) -> bool {
        let running =
            |tween: &Option<anim::Tween>| tween.as_ref().is_some_and(|tween| !tween.done());
        running(&self.left_panel_anim)
            || running(&self.right_panel_anim)
            || running(&self.terminal.anim)
            || running(&self.history_segment_anim)
            || self
                .segment_anim
                .as_ref()
                .is_some_and(|(x, opacity, width)| !x.done() || !opacity.done() || !width.done())
            || self
                .tab_anim
                .as_ref()
                .is_some_and(|(_, _, tween)| !tween.done())
            || self.hover_anims.values().any(|tween| !tween.done())
            || self.toggle_anims.values().any(|tween| !tween.done())
            || self.tab_shift_anims.values().any(|tween| !tween.done())
    }

    /// アニメーション中だけ約60fpsで再描画するティッカー。
    /// 終われば止まるので、通常の編集・入力には影響しない。
    fn ensure_anim_ticker(&mut self, cx: &mut Context<Self>) {
        if self.anim_ticker_running || !self.anim_active() {
            return;
        }
        self.anim_ticker_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.anim_active() {
                        cx.notify();
                        true
                    } else {
                        this.anim_ticker_running = false;
                        // 最終状態を1回描いてから止める
                        cx.notify();
                        false
                    }
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// アニメーション状態の更新（描画の冒頭で呼ぶ）。
    /// 終了した開閉の確定と、セグメント／タブ切替の検知を行う。
    fn update_anim_state(&mut self, cx: &mut Context<Self>) {
        let enabled = self.animations_enabled();
        // 左パネルの開閉完了
        if self
            .left_panel_anim
            .as_ref()
            .is_some_and(|tween| tween.done() || !enabled)
        {
            self.left_panel_anim = None;
            if self.left_panel_closing {
                self.left_panel_closing = false;
                self.show_explorer = false;
                self.show_scm = false;
            }
        }
        // ターミナルパネルの開閉完了
        if self
            .terminal
            .anim
            .as_ref()
            .is_some_and(|tween| tween.done() || !enabled)
        {
            self.terminal.anim = None;
            if self.terminal.closing {
                self.terminal.closing = false;
                self.terminal.open = false;
            }
        }
        // 履歴パネルの開閉完了
        if self
            .right_panel_anim
            .as_ref()
            .is_some_and(|tween| tween.done() || !enabled)
        {
            self.right_panel_anim = None;
            self.history_closing = None;
        }
        // セグメント選択インジケーターの移動検知
        let seg_widths = segment_widths(self.change_count());
        // 言語切替やバッジの桁数変化でセグメント幅が変わったら、進行中／完了済みの
        // アニメーションが持つ旧言語の位置・幅を捨て、現在言語の寸法へ即座に合わせる。
        // （完了したアニメーションを残すと、その最終値が描画され続けてしまう）
        if self.prev_segment_widths != Some(seg_widths) {
            self.segment_anim = None;
            self.prev_segment_widths = Some(seg_widths);
        }
        // 終了したインジケーターアニメーションは破棄し、描画側で現在の寸法から
        // 位置・幅を計算させる（ウィンドウリサイズ等でも常に追従する）。
        if self
            .segment_anim
            .as_ref()
            .is_some_and(|(x, opacity, width)| x.done() && opacity.done() && width.done())
        {
            self.segment_anim = None;
        }
        let segment = self.left_segment();
        if segment != self.prev_segment {
            if enabled {
                let (from_x, from_opacity, from_width) = match &self.segment_anim {
                    Some((x, opacity, width)) => (x.value(), opacity.value(), width.value()),
                    None => (
                        self.prev_segment
                            .map(|i| segment_offset(&seg_widths, i))
                            .unwrap_or(0.0),
                        if self.prev_segment.is_some() {
                            1.0
                        } else {
                            0.0
                        },
                        self.prev_segment
                            .map(|index| seg_widths[index])
                            .unwrap_or(seg_widths[0]),
                    ),
                };
                let to_x = segment
                    .map(|index| segment_offset(&seg_widths, index))
                    .unwrap_or_else(|| {
                        self.prev_segment
                            .map(|index| segment_offset(&seg_widths, index))
                            .unwrap_or(from_x)
                    });
                let to_width = segment.map(|index| seg_widths[index]).unwrap_or(from_width);
                self.segment_anim = Some((
                    anim::Tween::new(from_x, to_x, anim::DUR).ease_in_out(),
                    anim::Tween::new(
                        from_opacity,
                        if segment.is_some() { 1.0 } else { 0.0 },
                        anim::DUR_FAST,
                    ),
                    anim::Tween::new(from_width, to_width, anim::DUR).ease_in_out(),
                ));
            } else {
                self.segment_anim = None;
            }
            self.prev_segment = segment;
        }
        // 履歴セグメントの背景フェード検知
        let history_open = self.history.is_some();
        if history_open != self.prev_history_open {
            if enabled {
                let current = self
                    .history_segment_anim
                    .as_ref()
                    .map(|tween| tween.value())
                    .unwrap_or(if self.prev_history_open { 1.0 } else { 0.0 });
                self.history_segment_anim = Some(anim::Tween::new(
                    current,
                    if history_open { 1.0 } else { 0.0 },
                    anim::DUR_FAST,
                ));
            } else {
                self.history_segment_anim = None;
            }
            self.prev_history_open = history_open;
        }
        // タブ切替の背景フェード検知
        if self.active != self.prev_active {
            if enabled {
                self.tab_anim = Some((
                    self.prev_active,
                    self.active,
                    anim::Tween::new(0.0, 1.0, anim::DUR_FAST),
                ));
            }
            self.prev_active = self.active;
        }
        if self
            .tab_anim
            .as_ref()
            .is_some_and(|(_, _, tween)| tween.done())
        {
            self.tab_anim = None;
        }
        self.toggle_anims.retain(|_, tween| !tween.done());
        self.tab_shift_anims.retain(|_, tween| !tween.done());
        self.ensure_anim_ticker(cx);
    }

    /// ソース管理パネルの開閉（設定に保存）。エクスプローラーとは排他。
    /// 開閉は幅のスライド＋フェード、切替は内容のフェードで見せる。
    fn toggle_scm(&mut self, cx: &mut Context<Self>) {
        if self.show_scm && !self.left_panel_closing {
            // 閉じる（アニメーションが終わるまで表示を残す）
            self.config.show_source_control = false;
            self.save_config();
            if matches!(self.target, FocusTarget::Commit | FocusTarget::StashMessage) {
                self.target = FocusTarget::Editor;
            }
            if self.animations_enabled() {
                self.left_panel_closing = true;
                let current = self.left_panel_width();
                self.left_panel_anim = Some(anim::Tween::new(current, 0.0, anim::DUR_PANEL));
            } else {
                self.show_scm = false;
            }
            return;
        }
        // 開く／エクスプローラーから切り替える／閉じる途中から開き直す
        let switching = self.show_explorer && !self.left_panel_closing;
        let current = if self.show_explorer || self.show_scm {
            self.left_panel_width()
        } else {
            0.0
        };
        self.show_scm = true;
        self.show_explorer = false;
        self.left_panel_closing = false;
        self.config.show_source_control = true;
        self.config.show_explorer = false;
        self.save_config();
        self.left_panel_anim = if self.animations_enabled() && !switching {
            Some(anim::Tween::new(
                current,
                self.panel_width(),
                anim::DUR_PANEL,
            ))
        } else {
            None
        };
        self.refresh_scm(cx);
    }

    /// エクスプローラーパネルの開閉（設定に保存）。ソース管理とは排他。
    fn toggle_explorer(&mut self, cx: &mut Context<Self>) {
        if self.show_explorer && !self.left_panel_closing {
            self.config.show_explorer = false;
            self.save_config();
            if self.animations_enabled() {
                self.left_panel_closing = true;
                let current = self.left_panel_width();
                self.left_panel_anim = Some(anim::Tween::new(current, 0.0, anim::DUR_PANEL));
            } else {
                self.show_explorer = false;
            }
            return;
        }
        let switching = self.show_scm && !self.left_panel_closing;
        let current = if self.show_explorer || self.show_scm {
            self.left_panel_width()
        } else {
            0.0
        };
        self.show_explorer = true;
        self.show_scm = false;
        self.left_panel_closing = false;
        self.config.show_explorer = true;
        self.config.show_source_control = false;
        if matches!(self.target, FocusTarget::Commit | FocusTarget::StashMessage) {
            self.target = FocusTarget::Editor;
        }
        self.ensure_explorer_root(cx);
        // エクスプローラーを開いた時点でgit状態・履歴を先読みする
        self.preload_scm(cx);
        self.save_config();
        self.left_panel_anim = if self.animations_enabled() && !switching {
            Some(anim::Tween::new(
                current,
                self.panel_width(),
                anim::DUR_PANEL,
            ))
        } else {
            None
        };
    }

    /// エクスプローラーのルートが未設定なら、設定値→現在のファイルの
    /// gitリポジトリルート→ファイルのあるフォルダ、の順で決める。
    fn ensure_explorer_root(&mut self, cx: &mut Context<Self>) {
        if self.explorer.root.is_some() {
            return;
        }
        let saved = PathBuf::from(&self.config.explorer_root);
        let root = if !self.config.explorer_root.is_empty() && saved.is_dir() {
            Some(saved)
        } else {
            self.tab().path.as_ref().and_then(|path| {
                git::repo_root_for(path).or_else(|| path.parent().map(|p| p.to_path_buf()))
            })
        };
        if let Some(root) = root {
            self.explorer.set_root(root);
            // ルートが決まった時点でgit状態・履歴を先読みする
            self.scm_stale = true;
            self.refresh_scm(cx);
        }
    }

    /// git状態・履歴が古ければバックグラウンドで先読みする。
    /// エクスプローラーを開いた時点で呼ぶことで、ソース管理パネルを
    /// 開いたとき即表示できる。取得済みで新しい場合は何もしない。
    fn preload_scm(&mut self, cx: &mut Context<Self>) {
        if self.scm_stale && !self.scm_loading {
            self.refresh_scm(cx);
        }
    }

    /// Markdown表示モードを切り替える（.mdファイルのみ）。
    fn set_md_mode(&mut self, mode: MdMode) {
        if self.tab().is_markdown() {
            self.tab_mut().md_mode = mode;
            self.target = FocusTarget::Editor;
        } else {
            self.status = t("msg.markdown_preview_md_only").to_string();
        }
    }

    /// Ctrl+Shift+V: 編集→分割→プレビュー→編集 の順に切り替える。
    fn cycle_md_mode(&mut self) {
        let next = match self.tab().md_mode {
            MdMode::Edit => MdMode::Split,
            MdMode::Split => MdMode::Preview,
            MdMode::Preview => MdMode::Edit,
        };
        self.set_md_mode(next);
    }

    /// 行操作（複製・移動・コメント・削除・挿入）を実行する。
    fn line_op(&mut self, action: MenuAction) {
        if self.tab().loading || self.tab().is_readonly() {
            return;
        }
        self.target = FocusTarget::Editor;
        let tab = self.tab_mut();
        match action {
            MenuAction::DuplicateLines => tab.buffer.duplicate_lines(),
            MenuAction::MoveLineUp => tab.buffer.move_lines(-1),
            MenuAction::MoveLineDown => tab.buffer.move_lines(1),
            MenuAction::DeleteLines => tab.buffer.delete_lines(),
            MenuAction::InsertLineBelow => tab.buffer.insert_line_below(),
            MenuAction::InsertLineAbove => tab.buffer.insert_line_above(),
            MenuAction::ToggleComment => {
                let ext = tab
                    .path
                    .as_ref()
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                match editor::comment_style_for_extension(&ext) {
                    Some(style) => tab.buffer.toggle_comment(style),
                    None => {
                        self.status = t("msg.comment_unknown").to_string();
                        return;
                    }
                }
            }
            _ => return,
        }
        self.mark_dirty();
    }

    /// 入力・カーソル移動時に点滅を表示状態から再開する。
    fn reset_caret_blink(&mut self) {
        self.caret_blink_on = true;
        self.caret_activity = Instant::now();
    }

    /// カーソルを表示するか（IME変換中は常時表示）。
    fn caret_visible(&self) -> bool {
        self.caret_blink_on || self.marked_utf16.is_some()
    }

    /// 失敗をエラーダイアログで明確に表示する（コピー可能、消えない）。
    /// ステータスバーにも1行目を出す。同じ内容が既に表示／キューに
    /// あれば重複させない（定期取得の失敗で積み上がらないように）。
    fn show_error(&mut self, title: String, message: String) {
        let message = message.trim().to_string();
        let message = if message.is_empty() {
            t("msg.unknown_error").to_string()
        } else {
            message
        };
        self.status = format!("{title}: {}", message.lines().next().unwrap_or_default());
        if self
            .error_dialogs
            .iter()
            .any(|dialog| dialog.title == title && dialog.message == message)
        {
            return;
        }
        // キューが際限なく伸びないよう上限を付ける
        if self.error_dialogs.len() >= 5 {
            self.error_dialogs.pop_back();
        }
        self.error_dialogs.push_back(ErrorDialog {
            title,
            message,
            copied: false,
        });
    }

    fn close_error_dialog(&mut self) {
        self.error_dialogs.pop_front();
    }

    /// 自動保存と復旧ファイル書き出しの定期処理。
    fn start_background_loop(&self, cx: &mut Context<Self>) {
        // カーソル点滅（約500ms周期）。フェーズが変わったときだけ再描画する。
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let phase = (this.caret_activity.elapsed().as_millis() / 500) % 2 == 0;
                    if phase != this.caret_blink_on {
                        this.caret_blink_on = phase;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let alive = this.update(cx, |this, cx| {
                    this.periodic(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn periodic(&mut self, cx: &mut Context<Self>) {
        // ウィンドウ状態の保存（リサイズ・移動・最大化の変化を2秒ごとに）
        if self.window_state_dirty {
            self.window_state_dirty = false;
            self.save_config();
        }
        // アップデートの定期確認（6時間おき、設定ONのときだけ）
        self.update_periodic(cx);
        // ステータスメッセージは6秒で既定表示に戻す（永久に残さない）
        if self.status != self.status_last {
            self.status_last = self.status.clone();
            self.status_since = Instant::now();
        } else if self.status != "SagamiCode"
            && self.status_since.elapsed() >= Duration::from_secs(6)
        {
            self.status = "SagamiCode".to_string();
            self.status_last = self.status.clone();
            self.status_since = Instant::now();
            cx.notify();
        }
        self.check_external_changes(cx);
        // エクスプローラーの外部変更（作成・削除・改名）を反映する
        if self.show_explorer
            && let Some(root) = self.explorer.root.clone()
        {
            if root.is_dir() {
                self.explorer_root_missing_notified = false;
                if self.explorer.refresh_changed_dirs() {
                    cx.notify();
                }
            } else if !self.explorer_root_missing_notified {
                self.explorer_root_missing_notified = true;
                self.status = tf("msg.file_deleted", &[("path", &root.display().to_string())]);
                cx.notify();
            }
        }
        // SCM表示中は作業ツリーの外部編集も拾う（.gitスタンプでは
        // 検知できないため、間隔を空けてstatusを取り直す）
        if self.show_scm
            && !self.scm_loading
            && self.git_busy.is_none()
            && self.last_scm_poll.elapsed() >= Duration::from_secs(10)
        {
            self.last_scm_poll = Instant::now();
            self.refresh_scm(cx);
        }
        // セッション（開いているタブ）とクラッシュ復旧用未保存タブを退避する。
        // どちらも変化があったときだけバックグラウンドで書き出す。
        self.write_session(cx, false);
        self.write_recovery(cx);
        // 外部（ターミナル等）でのgit操作を検知する。
        // .gitのHEAD・refs・indexのスタンプ（ファイル読みのみ、gitプロセス
        // なし）が変わっていたら、パネル・タブのgit状態を再取得する。
        if (self.show_scm || self.show_explorer || self.tabs.iter().any(|t| t.is_diff()))
            && self.git_busy.is_none()
            && let Some(path) = self.active_repo_path()
            && let Some(stamp) = git::repo_stamp(&path)
            && self.scm_stamp != Some(stamp)
        {
            self.scm_stamp = Some(stamp);
            self.explorer.ignore_dirty = true;
            let index = self.active;
            self.refresh_tab_git(index, cx);
            self.refresh_scm(cx);
        }
        // タブ切替・保存などで古くなったgit状態を追いつかせる
        // （エクスプローラー表示中も先読みを維持する）
        if (self.show_scm || self.show_explorer) && self.scm_stale && !self.scm_loading {
            self.refresh_scm(cx);
        }
        if self.config.autosave
            && self.last_autosave.elapsed() >= Duration::from_secs(self.config.autosave_secs.max(5))
        {
            self.last_autosave = Instant::now();
            let mut saved = 0;
            // 自動保存は外部変更のあるタブを上書きしない
            // （save_tab側でもstamp不一致を弾くが、確認中タブは明示除外）
            let ids: Vec<u64> = self.tabs.iter().map(|tab| tab.id).collect();
            for id in ids {
                let Some(index) = self.tab_index_by_id(id) else {
                    continue;
                };
                if self.tabs[index].dirty
                    && self.tabs[index].path.is_some()
                    && self.external_confirm != Some(id)
                    && self.save_tab(index, false, cx)
                {
                    saved += 1;
                }
            }
            if saved > 0 {
                self.status = tf("msg.autosaved", &[("count", &saved.to_string())]);
                if self.show_scm {
                    self.refresh_scm(cx);
                }
                cx.notify();
            }
        }
    }

    // ---------- タブ操作 ----------

    fn tab_index_by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// モーダルダイアログ表示中か（背後の編集・IMEを止める）。
    fn modal_open(&self) -> bool {
        !self.error_dialogs.is_empty()
            || self.confirm.is_some()
            || self.discard_confirm.is_some()
            || self.external_confirm.is_some()
            || self.explorer.delete_confirm.is_some()
            || self.recovery_offer
            || self.preview.is_some()
            || self.github_dialog.is_some()
            || self.github_login_dialog
            || self.branch_dialog.is_some()
            || self.update.dialog_open
            || self.setup.is_some()
    }

    /// 未使用の無題番号（閉じた番号の再利用による重複表示を防ぐ）。
    fn next_untitled_number(&mut self) -> usize {
        let used_max = self
            .tabs
            .iter()
            .filter_map(|tab| tab.untitled_number)
            .max()
            .unwrap_or(0);
        self.untitled_counter = self.untitled_counter.max(used_max) + 1;
        self.untitled_counter
    }

    fn new_tab(&mut self) {
        let number = self.next_untitled_number();
        let encoding = Encoding::from_name(&self.config.save_encoding).unwrap_or(Encoding::Utf8);
        let mut tab = Tab::new_untitled(number, encoding);
        tab.pane = self.focused_pane;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.pane_active[self.focused_pane] = Some(self.tabs[self.active].id);
        self.target = FocusTarget::Editor;
        self.scm_stale = true;
    }

    fn request_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.dirty {
            self.confirm = Some(Confirm::CloseTab(tab.id));
        } else {
            self.do_close_tab(index);
        }
    }

    fn do_close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(index);
        let was_active = index == self.active;
        // 閉じたタブを指す確認ダイアログは取り下げる（別タブを操作しない）
        if matches!(self.confirm, Some(Confirm::CloseTab(id) | Confirm::ReloadTab(id)) if id == closed.id)
        {
            self.confirm = None;
        }
        if self.external_confirm == Some(closed.id) {
            self.external_confirm = None;
        }
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.tab_id == closed.id)
        {
            self.preview = None;
        }
        if self
            .history
            .as_ref()
            .is_some_and(|history| history.tab_id == closed.id)
        {
            self.close_history();
        }
        if self.tabs.is_empty() {
            let number = self.next_untitled_number();
            let encoding =
                Encoding::from_name(&self.config.save_encoding).unwrap_or(Encoding::Utf8);
            self.tabs.push(Tab::new_untitled(number, encoding));
            self.active = 0;
            self.focused_pane = 0;
            self.pane_active = [Some(self.tabs[0].id), None];
        } else if was_active {
            // 同じペインの隣のタブへ移る（ペインが空になれば反対側へ。
            // 分割解除自体は normalize_panes が行う）
            let same_pane: Vec<usize> = self.pane_indices(closed.pane);
            self.active = if let Some(&next) = same_pane
                .iter()
                .find(|&&i| i >= index)
                .or_else(|| same_pane.last())
            {
                next
            } else {
                self.pane_active_index(1 - closed.pane).unwrap_or(0)
            };
            self.focused_pane = self.tabs[self.active].pane;
            self.pane_active[self.focused_pane] = Some(self.tabs[self.active].id);
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        // 閉じたタブがペインのアクティブだった場合は付け替える
        for pane in 0..2 {
            if self.pane_active[pane] == Some(closed.id) {
                self.pane_active[pane] = self
                    .tabs
                    .iter()
                    .find(|tab| tab.pane == pane)
                    .map(|tab| tab.id);
            }
        }
        if was_active {
            self.close_history();
        }
        self.scm_stale = true;
    }

    /// 終了要求。未保存・実行中ターミナルがあれば確認を出して
    /// false（閉じない）。閉じてよければ後始末をして true を返す
    /// （呼び出し側が閉じる）。確認文・ボタンは状態に応じて
    /// render_confirm 側で出し分ける。
    fn request_quit(&mut self, window: &mut Window) -> bool {
        if self.allow_close {
            return true;
        }
        let dirty = self.tabs.iter().any(|t| t.dirty);
        // 「次回から表示しない」済みなら実行中ターミナルだけでは止めない
        // （未保存変更がある場合はそちらの確認は出す）
        let terminal_needs_confirm =
            self.any_terminal_unfinished() && self.config.confirm_quit_with_running_terminal;
        if dirty || terminal_needs_confirm {
            self.quit_terminal_dont_ask_again = false;
            self.confirm = Some(Confirm::Quit);
            return false;
        }
        self.sync_window_state(window);
        self.finish_quit(false);
        true
    }

    /// 確認済み終了の後始末（セッション書き出し・ターミナル終了）。
    fn finish_quit(&mut self, discard_dirty: bool) {
        self.allow_close = true;
        // ウィンドウ状態を次回起動へ引き継ぐ
        if self.window_state_dirty {
            self.window_state_dirty = false;
            self.save_config();
        }
        if !self.session_suppressed {
            self.write_session_sync(discard_dirty);
            self.cleanup_recovery();
        }
        self.kill_all_terminals();
    }

    // ---------- 開く・保存 ----------

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        self.open_path_opts(path, OpenOpts::default(), cx)
    }

    /// ファイルを非同期で開く。タブは即座に作り（読み込み中表示）、
    /// 読み込み・デコード・バッファ構築とgit取得はバックグラウンドで行う。
    /// 大きなファイルやgitリポジトリ内でもUIを塞がない。
    fn open_path_opts(
        &mut self,
        path: PathBuf,
        mut opts: OpenOpts,
        cx: &mut Context<Self>,
    ) -> bool {
        if path.is_dir() {
            self.explorer_set_root(path, cx);
            if !self.show_explorer {
                self.show_explorer = true;
                self.show_scm = false;
            }
            return true;
        }
        // 正規化パスで同一ファイルの重複タブを防ぐ（相対/絶対・大小文字・リンク）
        if let Some(index) = self.tabs.iter().position(|t| {
            t.path
                .as_ref()
                .is_some_and(|existing| paths_equal(existing, &path))
        }) {
            self.active = index;
            self.status = tf("msg.already_open", &[("path", &path.display().to_string())]);
            return true;
        }
        // 画像拡張子は画像プレビュータブで開く（マジックバイト確認は
        // 読み込み側で行い、不一致ならタブを閉じて拒否する）。
        // セッションの未保存テキストが付いていても画像として開く
        // （画像タブは未保存状態にならないため、通常は起こらない）。
        let image_kind = image_tab::kind_for_path(&path);
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let encoding = opts.encoding.unwrap_or_else(|| {
            Encoding::from_name(&self.config.save_encoding).unwrap_or(Encoding::Utf8)
        });
        let mut tab = Tab {
            id: next_tab_id(),
            born: Instant::now(),
            buffer: Buffer::new(),
            path: Some(path.clone()),
            title,
            untitled_number: None,
            encoding,
            newline: opts.newline.unwrap_or(Newline::Lf),
            dirty: false,
            scroll_line: opts.scroll_line,
            scroll_col: opts.scroll_col,
            scroll_sub: 0,
            git: None,
            diff: HashMap::new(),
            loading: opts.dirty_text.is_none() || image_kind.is_some(),
            git_seq: 0,
            md_mode: MdMode::Edit,
            disk_stamp: file_stamp(&path),
            external_ack_stamp: None,
            deleted_notified: false,
            reload_seq: 0,
            reloading: false,
            has_bom: false,
            disk_hash: None,
            diff_tab: None,
            image_tab: image_kind.map(image_tab::ImageTabState::new),
            pane: 0,
            sync_id: 0,
            synced_buffer_id: 0,
            synced_version: 0,
        };
        let has_dirty_text = opts.dirty_text.is_some() && image_kind.is_none();
        if has_dirty_text && let Some(text) = opts.dirty_text.take() {
            // セッション復元の未保存内容（ファイルは読まない）
            tab.buffer = Buffer::from_string(text);
            tab.buffer.set_cursor(opts.cursor, false);
            tab.dirty = true;
        }
        // フォーカスペインで開く
        tab.pane = self.focused_pane;
        // 空の無題タブ1枚だけなら置き換える（diff／画像タブは置き換えない）
        let index = if self.tabs.len() == 1
            && self.tabs[0].path.is_none()
            && !self.tabs[0].dirty
            && !self.tabs[0].is_readonly()
        {
            self.tabs[0] = tab;
            self.active = 0;
            0
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
            self.tabs.len() - 1
        };
        self.pane_active[self.focused_pane] = Some(self.tabs[index].id);
        self.config.push_recent(&path.to_string_lossy());
        self.save_config();
        self.target = FocusTarget::Editor;
        self.scm_stale = true;
        if has_dirty_text {
            self.status = tf("msg.opened", &[("path", &path.display().to_string())]);
            self.refresh_tab_git(index, cx);
            return true;
        }
        self.status = tf("msg.loading_path", &[("path", &path.display().to_string())]);
        let tab_id = self.tabs[index].id;
        if let Some(kind) = image_kind {
            // 画像の読み込み・デコード検証・縮小はバックグラウンドで行う
            self.tabs[index].image_tab.as_mut().unwrap().seq += 1;
            let seq = self.tabs[index].image_tab.as_ref().unwrap().seq;
            let load_path = path.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { image_tab::read_image_file(&load_path, kind) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let Some(index) = this.tab_index_by_id(tab_id) else {
                        return;
                    };
                    if !this.tabs[index].loading
                        || this.tabs[index]
                            .image_tab
                            .as_ref()
                            .is_none_or(|state| state.seq != seq)
                    {
                        return;
                    }
                    match result {
                        Ok(loaded) => {
                            let tab = &mut this.tabs[index];
                            tab.loading = false;
                            tab.disk_stamp = loaded.stamp;
                            tab.disk_hash = Some(loaded.hash);
                            tab.deleted_notified = false;
                            if let Some(state) = &mut tab.image_tab {
                                state.image = Some(loaded.image);
                                state.width = loaded.width;
                                state.height = loaded.height;
                                state.file_size = loaded.file_size;
                                state.error = None;
                            }
                            this.status =
                                tf("msg.opened", &[("path", &path.display().to_string())]);
                            this.refresh_tab_git(index, cx);
                            if this.show_scm {
                                this.refresh_scm(cx);
                            }
                        }
                        Err(message) => {
                            // 開けなかったプレースホルダタブを取り除く
                            this.do_close_tab(index);
                            this.status = message;
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return true;
        }
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read_text_file(&load_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(index) = this.tab_index_by_id(tab_id) else {
                    return;
                };
                if !this.tabs[index].loading {
                    return;
                }
                match result {
                    Ok((mut buffer, encoding, newline, stamp, hash, bom)) => {
                        // 読み込み中に編集されていたら上書きしない
                        if this.tabs[index].dirty {
                            let tab = &mut this.tabs[index];
                            tab.loading = false;
                            tab.disk_stamp = stamp;
                            tab.disk_hash = Some(hash);
                            this.status = t("msg.reload_blocked_dirty").to_string();
                            cx.notify();
                            return;
                        }
                        buffer.set_cursor(opts.cursor, false);
                        let tab = &mut this.tabs[index];
                        tab.buffer = buffer;
                        tab.encoding = encoding;
                        tab.newline = newline;
                        tab.loading = false;
                        tab.disk_stamp = stamp;
                        tab.disk_hash = Some(hash);
                        tab.has_bom = bom;
                        tab.deleted_notified = false;
                        this.status = tf("msg.opened", &[("path", &path.display().to_string())]);
                        this.refresh_tab_git(index, cx);
                        if this.show_scm {
                            this.refresh_scm(cx);
                        }
                    }
                    Err(message) => {
                        // 読み込めなかったプレースホルダタブを取り除く
                        // （編集中なら内容を失わないよう残す）
                        if this.tabs[index].dirty {
                            this.tabs[index].loading = false;
                        } else {
                            this.do_close_tab(index);
                        }
                        this.status = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// タブのgit状態・差分ガターをバックグラウンドで取得する。
    /// 巨大ファイルでは差分ガター計算を省略する。
    fn refresh_tab_git(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let tab_id = tab.id;
        let Some(path) = tab.path.clone() else {
            tab.git = None;
            tab.diff.clear();
            return;
        };
        tab.git_seq += 1;
        let seq = tab.git_seq;
        let line_count = tab.buffer.line_count();
        let want_diff = line_count <= 50_000 && !tab.is_image();
        let git_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::tab_git(&git_path, Some(line_count), want_diff) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.git_seq == seq)
                {
                    match result {
                        Some((info, diff)) => {
                            tab.git = Some(GitState {
                                branch: info.branch,
                                dirty: info.dirty,
                                untracked: info.untracked,
                            });
                            tab.diff = diff;
                        }
                        None => {
                            tab.git = None;
                            tab.diff.clear();
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_open(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            cx.spawn(async move |this, cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { file_dialog::pick_text_blocking() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match picked {
                        Ok(Some(path)) => {
                            this.open_path(path, cx);
                        }
                        Ok(None) => {}
                        Err(_) => {
                            this.status = t("msg.dialog_failed").to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(not(windows))]
        {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some(t("common.open_file").into()),
            });
            cx.spawn(async move |this, cx| {
                let result = receiver.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(Ok(Some(paths))) => {
                            for path in paths {
                                this.open_path(path, cx);
                            }
                        }
                        Ok(Ok(None)) => {}
                        _ => {
                            this.status = t("msg.dialog_failed").to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// タブを保存する。manual=true の手動保存ではgit自動コミットも行う。
    /// 外部変更・文字コード損失・書き込み失敗時は保存せず false を返す
    /// （呼び出し側はタブを閉じたり終了したりしないこと）。
    fn save_tab(&mut self, index: usize, manual: bool, cx: &mut Context<Self>) -> bool {
        self.save_tab_inner(index, manual, false, cx)
    }

    /// `force_external` は名前を付けて保存でユーザーが保存先を選んだ場合のみ。
    fn save_tab_inner(
        &mut self,
        index: usize,
        manual: bool,
        force_external: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        // 読み取り専用タブ（diff／画像）は絶対に書き込まない
        if tab.is_readonly() {
            if tab.is_image() {
                self.status = t("msg.image_readonly").to_string();
            }
            return false;
        }
        if tab.loading || tab.reloading {
            self.status = t("msg.loading_wait_save").to_string();
            return false;
        }
        let Some(path) = tab.path.clone() else {
            return false;
        };
        let tab_id = tab.id;
        // 保存直前に外部変更を再確認する（自動保存・手動保存とも）。
        if !force_external {
            let stamp = file_stamp(&path);
            match (tab.disk_stamp, stamp) {
                (Some(known), Some(current))
                    if known != current && tab.external_ack_stamp != Some(current) =>
                {
                    // touchだけ（内容同一）なら基準を更新して保存を続ける
                    let same_content = tab.disk_hash.is_some()
                        && current.1 == known.1
                        && current.1 <= 4 * 1024 * 1024
                        && std::fs::read(&path)
                            .map(|bytes| content_hash(&bytes) == tab.disk_hash.unwrap())
                            .unwrap_or(false);
                    if same_content {
                        self.tabs[index].disk_stamp = Some(current);
                    } else {
                        self.status = tf(
                            "msg.external_changed_save_blocked",
                            &[("path", &path.display().to_string())],
                        );
                        if manual && self.external_confirm.is_none() {
                            self.external_confirm = Some(tab_id);
                        }
                        return false;
                    }
                }
                (Some(_), None) => {
                    // 削除されていた。自動保存で勝手に再作成しない。
                    // 手動保存はユーザーの明示操作として再作成を許す。
                    if !manual {
                        return false;
                    }
                }
                (None, Some(current)) if tab.dirty && tab.external_ack_stamp != Some(current) => {
                    // 基準不明（復旧タブ等）で既存ファイルがある場合は
                    // 上書き前に確認する
                    self.status = tf(
                        "msg.external_changed_save_blocked",
                        &[("path", &path.display().to_string())],
                    );
                    if manual && self.external_confirm.is_none() {
                        self.external_confirm = Some(tab_id);
                    }
                    return false;
                }
                _ => {}
            }
        }
        let text = self.tabs[index].buffer.text();
        let encoding = self.tabs[index].encoding;
        let version = self.tabs[index].buffer.version();
        // BOM保持: UTF-8は開いたときの有無を引き継ぐ。UTF-16は従来どおり
        // 常にBOM付き（BOMなしUTF-16は開く側で拒否するため）。
        let bom = match encoding {
            Encoding::Utf8 => self.tabs[index].has_bom,
            Encoding::Utf16Le | Encoding::Utf16Be => true,
            _ => false,
        };
        // 表せない文字がある場合は置換せず保存を中止する
        let bytes = match textio::encode_checked(&text, encoding, self.tabs[index].newline, bom) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.status = tf(
                    "msg.encoding_lossy_blocked",
                    &[("encoding", encoding.name())],
                );
                return false;
            }
        };
        let hash = content_hash(&bytes);
        if let Err(e) = atomic_write_bytes(&path, &bytes) {
            self.status = tf("msg.save_failed", &[("error", &e.to_string())]);
            return false;
        }
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return true;
        };
        // 同期書き込み中に編集は入らないが、版番号が変わっていたら
        // dirtyを落とさない（念のため）
        if self.tabs[index].buffer.version() == version {
            self.tabs[index].dirty = false;
        }
        self.tabs[index].disk_stamp = file_stamp(&path);
        self.tabs[index].disk_hash = Some(hash);
        self.tabs[index].external_ack_stamp = None;
        self.tabs[index].deleted_notified = false;
        if encoding != Encoding::Utf8 {
            self.tabs[index].has_bom = false;
        }
        // 同一文書の複製タブの未保存表示・ディスク状態も揃える
        self.sync_siblings_after_save(index);
        self.status = tf("msg.saved", &[("path", &path.display().to_string())]);
        self.scm_stale = true;
        if manual || path.file_name().is_some_and(|name| name == ".gitignore") {
            self.explorer.ignore_dirty = true;
        }
        if manual && self.config.git_auto_commit {
            let name = self.tabs[index].title.clone();
            self.queue_auto_commit(path, name, cx);
        } else {
            self.refresh_tab_git(index, cx);
        }
        true
    }

    /// 自動コミットをgit_busy直列化の中に入れる（他git操作と競合させない）。
    fn queue_auto_commit(&mut self, path: PathBuf, name: String, cx: &mut Context<Self>) {
        if self.git_busy.is_some() {
            if let Some(existing) = self
                .pending_auto_commits
                .iter_mut()
                .find(|(existing, _)| paths_equal(existing, &path))
            {
                existing.1 = name;
            } else {
                self.pending_auto_commits.push((path, name));
            }
            return;
        }
        self.start_auto_commit(path, name, cx);
    }

    fn start_auto_commit(&mut self, path: PathBuf, name: String, cx: &mut Context<Self>) {
        self.git_busy = Some(t("common.commit"));
        let commit_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    git::auto_commit(&commit_path, &git::default_commit_message(&name))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git_busy = None;
                match result {
                    Ok(message) => {
                        this.status = tf(
                            "msg.saved_with_message",
                            &[
                                ("path", &path.display().to_string()),
                                ("message", &localize_git_message(&message)),
                            ],
                        );
                    }
                    Err(e) => {
                        this.show_error(
                            t("error.auto_commit_failed").to_string(),
                            localize_git_message(&e),
                        );
                    }
                }
                if let Some(index) = this.tabs.iter().position(|t| {
                    t.path
                        .as_ref()
                        .is_some_and(|existing| paths_equal(existing, &path))
                }) {
                    this.refresh_tab_git(index, cx);
                }
                if this.show_scm {
                    this.refresh_scm(cx);
                }
                this.drain_pending_auto_commits(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn drain_pending_auto_commits(&mut self, cx: &mut Context<Self>) {
        if self.git_busy.is_none() && !self.pending_auto_commits.is_empty() {
            let (path, name) = self.pending_auto_commits.remove(0);
            self.start_auto_commit(path, name, cx);
        }
    }

    /// 外部変更チェック（定期処理から呼ぶ）。
    /// 未編集タブは自動再読込、編集中タブは確認ダイアログを出す。
    /// 削除→再作成も外部変更として扱う。
    fn check_external_changes(&mut self, cx: &mut Context<Self>) {
        // diffタブは対象ファイル／indexが変わったら再取得する
        // （外部stage/commitでも更新される）
        for index in 0..self.tabs.len() {
            let Some(diff) = &self.tabs[index].diff_tab else {
                continue;
            };
            if diff.loading {
                continue;
            }
            let stamp = file_stamp(&diff.root.join(&diff.rel_path));
            let idx = index_stamp(&diff.root);
            if stamp != diff.stamp || (idx.is_some() && idx != diff.index_stamp) {
                self.fetch_diff_tab(index, false, cx);
                if self.show_scm {
                    self.refresh_scm(cx);
                }
            }
        }
        let ids: Vec<u64> = self.tabs.iter().map(|tab| tab.id).collect();
        for id in ids {
            let Some(index) = self.tab_index_by_id(id) else {
                continue;
            };
            let tab = &self.tabs[index];
            let Some(path) = tab.path.clone() else {
                continue;
            };
            if tab.loading || tab.reloading || tab.is_diff() {
                continue;
            }
            let stamp = file_stamp(&path);
            match stamp {
                None => {
                    if tab.disk_stamp.is_some() && !tab.deleted_notified {
                        self.tabs[index].deleted_notified = true;
                        // disk_stampは保持する（再作成を検知するため）
                        self.status =
                            tf("msg.file_deleted", &[("path", &path.display().to_string())]);
                        cx.notify();
                    }
                }
                Some(stamp) => {
                    let recreated = self.tabs[index].deleted_notified;
                    if recreated {
                        self.tabs[index].deleted_notified = false;
                    }
                    let tab = &self.tabs[index];
                    let changed = recreated
                        || match tab.disk_stamp {
                            None => tab.dirty,
                            Some(known) => known != stamp,
                        };
                    if !changed {
                        if tab.disk_stamp.is_none() && !tab.dirty {
                            self.tabs[index].disk_stamp = Some(stamp);
                        }
                        continue;
                    }
                    if tab.external_ack_stamp == Some(stamp) && !recreated {
                        continue;
                    }
                    // touchだけ（内容同一）なら基準更新のみ
                    if !recreated
                        && tab.disk_hash.is_some()
                        && tab.disk_stamp.is_some_and(|known| known.1 == stamp.1)
                        && stamp.1 <= 4 * 1024 * 1024
                        && std::fs::read(&path)
                            .map(|bytes| content_hash(&bytes) == tab.disk_hash.unwrap())
                            .unwrap_or(false)
                    {
                        self.tabs[index].disk_stamp = Some(stamp);
                        continue;
                    }
                    if !self.tabs[index].dirty {
                        self.reload_tab_auto(index, cx);
                    } else if self.external_confirm.is_none() && self.confirm.is_none() {
                        self.external_confirm = Some(id);
                        cx.notify();
                    }
                }
            }
        }
    }

    /// 明示的な再読込（パレット等）。未保存なら確認する。
    fn reload_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.dirty {
            self.confirm = Some(Confirm::ReloadTab(tab.id));
            return;
        }
        self.reload_tab_inner(index, false, cx);
    }

    /// 外部変更による自動再読込（未編集タブのみ呼ばれる）。
    fn reload_tab_auto(&mut self, index: usize, cx: &mut Context<Self>) {
        self.reload_tab_inner(index, false, cx);
    }

    /// 再読込本体。`force` は確認済み（外部変更ダイアログ／再読込確認）の場合。
    /// 読み込み中に編集されたら結果を捨てて編集を守る。
    fn reload_tab_inner(&mut self, index: usize, force: bool, cx: &mut Context<Self>) {
        if self.tabs.get(index).is_some_and(|tab| tab.is_image()) {
            self.reload_image_tab(index, force, cx);
            return;
        }
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.loading || tab.reloading {
            return;
        }
        let Some(path) = tab.path.clone() else {
            return;
        };
        let tab_id = tab.id;
        let captured_version = tab.buffer.version();
        let captured_dirty = tab.dirty;
        self.tabs[index].reload_seq += 1;
        let seq = self.tabs[index].reload_seq;
        self.tabs[index].reloading = true;
        if force {
            self.tabs[index].external_ack_stamp = None;
        }
        let cursor = self.tabs[index].buffer.cursor();
        let scroll_line = self.tabs[index].scroll_line;
        let scroll_col = self.tabs[index].scroll_col;
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read_text_file(&load_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(index) = this.tab_index_by_id(tab_id) else {
                    return;
                };
                if this.tabs[index].reload_seq != seq {
                    return;
                }
                this.tabs[index].reloading = false;
                // 読み込み中に編集が入っていたら破棄しない
                let edited_during = this.tabs[index].buffer.version() != captured_version
                    || (this.tabs[index].dirty && !captured_dirty);
                if edited_during {
                    this.status = t("msg.reload_blocked_dirty").to_string();
                    if this.external_confirm.is_none() {
                        this.external_confirm = Some(tab_id);
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok((mut buffer, encoding, newline, stamp, hash, bom)) => {
                        buffer.set_cursor(cursor, false);
                        let tab = &mut this.tabs[index];
                        tab.buffer = buffer;
                        tab.encoding = encoding;
                        tab.newline = newline;
                        tab.dirty = false;
                        tab.disk_stamp = stamp;
                        tab.disk_hash = Some(hash);
                        tab.has_bom = bom;
                        tab.external_ack_stamp = None;
                        tab.deleted_notified = false;
                        tab.scroll_line =
                            scroll_line.min(tab.buffer.line_count().saturating_sub(1));
                        tab.scroll_col = scroll_col;
                        this.status = tf(
                            "msg.external_reloaded",
                            &[("path", &path.display().to_string())],
                        );
                        this.scm_stale = true;
                        this.explorer.ignore_dirty = true;
                        this.refresh_tab_git(index, cx);
                        if this.show_scm {
                            this.refresh_scm(cx);
                        }
                    }
                    Err(message) => {
                        // 失敗したstampを了承済みにして定期再試行の嵐を止める
                        // （手動再読込ではforceで再試行できる）
                        this.tabs[index].external_ack_stamp = file_stamp(&path);
                        this.status = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 画像タブの再読込（外部変更・明示再読込）。失敗しても旧画像を
    /// 表示したまま理由を知らせ、同じ変更で再試行を繰り返さない。
    fn reload_image_tab(&mut self, index: usize, force: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.loading || tab.reloading {
            return;
        }
        let (Some(path), Some(kind)) = (tab.path.clone(), tab.image_tab.as_ref().map(|s| s.kind))
        else {
            return;
        };
        let tab_id = tab.id;
        self.tabs[index].reload_seq += 1;
        let seq = self.tabs[index].reload_seq;
        self.tabs[index].reloading = true;
        if force {
            self.tabs[index].external_ack_stamp = None;
        }
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { image_tab::read_image_file(&load_path, kind) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(index) = this.tab_index_by_id(tab_id) else {
                    return;
                };
                if this.tabs[index].reload_seq != seq {
                    return;
                }
                this.tabs[index].reloading = false;
                match result {
                    Ok(loaded) => {
                        let (view_w, view_h) = this.image_view_size();
                        let tab = &mut this.tabs[index];
                        tab.disk_stamp = loaded.stamp;
                        tab.disk_hash = Some(loaded.hash);
                        tab.external_ack_stamp = None;
                        tab.deleted_notified = false;
                        if let Some(state) = &mut tab.image_tab {
                            state.image = Some(loaded.image);
                            state.width = loaded.width;
                            state.height = loaded.height;
                            state.file_size = loaded.file_size;
                            state.error = None;
                            state.clamp_pan(view_w, view_h);
                        }
                        this.status = tf(
                            "msg.external_reloaded",
                            &[("path", &path.display().to_string())],
                        );
                        this.scm_stale = true;
                        this.refresh_tab_git(index, cx);
                        if this.show_scm {
                            this.refresh_scm(cx);
                        }
                    }
                    Err(message) => {
                        this.tabs[index].external_ack_stamp = file_stamp(&path);
                        if let Some(state) = &mut this.tabs[index].image_tab {
                            state.error = Some(message.clone());
                        }
                        this.status = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 外部変更ダイアログの選択（true=再読込、false=自分の変更を保持）。
    fn resolve_external_confirm(&mut self, reload: bool, cx: &mut Context<Self>) {
        let Some(id) = self.external_confirm.take() else {
            return;
        };
        let Some(index) = self.tab_index_by_id(id) else {
            return;
        };
        if reload {
            self.reload_tab_inner(index, true, cx);
        } else {
            if let Some(path) = self.tabs[index].path.clone() {
                let stamp = file_stamp(&path);
                // 内容ハッシュも今のディスクに合わせる
                let hash = std::fs::read(&path).ok().and_then(|bytes| {
                    ((bytes.len() as u64) <= MAX_OPEN_BYTES).then(|| content_hash(&bytes))
                });
                // 同一文書の複製タブも同じ判断にする（確認を繰り返さない）
                let sync_id = self.tabs[index].sync_id;
                for tab in &mut self.tabs {
                    if tab.id == id || (sync_id != 0 && tab.sync_id == sync_id) {
                        tab.external_ack_stamp = stamp;
                        tab.disk_stamp = stamp;
                        if let Some(hash) = hash {
                            tab.disk_hash = Some(hash);
                        }
                    }
                }
            }
            self.status = t("msg.keep_own_changes").to_string();
        }
        cx.notify();
    }

    // ---------- コマンドパレット ----------

    fn open_palette(&mut self, mode: palette::PaletteMode, cx: &mut Context<Self>) {
        self.palette_generation += 1;
        let generation = self.palette_generation;
        let mut state = palette::PaletteState::new(mode, generation);
        state.prev_terminal = self.target == FocusTarget::Terminal;
        self.palette_state = Some(state);
        self.focus_field_end(FocusTarget::Palette);
        self.marked_utf16 = None;
        self.open_menu = None;
        self.show_recent = false;
        self.show_settings = false;
        self.commit_menu_open = false;
        if mode == palette::PaletteMode::File {
            self.ensure_explorer_root(cx);
            let root = self
                .explorer
                .root
                .clone()
                .or_else(|| {
                    self.tab().path.as_ref().and_then(|p| {
                        git::repo_root_for(p).or_else(|| p.parent().map(|d| d.to_path_buf()))
                    })
                })
                .unwrap_or_else(|| PathBuf::from("."));
            cx.spawn(async move |this, cx| {
                let (files, truncated) = cx
                    .background_executor()
                    .spawn(async move {
                        // gitignore除外で上限を消費しないよう多めに集めてから絞る
                        let (collected, truncated) = palette::collect_files(&root, 20000);
                        let paths: Vec<PathBuf> =
                            collected.iter().map(|(_, p)| p.clone()).collect();
                        let ignored = git::ignored_paths(&paths);
                        let mut files: Vec<_> = collected
                            .into_iter()
                            .filter(|(_, p)| !ignored.contains(p))
                            .collect();
                        let truncated = truncated || files.len() > 5000;
                        files.truncate(5000);
                        (files, truncated)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(state) = &mut this.palette_state
                        && state.generation == generation
                        && state.mode == palette::PaletteMode::File
                    {
                        state.files = files;
                        state.files_truncated = truncated;
                        state.files_loading = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn close_palette(&mut self) {
        let prev_terminal = self
            .palette_state
            .as_ref()
            .is_some_and(|state| state.prev_terminal);
        self.palette_state = None;
        if self.target == FocusTarget::Palette {
            // ターミナルから開いた場合はフォーカスをターミナルへ戻す
            self.target = if prev_terminal && self.terminal.open && !self.terminal.closing {
                FocusTarget::Terminal
            } else {
                FocusTarget::Editor
            };
        }
        self.marked_utf16 = None;
    }

    /// パレットの選択候補数。
    fn palette_total(&self) -> usize {
        let Some(state) = &self.palette_state else {
            return 0;
        };
        match state.mode {
            palette::PaletteMode::Command => {
                palette::ranked_commands(&state.query, &self.config.recent_commands).len()
            }
            palette::PaletteMode::File => palette::ranked_files(&state.query, &state.files).len(),
        }
    }

    fn palette_move(&mut self, delta: isize) {
        let total = self.palette_total();
        if total == 0 {
            return;
        }
        if let Some(state) = &mut self.palette_state {
            let next = (state.selected as isize + delta).clamp(0, total as isize - 1);
            state.selected = next as usize;
        }
    }

    fn execute_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.palette_state else {
            return;
        };
        match state.mode {
            palette::PaletteMode::File => {
                let files = palette::ranked_files(&state.query, &state.files);
                let Some((_, path)) = files.get(state.selected.min(files.len().saturating_sub(1)))
                else {
                    return;
                };
                let path = (*path).clone();
                self.close_palette();
                self.open_path(path, cx);
            }
            palette::PaletteMode::Command => {
                let commands = palette::ranked_commands(&state.query, &self.config.recent_commands);
                let Some(def) = commands
                    .get(state.selected.min(commands.len().saturating_sub(1)))
                    .copied()
                else {
                    return;
                };
                self.config.push_recent_command(def.id);
                self.save_config();
                self.close_palette();
                self.execute_command(def.action, window, cx);
            }
        }
        cx.notify();
    }

    fn execute_command(
        &mut self,
        action: palette::CommandAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use palette::CommandAction as CA;
        match action {
            CA::Menu(menu) => self.handle_menu_action(menu, window, cx),
            CA::GitPull => self.git_push_pull(false, cx),
            CA::GitPush => self.git_push_pull(true, cx),
            CA::GitSync => self.git_sync(cx),
            CA::ToggleHistory => {
                if self.history.is_some() {
                    self.close_history();
                } else {
                    self.open_history(cx);
                }
            }
            CA::ToggleAnimations => {
                self.handle_menu_action(MenuAction::ToggleAnimations, window, cx);
            }
            CA::ToggleHighlight => {
                self.config.syntax_highlight = !self.config.syntax_highlight;
                self.save_config();
                self.status = tf(
                    "msg.syntax_highlight_state",
                    &[(
                        "state",
                        if self.config.syntax_highlight {
                            "ON"
                        } else {
                            "OFF"
                        },
                    )],
                );
            }
            CA::CloseTab => {
                let index = self.active;
                self.request_close_tab(index);
            }
            CA::NextTab => {
                if !self.tabs.is_empty() {
                    self.active = (self.active + 1) % self.tabs.len();
                    self.scm_stale = true;
                }
            }
            CA::ReloadFile => {
                let index = self.active;
                if self.tabs.get(index).is_some_and(|tab| tab.path.is_some()) {
                    // dirtyなら確認ダイアログ（reload_tab側）
                    self.reload_tab(index, cx);
                }
            }
            CA::CollapseExplorer => {
                if !self.show_explorer {
                    self.toggle_explorer(cx);
                }
                self.explorer_collapse_all();
            }
            CA::CheckUpdates => self.update_check(true, cx),
            CA::GithubGist => self.github_open_gist(),
            CA::GithubIssues => self.github_open_issues(cx),
            CA::BranchSwitch => self.open_branch_dialog(cx),
            CA::StashCreate => self.open_stash_form(cx),
            CA::SplitEditor => self.split_active_to_other_pane(cx),
            CA::FocusLeftPane => self.focus_pane(0, cx),
            CA::FocusRightPane => self.focus_pane(1, cx),
            CA::MoveTabToOtherPane => {
                let index = self.active;
                self.move_tab_to_other_pane(index, cx);
            }
            CA::CloseSplit => self.close_split(cx),
            CA::OpenCommandPalette => self.open_palette(palette::PaletteMode::Command, cx),
            CA::OpenFilePalette => self.open_palette(palette::PaletteMode::File, cx),
        }
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.tab().is_image() {
            self.status = t("msg.image_readonly").to_string();
            return;
        }
        if self.tab().is_diff() {
            return;
        }
        if self.tab().path.is_some() {
            let index = self.active;
            self.save_tab(index, true, cx);
            if self.show_scm {
                self.refresh_scm(cx);
            }
        } else {
            self.save_active_as(cx);
        }
    }

    fn save_active_as(&mut self, cx: &mut Context<Self>) {
        if self.tab().is_image() {
            self.status = t("msg.image_readonly").to_string();
            return;
        }
        if self.tab().is_diff() {
            return;
        }
        let index = self.active;
        let tab_id = self.tabs[index].id;
        let default_name = {
            let title = self.tabs[index].display_title();
            if title.contains('.') {
                title
            } else {
                format!("{title}.txt")
            }
        };
        let directory = self.tabs[index]
            .path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(windows)]
        {
            cx.spawn(async move |this, cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { file_dialog::save_text_blocking(directory, default_name) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match picked {
                        Ok(Some(path)) => this.assign_path_and_save(tab_id, path, cx),
                        Ok(None) => {}
                        Err(_) => {
                            this.status = t("msg.dialog_failed").to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(not(windows))]
        {
            let receiver = cx.prompt_for_new_path(&directory, Some(&default_name));
            cx.spawn(async move |this, cx| {
                let result = receiver.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(Ok(Some(path))) => this.assign_path_and_save(tab_id, path, cx),
                        Ok(Ok(None)) => {}
                        _ => {
                            this.status = t("msg.dialog_failed").to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// 名前を付けて保存。対象は安定IDで指し、保存失敗時は元の
    /// パス・タイトル・無題番号に戻す（別タブで開いている先は拒否）。
    fn assign_path_and_save(&mut self, tab_id: u64, path: PathBuf, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        if self.tabs[index].is_readonly() {
            return;
        }
        let sync_id = self.tabs[index].sync_id;
        if self.tabs.iter().any(|tab| {
            tab.id != tab_id
                && (sync_id == 0 || tab.sync_id != sync_id)
                && tab
                    .path
                    .as_ref()
                    .is_some_and(|existing| paths_equal(existing, &path))
        }) {
            self.status = tf(
                "msg.save_as_other_tab",
                &[("path", &path.display().to_string())],
            );
            return;
        }
        let old_path = self.tabs[index].path.clone();
        let old_title = self.tabs[index].title.clone();
        let old_untitled = self.tabs[index].untitled_number;
        let old_stamp = self.tabs[index].disk_stamp;
        let old_hash = self.tabs[index].disk_hash;
        let old_ack = self.tabs[index].external_ack_stamp;
        self.tabs[index].title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.tabs[index].untitled_number = None;
        self.tabs[index].path = Some(path.clone());
        // 保存先はダイアログで選んだものなので外部変更チェックは通す
        if self.save_tab_inner(index, true, true, cx) {
            // 複製タブにも新しいパス・タイトルを反映する
            if sync_id != 0 {
                let new_title = self.tabs[index].title.clone();
                for tab in &mut self.tabs {
                    if tab.sync_id == sync_id && tab.id != tab_id && !tab.is_readonly() {
                        tab.path = Some(path.clone());
                        tab.title = new_title.clone();
                        tab.untitled_number = None;
                    }
                }
            }
            self.config.push_recent(&path.to_string_lossy());
            self.save_config();
        } else if let Some(index) = self.tab_index_by_id(tab_id) {
            self.tabs[index].path = old_path;
            self.tabs[index].title = old_title;
            self.tabs[index].untitled_number = old_untitled;
            self.tabs[index].disk_stamp = old_stamp;
            self.tabs[index].disk_hash = old_hash;
            self.tabs[index].external_ack_stamp = old_ack;
            self.tabs[index].dirty = true;
        }
    }

    fn on_drop_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if path.is_file() || path.is_dir() {
                self.open_path(path, cx);
            }
        }
    }

    // ---------- 編集 ----------

    fn mark_dirty(&mut self) {
        // 読み取り専用タブは未保存状態にしない（保存・終了確認へ進ませない）
        if self.tab().is_readonly() {
            return;
        }
        self.tab_mut().dirty = true;
        self.ensure_cursor_visible();
    }

    fn ensure_cursor_visible(&mut self) {
        let visible = self.visible_lines();
        if self.wrap_enabled() {
            // 折り返し: カーソルの視覚行が表示範囲に入るよう
            // scroll_line / scroll_sub を調整する
            let (cursor_line, cursor_segment, _, _) = self.cursor_visual();
            let (scroll_line, scroll_sub) = {
                let tab = self.tab();
                (tab.scroll_line, tab.scroll_sub)
            };
            if (cursor_line, cursor_segment) < (scroll_line, scroll_sub) {
                let tab = self.tab_mut();
                tab.scroll_line = cursor_line;
                tab.scroll_sub = cursor_segment;
                return;
            }
            // 表示範囲の最終視覚行を求める（visible行分列挙）
            let rows = self.visual_rows(visible);
            let last_visible = rows.last().map(|row| (row.0, row.5));
            if last_visible.is_none_or(|last| (cursor_line, cursor_segment) > last) {
                // カーソル視覚行を最下段に置く位置まで戻す
                let tab = self.tab_mut();
                tab.scroll_line = cursor_line;
                tab.scroll_sub = cursor_segment;
                self.scroll_visual_rows(-((visible.saturating_sub(1)) as isize));
            }
            return;
        }
        let cursor = self.tab().buffer.cursor();
        let tab = self.tab_mut();
        tab.scroll_sub = 0;
        if cursor.line < tab.scroll_line {
            tab.scroll_line = cursor.line;
        } else if cursor.line >= tab.scroll_line + visible {
            tab.scroll_line = cursor.line + 1 - visible;
        }
        // scroll_col は表示幅単位（半角=1、全角≈1.82）のピクセルスクロール
        let line_text = tab.buffer.line(cursor.line);
        tab.scroll_col = adjusted_scroll_col(line_text, tab.scroll_col, cursor.col);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.tab().buffer.selected_text() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    fn cut_selection(&mut self, cx: &mut Context<Self>) {
        if self.tab().loading || self.tab().is_readonly() || self.modal_open() {
            return;
        }
        if let Some(text) = self.tab().buffer.selected_text() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.tab_mut().buffer.insert_text("");
            self.mark_dirty();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if self.tab().loading || self.tab().is_readonly() || self.modal_open() {
            return;
        }
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            let text = text.to_string();
            self.tab_mut().buffer.insert_text(&text);
            self.mark_dirty();
        }
    }

    // ---------- 検索・置換 ----------

    fn find_next(&mut self, forward: bool) {
        if self.search_query.is_empty() {
            return;
        }
        let query = self.search_query.clone();
        let case = self.case_sensitive;
        let tab = self.tab_mut();
        let cursor = tab.buffer.cursor();
        let found = if forward {
            // 現在の選択の直後から探す
            let from = tab
                .buffer
                .selection_range()
                .map(|(_, end)| end)
                .unwrap_or(cursor);
            tab.buffer.find_next(&query, case, from)
        } else {
            let from = tab
                .buffer
                .selection_range()
                .map(|(start, _)| start)
                .unwrap_or(cursor);
            tab.buffer.find_prev(&query, case, from)
        };
        match found {
            Some((start, end)) => {
                tab.buffer.set_cursor(start, false);
                tab.buffer.set_cursor(end, true);
                self.status = tf("msg.found_line", &[("line", &(start.line + 1).to_string())]);
                self.ensure_cursor_visible();
            }
            None => {
                self.status = tf("msg.not_found", &[("query", &query)]);
            }
        }
    }

    fn replace_one(&mut self) {
        if self.tab().is_readonly() || self.search_query.is_empty() {
            return;
        }
        // 現在の選択が検索語と一致していれば置換してから次へ
        let query = self.search_query.clone();
        let replacement = self.replace_query.clone();
        let case = self.case_sensitive;
        let selected = self.tab().buffer.selected_text();
        let matches = selected.is_some_and(|text| {
            if case {
                text == query
            } else {
                text.to_lowercase() == query.to_lowercase()
            }
        });
        if matches {
            self.tab_mut().buffer.insert_text(&replacement);
            self.mark_dirty();
        }
        self.find_next(true);
    }

    fn replace_all(&mut self) {
        if self.tab().is_readonly() || self.search_query.is_empty() {
            return;
        }
        let query = self.search_query.clone();
        let replacement = self.replace_query.clone();
        let case = self.case_sensitive;
        let count = self
            .tab_mut()
            .buffer
            .replace_all(&query, &replacement, case);
        if count > 0 {
            self.mark_dirty();
        }
        self.status = tf("msg.replaced_count", &[("count", &count.to_string())]);
    }

    // ---------- git ----------

    fn open_history(&mut self, cx: &mut Context<Self>) {
        if self.tab().is_image() {
            self.status = t("msg.image_readonly").to_string();
            return;
        }
        let Some(path) = self.tab().path.clone() else {
            self.status = t("msg.open_file_for_history").to_string();
            return;
        };
        let tab_id = self.tab().id;
        let history_path = path.clone();
        self.status = t("msg.fetching_history").to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::history(&path, 50) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(commits) => {
                        if commits.is_empty() {
                            this.status = t("msg.no_commit_history").to_string();
                        } else {
                            let was_open = this.history.is_some();
                            let current = if this.history_closing.is_some() {
                                this.right_panel_width()
                            } else {
                                0.0
                            };
                            // 取得中に別タブへ移っていたら表示しない
                            if this.tab().id != tab_id {
                                cx.notify();
                                return;
                            }
                            this.history = Some(HistoryPanel {
                                commits,
                                selected: None,
                                tab_id,
                                path: history_path,
                            });
                            this.history_closing = None;
                            this.right_panel_anim = if this.animations_enabled() && !was_open {
                                Some(anim::Tween::new(
                                    current,
                                    this.panel_width(),
                                    anim::DUR_PANEL,
                                ))
                            } else {
                                None
                            };
                            this.status = "SagamiCode".to_string();
                        }
                    }
                    Err(e) => {
                        this.show_error(
                            t("error.history_failed").to_string(),
                            localize_git_message(&e),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_commit(&mut self, index: usize, cx: &mut Context<Self>) {
        // 履歴対象と現在のタブが違う場合は別ファイルへ適用しない
        if self.history.as_ref().is_some_and(|panel| {
            panel.tab_id != self.tab().id
                || self
                    .tab()
                    .path
                    .as_ref()
                    .is_none_or(|path| !paths_equal(path, &panel.path))
        }) {
            self.close_history();
            return;
        }
        let Some(panel) = &self.history else { return };
        let Some(commit) = panel.commits.get(index) else {
            return;
        };
        let hash = commit.hash.clone();
        // ハッシュは短縮表示（フルだとダイアログからはみ出す）
        let short = &hash[..hash.len().min(7)];
        let title = format!(
            "{short} {} {}",
            format_commit_date(&commit.date),
            commit.subject
        );
        if let Some(panel) = &mut self.history {
            panel.selected = Some(index);
        }
        self.preview_at(&hash, title, cx);
    }

    /// 現在のファイルを指定コミット時点の内容でプレビューする（復元付き、非同期）。
    fn preview_at(&mut self, hash: &str, title: String, cx: &mut Context<Self>) {
        if self.tab().is_readonly() {
            return;
        }
        let Some(path) = self.tab().path.clone() else {
            self.status = t("msg.open_file_for_preview").to_string();
            return;
        };
        let tab_id = self.tab().id;
        let preview_path = path.clone();
        self.preview_generation += 1;
        let generation = self.preview_generation;
        let hash = hash.to_string();
        self.status = t("msg.fetching_old_version").to_string();
        cx.spawn(async move |this, cx| {
            let show_path = path.clone();
            let show_hash = hash.clone();
            let result = cx
                .background_executor()
                .spawn(async move { git::show_at(&show_path, &show_hash) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_generation != generation {
                    return;
                }
                match result {
                    Ok(text) => {
                        this.preview = Some(CommitPreview {
                            title,
                            text,
                            hash,
                            tab_id,
                            path: preview_path,
                        });
                        this.status = "SagamiCode".to_string();
                    }
                    Err(e) => {
                        this.show_error(
                            t("error.old_version_failed").to_string(),
                            localize_git_message(&e),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_preview(&mut self) {
        let Some(preview) = self.preview.take() else {
            return;
        };
        // プレビュー対象タブへだけ復元する（別ファイルへの誤適用防止）
        let Some(index) = self.tab_index_by_id(preview.tab_id) else {
            return;
        };
        if self.tabs[index].loading
            || self.tabs[index].is_readonly()
            || self.tabs[index]
                .path
                .as_ref()
                .is_none_or(|path| !paths_equal(path, &preview.path))
        {
            return;
        }
        self.active = index;
        let text = preview.text.clone();
        let tab = self.tab_mut();
        tab.buffer.select_all();
        tab.buffer.insert_text(&text);
        self.mark_dirty();
        self.status = tf(
            "msg.restored_version",
            &[("version", &preview.hash[..preview.hash.len().min(7)])],
        );
        self.close_history();
    }

    /// ソース管理パネルを現在のタブのリポジトリで再取得する（非同期）。
    /// 同じ対象の取得が進行中なら重複実行しない。statusが前回と同じなら
    /// コミットログの再取得を省略する（gitプロセス削減）。
    fn refresh_scm(&mut self, cx: &mut Context<Self>) {
        self.scm_stale = false;
        let Some(path) = self.active_repo_path() else {
            self.scm = None;
            self.scm_error = None;
            self.scm_loading = false;
            self.scm_loading_path = None;
            self.selected_commit = None;
            if self.diff_refresh_pending {
                self.diff_refresh_pending = false;
                self.refresh_diff_tabs(cx);
            }
            return;
        };
        if self.scm_loading && self.scm_loading_path.as_ref() == Some(&path) {
            // 取得中の再要求は捨てず、完了後にもう一度取得する。
            // （pull完了直後など、取得開始前の古い状態で
            // 上書きされて更新されない競合を防ぐ）
            self.scm_refresh_queued = true;
            return;
        }
        self.scm_generation += 1;
        let generation = self.scm_generation;
        self.scm_loading = true;
        self.scm_loading_path = Some(path.clone());
        let cached = self.scm.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // リポジトリはあるのにstatusが失敗したら理由を返す
                    // （「リポジトリなし」と区別してパネルに表示する）
                    let status = match git::repo_status_result(&path) {
                        Ok(Some(status)) => status,
                        Ok(None) => return Ok(None),
                        Err(error) => return Err(error),
                    };
                    // スタッシュの作成・削除はstatusに現れないことがある
                    // （最新以外の削除等）ため、毎回取得して比較する
                    let (stashes, stash_list_error) = match git::list_stashes(&path) {
                        Ok(stashes) => (stashes, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    // statusが変わっていなければログはキャッシュを再利用
                    if let Some(cached) = cached
                        && cached.status == status
                    {
                        if cached.stashes == stashes && cached.stash_list_error == stash_list_error
                        {
                            return Ok(Some(cached));
                        }
                        return Ok(Some(ScmState {
                            stashes,
                            stash_list_error,
                            ..cached
                        }));
                    }
                    let (log, log_error) = match git::repo_log(&path, 30) {
                        Ok(log) => (log, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    Ok(Some(ScmState {
                        status,
                        log,
                        log_error,
                        stashes,
                        stash_list_error,
                    }))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // 取得中にタブが切り替わっていたら古い結果を捨てる
                if this.scm_generation == generation {
                    let result = match result {
                        Ok(state) => {
                            this.scm_error = None;
                            state
                        }
                        Err(error) => {
                            // 定期取得でも失敗理由をパネル内に残す
                            // （ダイアログだとポーリングで繰り返し出るため）
                            this.scm_error = Some(localize_git_message(&error));
                            None
                        }
                    };
                    // リポジトリが変わったらグラフ選択を外す
                    let root_changed = match (&this.scm, &result) {
                        (Some(old), Some(new)) => old.status.root != new.status.root,
                        (None, Some(_)) => false,
                        _ => true,
                    };
                    if root_changed {
                        this.selected_commit = None;
                        // 前のリポジトリのスタッシュエラー・削除確認を残さない
                        this.stash_error = None;
                        this.stash_drop_confirm = None;
                    }
                    // 選択中コミットが新しいログに無ければ選択を外す
                    if let (Some(selected), Some(state)) = (&this.selected_commit, &result)
                        && !state.log.iter().any(|entry| &entry.hash == selected)
                    {
                        this.selected_commit = None;
                    }
                    // 自分の取得（git statusのindex更新等）でスタンプが
                    // 変わっても外部変更と誤検知しないよう、完了時点の
                    // スタンプを把握済みにする
                    if let Some(state) = &result {
                        this.scm_stamp = Some(state.status.stamp);
                    }
                    // 履歴グラフのホバーカード用に作者アバターを先読み
                    // （表示をブロックしない。取得できたら再描画で反映）
                    if let Some(state) = &result {
                        let emails: Vec<String> =
                            state.log.iter().map(|entry| entry.email.clone()).collect();
                        this.github_prefetch_commit_avatars(emails, cx);
                    }
                    this.scm = result;
                    this.scm_loading = false;
                    this.scm_loading_path = None;
                    if this.scm_refresh_queued {
                        this.scm_refresh_queued = false;
                        this.refresh_scm(cx);
                        cx.notify();
                        return;
                    }
                    if this.diff_refresh_pending {
                        this.diff_refresh_pending = false;
                        this.refresh_diff_tabs(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// git操作をバックグラウンドで実行し、完了後にパネルとタブ状態を更新する。
    fn run_git_op(
        &mut self,
        label: &'static str,
        after: AfterGitOp,
        cx: &mut Context<Self>,
        op: impl FnOnce(&std::path::Path) -> Result<GitOpOutcome, String> + Send + 'static,
    ) {
        if let Some(busy) = self.git_busy {
            self.status = tf("msg.running", &[("label", busy)]);
            return;
        }
        let Some(path) = self.active_repo_path() else {
            self.status = t("msg.open_file_first").to_string();
            return;
        };
        self.git_busy = Some(label);
        self.status = tf("msg.running", &[("label", label)]);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { op(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git_busy = None;
                // 成功・部分失敗では後始末（メッセージ消去・再読込）を行う
                let apply_after = |this: &mut Self, cx: &mut Context<Self>| match after {
                    AfterGitOp::ClearCommitMessage => {
                        this.commit_message.clear();
                        this.line_input.reset_to_end(FocusTarget::Commit, "");
                    }
                    // pull/sync後はファイル内容が変わっている可能性がある
                    AfterGitOp::ReloadActive => this.reload_active(cx),
                    AfterGitOp::None => {}
                };
                match result {
                    Ok(GitOpOutcome::Done(message)) => {
                        let first = message.lines().next().unwrap_or(t("msg.done"));
                        this.status = if first.is_empty() {
                            tf("msg.label_done", &[("label", label)])
                        } else {
                            format!("{label}: {}", localize_git_message(first))
                        };
                        apply_after(this, cx);
                    }
                    Ok(GitOpOutcome::Partial { done, error }) => {
                        // コミット成功＋push失敗等。成功分は反映しつつ、
                        // 失敗はダイアログで明確に表示する
                        apply_after(this, cx);
                        this.show_error(
                            tf("error.failed", &[("label", label)]),
                            format!(
                                "{}\n{}",
                                localize_git_message(&done),
                                localize_git_message(&error)
                            ),
                        );
                    }
                    Err(e) => {
                        this.show_error(
                            tf("error.failed", &[("label", label)]),
                            localize_git_message(&e),
                        );
                    }
                }
                let index = this.active;
                this.refresh_tab_git(index, cx);
                // pull/discard等で変わった他タブも外部変更として拾う
                this.check_external_changes(cx);
                this.drain_pending_auto_commits(cx);
                // diffタブはソース管理の再取得完了後、新しい変更一覧の
                // ヒントでまとめて再取得する（全体statusの二重実行を避ける）
                this.diff_refresh_pending = true;
                // ステージ／コミット等で追跡状態が変わりうる
                this.explorer.ignore_dirty = true;
                if this.show_scm || this.tabs.iter().any(|t| t.is_diff()) {
                    this.refresh_scm(cx);
                } else {
                    this.scm_stale = true;
                    this.diff_refresh_pending = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn git_push_pull(&mut self, push: bool, cx: &mut Context<Self>) {
        if push {
            self.run_git_op("git push", AfterGitOp::None, cx, |path| {
                git::push(path).map(GitOpOutcome::Done)
            });
        } else {
            self.run_git_op("git pull", AfterGitOp::ReloadActive, cx, |path| {
                git::pull(path).map(GitOpOutcome::Done)
            });
        }
    }

    fn git_sync(&mut self, cx: &mut Context<Self>) {
        self.run_git_op(t("common.sync"), AfterGitOp::ReloadActive, cx, |path| {
            git::sync(path).map(GitOpOutcome::Done)
        });
    }

    /// コミット（mode: 0=コミットのみ、1=コミットしてプッシュ、2=コミットして同期）。
    /// ステージ済みがない場合は全変更（未追跡・削除含む）が対象になるため
    /// 必ず確認ダイアログを通す。
    fn git_commit(&mut self, mode: u8, cx: &mut Context<Self>) {
        self.git_commit_inner(mode, false, cx);
    }

    fn git_commit_inner(&mut self, mode: u8, confirmed_all: bool, cx: &mut Context<Self>) {
        self.commit_menu_open = false;
        let message = self.commit_message.trim().to_string();
        if message.is_empty() {
            self.status = t("msg.enter_commit_message").to_string();
            self.focus_field_end(FocusTarget::Commit);
            return;
        }
        let Some(scm) = &self.scm else {
            // 状態不明のまま全変更コミットに進まない
            self.refresh_scm(cx);
            self.status = t("common.loading").to_string();
            return;
        };
        if scm.status.changes.is_empty() {
            self.status = t("msg.no_changes_to_commit").to_string();
            return;
        }
        if scm.status.changes.iter().any(|change| change.status == 'C') {
            self.show_error(
                tf("error.failed", &[("label", t("common.commit"))]),
                t("gitmsg.resolve_conflicts_first").to_string(),
            );
            return;
        }
        let has_staged = scm.status.changes.iter().any(|change| change.staged);
        if !has_staged && !confirmed_all {
            self.confirm = Some(Confirm::CommitAll(mode));
            return;
        }
        self.run_git_op(
            t("common.commit"),
            AfterGitOp::ClearCommitMessage,
            cx,
            move |path| {
                // 確認ダイアログを通した全変更コミットだけ commit_all_changes。
                // 通常経路はステージ済みのみ（commit_changes）。
                let committed = if confirmed_all {
                    git::commit_all_changes(path, &message)?
                } else {
                    git::commit_changes(path, &message)?
                };
                match mode {
                    1 => match git::push(path) {
                        Ok(pushed) => Ok(GitOpOutcome::Done(format!(
                            "{} / push: {}",
                            localize_git_message(&committed),
                            localize_git_message(&pushed)
                        ))),
                        Err(e) => Ok(GitOpOutcome::Partial {
                            done: tf(
                                "error.committed_push_failed",
                                &[("committed", &localize_git_message(&committed))],
                            ),
                            error: e,
                        }),
                    },
                    2 => match git::sync(path) {
                        Ok(synced) => Ok(GitOpOutcome::Done(tf(
                            "msg.committed_synced",
                            &[
                                ("committed", &localize_git_message(&committed)),
                                ("synced", &localize_git_message(&synced)),
                            ],
                        ))),
                        Err(e) => Ok(GitOpOutcome::Partial {
                            done: tf(
                                "error.committed_sync_failed",
                                &[("committed", &localize_git_message(&committed))],
                            ),
                            error: e,
                        }),
                    },
                    _ => Ok(GitOpOutcome::Done(committed)),
                }
            },
        );
    }

    fn git_stage(&mut self, rel_path: String, stage: bool, cx: &mut Context<Self>) {
        if stage {
            self.run_git_op(t("msg.stage"), AfterGitOp::None, cx, move |path| {
                git::stage_file(path, &rel_path).map(GitOpOutcome::Done)
            });
        } else {
            self.run_git_op(t("msg.unstage"), AfterGitOp::None, cx, move |path| {
                git::unstage_file(path, &rel_path).map(GitOpOutcome::Done)
            });
        }
    }

    /// 変更破棄。確認ダイアログの文面と範囲を一致させる:
    /// - 未追跡: 作業ツリー範囲（ファイル削除）
    /// - ステージ済み新規: 全範囲（インデックス＋ファイル削除）
    /// - 未ステージ行: 作業ツリー範囲のみ（ステージ済みは残す）
    /// - ステージ済み行: 全範囲（HEADに戻す）
    fn git_discard(
        &mut self,
        rel_path: String,
        status: char,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        self.discard_confirm = None;
        let scope = if status == 'U' || !staged {
            git::DiscardScope::Worktree
        } else {
            git::DiscardScope::All
        };
        self.run_git_op(
            t("msg.discard_changes"),
            AfterGitOp::ReloadActive,
            cx,
            move |path| git::discard_file_scoped(path, &rel_path, scope).map(GitOpOutcome::Done),
        );
    }

    /// アクティブタブが属するリポジトリ内のパス（diffタブでも
    /// ソース管理パネルがリポジトリを見失わないようにする）。
    fn active_repo_path(&self) -> Option<PathBuf> {
        let tab = self.tab();
        if let Some(path) = &tab.path {
            return Some(path.clone());
        }
        if let Some(path) = tab
            .diff_tab
            .as_ref()
            .map(|diff| diff.root.join(&diff.rel_path))
        {
            return Some(path);
        }
        // 無題タブ等でも、エクスプローラーのルートがあればその
        // リポジトリをソース管理の対象にする（新規プロジェクト作成直後や
        // フォルダを開いただけの状態でも履歴・変更一覧が動く）
        self.explorer.root.clone()
    }

    /// 変更ファイルのdiffタブを開く（VSCode風。既にあれば再利用）。
    /// `status`/`orig_path` はソース管理の変更一覧が知っている状態で、
    /// 全体statusを再実行せずにdiffを取得するためのヒント。
    fn open_diff(
        &mut self,
        rel_path: String,
        staged: bool,
        status: char,
        orig_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(scm) = &self.scm else { return };
        let root = scm.status.root.clone();
        let untracked = status == 'U';
        if let Some(index) = self.tabs.iter().position(|t| {
            t.diff_tab
                .as_ref()
                .is_some_and(|d| d.root == root && d.rel_path == rel_path && d.staged == staged)
        }) {
            self.active = index;
            self.target = FocusTarget::Editor;
            // ファイルもindexも変わっていなければ取得済み内容をそのまま出す
            let diff = self.tabs[index].diff_tab.as_ref().unwrap();
            let cached = !diff.loading
                && !diff.lines.is_empty()
                && diff.untracked == untracked
                && diff.orig_path == orig_path
                && diff.stamp == file_stamp(&root.join(&rel_path))
                && diff.index_stamp.is_some()
                && diff.index_stamp == index_stamp(&root);
            if !cached {
                let diff = self.tabs[index].diff_tab.as_mut().unwrap();
                diff.untracked = untracked;
                diff.orig_path = orig_path;
                self.fetch_diff_tab(index, true, cx);
            }
            return;
        }
        let encoding = Encoding::from_name(&self.config.save_encoding).unwrap_or(Encoding::Utf8);
        let mut tab = Tab {
            id: next_tab_id(),
            born: Instant::now(),
            buffer: Buffer::new(),
            path: None,
            title: rel_path.clone(),
            untitled_number: None,
            encoding,
            newline: Newline::Lf,
            dirty: false,
            scroll_line: 0,
            scroll_col: 0,
            scroll_sub: 0,
            git: None,
            diff: HashMap::new(),
            loading: false,
            git_seq: 0,
            md_mode: MdMode::Edit,
            disk_stamp: None,
            external_ack_stamp: None,
            deleted_notified: false,
            reload_seq: 0,
            reloading: false,
            has_bom: false,
            disk_hash: None,
            diff_tab: Some(DiffTabState {
                stamp: file_stamp(&root.join(&rel_path)),
                index_stamp: index_stamp(&root),
                root,
                rel_path,
                staged,
                untracked,
                orig_path,
                lines: Arc::new(Vec::new()),
                states: Vec::new(),
                total_lines: 0,
                max_cols: 0,
                added: 0,
                deleted: 0,
                loading: true,
                seq: 0,
            }),
            image_tab: None,
            pane: 0,
            sync_id: 0,
            synced_buffer_id: 0,
            synced_version: 0,
        };
        tab.pane = self.focused_pane;
        // 空の無題タブ1枚だけなら置き換える
        let index = if self.tabs.len() == 1
            && self.tabs[0].path.is_none()
            && !self.tabs[0].dirty
            && !self.tabs[0].is_diff()
        {
            self.tabs[0] = tab;
            self.active = 0;
            0
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
            self.tabs.len() - 1
        };
        self.pane_active[self.focused_pane] = Some(self.tabs[index].id);
        self.target = FocusTarget::Editor;
        self.status = t("msg.fetching_diff").to_string();
        self.fetch_diff_tab(index, true, cx);
    }

    /// diffタブの内容を非同期で取得・解析する（表示行数に上限あり）。
    /// `known` が真なら変更一覧のヒントで全体statusを省略する
    /// （クリック時・git操作後の再取得）。外部変更検知からの再取得は
    /// 追跡状態が変わっている可能性があるため全体statusで確認する。
    /// ハイライト開始状態は行を表示した後に別途計算する（初回表示を急ぐ）。
    fn fetch_diff_tab(&mut self, index: usize, known: bool, cx: &mut Context<Self>) {
        let Some(tab_id) = self.tabs.get(index).map(|t| t.id) else {
            return;
        };
        let Some(diff) = self.tabs.get(index).and_then(|t| t.diff_tab.as_ref()) else {
            return;
        };
        let root = diff.root.clone();
        let rel_path = diff.rel_path.clone();
        let staged = diff.staged;
        let untracked = diff.untracked;
        let orig_path = diff.orig_path.clone();
        self.tabs[index].diff_tab.as_mut().unwrap().seq += 1;
        let seq = self.tabs[index].diff_tab.as_ref().unwrap().seq;
        self.tabs[index].diff_tab.as_mut().unwrap().loading = true;
        cx.spawn(async move |this, cx| {
            let fetch_root = root.clone();
            let fetch_rel = rel_path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let side = if staged {
                        git::DiffSide::Staged
                    } else {
                        git::DiffSide::Worktree
                    };
                    let path = fetch_root.join(&fetch_rel);
                    let stamp = file_stamp(&path);
                    let idx_stamp = index_stamp(&fetch_root);
                    let text = if known {
                        git::diff_text_known(
                            &fetch_root,
                            &fetch_rel,
                            side,
                            untracked,
                            orig_path.as_deref(),
                        )?
                    } else {
                        git::diff_text_side(&path, side)?
                    };
                    let (lines, total_lines, added, deleted) =
                        git::parse_unified_diff_limited(&text, MAX_DIFF_LINES);
                    // 長大行でも上限で頭打ち（横スクロール量の見積もり用）。
                    // 数えるのも上限までで止める。
                    let max_cols = lines
                        .iter()
                        .map(|l| l.text.chars().take(10_000).count())
                        .max()
                        .unwrap_or(0);
                    Ok::<_, String>((
                        Arc::new(lines),
                        total_lines,
                        max_cols,
                        added,
                        deleted,
                        stamp,
                        idx_stamp,
                    ))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.diff_tab.as_ref().is_some_and(|d| d.seq == seq))
                else {
                    return;
                };
                let diff = tab.diff_tab.as_mut().unwrap();
                diff.loading = false;
                match result {
                    Ok((lines, total_lines, max_cols, added, deleted, stamp, idx_stamp)) => {
                        diff.lines = lines.clone();
                        diff.states = Vec::new();
                        diff.total_lines = total_lines;
                        diff.max_cols = max_cols;
                        diff.added = added;
                        diff.deleted = deleted;
                        diff.stamp = stamp;
                        diff.index_stamp = idx_stamp;
                        tab.scroll_line = tab.scroll_line.min(diff.lines.len().saturating_sub(1));
                        this.status = tf("msg.diff_title", &[("path", &rel_path)]);
                        // ハイライト開始状態は表示後にバックグラウンドで計算
                        this.compute_diff_states(tab_id, root, rel_path, staged, seq, lines, cx);
                    }
                    Err(e) => {
                        this.show_error(
                            t("error.diff_failed").to_string(),
                            localize_git_message(&e),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// diffタブのハイライト開始状態をバックグラウンドで計算する。
    /// 完了までは表示範囲内だけ状態を辿る近似描画になる。
    // 描画・計算に必要な値が多く、構造体にまとめるより引数の方が読みやすいため許容する。
    #[allow(clippy::too_many_arguments)]
    fn compute_diff_states(
        &mut self,
        tab_id: u64,
        root: PathBuf,
        rel_path: String,
        _staged: bool,
        seq: u64,
        lines: Arc<Vec<git::DiffLine>>,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(&rel_path);
        cx.spawn(async move |this, cx| {
            let states = cx
                .background_executor()
                .spawn(async move {
                    let language = sagamicode_syntax::language_for_path(&path);
                    let mut states = Vec::with_capacity(lines.len());
                    // 旧ファイル側と新ファイル側で状態を分けて進める。
                    // 1つで共有すると、削除行の `/*` が後続の文脈行まで
                    // コメント色にしたり、その逆が起きる。
                    let mut old_state = sagamicode_syntax::State::normal();
                    let mut new_state = sagamicode_syntax::State::normal();
                    for line in lines.iter() {
                        states.push(match line.kind {
                            git::DiffLineKind::Deleted => old_state.clone(),
                            _ => new_state.clone(),
                        });
                        // 長大行は状態を進めず近似する（エディタ側と同じ方針）。
                        // バイト数が上限以下なら文字数も上限以下なので数えない。
                        if let Some(language) = language
                            && matches!(
                                line.kind,
                                git::DiffLineKind::Context
                                    | git::DiffLineKind::Added
                                    | git::DiffLineKind::Deleted
                            )
                            && (line.text.len() <= LONG_LINE_CHARS
                                || (line.text.len() <= LONG_LINE_CHARS * 4
                                    && line.text.chars().count() <= LONG_LINE_CHARS))
                        {
                            match line.kind {
                                git::DiffLineKind::Added => {
                                    let (_, next) = sagamicode_syntax::highlight_line(
                                        language, &line.text, &new_state,
                                    );
                                    new_state = next;
                                }
                                git::DiffLineKind::Deleted => {
                                    let (_, next) = sagamicode_syntax::highlight_line(
                                        language, &line.text, &old_state,
                                    );
                                    old_state = next;
                                }
                                _ => {
                                    // 文脈行は両側に存在するので両方進める
                                    let (_, next_old) = sagamicode_syntax::highlight_line(
                                        language, &line.text, &old_state,
                                    );
                                    let (_, next_new) = sagamicode_syntax::highlight_line(
                                        language, &line.text, &new_state,
                                    );
                                    old_state = next_old;
                                    new_state = next_new;
                                }
                            }
                        }
                    }
                    states
                })
                .await;
            let _ =
                this.update(cx, |this, cx| {
                    if let Some(tab) = this.tabs.iter_mut().find(|t| {
                        t.id == tab_id && t.diff_tab.as_ref().is_some_and(|d| d.seq == seq)
                    }) {
                        tab.diff_tab.as_mut().unwrap().states = states;
                        cx.notify();
                    }
                });
        })
        .detach();
    }

    /// 開いているdiffタブをすべて再取得する（ソース管理の再取得完了後）。
    /// 変更一覧の最新ヒントに合わせてから取得する。
    fn refresh_diff_tabs(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.tabs.len() {
            if !self.tabs[index].is_diff() {
                continue;
            }
            if let Some(scm) = &self.scm {
                let diff = self.tabs[index].diff_tab.as_ref().unwrap();
                let entry = scm
                    .status
                    .changes
                    .iter()
                    .find(|c| c.rel_path == diff.rel_path && c.staged == diff.staged);
                let diff = self.tabs[index].diff_tab.as_mut().unwrap();
                match entry {
                    Some(entry) => {
                        diff.untracked = entry.status == 'U';
                        diff.orig_path = entry.orig_path.clone();
                    }
                    None => {
                        // 変更がなくなった（コミット済み等）。通常のdiffとして取る
                        diff.untracked = false;
                        diff.orig_path = None;
                    }
                }
            }
            self.fetch_diff_tab(index, true, cx);
        }
    }

    /// 変更ファイルをタブで開く。
    fn open_change_file(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        // パネルを閉じていてもdiffタブのヘッダーから開けるようにする
        let root = match &self.scm {
            Some(scm) => scm.status.root.clone(),
            None => match self.tab().diff_tab.as_ref() {
                Some(diff) => diff.root.clone(),
                None => return,
            },
        };
        let path = root.join(rel_path);
        if path.is_file() {
            self.open_path(path, cx);
        } else {
            self.status = tf("msg.file_missing_deleted", &[("path", rel_path)]);
        }
    }

    /// pull/sync後にアクティブタブを読み直す（未保存変更があれば何もしない）。
    /// 読み込み中編集の保護は reload_tab_inner 側で行う。
    fn reload_active(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        if self
            .tabs
            .get(index)
            .is_some_and(|tab| tab.path.is_some() && !tab.dirty && !tab.loading)
        {
            self.reload_tab_inner(index, false, cx);
        }
    }

    // ---------- セッション復元 ----------

    /// 開いているタブをセッションファイルへ書き出す（変化時のみ、非同期）。
    /// `discard_dirty=true` は「保存しないで終了」時用で、未保存内容は含めない。
    fn write_session(&mut self, cx: &mut Context<Self>, discard_dirty: bool) {
        if !self.config.restore_session || self.session_suppressed {
            return;
        }
        let sig = self.session_sig(discard_dirty);
        if self.last_session_sig.as_deref() == Some(sig.as_str()) {
            return;
        }
        self.last_session_sig = Some(sig.clone());
        let Some(text) = self.session_text(discard_dirty) else {
            // 直列化失敗時は既存セッションを上書きしない
            self.status = tf(
                "msg.session_write_failed",
                &[("error", t("msg.unknown_error"))],
            );
            return;
        };
        self.session_write_gen += 1;
        let generation = self.session_write_gen;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { write_file_atomic_guarded(&session_path(), &text, generation) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    // 署名を戻して次回定期処理で再試行する
                    if this.last_session_sig.as_deref() == Some(sig.as_str()) {
                        this.last_session_sig = None;
                    }
                    this.status = tf("msg.session_write_failed", &[("error", &error.to_string())]);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 終了直前用の同期版（ウィンドウを閉じる前に確実に書く）。
    /// 世代を進めるので、古い非同期書き出しが後から上書きしない。
    fn write_session_sync(&mut self, discard_dirty: bool) {
        if !self.config.restore_session || self.session_suppressed {
            return;
        }
        let Some(text) = self.session_text(discard_dirty) else {
            // 直列化失敗時は既存セッションを上書きしない
            self.status = tf(
                "msg.session_write_failed",
                &[("error", t("msg.unknown_error"))],
            );
            return;
        };
        self.last_session_sig = Some(self.session_sig(discard_dirty));
        self.session_write_gen += 1;
        let generation = self.session_write_gen;
        if let Err(error) = write_file_atomic_guarded(&session_path(), &text, generation) {
            self.last_session_sig = None;
            self.status = tf("msg.session_write_failed", &[("error", &error.to_string())]);
        }
    }

    fn session_sig(&self, discard_dirty: bool) -> String {
        let mut sig = format!("{}|{}|", self.active, discard_dirty);
        for tab in &self.tabs {
            let cursor = tab.buffer.cursor();
            sig.push_str(&format!(
                "{}|{}|{}:{}|{}:{}|{}|{};",
                tab.path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                tab.display_title(),
                cursor.line,
                cursor.col,
                tab.scroll_line,
                tab.scroll_col,
                tab.dirty,
                tab.buffer.version()
            ));
            sig.push_str(tab.encoding.name());
            sig.push_str(tab.newline.name());
            sig.push(';');
        }
        sig
    }

    fn session_text(&self, discard_dirty: bool) -> Option<String> {
        let mut tabs = Vec::new();
        let mut active = 0usize;
        for (index, tab) in self.tabs.iter().enumerate() {
            if tab.is_diff() {
                continue;
            }
            // 空の無題タブは保存しない
            if tab.path.is_none() && !tab.dirty {
                continue;
            }
            if discard_dirty && tab.path.is_none() {
                continue;
            }
            if index == self.active {
                active = tabs.len();
            }
            tabs.push(SessionTab {
                path: tab.path.clone(),
                title: tab.display_title(),
                cursor: tab.buffer.cursor(),
                scroll_line: tab.scroll_line,
                scroll_col: tab.scroll_col,
                encoding: tab.encoding,
                newline: tab.newline,
                dirty_text: if tab.dirty && !discard_dirty && !tab.is_image() {
                    Some(tab.buffer.text())
                } else {
                    None
                },
            });
        }
        if active >= tabs.len() {
            active = tabs.len().saturating_sub(1);
        }
        serialize_session(active, &tabs)
    }

    /// セッションファイルから前回のタブを復元する。
    fn restore_session(&mut self, cx: &mut Context<Self>) {
        let Some((active, tabs)) = load_session_file() else {
            return;
        };
        if tabs.is_empty() {
            return;
        }
        for tab in tabs {
            match tab.path {
                Some(path) => {
                    self.open_path_opts(
                        path,
                        OpenOpts {
                            cursor: tab.cursor,
                            scroll_line: tab.scroll_line,
                            scroll_col: tab.scroll_col,
                            dirty_text: tab.dirty_text,
                            encoding: Some(tab.encoding),
                            newline: Some(tab.newline),
                        },
                        cx,
                    );
                }
                None => {
                    // 未保存の無題タブ
                    let mut buffer =
                        Buffer::from_string(tab.dirty_text.clone().unwrap_or_default());
                    buffer.set_cursor(tab.cursor, false);
                    let new_tab = Tab {
                        id: next_tab_id(),
                        born: Instant::now(),
                        buffer,
                        path: None,
                        title: tab.title.clone(),
                        untitled_number: tab
                            .title
                            .rsplit(char::is_whitespace)
                            .next()
                            .and_then(|n| n.parse::<usize>().ok()),
                        encoding: tab.encoding,
                        newline: tab.newline,
                        dirty: true,
                        scroll_line: tab.scroll_line,
                        scroll_col: tab.scroll_col,
                        scroll_sub: 0,
                        git: None,
                        diff: HashMap::new(),
                        loading: false,
                        git_seq: 0,
                        md_mode: MdMode::Edit,
                        disk_stamp: None,
                        external_ack_stamp: None,
                        deleted_notified: false,
                        reload_seq: 0,
                        reloading: false,
                        has_bom: false,
                        disk_hash: None,
                        diff_tab: None,
                        image_tab: None,
                        pane: 0,
                        sync_id: 0,
                        synced_buffer_id: 0,
                        synced_version: 0,
                    };
                    if self.tabs.len() == 1 && self.tabs[0].path.is_none() && !self.tabs[0].dirty {
                        self.tabs[0] = new_tab;
                    } else {
                        self.tabs.push(new_tab);
                    }
                    self.untitled_counter += 1;
                }
            }
        }
        // 無題番号の重複を解消する
        let mut seen = std::collections::HashSet::new();
        for index in 0..self.tabs.len() {
            if let Some(number) = self.tabs[index].untitled_number {
                if !seen.insert(number) {
                    let fresh = self.next_untitled_number();
                    self.tabs[index].untitled_number = Some(fresh);
                    seen.insert(fresh);
                }
                self.untitled_counter = self.untitled_counter.max(number);
            }
        }
        self.active = active.min(self.tabs.len().saturating_sub(1));
        self.status = t("msg.session_restored").to_string();
    }

    // ---------- クラッシュ復旧 ----------

    /// 未保存タブを復旧ファイルへ退避する（変化時のみ、非同期）。
    /// セッション復元が有効な場合はそちらに未保存内容も含まれるため書かない。
    fn write_recovery(&mut self, cx: &mut Context<Self>) {
        if self.config.restore_session || self.session_suppressed {
            return;
        }
        // 署名（パス＋版番号）が前回と同じなら全文の結合・書き出しを省略する
        let sig: String = self
            .tabs
            .iter()
            .filter(|t| t.dirty && !t.is_image())
            .map(|t| {
                format!(
                    "{}:{};",
                    t.path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    t.buffer.version()
                )
            })
            .collect();
        if self.last_recovery_sig.as_deref() == Some(sig.as_str()) {
            return;
        }
        self.last_recovery_sig = Some(sig.clone());
        if self.tabs.iter().all(|t| !t.dirty) {
            self.cleanup_recovery();
            self.last_recovery_sig = Some(sig);
            return;
        }
        // recovery.toml（TOML形式）。未保存本文はTOML文字列として保存される
        let recovery = config::RecoveryData {
            tabs: self
                .tabs
                .iter()
                .filter(|t| t.dirty && !t.is_image())
                .map(|tab| config::RecoveryTabData {
                    path: tab.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    encoding: tab.encoding.name().to_string(),
                    newline: tab.newline.name().to_string(),
                    text: tab.buffer.text(),
                })
                .collect(),
        };
        // 直列化失敗時は既存の復旧データを上書きしない
        let Some(out) = config::recovery_to_toml_checked(&recovery) else {
            return;
        };
        self.recovery_write_gen += 1;
        let generation = self.recovery_write_gen;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { write_file_atomic_guarded(&recovery_path(), &out, generation) })
                .await;
            if result.is_err() {
                let _ = this.update(cx, |this, _| {
                    if this.last_recovery_sig.as_deref() == Some(sig.as_str()) {
                        this.last_recovery_sig = None;
                    }
                });
            }
        })
        .detach();
    }

    fn cleanup_recovery(&mut self) {
        // 世代を進めて、古い非同期書き出しが削除後に復活させないようにする
        self.recovery_write_gen += 1;
        delete_file_guarded(&recovery_path(), self.recovery_write_gen);
        self.last_recovery_sig = None;
        // 旧SagamiNote側も消す（残すと引き継ぎで復旧提案が繰り返される）
        config::clear_recovery_files();
    }

    fn restore_recovery(&mut self, cx: &mut Context<Self>) {
        self.recovery_offer = false;
        let Some(recovery) = config::load_recovery() else {
            return;
        };
        let mut restored = 0;
        for entry in recovery.tabs {
            let path = entry.path.map(PathBuf::from);
            let title = path
                .as_ref()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| t("msg.recovered_note").to_string());
            self.tabs.push(Tab {
                id: next_tab_id(),
                born: Instant::now(),
                buffer: Buffer::from_text(&entry.text),
                path,
                title,
                untitled_number: None,
                encoding: Encoding::from_name(&entry.encoding).unwrap_or(Encoding::Utf8),
                newline: if entry.newline == "CRLF" {
                    Newline::CrLf
                } else {
                    Newline::Lf
                },
                dirty: true,
                scroll_line: 0,
                scroll_col: 0,
                scroll_sub: 0,
                git: None,
                diff: HashMap::new(),
                loading: false,
                git_seq: 0,
                md_mode: MdMode::Edit,
                disk_stamp: None,
                external_ack_stamp: None,
                deleted_notified: false,
                reload_seq: 0,
                reloading: false,
                has_bom: false,
                disk_hash: None,
                diff_tab: None,
                image_tab: None,
                pane: 0,
                sync_id: 0,
                synced_buffer_id: 0,
                synced_version: 0,
            });
            restored += 1;
        }
        if restored > 0 {
            // 空の無題タブが残っていたら消す
            if self.tabs.len() > restored
                && self.tabs[0].path.is_none()
                && !self.tabs[0].dirty
                && self.tabs[0].buffer.byte_count() == 0
            {
                self.tabs.remove(0);
            }
            self.active = self.tabs.len() - 1;
            for index in 0..self.tabs.len() {
                self.refresh_tab_git(index, cx);
            }
            self.status = tf("msg.recovered_notes", &[("count", &restored.to_string())]);
        }
        self.cleanup_recovery();
    }
}

fn recovery_path() -> PathBuf {
    config::config_dir().join("recovery.toml")
}

fn session_path() -> PathBuf {
    config::config_dir().join("session.toml")
}

/// セッションを読み込む。旧 session.txt や旧SagamiNoteディレクトリからの
/// 引き継ぎ・移行は sagamicode-config 側で行う。
fn load_session_file() -> Option<(usize, Vec<SessionTab>)> {
    config::load_session().map(session_data_to_tabs)
}

fn session_data_to_tabs(session: config::SessionData) -> (usize, Vec<SessionTab>) {
    let tabs = session
        .tabs
        .into_iter()
        .map(|tab| SessionTab {
            path: tab.path.map(PathBuf::from),
            title: tab.title,
            cursor: Pos::new(tab.cursor_line, tab.cursor_col),
            scroll_line: tab.scroll_line,
            scroll_col: tab.scroll_col,
            encoding: Encoding::from_name(&tab.encoding).unwrap_or(Encoding::Utf8),
            newline: Newline::from_name(&tab.newline).unwrap_or(Newline::Lf),
            dirty_text: tab.dirty_text,
        })
        .collect();
    (session.active, tabs)
}

/// セッション／復旧ファイルの直列化書き出し。
/// 同一パスへの書き込み・削除はロックで直列化し、古い世代の
/// 非同期書き出しが新しい同期書き出し（終了時）や削除を
/// 後から上書き／復活させないようにする。
fn guarded_write_state() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, u64>> {
    use std::sync::OnceLock;
    static STATE: OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, u64>>> =
        OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn write_file_atomic_guarded(
    path: &std::path::Path,
    text: &str,
    generation: u64,
) -> std::io::Result<()> {
    let mut written = guarded_write_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if written.get(path).is_some_and(|done| *done >= generation) {
        return Ok(());
    }
    atomic_write_bytes(path, text.as_bytes())?;
    written.insert(path.to_path_buf(), generation);
    Ok(())
}

/// 世代付き削除（古い非同期書き出しの復活防止）。
fn delete_file_guarded(path: &std::path::Path, generation: u64) {
    let mut written = guarded_write_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if written.get(path).is_some_and(|done| *done >= generation) {
        return;
    }
    let _ = std::fs::remove_file(path);
    written.insert(path.to_path_buf(), generation);
}

/// セッションに保存するタブ1枚分。
struct SessionTab {
    path: Option<PathBuf>,
    title: String,
    cursor: Pos,
    scroll_line: usize,
    scroll_col: usize,
    encoding: Encoding,
    newline: Newline,
    dirty_text: Option<String>,
}

/// セッション形式は session.toml（TOML）。実体は sagamicode-config 側。
/// 直列化に失敗したら None（呼び出し側は書かないこと）。
fn serialize_session(active: usize, tabs: &[SessionTab]) -> Option<String> {
    let session = config::SessionData {
        active,
        tabs: tabs
            .iter()
            .map(|tab| config::SessionTabData {
                path: tab.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                title: tab.title.clone(),
                cursor_line: tab.cursor.line,
                cursor_col: tab.cursor.col,
                scroll_line: tab.scroll_line,
                scroll_col: tab.scroll_col,
                encoding: tab.encoding.name().to_string(),
                newline: tab.newline.name().to_string(),
                dirty_text: tab.dirty_text.clone(),
            })
            .collect(),
    };
    config::session_to_toml_checked(&session)
}

/// TOML形式としてパースする（テスト用）。
#[cfg(test)]
fn parse_session(data: &str) -> Option<(usize, Vec<SessionTab>)> {
    config::session_from_toml(data).map(session_data_to_tabs)
}

// ---------- UTF-16変換（IME用） ----------

fn utf16_len(s: &str) -> usize {
    s.chars().map(|c| c.len_utf16()).sum()
}

fn utf16_to_byte(s: &str, utf16_index: usize) -> usize {
    let mut count = 0;
    for (byte, ch) in s.char_indices() {
        if count >= utf16_index {
            return byte;
        }
        count += ch.len_utf16();
    }
    s.len()
}

/// バッファ全体テキスト中のUTF-16オフセットをPosに変換する。
/// rope の集計で変換するので全文コピー・全走査はしない。
fn utf16_offset_to_pos(buffer: &Buffer, utf16_index: usize) -> Pos {
    buffer.utf16_offset_to_pos(utf16_index)
}

/// Posをバッファ全体テキスト中のUTF-16オフセットに変換する。
fn pos_to_utf16_offset(buffer: &Buffer, pos: Pos) -> usize {
    buffer.pos_to_utf16_offset(pos)
}

impl NoteApp {
    // ---------- メニュー ----------

    fn handle_menu_action(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        if self.modal_open() {
            cx.notify();
            return;
        }
        // 読み込み中タブへの編集系操作は受け付けない
        if self.tab().loading
            && matches!(
                action,
                MenuAction::Undo
                    | MenuAction::Redo
                    | MenuAction::Cut
                    | MenuAction::Paste
                    | MenuAction::Delete
                    | MenuAction::DuplicateLines
                    | MenuAction::MoveLineUp
                    | MenuAction::MoveLineDown
                    | MenuAction::ToggleComment
                    | MenuAction::DeleteLines
                    | MenuAction::InsertLineBelow
                    | MenuAction::InsertLineAbove
                    | MenuAction::Save
            )
        {
            cx.notify();
            return;
        }
        // diff／画像タブは読み取り専用（編集・検索・履歴系は受け付けない）
        if self.tab().is_readonly()
            && matches!(
                action,
                MenuAction::Undo
                    | MenuAction::Redo
                    | MenuAction::Cut
                    | MenuAction::Copy
                    | MenuAction::Paste
                    | MenuAction::Delete
                    | MenuAction::SelectAll
                    | MenuAction::Find
                    | MenuAction::Replace
                    | MenuAction::MdEdit
                    | MenuAction::MdPreview
                    | MenuAction::MdSplit
                    | MenuAction::FileHistory
            )
        {
            cx.notify();
            return;
        }
        match action {
            MenuAction::NewTab => self.new_tab(),
            MenuAction::NewProject => self.open_new_project_dialog(),
            MenuAction::Open => self.pick_open(cx),
            MenuAction::Save => self.save_active(cx),
            MenuAction::SaveAs => self.save_active_as(cx),
            MenuAction::Recent => self.show_recent = true,
            MenuAction::Quit => {
                if self.request_quit(window) {
                    window.remove_window();
                }
            }
            MenuAction::Undo => {
                self.target = FocusTarget::Editor;
                if self.tab_mut().buffer.undo() {
                    self.mark_dirty();
                }
            }
            MenuAction::Redo => {
                self.target = FocusTarget::Editor;
                if self.tab_mut().buffer.redo() {
                    self.mark_dirty();
                }
            }
            MenuAction::Cut => {
                self.target = FocusTarget::Editor;
                self.cut_selection(cx);
            }
            MenuAction::Copy => self.copy_selection(cx),
            MenuAction::Paste => {
                self.target = FocusTarget::Editor;
                self.paste(cx);
            }
            MenuAction::Delete => {
                self.target = FocusTarget::Editor;
                if self.tab().buffer.selected_text().is_some() {
                    self.tab_mut().buffer.insert_text("");
                } else {
                    self.tab_mut().buffer.delete_forward();
                }
                self.mark_dirty();
            }
            MenuAction::SelectAll => {
                self.target = FocusTarget::Editor;
                self.tab_mut().buffer.select_all();
            }
            MenuAction::Find => {
                self.find_open = true;
                if self.target == FocusTarget::Editor
                    && let Some(text) = self.tab().buffer.selected_text()
                    && !text.contains('\n')
                {
                    self.search_query = text;
                }
                self.focus_field_end(FocusTarget::Search);
            }
            MenuAction::Replace => {
                self.find_open = true;
                self.replace_open = true;
                self.focus_field_end(FocusTarget::Search);
            }
            MenuAction::ToggleLineNumbers => {
                self.config.show_line_numbers = !self.config.show_line_numbers;
                self.save_config();
            }
            MenuAction::ToggleWordWrap => self.toggle_word_wrap(),
            // 画像タブでは表示メニューのズームも画像ズームとして働く
            MenuAction::ZoomIn if self.tab().is_image() => self.image_zoom_by(1.25),
            MenuAction::ZoomOut if self.tab().is_image() => self.image_zoom_by(1.0 / 1.25),
            MenuAction::ZoomReset if self.tab().is_image() => self.image_zoom_fit(),
            MenuAction::ZoomIn => self.set_zoom(self.config.font_size + 1.0),
            MenuAction::ZoomOut => self.set_zoom(self.config.font_size - 1.0),
            MenuAction::ZoomReset => self.set_zoom(14.0),
            MenuAction::ToggleDark => {
                self.config.dark = !self.config.dark;
                self.save_config();
            }
            MenuAction::ToggleSourceControl => self.toggle_scm(cx),
            MenuAction::ToggleExplorer => self.toggle_explorer(cx),
            MenuAction::MdEdit => self.set_md_mode(MdMode::Edit),
            MenuAction::MdPreview => self.set_md_mode(MdMode::Preview),
            MenuAction::MdSplit => self.set_md_mode(MdMode::Split),
            MenuAction::DuplicateLines
            | MenuAction::MoveLineUp
            | MenuAction::MoveLineDown
            | MenuAction::ToggleComment
            | MenuAction::DeleteLines
            | MenuAction::InsertLineBelow
            | MenuAction::InsertLineAbove => self.line_op(action),
            MenuAction::FileHistory => {
                if self.history.is_some() {
                    self.close_history();
                } else {
                    self.open_history(cx);
                }
            }
            MenuAction::Settings => self.open_settings(self.settings_tab),
            MenuAction::ToggleHighlight => {
                self.config.syntax_highlight = !self.config.syntax_highlight;
                self.save_config();
            }
            MenuAction::ToggleAnimations => {
                self.config.animations = !self.config.animations;
                self.save_config();
                self.status = tf(
                    "msg.animations_state",
                    &[("state", if self.config.animations { "ON" } else { "OFF" })],
                );
            }
            MenuAction::ToggleMinimap => {
                self.config.show_minimap = !self.config.show_minimap;
                self.save_config();
                self.status = tf(
                    "msg.minimap_state",
                    &[(
                        "state",
                        if self.config.show_minimap {
                            "ON"
                        } else {
                            "OFF"
                        },
                    )],
                );
            }
            MenuAction::ToggleIndentGuides => {
                self.config.show_indent_guides = !self.config.show_indent_guides;
                self.save_config();
                self.status = tf(
                    "msg.indent_guides_state",
                    &[(
                        "state",
                        if self.config.show_indent_guides {
                            "ON"
                        } else {
                            "OFF"
                        },
                    )],
                );
            }
            MenuAction::ToggleTerminal => self.toggle_terminal(cx),
            MenuAction::SplitEditor => self.split_active_to_other_pane(cx),
            MenuAction::FocusLeftPane => self.focus_pane(0, cx),
            MenuAction::FocusRightPane => self.focus_pane(1, cx),
            MenuAction::MoveTabToOtherPane => {
                let index = self.active;
                self.move_tab_to_other_pane(index, cx);
            }
            MenuAction::CloseSplit => self.close_split(cx),
            MenuAction::NewTerminal => self.new_terminal(cx),
            MenuAction::CommandPalette => self.open_palette(palette::PaletteMode::Command, cx),
            MenuAction::FilePalette => self.open_palette(palette::PaletteMode::File, cx),
            MenuAction::SetLanguage(pref) => self.set_language(pref),
            MenuAction::GithubGist => self.github_open_gist(),
            MenuAction::GithubIssues => self.github_open_issues(cx),
            MenuAction::GithubSettings => {
                // GitHubカテゴリ（一般の次々…ではなく専用カテゴリ）を開く
                self.open_settings(crate::ui::SETTINGS_TAB_GITHUB);
            }
            MenuAction::GithubLogout => self.github_logout(),
        }
        cx.notify();
    }

    // ---------- キーボード ----------

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_caret_blink();
        // IME変換中はEnter（確定）やBackspace等をIME側に任せる
        if self.marked_utf16.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        // platform（Win/Cmd）は含めない。Win+` 等で誤発火するため。
        let ctrl = event.keystroke.modifiers.control;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;

        // エラーダイアログ表示中はEsc／Enterで閉じるだけ
        // （背後のダイアログや編集より優先する）
        if !self.error_dialogs.is_empty() {
            if matches!(key, "escape" | "enter") {
                self.close_error_dialog();
            }
            cx.notify();
            return;
        }

        // 単一行入力欄の編集キー（矢印・Home/End・選択・コピペ等）。
        // 欄ごとの確定操作（Enter/Esc/Tab）やグローバルショートカット
        // （Ctrl+F等）は消費せず後段へ流す。
        if self.handle_line_input_key(key, ctrl, shift, alt, cx) {
            return;
        }

        // 「新しいプロジェクトを作成」ダイアログ（名前入力はIME経由）
        if self.new_project.is_some() {
            // 作成中は入力を受け付けない（完了結果と競合するため）
            if self
                .new_project
                .as_ref()
                .is_some_and(|state| state.creating)
            {
                return;
            }
            match key {
                "escape" => self.new_project_escape(),
                "enter" => self.new_project_enter(cx),
                "backspace" => {
                    if let Some(state) = &mut self.new_project {
                        state.name.pop();
                        state.error = None;
                    }
                }
                "v" if ctrl => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                        && let Some(state) = &mut self.new_project
                    {
                        state.name.push_str(&text.replace(['\n', '\r'], ""));
                        state.error = None;
                    }
                }
                "tab" | "down" | "up" => {
                    if let Some(state) = &mut self.new_project {
                        state.language = state.language.cycled(key == "up");
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // ブランチダイアログ（名前入力はIME経由）
        if self.branch_dialog.is_some() {
            if self
                .branch_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy)
            {
                return;
            }
            match key {
                "escape" => self.close_branch_dialog(),
                "enter" => self.create_branch(cx),
                "backspace" => {
                    if let Some(dialog) = &mut self.branch_dialog {
                        dialog.new_name.pop();
                        dialog.error = None;
                    }
                }
                "v" if ctrl => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                        && let Some(dialog) = &mut self.branch_dialog
                    {
                        dialog
                            .new_name
                            .push_str(&text.replace(['\n', '\r', ' '], ""));
                        dialog.error = None;
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // アップデートダイアログ表示中はEscで閉じるだけ
        // （ダウンロード中でも閉じてよく、上部バーから再表示できる）。
        if self.update.dialog_open {
            if key == "escape" {
                self.close_update_dialog();
            }
            cx.notify();
            return;
        }

        // 認証コードダイアログ表示中はEscで閉じるだけ（承認待ちは続く）。
        // セットアップ／設定の上に重なっているので先に処理する。
        if self.github_login_dialog {
            if key == "escape" {
                self.close_github_login_dialog();
            }
            cx.notify();
            return;
        }

        // 設定画面の検索欄（文字はIME経由。Escで検索をクリアして
        // フォーカスを外す。もう一度Escで設定を閉じる）
        if self.show_settings && self.target == FocusTarget::SettingsSearch {
            match key {
                "escape" => {
                    self.settings_query.clear();
                    self.target = FocusTarget::Editor;
                }
                "backspace" => {
                    self.settings_query.pop();
                }
                "v" if ctrl => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        self.settings_query
                            .push_str(&text.replace(['\n', '\r'], " "));
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // アクセント色カスタム入力欄（設定／セットアップ内。文字はIME経由）。
        // Enterで適用、Escは入力欄から外れるだけ（もう一度Escで閉じる）
        if self.accent_input_active() {
            match key {
                "escape" => {
                    self.target = FocusTarget::Editor;
                    self.accent_input_error = false;
                }
                "enter" => self.apply_accent_input(),
                "backspace" => {
                    self.accent_input.pop();
                    self.accent_input_error = false;
                }
                "v" if ctrl => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        self.accent_input
                            .push_str(&text.replace(['\n', '\r', ' '], ""));
                        self.accent_input_error = false;
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        // 設定／セットアップを閉じたあとに残ったフォーカスはエディタに戻す
        if self.target == FocusTarget::AccentColor
            || (self.target == FocusTarget::SettingsSearch && !self.show_settings)
        {
            self.target = FocusTarget::Editor;
        }

        // 初回セットアップ表示中はEscで閉じる（完了扱い）、Enterで次へ
        if self.setup.is_some() {
            match key {
                "escape" => self.close_setup(),
                "enter" => self.setup_next(),
                _ => {}
            }
            cx.notify();
            return;
        }

        // ダイアログ表示中はEscだけ受ける（背後の編集を止める）
        if self.show_settings
            || self.confirm.is_some()
            || self.preview.is_some()
            || self.discard_confirm.is_some()
            || self.explorer.delete_confirm.is_some()
            || self.external_confirm.is_some()
            || self.recovery_offer
        {
            if key == "escape" {
                self.show_settings = false;
                self.confirm = None;
                self.quit_terminal_dont_ask_again = false;
                self.preview = None;
                self.discard_confirm = None;
                self.explorer.delete_confirm = None;
                // 外部変更はEsc=自分の変更を保持（了承済みにして再提示ループを防ぐ）
                if self.external_confirm.is_some() {
                    self.resolve_external_confirm(false, cx);
                }
                cx.notify();
            }
            return;
        }
        // メニューが開いているときはEscで閉じる、Alt+文字で切替
        if key == "escape"
            && (self.open_menu.is_some() || self.show_recent || self.tab_context.is_some())
        {
            self.open_menu = None;
            self.show_recent = false;
            self.tab_context = None;
            cx.notify();
            return;
        }
        if self.recovery_offer {
            return;
        }
        // コマンドパレット表示中（文字入力はIME経由）
        if self.palette_state.is_some() {
            match key {
                "escape" => self.close_palette(),
                "up" => self.palette_move(-1),
                "down" => self.palette_move(1),
                "pageup" => self.palette_move(-12),
                "pagedown" => self.palette_move(12),
                "enter" => self.execute_palette_selection(window, cx),
                "backspace" => {
                    if let Some(state) = &mut self.palette_state {
                        state.query.pop();
                        state.selected = 0;
                    }
                }
                "p" if ctrl && shift => {
                    self.open_palette(palette::PaletteMode::Command, cx);
                }
                "p" if ctrl => {
                    self.open_palette(palette::PaletteMode::File, cx);
                }
                "n" if ctrl => self.palette_move(1),
                _ => {}
            }
            cx.notify();
            return;
        }
        // Ctrl+` でターミナルパネル開閉（ターミナルフォーカス中も効く。
        // 日本語配列では ` が Shift+@ の位置にあるため key_char も見る）
        // Ctrl+@ も開閉に使うが、ターミナル中は NUL 入力として
        // シェルへ送るためエディタ側でのみ効かせる。
        let key_char = event.keystroke.key_char.as_deref();
        if ctrl
            && (key == "`"
                || key_char == Some("`")
                || (self.target != FocusTarget::Terminal && (key == "@" || key_char == Some("@"))))
        {
            self.toggle_terminal(cx);
            cx.notify();
            return;
        }
        // ターミナルフォーカス中はキー入力をシェルへ送る
        // （Ctrl+S等のエディタショートカットを誤発火させない）
        if self.target == FocusTarget::Terminal {
            self.on_terminal_key(event, cx);
            return;
        }
        // 読み込み中のタブへの文字入力・編集は受け付けない
        if self.target == FocusTarget::Editor
            && self.tab().loading
            && !(ctrl
                && matches!(
                    key,
                    "n" | "o" | "t" | "w" | "tab" | "g" | "e" | "p" | "\\" | "¥" | "1" | "2"
                ))
        {
            return;
        }
        // 画像タブは読み取り専用。編集系ショートカットは受け付けず、
        // ズーム（Ctrl＋/−/0、＋/−キー）とパン（矢印）だけ効かせる。
        if self.target == FocusTarget::Editor && self.tab().is_image() {
            if ctrl && shift && matches!(key, "s" | "d" | "k" | "v") {
                return;
            }
            if ctrl {
                match key {
                    "s" | "a" | "c" | "x" | "v" | "z" | "y" | "f" | "h" | "/" | "enter" => {
                        if key == "s" {
                            self.status = t("msg.image_readonly").to_string();
                            cx.notify();
                        }
                        return;
                    }
                    "=" | "+" => {
                        self.image_zoom_by(1.25);
                        cx.notify();
                        return;
                    }
                    "-" => {
                        self.image_zoom_by(1.0 / 1.25);
                        cx.notify();
                        return;
                    }
                    "0" => {
                        self.image_zoom_fit();
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            } else if !alt {
                match key {
                    "left" => self.image_pan_by(40.0, 0.0),
                    "right" => self.image_pan_by(-40.0, 0.0),
                    "up" => self.image_pan_by(0.0, 40.0),
                    "down" => self.image_pan_by(0.0, -40.0),
                    "pageup" => self.image_pan_by(0.0, 200.0),
                    "pagedown" => self.image_pan_by(0.0, -200.0),
                    "+" | "=" => self.image_zoom_by(1.25),
                    "-" => self.image_zoom_by(1.0 / 1.25),
                    "0" => self.image_zoom_fit(),
                    "1" => self.image_zoom_actual(),
                    // 編集キーはバッファへ流さない
                    "backspace" | "delete" | "enter" | "tab" | "space" => {}
                    _ => {}
                }
                if matches!(
                    key,
                    "left"
                        | "right"
                        | "up"
                        | "down"
                        | "pageup"
                        | "pagedown"
                        | "+"
                        | "="
                        | "-"
                        | "0"
                        | "1"
                        | "backspace"
                        | "delete"
                        | "enter"
                        | "tab"
                        | "space"
                ) {
                    cx.notify();
                    return;
                }
            }
        }
        // diffタブは読み取り専用。編集系ショートカットは受け付けず、
        // スクロールキーだけ効かせる（タブ切替・パネル等は通常通り）。
        if self.target == FocusTarget::Editor && self.tab().is_diff() {
            if ctrl
                && matches!(
                    key,
                    "s" | "a" | "c" | "x" | "v" | "z" | "y" | "f" | "h" | "/" | "enter"
                )
            {
                return;
            }
            if ctrl && shift && matches!(key, "s" | "d" | "k" | "v") {
                return;
            }
            if !ctrl && !alt {
                let page = self.visible_lines();
                let tab = self.tab_mut();
                let max_scroll = tab
                    .diff_tab
                    .as_ref()
                    .map(|d| d.lines.len().saturating_sub(1))
                    .unwrap_or(0);
                match key {
                    "up" => tab.scroll_line = tab.scroll_line.saturating_sub(1),
                    "down" => tab.scroll_line = (tab.scroll_line + 1).min(max_scroll),
                    "pageup" => tab.scroll_line = tab.scroll_line.saturating_sub(page),
                    "pagedown" => tab.scroll_line = (tab.scroll_line + page).min(max_scroll),
                    "home" => tab.scroll_line = 0,
                    "end" => tab.scroll_line = max_scroll,
                    "left" => tab.scroll_col = tab.scroll_col.saturating_sub(4),
                    "right" => tab.scroll_col += 4,
                    _ => {}
                }
                if matches!(
                    key,
                    "up" | "down" | "pageup" | "pagedown" | "home" | "end" | "left" | "right"
                ) {
                    cx.notify();
                    return;
                }
            }
        }

        if ctrl {
            match key {
                "p" if shift => self.open_palette(palette::PaletteMode::Command, cx),
                "p" => self.open_palette(palette::PaletteMode::File, cx),
                "n" => self.new_tab(),
                "o" => self.pick_open(cx),
                "s" if shift => self.save_active_as(cx),
                "s" => self.save_active(cx),
                "t" => self.new_tab(),
                "w" => {
                    let index = self.active;
                    self.request_close_tab(index);
                }
                "f" => {
                    self.find_open = true;
                    if self.target != FocusTarget::Search {
                        if self.target == FocusTarget::Editor
                            && let Some(text) = self.tab().buffer.selected_text()
                            && !text.contains('\n')
                        {
                            self.search_query = text;
                        }
                        self.focus_field_end(FocusTarget::Search);
                    }
                }
                "h" => {
                    self.find_open = true;
                    self.replace_open = true;
                    if self.target != FocusTarget::Search {
                        self.focus_field_end(FocusTarget::Search);
                    }
                }
                "a" if self.target == FocusTarget::Editor => {
                    self.tab_mut().buffer.select_all();
                }
                "v" if shift => self.cycle_md_mode(),
                "d" if shift && self.target == FocusTarget::Editor => {
                    self.line_op(MenuAction::DuplicateLines)
                }
                "k" if shift && self.target == FocusTarget::Editor => {
                    self.line_op(MenuAction::DeleteLines)
                }
                "/" if self.target == FocusTarget::Editor => {
                    self.line_op(MenuAction::ToggleComment)
                }
                "c" if self.target == FocusTarget::Editor => self.copy_selection(cx),
                "x" if self.target == FocusTarget::Editor => self.cut_selection(cx),
                "v" if self.target == FocusTarget::Editor => self.paste(cx),
                "z" if self.target == FocusTarget::Editor => {
                    if self.tab_mut().buffer.undo() {
                        self.mark_dirty();
                    }
                }
                "y" if self.target == FocusTarget::Editor => {
                    if self.tab_mut().buffer.redo() {
                        self.mark_dirty();
                    }
                }
                "tab" => {
                    if !self.tabs.is_empty() {
                        self.active = (self.active + 1) % self.tabs.len();
                        self.scm_stale = true;
                        if self.show_scm {
                            self.refresh_scm(cx);
                        }
                    }
                }
                "enter" if self.target == FocusTarget::Commit => self.git_commit(0, cx),
                "enter" if self.target == FocusTarget::StashMessage => self.create_stash(cx),
                "enter" if shift && self.target == FocusTarget::Editor => {
                    self.line_op(MenuAction::InsertLineAbove)
                }
                "enter" if self.target == FocusTarget::Editor => {
                    self.line_op(MenuAction::InsertLineBelow)
                }
                "g" if shift => self.toggle_scm(cx),
                "e" if shift => self.toggle_explorer(cx),
                // 分割: Ctrl+\（日本語配列では¥キー）で反対側のペインへ複製、
                // Ctrl+1 / Ctrl+2 で左／右ペインへフォーカス
                "\\" | "¥" => self.split_active_to_other_pane(cx),
                "1" => self.focus_pane(0, cx),
                "2" => self.focus_pane(1, cx),
                "=" | "+" => self.set_zoom(self.config.font_size + 1.0),
                "-" => self.set_zoom(self.config.font_size - 1.0),
                "0" => self.set_zoom(14.0),
                "v" if self.target == FocusTarget::Commit => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        let text = text.replace(['\n', '\r'], " ");
                        self.commit_message.push_str(&text);
                    }
                }
                "v" if self.target == FocusTarget::StashMessage => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        let text = text.replace(['\n', '\r'], " ");
                        self.stash_message.push_str(&text);
                        self.stash_error = None;
                    }
                }
                "v" if self.target == FocusTarget::ExplorerInput => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        let text = text.replace(['\n', '\r', '/', '\\'], "");
                        self.explorer.input.push_str(&text);
                    }
                }
                "v" if matches!(self.target, FocusTarget::Search | FocusTarget::Replace) => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        let text = text.replace(['\n', '\r'], " ");
                        if self.target == FocusTarget::Search {
                            self.search_query.push_str(&text);
                        } else {
                            self.replace_query.push_str(&text);
                        }
                    }
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if alt {
            // Alt+↑/↓ で行移動
            if self.target == FocusTarget::Editor && matches!(key, "up" | "down") {
                self.line_op(if key == "up" {
                    MenuAction::MoveLineUp
                } else {
                    MenuAction::MoveLineDown
                });
                cx.notify();
                return;
            }
            // Alt+F / E / V でメニューを開閉（Windowsのメモ帳風）
            let menu = match key {
                "f" => Some(MenuKind::File),
                "e" => Some(MenuKind::Edit),
                "v" => Some(MenuKind::View),
                _ => None,
            };
            if let Some(menu) = menu {
                self.open_menu = if self.open_menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                cx.notify();
            }
            return;
        }

        // エクスプローラーの名前入力欄（Enterで確定、Escで取消、文字はIME経由）
        if self.target == FocusTarget::ExplorerInput {
            match key {
                "backspace" => {
                    self.explorer.input.pop();
                }
                "enter" => self.explorer_confirm_input(cx),
                "escape" => {
                    self.explorer.cancel_input();
                    self.target = FocusTarget::Editor;
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // スタッシュメッセージ欄の編集（Enterで退避、文字はIME経由）
        if self.target == FocusTarget::StashMessage {
            match key {
                "backspace" => {
                    self.stash_message.pop();
                    self.stash_error = None;
                }
                "enter" => self.create_stash(cx),
                "escape" => self.close_stash_form(),
                _ => {}
            }
            cx.notify();
            return;
        }

        // コミットメッセージ欄の編集（Ctrl+Enterでコミット、文字はIME経由）
        if self.target == FocusTarget::Commit {
            match key {
                "backspace" => {
                    self.commit_message.pop();
                }
                "escape" => {
                    self.target = FocusTarget::Editor;
                    self.commit_menu_open = false;
                }
                _ => {}
            }
            cx.notify();
            return;
        }

        // 検索・置換欄の編集
        if self.target != FocusTarget::Editor {
            let field = if self.target == FocusTarget::Search {
                &mut self.search_query
            } else {
                &mut self.replace_query
            };
            match key {
                "backspace" => {
                    field.pop();
                }
                "escape" => {
                    self.find_open = false;
                    self.replace_open = false;
                    self.target = FocusTarget::Editor;
                }
                "enter" => {
                    if self.target == FocusTarget::Search {
                        self.find_next(!shift);
                    } else {
                        self.replace_one();
                    }
                }
                "tab" => {
                    self.target = if self.target == FocusTarget::Search {
                        FocusTarget::Replace
                    } else {
                        FocusTarget::Search
                    };
                    if self.target == FocusTarget::Replace {
                        self.replace_open = true;
                    }
                }
                // 文字入力はIME経由で受け取る
                _ => {}
            }
            cx.notify();
            return;
        }

        // エディタ編集
        let page = self.visible_lines() as isize;
        let wrap = self.wrap_enabled();
        let tab = self.tab_mut();
        match key {
            "backspace" => {
                tab.buffer.backspace();
                self.mark_dirty();
            }
            "delete" => {
                tab.buffer.delete_forward();
                self.mark_dirty();
            }
            "enter" => {
                tab.buffer.insert_text("\n");
                self.mark_dirty();
            }
            "tab" => {
                tab.buffer.insert_text("    ");
                self.mark_dirty();
            }
            "left" => {
                tab.buffer.move_left(shift);
                self.ensure_cursor_visible();
            }
            "right" => {
                tab.buffer.move_right(shift);
                self.ensure_cursor_visible();
            }
            "up" => {
                if wrap {
                    self.move_visual_vertical(-1, shift);
                } else {
                    tab.buffer.move_up(shift);
                    self.ensure_cursor_visible();
                }
            }
            "down" => {
                if wrap {
                    self.move_visual_vertical(1, shift);
                } else {
                    tab.buffer.move_down(shift);
                    self.ensure_cursor_visible();
                }
            }
            "home" => {
                tab.buffer.move_home(shift);
                self.ensure_cursor_visible();
            }
            "end" => {
                tab.buffer.move_end(shift);
                self.ensure_cursor_visible();
            }
            "pageup" => {
                if wrap {
                    self.move_visual_vertical(-page, shift);
                } else {
                    tab.buffer.move_page(shift, -page);
                    self.ensure_cursor_visible();
                }
            }
            "pagedown" => {
                if wrap {
                    self.move_visual_vertical(page, shift);
                } else {
                    tab.buffer.move_page(shift, page);
                    self.ensure_cursor_visible();
                }
            }
            "escape" => {
                self.find_open = false;
                self.replace_open = false;
                self.show_recent = false;
                self.close_history();
                self.open_menu = None;
                self.commit_menu_open = false;
            }
            // 文字入力はIME経由（EntityInputHandler）で受け取る
            _ => {}
        }
        let _ = window;
        cx.notify();
    }

    // ---------- マウス ----------

    /// エディタ上のクリック位置をPosに変換する。
    /// 横位置は行テキストを走査し、表示幅（半角=1、全角=2）から列を求める。
    fn pos_for_point(&self, point: Point<Pixels>) -> Pos {
        let bounds = self.editor_bounds[self.tab().pane].get();
        let gutter = if self.config.show_line_numbers {
            64.0
        } else {
            16.0
        };
        let x = f32::from(point.x - bounds.origin.x) - gutter;
        let y = f32::from(point.y - bounds.origin.y);
        let (half_px, full_px) = self.editor_char_widths();
        if self.wrap_enabled() {
            // 視覚行を列挙してクリック行のセグメントを求める
            let row_index = (y / self.line_height()).floor().max(0.0) as usize;
            let rows = self.visual_rows(row_index + 1);
            if let Some((line, start_col, text, _, _, _)) = rows.get(row_index).or(rows.last()) {
                return Pos {
                    line: *line,
                    col: start_col + col_for_text_width_px(text, x, half_px, full_px),
                };
            }
        }
        let tab = self.tab();
        let line = (tab.scroll_line as isize + (y / self.line_height()) as isize)
            .clamp(0, tab.buffer.line_count().saturating_sub(1) as isize)
            as usize;
        // 描画側と同じく横スクロール分を飛ばす（ensure_cursor_visible参照）
        let line_text = tab.buffer.line(line);
        // 描画側は全行を scroll_col 分の名目幅だけ左へ寄せているので、
        // クリック位置にその分を足して列へ戻す。
        let target_px = tab.scroll_col as f32 * half_px + x;
        Pos {
            line,
            col: col_for_text_width_px(line_text, target_px, half_px, full_px),
        }
    }

    fn on_editor_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.reset_caret_blink();
        if self.target == FocusTarget::Terminal {
            // ターミナルの変換中状態をエディタへ持ち込まない
            self.marked_utf16 = None;
            self.terminal.marked = None;
        }
        self.target = FocusTarget::Editor;
        window_focus(self, cx);
        let pos = self.pos_for_point(event.position);
        if event.click_count >= 2 {
            // ダブルクリックで単語選択
            // 長大行でも全文字を集めないよう、クリック位置の前後だけ見る
            let line_text = self.tab().buffer.line(pos.line);
            let window_start = pos.col.saturating_sub(512);
            let chars: Vec<char> = line_text.chars().skip(window_start).take(1024).collect();
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let mut start = pos.col.saturating_sub(window_start).min(chars.len());
            let mut end = start;
            if start < chars.len() && is_word(chars[start]) {
                while start > 0 && is_word(chars[start - 1]) {
                    start -= 1;
                }
                while end < chars.len() && is_word(chars[end]) {
                    end += 1;
                }
            }
            let start = window_start + start;
            let end = window_start + end;
            let tab = self.tab_mut();
            tab.buffer.set_cursor(
                Pos {
                    line: pos.line,
                    col: start,
                },
                false,
            );
            tab.buffer.set_cursor(
                Pos {
                    line: pos.line,
                    col: end,
                },
                true,
            );
        } else {
            self.tab_mut().buffer.set_cursor(pos, event.modifiers.shift);
            self.mouse_selecting = true;
        }
        cx.notify();
    }

    fn on_editor_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.mouse_selecting && event.pressed_button == Some(MouseButton::Left) {
            let pos = self.pos_for_point(event.position);
            self.tab_mut().buffer.set_cursor(pos, true);
            self.ensure_cursor_visible();
            cx.notify();
        }
    }

    fn on_editor_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / self.line_height(),
        };
        if self.wrap_enabled() {
            // 視覚行単位でスクロール（折り返し行の途中でも止まれる）
            self.scroll_visual_rows(-(delta.round() as isize));
            cx.notify();
            return;
        }
        let tab = self.tab_mut();
        let max_scroll = match &tab.diff_tab {
            Some(diff) => diff.lines.len().saturating_sub(1),
            None => tab.buffer.line_count().saturating_sub(1),
        };
        let next = (tab.scroll_line as f32 - delta).clamp(0.0, max_scroll as f32);
        tab.scroll_line = next as usize;
        tab.scroll_sub = 0;
        cx.notify();
    }
}

fn window_focus(_app: &NoteApp, _cx: &mut Context<NoteApp>) {
    // フォーカスはrender側で常時維持する
}

// ---------- IME（EntityInputHandler） ----------

impl NoteApp {
    /// IME対象テキスト全体（エディタは全文、検索/置換は欄の文字列）。
    fn ime_text(&self) -> String {
        match self.target {
            FocusTarget::Editor => self.tab().buffer.text(),
            FocusTarget::Search => self.search_query.clone(),
            FocusTarget::Replace => self.replace_query.clone(),
            FocusTarget::Commit => self.commit_message.clone(),
            FocusTarget::StashMessage => self.stash_message.clone(),
            FocusTarget::ExplorerInput => self.explorer.input.clone(),
            FocusTarget::NewProject => self
                .new_project
                .as_ref()
                .map(|state| state.name.clone())
                .unwrap_or_default(),
            FocusTarget::Palette => self
                .palette_state
                .as_ref()
                .map(|state| state.query.clone())
                .unwrap_or_default(),
            FocusTarget::BranchName => self
                .branch_dialog
                .as_ref()
                .map(|dialog| dialog.new_name.clone())
                .unwrap_or_default(),
            FocusTarget::AccentColor if self.accent_input_active() => self.accent_input.clone(),
            FocusTarget::SettingsSearch if self.show_settings => self.settings_query.clone(),
            // 設定／セットアップが閉じている間はエディタ扱い
            FocusTarget::AccentColor | FocusTarget::SettingsSearch => self.tab().buffer.text(),
            // ターミナルは変換中文字列だけがIME対象
            FocusTarget::Terminal => self.terminal.marked.clone().unwrap_or_default(),
        }
    }

    /// IME対象のカーソル位置（UTF-16オフセット）。
    fn ime_caret(&self) -> usize {
        match self.target {
            FocusTarget::Editor => {
                let tab = self.tab();
                pos_to_utf16_offset(&tab.buffer, tab.buffer.cursor())
            }
            FocusTarget::AccentColor if !self.accent_input_active() => {
                let tab = self.tab();
                pos_to_utf16_offset(&tab.buffer, tab.buffer.cursor())
            }
            FocusTarget::Terminal => self
                .terminal
                .marked
                .as_ref()
                .map(|text| utf16_len(text))
                .unwrap_or(0),
            target => {
                let text = self.field_text(target);
                let caret = self.line_input.caret_for(target, &text);
                utf16_len(&text[..caret])
            }
        }
    }

    fn ime_replace(&mut self, range: Range<usize>, text: &str, record_undo: bool) {
        // モーダル表示中は背後を編集しない（パレット／新規プロジェクト自身は除く）
        // 設定／セットアップを閉じたあとに残ったフォーカスはエディタに戻す
        if self.target == FocusTarget::AccentColor && !self.accent_input_active() {
            self.target = FocusTarget::Editor;
        }
        if self.modal_open()
            && !matches!(
                self.target,
                FocusTarget::Palette
                    | FocusTarget::NewProject
                    | FocusTarget::BranchName
                    | FocusTarget::AccentColor
                    | FocusTarget::SettingsSearch
            )
        {
            return;
        }
        match self.target {
            FocusTarget::Terminal => {
                // 通常は replace_text_in_range 側で処理する（防御的）
                if !text.is_empty() {
                    self.terminal_write(text.replace('\n', "\r").as_bytes());
                }
            }
            FocusTarget::Editor => {
                if self.tab().loading || self.tab().is_readonly() {
                    return;
                }
                let start = utf16_offset_to_pos(&self.tab().buffer, range.start);
                let end = utf16_offset_to_pos(&self.tab().buffer, range.end);
                self.tab_mut()
                    .buffer
                    .replace_range(start, end, text, record_undo);
                self.mark_dirty();
            }
            FocusTarget::Search
            | FocusTarget::Replace
            | FocusTarget::Commit
            | FocusTarget::StashMessage
            | FocusTarget::ExplorerInput
            | FocusTarget::NewProject
            | FocusTarget::BranchName
            | FocusTarget::AccentColor
            | FocusTarget::SettingsSearch
            | FocusTarget::Palette => {
                if self.target == FocusTarget::Palette && self.palette_state.is_none() {
                    return;
                }
                if self.target == FocusTarget::NewProject && self.new_project.is_none() {
                    return;
                }
                if self.target == FocusTarget::BranchName && self.branch_dialog.is_none() {
                    return;
                }
                if self.target == FocusTarget::SettingsSearch && !self.show_settings {
                    return;
                }
                let target = self.target;
                let mut field = self.field_text(target);
                let len = utf16_len(&field);
                let start = utf16_to_byte(&field, range.start.min(len));
                let end = utf16_to_byte(&field, range.end.min(len)).max(start);
                field.replace_range(start..end, text);
                self.set_field_text(target, field);
                // カーソルは挿入文字列の末尾（変換中は変換範囲の末尾）
                self.line_input.set_caret(target, start + text.len(), None);
            }
        }
    }

    /// IME登録用canvas。エディタ／検索・置換欄／コミットメッセージ欄に重ねて使う。
    /// GPUIは最後に登録されたハンドラだけを有効にするため、入力対象の欄にだけ
    /// `register_input` を立てて登録する（boundsが欄の矩形になり、変換候補
    /// ウィンドウも欄の近くに出る）。
    /// `track_bounds` がtrueのときだけエディタ領域としてboundsを記録する
    /// （コミット欄側で上書きするとクリック位置変換が壊れるため）。
    /// エディタ側は入力対象でない間もbounds記録だけは続ける。検索バーが
    /// 開いてエディタが縮んだ直後に古いboundsが残ると、ミニマップの
    /// 表示枠・スクロールバー・最初のクリック位置がずれるため。
    fn ime_canvas(
        &self,
        cx: &mut Context<Self>,
        track_bounds: bool,
        register_input: bool,
    ) -> impl IntoElement + use<> {
        let focus = self.focus.clone();
        let entity = cx.entity();
        let bounds_cell = self.editor_bounds[self.tab().pane].clone();
        canvas(
            move |bounds, _, _| {
                if track_bounds {
                    bounds_cell.set(bounds);
                }
            },
            move |bounds, _, window, cx| {
                if register_input {
                    window.handle_input(
                        &focus,
                        ElementInputHandler::new(bounds, entity.clone()),
                        cx,
                    );
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

impl EntityInputHandler for NoteApp {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.target == FocusTarget::Editor {
            // 全文コピーをせず、要求範囲だけを rope から取り出す。
            let (text, adjusted) = self.tab().buffer.utf16_range_text(range);
            *adjusted_range = Some(adjusted);
            return Some(text);
        }
        let text = self.ime_text();
        let len = utf16_len(&text);
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        *adjusted_range = Some(start..end);
        Some(text[utf16_to_byte(&text, start)..utf16_to_byte(&text, end)].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if let Some(marked) = &self.marked_utf16 {
            return Some(UTF16Selection {
                range: marked.end..marked.end,
                reversed: false,
            });
        }
        if self.target == FocusTarget::Editor
            && let Some((start, end)) = self.tab().buffer.selection_range()
        {
            let buffer = &self.tab().buffer;
            return Some(UTF16Selection {
                range: pos_to_utf16_offset(buffer, start)..pos_to_utf16_offset(buffer, end),
                reversed: false,
            });
        }
        if line_input::field_index(self.target).is_some()
            && !(self.target == FocusTarget::AccentColor && !self.accent_input_active())
        {
            let text = self.field_text(self.target);
            if let Some((start, end)) = self.line_input.selection_for(self.target, &text) {
                return Some(UTF16Selection {
                    range: utf16_len(&text[..start])..utf16_len(&text[..end]),
                    reversed: self.line_input.caret_for(self.target, &text) == start,
                });
            }
        }
        let caret = self.ime_caret();
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_utf16.clone()
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.marked = None;
        self.marked_utf16 = None;
        self.marked_undo_recorded = false;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // エラーダイアログ表示中は背後へ入力しない
        if !self.error_dialogs.is_empty() {
            return;
        }
        if self.target == FocusTarget::Terminal {
            if self.show_settings
                || self.modal_open()
                || self.palette_state.is_some()
                || self.new_project.is_some()
            {
                // ダイアログ表示中は背後のシェルへ送らない
                self.marked_utf16 = None;
                self.terminal.marked = None;
                return;
            }
            // 確定文字列（通常の文字入力含む）をシェルへ送る
            self.marked_utf16 = None;
            self.marked_undo_recorded = false;
            self.terminal.marked = None;
            self.reset_caret_blink();
            if !text.is_empty() {
                self.terminal_write(text.replace('\n', "\r").as_bytes());
            }
            cx.notify();
            return;
        }
        let marked = self.marked_utf16.take();
        let already_recorded = self.marked_undo_recorded;
        self.marked_undo_recorded = false;
        let range = range.or(marked).unwrap_or_else(|| {
            if self.target == FocusTarget::Editor
                && let Some((start, end)) = self.tab().buffer.selection_range()
            {
                let buffer = &self.tab().buffer;
                return pos_to_utf16_offset(buffer, start)..pos_to_utf16_offset(buffer, end);
            }
            if line_input::field_index(self.target).is_some()
                && !(self.target == FocusTarget::AccentColor && !self.accent_input_active())
            {
                let text = self.field_text(self.target);
                if let Some((start, end)) = self.line_input.selection_for(self.target, &text) {
                    return utf16_len(&text[..start])..utf16_len(&text[..end]);
                }
            }
            let caret = self.ime_caret();
            caret..caret
        });
        self.reset_caret_blink();
        // 変換中に記録済みなら確定時は二重にUndoを積まない
        self.ime_replace(range, text, !already_recorded);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // エラーダイアログ表示中は背後へ入力しない
        if !self.error_dialogs.is_empty() {
            return;
        }
        if self.target == FocusTarget::Terminal {
            if self.show_settings
                || self.modal_open()
                || self.palette_state.is_some()
                || self.new_project.is_some()
            {
                self.marked_utf16 = None;
                self.terminal.marked = None;
                return;
            }
            // 変換中文字列はカーソル位置に重ねて表示するだけ
            self.reset_caret_blink();
            self.terminal.marked = if new_text.is_empty() {
                None
            } else {
                Some(new_text.to_string())
            };
            self.marked_utf16 = if new_text.is_empty() {
                None
            } else {
                Some(0..utf16_len(new_text))
            };
            cx.notify();
            return;
        }
        let marked = self.marked_utf16.take();
        let range = range.or(marked).unwrap_or_else(|| {
            if self.target == FocusTarget::Editor
                && let Some((start, end)) = self.tab().buffer.selection_range()
            {
                let buffer = &self.tab().buffer;
                return pos_to_utf16_offset(buffer, start)..pos_to_utf16_offset(buffer, end);
            }
            if line_input::field_index(self.target).is_some()
                && !(self.target == FocusTarget::AccentColor && !self.accent_input_active())
            {
                let text = self.field_text(self.target);
                if let Some((start, end)) = self.line_input.selection_for(self.target, &text) {
                    return utf16_len(&text[..start])..utf16_len(&text[..end]);
                }
            }
            let caret = self.ime_caret();
            caret..caret
        });
        let start_utf16 = range.start;
        self.reset_caret_blink();
        // 変換開始時の1回だけUndoを記録する
        let record = !self.marked_undo_recorded;
        self.marked_undo_recorded = true;
        self.ime_replace(range, new_text, record);
        self.marked_utf16 = if new_text.is_empty() {
            None
        } else {
            Some(start_utf16..start_utf16 + utf16_len(new_text))
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 変換候補ウィンドウはカーソル付近に出す（概算）
        if self.target == FocusTarget::Editor {
            let bounds = self.editor_bounds[self.tab().pane].get();
            let tab = self.tab();
            let cursor = tab.buffer.cursor();
            let gutter = if self.config.show_line_numbers {
                64.0
            } else {
                16.0
            };
            let (half_px, full_px) = self.editor_char_widths();
            let line_text = tab.buffer.line(cursor.line);
            let cursor_px = text_width_px_up_to(line_text, cursor.col, half_px, full_px);
            let (visible_px, row_offset) = if self.wrap_enabled() {
                // 折り返し: セグメント内のxと、スクロール位置からの視覚行差
                let (_, segment_index, _, segment_x) = self.cursor_visual();
                let layout = self.wrap_layout();
                let cursor_visual = layout.get(cursor.line).copied().unwrap_or(0) + segment_index;
                (
                    segment_x,
                    cursor_visual.saturating_sub(self.scroll_visual_index()),
                )
            } else {
                // 描画側と同じく横スクロール分を飛ばす。
                // x座標はカーソルまでの実測幅で計算する。
                let offset_px = tab.scroll_col as f32 * half_px;
                (
                    (cursor_px - offset_px).max(0.0),
                    cursor.line.saturating_sub(tab.scroll_line),
                )
            };
            let x = bounds.origin.x + px(gutter + visible_px);
            let y = bounds.origin.y + px(row_offset as f32 * self.line_height());
            // 候補ウィンドウの基準矩形はカーソル位置の文字幅（行末なら半角1文字分）
            let caret_width = line_text
                .chars()
                .nth(cursor.col)
                .map(|ch| char_width_px_measured(ch, cursor_px, half_px, full_px))
                .filter(|w| *w > 0.0)
                .unwrap_or(half_px);
            return Some(Bounds::new(
                Point::new(x, y),
                size(px(caret_width), px(self.line_height())),
            ));
        }
        if self.target == FocusTarget::Terminal {
            // 変換候補ウィンドウはターミナルのカーソルセル付近に出す
            let bounds = self.terminal.bounds.get();
            let (cell_w, cell_h) = self.terminal_cell_metrics();
            let (col, row) = self.terminal_cursor_cell().unwrap_or((0, 0));
            return Some(Bounds::new(
                Point::new(
                    bounds.origin.x + px(col as f32 * cell_w),
                    bounds.origin.y + px(row as f32 * cell_h),
                ),
                size(px(cell_w), px(cell_h)),
            ));
        }
        // 検索・置換・コミット欄: element_boundsは欄自体の矩形。
        // ラベル（検索/置換のみ）＋入力済みテキスト幅の分だけ右へ寄せ、
        // 変換候補ウィンドウが欄のカーソル付近に出るようにする（概算）。
        let text = self.ime_text();
        let caret_utf16 = self
            .marked_utf16
            .as_ref()
            .map(|range| range.start)
            .unwrap_or_else(|| self.ime_caret());
        let caret_byte = utf16_to_byte(&text, caret_utf16.min(utf16_len(&text)));
        // 欄の文字はtext_sm（14px）。表示幅（半角=1、全角≈1.82）で概算する
        let text_width = display_width(&text[..caret_byte]) * char_width_px(14.0);
        let label_width: f32 = match self.target {
            FocusTarget::Search | FocusTarget::Replace => 36.0, // px_2 + ラベル + gap_1
            _ => 8.0,                                           // px_2のみ
        };
        let max_x = f32::from(element_bounds.size.width) - 16.0;
        let x = element_bounds.origin.x + px((label_width + text_width).min(max_x.max(0.0)));
        Some(Bounds::new(
            Point::new(x, element_bounds.origin.y),
            size(px(2.0), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.target == FocusTarget::Editor {
            let pos = self.pos_for_point(point);
            return Some(pos_to_utf16_offset(&self.tab().buffer, pos));
        }
        Some(self.ime_caret())
    }
}

// ---------- 描画 ----------

impl NoteApp {
    // 上段：アプリマーク＋メニューバー＋タイトルバー一体。
    // 空き領域ドラッグでウィンドウ移動、ダブルクリックで最大化。
    // ドロップダウンは render_menu_overlay で最前面に描く。

    /// 上部バーの更新ボタン（更新があるときだけアカウント表示の左に出す）。
    /// ダウンロード中は進捗%を表示し、クリックでダイアログを再表示する。
    fn render_update_button(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let release = self.update.release()?;
        let narrow = self.viewport_width < 900.0;
        let label = match &self.update.state {
            update_ui::UpdateState::Downloading {
                downloaded, total, ..
            } if *total > 0 => {
                format!("{}%", downloaded * 100 / total)
            }
            _ => t("update.button").to_string(),
        };
        Some(
            div()
                .id("update-button")
                .tooltip(tooltip::text_tooltip(
                    tf("update.available_tip", &[("version", release.version())]),
                    palette,
                ))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_full()
                .flex_shrink_0()
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(0xffffff))
                .bg(self.hover_bg("update-button", Some(palette.button), palette.button_hover))
                .active(|style| style.opacity(0.85))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_hover("update-button", *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_menu = None;
                        this.open_update_dialog();
                        cx.notify();
                    }),
                )
                .child(icon_colored("south", 0xffffff, 14.0))
                .when(!narrow, |el| el.child(label)),
        )
    }

    /// 上部バーのGitHubアカウント表示（メニューとセグメントの間）。
    /// ログイン中は丸アバター＋名前で小メニュー、未ログインはログインボタン。
    /// ボタン以外の空き（flex_1）はウィンドウドロップ用のまま残す。
    fn render_github_account(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // 狭いウィンドウでは名前を落としてアバター／短いラベルだけにする
        let narrow = self.viewport_width < 900.0;
        let base = div()
            .id("github-account")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_full()
            .flex_shrink_0()
            .cursor_pointer()
            .text_sm()
            .text_color(rgb(palette.text))
            .active(|style| style.opacity(0.85))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.set_hover("github-account", *hovered);
                cx.notify();
            }));
        match &self.github_state {
            github_ui::GithubState::LoggedIn { user, avatar } => {
                let display_name = user
                    .name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| user.login.clone());
                let initial = user.login.chars().next().unwrap_or('?').to_string();
                let avatar_el = match avatar {
                    Some(image) => div()
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .overflow_hidden()
                        .child(
                            gpui::img(image.clone())
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded_full(),
                        ),
                    None => div()
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.button))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(0xffffff))
                        .child(initial),
                };
                let open = self.open_menu == Some(MenuKind::Github);
                base.tooltip(tooltip::text_tooltip(
                    tf("github.account_tip", &[("login", &user.login)]),
                    palette,
                ))
                .bg(self.hover_bg(
                    "github-account",
                    if open { Some(palette.hover) } else { None },
                    palette.hover,
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_menu = if this.open_menu == Some(MenuKind::Github) {
                            None
                        } else {
                            Some(MenuKind::Github)
                        };
                        this.show_recent = false;
                        cx.notify();
                    }),
                )
                .child(avatar_el)
                .when(!narrow, |el| {
                    el.child(div().max_w(px(140.0)).truncate().child(display_name))
                })
            }
            github_ui::GithubState::Restoring => {
                // 保存済みトークンの確認中。押してもログインは始まらず、
                // 復元結果も破棄されない無効表示にする
                base.tooltip(tooltip::text_tooltip(t("github.checking"), palette))
                    .text_color(rgb(palette.muted))
                    .cursor_default()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon("sync", light, 16.0))
                    .when(!narrow, |el| el.child(t("github.checking")))
            }
            github_ui::GithubState::Starting | github_ui::GithubState::Waiting { .. } => {
                // 承認待ち中。クリックで認証コードダイアログを再表示する
                base.tooltip(tooltip::text_tooltip(t("github.waiting_short"), palette))
                    .text_color(rgb(palette.muted))
                    .bg(self.hover_bg("github-account", None, palette.hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_menu = None;
                            this.open_github_login_dialog();
                            cx.notify();
                        }),
                    )
                    .child(icon("sync", light, 16.0))
                    .when(!narrow, |el| el.child(t("github.waiting_short")))
            }
            github_ui::GithubState::LoggedOut => base
                .tooltip(tooltip::text_tooltip(t("github.login"), palette))
                .bg(self.hover_bg("github-account", None, palette.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_menu = None;
                        // 認証コードは専用ダイアログに表示される
                        this.github_login(cx);
                        cx.notify();
                    }),
                )
                .child(icon("sync", light, 16.0))
                .when(!narrow, |el| el.child(t("github.login"))),
        }
    }

    fn render_title_menu_bar(
        &self,
        window: &Window,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let maximized = window.is_maximized();
        let drag = |_: &mut NoteApp,
                    event: &MouseDownEvent,
                    window: &mut Window,
                    cx: &mut Context<NoteApp>| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                window.zoom_window();
            } else if cfg!(windows) {
                titlebar::start_drag();
            } else {
                window.start_window_move();
            }
        };
        let window_button = |icon_name: &'static str,
                             icon_size: f32,
                             area: WindowControlArea,
                             close: bool,
                             tip: &'static str,
                             cx: &mut Context<NoteApp>| {
            div()
                .id(icon_name)
                .tooltip(tooltip::text_tooltip(tip, palette))
                .w(px(46.0))
                .h(px(36.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(self.hover_bg(
                    icon_name,
                    None,
                    if close { 0xc42b1c } else { palette.hover },
                ))
                .active(|style| style.opacity(0.8))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(icon_name, *hovered);
                    cx.notify();
                }))
                .window_control_area(area)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match area {
                            WindowControlArea::Min => window.minimize_window(),
                            WindowControlArea::Max => window.zoom_window(),
                            WindowControlArea::Close if this.request_quit(window) => {
                                window.remove_window();
                            }
                            _ => {}
                        }
                        cx.notify();
                    }),
                )
                .child(icon(icon_name, light, icon_size))
        };

        let menus = [
            (MenuKind::File, t("menu.file")),
            (MenuKind::Edit, t("menu.edit")),
            (MenuKind::View, t("menu.view")),
        ];
        let mut bar = div()
            .h(px(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .pl_2()
            .bg(rgb(palette.menu_bar))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, cx.listener(drag))
            .child(
                // アプリマーク（アクセント色の角丸スクエア＋鉛筆）。
                // 上段36pxの縦中央に置く（items_centerで中央揃え）。
                div()
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .rounded_lg()
                    .bg(gpui::rgba((palette.accent << 8) | 0x26))
                    .child(
                        // edit.svgのグリフはviewBox内でやや上・左に寄っているため、
                        // 光学中心に合わせて0.5pxだけ右下へ寄せる
                        div().ml(px(0.5)).mt(px(0.5)).flex().child(icon_colored(
                            "edit",
                            palette.accent,
                            17.0,
                        )),
                    ),
            );
        for (kind, label) in menus {
            let open = self.open_menu == Some(kind);
            bar = bar.child(
                div()
                    .id(label)
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .cursor_pointer()
                    .bg(self.hover_bg(
                        label,
                        if open { Some(palette.hover) } else { None },
                        palette.hover,
                    ))
                    .active(|s| s.opacity(0.8))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_menu = if this.open_menu == Some(kind) {
                                None
                            } else {
                                Some(kind)
                            };
                            this.show_recent = false;
                            cx.notify();
                        }),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(label, *hovered);
                        // メニューが開いている間はホバーで切り替える
                        if *hovered && this.open_menu.is_some() && this.open_menu != Some(kind) {
                            this.open_menu = Some(kind);
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        bar = bar.child(div().flex_1());
        // Markdownファイルでは右端に表示モード切替（編集／分割／プレビュー）
        if self.tab().is_markdown() {
            let mode_button = |id: &'static str,
                               icon_name: &'static str,
                               mode: MdMode,
                               tip: &'static str,
                               cx: &mut Context<NoteApp>| {
                let active = self.tab().md_mode == mode;
                div()
                    .id(id)
                    .tooltip(tooltip::text_tooltip(tip, palette))
                    .p_1()
                    .flex_shrink_0()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(self.hover_bg(
                        id,
                        if active { Some(palette.hover) } else { None },
                        palette.hover,
                    ))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(id, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_md_mode(mode);
                            cx.notify();
                        }),
                    )
                    .child(icon(icon_name, light, 18.0))
            };
            bar = bar
                .child(mode_button(
                    "md-mode-edit",
                    "edit",
                    MdMode::Edit,
                    t("md.edit_tip"),
                    cx,
                ))
                .child(mode_button(
                    "md-mode-split",
                    "split_screen",
                    MdMode::Split,
                    t("md.split_tip"),
                    cx,
                ))
                .child(mode_button(
                    "md-mode-preview",
                    "visibility",
                    MdMode::Preview,
                    t("md.preview_tip"),
                    cx,
                ));
        }
        // パネル切替（ピル型セグメント）＋設定。
        // VSCode風の左端アクティビティバーは使わず、メニューバー右側に置く。
        let change_count = self.change_count();
        let seg_widths = segment_widths(change_count);
        // 選択インジケーター（左パネル分）はスライド移動する。
        // 履歴は左パネルと同時表示できるため、背景フェードで示す。
        let (pill_x, pill_opacity, pill_width) = match &self.segment_anim {
            Some((x, opacity, width)) => {
                (x.value(), opacity.value().clamp(0.0, 1.0), width.value())
            }
            None => (
                self.left_segment()
                    .map(|index| segment_offset(&seg_widths, index))
                    .unwrap_or(0.0),
                if self.left_segment().is_some() {
                    1.0
                } else {
                    0.0
                },
                self.left_segment()
                    .map(|index| seg_widths[index])
                    .unwrap_or(seg_widths[0]),
            ),
        };
        let history_factor = match &self.history_segment_anim {
            Some(tween) => tween.value().clamp(0.0, 1.0),
            None => {
                if self.history.is_some() {
                    1.0
                } else {
                    0.0
                }
            }
        };
        let segment = |id: &'static str,
                       index: usize,
                       icon_name: &'static str,
                       label: &'static str,
                       active: bool,
                       badge: usize,
                       tip: &'static str,
                       action: fn(&mut NoteApp, &mut Context<NoteApp>),
                       cx: &mut Context<NoteApp>| {
            // 履歴（index=2）は背景フェード、それ以外はインジケーターが背景
            let bg = if index == 2 {
                let base = gpui::rgba(anim::rgba(palette.card, history_factor));
                let hover = self.hover_factor(id) * 0.6;
                if hover > history_factor {
                    gpui::rgba(anim::rgba(palette.hover, hover))
                } else {
                    base
                }
            } else {
                gpui::rgba(anim::rgba(palette.hover, self.hover_factor(id) * 0.55))
            };
            div()
                .id(id)
                .tooltip(tooltip::text_tooltip(tip, palette))
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .w(px(seg_widths[index]))
                .h(px(24.0))
                .px_2()
                .rounded_full()
                .flex_shrink_0()
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(if active { palette.text } else { palette.muted }))
                .bg(bg)
                .when(index == 2 && history_factor > 0.5, |el| el.shadow_sm())
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_menu = None;
                        action(this, cx);
                        cx.notify();
                    }),
                )
                .child(icon_colored(
                    icon_name,
                    if active {
                        palette.accent
                    } else {
                        palette.muted
                    },
                    14.0,
                ))
                .child(div().flex_shrink_0().child(label))
                .when(badge > 0, |el| {
                    el.child(
                        div()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px_1()
                            .rounded_full()
                            .bg(rgb(palette.button))
                            .text_xs()
                            .text_color(rgb(0xffffff))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(format!("{badge}")),
                    )
                })
        };
        // 更新があるときだけ、アカウント表示の左に更新ボタンを出す
        if let Some(button) = self.render_update_button(palette, cx) {
            bar = bar.child(button);
        }
        bar = bar.child(self.render_github_account(palette, light, cx));
        bar = bar
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded_full()
                    .bg(rgb(palette.hover))
                    .flex_shrink_0()
                    .child(
                        // スライドする選択インジケーター
                        div()
                            .absolute()
                            .left(px(pill_x))
                            .top(px(2.0))
                            .w(px(pill_width))
                            .h(px(24.0))
                            .rounded_full()
                            .bg(gpui::rgba(anim::rgba(palette.card, pill_opacity)))
                            .when(pill_opacity > 0.5, |el| el.shadow_sm()),
                    )
                    .child(segment(
                        "panel-explorer",
                        0,
                        "folder_open",
                        t("panel.folder"),
                        self.show_explorer && !self.left_panel_closing,
                        0,
                        t("panel.explorer_tip"),
                        |this, cx| this.toggle_explorer(cx),
                        cx,
                    ))
                    .child(segment(
                        "panel-scm",
                        1,
                        "branch",
                        t("common.source_control"),
                        self.show_scm && !self.left_panel_closing,
                        change_count,
                        t("panel.source_control_tip"),
                        |this, cx| this.toggle_scm(cx),
                        cx,
                    ))
                    .child(segment(
                        "panel-history",
                        2,
                        "history",
                        t("panel.history"),
                        self.history.is_some(),
                        0,
                        t("panel.history_tip"),
                        |this, cx| {
                            if this.history.is_some() {
                                this.close_history();
                            } else {
                                this.open_history(cx);
                            }
                        },
                        cx,
                    )),
            )
            .child(
                div()
                    .id("menu-terminal")
                    .tooltip(tooltip::text_tooltip(t("terminal.tip"), palette))
                    .p_1()
                    .flex_shrink_0()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(self.hover_bg(
                        "menu-terminal",
                        if self.terminal.open && !self.terminal.closing {
                            Some(palette.hover)
                        } else {
                            None
                        },
                        palette.hover,
                    ))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_hover("menu-terminal", *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_menu = None;
                            this.toggle_terminal(cx);
                            cx.notify();
                        }),
                    )
                    .child(icon_colored(
                        "terminal",
                        if self.terminal.open && !self.terminal.closing {
                            palette.accent
                        } else if light {
                            0x1b1b1b
                        } else {
                            0xffffff
                        },
                        16.0,
                    )),
            )
            .child(
                div()
                    .id("menu-settings")
                    .tooltip(tooltip::text_tooltip(t("common.settings"), palette))
                    .p_1()
                    .flex_shrink_0()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(self.hover_bg(
                        "menu-settings",
                        if self.show_settings {
                            Some(palette.hover)
                        } else {
                            None
                        },
                        palette.hover,
                    ))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_hover("menu-settings", *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_menu = None;
                            this.open_settings(this.settings_tab);
                            cx.notify();
                        }),
                    )
                    .child(icon("settings", light, 16.0)),
            );
        bar.child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .child(window_button(
                    "remove",
                    16.0,
                    WindowControlArea::Min,
                    false,
                    t("titlebar.minimize"),
                    cx,
                ))
                .child(window_button(
                    if maximized {
                        "filter_none"
                    } else {
                        "crop_square"
                    },
                    14.0,
                    WindowControlArea::Max,
                    false,
                    if maximized {
                        t("titlebar.restore")
                    } else {
                        t("titlebar.maximize")
                    },
                    cx,
                ))
                .child(window_button(
                    "close",
                    16.0,
                    WindowControlArea::Close,
                    true,
                    t("common.close"),
                    cx,
                )),
        )
    }

    /// タブバー（ペインごと）。アクティブタブは編集領域と同色でつながって見せる。
    /// ここはタイトルバーではないので、ドラッグでウィンドウは動かない。
    /// 分割していないときは従来どおり全幅の下段タブバーとして使う。
    fn render_tab_bar(
        &self,
        pane: usize,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let indices = self.pane_indices(pane);
        let widths = self.tab_widths(pane);
        let lefts = tab_lefts(&widths);
        // ドラッグ確定中は、元の場所に挿入位置を示すプレースホルダを残し、
        // タブ自体は最前面のオーバーレイとしてポインタに追従させる
        let dragging = self
            .tab_drag
            .as_ref()
            .filter(|drag| {
                drag.active
                    && drag.pane == pane
                    && self
                        .tabs
                        .get(drag.index)
                        .is_some_and(|tab| tab.id == drag.id)
            })
            .and_then(|drag| {
                let position = indices.iter().position(|&i| i == drag.index)?;
                Some((
                    drag.index,
                    position,
                    tab_drag_visual_left(
                        &widths,
                        position,
                        drag.current_x - drag.bar_left,
                        drag.grab_offset,
                    ),
                ))
            });
        let mut tabs = div()
            .flex()
            .flex_row()
            .items_end()
            .gap_1()
            .pl_2()
            .pt(px(4.0))
            .min_w_0()
            .overflow_hidden();
        for (position, &index) in indices.iter().enumerate() {
            if dragging.is_some_and(|(drag_index, _, _)| drag_index == index) {
                tabs = tabs.child(
                    div()
                        .w(px(widths[position]))
                        .h(px(32.0))
                        .flex_shrink_0()
                        .rounded_t_lg()
                        .bg(gpui::rgba(anim::rgba(palette.tab_inactive, 0.4))),
                );
                continue;
            }
            tabs = tabs.child(self.render_tab(
                index,
                widths[position],
                lefts[position],
                palette,
                light,
                cx,
            ));
        }
        let new_hover_id = format!("tab-new-{pane}");
        tabs = tabs.child(
            div()
                .id(gpui::SharedString::from(new_hover_id.clone()))
                .tooltip(tooltip::text_tooltip(t("titlebar.new_tab"), palette))
                .mb(px(4.0))
                .p_1()
                .flex_shrink_0()
                .rounded_md()
                .cursor_pointer()
                .bg(self.hover_bg(&new_hover_id, None, palette.hover))
                .active(|s| s.opacity(0.8))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(&new_hover_id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.tab_drag.as_ref().is_some_and(|drag| drag.active) {
                            return;
                        }
                        this.new_tab_in_pane(pane);
                        cx.notify();
                    }),
                )
                .child(icon("add", light, 16.0)),
        );

        let mut bar = div()
            .relative()
            .h(px(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .bg(rgb(palette.tab_bar))
            .child(tabs)
            .child(div().flex_1().min_w_0());
        if let Some((index, position, visual_left)) = dragging {
            bar = bar.child(div().absolute().left(px(visual_left)).top(px(4.0)).child(
                self.render_tab(index, widths[position], lefts[position], palette, light, cx),
            ));
        }
        bar
    }

    /// タブ1枚分の要素。ドラッグ中はオーバーレイ側で描かれる。
    fn render_tab(
        &self,
        index: usize,
        width: f32,
        left: f32,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = &self.tabs[index];
        let selected = index == self.active;
        let dragging = self
            .tab_drag
            .as_ref()
            .is_some_and(|drag| drag.active && drag.id == tab.id);
        let tab_tip = match &tab.diff_tab {
            Some(diff) => diff
                .root
                .join(&diff.rel_path)
                .to_string_lossy()
                .into_owned(),
            None => tab
                .path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| tab.display_title()),
        };
        // 切替時は背景色をフェードさせる（切替先は現れ、切替元は退く）
        let tab_bg = match &self.tab_anim {
            Some((_, to, tween)) if *to == index && selected => rgb(anim::blend_rgb(
                palette.tab_inactive,
                palette.editor,
                tween.progress(),
            )),
            Some((from, _, tween)) if *from == index && !selected => rgb(anim::blend_rgb(
                palette.editor,
                palette.tab_inactive,
                tween.progress(),
            )),
            _ if selected => rgb(palette.editor),
            _ => self.hover_bg(
                &format!("tab-hover-{}", tab.id),
                Some(palette.tab_inactive),
                palette.hover,
            ),
        };
        let hover_id = format!("tab-hover-{}", tab.id);
        let close_hover_id = format!("tab-close-hover-{}", tab.id);
        // 並び替えでずれたタブのスライド（ドラッグ中タブはポインタ追従が優先）
        let shift = if dragging {
            0.0
        } else {
            self.tab_shift_anims
                .get(&tab.id)
                .map(|tween| tween.value())
                .unwrap_or(0.0)
        };
        let element = div()
            .id(gpui::SharedString::from(format!("tab-{}", tab.id)))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(32.0))
            .w(px(width))
            .flex_shrink_0()
            .overflow_hidden()
            .px(px(if width < 64.0 { 6.0 } else { 12.0 }))
            .rounded_t_lg()
            .text_sm()
            .text_color(rgb(if selected {
                palette.text
            } else {
                palette.muted
            }))
            .bg(tab_bg)
            .cursor_pointer()
            .when(shift.abs() > 0.01, |el| el.left(px(shift)))
            .when(dragging, |el| el.cursor_move().shadow_lg())
            .when(!dragging, |el| {
                el.tooltip(tooltip::text_tooltip(tab_tip, palette))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(&hover_id, *hovered);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    // ドラッグ確定中に他のタブへマウスダウンが届いても
                    // そのタブを開かない（通過・ドロップ先の誤クリック防止）
                    if this.tab_drag.as_ref().is_some_and(|drag| drag.active) {
                        return;
                    }
                    // アクティブ化はここではしない。ドラッグに至らなければ
                    // マウスアップ時にクリックとして開き、ドラッグ確定時は
                    // 開かずに並び替えだけ行う
                    // ドラッグ並び替えの候補として記録する（しきい値を
                    // 超えるまではただのクリックとして扱う）
                    let x = f32::from(event.position.x);
                    let pane = this.tabs[index].pane;
                    let bar_left = this.pane_bar_left_px(pane);
                    this.tab_drag = Some(TabDrag {
                        id: this.tabs[index].id,
                        pane,
                        bar_left,
                        index,
                        start_x: x,
                        current_x: x,
                        grab_offset: x - bar_left - left,
                        active: false,
                    });
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_menu = None;
                    this.explorer.context = None;
                    this.tab_context = Some((event.position, this.tabs[index].id));
                    cx.notify();
                }),
            )
            .child(
                div().flex_1().min_w_0().truncate().child(
                    self.tab_labels
                        .get(&tab.id)
                        .cloned()
                        .unwrap_or_else(|| tab.display_title()),
                ),
            )
            .when(tab.dirty, |el| {
                el.child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(palette.muted)),
                )
            })
            .child(
                div()
                    .id(gpui::SharedString::from(format!("tab-close-{}", tab.id)))
                    .tooltip(tooltip::text_tooltip(t("titlebar.close_tab"), palette))
                    .p(px(2.0))
                    .flex_shrink_0()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(self.hover_bg(&close_hover_id, None, palette.hover))
                    .active(|s| s.opacity(0.8))
                    .on_hover(cx.listener({
                        let close_hover_id = close_hover_id.clone();
                        move |this, hovered: &bool, _, cx| {
                            this.set_hover(&close_hover_id, *hovered);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.tab_drag.as_ref().is_some_and(|drag| drag.active) {
                                return;
                            }
                            this.request_close_tab(index);
                            cx.notify();
                        }),
                    )
                    .child(icon("close", light, 12.0)),
            );
        anim::grow_in(
            element,
            gpui::SharedString::from(format!("tab-anim-{}", tab.id)),
            self.animations_enabled() && !dragging && tab.born.elapsed() < anim::DUR,
            width,
        )
    }

    /// ドロップダウンメニュー＋外側クリックで閉じるための受け皿（最前面）。
    /// 受け皿は上段（メニューバー）より下だけを覆い、ホバー切替を邪魔しない。
    fn render_menu_overlay(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = self.open_menu.unwrap();
        // (ラベル, ショートカット, チェック, 動作) / Noneは区切り線
        type Item = Option<(&'static str, &'static str, bool, MenuAction)>;
        let items: Vec<Item> = match kind {
            MenuKind::File => vec![
                Some((t("common.new_tab"), "Ctrl+N", false, MenuAction::NewTab)),
                Some((t("common.new_project"), "", false, MenuAction::NewProject)),
                Some((t("common.open"), "Ctrl+O", false, MenuAction::Open)),
                Some((t("common.save"), "Ctrl+S", false, MenuAction::Save)),
                Some((
                    t("common.save_as"),
                    "Ctrl+Shift+S",
                    false,
                    MenuAction::SaveAs,
                )),
                None,
                Some((t("common.recent_files"), "", false, MenuAction::Recent)),
                None,
                Some((t("common.quit"), "", false, MenuAction::Quit)),
            ],
            MenuKind::Edit => vec![
                Some((t("common.undo"), "Ctrl+Z", false, MenuAction::Undo)),
                Some((t("common.redo"), "Ctrl+Y", false, MenuAction::Redo)),
                None,
                Some((t("common.cut"), "Ctrl+X", false, MenuAction::Cut)),
                Some((t("common.copy"), "Ctrl+C", false, MenuAction::Copy)),
                Some((t("common.paste"), "Ctrl+V", false, MenuAction::Paste)),
                Some((t("common.delete"), "Del", false, MenuAction::Delete)),
                None,
                Some((
                    t("common.select_all"),
                    "Ctrl+A",
                    false,
                    MenuAction::SelectAll,
                )),
                None,
                Some((t("common.find"), "Ctrl+F", false, MenuAction::Find)),
                Some((t("common.replace"), "Ctrl+H", false, MenuAction::Replace)),
                None,
                Some((
                    t("edit.duplicate_lines"),
                    "Ctrl+Shift+D",
                    false,
                    MenuAction::DuplicateLines,
                )),
                Some((
                    t("edit.move_line_up"),
                    "Alt+↑",
                    false,
                    MenuAction::MoveLineUp,
                )),
                Some((
                    t("edit.move_line_down"),
                    "Alt+↓",
                    false,
                    MenuAction::MoveLineDown,
                )),
                Some((
                    t("edit.toggle_comment"),
                    "Ctrl+/",
                    false,
                    MenuAction::ToggleComment,
                )),
                Some((
                    t("edit.delete_lines"),
                    "Ctrl+Shift+K",
                    false,
                    MenuAction::DeleteLines,
                )),
                Some((
                    t("edit.insert_line_below"),
                    "Ctrl+Enter",
                    false,
                    MenuAction::InsertLineBelow,
                )),
                Some((
                    t("edit.insert_line_above"),
                    "Ctrl+Shift+Enter",
                    false,
                    MenuAction::InsertLineAbove,
                )),
            ],
            MenuKind::View => vec![
                Some((
                    t("common.line_numbers"),
                    "",
                    self.config.show_line_numbers,
                    MenuAction::ToggleLineNumbers,
                )),
                Some((
                    t("common.word_wrap"),
                    "",
                    self.config.word_wrap,
                    MenuAction::ToggleWordWrap,
                )),
                Some((
                    t("common.animations"),
                    "",
                    self.config.animations,
                    MenuAction::ToggleAnimations,
                )),
                Some((
                    t("common.syntax_highlight"),
                    "",
                    self.config.syntax_highlight,
                    MenuAction::ToggleHighlight,
                )),
                Some((
                    t("common.minimap"),
                    "",
                    self.config.show_minimap,
                    MenuAction::ToggleMinimap,
                )),
                Some((
                    t("common.indent_guides"),
                    "",
                    self.config.show_indent_guides,
                    MenuAction::ToggleIndentGuides,
                )),
                Some((
                    t("common.terminal"),
                    "Ctrl+`",
                    self.terminal.open && !self.terminal.closing,
                    MenuAction::ToggleTerminal,
                )),
                None,
                Some((
                    t("cmd.split_editor_right"),
                    "Ctrl+\\",
                    self.is_split(),
                    MenuAction::SplitEditor,
                )),
                Some((
                    t("cmd.focus_left_pane"),
                    "Ctrl+1",
                    self.is_split() && self.focused_pane == 0,
                    MenuAction::FocusLeftPane,
                )),
                Some((
                    t("cmd.focus_right_pane"),
                    "Ctrl+2",
                    self.is_split() && self.focused_pane == 1,
                    MenuAction::FocusRightPane,
                )),
                Some((
                    t("cmd.move_tab_to_other_pane"),
                    "",
                    false,
                    MenuAction::MoveTabToOtherPane,
                )),
                Some((t("cmd.close_split"), "", false, MenuAction::CloseSplit)),
                None,
                Some((
                    t("common.command_palette"),
                    "Ctrl+Shift+P",
                    false,
                    MenuAction::CommandPalette,
                )),
                Some((
                    t("common.file_search"),
                    "Ctrl+P",
                    false,
                    MenuAction::FilePalette,
                )),
                None,
                Some((t("view.zoom_in"), "Ctrl++", false, MenuAction::ZoomIn)),
                Some((t("view.zoom_out"), "Ctrl+-", false, MenuAction::ZoomOut)),
                Some((
                    t("view.zoom_reset_menu"),
                    "Ctrl+0",
                    false,
                    MenuAction::ZoomReset,
                )),
                None,
                Some((
                    t("common.dark_theme"),
                    "",
                    self.config.dark,
                    MenuAction::ToggleDark,
                )),
                Some((
                    t("common.explorer"),
                    "Ctrl+Shift+E",
                    self.show_explorer,
                    MenuAction::ToggleExplorer,
                )),
                Some((
                    t("view.source_control_panel"),
                    "Ctrl+Shift+G",
                    self.show_scm,
                    MenuAction::ToggleSourceControl,
                )),
                None,
                Some((
                    t("view.markdown_edit"),
                    "",
                    self.tab().md_mode == MdMode::Edit,
                    MenuAction::MdEdit,
                )),
                Some((
                    t("view.markdown_preview"),
                    "Ctrl+Shift+V",
                    self.tab().md_mode == MdMode::Preview,
                    MenuAction::MdPreview,
                )),
                Some((
                    t("view.markdown_split"),
                    "",
                    self.tab().md_mode == MdMode::Split,
                    MenuAction::MdSplit,
                )),
                Some((t("common.file_history"), "", false, MenuAction::FileHistory)),
                None,
                Some((t("common.settings"), "", false, MenuAction::Settings)),
            ],
            MenuKind::Github => vec![
                Some((t("cmd.github_gist"), "", false, MenuAction::GithubGist)),
                Some((t("cmd.github_issues"), "", false, MenuAction::GithubIssues)),
                None,
                Some((t("common.settings"), "", false, MenuAction::GithubSettings)),
                Some((t("github.logout"), "", false, MenuAction::GithubLogout)),
            ],
        };
        // メニューバーは全幅なので、項目位置はラベル幅からの概算
        // （言語でラベル幅が変わるため、全角14px・半角7pxで見積もる）
        let label_width = |label: &str| {
            label
                .chars()
                .map(|c| if c.is_ascii() { 7.0 } else { 14.0 })
                .sum::<f32>()
                + 28.0 // px_3 の左右パディング + gap
        };
        let menu_x = match kind {
            MenuKind::File => 40.0,
            MenuKind::Edit => 40.0 + label_width(t("menu.file")),
            MenuKind::View => 40.0 + label_width(t("menu.file")) + label_width(t("menu.edit")),
            MenuKind::Github => {
                // アカウントボタンの右端にメニュー右端を合わせる。
                // ボタンより右にあるのは セグメント＋ターミナル＋設定＋
                // ウィンドウボタンだけで、Markdown切替はボタンの左側なので
                // 数えない。バーの gap_1（4px）は右側の要素間で4つ。
                // セグメントは左右パディング2px＋要素間gap2px×2で +8、
                // ターミナル／設定は p_1＋アイコン16px で各24px、
                // ウィンドウボタンは 46px×3=138px（右パディングなし）。
                let seg_total: f32 = segment_widths(self.change_count()).iter().sum::<f32>() + 8.0;
                let right_fixed = seg_total + 24.0 + 24.0 + 138.0 + 4.0 * 4.0;
                (self.viewport_width - right_fixed - 280.0)
                    .clamp(8.0, (self.viewport_width - 288.0).max(8.0))
            }
        };
        // 長いメニュー（表示メニュー等）はウィンドウ内に収まる高さで
        // 打ち切り、ホイール＋薄いスクロールバーでスクロールさせる。
        // 項目1行は固定28px、区切り線は my_1×2＋1px（高さ見積もりを実寸に合わせる）。
        let content_height: f32 = items
            .iter()
            .map(|item| if item.is_some() { 28.0 } else { 9.0 })
            .sum::<f32>()
            + 8.0; // 外側 p_1 の上下
        let max_height = scrollbar::menu_max_height(self.viewport_height, 34.0);
        let menu_height = content_height.min(max_height);
        let scrollable = content_height > max_height + 0.5;
        // スクロール専用div > 内側flex列（子はshrink禁止）。
        // スクロールバーの下にショートカット表示が隠れないよう、
        // スクロールするときだけ右に余白を足す。
        let mut list = div()
            .flex()
            .flex_col()
            .when(scrollable, |el| el.pr(px(10.0)));
        for (index, item) in items.into_iter().enumerate() {
            match item {
                None => {
                    list = list.child(
                        div()
                            .flex_shrink_0()
                            .my_1()
                            .mx_2()
                            .h(px(1.0))
                            .bg(rgb(palette.border)),
                    );
                }
                Some((label, shortcut, checked, action)) => {
                    list = list.child(
                        div()
                            .id(gpui::SharedString::from(format!("menu-{index}")))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_shrink_0()
                            .h(px(28.0))
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .text_color(rgb(palette.text))
                            .cursor_pointer()
                            .bg(self.hover_bg(label, None, palette.hover))
                            .active(|s| s.opacity(0.85))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.set_hover(label, *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.handle_menu_action(action, window, cx);
                                }),
                            )
                            .child(
                                div()
                                    .w(px(16.0))
                                    .flex_shrink_0()
                                    .when(checked, |el| el.child(icon("check", light, 14.0))),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(palette.muted))
                                    .child(shortcut),
                            ),
                    );
                }
            }
        }
        let menu = div()
            .absolute()
            .top(px(34.0))
            .left(px(menu_x))
            .w(px(280.0))
            .h(px(menu_height))
            .p_1()
            .rounded_lg()
            .bg(rgb(palette.menu))
            .border_1()
            .border_color(rgb(palette.border))
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("menu-scroll")
                            .absolute()
                            .inset_0()
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .track_scroll(&self.menu_scroll)
                            .child(list),
                    )
                    .child(scrollbar::render_bar(
                        self,
                        scrollbar::ScrollTarget::Menu,
                        scrollbar::handle_geom(&self.menu_scroll),
                        palette,
                        cx,
                    )),
            );
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .top(px(36.0))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.open_menu = None;
                            cx.notify();
                        }),
                    ),
            )
            .child(anim::fade_slide(
                menu,
                gpui::SharedString::from(format!(
                    "menu-anim-{}",
                    match kind {
                        MenuKind::File => "file",
                        MenuKind::Edit => "edit",
                        MenuKind::View => "view",
                        MenuKind::Github => "github",
                    }
                )),
                self.animations_enabled(),
                -6.0,
                0.0,
            ))
    }

    fn render_find_bar(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let field =
            |label: &'static str, value: &str, target: FocusTarget, cx: &mut Context<NoteApp>| {
                let active = self.target == target;
                div()
                    .id(label)
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(30.0))
                    .w(px(220.0))
                    .rounded_md()
                    .bg(rgb(palette.input))
                    .border_1()
                    .border_color(rgb(if active {
                        palette.accent
                    } else {
                        palette.border
                    }))
                    .text_sm()
                    .line_height(px(20.0))
                    .text_color(rgb(palette.text))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .line_height(px(20.0))
                            .text_color(rgb(palette.muted))
                            .child(label),
                    )
                    .child(line_input::render_line_input(
                        self, target, value, None, palette, cx,
                    ))
            };
        let small_button = |label: &'static str,
                            tip: &'static str,
                            action: fn(&mut NoteApp),
                            cx: &mut Context<NoteApp>| {
            div()
                .id(label)
                .tooltip(tooltip::text_tooltip(tip, palette))
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .text_color(rgb(palette.text))
                .cursor_pointer()
                .bg(self.hover_bg(label, None, palette.hover))
                .active(|s| s.opacity(0.8))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(label, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        action(this);
                        cx.notify();
                    }),
                )
                .child(label)
        };
        anim::fade_slide(
            div()
                .mx_2()
                .mb_1()
                .p_2()
                .rounded_md()
                .bg(rgb(palette.card))
                .border_1()
                .border_color(rgb(palette.border))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon("search", light, 16.0))
                        .child(field(
                            t("common.find"),
                            &self.search_query,
                            FocusTarget::Search,
                            cx,
                        ))
                        .child(small_button(
                            t("find.next"),
                            t("find.next_tip"),
                            |this| this.find_next(true),
                            cx,
                        ))
                        .child(small_button(
                            t("find.previous"),
                            t("find.previous_tip"),
                            |this| this.find_next(false),
                            cx,
                        ))
                        .child(
                            div()
                                .id("case-toggle")
                                .tooltip(tooltip::text_tooltip(t("find.case_sensitive"), palette))
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_sm()
                                .cursor_pointer()
                                .bg(rgb(if self.case_sensitive {
                                    palette.button
                                } else {
                                    palette.hover
                                }))
                                .text_color(rgb(if self.case_sensitive {
                                    0xffffff
                                } else {
                                    palette.text
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.case_sensitive = !this.case_sensitive;
                                        cx.notify();
                                    }),
                                )
                                .child("Aa"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("find-close")
                                .tooltip(tooltip::text_tooltip(t("find.close_tip"), palette))
                                .p_1()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(self.hover_bg("find-close", None, palette.hover))
                                .active(|s| s.opacity(0.8))
                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    this.set_hover("find-close", *hovered);
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.find_open = false;
                                        this.replace_open = false;
                                        this.target = FocusTarget::Editor;
                                        cx.notify();
                                    }),
                                )
                                .child(icon("close", light, 14.0)),
                        ),
                )
                .when(self.replace_open, |el| {
                    el.child(anim::fade_in(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon("find_replace", light, 16.0))
                            .child(field(
                                t("common.replace"),
                                &self.replace_query,
                                FocusTarget::Replace,
                                cx,
                            ))
                            .child(small_button(
                                t("common.replace"),
                                t("find.replace_next_tip"),
                                |this| this.replace_one(),
                                cx,
                            ))
                            .child(small_button(
                                t("find.replace_all"),
                                t("find.replace_all_tip"),
                                |this| this.replace_all(),
                                cx,
                            )),
                        "replace-row-anim",
                        self.animations_enabled(),
                    ))
                }),
            "find-bar-anim",
            self.animations_enabled(),
            6.0,
            0.0,
        )
    }

    /// 現在タブの最大行長（文字数）。横スクロールバーのつまみ計算用。
    /// rope の集計から O(1) で取る（全行走査はしない）。
    fn editor_max_cols(&self) -> usize {
        match &self.tab().diff_tab {
            // 取得時に数えた値を再利用する（描画のたびに全行を走査しない）
            Some(diff) => diff.max_cols,
            None => self.tab().buffer.max_line_chars(),
        }
    }

    /// エディタの縦／横スクロールバーのジオメトリ。
    /// エディタ領域のbounds（前フレームでcanvasが記録）は初回だけ未確定で、
    /// その間はバーなし（次の再描画で現れる）。
    /// つまみの大きさは可視行数／可視列数 ÷ 全体、位置は
    /// scroll_line / scroll_col ÷ 最大スクロール量（全体−可視）で決める。
    fn editor_scrollbar_geoms(
        &self,
        gutter_width: f32,
        minimap_shown: bool,
    ) -> (Option<scrollbar::BarGeom>, Option<scrollbar::BarGeom>) {
        let bounds = self.editor_bounds[self.tab().pane].get();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        if width <= 0.0 || height <= 0.0 {
            return (None, None);
        }
        let tab = self.tab();
        let wrap = self.wrap_enabled();
        // 折り返し時は視覚行総数で縦バーを計算し、横バーは出さない
        let (total_lines, scroll_pos) = if wrap {
            let layout = self.wrap_layout();
            (
                layout.last().copied().unwrap_or(1) as f32,
                self.scroll_visual_index() as f32,
            )
        } else {
            let total = match &tab.diff_tab {
                Some(diff) => diff.lines.len() as f32,
                None => tab.buffer.line_count() as f32,
            };
            (total, tab.scroll_line as f32)
        };
        // pt_1（4px）分を引いた可視行数
        let visible_rows = ((height - 4.0) / self.line_height()).floor().max(1.0);
        // scroll_col は表示幅単位。全角中心の行でもバーが出るよう2倍で概算
        let max_cols = self.editor_max_cols() as f32 * 2.0;
        let visible_cols = ((width - gutter_width - 12.0) / self.editor_char_widths().0)
            .floor()
            .max(1.0);
        // 縦横バーが交差する角で重ならないよう、相手がいる側は余白を広げる
        let need_v = total_lines > visible_rows;
        let need_h = !wrap && max_cols > visible_cols;
        let v_end = if need_h { 14.0 } else { 2.0 };
        // ミニマップ表示時は横バーがミニマップ手前で終わるので角の余白は不要
        let h_end = if need_v && !minimap_shown { 14.0 } else { 2.0 };
        let vertical = scrollbar::BarGeom::from_content(
            f32::from(bounds.origin.y) + 2.0,
            height - 2.0 - v_end,
            2.0,
            v_end,
            total_lines,
            visible_rows,
            scroll_pos,
            total_lines - visible_rows,
        );
        let horizontal = if wrap {
            None
        } else {
            scrollbar::BarGeom::from_content(
                f32::from(bounds.origin.x) + gutter_width,
                width - gutter_width - h_end,
                gutter_width,
                h_end,
                max_cols,
                visible_cols,
                tab.scroll_col as f32,
                max_cols - visible_cols,
            )
        };
        (vertical, horizontal)
    }

    /// 表示窓（行番号, 開始列, 窓テキスト）ごとの文字単位ハイライト色。
    /// 長大行では窓テキストだけをトークン化するので、16万文字の1行でも
    /// 生成されるトークンは表示分（数百文字）だけになる。
    /// 行をまたぐ状態（複数行コメント等）はチェックポイント＋表示
    /// ウィンドウでキャッシュし、全行分の状態は保持しない。
    /// 表示窓ごとのトークンラン（絶対文字範囲, 種別）を返す。
    /// 行単位でキャッシュするので、編集されていない行は再描画のたびに
    /// トークン化し直さない（以前は表示行すべてを毎フレーム
    /// トークン化し、文字ごとの色配列も作っていた）。
    fn highlight_runs(
        &self,
        windows: &[(usize, usize, String, bool, f32, usize)],
    ) -> Vec<Rc<Vec<(usize, usize, sagamicode_syntax::TokenKind)>>> {
        let tab = self.tab();
        let empty: Rc<Vec<(usize, usize, sagamicode_syntax::TokenKind)>> = Rc::new(Vec::new());
        if windows.is_empty() || !self.config.syntax_highlight || tab.loading {
            return vec![empty; windows.len()];
        }
        let Some(language) = tab
            .path
            .as_ref()
            .and_then(sagamicode_syntax::language_for_path)
        else {
            return vec![empty; windows.len()];
        };
        if language == sagamicode_syntax::Language::PlainText {
            return vec![empty; windows.len()];
        }
        let start_line = windows.first().unwrap().0;
        let end_line = windows.last().unwrap().0 + 1;
        let key = (tab.buffer.id(), language);
        let version = tab.buffer.version();
        let mut cache = self.highlight_cache.borrow_mut();
        let entry = cache[tab.pane].get_or_insert_with(|| HighlightCache::new(key, version));
        if entry.key != key {
            *entry = HighlightCache::new(key, version);
        }
        if entry.version != version {
            let from_line = tab.buffer.edited_line_floor(entry.version).unwrap_or(0);
            entry.invalidate_from(from_line);
            entry.version = version;
        }
        let states = entry.states_for(&tab.buffer, language, start_line, end_line);
        if entry.line_runs.len() > 1024 {
            entry.line_runs.clear();
        }
        use std::hash::{Hash, Hasher};
        windows
            .iter()
            .map(|(line_index, start_col, window_text, _, _, _)| {
                let state = states
                    .get(line_index - start_line)
                    .cloned()
                    .unwrap_or_else(sagamicode_syntax::State::normal);
                let full_text = tab.buffer.line(*line_index);
                // 通常行は行全体をトークン化（窓の開始位置が文字列・
                // コメントの途中でも正しい色になる）。長大行は窓だけ。
                let (source, base_col) = if full_text.len() <= LONG_LINE_CHARS * 4 {
                    (full_text, 0usize)
                } else {
                    (window_text.as_str(), *start_col)
                };
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                source.hash(&mut hasher);
                let text_hash = hasher.finish();
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                state.hash(&mut hasher);
                let cache_key = (*line_index, text_hash, hasher.finish(), base_col);
                if let Some(runs) = entry.line_runs.get(&cache_key) {
                    return runs.clone();
                }
                let (tokens, _) = sagamicode_syntax::highlight_line(language, source, &state);
                let mut runs = Vec::with_capacity(tokens.len());
                let mut char_pos = base_col;
                for token in tokens {
                    let token_chars = source[token.range.clone()].chars().count();
                    runs.push((char_pos, char_pos + token_chars, token.kind));
                    char_pos += token_chars;
                }
                let runs = Rc::new(runs);
                entry.line_runs.insert(cache_key, runs.clone());
                runs
            })
            .collect()
    }

    fn render_editor(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        let font_size = self.config.font_size;
        let line_height = self.line_height();
        let visible = self.visible_lines() + 2;
        let start_line = tab
            .scroll_line
            .min(tab.buffer.line_count().saturating_sub(1));
        let end_line = (start_line + visible).min(tab.buffer.line_count());
        let cursor = tab.buffer.cursor();
        let selection = tab.buffer.selection_range();
        // IME変換中範囲（Pos）。変換はフォーカスペインでのみ起こる
        let marked_pos = if self.target == FocusTarget::Editor && tab.pane == self.focused_pane {
            self.marked_utf16.as_ref().map(|range| {
                (
                    utf16_offset_to_pos(&tab.buffer, range.start),
                    utf16_offset_to_pos(&tab.buffer, range.end),
                )
            })
        } else {
            None
        };
        let gutter_width = if self.config.show_line_numbers {
            64.0
        } else {
            16.0
        };

        // 表示窓: 横方向も表示範囲だけ切り出す。長大行（改行なしJSON等）
        // を行全体描画するとセグメント要素が数万個作られ、メモリが
        // 数百MBに膨れるため、描画・ハイライトとも窓内に限定する。
        let bounds_width = f32::from(self.editor_bounds[self.tab().pane].get().size.width);
        let width_budget = if bounds_width > 0.0 {
            ((bounds_width - gutter_width - 12.0) / self.editor_char_widths().0 + 8.0)
                .clamp(40.0, 800.0)
        } else {
            200.0
        };
        let wrap = self.wrap_enabled();
        let windows: Vec<(usize, usize, String, bool, f32, usize)> = if wrap {
            // 折り返し: 視覚行を列挙する（長大行でも表示分だけ）
            self.visual_rows(visible)
        } else {
            (start_line..end_line)
                .map(|line_index| {
                    let (start_col, _, text, reached_end, skipped_width) =
                        line_window(tab.buffer.line(line_index), tab.scroll_col, width_budget);
                    (line_index, start_col, text, reached_end, skipped_width, 0)
                })
                .collect()
        };
        let line_runs = self.highlight_runs(&windows);

        // インデントガイド（VSCode風の縦線）。表示行の前後少しだけ
        // 走査して、インデント単位の推定と空行のインデント補完を行う。
        // 長大行でも行頭空白の走査は上限付きなので重くならない。
        struct GuideInfo {
            unit: f32,
            /// 表示中の論理行ごとの実効インデント（空行は前後から推定）
            effective: std::collections::HashMap<usize, f32>,
            /// アクティブガイド（x位置, 開始行, 終了行）。カーソル行が
            /// 属するブロックの範囲だけ少し濃く描く
            active: Option<(f32, usize, usize)>,
        }
        let guides: Option<GuideInfo> = if self.config.show_indent_guides && !windows.is_empty() {
            let line_count = tab.buffer.line_count();
            let first_line = windows.iter().map(|w| w.0).min().unwrap_or(0);
            let last_line = windows.iter().map(|w| w.0).max().unwrap_or(0);
            // 空行補完・単位推定用の走査範囲（表示範囲の前後100行まで）
            let scan_start = first_line.saturating_sub(100);
            let scan_end = (last_line + 101).min(line_count);
            // 走査結果は（バッファ・版・範囲）でキャッシュする。
            // カーソル点滅やホバー等の再描画で走査し直さないため。
            let scan_key = (tab.buffer.id(), tab.buffer.version(), scan_start, scan_end);
            let indents: Rc<Vec<Option<f32>>> = {
                let mut cache = self.indent_scan_cache.borrow_mut();
                let entry = &mut cache[tab.pane];
                match entry {
                    Some((key, indents)) if *key == scan_key => indents.clone(),
                    _ => {
                        let mut indents = vec![None; scan_end - scan_start];
                        tab.buffer
                            .for_each_line(scan_start, scan_end, &mut |line, text| {
                                indents[line - scan_start] = leading_indent_units(text);
                                true
                            });
                        let indents = Rc::new(indents);
                        *entry = Some((scan_key, indents.clone()));
                        indents
                    }
                }
            };
            let unit = detect_indent_unit(&indents);
            // 空行の実効インデント: 前後の非空行のうち深い方に合わせ、
            // ガイドが途切れないようにする（VSCode風）
            let effective_of = |line: usize, indents: &[Option<f32>], base: usize| -> f32 {
                let index = line - base;
                if let Some(indent) = indents[index] {
                    return indent;
                }
                let prev = indents[..index].iter().rev().flatten().next().copied();
                let next = indents[index + 1..].iter().flatten().next().copied();
                match (prev, next) {
                    (Some(prev), Some(next)) => prev.max(next),
                    (Some(prev), None) => prev,
                    (None, Some(next)) => next,
                    (None, None) => 0.0,
                }
            };
            let mut effective = std::collections::HashMap::new();
            for line in first_line..=last_line {
                effective.insert(line, effective_of(line, &indents, scan_start));
            }
            // カーソル行の実効インデント（表示範囲外でも判定できるよう
            // カーソル周辺だけ別に走査する）
            let cursor_indent = if cursor.line >= scan_start && cursor.line < scan_end {
                effective_of(cursor.line, &indents, scan_start)
            } else {
                let start = cursor.line.saturating_sub(100);
                let end = (cursor.line + 101).min(line_count);
                let mut around = vec![None; end - start];
                tab.buffer.for_each_line(start, end, &mut |line, text| {
                    around[line - start] = leading_indent_units(text);
                    true
                });
                effective_of(cursor.line, &around, start)
            };
            let cursor_raw = leading_indent_units(tab.buffer.line(cursor.line));
            // 閉じ括弧で始まる行では、インデントの深さによらず
            // その行のインデント位置のガイド（閉じるブロックのガイド）を
            // アクティブにする。インデント0なら x=0、 `    }` なら x=4。
            // 通常行の判定（最も内側のガイド）だと `    }` では x=0 になり、
            // ブロックの下まで濃いガイドが伸びてしまう。
            let closing_indent = cursor_raw.filter(|_| {
                tab.buffer
                    .line(cursor.line)
                    .trim_start()
                    .starts_with(['}', ']', ')'])
            });
            let active_x = match closing_indent {
                Some(indent) => Some(indent),
                None => active_indent_guide(cursor_indent, unit),
            };
            // ブロック範囲の走査は最大4000行に及ぶので、カーソル行と
            // 版番号が同じ間はキャッシュする（点滅・ホバー再描画対策）。
            let active_key = (
                tab.buffer.id(),
                tab.buffer.version(),
                cursor.line,
                unit.to_bits(),
            );
            let cached_active = {
                let cache = self.indent_active_cache.borrow();
                match &cache[tab.pane] {
                    Some((key, active)) if *key == active_key => Some(*active),
                    _ => None,
                }
            };
            let active = match cached_active {
                Some(active) => active,
                None => {
                    let active = active_x.map(|x| {
                        // ブロック範囲: 空行か、インデントがガイドより深い行が
                        // 続く範囲（走査は前後2000行まで）
                        let continues = |line: usize| -> bool {
                            match leading_indent_units(tab.buffer.line(line)) {
                                None => true,
                                Some(indent) => indent > x + 0.01,
                            }
                        };
                        let mut start = cursor.line;
                        while start > 0 && cursor.line - start < 2000 && continues(start - 1) {
                            start -= 1;
                        }
                        let mut end = cursor.line;
                        // 閉じ括弧行がブロックの終端なので、下へは伸ばさない
                        if closing_indent.is_none() {
                            while end + 1 < line_count
                                && end - cursor.line < 2000
                                && continues(end + 1)
                            {
                                end += 1;
                            }
                        }
                        (x, start, end)
                    });
                    self.indent_active_cache.borrow_mut()[tab.pane] = Some((active_key, active));
                    active
                }
            };
            Some(GuideInfo {
                unit,
                effective,
                active,
            })
        } else {
            None
        };

        let mut lines = div().flex().flex_col().w_full();
        // インデントガイドは行ごとのdivにせず、後で1枚のcanvasに描く
        // （表示行×ガイド数の要素が毎フレーム作られていたため）。
        // (テキスト領域基準x px, 表示行番号, アクティブか)
        let mut guide_segments: Vec<(f32, usize, bool)> = Vec::new();
        for (
            window_index,
            (line_index, col_offset, window_text, reached_end, skipped_width, segment_index),
        ) in windows.into_iter().enumerate()
        {
            let runs = &line_runs[window_index];
            let char_count = window_text.chars().count();
            let line_end_col = col_offset + char_count;
            // セグメント分割: トークンランと選択・変換中範囲の境界で切る。
            // 文字単位で走査せず、境界区間ごとに文字列を切り出す
            // (text, selected, marked, color)
            let clip_range = |range: Option<(Pos, Pos)>| -> Option<(usize, usize)> {
                let (start, end) = range?;
                if end.line < line_index || start.line > line_index {
                    return None;
                }
                let from = if start.line == line_index {
                    start.col
                } else {
                    col_offset
                };
                let to = if end.line == line_index {
                    end.col
                } else {
                    line_end_col
                };
                let from = from.clamp(col_offset, line_end_col);
                let to = to.clamp(col_offset, line_end_col);
                (from < to).then_some((from, to))
            };
            let selected_range = clip_range(selection);
            let marked_range = clip_range(marked_pos);
            let mut boundaries: Vec<usize> = vec![col_offset, line_end_col];
            for (from, to, _) in runs.iter() {
                if *to > col_offset && *from < line_end_col {
                    boundaries.push((*from).clamp(col_offset, line_end_col));
                    boundaries.push((*to).clamp(col_offset, line_end_col));
                }
            }
            for range in [selected_range, marked_range].into_iter().flatten() {
                boundaries.push(range.0);
                boundaries.push(range.1);
            }
            boundaries.sort_unstable();
            boundaries.dedup();
            // 文字列→バイト位置（境界列だけ引く）
            let byte_offsets: Vec<usize> = window_text
                .char_indices()
                .map(|(byte, _)| byte)
                .chain(std::iter::once(window_text.len()))
                .collect();
            let dark = self.config.dark;
            // (開始列, 終了列, 選択, 変換中, 色)。文字列は切り出さず
            // 描画時に窓テキストから借用する（確保を減らすため）
            let mut segments: Vec<(usize, usize, bool, bool, u32)> = Vec::new();
            let mut run_index = 0usize;
            for pair in boundaries.windows(2) {
                let (from, to) = (pair[0], pair[1]);
                if from >= to {
                    continue;
                }
                while run_index < runs.len() && runs[run_index].1 <= from {
                    run_index += 1;
                }
                let color = match runs.get(run_index) {
                    Some((run_from, run_to, kind)) if *run_from <= from && from < *run_to => {
                        token_color(*kind, dark, palette)
                    }
                    _ => palette.text,
                };
                let selected =
                    selected_range.is_some_and(|(start, end)| from >= start && from < end);
                let marked = marked_range.is_some_and(|(start, end)| from >= start && from < end);
                match segments.last_mut() {
                    Some((_, last_to, last_selected, last_marked, last_color))
                        if *last_to == from
                            && *last_selected == selected
                            && *last_marked == marked
                            && *last_color == color =>
                    {
                        *last_to = to;
                    }
                    _ => segments.push((from, to, selected, marked, color)),
                }
            }
            // 行末まで選択が続く場合は改行分も色付け
            let newline_selected = reached_end
                && selection.is_some_and(|(start, end)| {
                    Pos {
                        line: line_index,
                        col: line_end_col,
                    } >= start
                        && Pos {
                            line: line_index,
                            col: line_end_col,
                        } < end
                });

            let diff_color = tab.diff.get(&line_index).map(|kind| match kind {
                DiffKind::Added => 0x2ea043,
                DiffKind::Modified => 0xd29922,
                DiffKind::Deleted => 0xf85149,
            });
            let is_cursor_line = if wrap {
                // 折り返し時はカーソルが属する視覚行だけハイライト
                // （境界列は次セグメント、行末列は最終セグメント）
                cursor.line == line_index
                    && cursor.col >= col_offset
                    && (cursor.col < line_end_col || (reached_end && cursor.col == line_end_col))
            } else {
                cursor.line == line_index && cursor.col >= col_offset
            };
            let cursor_col_in_view = cursor.col.saturating_sub(col_offset);

            // 横スクロール補正: 飛ばした文字の実幅と scroll_col 分の
            // 名目幅の差だけ左へ寄せ、全行が同じpx量だけ動くようにする
            // （行ごとに全角/半角の構成が違うと相対位置がずれて見えるため）
            let (half_px, _) = self.editor_char_widths();
            let shift_px = if wrap {
                0.0
            } else {
                skipped_width * half_px - tab.scroll_col as f32 * half_px
            };
            let mut text_row = div()
                .relative()
                .flex()
                .flex_row()
                .items_start()
                .flex_1()
                .min_w_0()
                .ml(px(shift_px))
                .font(editor_font())
                .text_size(px(font_size))
                .line_height(px(line_height))
                .text_color(rgb(palette.text));
            // インデントガイドの位置を集める（描画はcanvasで一括）。
            // 画面上のxは (x_units - scroll_col) 単位で、文字と一緒に動く。
            // 折り返し時は scroll_col=0 で従来どおり。
            // 折り返しの2行目以降も同じ位置に描いて縦線を継続させる。
            if let Some(guides) = &guides {
                let indent = guides.effective.get(&line_index).copied().unwrap_or(0.0);
                for x_units in indent_guide_positions(indent, guides.unit) {
                    let scroll_units = if wrap { 0.0 } else { tab.scroll_col as f32 };
                    let screen_x_px = (x_units - scroll_units) * half_px;
                    if screen_x_px < -1.0 {
                        continue;
                    }
                    if bounds_width > 0.0 && screen_x_px > bounds_width {
                        continue;
                    }
                    let is_active = guides.active.is_some_and(|(active_x, start, end)| {
                        (active_x - x_units).abs() < 0.01
                            && line_index >= start
                            && line_index <= end
                    });
                    guide_segments.push((screen_x_px, window_index, is_active));
                }
            }
            if !segments.is_empty() {
                text_row = text_row.child(styled_line_div(
                    segments
                        .iter()
                        .map(|(from, to, selected, marked, color)| {
                            (
                                &window_text[byte_offsets[from - col_offset]
                                    ..byte_offsets[to - col_offset]],
                                *selected,
                                *marked,
                                *color,
                            )
                        })
                        .collect(),
                    palette,
                ));
            }
            if newline_selected {
                text_row = text_row.child(
                    div()
                        .w(px(8.0))
                        .h(px(line_height))
                        .flex_shrink_0()
                        .bg(rgb(palette.selection)),
                );
            }
            if char_count == 0 && reached_end && col_offset == 0 && !is_cursor_line {
                text_row = text_row.child(div().h(px(line_height)).child(" "));
            }
            // カーソルはレイアウト幅を持たないオーバーレイで描く。
            // 以前は文字の間に2px幅のバーを挟んでいたため、カーソル位置で
            // 後続の文字が押し広げられ、文字間隔があいて見えていた。
            // x位置は実測送り幅で計算し、描画と一致させる。
            if is_cursor_line && cursor.col <= line_end_col {
                let (half_px, full_px) = self.editor_char_widths();
                let cursor_x =
                    text_width_px_up_to(&window_text, cursor_col_in_view, half_px, full_px);
                text_row = text_row.child(
                    div()
                        .absolute()
                        .left(px(cursor_x))
                        .top(px(0.0))
                        .w(px(2.0))
                        .h(px(line_height))
                        .when(
                            self.target == FocusTarget::Editor
                                && tab.pane == self.focused_pane
                                && self.caret_visible(),
                            |el| el.bg(rgb(palette.accent)),
                        ),
                );
            }

            lines = lines.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .w_full()
                    .when(is_cursor_line, |el| el.bg(rgb(palette.hover)))
                    .child(
                        div()
                            .w(px(gutter_width))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .w(px(4.0))
                                    .h(px(line_height))
                                    .when_some(diff_color, |el, color| el.bg(rgb(color))),
                            )
                            .when(self.config.show_line_numbers && segment_index == 0, |el| {
                                el.child(
                                    div()
                                        .flex_1()
                                        .pr_2()
                                        .text_right()
                                        .text_size(px(font_size * 0.85))
                                        .line_height(px(line_height))
                                        .text_color(rgb(palette.gutter))
                                        .child(format!("{}", line_index + 1)),
                                )
                            }),
                    )
                    .child(
                        // 横スクロールで左へ寄った文字が行番号にかぶらないよう
                        // テキスト領域でクリップする
                        div().flex_1().min_w_0().overflow_hidden().child(text_row),
                    ),
            );
        }

        let minimap_shown = self.config.show_minimap && !tab.loading;
        let (v_bar, h_bar) = self.editor_scrollbar_geoms(gutter_width, minimap_shown);

        let pane = tab.pane;
        let tab_id = tab.id;
        let editor = div()
            .id(gpui::SharedString::from(format!("editor-{pane}")))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .pt_1()
            .bg(rgb(palette.editor))
            .overflow_hidden()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu = None;
                    this.show_recent = false;
                    this.tab_context = None;
                    // クリックしたペインを編集対象にする
                    this.focus_tab_id(tab_id, cx);
                    this.on_editor_mouse_down(event, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.on_editor_mouse_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.mouse_selecting = false;
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                // ホイールはフォーカスを移さず、そのペインだけスクロールする
                this.with_pane_active(pane, |this| this.on_editor_scroll(event, cx));
            }))
            .when(tab.loading, |el| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .text_color(rgb(palette.muted))
                        .child(t("common.loading")),
                )
            })
            .when(!tab.loading && !guide_segments.is_empty(), |el| {
                let guide_color = palette.indent_guide;
                let guide_active_color = palette.indent_guide_active;
                el.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let origin_x = f32::from(bounds.origin.x) + gutter_width;
                            // エディタの pt_1 分だけ行が下がる
                            let origin_y = f32::from(bounds.origin.y) + 4.0;
                            for (x_px, row, is_active) in &guide_segments {
                                window.paint_quad(gpui::fill(
                                    Bounds {
                                        origin: point(
                                            px(origin_x + x_px),
                                            px(origin_y + *row as f32 * line_height),
                                        ),
                                        size: size(px(1.0), px(line_height)),
                                    },
                                    gpui::rgba(
                                        ((if *is_active {
                                            guide_active_color
                                        } else {
                                            guide_color
                                        }) << 8)
                                            | 0xff,
                                    ),
                                ));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .when(!tab.loading, |el| el.child(lines))
            // bounds記録は常に行い、IME登録だけ入力対象のときに限る
            // （検索・置換・コミット欄が入力対象のときはそちらへ譲る。
            // 最後に登録されたハンドラだけが有効になるため）
            // アクセント入力欄のフォーカスが残ったまま設定／セットアップを
            // 閉じた場合も、エディタで文字入力を受けられるようにする
            .child(self.ime_canvas(
                cx,
                true,
                pane == self.focused_pane
                    && (self.target == FocusTarget::Editor
                        || (self.target == FocusTarget::AccentColor
                            && !self.accent_input_active())),
            ))
            // 横スクロールバー（オーバーレイ。IME canvasより上に置く）
            .child(scrollbar::render_bar(
                self,
                scrollbar::ScrollTarget::EditorHorizontal,
                h_bar,
                palette,
                cx,
            ));
        // ミニマップはエディタの右、縦スクロールバーはそのさらに右端に重ねる
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_row()
            .child(editor)
            .when(minimap_shown, |el| {
                el.child(self.render_minimap(palette, cx))
            })
            .child(scrollbar::render_bar(
                self,
                scrollbar::ScrollTarget::EditorVertical,
                v_bar,
                palette,
                cx,
            ))
    }

    /// エディタ領域の高さから求めた可視行数（スクロールバー・ミニマップ用）。
    fn editor_visible_rows(&self) -> usize {
        let height = f32::from(self.editor_bounds[self.tab().pane].get().size.height);
        if height <= 0.0 {
            return self.visible_lines();
        }
        (((height - 4.0) / self.line_height()).floor() as usize).max(1)
    }

    /// ミニマップの描画データとマーカー（キャッシュ付き）。
    fn minimap_render_data(&self, palette: Palette) -> MinimapRenderData {
        let tab = self.tab();
        let dark = self.config.dark;
        let language = if self.config.syntax_highlight {
            tab.path
                .as_ref()
                .and_then(sagamicode_syntax::language_for_path)
                .filter(|lang| *lang != sagamicode_syntax::Language::PlainText)
        } else {
            None
        };
        let data_key = (
            tab.buffer.id(),
            tab.buffer.version(),
            dark,
            self.config.syntax_highlight,
            language,
        );
        let search_key = (
            tab.buffer.id(),
            tab.buffer.version(),
            self.search_query.clone(),
            self.case_sensitive,
            self.find_open,
        );
        // diffマーカーの指紋（変更行集合が変わればほぼ確実に変わる）
        let mut fingerprint = 0u64;
        for (line, kind) in &tab.diff {
            let kind_bits = match kind {
                DiffKind::Added => 1u64,
                DiffKind::Modified => 2,
                DiffKind::Deleted => 3,
            };
            fingerprint = fingerprint
                .wrapping_add((*line as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ kind_bits);
        }
        let diff_key = (tab.buffer.id(), tab.diff.len(), fingerprint);

        let mut cache = self.minimap_cache.borrow_mut();
        let entry = cache[tab.pane].get_or_insert_with(|| MinimapCache {
            data_key,
            data: Rc::new(minimap::build(
                &tab.buffer,
                language,
                palette.text,
                &|kind| token_color(kind, dark, palette),
            )),
            // マーカーは空で作るので、キーは実在しない値（バッファID 0）に
            // しておき、直後の判定で必ず計算させる。現在のキーを入れると
            // 初回描画時の検索／diffマーカーが空のまま固定されてしまう。
            search_key: (0, 0, String::new(), false, false),
            search_lines: Rc::new(Vec::new()),
            diff_key: (0, 0, 0),
            diff_markers: Rc::new(Vec::new()),
            built_at: Instant::now(),
        });
        if entry.data_key != data_key {
            // 差分更新: 同じバッファ・同じ総行数・間引き表示なら、
            // 編集ジャーナルの影響バケットの代表行だけ作り直す。
            // （間引き時は行ごとにハイライト状態が独立なので正確）
            let same_doc = entry.data_key.0 == data_key.0
                && entry.data_key.2 == data_key.2
                && entry.data_key.3 == data_key.3
                && entry.data_key.4 == data_key.4;
            let mut updated = false;
            if same_doc
                && entry.data.stride > 1
                && entry.data.total_lines == tab.buffer.line_count().max(1)
                && let Some(journal) = tab.buffer.edit_journal_since(entry.data_key.1)
                && (journal.len() <= 1 || journal.iter().all(|edit| edit.line_delta == 0))
                && journal.iter().all(|edit| edit.line_delta == 0)
            {
                let stride = entry.data.stride;
                let data = Rc::make_mut(&mut entry.data);
                for edit in &journal {
                    let first_bucket = edit.first_line / stride;
                    let last_bucket = if edit.last_line == usize::MAX {
                        data.rows.len().saturating_sub(1)
                    } else {
                        (edit.last_line / stride).min(data.rows.len().saturating_sub(1))
                    };
                    for bucket in first_bucket..=last_bucket {
                        if let Some(row) = data.rows.get_mut(bucket) {
                            *row = minimap::build_row(
                                &tab.buffer,
                                row.line,
                                language,
                                palette.text,
                                &|kind| token_color(kind, dark, palette),
                            );
                        }
                    }
                }
                entry.data_key = data_key;
                entry.built_at = Instant::now();
                updated = true;
            }
            if !updated {
                // 全再構築は連続打鍵中は少し待つ（120ms以内の再構築は
                // 前のデータをそのまま描き、カーソル点滅等の再描画で
                // 追いつく）。バッファ切替・テーマ変更は即時。
                let debounce = same_doc && entry.built_at.elapsed() < Duration::from_millis(120);
                if !debounce {
                    entry.data = Rc::new(minimap::build(
                        &tab.buffer,
                        language,
                        palette.text,
                        &|kind| token_color(kind, dark, palette),
                    ));
                    entry.data_key = data_key;
                    entry.built_at = Instant::now();
                }
            }
        }
        if entry.search_key != search_key {
            entry.search_lines = Rc::new(if self.find_open && !self.search_query.is_empty() {
                minimap::search_marker_lines(&tab.buffer, &self.search_query, self.case_sensitive)
            } else {
                Vec::new()
            });
            entry.search_key = search_key;
        }
        if entry.diff_key != diff_key {
            let mut markers: Vec<(usize, DiffKind)> =
                tab.diff.iter().map(|(line, kind)| (*line, *kind)).collect();
            markers.sort_unstable_by_key(|(line, _)| *line);
            entry.diff_markers = Rc::new(markers);
            entry.diff_key = diff_key;
        }
        (
            entry.data.clone(),
            entry.search_lines.clone(),
            entry.diff_markers.clone(),
        )
    }

    /// ミニマップ（エディタ右端の縮小表示）。実文字を極小フォントで
    /// canvas 上に直接描き、行ごとに GPUI 要素は作らない。
    /// シェイプ結果はデータとフォントサイズでキャッシュする。
    fn render_minimap(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (data, search_lines, diff_markers) = self.minimap_render_data(palette);
        // 折り返し時は表示枠の位置・大きさを視覚行の割合で出す
        // （ミニマップ本文は論理行のままなので、枠は全体に対する割合）
        let (scroll_line, frame_total) = if self.wrap_enabled() {
            let layout = self.wrap_layout();
            (
                self.scroll_visual_index(),
                layout.last().copied().unwrap_or(1),
            )
        } else {
            (self.tab().scroll_line, data.total_lines)
        };
        let visible_rows = self.editor_visible_rows();
        let pane = self.tab().pane;
        let bounds_cell = self.minimap_bounds[pane].clone();
        let shaped_cell = self.minimap_shaped[pane].clone();
        let text_color = palette.text;

        div()
            .id(gpui::SharedString::from(format!("minimap-{pane}")))
            .relative()
            .w(px(MINIMAP_WIDTH))
            .flex_shrink_0()
            .min_h_0()
            .bg(rgb(palette.editor))
            .border_l_1()
            .border_color(rgb(palette.border))
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_menu = None;
                    this.show_recent = false;
                    this.focus_pane(pane, cx);
                    this.begin_minimap_drag(event, cx);
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                this.with_pane_active(pane, |this| this.on_editor_scroll(event, cx));
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                    },
                    move |bounds, _, window, cx| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let total = data.total_lines;
                        let line_px = minimap::line_px(total, height);
                        if line_px <= 0.0 || width <= 0.0 {
                            return;
                        }
                        let origin_x = f32::from(bounds.origin.x);
                        let origin_y = f32::from(bounds.origin.y);
                        // 実文字を極小フォントで描く。シェイプはデータと
                        // フォントサイズが変わったときだけ行い、通常フレームは
                        // キャッシュ済み行の描画のみ（最大900行）。
                        let row_spacing = line_px * data.stride as f32;
                        // リサイズ中に毎フレーム再シェイプしないよう0.1px刻みに丸める
                        let font_size = (minimap::font_px(row_spacing) * 10.0).round() / 10.0;
                        let font_bits = font_size.to_bits();
                        // 行ごとに内容ハッシュでシェイプ結果を再利用する。
                        // 編集で変わった行だけ再シェイプする。
                        let shaped_lines: Rc<Vec<Option<gpui::ShapedLine>>> = {
                            let mut cache = shaped_cell.borrow_mut();
                            let entry = cache.get_or_insert_with(|| MinimapShaped {
                                font_bits,
                                text_color,
                                lines: Vec::new(),
                                out: None,
                            });
                            // データ・フォント・色が前フレームと同じなら、
                            // 全行のハッシュ計算とcloneをせずそのまま使う
                            if let Some((cached_data, cached_font, cached_color, out)) = &entry.out
                                && Rc::ptr_eq(cached_data, &data)
                                && *cached_font == font_bits
                                && *cached_color == text_color
                            {
                                out.clone()
                            } else {
                                if entry.font_bits != font_bits || entry.text_color != text_color {
                                    entry.font_bits = font_bits;
                                    entry.text_color = text_color;
                                    entry.lines.clear();
                                }
                                entry.lines.resize_with(data.rows.len(), || None);
                                let font = editor_font();
                                let mut out = Vec::with_capacity(data.rows.len());
                                for (index, row) in data.rows.iter().enumerate() {
                                    if row.text.is_empty() {
                                        entry.lines[index] = None;
                                        out.push(None);
                                        continue;
                                    }
                                    let hash = minimap_row_hash(row);
                                    let hit = entry.lines[index]
                                        .as_ref()
                                        .is_some_and(|(cached, _)| *cached == hash);
                                    if !hit {
                                        let runs: Vec<TextRun> = row
                                            .runs
                                            .iter()
                                            .map(|run| TextRun {
                                                len: run.len as usize,
                                                font: font.clone(),
                                                color: gpui::rgba(
                                                    (run.color << 8)
                                                        | if run.color == text_color {
                                                            0xa6
                                                        } else {
                                                            0xf2
                                                        },
                                                )
                                                .into(),
                                                background_color: None,
                                                underline: None,
                                                strikethrough: None,
                                            })
                                            .collect();
                                        let shaped = window.text_system().shape_line(
                                            SharedString::from(row.text.to_string()),
                                            px(font_size),
                                            &runs,
                                            None,
                                        );
                                        entry.lines[index] = Some((hash, shaped));
                                    }
                                    out.push(
                                        entry.lines[index]
                                            .as_ref()
                                            .map(|(_, shaped)| shaped.clone()),
                                    );
                                }
                                let out = Rc::new(out);
                                entry.out =
                                    Some((data.clone(), font_bits, text_color, out.clone()));
                                out
                            }
                        };
                        // 行間隔が2px未満のときは同じピクセル帯に重なる行を
                        // 間引く（最大900行×2ペインのpaintが重かったため。
                        // 見た目は帯の濃さがほぼ変わらない範囲）。
                        let mut last_paint_bucket = i32::MIN;
                        for (row, shaped) in data.rows.iter().zip(shaped_lines.iter()) {
                            let Some(shaped) = shaped else { continue };
                            let y = origin_y + minimap::line_to_y(row.line, total, height);
                            if y > origin_y + height {
                                break;
                            }
                            if row_spacing < 2.0 {
                                let bucket = ((y - origin_y) / 2.0) as i32;
                                if bucket == last_paint_bucket {
                                    continue;
                                }
                                last_paint_bucket = bucket;
                            }
                            // グリフが行の中心に来るよう縦位置を合わせる
                            let text_y = y - (font_size - row_spacing).max(0.0) / 2.0;
                            // 行スロット内にクリップする。長文でフォントが
                            // 行間隔より大きいとき、グリフが隣の空白行へ
                            // はみ出して空白を埋めてしまうのを防ぐ。
                            // 横方向はスクロールバー帯の手前で切り、長い行が
                            // つまみの下へ潜り込まないようにする（右端で切れてよい）。
                            let mask = gpui::ContentMask {
                                bounds: Bounds {
                                    origin: point(px(origin_x + MINIMAP_CODE_X), px(y)),
                                    size: size(
                                        px((width - MINIMAP_CODE_X - MINIMAP_SCROLLBAR_RESERVE)
                                            .max(0.0)),
                                        px(row_spacing),
                                    ),
                                },
                            };
                            window.with_content_mask(Some(mask), |window| {
                                let _ = shaped.paint(
                                    point(px(origin_x + MINIMAP_CODE_X), px(text_y)),
                                    px(font_size),
                                    window,
                                    cx,
                                );
                            });
                        }
                        // diffマーカー（左端の帯）。同じピクセル行は1つに間引く
                        let marker_height = (line_px * data.stride as f32).clamp(2.0, 4.0);
                        let mut last_bucket = [i32::MIN; 3];
                        for (line, kind) in diff_markers.iter() {
                            let (index, color) = match kind {
                                DiffKind::Added => (0, 0x2ea043),
                                DiffKind::Modified => (1, 0xd29922),
                                DiffKind::Deleted => (2, 0xf85149),
                            };
                            let y = origin_y + minimap::line_to_y(*line, total, height);
                            let bucket = (y / 2.0) as i32;
                            if bucket == last_bucket[index] {
                                continue;
                            }
                            last_bucket[index] = bucket;
                            window.paint_quad(gpui::fill(
                                Bounds {
                                    origin: point(px(origin_x + 1.0), px(y)),
                                    size: size(px(3.0), px(marker_height)),
                                },
                                gpui::rgba((color << 8) | 0xff),
                            ));
                        }
                        // 検索ヒットマーカー（黄色）
                        let mut last_bucket = i32::MIN;
                        for line in search_lines.iter() {
                            let y = origin_y + minimap::line_to_y(*line, total, height);
                            let bucket = (y / 2.0) as i32;
                            if bucket == last_bucket {
                                continue;
                            }
                            last_bucket = bucket;
                            window.paint_quad(gpui::fill(
                                Bounds {
                                    origin: point(px(origin_x + 5.0), px(y)),
                                    size: size(px(3.0), px(marker_height)),
                                },
                                gpui::rgba(0xe8c547ff),
                            ));
                        }
                        // 現在の表示範囲の枠
                        let (frame_y, frame_height) =
                            minimap::viewport_frame(scroll_line, visible_rows, frame_total, height);
                        window.paint_quad(gpui::quad(
                            Bounds {
                                origin: point(px(origin_x + 0.5), px(origin_y + frame_y)),
                                size: size(px(width - 1.0), px(frame_height)),
                            },
                            px(2.0),
                            gpui::rgba((text_color << 8) | 0x14),
                            px(1.0),
                            gpui::rgba((text_color << 8) | 0x40),
                            gpui::BorderStyle::default(),
                        ));
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    /// ミニマップのクリック／ドラッグ開始。枠内なら掴んで動かし、
    /// 枠外ならクリック位置が表示範囲の中央に来るようジャンプする。
    fn begin_minimap_drag(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let bounds = self.minimap_bounds[self.focused_pane].get();
        let height = f32::from(bounds.size.height);
        if height <= 0.0 {
            return;
        }
        let y = f32::from(event.position.y - bounds.origin.y);
        let (scroll_pos, total) = if self.wrap_enabled() {
            let layout = self.wrap_layout();
            (
                self.scroll_visual_index(),
                layout.last().copied().unwrap_or(1),
            )
        } else {
            (
                self.tab().scroll_line,
                self.tab().buffer.line_count().max(1),
            )
        };
        let (frame_y, frame_height) =
            minimap::viewport_frame(scroll_pos, self.editor_visible_rows(), total, height);
        let grab_offset = if (frame_y..=frame_y + frame_height).contains(&y) {
            y - frame_y
        } else {
            frame_height / 2.0
        };
        self.minimap_drag = Some(grab_offset);
        self.target = FocusTarget::Editor;
        self.apply_minimap_drag(event.position);
        cx.notify();
    }

    fn on_minimap_drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.minimap_drag.is_none() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.minimap_drag = None;
            return;
        }
        self.apply_minimap_drag(event.position);
        cx.notify();
    }

    fn apply_minimap_drag(&mut self, position: Point<Pixels>) {
        let Some(grab_offset) = self.minimap_drag else {
            return;
        };
        let bounds = self.minimap_bounds[self.focused_pane].get();
        let height = f32::from(bounds.size.height);
        if height <= 0.0 {
            return;
        }
        let y = f32::from(position.y - bounds.origin.y);
        let visible = self.editor_visible_rows();
        if self.wrap_enabled() {
            let layout = self.wrap_layout();
            let total = layout.last().copied().unwrap_or(1);
            let index = minimap::scroll_for_y(y, grab_offset, visible, total, height);
            self.scroll_to_visual_index(index);
        } else {
            let total = self.tab().buffer.line_count().max(1);
            let tab = self.tab_mut();
            tab.scroll_line = minimap::scroll_for_y(y, grab_offset, visible, total, height);
            tab.scroll_sub = 0;
        }
    }

    fn render_status_bar(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = self.tab();
        let cursor = tab.buffer.cursor();
        let branch = tab.git.as_ref().map(|git| {
            format!(
                "{}{}",
                git.branch,
                if git.untracked {
                    t("status.untracked")
                } else if git.dirty {
                    " ●"
                } else {
                    ""
                }
            )
        });
        let (ahead, behind) = self
            .scm
            .as_ref()
            .map(|scm| (scm.status.ahead, scm.status.behind))
            .unwrap_or((0, 0));
        div()
            .h(px(28.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .bg(rgb(palette.editor))
            .border_t_1()
            .border_color(rgb(palette.border))
            .text_xs()
            .text_color(rgb(palette.muted))
            .when_some(branch, |el, branch| {
                el.child(
                    div()
                        .id("status-branch")
                        .tooltip(tooltip::text_tooltip(t("branch.switch_tip"), palette))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .py(px(2.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(self.hover_bg("status-branch", None, palette.hover))
                        .active(|s| s.opacity(0.8))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.set_hover("status-branch", *hovered);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.open_branch_dialog(cx);
                                cx.notify();
                            }),
                        )
                        .child(icon("branch", light, 13.0))
                        .child(div().max_w(px(220.0)).truncate().child(branch))
                        .when(behind > 0, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .child(icon("south", light, 11.0))
                                    .child(format!("{behind}")),
                            )
                        })
                        .when(ahead > 0, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .child(icon("north", light, 11.0))
                                    .child(format!("{ahead}")),
                            )
                        }),
                )
            })
            .child(anim::fade_slide(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.status.clone()),
                gpui::SharedString::from(format!("status-anim-{:x}", {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    self.status.hash(&mut hasher);
                    hasher.finish()
                })),
                self.animations_enabled(),
                3.0,
                0.0,
            ))
            .when(tab.is_image(), |el| {
                let state = tab.image_tab.as_ref().unwrap();
                let (view_w, view_h) = self.image_view_size();
                let percent = (state.effective_scale(view_w, view_h) * 100.0).round() as i64;
                el.child(div().flex_shrink_0().child(format!(
                    "{} × {} · {} · {}",
                    state.width.round() as i64,
                    state.height.round() as i64,
                    image_tab::format_file_size(state.file_size),
                    state.kind.label()
                )))
                .child(div().flex_shrink_0().child(format!("{percent}%")))
                .child(div().flex_shrink_0().child(t("image.readonly")))
            })
            .when(tab.is_diff(), |el| {
                let diff = tab.diff_tab.as_ref().unwrap();
                el.child(
                    div()
                        .flex_shrink_0()
                        .child(format!("+{} -{}", diff.added, diff.deleted)),
                )
                .child(div().flex_shrink_0().child(t("diff.readonly")))
            })
            .when(!tab.is_readonly(), |el| {
                el.child(div().flex_shrink_0().child(tf(
                    "status.line_col",
                    &[
                        ("line", &(cursor.line + 1).to_string()),
                        ("col", &(cursor.col + 1).to_string()),
                    ],
                )))
            })
            .when(tab.buffer.max_line_chars() > LONG_LINE_CHARS, |el| {
                el.child(div().flex_shrink_0().child(t("status.long_line_limited")))
            })
            .when(!tab.is_readonly(), |el| {
                el.child(div().flex_shrink_0().child(tf(
                    "status.char_count",
                    &[("count", &tab.buffer.char_count().to_string())],
                )))
            })
            .when(!tab.is_image(), |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .child(format!("{}%", self.zoom_percent())),
                )
                .child(div().flex_shrink_0().child(tab.newline.name()))
                .child(div().flex_shrink_0().child(tab.encoding.name()))
            })
    }
}

// ---------- 安全化ヘルパー ----------

/// 開くファイルのサイズ上限（これ以上はメモリ・描画が破綻するため拒否）。
const MAX_OPEN_BYTES: u64 = 64 * 1024 * 1024;

/// 内容ハッシュ（FNV-1a）。touchだけの外部変更を弾く用途で、
/// 暗号学的強度は不要。
fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// バイナリ／UTF-16らしいか。開いて保存すると内容を壊すため拒否する。
fn looks_binary_or_utf16(bytes: &[u8]) -> bool {
    // UTF-16 / UTF-32 BOM
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return true;
    }
    // 制御文字（タブ・改行・復帰・ESC・BS・FF以外）が多ければバイナリ扱い
    let control = head
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x1B | 0x08 | 0x0C))
        .count();
    !head.is_empty() && control * 10 > head.len()
}

/// その文字コードで表せない文字が含まれるか（エンコード切替時の警告用。
/// 保存時も encode_checked で同じ判定をして中止する）。
fn encoding_would_lose(text: &str, encoding: Encoding) -> bool {
    encoding.is_lossy_capable() && textio::encode_detailed(text, encoding, Newline::Lf, false).lossy
}

/// パス比較用キー（正規化・大文字小文字）。同一ファイルの重複タブ防止用。
fn normalized_path_key(path: &std::path::Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        };
        let mut out = PathBuf::new();
        for component in absolute.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other.as_os_str()),
            }
        }
        out
    });
    let text = resolved.to_string_lossy().into_owned();
    // Windowsの \\?\ プレフィックスを外して比較を揃える
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    #[cfg(any(windows, target_os = "macos"))]
    {
        text.to_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        text
    }
}

fn paths_equal(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || normalized_path_key(a) == normalized_path_key(b)
}

/// 一時ファイルへ書いてから置き換えるアトミック書き込み。
/// シンボリックリンクはリンク先へ書く（リンク自体を置き換えない）。
/// 既存ファイルのパーミッションを引き継ぐ。
fn atomic_write_bytes(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let target = if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let parent = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent)?;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let mut temp = None;
    let mut file = None;
    for _ in 0..16 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".sagamicode-tmp-{}-{seq}", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(opened) => {
                temp = Some(candidate);
                file = Some(opened);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let (temp, mut file) = match (temp, file) {
        (Some(temp), Some(file)) => (temp, file),
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "temporary file collision",
            ));
        }
    };
    let result = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        if let Ok(meta) = std::fs::metadata(&target) {
            let _ = file.set_permissions(meta.permissions());
        }
        drop(file);
        replace_file(&temp, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// 一時ファイルを本ファイルへ置き換える（既存があっても成功させる）。
fn replace_file(temp: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |path: &std::path::Path| -> Vec<u16> {
            path.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let temp_w = wide(temp);
        let target_w = wide(target);
        // SAFETY: 両ポインタとも呼び出し中生きるヌル終端バッファを指す。
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                temp_w.as_ptr(),
                target_w.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                    | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(temp, target)
    }
}

/// 単一インスタンス用ロックファイルを取得する。取れなければ None
/// （他インスタンス起動中、またはロック機構が使えない環境）。
fn acquire_instance_lock() -> Option<std::fs::File> {
    let dir = config::config_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("instance.lock"))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(_) => None,
    }
}

/// テキストファイルを安全に読む（サイズ上限・バイナリ/UTF-16拒否）。
/// 戻り値: (バッファ, 文字コード, 改行, stamp, 内容ハッシュ, BOM有無)
type ReadTextFileResult = Result<
    (
        Buffer,
        Encoding,
        Newline,
        Option<(std::time::SystemTime, u64)>,
        u64,
        bool,
    ),
    String,
>;

fn read_text_file(path: &std::path::Path) -> ReadTextFileResult {
    let meta = std::fs::metadata(path).map_err(|e| {
        tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    if meta.is_dir() {
        return Err(tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", t("msg.dialog_failed")),
            ],
        ));
    }
    if meta.len() > MAX_OPEN_BYTES {
        return Err(tf(
            "msg.file_too_large",
            &[
                ("path", &path.display().to_string()),
                ("limit", &(MAX_OPEN_BYTES / 1024 / 1024).to_string()),
            ],
        ));
    }
    // 読む前後でstampを取り、読み込み中の変更を検知できるようにする
    let stamp_before = file_stamp(path);
    let bytes = std::fs::read(path).map_err(|e| {
        tf(
            "msg.open_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    if bytes.len() as u64 > MAX_OPEN_BYTES {
        return Err(tf(
            "msg.file_too_large",
            &[
                ("path", &path.display().to_string()),
                ("limit", &(MAX_OPEN_BYTES / 1024 / 1024).to_string()),
            ],
        ));
    }
    if looks_binary_or_utf16(&bytes) {
        return Err(tf(
            "msg.binary_refused",
            &[("path", &path.display().to_string())],
        ));
    }
    let hash = content_hash(&bytes);
    let stamp = file_stamp(path);
    let _ = stamp_before;
    let decoded = textio::decode_owned(bytes);
    Ok((
        Buffer::from_string(decoded.text),
        decoded.encoding,
        decoded.newline,
        stamp,
        hash,
        decoded.bom,
    ))
}

/// ファイルのディスク上の状態（更新時刻・サイズ）。外部変更検知用。
fn file_stamp(path: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// `.git/index` の状態（ステージ操作の検知用）。worktree等で
/// `.git` がファイルの場合は解決せず None（キャッシュ再利用しない）。
fn index_stamp(root: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    file_stamp(&root.join(".git").join("index"))
}

/// トークン種別ごとの色（ダーク／ライト）。
fn token_color(kind: sagamicode_syntax::TokenKind, dark: bool, palette: Palette) -> u32 {
    use sagamicode_syntax::TokenKind as K;
    if dark {
        match kind {
            K::Plain | K::Punctuation => palette.text,
            K::Keyword | K::Preprocessor => 0xc586c0,
            K::String | K::Code => 0xce9178,
            K::Comment => 0x6a9955,
            K::Number | K::Constant => 0xb5cea8,
            K::Type => 0x4ec9b0,
            K::Function | K::Macro => 0xdcdcaa,
            K::Attribute | K::Key => 0x9cdcfe,
            K::Variable => 0x9cdcfe,
            K::Operator => 0xd4d4d4,
            K::Heading => 0x569cd6,
            K::Emphasis => 0xd7ba7d,
            K::Link => palette.accent,
        }
    } else {
        match kind {
            K::Plain | K::Punctuation => palette.text,
            K::Keyword | K::Preprocessor => 0xaf00db,
            K::String | K::Code => 0xa31515,
            K::Comment => 0x008000,
            K::Number | K::Constant => 0x098658,
            K::Type => 0x267f99,
            K::Function | K::Macro => 0x795e26,
            K::Attribute | K::Key => 0x001080,
            K::Variable => 0x001080,
            K::Operator => 0x383838,
            K::Heading => 0x0451a5,
            K::Emphasis => 0x9c6a00,
            K::Link => palette.accent,
        }
    }
}

/// エディタ／diffの1行を、1つのStyledText＋複数TextRunで描く。
/// セグメントごとに別要素にすると、要素幅のピクセル丸めが積み重なって
/// 文字間隔があいて見えるため、行全体を1回でシェイプする。
/// `segments` は (text, selected, marked, color) の並び。
fn styled_line_div(segments: Vec<(&str, bool, bool, u32)>, palette: Palette) -> impl IntoElement {
    let mut text = String::new();
    let mut runs = Vec::with_capacity(segments.len());
    for (segment, selected, marked, color) in segments {
        runs.push(TextRun {
            len: segment.len(),
            font: editor_font(),
            color: rgb(color).into(),
            background_color: selected.then(|| rgb(palette.selection).into()),
            underline: marked.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(rgb(palette.text).into()),
                wavy: false,
            }),
            strikethrough: None,
        });
        text.push_str(segment);
    }
    div()
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(StyledText::new(text).with_runs(runs))
}

fn cursor_bar(line_height: f32, palette: Palette, visible: bool) -> impl IntoElement {
    // 非表示時も幅を確保して文字がずれないようにする
    div()
        .w(px(2.0))
        .h(px(line_height))
        .flex_shrink_0()
        .when(visible, |el| el.bg(rgb(palette.accent)))
}

/// タブバーの左パディング（pl_2）。
const TAB_BAR_LEFT: f32 = 8.0;
/// タブ同士の間隔（gap_1）。
const TAB_GAP: f32 = 4.0;
/// クリックとドラッグを区別する移動量しきい値（px）。
const TAB_DRAG_THRESHOLD: f32 = 4.0;

/// タブ幅の下限・上限（px）。
const TAB_MIN_WIDTH: f32 = 90.0;
const TAB_MAX_WIDTH: f32 = 220.0;
/// タブラベルのフォントサイズ（text_sm = 0.875rem = 14px）。
const TAB_LABEL_FONT_PX: f32 = 14.0;

/// タブの文字以外の部分の幅（px）。
/// 左右パディング24 + 間隔4 + 閉じるボタン16（アイコン12+パディング4）+
/// 余裕2。未保存ドットは間隔4 + 直径7。
fn tab_chrome_width(dirty: bool) -> f32 {
    24.0 + 4.0 + 16.0 + 2.0 + if dirty { 11.0 } else { 0.0 }
}

/// タブの自然な幅（タイトルの描画幅から、90〜220px）。
/// 描画前に幅を確定させることで、ドラッグ判定のジオメトリを正確にする。
fn tab_natural_width_from_title_px(title_px: f32, dirty: bool) -> f32 {
    (tab_chrome_width(dirty) + title_px).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH)
}

/// タブの自然な幅（タイトル長から概算）。実測値がある場合はそちらを使う。
fn tab_natural_width(title: &str, dirty: bool) -> f32 {
    tab_natural_width_from_title_px(estimate_tab_title_px(title), dirty)
}

/// タブタイトルの描画幅の概算（px、14pxプロポーショナルUIフォント想定）。
/// 大文字や m/w は半角7pxよりかなり広く、概算が小さいと文字が見切れる
/// （例: 「README.md」は約80pxで、9文字×7px=63pxでは足りない）。
fn estimate_tab_title_px(title: &str) -> f32 {
    title
        .chars()
        .map(|ch| {
            if char_display_width(ch, 0.0) > 1.0 {
                // 全角は約1em
                TAB_LABEL_FONT_PX
            } else {
                match ch {
                    'M' | 'W' => 12.5,
                    'm' | 'w' => 11.5,
                    'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | ';' | '\'' | ' ' => 4.0,
                    'A'..='Z' => 9.5,
                    '0'..='9' | '_' => 8.0,
                    'f' | 't' | 'r' | '-' | '/' | '\\' | '(' | ')' | '[' | ']' => 5.0,
                    'a'..='z' => 7.5,
                    _ => 8.0,
                }
            }
        })
        .sum()
}

/// タブ幅の中でラベルに使える幅（px）。閉じるボタンと未保存ドットの
/// 領域を確保した上で、残りをラベルに割り当てる。
/// 狭いタブ（64px未満）は左右パディングが6pxずつになる（render_tabと一致）。
fn tab_label_available(tab_width: f32, dirty: bool) -> f32 {
    let padding = if tab_width < 64.0 { 12.0 } else { 24.0 };
    let rest = 4.0 + 16.0 + if dirty { 11.0 } else { 0.0 };
    (tab_width - padding - rest).max(0.0)
}

/// タブ幅をウィンドウ幅に収める。はみ出す場合は全体を比例縮小する
/// （新規タブボタンの場所は確保する）。タブが極端に多い場合も
/// ジオメトリが破綻しないよう、必ず収まる幅を返す。
fn fit_tab_widths(natural: &[f32], viewport_width: f32) -> Vec<f32> {
    if natural.is_empty() {
        return Vec::new();
    }
    // 新規タブボタン（24px）＋間隔4px＋右余裕4pxを除いた使える幅
    let available = (viewport_width - TAB_BAR_LEFT - 32.0).max(0.0);
    let gaps = TAB_GAP * (natural.len() - 1) as f32;
    let total: f32 = natural.iter().sum();
    if total + gaps <= available || total <= 0.0 {
        return natural.to_vec();
    }
    let factor = ((available - gaps).max(0.0) / total).max(0.0);
    natural.iter().map(|width| width * factor).collect()
}

/// 各タブの左位置（ウィンドウ座標、px）。
fn tab_lefts(widths: &[f32]) -> Vec<f32> {
    let mut left = TAB_BAR_LEFT;
    widths
        .iter()
        .map(|width| {
            let current = left;
            left += width + TAB_GAP;
            current
        })
        .collect()
}

/// ドラッグ中タブの見た目の左位置（タブ帯の範囲内に収める）。
fn tab_drag_visual_left(widths: &[f32], index: usize, pointer_x: f32, grab_offset: f32) -> f32 {
    let lefts = tab_lefts(widths);
    let total_right = lefts
        .last()
        .zip(widths.last())
        .map(|(left, width)| left + width)
        .unwrap_or(TAB_BAR_LEFT);
    let max_left = (total_right - widths[index]).max(TAB_BAR_LEFT);
    (pointer_x - grab_offset).clamp(TAB_BAR_LEFT, max_left)
}

/// ドラッグ中タブが入るべきindex。
/// 進行方向の辺が隣のタブの中心を越えたら入れ替える、を繰り返して求める。
/// 入れ替え直後に逆向き条件が成立しない（ヒステリシスがある）ため、
/// 境界付近で往復しない。
fn tab_drag_target(widths: &[f32], index: usize, visual_left: f32) -> usize {
    if widths.is_empty() {
        return 0;
    }
    let mut order: Vec<usize> = (0..widths.len()).collect();
    let mut current = index.min(widths.len() - 1);
    let visual_right = visual_left + widths[index];
    loop {
        let ordered: Vec<f32> = order.iter().map(|&i| widths[i]).collect();
        let lefts = tab_lefts(&ordered);
        if current + 1 < order.len()
            && visual_right > lefts[current + 1] + ordered[current + 1] / 2.0
        {
            order.swap(current, current + 1);
            current += 1;
            continue;
        }
        if current > 0 && visual_left < lefts[current - 1] + ordered[current - 1] / 2.0 {
            order.swap(current, current - 1);
            current -= 1;
            continue;
        }
        return current;
    }
}

/// タブを `from` から `to` へ移動したとき、indexがどこへ移るか。
fn remap_tab_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < to && index > from && index <= to {
        index - 1
    } else if to < from && index >= to && index < from {
        index + 1
    } else {
        index
    }
}

/// セグメント（フォルダ／ソース管理／履歴）の幅を現在の言語のラベルから決める。
/// 選択インジケーターをスライドさせるため描画前に幅を確定させる必要があるが、
/// 日本語前提の固定幅だと中国語「历史记录」等がはみ出すため、表示幅から計算する。
fn segment_widths(change_count: usize) -> [f32; 3] {
    // text_xs（12px）でのラベル幅の概算。全角=12px、半角=6.6px。
    let label_px = |label: &str| sagamicode_core::width::display_width(label) * 6.6;
    // 左右パディング16 + アイコン14 + 間隔4 + 余裕4
    let base = |label: &str| (38.0 + label_px(label)).ceil().max(64.0);
    // ソース管理は件数バッジの場所を常に確保し、件数の増減で幅が動かないようにする
    // （2桁まで。3桁以上はその分だけ広げる）。
    let digits = change_count.to_string().len().max(2) as f32;
    let badge = 4.0 + (digits * 7.0 + 8.0).max(16.0);
    [
        base(t("panel.folder")),
        base(t("common.source_control")) + badge,
        base(t("panel.history")),
    ]
}

/// セグメント選択インジケーターの左位置（コンテナ内、px）。
fn segment_offset(widths: &[f32; 3], index: usize) -> f32 {
    // 左パディング2px + 前のセグメント幅 + 間隔2pxずつ
    2.0 + widths[..index].iter().sum::<f32>() + 2.0 * index as f32
}

impl Render for NoteApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus);
        }
        self.viewport_height = f32::from(window.viewport_size().height);
        self.viewport_width = f32::from(window.viewport_size().width);
        // メニューを開く／切り替えるたびにスクロールを先頭へ戻す
        // （前回の表示メニューの途中から開かないように）
        if self.open_menu != self.menu_scroll_kind {
            self.menu_scroll.set_offset(point(px(0.0), px(0.0)));
            self.menu_scroll_kind = self.open_menu;
        }
        if self.tab_context.is_none() {
            self.tab_menu_scroll.set_offset(point(px(0.0), px(0.0)));
        }
        if self.explorer.context.is_none() {
            self.explorer
                .context_scroll
                .set_offset(point(px(0.0), px(0.0)));
        }
        self.sync_window_state(window);
        // ペイン状態を整え、複製タブ同士の編集を同期してから描く
        self.normalize_panes();
        self.sync_sibling_tabs();
        self.normalize_panes();
        self.measure_editor_font(window);
        self.measure_tab_titles(window);
        self.measure_line_inputs(window);
        // アニメーション状態の更新（開閉の確定・切替検知・ティッカー開始）
        self.update_anim_state(cx);
        // ターミナルのグリッド／PTYサイズをパネルサイズに合わせる
        self.sync_terminal_size();
        // .gitignore判定（dirtyなときだけバックグラウンド実行）
        self.maybe_refresh_explorer_ignored(cx);
        let palette = self.palette();
        let light = !self.config.dark;
        // 分割時はペインごとにタブバー＋内容を構築する
        // （構築中に active を切り替えるため、ルート構築前に済ませる）。
        // 分割していないときは従来どおり全幅タブバー＋単一内容。
        let split = self.is_split();
        let tab_bar = if split {
            None
        } else {
            Some(
                self.render_tab_bar(0, palette, light, cx)
                    .into_any_element(),
            )
        };
        let pane_left = if split {
            Some(self.render_pane_column(0, palette, light, cx))
        } else {
            None
        };
        let split_divider = if split {
            Some(self.render_split_divider(palette, cx).into_any_element())
        } else {
            None
        };
        let pane_right = if split {
            Some(self.render_pane_column(1, palette, light, cx))
        } else {
            None
        };
        let single_content = if split {
            None
        } else {
            Some(self.render_tab_content(palette, light, cx))
        };

        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key(event, window, cx);
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(palette.bg))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.on_drop_paths(paths.paths().to_vec(), cx);
                if this.show_scm {
                    this.refresh_scm(cx);
                }
                cx.notify();
            }))
            // パネル境界／スクロールバーのドラッグはルートで受ける
            // （ポインタが境界やトラックを離れても追従する）
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.on_panel_drag_move(event, cx);
                this.on_split_drag_move(event, cx);
                this.on_scrollbar_drag_move(event, cx);
                this.on_minimap_drag_move(event, cx);
                this.on_tab_drag_move(event, cx);
                this.on_terminal_mouse_move(event, cx);
                this.on_terminal_height_drag_move(event, cx);
                this.on_line_input_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_panel_drag_end(cx);
                    this.on_split_drag_end(cx);
                    this.end_scrollbar_drag(cx);
                    this.minimap_drag = None;
                    this.on_tab_drag_end(cx);
                    this.on_terminal_mouse_up(cx);
                    this.on_terminal_height_drag_end(cx);
                    this.on_line_input_drag_end();
                }),
            )
            // 上段：アプリマーク＋メニューバー＋タイトルバー一体
            .child(self.render_title_menu_bar(window, palette, light, cx))
            // 下段：タブバー（分割時はペイン内タブバーに切り替わる）
            .when_some(tab_bar, |el, bar| el.child(bar))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(self.show_explorer || self.show_scm, |el| {
                        // 開閉は幅スライド＋フェード。内容切替はフェード。
                        let panel = if self.show_explorer {
                            anim::fade_in(
                                div()
                                    .flex()
                                    .flex_row()
                                    .child(explorer::render_panel(self, palette, light, cx)),
                                "left-panel-explorer",
                                self.animations_enabled(),
                            )
                        } else {
                            anim::fade_in(
                                div()
                                    .flex()
                                    .flex_row()
                                    .child(ui::render_scm_panel(self, palette, light, cx)),
                                "left-panel-scm",
                                self.animations_enabled(),
                            )
                        };
                        el.child(
                            div()
                                .w(px(self.left_panel_width()))
                                .flex_shrink_0()
                                .min_h_0()
                                .overflow_hidden()
                                .flex()
                                .flex_row()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .opacity(self.left_panel_opacity())
                                        .child(panel),
                                ),
                        )
                    })
                    .when(
                        (self.show_explorer || self.show_scm)
                            && !self.left_panel_closing
                            && self.left_panel_anim.is_none(),
                        |el| el.child(self.render_panel_handle(false, palette, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .bg(rgb(palette.editor))
                            .when(self.find_open && !self.tab().is_image(), |el| {
                                el.child(self.render_find_bar(palette, light, cx))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .when_some(pane_left, |el, pane| el.child(pane))
                                    .when_some(split_divider, |el, divider| el.child(divider))
                                    .when_some(pane_right, |el, pane| el.child(pane))
                                    .when_some(single_content, |el, content| el.child(content))
                                    .when(
                                        self.history.is_some() || self.history_closing.is_some(),
                                        |el| {
                                            let el = el.when(
                                                self.history.is_some()
                                                    && self.right_panel_anim.is_none(),
                                                |el| {
                                                    el.child(
                                                        self.render_panel_handle(true, palette, cx),
                                                    )
                                                },
                                            );
                                            el.child(
                                                div()
                                                    .w(px(self.right_panel_width()))
                                                    .flex_shrink_0()
                                                    .min_h_0()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .flex_row()
                                                    .justify_end()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .opacity(self.right_panel_opacity())
                                                            .child(anim::fade_in(
                                                                div().flex().flex_row().child(
                                                                    ui::render_history(
                                                                        self, palette, light, cx,
                                                                    ),
                                                                ),
                                                                "history-panel-anim",
                                                                self.animations_enabled(),
                                                            )),
                                                    ),
                                            )
                                        },
                                    ),
                            ),
                    ),
            )
            .when(self.terminal.open, |el| {
                el.child(self.render_terminal_panel(palette, light, cx))
            })
            .child(self.render_status_bar(palette, light, cx))
            // ドロップダウン／最近使ったファイルは最前面
            .when(self.open_menu.is_some(), |el| {
                el.child(self.render_menu_overlay(palette, light, cx))
            })
            .when(self.show_recent, |el| {
                el.child(ui::render_recent(self, palette, light, cx))
            })
            .when(self.show_settings, |el| {
                el.child(ui::render_settings(self, palette, light, cx))
            })
            .when(self.confirm.is_some(), |el| {
                el.child(ui::render_confirm(self, palette, cx))
            })
            .when(self.discard_confirm.is_some(), |el| {
                el.child(ui::render_discard_confirm(self, palette, cx))
            })
            .when(self.recovery_offer, |el| {
                el.child(ui::render_recovery(self, palette, cx))
            })
            .when(self.preview.is_some(), |el| {
                el.child(ui::render_preview(self, palette, light, cx))
            })
            .when(self.explorer.context.is_some(), |el| {
                el.child(explorer::render_context_menu(self, palette, cx))
            })
            .when(self.tab_context.is_some(), |el| {
                el.child(self.render_tab_context_menu(palette, cx))
            })
            .when(self.explorer.delete_confirm.is_some(), |el| {
                el.child(explorer::render_delete_confirm(self, palette, cx))
            })
            .when(self.external_confirm.is_some(), |el| {
                el.child(ui::render_external_confirm(self, palette, cx))
            })
            .when(self.palette_state.is_some(), |el| {
                el.child(palette::render_palette(self, palette, light, cx))
            })
            .when(self.new_project.is_some(), |el| {
                el.child(project::render_new_project(self, palette, light, cx))
            })
            .when(self.branch_dialog.is_some(), |el| {
                el.child(ui::render_branch_dialog(self, palette, cx))
            })
            .when(self.github_dialog.is_some(), |el| {
                el.child(ui::render_github_dialog(self, palette, cx))
            })
            .when(self.update.dialog_open, |el| {
                el.child(ui::render_update_dialog(self, palette, light, cx))
            })
            .when(self.setup.is_some(), |el| {
                el.child(ui::render_setup(self, palette, light, cx))
            })
            // 認証コードダイアログは設定／セットアップより前面
            .when(self.github_login_dialog, |el| {
                el.child(ui::render_github_login_dialog(self, palette, light, cx))
            })
            // エラーダイアログは最前面
            .when(!self.error_dialogs.is_empty(), |el| {
                el.child(ui::render_error_dialog(self, palette, cx))
            })
    }
}

fn main() {
    Application::new()
        .with_assets(IconAssets)
        .run(|cx: &mut App| {
            // 前回のウィンドウ状態（最大化・通常時の位置とサイズ）を復元する。
            // 初回は最大化で起動し、通常サイズは中央 1000x700。
            let saved = config::load().window;
            let bounds = match (saved.x, saved.y) {
                (Some(x), Some(y)) => Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(saved.width), px(saved.height)),
                },
                _ => Bounds::centered(None, size(px(saved.width), px(saved.height)), cx),
            };
            let window_bounds = if saved.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    window_decorations: Some(WindowDecorations::Client),
                    titlebar: Some(TitlebarOptions {
                        title: Some("SagamiCode".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    titlebar::register(window);
                    let app = cx.new(NoteApp::new);
                    // Alt+F4・OSの閉じる操作でも未保存確認を通す
                    let weak = app.downgrade();
                    window.on_window_should_close(cx, move |window, cx| {
                        weak.update(cx, |this, cx| {
                            let can_close = this.request_quit(window);
                            cx.notify();
                            can_close
                        })
                        .unwrap_or(true)
                    });
                    app
                },
            )
            .unwrap();
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::{
        AssetSource, Encoding, ICONS, IconAssets, MAX_RENDER_LINE_CHARS, Newline, PathBuf, Pos,
        SessionTab, estimate_tab_title_px, fit_tab_widths, line_window, parse_session,
        remap_tab_index, serialize_session, tab_drag_target, tab_drag_visual_left,
        tab_label_available, tab_lefts, tab_natural_width,
    };

    #[test]
    fn line_window_limits_long_line() {
        // 改行なしJSON相当の長大行でも窓は表示幅分だけ
        let text = "a".repeat(160_000);
        let (start, end, window, reached_end, _) = line_window(&text, 0, 200.0);
        assert_eq!(start, 0);
        assert!(end <= 202, "end={end}");
        assert_eq!(window.chars().count(), end);
        assert!(!reached_end);
        // 横スクロールして末尾付近: 窓は末尾まで届く
        let (start, end, window, reached_end, _) = line_window(&text, 159_950, 200.0);
        assert_eq!((start, end), (159_950, 160_000));
        assert_eq!(window.len(), 50);
        assert!(reached_end);
        // オフセットが行末を超えたら空窓
        let (start, end, window, reached_end, _) = line_window(&text, 200_000, 200.0);
        assert_eq!((start, end), (160_000, 160_000));
        assert!(window.is_empty());
        assert!(reached_end);
        // 短い行は全体
        let (start, end, window, reached_end, _) = line_window("hello", 0, 200.0);
        assert_eq!(
            (start, end, window.as_str(), reached_end),
            (0, 5, "hello", true)
        );
        // 全角は表示幅で数える（予算200なら約110文字）
        let text = "あ".repeat(10_000);
        let (_, end, _, _, _) = line_window(&text, 0, 200.0);
        assert!(end < 120, "end={end}");
        // 文字数上限
        let text = "a".repeat(10_000);
        let (_, end, _, _, _) = line_window(&text, 0, 100_000.0);
        assert_eq!(end, MAX_RENDER_LINE_CHARS);
    }

    #[test]
    fn icon_assets_load_all_icons() {
        // svg()要素はAssetSource経由で icons/<名前>.svg を引く。
        // 登録漏れがあるとアイコンが無言で消えるので全件確認する。
        let assets = IconAssets;
        assert_eq!(assets.list("icons").unwrap().len(), ICONS.len());
        for (name, bytes) in ICONS {
            let loaded = assets
                .load(&format!("icons/{name}.svg"))
                .unwrap()
                .unwrap_or_else(|| panic!("{name} が読み込めない"));
            assert_eq!(&*loaded, *bytes);
            // アルファマスク描画なので、形（path/circle等）があること
            let text = String::from_utf8_lossy(bytes);
            assert!(text.contains("viewBox="), "{name}: {text}");
            assert!(
                text.contains("<path") || text.contains("<circle"),
                "{name}: {text}"
            );
        }
        assert!(assets.load("icons/nonexistent.svg").unwrap().is_none());
        assert!(assets.load("settings.svg").unwrap().is_none());
    }

    #[test]
    fn session_roundtrip() {
        let tabs = vec![
            SessionTab {
                path: Some(PathBuf::from("D:\\dev\\memo\\a b.txt")),
                title: "a b.txt".to_string(),
                cursor: Pos::new(10, 3),
                scroll_line: 5,
                scroll_col: 2,
                encoding: Encoding::ShiftJis,
                newline: Newline::CrLf,
                dirty_text: Some("未保存\n本文\tタブ入り".to_string()),
            },
            SessionTab {
                path: None,
                title: "無題 2".to_string(),
                cursor: Pos::new(0, 4),
                scroll_line: 0,
                scroll_col: 0,
                encoding: Encoding::Utf8,
                newline: Newline::Lf,
                dirty_text: Some("メモ".to_string()),
            },
            SessionTab {
                path: Some(PathBuf::from("/tmp/clean.txt")),
                title: "clean.txt".to_string(),
                cursor: Pos::ZERO,
                scroll_line: 0,
                scroll_col: 0,
                encoding: Encoding::Utf8,
                newline: Newline::Lf,
                dirty_text: None,
            },
        ];
        let text = serialize_session(1, &tabs).unwrap();
        let (active, parsed) = parse_session(&text).unwrap();
        assert_eq!(active, 1);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].path, tabs[0].path);
        assert_eq!(parsed[0].cursor, Pos::new(10, 3));
        assert_eq!(parsed[0].scroll_line, 5);
        assert_eq!(parsed[0].encoding, Encoding::ShiftJis);
        assert_eq!(parsed[0].newline, Newline::CrLf);
        assert_eq!(
            parsed[0].dirty_text.as_deref(),
            Some("未保存\n本文\tタブ入り")
        );
        assert_eq!(parsed[1].path, None);
        assert_eq!(parsed[1].dirty_text.as_deref(), Some("メモ"));
        assert_eq!(parsed[2].dirty_text, None);
        // 壊れた入力・空文字列は None（空で上書きされたセッションを
        // 空のセッションとして扱わない）
        assert!(parse_session("garbage").is_none());
        assert!(parse_session("").is_none());
    }

    #[test]
    fn tab_width_geometry() {
        // 自然幅は90〜220に収まり、未保存ドット分だけ広い
        assert_eq!(tab_natural_width("a.txt", false), 90.0);
        assert!(tab_natural_width("README.md", true) > tab_natural_width("README.md", false));
        assert_eq!(tab_natural_width(&"あ".repeat(100), false), 220.0);
        // 大文字混じりのタイトルは半角7px概算より広く見積もる
        // （「README.md」が「README.m」で見切れた問題の回帰テスト）。
        // 自然幅から文字以外の部分を引いたラベル領域に、概算幅が収まること
        for title in [
            "README.md",
            "LICENSE",
            "Cargo.toml",
            "main.rs",
            "あいうえお.txt",
        ] {
            let width = tab_natural_width(title, false);
            assert!(
                estimate_tab_title_px(title) <= tab_label_available(width, false) + 0.5,
                "{title}: estimate={} available={}",
                estimate_tab_title_px(title),
                tab_label_available(width, false)
            );
        }
        assert!(estimate_tab_title_px("README.md") > 9.0 * 7.0);
        // ラベル領域は閉じるボタン分を確保する（狭いタブはパディング小）
        assert_eq!(tab_label_available(120.0, false), 120.0 - 24.0 - 4.0 - 16.0);
        assert_eq!(
            tab_label_available(120.0, true),
            120.0 - 24.0 - 4.0 - 16.0 - 11.0
        );
        assert_eq!(tab_label_available(50.0, false), 50.0 - 12.0 - 4.0 - 16.0);
        assert_eq!(tab_label_available(10.0, false), 0.0);
        // 左位置は左パディング8 + 幅 + 間隔4
        assert_eq!(tab_lefts(&[100.0, 120.0, 90.0]), vec![8.0, 112.0, 236.0]);
        // 収まる場合はそのまま、はみ出す場合は比例縮小して収める
        assert_eq!(fit_tab_widths(&[100.0, 100.0], 1280.0), vec![100.0, 100.0]);
        let fitted = fit_tab_widths(&[220.0; 20], 800.0);
        let total: f32 = fitted.iter().sum::<f32>() + 4.0 * 19.0;
        assert!(total <= 800.0 - 8.0 - 32.0 + 0.01, "total={total}");
        assert!(fitted.iter().all(|w| *w > 0.0));
        // タブが極端に多くても破綻しない
        let fitted = fit_tab_widths(&[220.0; 500], 800.0);
        assert_eq!(fitted.len(), 500);
        assert!(fitted.iter().all(|w| w.is_finite() && *w >= 0.0));
        assert!(fit_tab_widths(&[], 800.0).is_empty());
    }

    #[test]
    fn tab_drag_target_swaps() {
        // 等幅100px×4、左位置 8/112/216/320、中心 58/162/266/370
        let widths = [100.0; 4];
        // 動かさなければそのまま
        assert_eq!(tab_drag_target(&widths, 0, 8.0), 0);
        assert_eq!(tab_drag_target(&widths, 2, 216.0), 2);
        // 右辺が隣の中心(162)を越えたら入れ替え
        assert_eq!(tab_drag_target(&widths, 0, 61.0), 0);
        assert_eq!(tab_drag_target(&widths, 0, 63.0), 1);
        // さらに右へ: 2つ目・3つ目も越える
        assert_eq!(tab_drag_target(&widths, 0, 167.0), 2);
        assert_eq!(tab_drag_target(&widths, 0, 400.0), 3);
        // 左方向も同様
        assert_eq!(tab_drag_target(&widths, 3, 320.0), 3);
        assert_eq!(tab_drag_target(&widths, 3, 267.0), 3);
        assert_eq!(tab_drag_target(&widths, 3, 265.0), 2);
        assert_eq!(tab_drag_target(&widths, 3, 0.0), 0);
        // 入れ替え直後の位置では逆向きに戻らない（ヒステリシス）
        // tab0をindex1へ移した直後（visual_left=63）のまま再判定しても1
        assert_eq!(tab_drag_target(&widths, 1, 63.0), 1);
        // 幅が違う場合: 広いタブ(200)を狭いタブ(90)の右へ
        let widths = [200.0, 90.0, 90.0];
        // 左位置 8/212/306、中心 108/257/351。右辺が257を越えたら1へ
        assert_eq!(tab_drag_target(&widths, 0, 56.0), 0);
        assert_eq!(tab_drag_target(&widths, 0, 58.0), 1);
        // 入れ替え後の並び [90, 200, 90] で同じ位置なら戻らない
        assert_eq!(tab_drag_target(&[90.0, 200.0, 90.0], 1, 58.0), 1);
        // 狭いタブを広いタブの左へ: 左辺が中心108を下回ったら0へ
        let widths = [200.0, 90.0];
        assert_eq!(tab_drag_target(&widths, 1, 109.0), 1);
        assert_eq!(tab_drag_target(&widths, 1, 107.0), 0);
        // 1枚だけ
        assert_eq!(tab_drag_target(&[100.0], 0, 500.0), 0);
    }

    #[test]
    fn tab_drag_visual_left_clamps() {
        let widths = [100.0; 3];
        // 左端・右端で止まる
        assert_eq!(tab_drag_visual_left(&widths, 0, -500.0, 50.0), 8.0);
        assert_eq!(tab_drag_visual_left(&widths, 0, 5000.0, 50.0), 216.0);
        // 通常はポインタに追従
        assert_eq!(tab_drag_visual_left(&widths, 1, 200.0, 30.0), 170.0);
    }

    #[test]
    fn remap_tab_index_cases() {
        // 0 -> 2: 間のタブは1つ左へ
        assert_eq!(remap_tab_index(0, 0, 2), 2);
        assert_eq!(remap_tab_index(1, 0, 2), 0);
        assert_eq!(remap_tab_index(2, 0, 2), 1);
        assert_eq!(remap_tab_index(3, 0, 2), 3);
        // 3 -> 1: 間のタブは1つ右へ
        assert_eq!(remap_tab_index(3, 3, 1), 1);
        assert_eq!(remap_tab_index(1, 3, 1), 2);
        assert_eq!(remap_tab_index(2, 3, 1), 3);
        assert_eq!(remap_tab_index(0, 3, 1), 0);
        // 同じ場所
        assert_eq!(remap_tab_index(2, 2, 2), 2);
    }
}
