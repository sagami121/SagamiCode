//! SagamiCodeのターミナル: PTYセッション＋ANSI/VTエミュレーション。
//!
//! GPUIには依存しない。UI側は次の流れで使う:
//!
//! 1. [`PtySession::spawn`] でシェルを起動し、出力Receiverを受け取る
//!    （上限付きチャネル。満杯時は子へ背圧がかかるので、受け取った
//!    分は捨てずに処理し続けること）
//! 2. 届いたバイトを [`Terminal::feed`] に流し込み、
//!    [`Terminal::take_responses`] があればPTYへ書き戻す
//! 3. [`Terminal::screen`] / [`Terminal::line`] のセル格子を描画する
//!    （折り返し継続行は [`Terminal::line_wrapped`]、コピーは
//!    [`Terminal::copy_text`]、結合文字はセルの `combining`）
//! 4. キー入力は [`PtySession::write`]（非同期キュー経由で
//!    ブロックしない）、マウス/フォーカスは
//!    [`Terminal::encode_mouse_event`] /
//!    [`Terminal::encode_focus_event`]、貼り付けは
//!    [`Terminal::encode_paste`] で整えてから送る
//! 5. サイズ変更は [`Terminal::resize`] と [`PtySession::resize`]
//!    の両方へ通知する（列数変更時は内容をリフローする）

pub mod pty;
pub mod terminal;
pub mod width;

pub use pty::{
    MAX_PTY_COLS, MAX_PTY_ROWS, OUTPUT_CHANNEL_CAPACITY, PtyConfig, PtySession,
    WRITE_QUEUE_CAPACITY_BYTES, default_shell,
};
pub use terminal::{
    Attrs, Cell, Color, CursorShape, DEFAULT_SCROLLBACK_LINES, MAX_COLS, MAX_RESPONSE_BYTES,
    MAX_ROWS, MouseButton, MouseEncoding, MouseEvent, MouseMode, Terminal, UnderlineStyle,
    indexed_to_rgb,
};
