//! トークン種別・トークン・行をまたぐ状態。

use std::ops::Range;

use crate::language::Language;

/// トークンの種別。色付けは呼び出し側（UI）が決める。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TokenKind {
    /// 通常テキスト・空白・識別子など。
    Plain,
    /// キーワード（fn, if, return, true/false/null 等）。
    Keyword,
    /// 文字列・文字リテラル・正規表現リテラル。
    String,
    /// コメント。
    Comment,
    /// 数値リテラル（CSS の単位付き数値・色コード含む）。
    Number,
    /// 型名（大文字始まり識別子・組み込み型）。
    Type,
    /// 関数・メソッド名（定義名、識別子 + `(`、シェルのコマンド名等）。
    Function,
    /// 属性（Rust の `#[...]`、HTML 属性名、CSS プロパティ、デコレータ等）。
    Attribute,
    /// キー（TOML / YAML / JSON のキー、オブジェクトのキー等）。
    Key,
    /// 変数（シェル / PowerShell / バッチの変数展開、`self` 等）。
    Variable,
    /// 定数（ALL_CAPS 識別子、HTML 実体参照等）。
    Constant,
    /// 演算子（`+`, `==`, `->`, `::`, `..` 等）。
    Operator,
    /// 句読点（括弧・セミコロン・カンマ等）。
    Punctuation,
    /// Markdown の見出しテキスト。
    Heading,
    /// Markdown の太字・斜体・打ち消し。
    Emphasis,
    /// Markdown のリンクテキスト / URL。
    Link,
    /// Markdown のコード（インライン・フェンス内）。
    Code,
    /// マクロ名（Rust の `println!` 等）。
    Macro,
    /// プリプロセッサ指令（C/C++ の `#include` 等）。
    Preprocessor,
}

/// 1 行内のトークン。`range` はその行に対するバイト範囲。
///
/// `highlight_line` が返すトークン列は、行全体を隙間なく・重なりなく
/// 順に覆う（空行では空）。範囲は必ず UTF-8 の文字境界に一致する。
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
}

impl Token {
    pub fn new(kind: TokenKind, range: Range<usize>) -> Self {
        Self { kind, range }
    }

    pub fn start(&self) -> usize {
        self.range.start
    }

    pub fn end(&self) -> usize {
        self.range.end
    }

    pub fn len(&self) -> usize {
        self.range.end - self.range.start
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// 行文字列からこのトークンのテキストを取り出す。
    pub fn text<'a>(&self, line: &'a str) -> &'a str {
        &line[self.range.clone()]
    }
}

/// 行をまたぐハイライト状態（複数行コメント・複数行文字列など）。
///
/// 中身は不透明で、呼び出し側は行ごとに保存して次行へ渡すだけでよい。
/// `Clone + PartialEq + Eq + Hash` なので、行ごとのキャッシュキーや
/// 「状態が変わった行以降だけ再計算する」判定に使える。
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct State {
    pub(crate) mode: Mode,
}

impl State {
    /// 通常状態（ファイル先頭・状態なし）。
    pub fn normal() -> Self {
        Self::default()
    }

    /// 通常状態かどうか。`false` なら複数行コメント/文字列などの途中。
    pub fn is_normal(&self) -> bool {
        self.mode == Mode::Normal
    }

    pub(crate) fn from_mode(mode: Mode) -> Self {
        Self { mode }
    }
}

/// 状態の実体（内部用）。
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) enum Mode {
    #[default]
    Normal,
    /// ブロックコメントの途中。`depth` は Rust のネスト用。
    BlockComment {
        terminator: CommentTerminator,
        depth: u32,
    },
    /// 複数行に続く通常文字列（テンプレート文字列・シェル文字列等）。
    MultilineString { quote: u8, escape: bool },
    /// 三重クォート文字列（Python / TOML）。
    TripleQuotedString { quote: u8, escape: bool },
    /// Rust の生文字列 `r#"..."#`。
    /// `#` の個数（256 個以上でも切り捨てないよう u32）。
    RustRawString { hashes: u32 },
    /// C++ の生文字列 `R"delim(...)delim"`。
    CppRawString { delimiter: String },
    /// Lua の長括弧文字列 / コメント `[[...]]`, `--[==[...]==]`。
    LuaLongBracket { level: u32, comment: bool },
    /// HTML タグの途中（属性が次行に続く）。
    HtmlTag {
        quote: Option<u8>,
        /// 閉じたら中身をこの言語として読む（script / style）。
        raw_text: Option<Language>,
    },
    /// HTML の `<script>` / `<style>` の中身。
    HtmlRawText {
        language: Language,
        inner: Box<State>,
    },
    /// Markdown のフェンスコードブロックの途中。
    MarkdownFence {
        marker: u8,
        len: u32,
        language: Option<Language>,
        inner: Box<State>,
    },
    /// シェルのヒアドキュメントの途中（複数ある場合はキュー）。
    ShellHeredoc { delimiters: Vec<String> },
    /// PowerShell のヒアストリング `@" ... "@` の途中。
    PowerShellHereString { quote: u8 },
    /// YAML のブロックスカラー（`|` / `>`）の途中。
    YamlBlockScalar { parent_indent: usize },
    /// 属性 `#[...]` / `[[...]]` の途中（括弧の深さ）。
    BracketedAttribute { depth: u32 },
}

/// ブロックコメントの終端記号。
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum CommentTerminator {
    /// `*/`
    StarSlash,
    /// `-->`
    Html,
    /// `#>`（PowerShell）
    PowerShell,
}

impl CommentTerminator {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            CommentTerminator::StarSlash => "*/",
            CommentTerminator::Html => "-->",
            CommentTerminator::PowerShell => "#>",
        }
    }
}
