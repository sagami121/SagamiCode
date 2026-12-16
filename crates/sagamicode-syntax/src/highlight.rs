//! 行単位ハイライトの入口と、言語共通の部品。

use crate::keywords::contains;
use crate::language::Language;
use crate::scanner::{Scanner, is_all_caps, starts_uppercase};
use crate::token::{CommentTerminator, Mode, State, Token, TokenKind};
use crate::{lang_code, lang_data, lang_text};

/// 1 行をハイライトする。
///
/// `state` は前行の終了状態（先頭行は [`State::normal()`]）。
/// 戻り値は（トークン列, この行の終了状態）。
/// トークンの範囲は `line` に対するバイト範囲で、行全体を隙間なく覆う。
/// `line` 末尾の改行（`\n` / `\r\n`）が含まれていてもよい（Plain になる）。
/// 再帰ハイライト（シェルの `$(...)` ネスト等）の深さ上限。
/// これを超えたら素のテキストとして返し、スタックオーバーフローと
/// 二乗時間を避ける。
const MAX_HIGHLIGHT_DEPTH: usize = 32;

thread_local! {
    static HIGHLIGHT_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 深さカウンタを戻し忘れないためのガード。
struct DepthGuard;

impl DepthGuard {
    fn enter() -> Option<Self> {
        HIGHLIGHT_DEPTH.with(|depth| {
            if depth.get() >= MAX_HIGHLIGHT_DEPTH {
                None
            } else {
                depth.set(depth.get() + 1);
                Some(Self)
            }
        })
    }
}

impl Drop for DepthGuard {
    fn drop(&mut self) {
        HIGHLIGHT_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub fn highlight_line(lang: Language, line: &str, state: &State) -> (Vec<Token>, State) {
    let Some(_guard) = DepthGuard::enter() else {
        // ネストが深すぎる場合は全体を素のテキストとして返す。
        let tokens = if line.is_empty() {
            Vec::new()
        } else {
            vec![Token::new(TokenKind::Plain, 0..line.len())]
        };
        return (tokens, State::normal());
    };
    match lang {
        Language::PlainText => {
            let mut s = Scanner::new(line);
            s.emit_rest(TokenKind::Plain);
            (s.finish(), State::normal())
        }
        Language::Rust => lang_code::rust(line, state),
        Language::Python => lang_code::python(line, state),
        Language::JavaScript => lang_code::javascript(line, state, false),
        Language::TypeScript => lang_code::javascript(line, state, true),
        Language::C => lang_code::c_family(line, state, false),
        Language::Cpp => lang_code::c_family(line, state, true),
        Language::Lua => lang_code::lua(line, state),
        Language::Toml => lang_data::toml(line, state),
        Language::Json => lang_data::json(line, state),
        Language::Yaml => lang_data::yaml(line, state),
        Language::Html => lang_data::html(line, state),
        Language::Css => lang_data::css(line, state),
        Language::Markdown => lang_text::markdown(line, state),
        Language::Shell => lang_text::shell(line, state),
        Language::PowerShell => lang_text::powershell(line, state),
        Language::Batch => lang_text::batch(line, state),
    }
}

/// 複数行をまとめてハイライトする（状態を内部で引き継ぐ）。
/// 戻り値は行ごとのトークン列で、入力の行数と一致する。
pub fn highlight_lines<'a>(
    lang: Language,
    lines: impl IntoIterator<Item = &'a str>,
) -> Vec<Vec<Token>> {
    let mut state = State::normal();
    lines
        .into_iter()
        .map(|line| {
            let (tokens, next) = highlight_line(lang, line, &state);
            state = next;
            tokens
        })
        .collect()
}

/// テキスト全体をハイライトする。行分割は `\n`（`\r\n` も可）で、
/// トークン範囲は各行に対するバイト範囲。
pub fn highlight_text(lang: Language, text: &str) -> Vec<Vec<Token>> {
    highlight_lines(lang, text.lines())
}

/// 状態を持ち回るハイライタ。エディタ側で 1 ファイル分保持する用途。
#[derive(Clone, Debug)]
pub struct Highlighter {
    language: Language,
    state: State,
}

impl Highlighter {
    pub fn new(language: Language) -> Self {
        Self {
            language,
            state: State::normal(),
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// 状態を通常状態に戻す（ファイル先頭から読み直すとき）。
    pub fn reset(&mut self) {
        self.state = State::normal();
    }

    /// 次の 1 行をハイライトし、内部状態を更新する。
    pub fn highlight_line(&mut self, line: &str) -> Vec<Token> {
        let (tokens, next) = highlight_line(self.language, line, &self.state);
        self.state = next;
        tokens
    }
}

// ---------------------------------------------------------------------------
// 共通部品
// ---------------------------------------------------------------------------

/// 直前の有意トークン（識別子の分類に使う）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Prev<'a> {
    None,
    /// `.` の直後（フィールド / メソッド）。
    Dot,
    /// `::` の直後。
    Scope,
    /// `{` または `,` の直後（オブジェクト / 構造体のキー候補）。
    BraceComma,
    /// キーワード等の単語の直後。
    Word(&'a str),
    /// 演算子・開き括弧等の直後（JS の正規表現リテラル判定用）。
    Operator,
    /// 閉じ括弧の直後。
    CloseBracket,
    Other,
}

/// 記号トークンのテキストから次の `Prev` を決める。
pub(crate) fn prev_after_symbol(text: &str) -> Prev<'static> {
    match text {
        "." | "->" | "->*" | ".*" => Prev::Dot,
        "::" => Prev::Scope,
        "{" | "," => Prev::BraceComma,
        ")" | "]" | "}" => Prev::CloseBracket,
        _ => Prev::Operator,
    }
}

/// 複数行構造の続きを消費する。
///
/// 行がすべて続きで終わった場合は `Some(次状態)` を返し、呼び出し側は
/// そのまま行を終える。終端が見つかって通常スキャンに戻れる場合は
/// `None` を返し、`s.pos` は終端の直後を指す。
/// 言語固有モード（フェンス・ヒアドキュメント等）はここでは扱わず `None`。
pub(crate) fn continuation(s: &mut Scanner, lang: Language, state: &State) -> Option<State> {
    let start = s.pos;
    if let Mode::BracketedAttribute { depth } = state.mode {
        let (closed, depth) = scan_bracketed_body(s, depth);
        s.push(TokenKind::Attribute, start, s.pos);
        return if closed {
            None
        } else {
            Some(State::from_mode(Mode::BracketedAttribute { depth }))
        };
    }
    let mut next_state: Option<State> = None;
    let (kind, closed) = match &state.mode {
        Mode::Normal
        | Mode::HtmlTag { .. }
        | Mode::HtmlRawText { .. }
        | Mode::MarkdownFence { .. }
        | Mode::ShellHeredoc { .. }
        | Mode::PowerShellHereString { .. }
        | Mode::BracketedAttribute { .. }
        | Mode::YamlBlockScalar { .. } => return None,
        Mode::BlockComment { terminator, depth } => {
            let (closed, depth) = scan_block_comment_body(s, lang, terminator, *depth);
            if !closed {
                next_state = Some(State::from_mode(Mode::BlockComment {
                    terminator: terminator.clone(),
                    depth,
                }));
            }
            (TokenKind::Comment, closed)
        }
        Mode::MultilineString { quote, escape } => {
            let closed = s.scan_quoted_body(*quote, *escape);
            (TokenKind::String, closed)
        }
        Mode::TripleQuotedString { quote, escape } => {
            let closed = scan_triple_body(s, *quote, *escape);
            (TokenKind::String, closed)
        }
        Mode::RustRawString { hashes } => {
            let term = format!("\"{}", "#".repeat(*hashes as usize));
            let closed = s.scan_until(&term);
            (TokenKind::String, closed)
        }
        Mode::CppRawString { delimiter } => {
            let term = format!("){delimiter}\"");
            let closed = s.scan_until(&term);
            (TokenKind::String, closed)
        }
        Mode::LuaLongBracket { level, comment } => {
            let term = format!("]{}]", "=".repeat(*level as usize));
            let closed = s.scan_until(&term);
            (
                if *comment {
                    TokenKind::Comment
                } else {
                    TokenKind::String
                },
                closed,
            )
        }
    };
    s.push(kind, start, s.pos);
    if closed {
        None
    } else {
        Some(next_state.unwrap_or_else(|| state.clone()))
    }
}

/// 属性 `#[...]` 本体の続きを括弧の深さを見ながら読み進める。
/// 文字列リテラル内の括弧は数えない。
pub(crate) fn scan_bracketed_body(s: &mut Scanner, mut depth: u32) -> (bool, u32) {
    while s.pos < s.bytes.len() {
        match s.bytes[s.pos] {
            b'"' => {
                s.scan_quoted(b'"', true);
            }
            b'[' => {
                depth = depth.saturating_add(1);
                s.pos += 1;
            }
            b']' => {
                depth = depth.saturating_sub(1);
                s.pos += 1;
                if depth == 0 {
                    return (true, 0);
                }
            }
            _ => match s.peek_char() {
                Some(ch) => s.pos += ch.len_utf8(),
                None => break,
            },
        }
    }
    (false, depth)
}

/// 現在位置の属性（`#[` / `#![` / `[[` から）を読み、属性として積む。
/// `opener_len` は開始記号の長さ、`depth` は開始記号に含まれる開き括弧の数。
pub(crate) fn bracketed_attribute(s: &mut Scanner, opener_len: usize, depth: u32) -> Option<State> {
    let start = s.pos;
    s.pos += opener_len;
    let (closed, depth) = scan_bracketed_body(s, depth);
    s.push(TokenKind::Attribute, start, s.pos);
    if closed {
        None
    } else {
        Some(State::from_mode(Mode::BracketedAttribute { depth }))
    }
}

/// ブロックコメント本体（開始記号消費済み）を終端まで読み進める。
/// Rust のみネストを数える。
pub(crate) fn scan_block_comment_body(
    s: &mut Scanner,
    lang: Language,
    terminator: &CommentTerminator,
    mut depth: u32,
) -> (bool, u32) {
    let term = terminator.as_str();
    loop {
        if lang == Language::Rust && terminator == &CommentTerminator::StarSlash {
            // ネスト開始と終端のうち先に現れる方へ進む
            let rest = s.remaining();
            let open = rest.find("/*");
            let close = rest.find(term);
            match (open, close) {
                (Some(o), Some(c)) if o < c => {
                    s.pos += o + 2;
                    depth = depth.saturating_add(1);
                    continue;
                }
                (_, Some(c)) => {
                    s.pos += c + term.len();
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return (true, 0);
                    }
                    continue;
                }
                _ => {
                    s.pos = s.bytes.len();
                    return (false, depth);
                }
            }
        } else {
            return (s.scan_until(term), depth);
        }
    }
}

/// 現在位置のブロックコメント開始記号から読み進め、コメントとして積む。
/// 閉じなければ次行へ持ち越す状態を返す。
pub(crate) fn block_comment(
    s: &mut Scanner,
    lang: Language,
    opener_len: usize,
    terminator: CommentTerminator,
) -> Option<State> {
    let start = s.pos;
    s.pos += opener_len;
    let (closed, depth) = scan_block_comment_body(s, lang, &terminator, 1);
    s.push(TokenKind::Comment, start, s.pos);
    if closed {
        None
    } else {
        Some(State::from_mode(Mode::BlockComment { terminator, depth }))
    }
}

/// 三重クォート文字列の本体（開始記号消費済み）を終端まで読み進める。
pub(crate) fn scan_triple_body(s: &mut Scanner, quote: u8, escape: bool) -> bool {
    while s.pos < s.bytes.len() {
        let c = s.bytes[s.pos];
        if escape && c == b'\\' {
            s.pos += 1;
            if let Some(ch) = s.peek_char() {
                s.pos += ch.len_utf8();
            }
            continue;
        }
        if c == quote && s.byte_at(1) == Some(quote) && s.byte_at(2) == Some(quote) {
            s.pos += 3;
            return true;
        }
        match s.peek_char() {
            Some(ch) => s.pos += ch.len_utf8(),
            None => break,
        }
    }
    false
}

/// 現在位置の三重クォートから読み進め、文字列として積む。
pub(crate) fn triple_quoted(s: &mut Scanner, quote: u8, escape: bool) -> Option<State> {
    let start = s.pos;
    s.pos += 3;
    let closed = scan_triple_body(s, quote, escape);
    s.push(TokenKind::String, start, s.pos);
    if closed {
        None
    } else {
        Some(State::from_mode(Mode::TripleQuotedString { quote, escape }))
    }
}

/// 現在位置のクォートから文字列を読み、文字列として積む。
/// `multiline` が true で閉じなければ次行へ持ち越す状態を返す。
pub(crate) fn quoted(s: &mut Scanner, quote: u8, escape: bool, multiline: bool) -> Option<State> {
    let start = s.pos;
    let closed = s.scan_quoted(quote, escape);
    s.push(TokenKind::String, start, s.pos);
    if closed || !multiline {
        None
    } else {
        Some(State::from_mode(Mode::MultilineString { quote, escape }))
    }
}

/// 行コメント（現在位置から行末まで）を積む。
pub(crate) fn line_comment(s: &mut Scanner) {
    // 末尾の改行はコメントに含めない
    let mut end = s.bytes.len();
    while end > s.pos && matches!(s.bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    s.emit_to(TokenKind::Comment, end);
}

/// 数値リテラルを積む（現在位置が数字、または `.` + 数字）。
pub(crate) fn number(s: &mut Scanner) {
    let end = if s.peek_byte() == Some(b'.') {
        // .5 形式
        let mut i = s.pos + 1;
        while i < s.bytes.len() && (s.bytes[i].is_ascii_digit() || s.bytes[i] == b'_') {
            i += 1;
        }
        if matches!(s.bytes.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(s.bytes.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if s.bytes.get(j).is_some_and(|c| c.is_ascii_digit()) {
                i = j;
                while i < s.bytes.len() && s.bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        while i < s.bytes.len() && (s.bytes[i].is_ascii_alphanumeric() || s.bytes[i] == b'_') {
            i += 1;
        }
        i
    } else {
        s.number_end()
    };
    s.emit_to(TokenKind::Number, end);
}

/// 演算子 / 句読点を 1 トークン分消費する。消費したら true。
pub(crate) fn operator_or_punct(s: &mut Scanner) -> bool {
    let Some(c) = s.peek_byte() else { return false };
    // 複合記号
    if s.starts_with("::") {
        s.emit_len(TokenKind::Operator, 2);
        return true;
    }
    if s.starts_with("..") {
        let mut len = 2;
        while s.byte_at(len) == Some(b'.') {
            len += 1;
        }
        if s.byte_at(len) == Some(b'=') {
            len += 1;
        }
        s.emit_len(TokenKind::Operator, len);
        return true;
    }
    match c {
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b';' | b',' | b'.' | b':' => {
            s.emit_len(TokenKind::Punctuation, 1);
            true
        }
        b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^'
        | b'~' | b'?' | b'@' | b'#' | b'\\' | b'$' => {
            // 演算子文字の連続をまとめる（->, ==, &&, +=, **, // 等）
            let mut len = 1;
            while let Some(n) = s.byte_at(len) {
                if matches!(
                    n,
                    b'+' | b'-'
                        | b'*'
                        | b'/'
                        | b'%'
                        | b'='
                        | b'<'
                        | b'>'
                        | b'!'
                        | b'&'
                        | b'|'
                        | b'^'
                        | b'~'
                ) {
                    len += 1;
                } else {
                    break;
                }
            }
            s.emit_len(TokenKind::Operator, len);
            true
        }
        _ => false,
    }
}

/// 識別子の分類オプション。
pub(crate) struct IdentOpts<'a> {
    pub keywords: &'a [&'a str],
    pub types: &'a [&'a str],
    /// 大文字始まりを型名とするか。
    pub uppercase_type: bool,
    /// ALL_CAPS を定数とするか。
    pub all_caps_constant: bool,
    /// `ident!` をマクロとするか（Rust）。
    pub macro_bang: bool,
    /// `{` / `,` の後で `:` や `=` が続けばキーとするか。
    pub key_detection: bool,
}

impl<'a> IdentOpts<'a> {
    pub fn new(keywords: &'a [&'a str], types: &'a [&'a str]) -> Self {
        Self {
            keywords,
            types,
            uppercase_type: true,
            all_caps_constant: true,
            macro_bang: false,
            key_detection: false,
        }
    }
}

const FN_DEF_WORDS: &[&str] = &["fn", "def", "function"];
const TYPE_DEF_WORDS: &[&str] = &[
    "class",
    "struct",
    "enum",
    "trait",
    "interface",
    "impl",
    "namespace",
    "union",
    "type",
    "module",
];

/// 識別子 `word`（終了位置 `end`）の種別を決める。消費はしない。
pub(crate) fn ident_kind(
    s: &Scanner,
    word: &str,
    end: usize,
    prev: Prev,
    opts: &IdentOpts,
) -> TokenKind {
    if let Prev::Word(w) = prev {
        if contains(FN_DEF_WORDS, w) {
            return TokenKind::Function;
        }
        if contains(TYPE_DEF_WORDS, w) && word != "for" {
            // `impl Trait for Type` の for はキーワード側で処理されるよう除外
            if !contains(opts.keywords, word) {
                return TokenKind::Type;
            }
        }
    }
    if contains(opts.types, word) {
        return TokenKind::Type;
    }
    if contains(opts.keywords, word) {
        return TokenKind::Keyword;
    }
    let after = s.lookahead_non_ws(end);
    let next = s.bytes.get(after).copied();
    if opts.key_detection && prev == Prev::BraceComma {
        if next == Some(b':') && s.bytes.get(after + 1) != Some(&b':') {
            return TokenKind::Key;
        }
        if next == Some(b'=') && s.bytes.get(after + 1) != Some(&b'=') {
            return TokenKind::Key;
        }
    }
    if matches!(prev, Prev::Dot | Prev::Scope) {
        if next == Some(b'(') {
            return TokenKind::Function;
        }
        if opts.all_caps_constant && is_all_caps(word) {
            return TokenKind::Constant;
        }
        if opts.uppercase_type && starts_uppercase(word) {
            return TokenKind::Type;
        }
        return TokenKind::Attribute;
    }
    if next == Some(b'(') {
        return TokenKind::Function;
    }
    if opts.macro_bang && s.bytes.get(end) == Some(&b'!') && s.bytes.get(end + 1) != Some(&b'=') {
        return TokenKind::Macro;
    }
    if opts.all_caps_constant && is_all_caps(word) {
        return TokenKind::Constant;
    }
    if opts.uppercase_type && starts_uppercase(word) {
        return TokenKind::Type;
    }
    TokenKind::Plain
}
