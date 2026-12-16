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
const MAX_OSC_BYTES: usize = 8192;
const MAX_CSI_BYTES: usize = 1024;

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
    pub underline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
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
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::EMPTY,
            width: 1,
        }
    }
}

impl Cell {
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' && self.width == 1
    }
}

/// 現在の描画ペン（SGR状態）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Pen {
    fg: Color,
    bg: Color,
    attrs: Attrs,
}

#[derive(Debug, Clone, Copy)]
struct SavedCursor {
    col: usize,
    row: usize,
    pen: Pen,
    wrap_pending: bool,
}

/// 代替スクリーンへ入る前の主画面の退避。
struct SavedScreen {
    grid: Vec<Vec<Cell>>,
    cursor: SavedCursor,
    scroll_top: usize,
    scroll_bottom: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum ParserState {
    Ground,
    Esc,
    /// ESC ( X / ESC ) X 等。残り1バイトを読み飛ばす。
    Charset,
    /// ESC # X 等。残り1バイトを読み飛ばす（#8 だけ特別扱い）。
    EscHash,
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
    StringSeq {
        esc: bool,
    },
}

/// ターミナルエミュレーション本体。
pub struct Terminal {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<Cell>>,
    scrollback: VecDeque<Vec<Cell>>,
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
    bracketed_paste: bool,
    mouse_reporting: bool,
    focus_reporting: bool,
    tab_stops: Vec<bool>,
    title: Option<String>,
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
            scrollback: VecDeque::new(),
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
            bracketed_paste: false,
            mouse_reporting: false,
            focus_reporting: false,
            tab_stops: default_tab_stops(cols),
            title: None,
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

    /// マウスレポート（?1000/1002/1003 のいずれか有効）。
    pub fn mouse_reporting(&self) -> bool {
        self.mouse_reporting
    }

    /// フォーカスレポート（?1004）。
    pub fn focus_reporting(&self) -> bool {
        self.focus_reporting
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

    /// グリッドをリサイズする。内容は可能な範囲で保持する
    /// （行が減れば上側をスクロールバックへ、増えればスクロールバックから戻す）。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.clamp(1, MAX_COLS);
        let rows = rows.clamp(1, MAX_ROWS);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.generation += 1;
        // 列幅を先に揃える（スクロールバック含む）
        if cols != self.cols {
            for row in self.grid.iter_mut().chain(self.scrollback.iter_mut()) {
                resize_row(row, cols);
            }
            if let Some(alt) = &mut self.alt {
                for row in alt.grid.iter_mut() {
                    resize_row(row, cols);
                }
            }
            self.tab_stops = default_tab_stops(cols);
            self.cols = cols;
        }
        if rows < self.rows {
            let excess = self.rows - rows;
            // カーソル行を画面内に残すため上側を送り出す
            let push = excess.min(self.cursor_row);
            if self.alt.is_none() {
                let drained: Vec<Vec<Cell>> = self.grid.drain(..push).collect();
                for row in drained {
                    self.push_scrollback(row);
                }
            } else {
                self.grid.drain(..push);
            }
            self.cursor_row -= push;
            self.grid.truncate(rows);
            while self.grid.len() < rows {
                self.grid.push(vec![Cell::default(); self.cols]);
            }
        } else if rows > self.rows {
            let mut need = rows - self.rows;
            // スクロールバック末尾から行を画面上部へ戻す（主画面のみ）
            if self.alt.is_none() {
                let take = need.min(self.scrollback.len());
                let mut restored: Vec<Vec<Cell>> = Vec::with_capacity(take);
                for _ in 0..take {
                    if let Some(row) = self.scrollback.pop_back() {
                        restored.push(row);
                    }
                }
                restored.reverse();
                let restored_len = restored.len();
                restored.append(&mut self.grid);
                self.grid = restored;
                self.cursor_row += restored_len;
                need -= restored_len;
            }
            for _ in 0..need {
                self.grid.push(vec![Cell::default(); self.cols]);
            }
        }
        self.rows = rows;
        self.cursor_col = self.cursor_col.min(self.cols - 1);
        self.cursor_row = self.cursor_row.min(self.rows - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
        if let Some(alt) = &mut self.alt {
            // 退避中の主画面も同じ大きさに揃える
            alt.grid.resize(rows, vec![Cell::default(); self.cols]);
            alt.cursor.col = alt.cursor.col.min(self.cols - 1);
            alt.cursor.row = alt.cursor.row.min(rows - 1);
            alt.scroll_top = 0;
            alt.scroll_bottom = rows - 1;
        }
    }

    /// 画面・スクロールバック・モードを初期化（RIS相当）。
    pub fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let limit = self.scrollback_limit;
        let generation = self.generation;
        let total_scrolled = self.total_scrolled;
        *self = Terminal::with_scrollback(cols, rows, limit);
        self.generation = generation + 1;
        self.total_scrolled = total_scrolled;
    }

    // ---- パーサ内部 ----

    fn feed_byte(&mut self, byte: u8) {
        match std::mem::replace(&mut self.state, ParserState::Ground) {
            ParserState::Ground => self.ground_byte(byte),
            ParserState::Esc => self.esc_byte(byte),
            ParserState::Charset => {
                // 文字集合指定は読み飛ばす（UTF-8前提なのでDEC特殊文字は未対応）
            }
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
            ParserState::StringSeq { esc } => {
                if esc {
                    if byte != b'\\' {
                        self.esc_byte(byte);
                    }
                } else if byte == 0x07 {
                    // BEL終端（APC等でも一応受ける）
                } else if byte == 0x1b {
                    self.state = ParserState::StringSeq { esc: true };
                } else {
                    self.state = ParserState::StringSeq { esc: false };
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
                self.cursor_col = 0;
            }
            0x0e | 0x0f => {} // SO/SI: 文字集合切替は未対応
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
                self.state = ParserState::StringSeq { esc: false };
            }
            b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' => {
                self.state = ParserState::Charset;
            }
            b'#' => self.state = ParserState::EscHash,
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.line_feed(), // IND
            b'E' => {
                // NEL
                self.cursor_col = 0;
                self.line_feed();
            }
            b'H' => {
                // HTS
                if self.cursor_col < self.tab_stops.len() {
                    self.tab_stops[self.cursor_col] = true;
                }
            }
            b'M' => self.reverse_index(), // RI
            b'c' => self.reset(),         // RIS
            b'=' | b'>' => {}             // DECKPAM/DECKPNM
            b'\\' => {}                   // ST単独
            _ => {}
        }
    }

    fn dispatch_osc(&mut self, buf: &[u8]) {
        let text = String::from_utf8_lossy(buf);
        let mut parts = text.splitn(2, ';');
        let code = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        match code {
            "0" | "1" | "2" => {
                self.title = if rest.is_empty() {
                    None
                } else {
                    Some(rest.to_string())
                };
            }
            _ => {} // ハイパーリンク(8)・クリップボード(52)等は読み飛ばす
        }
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
            match final_byte {
                b'h' => self.set_private_modes(&params, true),
                b'l' => self.set_private_modes(&params, false),
                _ => {}
            }
            return;
        }
        if marker == b'>' {
            if final_byte == b'c' {
                // DA2
                self.responses.extend_from_slice(b"\x1b[>0;0;0c");
            }
            return;
        }
        if marker != 0 {
            return; // = < 等は未対応
        }
        if !intermediate.is_empty() {
            // カーソル形状 (CSI Ps SP q) 等は読み飛ばす
            return;
        }
        match final_byte {
            b'A' => self.move_cursor(0, -(p(0, 1) as isize)), // CUU
            b'B' | b'e' => self.move_cursor(0, p(0, 1) as isize), // CUD / VPR
            b'C' | b'a' => self.move_cursor(p(0, 1) as isize, 0), // CUF / HPR
            b'D' => self.move_cursor(-(p(0, 1) as isize), 0), // CUB
            b'E' => {
                // CNL
                self.cursor_col = 0;
                self.move_cursor(0, p(0, 1) as isize);
            }
            b'F' => {
                // CPL
                self.cursor_col = 0;
                self.move_cursor(0, -(p(0, 1) as isize));
            }
            b'G' | b'`' => {
                // CHA / HPA
                self.wrap_pending = false;
                self.cursor_col = (p(0, 1) - 1).min(self.cols - 1);
            }
            b'H' | b'f' => {
                // CUP / HVP
                self.set_cursor(p(1, 1) - 1, p(0, 1) - 1);
            }
            b'I' => self.tab_forward(p(0, 1)),  // CHT
            b'J' => self.erase_display(p0(0)),  // ED
            b'K' => self.erase_line(p0(0)),     // EL
            b'L' => self.insert_lines(p(0, 1)), // IL
            b'M' => self.delete_lines(p(0, 1)), // DL
            b'P' => self.delete_chars(p(0, 1)), // DCH
            b'S' => self.scroll_up(p(0, 1)),    // SU
            b'T' => self.scroll_down(p(0, 1)),  // SD
            b'X' => self.erase_chars(p(0, 1)),  // ECH
            b'Z' => self.tab_backward(p(0, 1)), // CBT
            b'b' => {}                          // REP 未対応
            b'c' => {
                // DA1: VT220相当として応答
                self.responses.extend_from_slice(b"\x1b[?62c");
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
                    5 => self.responses.extend_from_slice(b"\x1b[0n"),
                    6 => {
                        let resp = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                        self.responses.extend_from_slice(resp.as_bytes());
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
                if top < bottom && bottom < self.rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else if params.is_empty() {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.set_cursor(0, 0);
            }
            b's' => self.save_cursor(), // SCP（パラメータ付きは別用途だが無視して保存）
            b'u' => {
                if params_raw.is_empty() {
                    self.restore_cursor();
                }
                // パラメータ付きはKittyキーボード等。未対応で読み飛ばす
            }
            b'@' => self.insert_blank_chars(p(0, 1)), // ICH
            _ => {}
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
                Some(12) => {} // カーソル点滅
                Some(25) => self.cursor_visible = on,
                Some(47) | Some(1047) => {
                    if on {
                        self.enter_alt_screen(false);
                    } else {
                        self.leave_alt_screen(false);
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
                    if on {
                        self.save_cursor();
                        self.enter_alt_screen(true);
                    } else {
                        self.leave_alt_screen(true);
                        self.restore_cursor();
                    }
                }
                Some(1000) | Some(1002) | Some(1003) => self.mouse_reporting = on,
                Some(1004) => self.focus_reporting = on,
                Some(2004) => self.bracketed_paste = on,
                _ => {}
            }
        }
    }

    fn enter_alt_screen(&mut self, clear: bool) {
        if self.alt.is_some() {
            return;
        }
        let saved = SavedScreen {
            grid: std::mem::replace(
                &mut self.grid,
                vec![vec![Cell::default(); self.cols]; self.rows],
            ),
            cursor: SavedCursor {
                col: self.cursor_col,
                row: self.cursor_row,
                pen: self.pen,
                wrap_pending: self.wrap_pending,
            },
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
        };
        self.alt = Some(saved);
        if clear {
            self.cursor_col = 0;
            self.cursor_row = 0;
        }
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.wrap_pending = false;
    }

    fn leave_alt_screen(&mut self, _clear: bool) {
        if let Some(saved) = self.alt.take() {
            self.grid = saved.grid;
            // リサイズで大きさが変わっていた場合に備えて揃える
            self.grid
                .resize(self.rows, vec![Cell::default(); self.cols]);
            for row in self.grid.iter_mut() {
                resize_row(row, self.cols);
            }
            self.cursor_col = saved.cursor.col.min(self.cols - 1);
            self.cursor_row = saved.cursor.row.min(self.rows - 1);
            self.pen = saved.cursor.pen;
            self.wrap_pending = saved.cursor.wrap_pending;
            self.scroll_top = saved.scroll_top.min(self.rows - 1);
            self.scroll_bottom = saved.scroll_bottom.min(self.rows - 1);
            if self.scroll_bottom <= self.scroll_top {
                self.scroll_top = 0;
                self.scroll_bottom = self.rows - 1;
            }
        }
    }

    fn apply_sgr(&mut self, params_raw: &[u8]) {
        // ';' と ':' 両対応（38:2::r:g:b 形式含む）。空パラメータは 0。
        let text = std::str::from_utf8(params_raw).unwrap_or("");
        let mut tokens: Vec<Option<u32>> = Vec::new();
        if text.is_empty() {
            tokens.push(Some(0));
        } else {
            for part in text.split([';', ':']) {
                if part.is_empty() {
                    tokens.push(None);
                } else {
                    tokens.push(part.parse::<u32>().ok());
                }
            }
        }
        let mut i = 0;
        while i < tokens.len() {
            let code = tokens[i].unwrap_or(0);
            match code {
                0 => self.pen = Pen::default(),
                1 => self.pen.attrs.bold = true,
                2 => self.pen.attrs.dim = true,
                3 => self.pen.attrs.italic = true,
                4 => self.pen.attrs.underline = true,
                5 | 6 => self.pen.attrs.blink = true,
                7 => self.pen.attrs.reverse = true,
                8 => self.pen.attrs.hidden = true,
                9 => self.pen.attrs.strikethrough = true,
                21 | 22 => {
                    self.pen.attrs.bold = false;
                    self.pen.attrs.dim = false;
                }
                23 => self.pen.attrs.italic = false,
                24 => self.pen.attrs.underline = false,
                25 => self.pen.attrs.blink = false,
                27 => self.pen.attrs.reverse = false,
                28 => self.pen.attrs.hidden = false,
                29 => self.pen.attrs.strikethrough = false,
                30..=37 => self.pen.fg = Color::Indexed((code - 30) as u8),
                38 => {
                    if let Some((color, consumed)) = parse_extended_color(&tokens[i + 1..]) {
                        self.pen.fg = color;
                        i += consumed;
                    }
                }
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((code - 40) as u8),
                48 => {
                    if let Some((color, consumed)) = parse_extended_color(&tokens[i + 1..]) {
                        self.pen.bg = color;
                        i += consumed;
                    }
                }
                49 => self.pen.bg = Color::Default,
                58 => {
                    // 下線色。読み飛ばす
                    if let Some((_, consumed)) = parse_extended_color(&tokens[i + 1..]) {
                        i += consumed;
                    }
                }
                59 => {}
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
        }
    }

    fn print_char(&mut self, ch: char) {
        let width = char_cell_width(ch);
        if width == 0 {
            return; // 結合文字等は単独セルを持たない
        }
        if self.wrap_pending {
            self.wrap_pending = false;
            if self.autowrap {
                self.cursor_col = 0;
                self.line_feed();
            }
        }
        if width == 2 && self.cursor_col + 1 >= self.cols {
            // 全角が右端に収まらない: 行末を空白にして折り返す
            if self.cols >= 2 && self.autowrap {
                let (col, row) = (self.cursor_col, self.cursor_row);
                self.clear_wide_at(col, row);
                self.grid[row][col] = self.blank_cell();
                self.cursor_col = 0;
                self.line_feed();
            } else if self.cols < 2 {
                return;
            } else {
                // autowrap無効時は右端で切り捨て
                return;
            }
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
        };
        if width == 2 {
            self.grid[row][col + 1] = Cell {
                ch: ' ',
                fg: self.pen.fg,
                bg: self.pen.bg,
                attrs: self.pen.attrs,
                width: 0,
            };
        }
        let next = col + width;
        if next >= self.cols {
            self.cursor_col = self.cols - 1;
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
            if self.scroll_top == 0 && self.alt.is_none() {
                self.push_scrollback(row);
            }
            self.grid.insert(self.scroll_bottom, vec![blank; self.cols]);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        let n = n.min(self.scroll_bottom - self.scroll_top + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.scroll_bottom);
            self.grid.insert(self.scroll_top, vec![blank; self.cols]);
        }
    }

    fn push_scrollback(&mut self, row: Vec<Cell>) {
        self.total_scrolled += 1;
        if self.scrollback_limit == 0 {
            return;
        }
        self.scrollback.push_back(row);
        self.trim_scrollback();
    }

    fn trim_scrollback(&mut self) {
        while self.scrollback.len() > self.scrollback_limit {
            self.scrollback.pop_front();
        }
    }

    fn move_cursor(&mut self, dx: isize, dy: isize) {
        self.wrap_pending = false;
        self.cursor_col = (self.cursor_col as isize + dx).clamp(0, self.cols as isize - 1) as usize;
        self.cursor_row = (self.cursor_row as isize + dy).clamp(0, self.rows as isize - 1) as usize;
    }

    fn set_cursor(&mut self, col: usize, row: usize) {
        self.wrap_pending = false;
        if self.origin_mode {
            self.cursor_col = col.min(self.cols - 1);
            self.cursor_row = (self.scroll_top + row).min(self.scroll_bottom);
        } else {
            self.cursor_col = col.min(self.cols - 1);
            self.cursor_row = row.min(self.rows - 1);
        }
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = Some(SavedCursor {
            col: self.cursor_col,
            row: self.cursor_row,
            pen: self.pen,
            wrap_pending: self.wrap_pending,
        });
    }

    fn restore_cursor(&mut self) {
        if let Some(saved) = self.saved_cursor {
            self.cursor_col = saved.col.min(self.cols - 1);
            self.cursor_row = saved.row.min(self.rows - 1);
            self.pen = saved.pen;
            self.wrap_pending = saved.wrap_pending;
        }
    }

    fn tab_forward(&mut self, n: usize) {
        self.wrap_pending = false;
        for _ in 0..n {
            let mut col = self.cursor_col + 1;
            while col < self.cols && !self.tab_stops.get(col).copied().unwrap_or(false) {
                col += 1;
            }
            self.cursor_col = col.min(self.cols - 1);
        }
    }

    fn tab_backward(&mut self, n: usize) {
        self.wrap_pending = false;
        for _ in 0..n {
            if self.cursor_col == 0 {
                break;
            }
            let mut col = self.cursor_col - 1;
            while col > 0 && !self.tab_stops.get(col).copied().unwrap_or(false) {
                col -= 1;
            }
            self.cursor_col = col;
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let blank = self.blank_cell();
        match mode {
            0 => {
                self.erase_line(0);
                for row in (self.cursor_row + 1)..self.rows {
                    self.grid[row] = vec![blank; self.cols];
                }
            }
            1 => {
                self.erase_line(1);
                for row in 0..self.cursor_row {
                    self.grid[row] = vec![blank; self.cols];
                }
            }
            2 => {
                for row in self.grid.iter_mut() {
                    *row = vec![blank; self.cols];
                }
            }
            3 => {
                for row in self.grid.iter_mut() {
                    *row = vec![blank; self.cols];
                }
                self.scrollback.clear();
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let (start, end) = match mode {
            0 => (self.cursor_col, self.cols),
            1 => (0, (self.cursor_col + 1).min(self.cols)),
            2 => (0, self.cols),
            _ => return,
        };
        // 全角の相方が範囲外に残らないよう先に潰す
        if start > 0 {
            self.clear_wide_at(start, row);
        }
        if end < self.cols {
            self.clear_wide_at(end - 1, row);
        }
        for col in start..end {
            self.grid[row][col] = blank;
        }
    }

    fn erase_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let end = (self.cursor_col + n).min(self.cols);
        self.clear_wide_at(self.cursor_col, row);
        if end > self.cursor_col {
            self.clear_wide_at(end - 1, row);
        }
        for col in self.cursor_col..end {
            self.grid[row][col] = blank;
        }
    }

    fn insert_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.scroll_bottom);
            self.grid.insert(self.cursor_row, vec![blank; self.cols]);
        }
        self.cursor_col = 0;
    }

    fn delete_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.blank_cell();
        for _ in 0..n {
            self.grid.remove(self.cursor_row);
            self.grid.insert(self.scroll_bottom, vec![blank; self.cols]);
        }
        self.cursor_col = 0;
    }

    fn insert_blank_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let n = n.min(self.cols - self.cursor_col);
        self.clear_wide_at(self.cursor_col, row);
        for _ in 0..n {
            self.grid[row].pop();
            self.grid[row].insert(self.cursor_col, blank);
        }
        // 右端で全角が割れたら潰す
        if self.grid[row][self.cols - 1].width == 2 {
            self.grid[row][self.cols - 1] = blank;
        }
    }

    fn delete_chars(&mut self, n: usize) {
        let blank = self.blank_cell();
        let row = self.cursor_row;
        let n = n.min(self.cols - self.cursor_col);
        self.clear_wide_at(self.cursor_col, row);
        for _ in 0..n {
            self.grid[row].remove(self.cursor_col);
            self.grid[row].push(blank);
        }
        // 削除境界で全角が割れたら潰す
        if self.cursor_col > 0 && self.grid[row][self.cursor_col].width == 0 {
            self.grid[row][self.cursor_col] = blank;
        }
        if self.grid[row][self.cols - 1].width == 2 {
            self.grid[row][self.cols - 1] = blank;
        }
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
}

fn cells_to_text(cells: &[Cell]) -> String {
    let mut s = String::new();
    for cell in cells {
        if cell.width == 0 {
            continue;
        }
        s.push(cell.ch);
    }
    s.trim_end().to_string()
}

/// CSIパラメータ列を `;` 区切りで読む。空は None。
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
                head.parse::<u32>().ok()
            }
        })
        .collect()
}

/// 38/48 の後続（5;n / 2;r;g;b / 2::r;g;b）を読む。
/// 戻り値は (色, 消費したトークン数)。
fn parse_extended_color(tokens: &[Option<u32>]) -> Option<(Color, usize)> {
    match tokens.first().copied().flatten()? {
        5 => {
            let n = tokens.get(1).copied().flatten()?;
            Some((Color::Indexed(n.min(255) as u8), 2))
        }
        2 => {
            // 2;r;g;b と 2::r;g;b（色空間IDが空）の両対応
            let mut idx = 1;
            if tokens.get(idx).copied().flatten().is_none() {
                idx += 1; // 色空間ID（空）を飛ばす
            }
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
}
