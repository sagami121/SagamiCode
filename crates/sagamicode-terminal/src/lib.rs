//! SagamiCodeのターミナル: PTYセッション＋ANSI/VTエミュレーション。
//!
//! GPUIには依存しない。UI側は次の流れで使う:
//!
//! 1. [`PtySession::spawn`] でシェルを起動し、出力Receiverを受け取る
//! 2. 届いたバイトを [`Terminal::feed`] に流し込み、
//!    [`Terminal::take_responses`] があればPTYへ書き戻す
//! 3. [`Terminal::screen`] / [`Terminal::line`] のセル格子を描画する
//! 4. キー入力は [`PtySession::write`]、サイズ変更は
//!    [`Terminal::resize`] と [`PtySession::resize`] の両方へ通知する

pub mod pty;
pub mod terminal;
pub mod width;

pub use pty::{PtyConfig, PtySession, default_shell};
pub use terminal::{Attrs, Cell, Color, DEFAULT_SCROLLBACK_LINES, Terminal, indexed_to_rgb};
