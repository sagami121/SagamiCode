//! ターミナルグリッドモデル＋ANSI/VTパーサ。
//!
//! PTYから読んだ出力バイトを [`Terminal::feed`] に流し込むと、
//! cols×rows のセル格子・カーソル・スクロールバックが更新される。
//! 描画側（UI）は [`Terminal::cell`] / [`Terminal::row`] 等で読むだけ。

use std::collections::VecDeque;

use crate::width::char_cell_width;

/// 既定のスクロールバック上限行数。
pub const DEFAULT_SCROLLBACK_LINES: usize = 5000;
/// グリッドの上限（大量出力・異常なリサイズでもメモリを抑える）。
pub const MAX_COLS: usize = 512;
pub const MAX_ROWS: usize = 512;
/// パーサ内部バッファの上限（OSC/DCS等の暴走防止）。
/// OSC 52（クリップボード）は大きなテキストも運ぶため1MiBまで許す。
const MAX_OSC_BYTES: usize = 1024 * 1024;
const MAX_CSI_BYTES: usize = 1024;
/// DSR/DA等への応答バッファ上限。問い合わせを大量に送られても
/// 応答が際限なく溜まらないよう、超えた分の応答は捨てる。
pub const MAX_RESPONSE_BYTES: usize = 4096;
/// CSIパラメータ1つの上限（`CSI 999999999I` 等の暴走防止）。
const MAX_PARAM_VALUE: u32 = 65535;
/// タイトル・作業ディレクトリ等の保持上限（文字数）。
const MAX_TITLE_CHARS: usize = 1024;
const MAX_HYPERLINKS: usize = 1024;

/// 下線のスタイル（SGR 4 / 4:1〜4:5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// カーソル形状（DECSCUSR `CSI Ps SP q`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// マウスレポートのモード（?9 / ?1000 / ?1002 / ?1003）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouseMode {
    #[default]
    Off,
    /// ?9: 押下のみ。
    X10,
    /// ?1000: 押下・離上。
    Normal,
    /// ?1002: ボタンを押している間の移動も。
    ButtonEvent,
    /// ?1003: 移動全て。
    AnyEvent,
}

/// マウスレポートのエンコーディング（?1005 / ?1006 / ?1015）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouseEncoding {
    /// 旧形式 `CSI M Cb Cx Cy`（座標は223まで）。
    #[default]
    Legacy,
    /// ?1005: UTF-8座標。
    Utf8,
    /// ?1006: SGR形式 `CSI < b ; x ; y M/m`。
    Sgr,
    /// ?1015: URXVT形式 `CSI b ; x ; y M`。
    Urxvt,
}

/// マウスイベントのボタン。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// ボタンなし（移動のみ）。
    None,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// UIから渡すマウスイベント（座標は0始まりのセル位置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub button: MouseButton,
    pub col: usize,
    pub row: usize,
    /// true=押下/ホイール、false=離上。
    pub pressed: bool,
    /// 移動イベントか。
    pub motion: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// セルの色。UI側でテーマに合わせて解決する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Color {
    /// テーマ既定色（前景/背景で意味が変わる）。
    #[default]
    Default,
    /// 256色パレット番号（0-15は基本16色）。
    Indexed(u8),
    /// TrueColor。
    Rgb(u8, u8, u8),
}

impl Color {
    /// RGBへ解決する。`Default` のときは `default_rgb` を返す。
    /// 256色パレットは xterm 標準の配色。
    pub fn to_rgb(self, default_rgb: (u8, u8, u8)) -> (u8, u8, u8) {
        match self {
            Color::Default => default_rgb,
            Color::Rgb(r, g, b) => (r, g, b),
            Color::Indexed(n) => indexed_to_rgb(n),
        }
    }
}

/// xterm 256色パレット → RGB。
pub fn indexed_to_rgb(n: u8) -> (u8, u8, u8) {
    // 基本16色（xterm標準）
    const BASE16: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    match n {
        0..=15 => BASE16[n as usize],
        16..=231 => {
            let n = n - 16;
            let conv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (conv(n / 36), conv((n / 6) % 6), conv(n % 6))
        }
        232..=255 => {
            let v = 8 + (n - 232) * 10;
            (v, v, v)
        }
    }
}

/// セルの文字属性（SGR）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Attrs {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    /// 下線あり（`underline_style != None` と同期する）。
    pub underline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
    /// 下線スタイル（SGR 4:1〜4:5）。
    pub underline_style: UnderlineStyle,
    /// 下線色（SGR 58 / 59）。
    pub underline_color: Color,
    /// 上線（SGR 53 / 55）。
    pub overline: bool,
}

impl Attrs {
    pub const EMPTY: Attrs = Attrs {
        bold: false,
        dim: false,
        italic: false,
        underline: false,
        blink: false,
        reverse: false,
        hidden: false,
        strikethrough: false,
        underline_style: UnderlineStyle::None,
        underline_color: Color::Default,
        overline: false,
    };

    pub fn is_empty(self) -> bool {
        self == Attrs::EMPTY
    }
}

/// 1セル。全角文字は本体セル（`width == 2`）＋右隣の継続セル
/// （`width == 0`、`ch == ' '`）の2セルで表す。描画側は継続セルを飛ばす。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
    /// 0=全角の継続、1=半角、2=全角本体。
    pub width: u8,
    /// 結合文字（最大2つ。`'\0'` は空き）。基底文字 `ch` の後に続く。
    pub combining: [char; 2],
    /// OSC 8 ハイパーリンクID（0=なし）。URIは
    /// [`Terminal::hyperlink_uri`] で引く。
    pub hyperlink: u32,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::EMPTY,
            width: 1,
            combining: ['\0', '\0'],
            hyperlink: 0,
        }
    }
}

impl Cell {
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' && self.width == 1 && self.combining == ['\0', '\0']
    }

    /// 結合文字（空きを除く）。
    pub fn combining_chars(&self) -> impl Iterator<Item = char> + '_ {
        self.combining.iter().copied().filter(|&c| c != '\0')
    }

    /// 基底文字＋結合文字を文字列へ追加する。
    pub fn push_text(&self, out: &mut String) {
        out.push(self.ch);
        for c in self.combining_chars() {
            out.push(c);
        }
    }
}

/// 現在の描画ペン（SGR状態）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Pen {
    fg: Color,
    bg: Color,
    attrs: Attrs,
    /// OSC 8 で開いているハイパーリンクID（0=なし）。
    hyperlink: u32,
}

/// DECSC（ESC 7 / ?1048）で保存する状態一式。
#[derive(Debug, Clone, Copy)]
struct SavedCursor {
    col: usize,
    row: usize,
    pen: Pen,
    wrap_pending: bool,
    origin_mode: bool,
    autowrap: bool,
    charsets: [Charset; 4],
    gl: usize,
}

/// 代替スクリーンへ入る前の主画面の退避。
/// DECSC の保存スロットとは別に持つ（?1049 が DECSC を上書きしない）。
struct SavedScreen {
    grid: Vec<Vec<Cell>>,
    /// 各行が前行からの折り返し継続か。
    wrapped: Vec<bool>,
    cursor: SavedCursor,
    /// ?1049 のときだけ、離脱時にカーソル・ペンを復元する。
    restore_cursor: bool,
    scroll_top: usize,
    scroll_bottom: usize,
    margin_left: Option<usize>,
    margin_right: Option<usize>,
}

/// 文字集合（DEC特殊グラフィックス等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Charset {
    #[default]
    Ascii,
    /// DEC Special Graphics（罫線等）。
    DecGraphics,
    /// その他（未対応だが指定自体は覚える）。
    Other,
}

#[derive(Debug, Clone, PartialEq)]
enum ParserState {
    Ground,
    Esc,
    /// ESC ( X / ESC ) X 等。`slot` は G0〜G3 の番号。
    Charset {
        slot: usize,
    },
    /// ESC # X 等。残り1バイトを読み飛ばす（#8 だけ特別扱い）。
    EscHash,
    /// 次の1バイトを読み飛ばす（ESC % G 等）。
    IgnoreOne,
    Csi {
        params: Vec<u8>,
        private: bool,
        /// '?' '>' '=' 等の先頭マーカー（privateとは別に保持）。
        marker: u8,
        intermediate: Vec<u8>,
    },
    Osc {
        buf: Vec<u8>,
        /// 直前が ESC（ST候補）。
        esc: bool,
    },
    /// DCS / APC / PM / SOS 文字列。ST（ESC \）か BEL まで読み飛ばす。
    /// DCS の中身は DECRQSS 応答のため上限付きで保持する。
    StringSeq {
        kind: u8,
        buf: Vec<u8>,
        esc: bool,
    },
}

/// ターミナルエミュレーション本体。
pub struct Terminal {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<Cell>>,
    /// grid各行が前行からの折り返し継続か（リフロー・コピー用）。
    wrapped: Vec<bool>,
    scrollback: VecDeque<Vec<Cell>>,
    scrollback_wrapped: VecDeque<bool>,
    scrollback_limit: usize,
    /// スクロールバックへ送り出した行の累計（上限で古い行が
    /// 捨てられても増え続ける。UIが表示位置のずれを補正する用）。
    total_scrolled: u64,
    alt: Option<SavedScreen>,
    cursor_col: usize,
    cursor_row: usize,
    cursor_visible: bool,
    saved_cursor: Option<SavedCursor>,
    pen: Pen,
    scroll_top: usize,
    scroll_bottom: usize,
    wrap_pending: bool,
    autowrap: bool,
    insert_mode: bool,
    origin_mode: bool,
    application_cursor_keys: bool,
    application_keypad: bool,
    bracketed_paste: bool,
    mouse_mode: MouseMode,
    mouse_utf8: bool,
    mouse_sgr: bool,
    mouse_urxvt: bool,
    alternate_scroll: bool,
    focus_reporting: bool,
    /// 同期出力（?2026）。UIは true の間、再描画を遅らせてよい。
    synchronized_output: bool,
    /// 左右マージン（DECLRMM）。None=全幅。
    margin_left: Option<usize>,
    margin_right: Option<usize>,
    margins_enabled: bool,
    cursor_shape: CursorShape,
    cursor_blinking: bool,
    charsets: [Charset; 4],
    /// 現在GLへ呼び出している文字集合（SI=0 / SO=1）。
    gl: usize,
    /// SS2/SS3 の単発呼び出し。
    single_shift: Option<usize>,
    /// 直前に印字した文字とその位置（REP・結合文字の付着先）。
    last_printed: Option<char>,
    last_cell: Option<(usize, usize)>,
    tab_stops: Vec<bool>,
    title: Option<String>,
    /// OSC 7 で通知された作業ディレクトリ。
    cwd: Option<String>,
    /// OSC 8 ハイパーリンク表（ID-1 が添字）。
    hyperlinks: Vec<String>,
    /// OSC 52 で設定要求されたクリップボード内容（UIが取り出す）。
    clipboard: Option<String>,
    /// OSC 52 の問い合わせに応答するための現在値（UIが設定する）。
    clipboard_for_query: Option<String>,
    /// OSC 4 で上書きされたパレット。
    palette: [Option<(u8, u8, u8)>; 256],
    default_fg: Option<(u8, u8, u8)>,
    default_bg: Option<(u8, u8, u8)>,
    /// Kittyキーボードフラグのスタック。
    keyboard_flags: Vec<u32>,
    bell_pending: bool,
    /// DSR/DA等への応答バイト。UIがPTYへ書き戻す。
    responses: Vec<u8>,
    state: ParserState,
    utf8_buf: Vec<u8>,
    generation: u64,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK_LINES)
    }

    pub fn with_scrollback(cols: usize, rows: usize, scrollback_limit: usize) -> Self {
        let cols = cols.clamp(1, MAX_COLS);
        let rows = rows.clamp(1, MAX_ROWS);
        Terminal {
            cols,
            rows,
            grid: vec![vec![Cell::default(); cols]; rows],
            wrapped: vec![false; rows],
            scrollback: VecDeque::new(),
            scrollback_wrapped: VecDeque::new(),
            scrollback_limit,
            total_scrolled: 0,
            alt: None,
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            saved_cursor: None,
            pen: Pen::default(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            wrap_pending: false,
            autowrap: true,
            insert_mode: false,
            origin_mode: false,
            application_cursor_keys: false,
            application_keypad: false,
            bracketed_paste: false,
            mouse_mode: MouseMode::Off,
            mouse_utf8: false,
            mouse_sgr: false,
            mouse_urxvt: false,
            alternate_scroll: false,
            focus_reporting: false,
            synchronized_output: false,
            margin_left: None,
            margin_right: None,
            margins_enabled: false,
            cursor_shape: CursorShape::Block,
            cursor_blinking: true,
            charsets: [Charset::Ascii; 4],
            gl: 0,
            single_shift: None,
            last_printed: None,
            last_cell: None,
            tab_stops: default_tab_stops(cols),
            title: None,
            cwd: None,
            hyperlinks: Vec::new(),
            clipboard: None,
            clipboard_for_query: None,
            palette: [None; 256],
            default_fg: None,
            default_bg: None,
            keyboard_flags: Vec::new(),
            bell_pending: false,
            responses: Vec::new(),
            state: ParserState::Ground,
            utf8_buf: Vec::new(),
            generation: 0,
        }
    }

    // ---- 参照系API（UI描画用） ----

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// カーソル位置（列, 行）。どちらも0始まりで画面内。
    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_col, self.cursor_row)
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt.is_some()
    }

    /// OSC 0/1/2 で設定されたタイトル。
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// feed/resize のたびに増える世代番号。再描画要否の判定に。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// セル取得。範囲外は None。
    pub fn cell(&self, col: usize, row: usize) -> Option<&Cell> {
        self.grid.get(row)?.get(col)
    }

    /// 画面の1行。範囲外は None。
    pub fn row(&self, row: usize) -> Option<&[Cell]> {
        self.grid.get(row).map(|r| r.as_slice())
    }

    /// 画面全体（rows行 × colsセル）。
    pub fn screen(&self) -> &[Vec<Cell>] {
        &self.grid
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn scrollback_limit(&self) -> usize {
        self.scrollback_limit
    }

    /// スクロールバックへ送り出した行の累計。上限到達後は
    /// `scrollback_len` が増えなくてもこちらは増えるため、
    /// スクロール表示中のUIは差分で表示位置を補正できる。
    pub fn total_scrolled(&self) -> u64 {
        self.total_scrolled
    }

    /// スクロールバックの1行（0=最も古い行）。
    pub fn scrollback_row(&self, index: usize) -> Option<&[Cell]> {
        self.scrollback.get(index).map(|r| r.as_slice())
    }

    /// スクロールバック＋画面を通した行数。
    pub fn total_rows(&self) -> usize {
        self.scrollback.len() + self.rows
    }

    /// スクロールバック＋画面を通した行取得（0=最も古い行）。
    /// UIのスクロール表示はこれを使うと楽。
    pub fn line(&self, index: usize) -> Option<&[Cell]> {
        if index < self.scrollback.len() {
            self.scrollback_row(index)
        } else {
            self.row(index - self.scrollback.len())
        }
    }

    /// 1行を文字列化（継続セルは飛ばし、末尾空白は落とす）。
    pub fn row_text(&self, row: usize) -> String {
        self.row(row).map(cells_to_text).unwrap_or_default()
    }

    /// スクロールバック＋画面を通した行の文字列化。
    pub fn line_text(&self, index: usize) -> String {
        self.line(index).map(cells_to_text).unwrap_or_default()
    }

    /// 画面全体を改行区切り文字列化（末尾の空行は落とす）。テスト・コピー用。
    pub fn screen_text(&self) -> String {
        let mut lines: Vec<String> = (0..self.rows).map(|r| self.row_text(r)).collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// アプリケーションカーソルキーモード（?1）。UIのキー送信で
    /// 矢印キーを ESC O A 形式にするかどうかの判定に使う。
    pub fn application_cursor_keys(&self) -> bool {
        self.application_cursor_keys
    }

    /// ブラケットペースト（?2004）。貼り付けを ESC[200~ ... ESC[201~ で包むか。
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    /// マウスレポート（?9/1000/1002/1003 のいずれか有効）。
    pub fn mouse_reporting(&self) -> bool {
        self.mouse_mode != MouseMode::Off
    }

    pub fn mouse_mode(&self) -> MouseMode {
        self.mouse_mode
    }

    pub fn mouse_encoding(&self) -> MouseEncoding {
        // 複数有効な場合は優先順位で決める（1006を切っても
        // 1005が残っていればUTF-8形式に戻る）。
        if self.mouse_sgr {
            MouseEncoding::Sgr
        } else if self.mouse_urxvt {
            MouseEncoding::Urxvt
        } else if self.mouse_utf8 {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Legacy
        }
    }

    /// 代替画面でのホイール→矢印キー変換（?1007）。
    pub fn alternate_scroll(&self) -> bool {
        self.alternate_scroll
    }

    /// フォーカスレポート（?1004）。
    pub fn focus_reporting(&self) -> bool {
        self.focus_reporting
    }

    /// 同期出力（?2026）。true の間は画面が途中状態なので、
    /// UIは再描画を少し遅らせるとちらつきを抑えられる。
    pub fn synchronized_output(&self) -> bool {
        self.synchronized_output
    }

    pub fn application_keypad(&self) -> bool {
        self.application_keypad
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape
    }

    pub fn cursor_blinking(&self) -> bool {
        self.cursor_blinking
    }

    /// OSC 7 で通知された作業ディレクトリ。
    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// OSC 8 ハイパーリンクID（セルの `hyperlink`）→ URI。
    pub fn hyperlink_uri(&self, id: u32) -> Option<&str> {
        if id == 0 {
            return None;
        }
        self.hyperlinks.get((id - 1) as usize).map(|s| s.as_str())
    }

    /// OSC 52 でアプリから設定要求されたクリップボード内容を取り出す。
    /// UIはこれを実際のクリップボードへ反映すること。
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// OSC 52 の問い合わせ（`OSC 52 ; c ; ?`）に応答する現在値を
    /// UI側から渡しておく。未設定なら空として応答する。
    pub fn set_clipboard_for_query(&mut self, text: Option<String>) {
        self.clipboard_for_query = text;
    }

    /// OSC 4 で上書きされたパレット色（なければ None）。
    pub fn palette_color(&self, index: u8) -> Option<(u8, u8, u8)> {
        self.palette[index as usize]
    }

    /// 色をRGBへ解決する（OSC 4/10/11 の上書きを反映）。
    /// `Default` は前景/背景どちらとして使うかで `is_fg` を指定する。
    pub fn resolve_color(&self, color: Color, is_fg: bool, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
        match color {
            Color::Default => {
                if is_fg {
                    self.default_fg.unwrap_or(fallback)
                } else {
                    self.default_bg.unwrap_or(fallback)
                }
            }
            Color::Indexed(n) => self.palette[n as usize].unwrap_or_else(|| indexed_to_rgb(n)),
            Color::Rgb(r, g, b) => (r, g, b),
        }
    }

    /// UIテーマの既定前景/背景色を伝える（OSC 10/11 の問い合わせ応答用）。
    pub fn set_default_colors(&mut self, fg: Option<(u8, u8, u8)>, bg: Option<(u8, u8, u8)>) {
        self.default_fg = fg;
        self.default_bg = bg;
    }

    /// Kittyキーボードプロトコルの現在フラグ（0=無効）。
    pub fn keyboard_flags(&self) -> u32 {
        self.keyboard_flags.last().copied().unwrap_or(0)
    }

    /// その行が前行からの折り返し継続か（スクロールバック＋画面の通し番号）。
    /// コピー時に改行を入れるかどうかの判定に使う。
    pub fn line_wrapped(&self, index: usize) -> bool {
        if index < self.scrollback_wrapped.len() {
            self.scrollback_wrapped[index]
        } else {
            self.wrapped
                .get(index - self.scrollback_wrapped.len())
                .copied()
                .unwrap_or(false)
        }
    }

    /// 通し行範囲をコピー用テキストにする。折り返し継続行の前には
    /// 改行を入れない。
    pub fn copy_text(&self, start_line: usize, end_line: usize) -> String {
        let mut out = String::new();
        for index in start_line..=end_line.min(self.total_rows().saturating_sub(1)) {
            if index > start_line && !self.line_wrapped(index) {
                out.push('\n');
            }
            out.push_str(&self.line_text(index));
        }
        out
    }

    /// マウスイベントを現在のモード/エンコーディングでレポート化する。
    /// レポート対象でなければ None。返ったバイトはPTYへ書き込む。
    pub fn encode_mouse_event(&self, event: MouseEvent) -> Option<Vec<u8>> {
        if self.mouse_mode == MouseMode::Off {
            return None;
        }
        let wheel = matches!(
            event.button,
            MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight
        );
        if wheel && !event.pressed {
            return None;
        }
        match self.mouse_mode {
            MouseMode::Off => return None,
            MouseMode::X10 => {
                if !event.pressed || event.motion {
                    return None;
                }
            }
            MouseMode::Normal => {
                if event.motion {
                    return None;
                }
            }
            MouseMode::ButtonEvent => {
                if event.motion && event.button == MouseButton::None {
                    return None;
                }
            }
            MouseMode::AnyEvent => {}
        }
        let mut code: u32 = match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::None => 3,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
            MouseButton::WheelLeft => 66,
            MouseButton::WheelRight => 67,
        };
        if self.mouse_mode != MouseMode::X10 {
            if event.shift {
                code += 4;
            }
            if event.alt {
                code += 8;
            }
            if event.ctrl {
                code += 16;
            }
            if event.motion {
                code += 32;
            }
        }
        let x = event.col + 1;
        let y = event.row + 1;
        match self.mouse_encoding() {
            MouseEncoding::Sgr => {
                let final_byte = if event.pressed { 'M' } else { 'm' };
                // 離上時はボタン番号をそのまま伝える（SGR形式の利点）。
                Some(format!("\x1b[<{code};{x};{y}{final_byte}").into_bytes())
            }
            MouseEncoding::Urxvt => {
                let code = if event.pressed { code } else { 3 + (code & 28) };
                Some(format!("\x1b[{};{x};{y}M", code + 32).into_bytes())
            }
            MouseEncoding::Legacy | MouseEncoding::Utf8 => {
                let code = if event.pressed { code } else { 3 + (code & 28) };
                let mut out = vec![0x1b, b'[', b'M'];
                let push_coord = |out: &mut Vec<u8>, value: usize| {
                    if self.mouse_encoding() == MouseEncoding::Utf8 {
                        // 座標+32をUTF-8で送る（?1005）。
                        let mut buf = [0u8; 4];
                        let s = char::from_u32((value + 32) as u32)
                            .unwrap_or('\u{fffd}')
                            .encode_utf8(&mut buf);
                        out.extend_from_slice(s.as_bytes());
                    } else {
                        out.push((value + 32).min(255) as u8);
                    }
                };
                push_coord(&mut out, code as usize);
                push_coord(&mut out, x);
                push_coord(&mut out, y);
                Some(out)
            }
        }
    }

    /// フォーカス変化をレポート化する（?1004 有効時のみ）。
    pub fn encode_focus_event(&self, focused: bool) -> Option<Vec<u8>> {
        if self.focus_reporting {
            Some(if focused {
                b"\x1b[I".to_vec()
            } else {
                b"\x1b[O".to_vec()
            })
        } else {
            None
        }
    }

    /// 貼り付けテキストを送信用に整える。ブラケットペースト有効時は
    /// マーカーで包み、本文中の終了マーカーは取り除く。
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        if !self.bracketed_paste {
            return text.as_bytes().to_vec();
        }
        let sanitized = text.replace("\x1b[201~", "");
        format!("\x1b[200~{sanitized}\x1b[201~").into_bytes()
    }

    /// ベルが鳴っていたら true を返してフラグを下ろす。
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell_pending)
    }

    /// DSR（カーソル位置問い合わせ）等への応答バイトを取り出す。
    /// UIはこれをPTYへ書き戻すこと。無ければ空。
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.scrollback_wrapped.clear();
        self.generation += 1;
    }

    pub fn set_scrollback_limit(&mut self, limit: usize) {
        self.scrollback_limit = limit;
        self.trim_scrollback();
    }

    // ---- 入力 ----

    /// PTY出力を流し込む。エスケープシーケンスやUTF-8文字が
    /// チャンク境界で割れていても状態を保持して継続できる。
    pub fn feed(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        self.generation += 1;
        for &byte in data {
            self.feed_byte(byte);
        }
    }

    /// グリッドをリサイズする。
    ///
    /// 列数が変わるときは折り返し行を論理行へ戻して新しい幅で
    /// 折り返し直す（リフロー）ので、狭めても内容は切り捨てられず、
    /// 広げれば元の行に戻る。行が減れば上側をスクロールバックへ、
    /// 増えればスクロールバックから戻す。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.clamp(1, MAX_COLS);
        let rows = rows.clamp(1, MAX_ROWS);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.generation += 1;
        let old_rows = self.rows;
        let was_full_scroll_region = self.scroll_top == 0 && self.scroll_bottom == old_rows - 1;

        if cols != self.cols {
            // タブストップはカスタム分を保持して伸縮する。
            let old_tab_stops = std::mem::replace(&mut self.tab_stops, default_tab_stops(cols));
            for (i, stop) in old_tab_stops.into_iter().enumerate().take(cols) {
                self.tab_stops[i] = stop;
            }
            if self.alt.is_some() {
                // 現在の代替画面は単体でリフロー（履歴には入れない）。
                let alt_rows: Vec<(Vec<Cell>, bool)> = std::mem::take(&mut self.grid)
                    .into_iter()
                    .zip(std::mem::take(&mut self.wrapped))
                    .collect();
                let (lines, cursor_line, cursor_col) =
                    reflow_lines(alt_rows, (self.cursor_row, self.cursor_col), cols);
                let start = lines.len().saturating_sub(old_rows);
                let mut grid: Vec<Vec<Cell>> = Vec::new();
                let mut wrapped: Vec<bool> = Vec::new();
                for (line, wrap) in lines.into_iter().skip(start) {
                    grid.push(line);
                    wrapped.push(wrap);
                }
                while grid.len() < old_rows {
                    grid.push(vec![Cell::default(); cols]);
                    wrapped.push(false);
                }
                self.grid = grid;
                self.wrapped = wrapped;
                self.cursor_row = cursor_line.saturating_sub(start).min(old_rows - 1);
                self.cursor_col = cursor_col.min(cols - 1);

                // 退避中の主画面はスクロールバックと一緒にリフロー。
                if let Some(mut alt) = self.alt.take() {
                    let mut main_rows: Vec<(Vec<Cell>, bool)> =
                        std::mem::take(&mut self.scrollback)
                            .into_iter()
                            .zip(std::mem::take(&mut self.scrollback_wrapped))
                            .collect();
                    let scrollback_before = main_rows.len();
                    main_rows.extend(
                        std::mem::take(&mut alt.grid)
                            .into_iter()
                            .zip(std::mem::take(&mut alt.wrapped)),
                    );
                    let (lines, cursor_line, cursor_col) = reflow_lines(
                        main_rows,
                        (scrollback_before + alt.cursor.row, alt.cursor.col),
                        cols,
                    );
                    let (scrollback, grid, wrapped, cursor_row) =
                        split_scrollback(lines, old_rows, cursor_line);
                    self.scrollback = scrollback.0;
                    self.scrollback_wrapped = scrollback.1;
                    alt.grid = grid;
                    alt.wrapped = wrapped;
                    alt.cursor.row = cursor_row;
                    alt.cursor.col = cursor_col.min(cols - 1);
                    self.alt = Some(alt);
                    self.trim_scrollback();
                }
            } else {
                let scrollback_before = self.scrollback.len();
                let mut all_rows: Vec<(Vec<Cell>, bool)> = std::mem::take(&mut self.scrollback)
                    .into_iter()
                    .zip(std::mem::take(&mut self.scrollback_wrapped))
                    .collect();
                all_rows.extend(
                    std::mem::take(&mut self.grid)
                        .into_iter()
                        .zip(std::mem::take(&mut self.wrapped)),
                );
                let (lines, cursor_line, cursor_col) = reflow_lines(
                    all_rows,
                    (scrollback_before + self.cursor_row, self.cursor_col),
                    cols,
                );
                let (scrollback, grid, wrapped, cursor_row) =
                    split_scrollback(lines, old_rows, cursor_line);
                let scrollback_after = scrollback.0.len();
                self.scrollback = scrollback.0;
                self.scrollback_wrapped = scrollback.1;
                self.grid = grid;
                self.wrapped = wrapped;
                self.cursor_row = cursor_row;
                self.cursor_col = cursor_col.min(cols - 1);
                if scrollback_after > scrollback_before {
                    self.total_scrolled += (scrollback_after - scrollback_before) as u64;
                }
                self.trim_scrollback();
            }
            self.cols = cols;
            // マージンは新しい幅に収まらなければ解除する。
            if self.margin_right.is_some_and(|r| r >= cols)
                || self.margin_left.is_some_and(|l| l >= cols)
            {
                self.margin_left = None;
                self.margin_right = None;
            }
        }

        if rows < old_rows {
            let mut excess = old_rows - rows;
            // カーソルより下の空行は先に落とす（内容を押し出さない）。
            while excess > 0
                && self.grid.len() > rows
                && self.grid.len() - 1 > self.cursor_row
                && self
                    .grid
                    .last()
                    .is_some_and(|row| row.iter().all(|c| c.is_blank()))
            {
                self.grid.pop();
                self.wrapped.pop();
                excess -= 1;
            }
            // カーソル行を画面内に残すため上側を送り出す
            let push = excess.min(self.cursor_row);
            if self.alt.is_none() {
                let drained: Vec<Vec<Cell>> = self.grid.drain(..push).collect();
                let drained_wrapped: Vec<bool> = self.wrapped.drain(..push).collect();
                for (row, wrap) in drained.into_iter().zip(drained_wrapped) {
                    self.push_scrollback(row, wrap);
                }
            } else {
                self.grid.drain(..push);
                self.wrapped.drain(..push);
            }
            self.cursor_row -= push;
            self.grid.truncate(rows);
            self.wrapped.truncate(rows);
            while self.grid.len() < rows {
                self.grid.push(vec![Cell::default(); self.cols]);
                self.wrapped.push(false);
            }
        } else if rows > old_rows {
            let mut need = rows - old_rows;
            // スクロールバック末尾から行を画面上部へ戻す（主画面のみ）
            if self.alt.is_none() {
                let take = need.min(self.scrollback.len());
                let mut restored: Vec<Vec<Cell>> = Vec::with_capacity(take);
                let mut restored_wrapped: Vec<bool> = Vec::with_capacity(take);
                for _ in 0..take {
                    if let Some(row) = self.scrollback.pop_back() {
                        restored.push(row);
                    }
                    if let Some(wrap) = self.scrollback_wrapped.pop_back() {
                        restored_wrapped.push(wrap);
                    }
                }
                restored.reverse();
                restored_wrapped.reverse();
                let restored_len = restored.len();
                restored.append(&mut self.grid);
                self.grid = restored;
                restored_wrapped.append(&mut self.wrapped);
                self.wrapped = restored_wrapped;
                self.cursor_row += restored_len;
                need -= restored_len;
            }
            for _ in 0..need {
                self.grid.push(vec![Cell::default(); self.cols]);
                self.wrapped.push(false);
            }
        }
        self.rows = rows;
        self.cursor_col = self.cursor_col.min(self.cols - 1);
        self.cursor_row = self.cursor_row.min(self.rows - 1);
        if was_full_scroll_region {
            self.scroll_top = 0;
            self.scroll_bottom = rows - 1;
        } else {
            self.scroll_top = self.scroll_top.min(rows - 1);
            self.scroll_bottom = self.scroll_bottom.min(rows - 1);
            if self.scroll_bottom <= self.scroll_top {
                self.scroll_top = 0;
                self.scroll_bottom = rows - 1;
            }
        }
        self.wrap_pending = false;
        self.last_cell = None;
        if let Some(saved) = &mut self.saved_cursor {
            saved.col = saved.col.min(self.cols - 1);
            saved.row = saved.row.min(rows - 1);
        }
        if let Some(mut alt) = self.alt.take() {
            // 退避中の主画面も同じ高さに揃える。減る分は
            // スクロールバックへ逃がして内容を失わない。
            if alt.grid.len() > rows {
                let excess = alt.grid.len() - rows;
                let push = excess.min(alt.cursor.row);
                let drained: Vec<Vec<Cell>> = alt.grid.drain(..push).collect();
                let drained_wrapped: Vec<bool> = alt.wrapped.drain(..push).collect();
                alt.cursor.row -= push;
                for (row, wrap) in drained.into_iter().zip(drained_wrapped) {
                    self.push_scrollback(row, wrap);
                }
                alt.grid.truncate(rows);
                alt.wrapped.truncate(rows);
            }
            while alt.grid.len() < rows {
                alt.grid.push(vec![Cell::default(); self.cols]);
                alt.wrapped.push(false);
            }
            alt.cursor.col = alt.cursor.col.min(self.cols - 1);
            alt.cursor.row = alt.cursor.row.min(rows - 1);
            alt.scroll_top = alt.scroll_top.min(rows - 1);
            alt.scroll_bottom = alt.scroll_bottom.min(rows - 1);
            if alt.scroll_bottom <= alt.scroll_top {
                alt.scroll_top = 0;
                alt.scroll_bottom = rows - 1;
            }
            self.alt = Some(alt);
        }
    }

    /// 画面・スクロールバック・モードを初期化（RIS相当）。
    pub fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let limit = self.scrollback_limit;
        let generation = self.generation;
        let total_scrolled = self.total_scrolled;
        // UIが渡した値はRISでも保持する。
        let clipboard_for_query = self.clipboard_for_query.take();
        let default_fg = self.default_fg;
        let default_bg = self.default_bg;
        *self = Terminal::with_scrollback(cols, rows, limit);
        self.generation = generation + 1;
        self.total_scrolled = total_scrolled;
        self.clipboard_for_query = clipboard_for_query;
        self.default_fg = default_fg;
        self.default_bg = default_bg;
    }

    // ---- パーサ内部 ----

    fn feed_byte(&mut self, byte: u8) {
        match std::mem::replace(&mut self.state, ParserState::Ground) {
            ParserState::Ground => self.ground_byte(byte),
            ParserState::Esc => self.esc_byte(byte),
            ParserState::Charset { slot } => {
                self.charsets[slot.min(3)] = match byte {
                    b'0' => Charset::DecGraphics,
                    b'B' => Charset::Ascii,
                    _ => Charset::Other,
                };
            }
            ParserState::IgnoreOne => {}
            ParserState::EscHash => {
                if byte == b'8' {
                    // DECALN: 画面を 'E' で埋める
                    for row in self.grid.iter_mut() {
                        for cell in row.iter_mut() {
                            *cell = Cell {
                                ch: 'E',
                                ..Cell::default()
                            };
                        }
                    }
                    self.wrapped.iter_mut().for_each(|w| *w = false);
                }
            }
            ParserState::Csi {
                mut params,
                private,
                marker,
                mut intermediate,
            } => {
                match byte {
                    0x40..=0x7e => {
                        self.dispatch_csi(&params, private, marker, &intermediate, byte);
                    }
                    0x20..=0x2f => {
                        if intermediate.len() < 4 {
                            intermediate.push(byte);
                        }
                        self.state = ParserState::Csi {
                            params,
                            private,
                            marker,
                            intermediate,
                        };
                    }
                    b'?' | b'>' | b'=' | b'<' if params.is_empty() && marker == 0 => {
                        self.state = ParserState::Csi {
                            params,
                            private: byte == b'?',
                            marker: byte,
                            intermediate,
                        };
                    }
                    0x30..=0x3f => {
                        if params.len() < MAX_CSI_BYTES {
                            params.push(byte);
                        }
                        self.state = ParserState::Csi {
                            params,
                            private,
                            marker,
                            intermediate,
                        };
                    }
                    0x1b => self.state = ParserState::Esc,
                    _ => {
                        // 制御文字はシーケンス中でも実行する
                        self.state = ParserState::Csi {
                            params,
                            private,
                            marker,
                            intermediate,
                        };
                        self.control_char(byte);
                    }
                }
            }
            ParserState::Osc { mut buf, esc } => {
                if esc {
                    if byte == b'\\' {
                        self.dispatch_osc(&buf);
                    } else {
                        // STではなかった。OSCを打ち切ってESCとして再解釈
                        self.dispatch_osc(&buf);
                        self.esc_byte(byte);
                    }
                } else if byte == 0x07 {
                    self.dispatch_osc(&buf);
                } else if byte == 0x1b {
                    self.state = ParserState::Osc { buf, esc: true };
                } else {
                    if buf.len() < MAX_OSC_BYTES {
                        buf.push(byte);
                    }
                    self.state = ParserState::Osc { buf, esc: false };
                }
            }
            ParserState::StringSeq { kind, mut buf, esc } => {
                if esc {
                    if byte == b'\\' {
                        self.dispatch_string_seq(kind, &buf);
                    } else {
                        self.dispatch_string_seq(kind, &buf);
                        self.esc_byte(byte);
                    }
                } else if byte == 0x07 {
                    // BEL終端（APC等でも一応受ける）
                    self.dispatch_string_seq(kind, &buf);
                } else if byte == 0x1b {
                    self.state = ParserState::StringSeq {
                        kind,
                        buf,
                        esc: true,
                    };
                } else {
                    // DCSの中身だけ上限付きで保持（DECRQSS応答用。
                    // Sixel/Kitty graphics等の大きな中身は捨てる）。
                    if kind == b'P' && buf.len() < 1024 {
                        buf.push(byte);
                    }
                    self.state = ParserState::StringSeq {
                        kind,
                        buf,
                        esc: false,
                    };
                }
            }
        }
    }

    fn ground_byte(&mut self, byte: u8) {
        if byte >= 0x80 {
            self.utf8_buf.push(byte);
            self.flush_utf8(false);
            return;
        }
        if !self.utf8_buf.is_empty() {
            // マルチバイト文字の途中でASCII（ESC等）が来た。
            // 途切れた分は置換文字にして、ASCII側は通常処理へ回す
            // （バッファへ混ぜると ESC [ がそのまま印字されてしまう）。
            self.utf8_buf.clear();
            self.print_char('\u{fffd}');
        }
        match byte {
            0x1b => self.state = ParserState::Esc,
            0x00..=0x1f | 0x7f => self.control_char(byte),
            _ => self.print_char(byte as char),
        }
    }

    /// utf8_buf の先頭から確定した文字を印字する。
    fn flush_utf8(&mut self, _force: bool) {
        loop {
            if self.utf8_buf.is_empty() {
                return;
            }
            match std::str::from_utf8(&self.utf8_buf) {
                Ok(s) => {
                    let chars: Vec<char> = s.chars().collect();
                    self.utf8_buf.clear();
                    for ch in chars {
                        self.print_char(ch);
                    }
                    return;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        let s = std::str::from_utf8(&self.utf8_buf[..valid])
                            .unwrap_or("")
                            .to_string();
                        self.utf8_buf.drain(..valid);
                        for ch in s.chars() {
                            self.print_char(ch);
                        }
                        continue;
                    }
                    match e.error_len() {
                        Some(len) => {
                            // 不正バイト列は置換文字1つにして読み飛ばす
                            self.utf8_buf.drain(..len.min(self.utf8_buf.len()));
                            self.print_char('\u{fffd}');
                        }
                        None => return, // 続きを待つ
                    }
                }
            }
        }
    }

    fn control_char(&mut self, byte: u8) {
        match byte {
            0x07 => self.bell_pending = true,
            0x08 => {
                // BS
                self.wrap_pending = false;
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
            0x09 => self.tab_forward(1),
            0x0a..=0x0c => self.line_feed(),
            0x0d => {
                self.wrap_pending = false;
                self.cursor_col = self.left_margin();
            }
            0x0e => self.gl = 1, // SO: G1をGLへ
            0x0f => self.gl = 0, // SI: G0をGLへ
            _ => {}
        }
    }

    fn esc_byte(&mut self, byte: u8) {
        match byte {
            b'[' => {
                self.state = ParserState::Csi {
                    params: Vec::new(),
                    private: false,
                    marker: 0,
                    intermediate: Vec::new(),
                };
            }
            b']' => {
                self.state = ParserState::Osc {
                    buf: Vec::new(),
                    esc: false,
                };
            }
            b'P' | b'X' | b'^' | b'_' => {
                self.state = ParserState::StringSeq {
                    kind: byte,
                    buf: Vec::new(),
                    esc: false,
                };
            }
            b'(' => self.state = ParserState::Charset { slot: 0 },
            b')' => self.state = ParserState::Charset { slot: 1 },
            b'*' => self.state = ParserState::Charset { slot: 2 },
            b'+' => self.state = ParserState::Charset { slot: 3 },
            b'-' | b'.' | b'/' => {
                self.state = ParserState::IgnoreOne;
            }
            b'N' => self.single_shift = Some(2), // SS2
            b'O' => self.single_shift = Some(3), // SS3
            b'%' => {
                // ESC % G 等（UTF-8指定）。次の1バイトを読み飛ばす。
                self.state = ParserState::IgnoreOne;
            }
            b'#' => self.state = ParserState::EscHash,
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.line_feed(), // IND
            b'E' => {
                // NEL
                self.cursor_col = self.left_margin();
                self.line_feed();
            }
            b'H' => {
                // HTS
                if self.cursor_col < self.tab_stops.len() {
                    self.tab_stops[self.cursor_col] = true;
                }
            }
            b'M' => self.reverse_index(),            // RI
            b'c' => self.reset(),                    // RIS
            b'=' => self.application_keypad = true,  // DECKPAM
            b'>' => self.application_keypad = false, // DECKPNM
            b'\\' => {}                              // ST単独
            _ => {}
        }
    }

    /// 応答バイトを上限付きで積む。超える分は応答ごと捨てる
    /// （途中で切れた応答を送らない）。
    fn push_response(&mut self, bytes: &[u8]) {
        if self.responses.len().saturating_add(bytes.len()) <= MAX_RESPONSE_BYTES {
            self.responses.extend_from_slice(bytes);
        }
    }

    fn dispatch_osc(&mut self, buf: &[u8]) {
        let text = String::from_utf8_lossy(buf);
        let mut parts = text.splitn(2, ';');
        let code = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        match code {
            "0" | "1" | "2" => {
                let title: String = rest.chars().take(MAX_TITLE_CHARS).collect();
                self.title = if title.is_empty() { None } else { Some(title) };
            }
            "4" => {
                // パレット設定/問い合わせ: OSC 4 ; n ; spec [; n ; spec...]
                let fields: Vec<&str> = rest.split(';').collect();
                let mut i = 0;
                while i + 1 < fields.len() {
                    if let Ok(n) = fields[i].parse::<usize>() {
                        if n < 256 {
                            if fields[i + 1] == "?" {
                                let (r, g, b) =
                                    self.palette[n].unwrap_or_else(|| indexed_to_rgb(n as u8));
                                let resp = format!(
                                    "\x1b]4;{n};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x07"
                                );
                                self.push_response(resp.as_bytes());
                            } else if let Some(rgb) = parse_color_spec(fields[i + 1]) {
                                self.palette[n] = Some(rgb);
                            }
                        }
                    }
                    i += 2;
                }
            }
            "7" => {
                // 作業ディレクトリ通知: OSC 7 ; file://host/path
                if let Some(path) = parse_osc7(rest) {
                    self.cwd = Some(path.chars().take(MAX_TITLE_CHARS).collect());
                }
            }
            "8" => {
                // ハイパーリンク: OSC 8 ; params ; uri（uri空で終了）
                let uri = rest.split_once(';').map(|(_, u)| u).unwrap_or("");
                if uri.is_empty() {
                    self.pen.hyperlink = 0;
                } else {
                    let uri: String = uri.chars().take(8192).collect();
                    self.pen.hyperlink = self.intern_hyperlink(uri);
                }
            }
            "10" | "11" => {
                // 既定前景/背景色の設定/問い合わせ
                let is_fg = code == "10";
                if rest == "?" {
                    let rgb = if is_fg {
                        self.default_fg.unwrap_or((255, 255, 255))
                    } else {
                        self.default_bg.unwrap_or((0, 0, 0))
                    };
                    let (r, g, b) = rgb;
                    let resp =
                        format!("\x1b]{code};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x07");
                    self.push_response(resp.as_bytes());
                } else if let Some(rgb) = parse_color_spec(rest) {
                    if is_fg {
                        self.default_fg = Some(rgb);
                    } else {
                        self.default_bg = Some(rgb);
                    }
                }
            }
            "52" => {
                // クリップボード: OSC 52 ; selection ; base64 | ?
                let data = rest.split_once(';').map(|(_, d)| d).unwrap_or("");
                if data == "?" {
                    let encoded =
                        base64_encode(self.clipboard_for_query.as_deref().unwrap_or("").as_bytes());
                    let resp = format!("\x1b]52;c;{encoded}\x07");
                    self.push_response(resp.as_bytes());
                } else if let Some(bytes) = base64_decode(data) {
                    // 不正なUTF-8は置換してでもUIへ渡す。
                    self.clipboard = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
            }
            "104" => {
                // パレットリセット（番号指定があればその色だけ）
                if rest.is_empty() {
                    self.palette = [None; 256];
                } else {
                    for field in rest.split(';') {
                        if let Ok(n) = field.parse::<usize>()
                            && n < 256
                        {
                            self.palette[n] = None;
                        }
                    }
                }
            }
            "110" => self.default_fg = None,
            "111" => self.default_bg = None,
            _ => {}
        }
    }

    fn intern_hyperlink(&mut self, uri: String) -> u32 {
        if let Some(pos) = self.hyperlinks.iter().position(|u| *u == uri) {
            return (pos + 1) as u32;
        }
        if self.hyperlinks.len() >= MAX_HYPERLINKS {
            // 上限到達時は古い参照を壊さないよう新規リンクを付けない。
            return 0;
        }
        self.hyperlinks.push(uri);
        self.hyperlinks.len() as u32
    }

    /// DCS/APC等の終端処理。DECRQSS（DCS $ q ... ST）だけ応答する。
    fn dispatch_string_seq(&mut self, kind: u8, buf: &[u8]) {
        if kind != b'P' {
            return;
        }
        let text = String::from_utf8_lossy(buf);
        let Some(query) = text.strip_prefix("$q") else {
            return;
        };
        let response = match query {
            // DECSCL（互換レベル）
            "\"p" => Some("\x1bP1$r62;1\"p\x1b\\".to_string()),
            // DECSTBM（スクロール領域）
            "r" => Some(format!(
                "\x1bP1$r{};{}r\x1b\\",
                self.scroll_top + 1,
                self.scroll_bottom + 1
            )),
            // SGR（現在のペンを再現する列）
            "m" => Some(format!("\x1bP1$r{}m\x1b\\", self.sgr_params())),
            // DECSCUSR（カーソル形状）
            " q" => {
                let ps = match (self.cursor_shape, self.cursor_blinking) {
                    (CursorShape::Block, true) => 1,
                    (CursorShape::Block, false) => 2,
                    (CursorShape::Underline, true) => 3,
                    (CursorShape::Underline, false) => 4,
                    (CursorShape::Bar, true) => 5,
                    (CursorShape::Bar, false) => 6,
                };
                Some(format!("\x1bP1$r{ps} q\x1b\\"))
            }
            _ => None,
        };
        if let Some(resp) = response {
            self.push_response(resp.as_bytes());
        }
    }

    fn sgr_params(&self) -> String {
        let mut parts: Vec<String> = vec!["0".to_string()];
        let attrs = self.pen.attrs;
        if attrs.bold {
            parts.push("1".into());
        }
        if attrs.dim {
            parts.push("2".into());
        }
        if attrs.italic {
            parts.push("3".into());
        }
        match attrs.underline_style {
            UnderlineStyle::None => {}
            UnderlineStyle::Single => parts.push("4".into()),
            UnderlineStyle::Double => parts.push("4:2".into()),
            UnderlineStyle::Curly => parts.push("4:3".into()),
            UnderlineStyle::Dotted => parts.push("4:4".into()),
            UnderlineStyle::Dashed => parts.push("4:5".into()),
        }
        if attrs.blink {
            parts.push("5".into());
        }
        if attrs.reverse {
            parts.push("7".into());
        }
        if attrs.hidden {
            parts.push("8".into());
        }
        if attrs.strikethrough {
            parts.push("9".into());
        }
        if attrs.overline {
            parts.push("53".into());
        }
        let color_params = |base: u32, color: Color| -> Option<String> {
            match color {
                Color::Default => None,
                Color::Indexed(n) => Some(format!("{base};5;{n}")),
                Color::Rgb(r, g, b) => Some(format!("{base};2;{r};{g};{b}")),
            }
        };
        if let Some(p) = color_params(38, self.pen.fg) {
            parts.push(p);
        }
        if let Some(p) = color_params(48, self.pen.bg) {
            parts.push(p);
        }
        if let Some(p) = color_params(58, attrs.underline_color) {
            parts.push(p);
        }
        parts.join(";")
    }

    fn dispatch_csi(
        &mut self,
        params_raw: &[u8],
        private: bool,
        marker: u8,
        intermediate: &[u8],
        final_byte: u8,
    ) {
        let params = parse_params(params_raw);
        let p = |i: usize, default: usize| -> usize {
            params
                .get(i)
                .copied()
                .flatten()
                .map(|v| v as usize)
                .filter(|&v| v != 0)
                .unwrap_or(default)
        };
        let p0 = |i: usize| -> usize {
            params
                .get(i)
                .copied()
                .flatten()
                .map(|v| v as usize)
                .unwrap_or(0)
        };
        if private {
            match (intermediate, final_byte) {
                ([], b'h') => self.set_private_modes(&params, true),
                ([], b'l') => self.set_private_modes(&params, false),
                // DECRQM: モード問い合わせ（?2026 同期出力の検出等）
                ([b'$'], b'p') => {
                    for param in &params {
                        if let Some(mode) = param {
                            let value = match self.private_mode_state(*mode) {
                                Some(true) => 1,
                                Some(false) => 2,
                                None => 0,
                            };
                            let resp = format!("\x1b[?{mode};{value}$y");
                            self.push_response(resp.as_bytes());
                        }
                    }
                }
                // 私用DSR
                ([], b'n') => match p0(0) {
                    6 => {
                        let resp =
                            format!("\x1b[?{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                        self.push_response(resp.as_bytes());
                    }
                    15 => self.push_response(b"\x1b[?13n"), // プリンタなし
                    25 => self.push_response(b"\x1b[?20n"), // UDKロック
                    26 => self.push_response(b"\x1b[?27;1n"), // キーボード
                    53 => self.push_response(b"\x1b[?50n"), // ロケータなし
                    _ => {}
                },
                // Kittyキーボード: 現在フラグの問い合わせ
                ([], b'u') => {
                    let resp = format!("\x1b[?{}u", self.keyboard_flags());
                    self.push_response(resp.as_bytes());
                }
                _ => {}
            }
            return;
        }
        if marker == b'>' {
            match final_byte {
                b'c' => self.push_response(b"\x1b[>0;0;0c"), // DA2
                b'q' => self.push_response(b"\x1bP>|SagamiCode\x1b\\"), // XTVERSION
                // Kittyキーボード: フラグをpush
                b'u' => {
                    if self.keyboard_flags.len() < 16 {
                        self.keyboard_flags.push(p0(0) as u32);
                    }
                }
                _ => {}
            }
            return;
        }
        if marker == b'<' {
            if final_byte == b'u' {
                // Kittyキーボード: フラグをpop（指定数だけ）
                for _ in 0..p(0, 1).min(16) {
                    self.keyboard_flags.pop();
                }
            }
            return;
        }
        if marker == b'=' {
            if final_byte == b'u' {
                // Kittyキーボード: フラグ設定（mode 1=置換 2=OR 3=AND NOT）
                let flags = p0(0) as u32;
                let current = self.keyboard_flags();
                let next = match p(1, 1) {
                    2 => current | flags,
                    3 => current & !flags,
                    _ => flags,
                };
                if let Some(top) = self.keyboard_flags.last_mut() {
                    *top = next;
                } else {
                    self.keyboard_flags.push(next);
                }
            }
            return;
        }
        if marker != 0 {
            return;
        }
        if !intermediate.is_empty() {
            match (intermediate, final_byte) {
                // DECSCUSR: カーソル形状
                ([b' '], b'q') => {
                    let (shape, blinking) = match p0(0) {
                        0 | 1 => (CursorShape::Block, true),
                        2 => (CursorShape::Block, false),
                        3 => (CursorShape::Underline, true),
                        4 => (CursorShape::Underline, false),
                        5 => (CursorShape::Bar, true),
                        6 => (CursorShape::Bar, false),
                        _ => return,
                    };
                    self.cursor_shape = shape;
                    self.cursor_blinking = blinking;
                }
                // DECRQM（ANSIモード）
                ([b'$'], b'p') => {
                    for param in &params {
                        if let Some(mode) = param {
                            let value = match mode {
                                4 => {
                                    if self.insert_mode {
                                        1
                                    } else {
                                        2
                                    }
                                }
                                20 => 2,
                                _ => 0,
                            };
                            let resp = format!("\x1b[{mode};{value}$y");
                            self.push_response(resp.as_bytes());
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        // カーソル移動量は画面サイズで頭打ちにする（暴走防止）。
        let dx = p(0, 1).min(self.cols) as isize;
        let dy = p(0, 1).min(self.rows) as isize;
        match final_byte {
            b'A' => self.move_cursor(0, -dy),       // CUU
            b'B' | b'e' => self.move_cursor(0, dy), // CUD / VPR
            b'C' | b'a' => self.move_cursor(dx, 0), // CUF / HPR
            b'D' => self.move_cursor(-dx, 0),       // CUB
            b'E' => {
                // CNL
                self.cursor_col = self.left_margin();
                self.move_cursor(0, dy);
            }
            b'F' => {
                // CPL
                self.cursor_col = self.left_margin();
                self.move_cursor(0, -dy);
            }
            b'G' | b'`' => {
                // CHA / HPA（マージン有効時は左マージン基準）
                self.wrap_pending = false;
                let col = self.left_margin() + p(0, 1).saturating_sub(1);
                self.cursor_col = col.min(self.right_margin());
            }
            b'H' | b'f' => {
                // CUP / HVP
                self.set_cursor(p(1, 1) - 1, p(0, 1) - 1);
            }
            b'I' => self.tab_forward(p(0, 1)),      // CHT
            b'J' => self.erase_display(p0(0)),      // ED
            b'K' => self.erase_line(p0(0)),         // EL
            b'L' => self.insert_lines(p(0, 1)),     // IL
            b'M' => self.delete_lines(p(0, 1)),     // DL
            b'P' => self.delete_chars(p(0, 1)),     // DCH
            b'S' => self.scroll_up(p(0, 1)),        // SU
            b'T' => self.scroll_down(p(0, 1)),      // SD
            b'X' => self.erase_chars(p(0, 1)),      // ECH
            b'Z' => self.tab_backward(p(0, 1)),     // CBT
            b'b' => self.repeat_last_char(p(0, 1)), // REP
            b'c' => {
                // DA1: VT220相当（カラー対応）として応答
                self.push_response(b"\x1b[?62;22c");
            }
            b'd' => {
                // VPA
                self.wrap_pending = false;
                let row = p(0, 1) - 1;
                self.cursor_row = if self.origin_mode {
                    (self.scroll_top + row).min(self.scroll_bottom)
                } else {
                    row.min(self.rows - 1)
                };
            }
            b'g' => {
                // TBC
                match p0(0) {
                    0 => {
                        if self.cursor_col < self.tab_stops.len() {
                            self.tab_stops[self.cursor_col] = false;
                        }
                    }
                    3 => self.tab_stops.iter_mut().for_each(|t| *t = false),
                    _ => {}
                }
            }
            b'h' => self.set_modes(&params, true),
            b'l' => self.set_modes(&params, false),
            b'm' => self.apply_sgr(params_raw),
            b'n' => {
                // DSR
                match p0(0) {
                    5 => self.push_response(b"\x1b[0n"),
                    6 => {
                        let resp = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                        self.push_response(resp.as_bytes());
                    }
                    _ => {}
                }
            }
            b'r' => {
                // DECSTBM
                let top = p(0, 1) - 1;
                let bottom = params
                    .get(1)
                    .copied()
                    .flatten()
                    .map(|v| (v as usize).saturating_sub(1))
                    .unwrap_or(self.rows - 1);
                if params.is_empty() {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                } else if top < bottom && bottom < self.rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                }
                self.set_cursor(0, 0);
            }
            b's' => {
                if params_raw.is_empty() {
                    self.save_cursor(); // SCP
                } else {
                    // DECSLRM: 左右マージン設定
                    let left = p(0, 1).saturating_sub(1);
                    let right = params
                        .get(1)
                        .copied()
                        .flatten()
                        .map(|v| (v as usize).saturating_sub(1))
                        .unwrap_or(self.cols - 1);
                    if left < right && right < self.cols {
                        self.margin_left = Some(left);
                        self.margin_right = Some(right);
                    } else if left == 0 && right >= self.cols - 1 {
                        self.margin_left = None;
                        self.margin_right = None;
                    }
                    // DECSLRM はカーソルをホーム（左マージン・上端）へ移す。
                    self.wrap_pending = false;
                    self.last_cell = None;
                    self.cursor_col = self.left_margin();
                    self.cursor_row = self.scroll_top;
                }
            }
            b't' => {
                // XTWINOPS（サイズ報告のみ）
                match p0(0) {
                    11 => self.push_response(b"\x1b[1t"), // ウィンドウ表示中
                    18 | 19 => {
                        let resp = format!("\x1b[8;{};{}t", self.rows, self.cols);
                        self.push_response(resp.as_bytes());
                    }
                    _ => {}
                }
            }
            b'u' => {
                if params_raw.is_empty() {
                    self.restore_cursor();
                }
                // パラメータ付きはKittyキーボードのキーイベント形式。
                // 出力側では来ないので読み飛ばす。
            }
            b'@' => self.insert_blank_chars(p(0, 1)), // ICH
            _ => {}
        }
    }

    /// DECRQM応答用: 私用モードの現在状態（未知は None）。
    fn private_mode_state(&self, mode: u32) -> Option<bool> {
        Some(match mode {
            1 => self.application_cursor_keys,
            6 => self.origin_mode,
            7 => self.autowrap,
            9 => self.mouse_mode == MouseMode::X10,
            12 => self.cursor_blinking,
            25 => self.cursor_visible,
            47 | 1047 | 1049 => self.alt.is_some(),
            69 => self.margins_enabled,
            1000 => self.mouse_mode == MouseMode::Normal,
            1002 => self.mouse_mode == MouseMode::ButtonEvent,
            1003 => self.mouse_mode == MouseMode::AnyEvent,
            1004 => self.focus_reporting,
            1005 => self.mouse_utf8,
            1006 => self.mouse_sgr,
            1007 => self.alternate_scroll,
            1015 => self.mouse_urxvt,
            1048 => self.saved_cursor.is_some(),
            2004 => self.bracketed_paste,
            2026 => self.synchronized_output,
            _ => return None,
        })
    }

    fn left_margin(&self) -> usize {
        self.margin_left.unwrap_or(0).min(self.cols - 1)
    }

    fn right_margin(&self) -> usize {
        self.margin_right
            .unwrap_or(self.cols - 1)
            .min(self.cols - 1)
    }

    fn repeat_last_char(&mut self, n: usize) {
        let Some(ch) = self.last_printed else {
            return;
        };
        // 画面容量で頭打ち（暴走防止）。
        let n = n.min(self.cols * self.rows);
        for _ in 0..n {
            self.print_char(ch);
        }
    }

    fn set_modes(&mut self, params: &[Option<u32>], on: bool) {
        for param in params {
            match param {
                Some(4) => self.insert_mode = on, // IRM
                Some(20) => {}                    // LNM 未対応
                _ => {}
            }
        }
    }

    fn set_private_modes(&mut self, params: &[Option<u32>], on: bool) {
        for param in params {
            match param {
                Some(1) => self.application_cursor_keys = on,
                Some(6) => {
                    self.origin_mode = on;
                    self.set_cursor(0, 0);
                }
                Some(7) => self.autowrap = on,
                Some(9) => {
                    self.mouse_mode = if on { MouseMode::X10 } else { MouseMode::Off };
                }
                Some(12) => self.cursor_blinking = on,
                Some(25) => self.cursor_visible = on,
                Some(47) => {
                    if on {
                        self.enter_alt_screen(false, false);
                    } else {
                        self.leave_alt_screen();
                    }
                }
                Some(69) => {
                    self.margins_enabled = on;
                    if !on {
                        self.margin_left = None;
                        self.margin_right = None;
                    }
                }
                Some(1000) => {
                    self.mouse_mode = if on {
                        MouseMode::Normal
                    } else {
                        MouseMode::Off
                    };
                }
                Some(1002) => {
                    self.mouse_mode = if on {
                        MouseMode::ButtonEvent
                    } else {
                        MouseMode::Off
                    };
                }
                Some(1003) => {
                    self.mouse_mode = if on {
                        MouseMode::AnyEvent
                    } else {
                        MouseMode::Off
                    };
                }
                Some(1004) => self.focus_reporting = on,
                Some(1005) => self.mouse_utf8 = on,
                Some(1006) => self.mouse_sgr = on,
                Some(1007) => self.alternate_scroll = on,
                Some(1015) => self.mouse_urxvt = on,
                Some(1047) => {
                    if on {
                        self.enter_alt_screen(true, false);
                    } else {
                        self.leave_alt_screen();
                    }
                }
                Some(1048) => {
                    if on {
                        self.save_cursor();
                    } else {
                        self.restore_cursor();
                    }
                }
                Some(1049) => {
                    // DECSCの保存スロットとは干渉させない。
                    // 保存・復元は SavedScreen 側で行う。
                    if on {
                        self.enter_alt_screen(true, true);
                    } else {
                        self.leave_alt_screen();
                    }
                }
                Some(2004) => self.bracketed_paste = on,
                Some(2026) => self.synchronized_output = on,
                _ => {}
            }
        }
    }

    fn current_saved_cursor(&self) -> SavedCursor {
        SavedCursor {
            col: self.cursor_col,
            row: self.cursor_row,
            pen: self.pen,
            wrap_pending: self.wrap_pending,
            origin_mode: self.origin_mode,
            autowrap: self.autowrap,
            charsets: self.charsets,
            gl: self.gl,
        }
    }

    fn apply_saved_cursor(&mut self, saved: SavedCursor) {
        self.cursor_col = saved.col.min(self.cols - 1);
        self.cursor_row = saved.row.min(self.rows - 1);
        self.pen = saved.pen;
        self.wrap_pending = saved.wrap_pending;
        self.origin_mode = saved.origin_mode;
        self.autowrap = saved.autowrap;
        self.charsets = saved.charsets;
        self.gl = saved.gl;
        self.last_cell = None;
    }

    /// 代替画面へ入る。`clear` は入った直後に画面を消すか（1047/1049）、
    /// `restore_cursor` は離脱時にカーソル・ペンを戻すか（1049のみ）。
    fn enter_alt_screen(&mut self, clear: bool, restore_cursor: bool) {
        if self.alt.is_some() {
            return;
        }
        let saved = SavedScreen {
            grid: std::mem::replace(
                &mut self.grid,
                vec![vec![Cell::default(); self.cols]; self.rows],
            ),
            wrapped: std::mem::replace(&mut self.wrapped, vec![false; self.rows]),
            cursor: self.current_saved_cursor(),
            restore_cursor,
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
            margin_left: self.margin_left,
            margin_right: self.margin_right,
        };
        self.alt = Some(saved);
        if clear {
            self.cursor_col = 0;
            self.cursor_row = 0;
        }
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.margin_left = None;
        self.margin_right = None;
        self.wrap_pending = false;
        self.last_cell = None;
        self.last_printed = None;
    }

    fn leave_alt_screen(&mut self) {
        if let Some(saved) = self.alt.take() {
            self.grid = saved.grid;
            self.wrapped = saved.wrapped;
            // リサイズで大きさが変わっていた場合に備えて揃える
            self.grid
                .resize(self.rows, vec![Cell::default(); self.cols]);
            self.wrapped.resize(self.rows, false);
            for row in self.grid.iter_mut() {
                resize_row(row, self.cols);
            }
            if saved.restore_cursor {
                // ?1049: 入る前のカーソル・ペン・モードへ戻す。
                self.apply_saved_cursor(saved.cursor);
            } else {
                // ?47/1047: カーソル・ペンは代替画面側のまま。
                self.cursor_col = self.cursor_col.min(self.cols - 1);
                self.cursor_row = self.cursor_row.min(self.rows - 1);
                self.wrap_pending = false;
            }
            self.scroll_top = saved.scroll_top.min(self.rows - 1);
            self.scroll_bottom = saved.scroll_bottom.min(self.rows - 1);
            if self.scroll_bottom <= self.scroll_top {
                self.scroll_top = 0;
                self.scroll_bottom = self.rows - 1;
            }
            self.margin_left = saved.margin_left;
            self.margin_right = saved.margin_right;
            self.last_cell = None;
            self.last_printed = None;
        }
    }

    fn apply_sgr(&mut self, params_raw: &[u8]) {
        // パラメータは ';' 区切りのグループ列。各グループは
        // ':' 区切りのサブパラメータを持ち得る（4:3 下線スタイル、
        // 38:2::r:g:b 色など）。サブパラメータを独立したコードとして
        // 解釈しないことが重要（4:3 の 3 は斜体ではない、4:0 の 0 は
        // 全体リセットではない）。
        let text = std::str::from_utf8(params_raw).unwrap_or("");
        let groups: Vec<Vec<Option<u32>>> = if text.is_empty() {
            vec![vec![Some(0)]]
        } else {
            text.split(';')
                .map(|group| {
                    group
                        .split(':')
                        .map(|part| {
                            if part.is_empty() {
                                None
                            } else {
                                part.parse::<u32>().ok().map(|v| v.min(MAX_PARAM_VALUE))
                            }
                        })
                        .collect()
                })
                .collect()
        };
        let mut i = 0;
        while i < groups.len() {
            let group = &groups[i];
            let code = group.first().copied().flatten().unwrap_or(0);
            let sub = |idx: usize| group.get(idx).copied().flatten();
            match code {
                0 => {
                    let hyperlink = self.pen.hyperlink;
                    self.pen = Pen::default();
                    self.pen.hyperlink = hyperlink;
                }
                1 => self.pen.attrs.bold = true,
                2 => self.pen.attrs.dim = true,
                3 => self.pen.attrs.italic = true,
                4 => {
                    let style = match sub(1) {
                        None | Some(1) => UnderlineStyle::Single,
                        Some(0) => UnderlineStyle::None,
                        Some(2) => UnderlineStyle::Double,
                        Some(3) => UnderlineStyle::Curly,
                        Some(4) => UnderlineStyle::Dotted,
                        Some(5) => UnderlineStyle::Dashed,
                        Some(_) => UnderlineStyle::Single,
                    };
                    self.pen.attrs.underline_style = style;
                    self.pen.attrs.underline = style != UnderlineStyle::None;
                }
                5 | 6 => self.pen.attrs.blink = true,
                7 => self.pen.attrs.reverse = true,
                8 => self.pen.attrs.hidden = true,
                9 => self.pen.attrs.strikethrough = true,
                21 | 22 => {
                    self.pen.attrs.bold = false;
                    self.pen.attrs.dim = false;
                }
                23 => self.pen.attrs.italic = false,
                24 => {
                    self.pen.attrs.underline = false;
                    self.pen.attrs.underline_style = UnderlineStyle::None;
                }
                25 => self.pen.attrs.blink = false,
                27 => self.pen.attrs.reverse = false,
                28 => self.pen.attrs.hidden = false,
                29 => self.pen.attrs.strikethrough = false,
                30..=37 => self.pen.fg = Color::Indexed((code - 30) as u8),
                38 | 48 | 58 => {
                    // コロン形式（38:5:n / 38:2::r:g:b）はグループ内で完結。
                    // セミコロン形式（38;5;n / 38;2;r;g;b）は後続グループを
                    // 消費する。不完全な指定は色を変えず、後続を
                    // 別コードとして誤解釈しないよう消費だけする。
                    let (color, consumed) = if group.len() > 1 {
                        (parse_extended_color(&group[1..]).map(|(c, _)| c), 0)
                    } else {
                        match parse_extended_color_groups(&groups[i + 1..]) {
                            Some((color, consumed)) => (Some(color), consumed),
                            None => (None, extended_color_skip(&groups[i + 1..])),
                        }
                    };
                    if let Some(color) = color {
                        match code {
                            38 => self.pen.fg = color,
                            48 => self.pen.bg = color,
                            _ => self.pen.attrs.underline_color = color,
                        }
                    }
                    i += consumed;
                }
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((code - 40) as u8),
                49 => self.pen.bg = Color::Default,
                53 => self.pen.attrs.overline = true,
                55 => self.pen.attrs.overline = false,
                59 => self.pen.attrs.underline_color = Color::Default,
                90..=97 => self.pen.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => self.pen.bg = Color::Indexed((code - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    // ---- グリッド操作 ----

    fn blank_cell(&self) -> Cell {
        // BCE: 消去は現在の背景色で埋める
        Cell {
            ch: ' ',
            fg: Color::Default,
            bg: self.pen.bg,
            attrs: Attrs::EMPTY,
            width: 1,
            combining: ['\0', '\0'],
            hyperlink: 0,
        }
    }

    fn print_char(&mut self, ch: char) {
        // DEC特殊グラフィックス等の文字集合変換（GL/単発シフト）。
        let slot = self.single_shift.take().unwrap_or(self.gl);
        let ch = if self.charsets[slot.min(3)] == Charset::DecGraphics {
            dec_graphics_char(ch)
        } else {
            ch
        };
        let width = char_cell_width(ch);
        if width == 0 {
            // 結合文字・異体字セレクタ等は直前のセルへ付着させる
            // （捨てない）。付着先がなければ空白セルを作って載せる。
            if let Some((col, row)) = self.last_cell
                && row < self.rows
                && col < self.cols
                && self.grid[row][col].width != 0
            {
                let cell = &mut self.grid[row][col];
                if let Some(slot) = cell.combining.iter_mut().find(|c| **c == '\0') {
                    *slot = ch;
                }
                return;
            }
            self.print_char(' ');
            // 再帰で作った空白セルへ付着させる。
            if let Some((col, row)) = self.last_cell {
                self.grid[row][col].combining[0] = ch;
            }
            return;
        }
        let right = self.right_margin();
        let left = self.left_margin();
        let mut wrapped_now = false;
        if self.wrap_pending {
            self.wrap_pending = false;
            if self.autowrap {
                self.cursor_col = left;
                self.line_feed();
                wrapped_now = true;
            }
        }
        if width == 2 && self.cursor_col >= right {
            // 全角が右端に収まらない: 行末を空白にして折り返す
            if right > left && self.autowrap {
                let (col, row) = (self.cursor_col, self.cursor_row);
                self.clear_wide_at(col, row);
                self.grid[row][col] = self.blank_cell();
                self.cursor_col = left;
                self.line_feed();
                wrapped_now = true;
            } else {
                // 収まらない（1列・マージン幅1・autowrap無効）場合は切り捨て
                return;
            }
        }
        if wrapped_now {
            // この行は前行からの折り返し継続。
            self.wrapped[self.cursor_row] = true;
        } else if self.cursor_col == left && left == 0 {
            // 行頭から書き始めた行は継続ではない
            // （マージン内印字では判定できないので触らない）。
            self.wrapped[self.cursor_row] = false;
        }
        if self.insert_mode {
            self.insert_blank_chars(width);
        }
        let (col, row) = (self.cursor_col, self.cursor_row);
        self.clear_wide_at(col, row);
        if width == 2 {
            self.clear_wide_at(col + 1, row);
        }
        self.grid[row][col] = Cell {
            ch,
            fg: self.pen.fg,
            bg: self.pen.bg,
            attrs: self.pen.attrs,
            width: width as u8,
            combining: ['\0', '\0'],
            hyperlink: self.pen.hyperlink,
        };
        if width == 2 {
            self.grid[row][col + 1] = Cell {
                ch: ' ',
                fg: self.pen.fg,
                bg: self.pen.bg,
                attrs: self.pen.attrs,
                width: 0,
                combining: ['\0', '\0'],
                hyperlink: self.pen.hyperlink,
            };
        }
        self.last_printed = Some(ch);
        self.last_cell = Some((col, row));
        let next = col + width;
        if next > right {
            self.cursor_col = right;
            self.wrap_pending = true;
        } else {
            self.cursor_col = next;
        }
    }

    /// (col,row) が全角の一部なら相方セルも空白化する。
    fn clear_wide_at(&mut self, col: usize, row: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let blank = self.blank_cell();
        match self.grid[row][col].width {
            2 if col + 1 < self.cols => {
                self.grid[row][col + 1] = blank;
            }
            0 if col > 0 && self.grid[row][col - 1].width == 2 => {
                self.grid[row][col - 1] = blank;
            }
            _ => {}
        }
    }

    fn line_feed(&mut self) {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_top {
            self.scroll_down(1);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    /// スクロール領域を上へ。領域上端が画面上端で主画面なら
    /// 押し出された行はスクロールバックへ入る。
    fn scroll_up(&mut self, n: usize) {
        let n = n.min(self.scroll_bottom - self.scroll_top + 1);
        if n == 0 {
            return;
        }
        let blank = self.blank_cell();
        for _ in 0..n {
            let row = self.grid.remove(self.scroll_top);
            let wrap = self.wrapped.remove(self.scroll_top);
            if self.scroll_top == 0 && self.alt.is_none() {
                self.push_scrollback(row, wrap);
            }
            self.grid.insert(self.scroll_bottom, vec![blank; self.cols]);
            self.wrapped.insert(self.scroll_bottom, false);
        }
        self.last_cell = None;
    }

    fn scroll_down(&mut self, n: usize) {
        let n = n.min(self.scroll_bottom - self.scroll_top + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.scroll_bottom);
            self.wrapped.remove(self.scroll_bottom);
            self.grid.insert(self.scroll_top, vec![blank; self.cols]);
            self.wrapped.insert(self.scroll_top, false);
        }
        self.last_cell = None;
    }

    fn push_scrollback(&mut self, row: Vec<Cell>, wrapped: bool) {
        self.total_scrolled += 1;
        if self.scrollback_limit == 0 {
            return;
        }
        self.scrollback.push_back(row);
        self.scrollback_wrapped.push_back(wrapped);
        self.trim_scrollback();
    }

    fn trim_scrollback(&mut self) {
        while self.scrollback.len() > self.scrollback_limit {
            self.scrollback.pop_front();
            self.scrollback_wrapped.pop_front();
        }
    }

    fn move_cursor(&mut self, dx: isize, dy: isize) {
        self.wrap_pending = false;
        self.last_cell = None;
        // マージン内にいる間は水平移動もマージン内に留める。
        let (min_col, max_col) = if self.margin_left.is_some() || self.margin_right.is_some() {
            (self.left_margin(), self.right_margin())
        } else {
            (0, self.cols - 1)
        };
        let col = (self.cursor_col as isize + dx).clamp(min_col as isize, max_col as isize);
        // マージン外から移動してきた場合は画面内に収めるだけにする。
        self.cursor_col = if self.cursor_col < min_col || self.cursor_col > max_col {
            (self.cursor_col as isize + dx).clamp(0, self.cols as isize - 1) as usize
        } else {
            col as usize
        };
        self.cursor_row = (self.cursor_row as isize + dy).clamp(0, self.rows as isize - 1) as usize;
    }

    fn set_cursor(&mut self, col: usize, row: usize) {
        self.wrap_pending = false;
        self.last_cell = None;
        if self.origin_mode {
            self.cursor_col = (self.left_margin() + col).min(self.right_margin());
            self.cursor_row = (self.scroll_top + row).min(self.scroll_bottom);
        } else {
            self.cursor_col = col.min(self.cols - 1);
            self.cursor_row = row.min(self.rows - 1);
        }
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = Some(self.current_saved_cursor());
    }

    fn restore_cursor(&mut self) {
        if let Some(saved) = self.saved_cursor {
            self.apply_saved_cursor(saved);
        }
    }

    fn tab_forward(&mut self, n: usize) {
        self.wrap_pending = false;
        self.last_cell = None;
        let right = self.right_margin();
        // 回数は列数で頭打ち（CSI 999999999I 等の暴走防止）。
        for _ in 0..n.min(self.cols) {
            if self.cursor_col >= right {
                self.cursor_col = right;
                break;
            }
            let mut col = self.cursor_col + 1;
            while col < right && !self.tab_stops.get(col).copied().unwrap_or(false) {
                col += 1;
            }
            self.cursor_col = col.min(right);
        }
    }

    fn tab_backward(&mut self, n: usize) {
        self.wrap_pending = false;
        self.last_cell = None;
        let left = self.left_margin();
        for _ in 0..n.min(self.cols) {
            if self.cursor_col <= left {
                self.cursor_col = left;
                break;
            }
            let mut col = self.cursor_col - 1;
            while col > left && !self.tab_stops.get(col).copied().unwrap_or(false) {
                col -= 1;
            }
            self.cursor_col = col.max(left);
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let blank = self.blank_cell();
        self.last_cell = None;
        match mode {
            0 => {
                self.erase_line(0);
                for row in (self.cursor_row + 1)..self.rows {
                    self.grid[row] = vec![blank; self.cols];
                    self.wrapped[row] = false;
                }
            }
            1 => {
                self.erase_line(1);
                for row in 0..self.cursor_row {
                    self.grid[row] = vec![blank; self.cols];
                    self.wrapped[row] = false;
                }
                self.wrapped[self.cursor_row] = false;
            }
            2 => {
                for row in self.grid.iter_mut() {
                    *row = vec![blank; self.cols];
                }
                self.wrapped.iter_mut().for_each(|w| *w = false);
            }
            3 => {
                for row in self.grid.iter_mut() {
                    *row = vec![blank; self.cols];
                }
                self.wrapped.iter_mut().for_each(|w| *w = false);
                // 代替画面からのED3で主画面の履歴を消さない。
                if self.alt.is_none() {
                    self.scrollback.clear();
                    self.scrollback_wrapped.clear();
                }
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        // マージン有効時はマージン内だけ消す。
        let (start, end) = match mode {
            0 => (self.cursor_col, self.right_margin() + 1),
            1 => (self.left_margin(), (self.cursor_col + 1).min(self.cols)),
            2 => (self.left_margin(), self.right_margin() + 1),
            _ => return,
        };
        // 全角の相方が範囲外に残らないよう先に潰す
        if start > 0 {
            self.clear_wide_at(start, row);
        }
        if end < self.cols && end > start {
            self.clear_wide_at(end - 1, row);
        }
        for col in start..end {
            self.grid[row][col] = blank;
        }
        if mode == 2 {
            self.wrapped[row] = false;
        }
        if mode == 0 && row + 1 < self.rows {
            // 行末まで消えたら次行は継続ではない。
            self.wrapped[row + 1] = false;
        }
        self.last_cell = None;
    }

    fn erase_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let end = (self.cursor_col + n.min(self.cols)).min(self.right_margin() + 1);
        self.clear_wide_at(self.cursor_col, row);
        if end > self.cursor_col {
            self.clear_wide_at(end - 1, row);
        }
        for col in self.cursor_col..end {
            self.grid[row][col] = blank;
        }
        self.last_cell = None;
    }

    fn insert_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.scroll_bottom);
            self.wrapped.remove(self.scroll_bottom);
            self.grid.insert(self.cursor_row, vec![blank; self.cols]);
            self.wrapped.insert(self.cursor_row, false);
        }
        // 挿入で押し下げられた行は継続ではなくなる。
        if self.cursor_row + n <= self.scroll_bottom {
            self.wrapped[self.cursor_row + n] = false;
        }
        self.cursor_col = self.left_margin();
        self.last_cell = None;
    }

    fn delete_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.cursor_row);
            self.wrapped.remove(self.cursor_row);
            self.grid.insert(self.scroll_bottom, vec![blank; self.cols]);
            self.wrapped.insert(self.scroll_bottom, false);
        }
        // 削除で繰り上がった行は継続ではなくなる。
        self.wrapped[self.cursor_row] = false;
        self.cursor_col = self.left_margin();
        self.last_cell = None;
    }

    fn insert_blank_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let right = self.right_margin();
        if self.cursor_col > right {
            return;
        }
        let n = n.min(right + 1 - self.cursor_col);
        self.clear_wide_at(self.cursor_col, row);
        for _ in 0..n {
            self.grid[row].remove(right);
            self.grid[row].insert(self.cursor_col, blank);
        }
        // 右端で全角が割れたら潰す
        if self.grid[row][right].width == 2 {
            self.grid[row][right] = blank;
        }
    }

    fn delete_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let right = self.right_margin();
        if self.cursor_col > right {
            return;
        }
        let n = n.min(right + 1 - self.cursor_col);
        self.clear_wide_at(self.cursor_col, row);
        for _ in 0..n {
            self.grid[row].remove(self.cursor_col);
            self.grid[row].insert(right, blank);
        }
        // 削除境界で全角が割れたら潰す
        if self.cursor_col > 0 && self.grid[row][self.cursor_col].width == 0 {
            self.grid[row][self.cursor_col] = blank;
        }
        if self.grid[row][right].width == 2 {
            self.grid[row][right] = blank;
        }
        self.last_cell = None;
    }
}

fn default_tab_stops(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0 && c != 0).collect()
}

fn resize_row(row: &mut Vec<Cell>, cols: usize) {
    row.resize(cols, Cell::default());
    if cols > 0 && row[cols - 1].width == 2 {
        row[cols - 1] = Cell::default();
    }
    if cols > 0 && row[0].width == 0 {
        row[0] = Cell::default();
    }
}

fn cells_to_text(cells: &[Cell]) -> String {
    let mut s = String::new();
    for cell in cells {
        if cell.width == 0 {
            continue;
        }
        cell.push_text(&mut s);
    }
    s.trim_end().to_string()
}

/// 折り返し行を論理行へ戻し、新しい列数で折り返し直す。
/// 戻り値は (行列（各行は継続フラグ付き）, カーソル行, カーソル列)。
/// カーソルは入力行列中の (行, 列) で渡す。
fn reflow_lines(
    rows: Vec<(Vec<Cell>, bool)>,
    cursor: (usize, usize),
    new_cols: usize,
) -> (Vec<(Vec<Cell>, bool)>, usize, usize) {
    // 論理行へ結合する。カーソルの論理行番号と行内オフセットも求める。
    let mut logical: Vec<Vec<Cell>> = Vec::new();
    let mut cursor_logical = 0usize;
    let mut cursor_offset = 0usize;
    for (index, (row, wrapped)) in rows.into_iter().enumerate() {
        if wrapped && !logical.is_empty() {
            if index == cursor.0 {
                cursor_logical = logical.len() - 1;
                cursor_offset = logical.last().map(|l| l.len()).unwrap_or(0) + cursor.1;
            }
            logical.last_mut().unwrap().extend(row);
        } else {
            if index == cursor.0 {
                cursor_logical = logical.len();
                cursor_offset = cursor.1;
            }
            logical.push(row);
        }
    }
    if logical.is_empty() {
        logical.push(Vec::new());
    }
    // 末尾の空白（既定背景のもの）は折り返しで増殖しないよう落とす。
    // カーソル位置までは残す。
    for (index, line) in logical.iter_mut().enumerate() {
        let keep = if index == cursor_logical {
            cursor_offset
        } else {
            0
        };
        while line.len() > keep
            && line.last().is_some_and(|c| {
                c.is_blank() && c.bg == Color::Default && c.attrs.is_empty() && c.hyperlink == 0
            })
        {
            line.pop();
        }
    }
    // カーソル行より下の空行は画面の余白なので論理行として残さない
    // （残すと広げ直したときに内容が上へ押し出される）。
    while logical.len() > cursor_logical + 1 && logical.last().is_some_and(|l| l.is_empty()) {
        logical.pop();
    }

    let mut out: Vec<(Vec<Cell>, bool)> = Vec::new();
    let mut cursor_line = 0usize;
    let mut cursor_col = 0usize;
    for (index, line) in logical.into_iter().enumerate() {
        let start_line = out.len();
        // 全角の継続セルは流し込み直すので除く。
        let cells: Vec<Cell> = line.into_iter().filter(|c| c.width != 0).collect();
        if cells.is_empty() {
            out.push((vec![Cell::default(); new_cols], false));
        } else {
            let mut current: Vec<Cell> = Vec::with_capacity(new_cols);
            let mut first = true;
            for cell in cells {
                let width = (cell.width as usize).clamp(1, 2);
                if current.len() + width > new_cols {
                    // 行末を空白で埋めて次の物理行へ。
                    current.resize(new_cols, Cell::default());
                    out.push((std::mem::take(&mut current), !first));
                    first = false;
                }
                current.push(cell);
                if width == 2 && new_cols >= 2 {
                    current.push(Cell {
                        ch: ' ',
                        fg: cell.fg,
                        bg: cell.bg,
                        attrs: cell.attrs,
                        width: 0,
                        combining: ['\0', '\0'],
                        hyperlink: cell.hyperlink,
                    });
                } else if width == 2 {
                    // 1列しかない場合は全角を半角化してでも残す。
                    current.last_mut().unwrap().width = 1;
                }
            }
            current.resize(new_cols, Cell::default());
            out.push((current, !first));
        }
        if index == cursor_logical {
            let chunks = out.len() - start_line;
            let chunk = (cursor_offset / new_cols).min(chunks - 1);
            cursor_line = start_line + chunk;
            cursor_col = if cursor_offset >= chunks * new_cols {
                new_cols - 1
            } else {
                cursor_offset % new_cols
            };
        }
    }
    (out, cursor_line, cursor_col)
}

/// リフロー結果をスクロールバックと画面（rows行）へ分ける。
/// 画面は末尾 rows 行。戻り値は
/// ((スクロールバック, 継続フラグ), 画面, 継続フラグ, カーソル行)。
#[allow(clippy::type_complexity)]
fn split_scrollback(
    lines: Vec<(Vec<Cell>, bool)>,
    rows: usize,
    cursor_line: usize,
) -> (
    (VecDeque<Vec<Cell>>, VecDeque<bool>),
    Vec<Vec<Cell>>,
    Vec<bool>,
    usize,
) {
    let cols = lines.first().map(|(row, _)| row.len()).unwrap_or(1);
    let start = lines.len().saturating_sub(rows);
    let mut scrollback = VecDeque::new();
    let mut scrollback_wrapped = VecDeque::new();
    let mut grid = Vec::new();
    let mut wrapped = Vec::new();
    for (index, (row, wrap)) in lines.into_iter().enumerate() {
        if index < start {
            scrollback.push_back(row);
            scrollback_wrapped.push_back(wrap);
        } else {
            grid.push(row);
            wrapped.push(wrap);
        }
    }
    while grid.len() < rows {
        grid.push(vec![Cell::default(); cols]);
        wrapped.push(false);
    }
    let cursor_row = cursor_line.saturating_sub(start).min(rows - 1);
    ((scrollback, scrollback_wrapped), grid, wrapped, cursor_row)
}

/// DEC Special Graphics の文字変換（0x5f〜0x7e）。
fn dec_graphics_char(ch: char) -> char {
    match ch {
        '_' => ' ',
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        _ => ch,
    }
}

/// CSIパラメータ列を `;` 区切りで読む。空は None。
/// 値は上限で頭打ちにする（巨大パラメータでの暴走防止）。
fn parse_params(raw: &[u8]) -> Vec<Option<u32>> {
    if raw.is_empty() {
        return Vec::new();
    }
    std::str::from_utf8(raw)
        .unwrap_or("")
        .split(';')
        .map(|part| {
            // ':' サブパラメータは先頭値だけ拾う（SGRは別経路で処理）
            let head = part.split(':').next().unwrap_or("");
            if head.is_empty() {
                None
            } else {
                head.parse::<u64>()
                    .ok()
                    .map(|v| v.min(MAX_PARAM_VALUE as u64) as u32)
            }
        })
        .collect()
}

/// 38/48/58 の後続（5;n / 2;r;g;b / 2::r;g;b）を読む。
/// 戻り値は (色, 消費したトークン数)。
fn parse_extended_color(tokens: &[Option<u32>]) -> Option<(Color, usize)> {
    match tokens.first().copied().flatten()? {
        5 => {
            let n = tokens.get(1).copied().flatten()?;
            Some((Color::Indexed(n.min(255) as u8), 2))
        }
        2 => {
            // 2;r;g;b と 2::r;g;b（色空間IDが空）の両対応。
            // 色空間IDに値が入っている形式（2:cs:r:g:b）も受ける。
            // トークンが5つ以上あれば先頭は色空間ID（空でも可）。
            // セミコロン形式はグループ境界で切れているためここには来ない。
            let idx = if tokens.len() >= 5 { 2 } else { 1 };
            let r = tokens.get(idx).copied().flatten()?;
            let g = tokens.get(idx + 1).copied().flatten()?;
            let b = tokens.get(idx + 2).copied().flatten()?;
            Some((
                Color::Rgb(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8),
                idx + 3,
            ))
        }
        _ => None,
    }
}

/// セミコロン形式の拡張色（後続グループ列から読む）。
/// 各グループは単一値である前提（コロン混在は先頭値だけ見る）。
fn parse_extended_color_groups(groups: &[Vec<Option<u32>>]) -> Option<(Color, usize)> {
    let tokens: Vec<Option<u32>> = groups
        .iter()
        .take(6)
        .map(|g| g.first().copied().flatten())
        .collect();
    // セミコロン形式では色空間IDの空トークンは現れないので、
    // 2;r;g;b の4トークンで完結させる。
    match tokens.first().copied().flatten()? {
        5 => {
            let n = tokens.get(1).copied().flatten()?;
            Some((Color::Indexed(n.min(255) as u8), 2))
        }
        2 => {
            let r = tokens.get(1).copied().flatten()?;
            let g = tokens.get(2).copied().flatten()?;
            let b = tokens.get(3).copied().flatten()?;
            Some((
                Color::Rgb(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8),
                4,
            ))
        }
        _ => None,
    }
}

/// 不完全な拡張色指定で消費すべきグループ数。
/// 後続値を別コード（2=dim等）として誤解釈しないため。
fn extended_color_skip(groups: &[Vec<Option<u32>>]) -> usize {
    match groups.first().and_then(|g| g.first().copied().flatten()) {
        Some(5) => 1.min(groups.len()),
        Some(2) => 3.min(groups.len()),
        _ => 0,
    }
}

/// OSCの色指定（`rgb:rr/gg/bb` / `#rrggbb`）を読む。
fn parse_color_spec(spec: &str) -> Option<(u8, u8, u8)> {
    if let Some(hex) = spec.strip_prefix('#') {
        if hex.len() == 6 {
            let v = u32::from_str_radix(hex, 16).ok()?;
            return Some(((v >> 16) as u8, (v >> 8) as u8, v as u8));
        }
        return None;
    }
    let body = spec.strip_prefix("rgb:")?;
    let mut parts = body.split('/');
    let mut channel = || -> Option<u8> {
        let part = parts.next()?;
        let value = u32::from_str_radix(part, 16).ok()?;
        // 1〜4桁の16進を8bitへ正規化する。
        let max = (1u32 << (part.len() * 4)) - 1;
        if max == 0 {
            return Some(0);
        }
        Some((value * 255 / max) as u8)
    };
    Some((channel()?, channel()?, channel()?))
}

/// OSC 7 の `file://host/path` からパスを取り出す（%デコード付き）。
fn parse_osc7(text: &str) -> Option<String> {
    let rest = text.strip_prefix("file://")?;
    // ホスト部を読み飛ばす（空ホスト・localhost・実ホスト名いずれも可）。
    let path_start = rest.find('/')?;
    let path = &rest[path_start..];
    Some(percent_decode(path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(BASE64_ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64_ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64_ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut values: Vec<u32> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '=' || ch.is_whitespace() {
            continue;
        }
        let value = BASE64_ALPHABET.iter().position(|&c| c as char == ch)? as u32;
        values.push(value);
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for chunk in values.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut n: u32 = 0;
        for i in 0..4 {
            n = (n << 6) | chunk.get(i).copied().unwrap_or(0);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: usize, rows: usize) -> Terminal {
        Terminal::new(cols, rows)
    }

    #[test]
    fn plain_text_and_newline() {
        let mut t = term(10, 3);
        t.feed(b"hello\r\nworld");
        assert_eq!(t.row_text(0), "hello");
        assert_eq!(t.row_text(1), "world");
        assert_eq!(t.cursor(), (5, 1));
    }

    #[test]
    fn wrap_and_scrollback() {
        let mut t = term(5, 2);
        t.feed(b"abcdefghij\r\nklm\r\nnop");
        // abcde / fghij と折り返し、押し出された行がスクロールバックへ
        assert!(t.scrollback_len() >= 1);
        assert_eq!(t.line_text(0), "abcde");
        assert_eq!(t.row_text(t.rows() - 1), "nop");
    }

    #[test]
    fn sgr_basic_256_truecolor_and_reset() {
        let mut t = term(20, 2);
        t.feed(b"\x1b[1;31mA\x1b[38;5;196mB\x1b[48;2;10;20;30mC\x1b[0mD");
        let a = t.cell(0, 0).unwrap();
        assert_eq!(a.fg, Color::Indexed(1));
        assert!(a.attrs.bold);
        assert_eq!(t.cell(1, 0).unwrap().fg, Color::Indexed(196));
        assert_eq!(t.cell(2, 0).unwrap().bg, Color::Rgb(10, 20, 30));
        let d = t.cell(3, 0).unwrap();
        assert_eq!(d.fg, Color::Default);
        assert_eq!(d.bg, Color::Default);
        assert!(d.attrs.is_empty());
    }

    #[test]
    fn sgr_colon_truecolor_and_bright() {
        let mut t = term(20, 2);
        t.feed(b"\x1b[38:2::1:2:3mA\x1b[92;103mB\x1b[3;4;7mC\x1b[23;24;27mD");
        assert_eq!(t.cell(0, 0).unwrap().fg, Color::Rgb(1, 2, 3));
        let b = t.cell(1, 0).unwrap();
        assert_eq!(b.fg, Color::Indexed(10));
        assert_eq!(b.bg, Color::Indexed(11));
        let c = t.cell(2, 0).unwrap();
        assert!(c.attrs.italic && c.attrs.underline && c.attrs.reverse);
        let d = t.cell(3, 0).unwrap();
        assert!(!d.attrs.italic && !d.attrs.underline && !d.attrs.reverse);
    }

    #[test]
    fn cursor_movements() {
        let mut t = term(10, 5);
        t.feed(b"\x1b[3;4HX"); // CUP
        assert_eq!(t.cell(3, 2).unwrap().ch, 'X');
        t.feed(b"\x1b[2A\x1b[3C\x1b[1B\x1b[2D Y");
        // Xの後 (4,2) -> 上2 (4,0) -> 右3 (7,0) -> 下1 (7,1) -> 左2 (5,1)
        assert_eq!(t.cell(5, 1).unwrap().ch, ' ');
        assert_eq!(t.cell(6, 1).unwrap().ch, 'Y');
        t.feed(b"\x1b[2GY"); // CHA
        assert_eq!(t.cell(1, 1).unwrap().ch, 'Y');
        t.feed(b"\x1b[5dZ"); // VPA
        assert_eq!(t.cell(2, 4).unwrap().ch, 'Z');
        t.feed(b"\r\x08\x08"); // CR + BS（行頭で止まる）
        assert_eq!(t.cursor().0, 0);
    }

    #[test]
    fn erase_display_and_line() {
        let mut t = term(10, 3);
        t.feed(b"0123456789\r\nabcdefghij\r\nABCDEFGHIJ");
        t.feed(b"\x1b[2;4H\x1b[K"); // 2行目4列目から行末まで消去
        assert_eq!(t.row_text(1), "abc");
        t.feed(b"\x1b[1;1H\x1b[J"); // カーソルから画面末尾まで
        assert_eq!(t.screen_text(), "");
        t.feed(b"hello\x1b[2J");
        assert_eq!(t.screen_text(), "");
        assert_eq!(t.cursor(), (5, 0)); // EDはカーソルを動かさない
    }

    #[test]
    fn insert_delete_lines_and_chars() {
        let mut t = term(10, 4);
        t.feed(b"aaaa\r\nbbbb\r\ncccc\r\ndddd");
        t.feed(b"\x1b[2;1H\x1b[L"); // 2行目に空行挿入
        assert_eq!(t.row_text(1), "");
        assert_eq!(t.row_text(2), "bbbb");
        assert_eq!(t.row_text(3), "cccc");
        t.feed(b"\x1b[M"); // 削除して戻る
        assert_eq!(t.row_text(1), "bbbb");
        t.feed(b"\x1b[1;2H\x1b[2@"); // ICH
        assert_eq!(t.row_text(0), "a  aaa");
        t.feed(b"\x1b[2P"); // DCH
        assert_eq!(t.row_text(0), "aaaa");
        t.feed(b"\x1b[2X"); // ECH
        assert_eq!(t.row_text(0), "a  a");
    }

    #[test]
    fn scroll_region() {
        let mut t = term(10, 5);
        t.feed(b"1111\r\n2222\r\n3333\r\n4444\r\n5555");
        t.feed(b"\x1b[2;4r"); // スクロール領域 2-4行目、カーソルはホームへ
        assert_eq!(t.cursor(), (0, 0));
        t.feed(b"\x1b[4;1H\r\n"); // 領域下端で改行 → 領域内だけスクロール
        assert_eq!(t.row_text(0), "1111");
        assert_eq!(t.row_text(1), "3333");
        assert_eq!(t.row_text(2), "4444");
        assert_eq!(t.row_text(3), "");
        assert_eq!(t.row_text(4), "5555");
        assert_eq!(t.scrollback_len(), 0); // 領域スクロールは履歴に入らない
    }

    #[test]
    fn alt_screen_1049() {
        let mut t = term(10, 3);
        t.feed(b"main\x1b[?1049h");
        assert!(t.is_alt_screen());
        assert_eq!(t.screen_text(), "");
        t.feed(b"alt!");
        assert_eq!(t.row_text(0), "alt!");
        t.feed(b"\x1b[?1049l");
        assert!(!t.is_alt_screen());
        assert_eq!(t.row_text(0), "main");
        assert_eq!(t.cursor(), (4, 0)); // 保存カーソル復元
    }

    #[test]
    fn cursor_visibility_and_modes() {
        let mut t = term(10, 3);
        assert!(t.cursor_visible());
        t.feed(b"\x1b[?25l");
        assert!(!t.cursor_visible());
        t.feed(b"\x1b[?25h\x1b[?1h\x1b[?2004h");
        assert!(t.cursor_visible());
        assert!(t.application_cursor_keys());
        assert!(t.bracketed_paste());
    }

    #[test]
    fn wide_chars() {
        let mut t = term(10, 3);
        t.feed("あいう".as_bytes());
        assert_eq!(t.cell(0, 0).unwrap().ch, 'あ');
        assert_eq!(t.cell(0, 0).unwrap().width, 2);
        assert_eq!(t.cell(1, 0).unwrap().width, 0);
        assert_eq!(t.cell(2, 0).unwrap().ch, 'い');
        assert_eq!(t.cursor(), (6, 0));
        assert_eq!(t.row_text(0), "あいう");
        // 右端に収まらない全角は折り返す
        let mut t2 = term(5, 3);
        t2.feed("abcdあ".as_bytes());
        assert_eq!(t2.row_text(0), "abcd");
        assert_eq!(t2.row_text(1), "あ");
    }

    #[test]
    fn utf8_split_across_chunks() {
        let mut t = term(10, 3);
        let bytes = "あ".as_bytes();
        t.feed(&bytes[..1]);
        t.feed(&bytes[1..2]);
        assert_eq!(t.row_text(0), "");
        t.feed(&bytes[2..]);
        assert_eq!(t.row_text(0), "あ");
        // 不正バイトは置換文字
        t.feed(b"\xffZ");
        assert!(t.row_text(0).contains('\u{fffd}'));
    }

    #[test]
    fn osc_title_and_bell() {
        let mut t = term(10, 3);
        t.feed(b"\x1b]0;my title\x07hi");
        assert_eq!(t.title(), Some("my title"));
        assert_eq!(t.row_text(0), "hi");
        t.feed(b"\x1b]2;second\x1b\\");
        assert_eq!(t.title(), Some("second"));
        t.feed(b"\x07");
        assert!(t.take_bell());
        assert!(!t.take_bell());
    }

    #[test]
    fn tab_and_backspace() {
        let mut t = term(20, 2);
        t.feed(b"a\tb");
        assert_eq!(t.cell(8, 0).unwrap().ch, 'b');
        t.feed(b"\x08\x08c");
        assert_eq!(t.cell(7, 0).unwrap().ch, 'c');
    }

    #[test]
    fn scrollback_limit_enforced() {
        let mut t = Terminal::with_scrollback(10, 2, 5);
        for i in 0..100 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        assert_eq!(t.scrollback_len(), 5);
        // 大量出力でも上限が効く
        let big = vec![b'x'; 1_000_000];
        t.feed(&big);
        assert!(t.scrollback_len() <= 5);
    }

    #[test]
    fn dsr_response() {
        let mut t = term(10, 3);
        t.feed(b"\x1b[2;3H\x1b[6n");
        assert_eq!(t.take_responses(), b"\x1b[2;3R".to_vec());
        assert!(t.take_responses().is_empty());
    }

    #[test]
    fn resize_keeps_content() {
        let mut t = term(10, 3);
        t.feed(b"hello\r\nworld\r\nthird");
        t.resize(5, 2);
        assert_eq!(t.cols(), 5);
        assert_eq!(t.rows(), 2);
        // 上側はスクロールバックへ
        assert_eq!(t.line_text(0), "hello");
        assert_eq!(t.row_text(1), "third");
        t.resize(20, 4);
        assert_eq!(t.row_text(0), "hello"); // スクロールバックから戻る
        assert_eq!(t.row_text(2), "third");
    }

    #[test]
    fn save_restore_cursor_and_pen() {
        let mut t = term(10, 3);
        t.feed(b"\x1b[31mab\x1b7\x1b[0m\x1b[3;5Hxx\x1b8c");
        assert_eq!(t.cell(2, 0).unwrap().ch, 'c');
        assert_eq!(t.cell(2, 0).unwrap().fg, Color::Indexed(1));
    }

    #[test]
    fn insert_mode() {
        let mut t = term(10, 2);
        t.feed(b"abcd\x1b[1;2H\x1b[4hX\x1b[4l");
        assert_eq!(t.row_text(0), "aXbcd");
    }

    #[test]
    fn truncated_utf8_before_escape() {
        // マルチバイトの途中でESCが来ても、続くCSIを印字しない
        let mut t = term(20, 3);
        t.feed(&[0xe3, 0x81]); // 「あ」の途中まで
        t.feed(b"\x1b[31mred");
        assert_eq!(t.row_text(0), "\u{fffd}red");
        assert_eq!(t.cell(1, 0).unwrap().fg, Color::Indexed(1));
    }

    #[test]
    fn total_scrolled_counts_past_limit() {
        let mut t = Terminal::with_scrollback(10, 2, 3);
        for i in 0..20 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        assert_eq!(t.scrollback_len(), 3);
        // 上限到達後も累計は増え続ける（表示位置補正用）
        assert!(t.total_scrolled() > 3);
        let before = t.total_scrolled();
        t.feed(b"more\r\n");
        assert_eq!(t.total_scrolled(), before + 1);
        assert_eq!(t.scrollback_len(), 3);
    }

    #[test]
    fn indexed_palette() {
        assert_eq!(indexed_to_rgb(1), (205, 0, 0));
        assert_eq!(indexed_to_rgb(16), (0, 0, 0));
        assert_eq!(indexed_to_rgb(231), (255, 255, 255));
        assert_eq!(indexed_to_rgb(232), (8, 8, 8));
        assert_eq!(Color::Rgb(1, 2, 3).to_rgb((9, 9, 9)), (1, 2, 3));
        assert_eq!(Color::Default.to_rgb((9, 9, 9)), (9, 9, 9));
    }

    #[test]
    fn sgr_colon_underline_styles_not_misread() {
        let mut t = term(20, 2);
        // 4:3 は波線下線（斜体ではない）、4:0 は下線解除（全体リセットではない）
        t.feed(b"\x1b[31m\x1b[4:3mA\x1b[4:0mB");
        let a = t.cell(0, 0).unwrap();
        assert_eq!(a.attrs.underline_style, UnderlineStyle::Curly);
        assert!(a.attrs.underline);
        assert!(!a.attrs.italic);
        let b = t.cell(1, 0).unwrap();
        assert_eq!(b.attrs.underline_style, UnderlineStyle::None);
        assert!(!b.attrs.underline);
        assert_eq!(b.fg, Color::Indexed(1)); // 赤は残る
        // 4:2 二重線、24で解除
        t.feed(b"\x1b[4:2mC\x1b[24mD");
        assert_eq!(
            t.cell(2, 0).unwrap().attrs.underline_style,
            UnderlineStyle::Double
        );
        assert_eq!(
            t.cell(3, 0).unwrap().attrs.underline_style,
            UnderlineStyle::None
        );
    }

    #[test]
    fn sgr_incomplete_extended_color_not_misread() {
        let mut t = term(20, 2);
        // 不完全な真色指定: 後続の 2/10/20 を dim 等と誤解釈しない
        t.feed(b"\x1b[38;2;10;20mA");
        let a = t.cell(0, 0).unwrap();
        assert_eq!(a.fg, Color::Default);
        assert!(!a.attrs.dim);
        // コロン形式の不完全指定も同様
        t.feed(b"\x1b[38:2::1:2mB\x1b[38:5mC");
        assert_eq!(t.cell(1, 0).unwrap().fg, Color::Default);
        assert_eq!(t.cell(2, 0).unwrap().fg, Color::Default);
        // 下線色 58 / 59
        t.feed(b"\x1b[4;58;2;1;2;3mD\x1b[59mE");
        assert_eq!(
            t.cell(3, 0).unwrap().attrs.underline_color,
            Color::Rgb(1, 2, 3)
        );
        assert_eq!(t.cell(4, 0).unwrap().attrs.underline_color, Color::Default);
    }

    #[test]
    fn huge_csi_params_do_not_run_away() {
        let mut t = term(10, 3);
        // 以前はタブ前進が約10億回ループしていた
        t.feed(b"\x1b[999999999I");
        assert_eq!(t.cursor().0, 9);
        t.feed(b"\x1b[999999999Z");
        assert_eq!(t.cursor().0, 0);
        t.feed(b"A\x1b[999999999b"); // REPも画面容量で頭打ち
        assert!(t.scrollback_len() <= 5000);
    }

    #[test]
    fn dsr_responses_capped() {
        let mut t = term(10, 3);
        let query = b"\x1b[6n".repeat(10000);
        t.feed(&query);
        assert!(t.take_responses().len() <= MAX_RESPONSE_BYTES);
    }

    #[test]
    fn resize_reflows_wrapped_lines() {
        let mut t = term(10, 4);
        t.feed(b"0123456789ABCDE\r\nshort\r\n");
        assert_eq!(t.row_text(0), "0123456789");
        assert_eq!(t.row_text(1), "ABCDE");
        assert!(t.line_wrapped(1));
        assert!(!t.line_wrapped(2));
        // コピーでは折り返し位置に改行が入らない
        assert_eq!(t.copy_text(0, 2), "0123456789ABCDE\nshort");
        // 広げると1行に戻る
        t.resize(20, 4);
        assert_eq!(t.row_text(0), "0123456789ABCDE");
        assert_eq!(t.row_text(1), "short");
        // 狭めると再び折り返す（内容は失われない）
        t.resize(5, 6);
        assert_eq!(t.row_text(0), "01234");
        assert_eq!(t.row_text(1), "56789");
        assert_eq!(t.row_text(2), "ABCDE");
        assert_eq!(t.row_text(3), "short");
        assert_eq!(t.copy_text(0, 3), "0123456789ABCDE\nshort");
        // 元に戻す
        t.resize(10, 4);
        assert_eq!(t.row_text(0), "0123456789");
        assert_eq!(t.row_text(1), "ABCDE");
    }

    #[test]
    fn resize_narrow_keeps_scrollback_content() {
        let mut t = Terminal::with_scrollback(10, 2, 100);
        for i in 0..5 {
            t.feed(format!("line-{i}-0123456789\r\n").as_bytes());
        }
        let before: Vec<String> = (0..t.total_rows()).map(|i| t.line_text(i)).collect();
        t.resize(6, 2);
        // 狭めても論理行としては全て残る
        let joined = t.copy_text(0, t.total_rows() - 1);
        for line in before.iter().filter(|l| !l.is_empty()) {
            assert!(
                joined.contains(line.as_str()),
                "lost {line:?} in {joined:?}"
            );
        }
        t.resize(10, 2);
        let after: Vec<String> = (0..t.total_rows())
            .map(|i| t.line_text(i))
            .filter(|l| !l.is_empty())
            .collect();
        let before: Vec<String> = before.into_iter().filter(|l| !l.is_empty()).collect();
        assert_eq!(after, before);
    }

    #[test]
    fn alt_screen_1049_does_not_clobber_decsc() {
        let mut t = term(20, 3);
        // DECSCで (2,0)・赤を保存
        t.feed(b"ab\x1b[31m\x1b7");
        t.feed(b"\x1b[0m\r\nmain");
        // 1049で代替画面へ。離脱時は入る前の位置・ペンへ戻る
        t.feed(b"\x1b[?1049h\x1b[32malt\x1b[?1049l");
        assert_eq!(t.row_text(1), "main");
        assert_eq!(t.cursor(), (4, 1));
        t.feed(b"X");
        assert_eq!(t.cell(4, 1).unwrap().fg, Color::Default);
        // DECSCの保存内容は生きている
        t.feed(b"\x1b8Y");
        assert_eq!(t.cell(2, 0).unwrap().ch, 'Y');
        assert_eq!(t.cell(2, 0).unwrap().fg, Color::Indexed(1));
    }

    #[test]
    fn dec_graphics_charset() {
        let mut t = term(20, 2);
        t.feed(b"\x1b(0lqk\x1b(Babc");
        assert_eq!(t.row_text(0), "┌─┐abc");
        // G1指定＋SO/SI
        t.feed(b"\r\n\x1b)0\x0ex\x0fy");
        assert_eq!(t.row_text(1), "│y");
    }

    #[test]
    fn rep_repeats_last_char() {
        let mut t = term(20, 2);
        t.feed(b"A\x1b[4bB\x1b[2b");
        assert_eq!(t.row_text(0), "AAAAABBB");
    }

    #[test]
    fn left_right_margins() {
        let mut t = term(10, 3);
        t.feed(b"\x1b[?69h\x1b[3;8s"); // 左3列目〜右8列目（1始まり）
        assert_eq!(t.cursor(), (2, 0)); // ホームは左マージン
        t.feed(b"0123456789");
        // マージン幅6で折り返す
        assert_eq!(t.row_text(0), "  012345");
        assert_eq!(t.row_text(1), "  6789");
        t.feed(b"\rX");
        assert_eq!(t.cell(2, 1).unwrap().ch, 'X');
        // マージン解除
        t.feed(b"\x1b[?69l\x1b[1;1HY");
        assert_eq!(t.cell(0, 0).unwrap().ch, 'Y');
    }

    #[test]
    fn osc52_clipboard_and_query() {
        let mut t = term(10, 2);
        t.feed(b"\x1b]52;c;aGVsbG8=\x07"); // "hello"
        assert_eq!(t.take_clipboard().as_deref(), Some("hello"));
        assert_eq!(t.take_clipboard(), None);
        t.set_clipboard_for_query(Some("world".to_string()));
        t.feed(b"\x1b]52;c;?\x07");
        assert_eq!(t.take_responses(), b"\x1b]52;c;d29ybGQ=\x07".to_vec());
    }

    #[test]
    fn osc8_hyperlink_and_osc7_cwd() {
        let mut t = term(20, 2);
        t.feed(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ plain");
        let link = t.cell(0, 0).unwrap();
        assert_ne!(link.hyperlink, 0);
        assert_eq!(t.hyperlink_uri(link.hyperlink), Some("https://example.com"));
        assert_eq!(t.cell(5, 0).unwrap().hyperlink, 0);
        t.feed(b"\x1b]7;file://host/home/user/my%20dir\x07");
        assert_eq!(t.cwd(), Some("/home/user/my dir"));
    }

    #[test]
    fn cursor_shape_and_sync_output_and_decrqm() {
        let mut t = term(10, 2);
        t.feed(b"\x1b[5 q");
        assert_eq!(t.cursor_shape(), CursorShape::Bar);
        assert!(t.cursor_blinking());
        t.feed(b"\x1b[2 q");
        assert_eq!(t.cursor_shape(), CursorShape::Block);
        assert!(!t.cursor_blinking());
        assert!(!t.synchronized_output());
        t.feed(b"\x1b[?2026h");
        assert!(t.synchronized_output());
        t.feed(b"\x1b[?2026$p");
        assert_eq!(t.take_responses(), b"\x1b[?2026;1$y".to_vec());
        t.feed(b"\x1b[?2026l\x1b[?2026$p\x1b[?9999$p");
        assert_eq!(t.take_responses(), b"\x1b[?2026;2$y\x1b[?9999;0$y".to_vec());
    }

    #[test]
    fn mouse_and_focus_report_encoding() {
        let mut t = term(80, 24);
        let press = MouseEvent {
            button: MouseButton::Left,
            col: 9,
            row: 4,
            pressed: true,
            motion: false,
            shift: false,
            alt: false,
            ctrl: false,
        };
        // モード無効時はレポートしない
        assert_eq!(t.encode_mouse_event(press), None);
        assert_eq!(t.encode_focus_event(true), None);
        t.feed(b"\x1b[?1000h\x1b[?1006h\x1b[?1004h");
        assert!(t.mouse_reporting());
        assert_eq!(t.mouse_mode(), MouseMode::Normal);
        assert_eq!(t.mouse_encoding(), MouseEncoding::Sgr);
        assert_eq!(
            t.encode_mouse_event(press).unwrap(),
            b"\x1b[<0;10;5M".to_vec()
        );
        let release = MouseEvent {
            pressed: false,
            ..press
        };
        assert_eq!(
            t.encode_mouse_event(release).unwrap(),
            b"\x1b[<0;10;5m".to_vec()
        );
        // 1000では移動をレポートしない
        let motion = MouseEvent {
            motion: true,
            ..press
        };
        assert_eq!(t.encode_mouse_event(motion), None);
        t.feed(b"\x1b[?1002h");
        assert_eq!(
            t.encode_mouse_event(motion).unwrap(),
            b"\x1b[<32;10;5M".to_vec()
        );
        // ホイール＋修飾キー
        let wheel = MouseEvent {
            button: MouseButton::WheelDown,
            ctrl: true,
            ..press
        };
        assert_eq!(
            t.encode_mouse_event(wheel).unwrap(),
            b"\x1b[<81;10;5M".to_vec()
        );
        assert_eq!(t.encode_focus_event(true).unwrap(), b"\x1b[I".to_vec());
        assert_eq!(t.encode_focus_event(false).unwrap(), b"\x1b[O".to_vec());
        // 旧形式エンコーディング
        t.feed(b"\x1b[?1006l");
        assert_eq!(t.mouse_encoding(), MouseEncoding::Legacy);
        assert_eq!(
            t.encode_mouse_event(press).unwrap(),
            vec![0x1b, b'[', b'M', 32, 42, 37]
        );
        t.feed(b"\x1b[?1002l\x1b[?1004l");
        assert!(!t.mouse_reporting());
        assert_eq!(t.encode_mouse_event(press), None);
    }

    #[test]
    fn combining_chars_attach_to_base_cell() {
        let mut t = term(10, 2);
        t.feed("e\u{301}x".as_bytes());
        let cell = t.cell(0, 0).unwrap();
        assert_eq!(cell.ch, 'e');
        assert_eq!(cell.combining[0], '\u{301}');
        assert_eq!(t.row_text(0), "e\u{301}x");
        assert_eq!(t.cursor(), (2, 0));
        // 先頭の結合文字も捨てない
        let mut t2 = term(10, 2);
        t2.feed("\u{3099}".as_bytes());
        assert_eq!(t2.cell(0, 0).unwrap().combining[0], '\u{3099}');
    }

    #[test]
    fn palette_and_default_color_osc() {
        let mut t = term(10, 2);
        t.feed(b"\x1b]4;1;rgb:ff/00/00\x07");
        assert_eq!(t.palette_color(1), Some((255, 0, 0)));
        assert_eq!(
            t.resolve_color(Color::Indexed(1), true, (0, 0, 0)),
            (255, 0, 0)
        );
        t.feed(b"\x1b]4;1;?\x07");
        assert_eq!(
            t.take_responses(),
            b"\x1b]4;1;rgb:ffff/0000/0000\x07".to_vec()
        );
        t.feed(b"\x1b]104;1\x07");
        assert_eq!(t.palette_color(1), None);
        t.set_default_colors(Some((10, 20, 30)), None);
        t.feed(b"\x1b]10;?\x07");
        assert_eq!(
            t.take_responses(),
            b"\x1b]10;rgb:0a0a/1414/1e1e\x07".to_vec()
        );
    }

    #[test]
    fn kitty_keyboard_flags_and_xtversion() {
        let mut t = term(10, 2);
        t.feed(b"\x1b[>5u");
        assert_eq!(t.keyboard_flags(), 5);
        t.feed(b"\x1b[?u");
        assert_eq!(t.take_responses(), b"\x1b[?5u".to_vec());
        t.feed(b"\x1b[<u");
        assert_eq!(t.keyboard_flags(), 0);
        t.feed(b"\x1b[>q");
        assert!(String::from_utf8_lossy(&t.take_responses()).contains("SagamiCode"));
    }

    #[test]
    fn bracketed_paste_encoding_sanitizes() {
        let mut t = term(10, 2);
        assert_eq!(t.encode_paste("hi"), b"hi".to_vec());
        t.feed(b"\x1b[?2004h");
        assert_eq!(
            t.encode_paste("a\x1b[201~b"),
            b"\x1b[200~ab\x1b[201~".to_vec()
        );
    }
}
