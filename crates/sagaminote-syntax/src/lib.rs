//! 汎用シンタックスハイライト用トークナイザ。
//!
//! 外部クレート依存なし（std のみ）の自前実装。行単位 API で、
//! 複数行コメント・複数行文字列などの状態を [`State`] として
//! 行から行へ持ち回る。色付けは呼び出し側（UI）が決める。
//!
//! 対応言語: Rust / TOML / JSON / Markdown / Python / JavaScript /
//! TypeScript / C / C++ / HTML / CSS / YAML / シェル（sh・bash・zsh）/
//! PowerShell / バッチ（bat・cmd）/ Lua。
//!
//! # 使い方
//!
//! ```
//! use sagaminote_syntax::{highlight_line, language_for_path, Language, State, TokenKind};
//!
//! let lang = language_for_path("src/main.rs").unwrap();
//! assert_eq!(lang, Language::Rust);
//!
//! let mut state = State::normal();
//! for line in ["fn main() {", "    println!(\"hello\");", "}"] {
//!     let (tokens, next) = highlight_line(lang, line, &state);
//!     state = next;
//!     for token in &tokens {
//!         // token.kind と token.range（行内のバイト範囲）で色付けする
//!         let _text = token.text(line);
//!     }
//! }
//! assert!(state.is_normal());
//! ```
//!
//! トークン列は行全体を隙間なく・重なりなく順に覆い、範囲は必ず
//! UTF-8 の文字境界に一致する（日本語を含む行でも安全）。
//! 隣接する同種トークンは統合される（空白と通常識別子が 1 つの
//! Plain になる等）。

mod highlight;
mod keywords;
mod lang_code;
mod lang_data;
mod lang_text;
mod language;
mod scanner;
mod token;

pub use highlight::{Highlighter, highlight_line, highlight_lines, highlight_text};
pub use language::{Language, language_for_extension, language_for_path};
pub use token::{State, Token, TokenKind};
