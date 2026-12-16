//! コード系言語（Rust / Python / JS・TS / C・C++ / Lua）のトークナイザ。

use crate::highlight::{
    IdentOpts, Prev, block_comment, bracketed_attribute, continuation, ident_kind, line_comment,
    number, operator_or_punct, prev_after_symbol, quoted, triple_quoted,
};
use crate::keywords::*;
use crate::language::Language;
use crate::scanner::Scanner;
use crate::token::{CommentTerminator, Mode, State, Token, TokenKind};

fn finish(s: Scanner, state: Option<State>) -> (Vec<Token>, State) {
    (s.finish(), state.unwrap_or_default())
}

/// 識別子を分類して積み、次の Prev を返す。識別子でなければ None。
fn emit_ident<'a>(
    s: &mut Scanner<'a>,
    dollar: bool,
    prev: Prev<'a>,
    opts: &IdentOpts,
) -> Option<Prev<'a>> {
    let (_, end, word) = s.peek_ident(dollar)?;
    let kind = ident_kind(s, word, end, prev, opts);
    s.emit_to(kind, end);
    Some(if kind == TokenKind::Keyword {
        Prev::Word(word)
    } else {
        Prev::Other
    })
}

/// 記号を 1 トークン消費して次の Prev を返す。消費できなければ None。
fn emit_symbol(s: &mut Scanner) -> Option<Prev<'static>> {
    let start = s.pos;
    if operator_or_punct(s) {
        Some(prev_after_symbol(&s.line[start..s.pos]))
    } else {
        None
    }
}

fn is_digit(s: &Scanner) -> bool {
    s.peek_byte().is_some_and(|c| c.is_ascii_digit())
        || (s.peek_byte() == Some(b'.') && s.byte_at(1).is_some_and(|c| c.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

pub(crate) fn rust(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Rust, state) {
        return finish(s, Some(next));
    }
    let opts = IdentOpts {
        macro_bang: true,
        key_detection: true,
        ..IdentOpts::new(RUST_KEYWORDS, RUST_TYPES)
    };
    let mut prev = Prev::None;
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.starts_with("//") {
            line_comment(&mut s);
            break;
        }
        if s.starts_with("/*") {
            next_state = block_comment(&mut s, Language::Rust, 2, CommentTerminator::StarSlash);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        // 属性 #[...] / #![...]
        if s.starts_with("#[") || s.starts_with("#![") {
            let opener = if s.starts_with("#![") { 3 } else { 2 };
            next_state = bracketed_attribute(&mut s, opener, 1);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        // 生文字列・バイト文字列・生識別子
        if let Some(st) = rust_prefixed_string(&mut s) {
            next_state = st;
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        match s.peek_byte() {
            Some(b'"') => {
                // Rust の文字列は複数行にわたってよい
                next_state = quoted(&mut s, b'"', true, true);
                if next_state.is_some() {
                    break;
                }
                prev = Prev::Other;
            }
            Some(b'\'') => {
                rust_char_or_lifetime(&mut s);
                prev = Prev::Other;
            }
            _ if is_digit(&s) => {
                number(&mut s);
                prev = Prev::Other;
            }
            _ => {
                if let Some(p) = emit_ident(&mut s, false, prev, &opts) {
                    prev = p;
                } else if let Some(p) = emit_symbol(&mut s) {
                    prev = p;
                } else {
                    s.emit_char(TokenKind::Plain);
                    prev = Prev::Other;
                }
            }
        }
    }
    finish(s, next_state)
}

/// `r#"..."#`, `br#"..."#`, `b"..."`, `b'x'`, 生識別子 `r#fn` を処理する。
/// 該当しなければ None（何も消費しない）。該当した場合は
/// `Some(持ち越し状態)` を返す（閉じていれば内側は None）。
fn rust_prefixed_string(s: &mut Scanner) -> Option<Option<State>> {
    let rest = s.remaining();
    // 生文字列: r"..." / r#"..."# / br"..." / br##"..."##
    for prefix in ["br", "r"] {
        if let Some(after) = rest.strip_prefix(prefix) {
            let hashes = after.bytes().take_while(|&c| c == b'#').count();
            if after.as_bytes().get(hashes) == Some(&b'"') {
                // r#ident（生識別子）と区別: クォートが続く場合のみ生文字列
                let start = s.pos;
                s.pos += prefix.len() + hashes + 1;
                let term = format!("\"{}", "#".repeat(hashes));
                let closed = s.scan_until(&term);
                s.push(TokenKind::String, start, s.pos);
                return Some(if closed {
                    None
                } else {
                    Some(State::from_mode(Mode::RustRawString {
                        hashes: hashes as u32,
                    }))
                });
            }
        }
    }
    // 生識別子 r#fn
    if rest.starts_with("r#") {
        if let Some(c) = rest[2..].chars().next() {
            if c == '_' || c.is_alphabetic() {
                let start = s.pos;
                s.pos += 2;
                if let Some((_, end, _)) = s.peek_ident(false) {
                    s.emit_to(TokenKind::Plain, end);
                } else {
                    s.push(TokenKind::Plain, start, s.pos);
                }
                return Some(None);
            }
        }
    }
    // バイト文字列 b"..." / バイト文字 b'x'
    if rest.starts_with("b\"") {
        s.emit_len(TokenKind::String, 1);
        let st = quoted(s, b'"', true, true);
        return Some(st);
    }
    if rest.starts_with("b'") {
        s.emit_len(TokenKind::String, 1);
        rust_char_or_lifetime(s);
        return Some(None);
    }
    None
}

/// 文字リテラル `'a'` / `'\n'` とライフタイム `'a` を区別して積む。
fn rust_char_or_lifetime(s: &mut Scanner) {
    let rest = s.remaining();
    let mut chars = rest.char_indices();
    chars.next(); // '
    match chars.next() {
        Some((_, '\\')) => {
            // エスケープ文字リテラル: 閉じ ' まで
            let start = s.pos;
            s.pos += 1;
            let closed = s.scan_quoted_body(b'\'', true);
            let _ = closed;
            s.push(TokenKind::String, start, s.pos);
        }
        Some((off, c)) => {
            let after = off + c.len_utf8();
            if rest.as_bytes().get(after) == Some(&b'\'') {
                // 'a' 形式
                s.emit_len(TokenKind::String, after + 1);
            } else {
                // ライフタイム 'a / 'static / '_
                let start = s.pos;
                s.pos += 1;
                if let Some((_, end, _)) = s.peek_ident(false) {
                    s.push(TokenKind::Type, start, end);
                    s.pos = end;
                } else {
                    s.push(TokenKind::Type, start, s.pos);
                }
            }
        }
        None => {
            s.emit_len(TokenKind::Plain, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

pub(crate) fn python(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Python, state) {
        return finish(s, Some(next));
    }
    let opts = IdentOpts {
        key_detection: true,
        ..IdentOpts::new(PYTHON_KEYWORDS, PYTHON_TYPES)
    };
    let mut prev = Prev::None;
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.peek_byte() == Some(b'#') {
            line_comment(&mut s);
            break;
        }
        // デコレータ @name.attr
        if s.peek_byte() == Some(b'@')
            && s.byte_at(1)
                .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        {
            let start = s.pos;
            s.pos += 1;
            while let Some((_, end, _)) = s.peek_ident(false) {
                s.pos = end;
                if s.peek_byte() == Some(b'.')
                    && s.byte_at(1)
                        .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
                {
                    s.pos += 1;
                } else {
                    break;
                }
            }
            s.push(TokenKind::Attribute, start, s.pos);
            prev = Prev::Other;
            continue;
        }
        // 文字列（接頭辞 r/b/f/u の組み合わせ含む）
        if let Some(st) = python_string(&mut s) {
            next_state = st;
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        if is_digit(&s) {
            number(&mut s);
            prev = Prev::Other;
            continue;
        }
        // self / cls は変数として
        if let Some((_, end, word)) = s.peek_ident(false) {
            if word == "self" || word == "cls" {
                s.emit_to(TokenKind::Variable, end);
                prev = Prev::Other;
                continue;
            }
        }
        if let Some(p) = emit_ident(&mut s, false, prev, &opts) {
            prev = p;
        } else if let Some(p) = emit_symbol(&mut s) {
            prev = p;
        } else {
            s.emit_char(TokenKind::Plain);
            prev = Prev::Other;
        }
    }
    finish(s, next_state)
}

/// Python 文字列（接頭辞・三重クォート含む）。該当しなければ None。
fn python_string(s: &mut Scanner) -> Option<Option<State>> {
    let rest = s.remaining();
    let bytes = rest.as_bytes();
    // 接頭辞（最大2文字）を数える
    let mut prefix_len = 0;
    while prefix_len < 2
        && bytes
            .get(prefix_len)
            .is_some_and(|c| matches!(c, b'r' | b'R' | b'b' | b'B' | b'f' | b'F' | b'u' | b'U'))
    {
        prefix_len += 1;
    }
    let quote = bytes.get(prefix_len).copied()?;
    if quote != b'\'' && quote != b'"' {
        return None;
    }
    // 接頭辞だけの識別子（変数 f 等）と区別するため、クォート直結の場合のみ文字列
    let raw = rest[..prefix_len].bytes().any(|c| c == b'r' || c == b'R');
    if prefix_len > 0 {
        s.emit_len(TokenKind::String, prefix_len);
    }
    let triple = s.byte_at(1) == Some(quote) && s.byte_at(2) == Some(quote);
    let st = if triple {
        triple_quoted(s, quote, !raw)
    } else {
        quoted(s, quote, !raw, false)
    };
    Some(st)
}

// ---------------------------------------------------------------------------
// JavaScript / TypeScript
// ---------------------------------------------------------------------------

pub(crate) fn javascript(line: &str, state: &State, typescript: bool) -> (Vec<Token>, State) {
    let lang = if typescript {
        Language::TypeScript
    } else {
        Language::JavaScript
    };
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, lang, state) {
        return finish(s, Some(next));
    }
    let opts = IdentOpts {
        key_detection: true,
        ..IdentOpts::new(
            if typescript { TS_KEYWORDS } else { JS_KEYWORDS },
            if typescript { TS_TYPES } else { &[] },
        )
    };
    let mut prev = Prev::None;
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.starts_with("//") {
            line_comment(&mut s);
            break;
        }
        if s.starts_with("/*") {
            next_state = block_comment(&mut s, lang, 2, CommentTerminator::StarSlash);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        // デコレータ @Component / プライベートフィールド #count
        if (s.peek_byte() == Some(b'@') || s.peek_byte() == Some(b'#'))
            && s.byte_at(1)
                .is_some_and(|c| c == b'_' || c == b'$' || c.is_ascii_alphabetic())
        {
            let start = s.pos;
            s.pos += 1;
            if let Some((_, end, _)) = s.peek_ident(true) {
                s.pos = end;
            }
            s.push(TokenKind::Attribute, start, s.pos);
            prev = Prev::Other;
            continue;
        }
        match s.peek_byte() {
            Some(q @ (b'\'' | b'"')) => {
                quoted(&mut s, q, true, false);
                prev = Prev::Other;
            }
            Some(b'`') => {
                // テンプレート文字列は複数行にわたってよい
                next_state = quoted(&mut s, b'`', true, true);
                if next_state.is_some() {
                    break;
                }
                prev = Prev::Other;
            }
            Some(b'/') if regex_allowed(prev) => {
                if scan_regex(&mut s) {
                    prev = Prev::Other;
                } else if let Some(p) = emit_symbol(&mut s) {
                    prev = p;
                }
            }
            _ if is_digit(&s) => {
                number(&mut s);
                prev = Prev::Other;
            }
            _ => {
                if let Some(p) = emit_ident(&mut s, true, prev, &opts) {
                    prev = p;
                } else if let Some(p) = emit_symbol(&mut s) {
                    prev = p;
                } else {
                    s.emit_char(TokenKind::Plain);
                    prev = Prev::Other;
                }
            }
        }
    }
    finish(s, next_state)
}

/// 直前のトークンから、次に来る `/` が正規表現リテラル開始かどうかを推定する。
fn regex_allowed(prev: Prev) -> bool {
    match prev {
        Prev::None | Prev::BraceComma | Prev::Operator => true,
        Prev::Word(w) => matches!(
            w,
            "return"
                | "typeof"
                | "case"
                | "delete"
                | "void"
                | "in"
                | "instanceof"
                | "new"
                | "yield"
                | "await"
                | "else"
                | "do"
                | "throw"
        ),
        Prev::Dot | Prev::Scope | Prev::CloseBracket | Prev::Other => false,
    }
}

/// 正規表現リテラル `/pat/flags` を読み、文字列として積む。
/// 閉じ `/` が行内に無ければ消費せず false（除算として扱う）。
fn scan_regex(s: &mut Scanner) -> bool {
    let bytes = s.bytes;
    let mut i = s.pos + 1;
    let mut in_class = false;
    // 閉じない正規表現らしい並びが繰り返されても二乗にならないよう、
    // 探索長に上限を設ける（これより長い正規表現は除算として扱う）。
    let limit = (s.pos + 4096).min(bytes.len());
    while i < limit {
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                i += 1;
                // フラグ
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                s.emit_to(TokenKind::String, i);
                return true;
            }
            b'\n' | b'\r' => return false,
            _ => {}
        }
        i += 1;
    }
    false
}

// ---------------------------------------------------------------------------
// C / C++
// ---------------------------------------------------------------------------

pub(crate) fn c_family(line: &str, state: &State, cpp: bool) -> (Vec<Token>, State) {
    let lang = if cpp { Language::Cpp } else { Language::C };
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, lang, state) {
        return finish(s, Some(next));
    }
    let opts = IdentOpts {
        key_detection: cpp,
        ..IdentOpts::new(
            if cpp { CPP_KEYWORDS } else { C_KEYWORDS },
            if cpp { CPP_TYPES } else { C_TYPES },
        )
    };
    let mut prev = Prev::None;
    let mut next_state = None;
    let mut at_line_start = true;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.starts_with("//") {
            line_comment(&mut s);
            break;
        }
        if s.starts_with("/*") {
            next_state = block_comment(&mut s, lang, 2, CommentTerminator::StarSlash);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            at_line_start = false;
            continue;
        }
        // プリプロセッサ指令（行頭の #）
        if at_line_start && s.peek_byte() == Some(b'#') {
            s.emit_len(TokenKind::Preprocessor, 1);
            s.consume_whitespace();
            if let Some((_, end, word)) = s.peek_ident(false) {
                s.emit_to(TokenKind::Preprocessor, end);
                prev = Prev::Word(word);
                // #include <...> の山括弧ヘッダ
                if word == "include" || word == "import" {
                    let after_ws = s.lookahead_non_ws(s.pos);
                    if s.bytes.get(after_ws) == Some(&b'<') {
                        if let Some(close) = s.line[after_ws..].find('>') {
                            s.consume_whitespace();
                            let end = after_ws + close + 1;
                            s.emit_to(TokenKind::String, end);
                            prev = Prev::Other;
                        }
                    }
                }
            }
            at_line_start = false;
            continue;
        }
        at_line_start = false;
        // C++ 属性 [[nodiscard]] 等
        if cpp && s.starts_with("[[") {
            next_state = bracketed_attribute(&mut s, 2, 2);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        // 文字列・文字リテラル（接頭辞・生文字列含む）
        if let Some(st) = c_string(&mut s, cpp) {
            next_state = st;
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        if is_digit(&s) {
            number(&mut s);
            prev = Prev::Other;
            continue;
        }
        // #define のマクロ名
        if prev == Prev::Word("define") {
            if let Some((_, end, _)) = s.peek_ident(false) {
                s.emit_to(TokenKind::Macro, end);
                prev = Prev::Other;
                continue;
            }
        }
        if let Some(p) = emit_ident(&mut s, false, prev, &opts) {
            prev = p;
        } else if let Some(p) = emit_symbol(&mut s) {
            prev = p;
        } else {
            s.emit_char(TokenKind::Plain);
            prev = Prev::Other;
        }
    }
    finish(s, next_state)
}

/// C/C++ 文字列・文字リテラル。接頭辞（u8, u, U, L）と
/// C++ 生文字列 `R"delim(...)delim"` に対応。該当しなければ None。
fn c_string(s: &mut Scanner, cpp: bool) -> Option<Option<State>> {
    let rest = s.remaining();
    let bytes = rest.as_bytes();
    // 接頭辞の長さ
    let mut prefix_len = 0;
    if rest.starts_with("u8") {
        prefix_len = 2;
    } else if matches!(bytes.first(), Some(b'u' | b'U' | b'L')) {
        prefix_len = 1;
    }
    let mut i = prefix_len;
    let raw = cpp && bytes.get(i) == Some(&b'R');
    if raw {
        i += 1;
    }
    let quote = bytes.get(i).copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    if raw {
        if quote != b'"' {
            return None;
        }
        // R"delim( ... )delim"
        // 区切りは最大 16 文字なので、'(' の探索は先頭付近だけに限る
        // （R"R"R"... のような入力で末尾まで探し直さないため）。
        let after_quote = &rest[i + 1..];
        let Some(open) = after_quote.bytes().take(17).position(|c| c == b'(') else {
            return None;
        };
        let delimiter = &after_quote[..open];
        if delimiter.len() > 16
            || delimiter
                .bytes()
                .any(|c| c == b' ' || c == b')' || c == b'\\' || c < 0x20)
        {
            return None;
        }
        let start = s.pos;
        s.pos += i + 1 + open + 1;
        let term = format!("){delimiter}\"");
        let closed = s.scan_until(&term);
        s.push(TokenKind::String, start, s.pos);
        return Some(if closed {
            None
        } else {
            Some(State::from_mode(Mode::CppRawString {
                delimiter: delimiter.to_string(),
            }))
        });
    }
    if prefix_len > 0 {
        s.emit_len(TokenKind::String, prefix_len);
    }
    quoted(s, quote, true, false);
    Some(None)
}

// ---------------------------------------------------------------------------
// Lua
// ---------------------------------------------------------------------------

pub(crate) fn lua(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Lua, state) {
        return finish(s, Some(next));
    }
    let opts = IdentOpts {
        key_detection: true,
        uppercase_type: false,
        ..IdentOpts::new(LUA_KEYWORDS, &[])
    };
    let mut prev = Prev::None;
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.starts_with("--") {
            // 長括弧コメント --[[...]] / --[==[...]==]
            if let Some(level) = long_bracket_level(&s.line[s.pos + 2..]) {
                next_state = lua_long_bracket(&mut s, 2, level, true);
                if next_state.is_some() {
                    break;
                }
                prev = Prev::Other;
                continue;
            }
            line_comment(&mut s);
            break;
        }
        // 長括弧文字列 [[...]] / [==[...]==]
        if s.peek_byte() == Some(b'[') {
            if let Some(level) = long_bracket_level(s.remaining()) {
                next_state = lua_long_bracket(&mut s, 0, level, false);
                if next_state.is_some() {
                    break;
                }
                prev = Prev::Other;
                continue;
            }
        }
        match s.peek_byte() {
            Some(q @ (b'\'' | b'"')) => {
                quoted(&mut s, q, true, false);
                prev = Prev::Other;
            }
            _ if is_digit(&s) => {
                number(&mut s);
                prev = Prev::Other;
            }
            _ => {
                if let Some(p) = emit_ident(&mut s, false, prev, &opts) {
                    prev = p;
                } else if let Some(p) = emit_symbol(&mut s) {
                    prev = p;
                } else {
                    s.emit_char(TokenKind::Plain);
                    prev = Prev::Other;
                }
            }
        }
    }
    finish(s, next_state)
}

/// `[` + `=`*level + `[` の形なら level を返す。
fn long_bracket_level(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut level = 0usize;
    while bytes.get(1 + level) == Some(&b'=') {
        level += 1;
    }
    if bytes.get(1 + level) == Some(&b'[') {
        Some(level as u32)
    } else {
        None
    }
}

/// Lua 長括弧（文字列 / コメント）を読み進める。
/// `prefix_len` は `--` など長括弧の前の部分の長さ。
fn lua_long_bracket(
    s: &mut Scanner,
    prefix_len: usize,
    level: u32,
    comment: bool,
) -> Option<State> {
    let start = s.pos;
    s.pos += prefix_len + 1 + level as usize + 1;
    let term = format!("]{}]", "=".repeat(level as usize));
    let closed = s.scan_until(&term);
    s.push(
        if comment {
            TokenKind::Comment
        } else {
            TokenKind::String
        },
        start,
        s.pos,
    );
    if closed {
        None
    } else {
        Some(State::from_mode(Mode::LuaLongBracket { level, comment }))
    }
}
