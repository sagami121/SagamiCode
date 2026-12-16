//! データ系言語（TOML / JSON / YAML / HTML / CSS）のトークナイザ。

use crate::highlight::{
    Prev, block_comment, continuation, line_comment, number, operator_or_punct, prev_after_symbol,
    quoted, triple_quoted,
};
use crate::keywords::*;
use crate::language::Language;
use crate::scanner::Scanner;
use crate::token::{CommentTerminator, Mode, State, Token, TokenKind};

fn finish(s: Scanner, state: Option<State>) -> (Vec<Token>, State) {
    (s.finish(), state.unwrap_or_default())
}

// ---------------------------------------------------------------------------
// TOML
// ---------------------------------------------------------------------------

pub(crate) fn toml(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Toml, state) {
        return finish(s, Some(next));
    }
    s.consume_whitespace();
    // テーブルヘッダ [section] / [[array]]
    if s.peek_byte() == Some(b'[') && is_toml_table_header(&s) {
        toml_table_header(&mut s);
        // 後続はコメント等を通常処理
        let next = toml_value(&mut s);
        return finish(s, next);
    }
    // キー = 値 の形ならキー部分を先に処理する
    if let Some(eq) = find_toml_equals(&s) {
        toml_key(&mut s, eq);
        s.consume_whitespace();
        if s.peek_byte() == Some(b'=') {
            s.emit_len(TokenKind::Operator, 1);
        }
    }
    let next = toml_value(&mut s);
    finish(s, next)
}

/// 行頭の `[...]` がテーブルヘッダらしいかどうか。
fn is_toml_table_header(s: &Scanner) -> bool {
    let rest = s.remaining();
    let inner_start = if rest.starts_with("[[") { 2 } else { 1 };
    let close = if inner_start == 2 { "]]" } else { "]" };
    let Some(end) = rest[inner_start..].find(close) else {
        return false;
    };
    let inner = &rest[inner_start..inner_start + end];
    let after = rest[inner_start + end + close.len()..].trim();
    // ヘッダの後ろはコメントか空だけ。中身はキー文字・ドット・クォートのみ。
    (after.is_empty() || after.starts_with('#'))
        && !inner.trim().is_empty()
        && inner
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ' | '\t' | '"' | '\''))
}

fn toml_table_header(s: &mut Scanner) {
    let double = s.starts_with("[[");
    let open_len = if double { 2 } else { 1 };
    s.emit_len(TokenKind::Punctuation, open_len);
    let close = if double { "]]" } else { "]" };
    if let Some(idx) = s.remaining().find(close) {
        let inner_end = s.pos + idx;
        // 中身はキーとして（ドット区切りも含めまとめて）
        let mut i = s.pos;
        while i < inner_end {
            if s.bytes[i] == b'.' {
                if i > s.pos {
                    s.emit_to(TokenKind::Key, i);
                }
                s.emit_len(TokenKind::Punctuation, 1);
                i = s.pos;
            } else {
                i += 1;
            }
        }
        if s.pos < inner_end {
            s.emit_to(TokenKind::Key, inner_end);
        }
        s.emit_len(TokenKind::Punctuation, close.len());
    } else {
        s.emit_rest(TokenKind::Key);
    }
}

/// トップレベルの `=` の位置を探す（文字列・配列・インラインテーブルの中は除く）。
fn find_toml_equals(s: &Scanner) -> Option<usize> {
    let bytes = s.bytes;
    let mut i = s.pos;
    let mut depth = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                // 文字列を飛ばす
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if quote == b'"' && bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b']' | b'}' => {
                depth -= 1;
                i += 1;
            }
            b'#' if depth == 0 => return None,
            b'=' if depth == 0 => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// `eq` の手前までをキーとして積む（ドット区切り・クォートキー対応）。
fn toml_key(s: &mut Scanner, eq: usize) {
    while s.pos < eq {
        if s.consume_whitespace() {
            continue;
        }
        match s.peek_byte() {
            Some(q @ (b'"' | b'\'')) => {
                let start = s.pos;
                s.scan_quoted(q, q == b'"');
                s.push(TokenKind::Key, start, s.pos);
            }
            Some(b'.') => s.emit_len(TokenKind::Punctuation, 1),
            _ => {
                // 裸キー（英数字・_・-・マルチバイト文字）
                let start = s.pos;
                while s.pos < eq {
                    match s.peek_char() {
                        Some(c) if c.is_alphanumeric() || c == '_' || c == '-' => {
                            s.pos += c.len_utf8();
                        }
                        _ => break,
                    }
                }
                if s.pos == start {
                    s.emit_char(TokenKind::Plain);
                } else {
                    s.push(TokenKind::Key, start, s.pos);
                }
            }
        }
    }
}

/// TOML の値部分を処理する。複数行文字列で終われば持ち越し状態を返す。
fn toml_value(s: &mut Scanner) -> Option<State> {
    let mut prev = Prev::None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.peek_byte() == Some(b'#') {
            line_comment(s);
            break;
        }
        // 文字列（基本 / リテラル、単一行 / 複数行）
        if s.starts_with("\"\"\"") || s.starts_with("'''") {
            let quote = s.peek_byte().unwrap();
            if let Some(st) = triple_quoted(s, quote, quote == b'"') {
                return Some(st);
            }
            prev = Prev::Other;
            continue;
        }
        if matches!(s.peek_byte(), Some(b'"' | b'\'')) {
            let q = s.peek_byte().unwrap();
            // インラインテーブルのクォートキー判定
            let start = s.pos;
            s.scan_quoted(q, q == b'"');
            let after = s.lookahead_non_ws(s.pos);
            let kind = if prev == Prev::BraceComma && s.bytes.get(after) == Some(&b'=') {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            s.push(kind, start, s.pos);
            prev = Prev::Other;
            continue;
        }
        if s.peek_byte().is_some_and(|c| c.is_ascii_digit())
            || (matches!(s.peek_byte(), Some(b'+' | b'-'))
                && s.byte_at(1).is_some_and(|c| c.is_ascii_digit()))
        {
            toml_number_or_date(s);
            prev = Prev::Other;
            continue;
        }
        if let Some((_, end, word)) = s.peek_ident(false) {
            let after = s.lookahead_non_ws(end);
            let kind = match word {
                "true" | "false" => TokenKind::Keyword,
                "inf" | "nan" => TokenKind::Number,
                _ if prev == Prev::BraceComma && s.bytes.get(after) == Some(&b'=') => {
                    TokenKind::Key
                }
                _ => TokenKind::Plain,
            };
            s.emit_to(kind, end);
            prev = Prev::Other;
            continue;
        }
        let start = s.pos;
        if operator_or_punct(s) {
            prev = prev_after_symbol(&s.line[start..s.pos]);
        } else {
            s.emit_char(TokenKind::Plain);
            prev = Prev::Other;
        }
    }
    None
}

/// 数値または日時（`1979-05-27T07:32:00Z` 等）を積む。
fn toml_number_or_date(s: &mut Scanner) {
    let start = s.pos;
    if matches!(s.peek_byte(), Some(b'+' | b'-')) {
        s.pos += 1;
    }
    // 日時らしい並び（数字と - : . T Z + を含む）をまとめて取るか判定
    let mut i = s.pos;
    while i < s.bytes.len()
        && matches!(
            s.bytes[i],
            b'0'..=b'9' | b'-' | b':' | b'.' | b'T' | b't' | b'Z' | b'z' | b'+' | b'_'
        )
    {
        i += 1;
    }
    let text = &s.line[s.pos..i];
    let looks_like_date =
        (text.contains('-') && text.matches('-').count() >= 2) || text.contains(':');
    if looks_like_date {
        // 日付と時刻が空白区切りの場合（1979-05-27 07:32:00）
        let mut end = i;
        if s.bytes.get(end) == Some(&b' ')
            && s.bytes.get(end + 1).is_some_and(|c| c.is_ascii_digit())
            && s.line[end + 1..].contains(':')
        {
            let mut j = end + 1;
            while j < s.bytes.len()
                && matches!(
                    s.bytes[j],
                    b'0'..=b'9' | b':' | b'.' | b'Z' | b'z' | b'+' | b'-'
                )
            {
                j += 1;
            }
            end = j;
        }
        s.push(TokenKind::Number, start, end);
        s.pos = end;
    } else {
        s.pos = start;
        if matches!(s.peek_byte(), Some(b'+' | b'-')) {
            s.emit_len(TokenKind::Number, 1);
        }
        number(s);
    }
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

pub(crate) fn json(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Json, state) {
        return finish(s, Some(next));
    }
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        // JSONC のコメントも許容する
        if s.starts_with("//") {
            line_comment(&mut s);
            break;
        }
        if s.starts_with("/*") {
            next_state = block_comment(&mut s, Language::Json, 2, CommentTerminator::StarSlash);
            if next_state.is_some() {
                break;
            }
            continue;
        }
        match s.peek_byte() {
            Some(b'"') => {
                let start = s.pos;
                s.scan_quoted(b'"', true);
                let after = s.lookahead_non_ws(s.pos);
                let kind = if s.bytes.get(after) == Some(&b':') {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                s.push(kind, start, s.pos);
            }
            Some(c)
                if c.is_ascii_digit()
                    || (c == b'-' && s.byte_at(1).is_some_and(|d| d.is_ascii_digit())) =>
            {
                if c == b'-' {
                    s.emit_len(TokenKind::Number, 1);
                }
                number(&mut s);
            }
            _ => {
                if let Some((_, end, word)) = s.peek_ident(false) {
                    let kind = if matches!(word, "true" | "false" | "null") {
                        TokenKind::Keyword
                    } else {
                        TokenKind::Plain
                    };
                    s.emit_to(kind, end);
                } else if !operator_or_punct(&mut s) {
                    s.emit_char(TokenKind::Plain);
                }
            }
        }
    }
    finish(s, next_state)
}

// ---------------------------------------------------------------------------
// YAML
// ---------------------------------------------------------------------------

pub(crate) fn yaml(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    // ブロックスカラーの続き
    if let Mode::YamlBlockScalar { parent_indent } = state.mode {
        let indent = line.bytes().take_while(|&c| c == b' ').count();
        let blank = line.trim().is_empty();
        if blank || indent > parent_indent {
            let mut end = line.len();
            while end > 0 && matches!(line.as_bytes()[end - 1], b'\n' | b'\r') {
                end -= 1;
            }
            if end > 0 {
                s.emit_to(TokenKind::String, end);
            }
            return finish(s, Some(state.clone()));
        }
        // インデントが戻ったら通常処理へ
    }
    if let Some(next) = continuation(&mut s, Language::Yaml, state) {
        return finish(s, Some(next));
    }
    let line_indent = line.bytes().take_while(|&c| c == b' ').count();
    let mut next_state = None;
    // スカラーが始まる位置かどうか（キー・アンカー等の判定用）
    let mut scalar_start = true;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        let c = s.peek_byte().unwrap();
        // コメント（行頭、または空白の後）
        if c == b'#' && (s.pos == 0 || matches!(s.bytes[s.pos - 1], b' ' | b'\t')) {
            line_comment(&mut s);
            break;
        }
        // ドキュメントマーカー
        if scalar_start
            && (s.starts_with("---") || s.starts_with("..."))
            && matches!(s.byte_at(3), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
        {
            s.emit_len(TokenKind::Keyword, 3);
            scalar_start = true;
            continue;
        }
        // リスト記号・複合キー記号
        if scalar_start
            && matches!(c, b'-' | b'?' | b':')
            && matches!(s.byte_at(1), Some(b' ' | b'\t') | None)
            && !(c == b'-' && s.byte_at(1).is_some_and(|d| d.is_ascii_digit()))
        {
            s.emit_len(TokenKind::Punctuation, 1);
            scalar_start = true;
            continue;
        }
        // ブロックスカラー指示子 | / >（値の位置で、後ろが修飾子とコメントだけ）
        if scalar_start && matches!(c, b'|' | b'>') && is_yaml_block_scalar_indicator(&s) {
            let start = s.pos;
            s.pos += 1;
            while matches!(s.peek_byte(), Some(b'+' | b'-' | b'0'..=b'9')) {
                s.pos += 1;
            }
            s.push(TokenKind::Operator, start, s.pos);
            next_state = Some(State::from_mode(Mode::YamlBlockScalar {
                parent_indent: line_indent,
            }));
            scalar_start = false;
            continue;
        }
        // アンカー &name / エイリアス *name / タグ !!str
        if scalar_start && matches!(c, b'&' | b'*' | b'!') {
            let start = s.pos;
            s.pos += 1;
            if s.peek_byte() == Some(b'!') {
                s.pos += 1;
            }
            let mut consumed = false;
            while let Some(ch) = s.peek_char() {
                if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/' | '.') {
                    s.pos += ch.len_utf8();
                    consumed = true;
                } else {
                    break;
                }
            }
            if consumed {
                s.push(TokenKind::Attribute, start, s.pos);
                scalar_start = true;
                continue;
            }
            s.pos = start;
        }
        // キー判定（スカラー開始位置のみ）
        if scalar_start {
            if let Some(key_end) = yaml_key_end(&s) {
                // クォートキーはクォートごとキー色
                s.emit_to(TokenKind::Key, key_end);
                s.consume_whitespace();
                if s.peek_byte() == Some(b':') {
                    s.emit_len(TokenKind::Punctuation, 1);
                }
                scalar_start = true;
                continue;
            }
        }
        // 文字列
        if c == b'"' {
            next_state = quoted(&mut s, b'"', true, true);
            if next_state.is_some() {
                break;
            }
            scalar_start = false;
            continue;
        }
        if c == b'\'' {
            yaml_single_quoted(&mut s);
            scalar_start = false;
            continue;
        }
        // 数値（符号・.inf・.nan 含む）
        if c.is_ascii_digit()
            || (matches!(c, b'-' | b'+' | b'.') && s.byte_at(1).is_some_and(|d| d.is_ascii_digit()))
        {
            if matches!(c, b'-' | b'+') {
                s.emit_len(TokenKind::Number, 1);
            }
            number(&mut s);
            scalar_start = false;
            continue;
        }
        // フロー記号
        if matches!(c, b'[' | b']' | b'{' | b'}' | b',') {
            s.emit_len(TokenKind::Punctuation, 1);
            scalar_start = matches!(c, b'[' | b'{' | b',');
            continue;
        }
        if c == b':' && matches!(s.byte_at(1), Some(b' ' | b'\t' | b',' | b'}' | b']') | None) {
            s.emit_len(TokenKind::Punctuation, 1);
            scalar_start = true;
            continue;
        }
        // プレーン スカラー / キーワード値
        let start = s.pos;
        while !s.eof() {
            let b = s.peek_byte().unwrap();
            if matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}'
            ) {
                break;
            }
            if b == b':' && matches!(s.byte_at(1), Some(b' ' | b'\t') | None) {
                break;
            }
            if b == b'#' && s.pos > start && matches!(s.bytes[s.pos - 1], b' ' | b'\t') {
                break;
            }
            match s.peek_char() {
                Some(ch) => s.pos += ch.len_utf8(),
                None => break,
            }
        }
        if s.pos == start {
            s.emit_char(TokenKind::Plain);
        } else {
            let word = &s.line[start..s.pos];
            let kind = if matches!(
                word,
                "true"
                    | "false"
                    | "null"
                    | "True"
                    | "False"
                    | "Null"
                    | "TRUE"
                    | "FALSE"
                    | "NULL"
                    | "yes"
                    | "no"
                    | "on"
                    | "off"
                    | "~"
                    | ".inf"
                    | "-.inf"
                    | ".nan"
            ) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            s.push(kind, start, s.pos);
        }
        scalar_start = false;
    }
    finish(s, next_state)
}

/// `|` / `>` の後ろが修飾子（`+`/`-`/数字）と空白・コメントだけかどうか。
fn is_yaml_block_scalar_indicator(s: &Scanner) -> bool {
    let rest = &s.remaining()[1..];
    let rest = rest.trim_start_matches(['+', '-']);
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.trim();
    rest.is_empty() || rest.starts_with('#')
}

/// 現在位置から始まるキーの終了位置（コロンの手前、末尾空白除く）を返す。
/// キーでなければ None。
fn yaml_key_end(s: &Scanner) -> Option<usize> {
    let bytes = s.bytes;
    let start = s.pos;
    // クォートキー
    if matches!(bytes.get(start), Some(b'"' | b'\'')) {
        let quote = bytes[start];
        let mut i = start + 1;
        while i < bytes.len() && bytes[i] != quote {
            if quote == b'"' && bytes[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let key_end = i + 1;
        let after = s.lookahead_non_ws(key_end);
        if bytes.get(after) == Some(&b':')
            && matches!(bytes.get(after + 1), Some(b' ' | b'\t') | None)
        {
            return Some(key_end);
        }
        return None;
    }
    // プレーンキー: `: ` または行末コロンまで（フロー記号や # を含まない）
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b':' if matches!(bytes.get(i + 1), Some(b' ' | b'\t' | b'\n' | b'\r') | None) => {
                let key_end = s.line[start..i].trim_end().len() + start;
                if key_end > start {
                    return Some(key_end);
                }
                return None;
            }
            b'[' | b']' | b'{' | b'}' | b',' | b'\n' | b'\r' => return None,
            b'#' if i > start && matches!(bytes[i - 1], b' ' | b'\t') => return None,
            _ => i += 1,
        }
    }
    None
}

/// YAML のシングルクォート文字列（`''` がエスケープ）。
fn yaml_single_quoted(s: &mut Scanner) {
    let start = s.pos;
    s.pos += 1;
    while s.pos < s.bytes.len() {
        if s.peek_byte() == Some(b'\'') {
            if s.byte_at(1) == Some(b'\'') {
                s.pos += 2;
                continue;
            }
            s.pos += 1;
            break;
        }
        match s.peek_char() {
            Some(ch) => s.pos += ch.len_utf8(),
            None => break,
        }
    }
    s.push(TokenKind::String, start, s.pos);
}

// ---------------------------------------------------------------------------
// HTML
// ---------------------------------------------------------------------------

enum HtmlMode {
    Text,
    Tag {
        quote: Option<u8>,
        raw_text: Option<Language>,
    },
    RawText {
        language: Language,
        inner: State,
    },
}

pub(crate) fn html(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    // コメントの続きは共通処理で
    if matches!(state.mode, Mode::BlockComment { .. }) {
        if let Some(next) = continuation(&mut s, Language::Html, state) {
            return finish(s, Some(next));
        }
    }
    let mut mode = match &state.mode {
        Mode::HtmlTag { quote, raw_text } => HtmlMode::Tag {
            quote: *quote,
            raw_text: *raw_text,
        },
        Mode::HtmlRawText { language, inner } => HtmlMode::RawText {
            language: *language,
            inner: (**inner).clone(),
        },
        _ => HtmlMode::Text,
    };
    let mut next_state = None;
    'outer: while !s.eof() {
        match &mut mode {
            HtmlMode::RawText { language, inner } => {
                let lang = *language;
                let close_tag = if lang == Language::JavaScript {
                    "</script"
                } else {
                    "</style"
                };
                let rest = s.remaining();
                match find_case_insensitive(rest, close_tag) {
                    Some(0) => {
                        mode = HtmlMode::Text;
                    }
                    Some(idx) => {
                        let (tokens, next_inner) =
                            crate::highlight::highlight_line(lang, &rest[..idx], inner);
                        let offset = s.pos;
                        push_offset_tokens(&mut s, tokens, offset);
                        s.pos += idx;
                        *inner = next_inner;
                        mode = HtmlMode::Text;
                    }
                    None => {
                        let (tokens, next_inner) =
                            crate::highlight::highlight_line(lang, rest, inner);
                        let offset = s.pos;
                        push_offset_tokens(&mut s, tokens, offset);
                        s.pos = s.bytes.len();
                        next_state = Some(State::from_mode(Mode::HtmlRawText {
                            language: lang,
                            inner: Box::new(next_inner),
                        }));
                        break 'outer;
                    }
                }
            }
            HtmlMode::Tag { quote, raw_text } => {
                if let Some(q) = *quote {
                    // 属性値の続き
                    let start = s.pos;
                    let closed = s.scan_quoted_body(q, false);
                    s.push(TokenKind::String, start, s.pos);
                    if closed {
                        *quote = None;
                    } else {
                        next_state = Some(State::from_mode(Mode::HtmlTag {
                            quote: Some(q),
                            raw_text: *raw_text,
                        }));
                        break 'outer;
                    }
                    continue;
                }
                if s.consume_whitespace() {
                    continue;
                }
                match s.peek_byte() {
                    Some(b'>') => {
                        s.emit_len(TokenKind::Punctuation, 1);
                        mode = match *raw_text {
                            Some(lang) => HtmlMode::RawText {
                                language: lang,
                                inner: State::normal(),
                            },
                            None => HtmlMode::Text,
                        };
                    }
                    Some(b'/') if s.byte_at(1) == Some(b'>') => {
                        s.emit_len(TokenKind::Punctuation, 2);
                        mode = HtmlMode::Text;
                    }
                    Some(b'=') => {
                        s.emit_len(TokenKind::Operator, 1);
                        s.consume_whitespace();
                        match s.peek_byte() {
                            Some(q @ (b'"' | b'\'')) => {
                                let start = s.pos;
                                let closed = s.scan_quoted(q, false);
                                s.push(TokenKind::String, start, s.pos);
                                if !closed {
                                    next_state = Some(State::from_mode(Mode::HtmlTag {
                                        quote: Some(q),
                                        raw_text: *raw_text,
                                    }));
                                    break 'outer;
                                }
                            }
                            Some(_) => {
                                // クォートなし属性値
                                let start = s.pos;
                                while let Some(c) = s.peek_byte() {
                                    if matches!(c, b' ' | b'\t' | b'>' | b'\n' | b'\r') {
                                        break;
                                    }
                                    s.pos += 1;
                                }
                                s.push(TokenKind::String, start, s.pos);
                            }
                            None => {}
                        }
                    }
                    Some(_) => {
                        // 属性名
                        let start = s.pos;
                        while let Some(c) = s.peek_char() {
                            if c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.' | '@') {
                                s.pos += c.len_utf8();
                            } else {
                                break;
                            }
                        }
                        if s.pos == start {
                            s.emit_char(TokenKind::Plain);
                        } else {
                            s.push(TokenKind::Attribute, start, s.pos);
                        }
                    }
                    None => break 'outer,
                }
            }
            HtmlMode::Text => {
                if s.starts_with("<!--") {
                    next_state = block_comment(&mut s, Language::Html, 4, CommentTerminator::Html);
                    if next_state.is_some() {
                        break 'outer;
                    }
                    continue;
                }
                if s.peek_byte() == Some(b'<') {
                    // <!DOCTYPE ...> / <?...?>
                    if s.starts_with("<!") || s.starts_with("<?") {
                        html_declaration(&mut s);
                        continue;
                    }
                    let closing = s.starts_with("</");
                    let name_start = s.pos + if closing { 2 } else { 1 };
                    let name_first = s.line[name_start..].chars().next();
                    if name_first.is_some_and(|c| c.is_alphabetic()) {
                        s.emit_len(TokenKind::Punctuation, if closing { 2 } else { 1 });
                        let start = s.pos;
                        while let Some(c) = s.peek_char() {
                            if c.is_alphanumeric() || c == '-' {
                                s.pos += c.len_utf8();
                            } else {
                                break;
                            }
                        }
                        let tag = &s.line[start..s.pos];
                        s.push(TokenKind::Type, start, s.pos);
                        let raw_text = if closing {
                            None
                        } else if tag.eq_ignore_ascii_case("script") {
                            Some(Language::JavaScript)
                        } else if tag.eq_ignore_ascii_case("style") {
                            Some(Language::Css)
                        } else {
                            None
                        };
                        mode = HtmlMode::Tag {
                            quote: None,
                            raw_text,
                        };
                        continue;
                    }
                    s.emit_len(TokenKind::Plain, 1);
                    continue;
                }
                if s.peek_byte() == Some(b'&') {
                    if let Some(len) = html_entity_len(s.remaining()) {
                        s.emit_len(TokenKind::Constant, len);
                        continue;
                    }
                }
                // テキスト（次の < か & まで）
                let start = s.pos;
                while !s.eof() && !matches!(s.peek_byte(), Some(b'<' | b'&')) {
                    match s.peek_char() {
                        Some(ch) => s.pos += ch.len_utf8(),
                        None => break,
                    }
                }
                if s.pos == start {
                    s.emit_char(TokenKind::Plain);
                } else {
                    s.push(TokenKind::Plain, start, s.pos);
                }
            }
        }
    }
    if next_state.is_none() {
        next_state = match mode {
            HtmlMode::Tag { quote, raw_text } => {
                Some(State::from_mode(Mode::HtmlTag { quote, raw_text }))
            }
            HtmlMode::RawText { language, inner } => Some(State::from_mode(Mode::HtmlRawText {
                language,
                inner: Box::new(inner),
            })),
            HtmlMode::Text => None,
        };
    }
    finish(s, next_state)
}

/// `<!DOCTYPE html>` などの宣言を処理する。
fn html_declaration(s: &mut Scanner) {
    s.emit_len(TokenKind::Punctuation, 2);
    s.consume_whitespace();
    if let Some((_, end, _)) = s.peek_ident(false) {
        s.emit_to(TokenKind::Keyword, end);
    }
    // 残りは > まで属性として
    let start = s.pos;
    if let Some(idx) = s.remaining().find('>') {
        if idx > 0 {
            s.push(TokenKind::Attribute, start, start + idx);
            s.pos = start + idx;
        }
        s.emit_len(TokenKind::Punctuation, 1);
    } else {
        s.emit_rest(TokenKind::Attribute);
    }
}

/// HTML 実体参照 `&amp;` `&#123;` `&#x1F600;` の長さ。
pub(crate) fn html_entity_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'&') {
        return None;
    }
    let mut i = 1;
    if bytes.get(i) == Some(&b'#') {
        i += 1;
        if matches!(bytes.get(i), Some(b'x' | b'X')) {
            i += 1;
            let start = i;
            while bytes.get(i).is_some_and(|c| c.is_ascii_hexdigit()) {
                i += 1;
            }
            if i == start {
                return None;
            }
        } else {
            let start = i;
            while bytes.get(i).is_some_and(|c| c.is_ascii_digit()) {
                i += 1;
            }
            if i == start {
                return None;
            }
        }
    } else {
        let start = i;
        while bytes.get(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    if bytes.get(i) == Some(&b';') {
        Some(i + 1)
    } else {
        None
    }
}

fn find_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// 部分文字列に対するトークンをオフセット付きで積む。
pub(crate) fn push_offset_tokens(s: &mut Scanner, tokens: Vec<Token>, offset: usize) {
    for t in tokens {
        s.push(t.kind, t.range.start + offset, t.range.end + offset);
    }
}

// ---------------------------------------------------------------------------
// CSS
// ---------------------------------------------------------------------------

pub(crate) fn css(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    if let Some(next) = continuation(&mut s, Language::Css, state) {
        return finish(s, Some(next));
    }
    let mut next_state = None;
    let mut prev = Prev::None;
    // 直前がプロパティ名で、次に来るコロンが区切りである状態
    let mut after_property = false;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        if s.starts_with("/*") {
            next_state = block_comment(&mut s, Language::Css, 2, CommentTerminator::StarSlash);
            if next_state.is_some() {
                break;
            }
            prev = Prev::Other;
            continue;
        }
        // SCSS/LESS の行コメント（URL 内の // は直前が空白等でないので除外）
        if s.starts_with("//")
            && (s.pos == 0 || matches!(s.bytes[s.pos - 1], b' ' | b'\t' | b';' | b'{' | b'}'))
        {
            line_comment(&mut s);
            break;
        }
        let c = s.peek_byte().unwrap();
        // @media 等のアットルール / LESS 変数
        if c == b'@' {
            let start = s.pos;
            s.pos += 1;
            if let Some((_, end, word)) = css_ident(&s) {
                let kind = if contains(CSS_AT_RULES, word) {
                    TokenKind::Keyword
                } else {
                    TokenKind::Attribute
                };
                s.push(kind, start, end);
                s.pos = end;
            } else {
                s.push(TokenKind::Operator, start, s.pos);
            }
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // 文字列
        if matches!(c, b'"' | b'\'') {
            quoted(&mut s, c, true, false);
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // #id セレクタ / 色コード
        if c == b'#' {
            let start = s.pos;
            s.pos += 1;
            if let Some((_, end, word)) = css_ident(&s) {
                let is_color = matches!(word.len(), 3 | 4 | 6 | 8)
                    && word.bytes().all(|b| b.is_ascii_hexdigit())
                    && matches!(prev, Prev::Operator | Prev::BraceComma);
                s.push(
                    if is_color {
                        TokenKind::Number
                    } else {
                        TokenKind::Attribute
                    },
                    start,
                    end,
                );
                s.pos = end;
            } else {
                s.push(TokenKind::Operator, start, s.pos);
            }
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // .class セレクタ（数値 .5 は下の数値処理へ）
        if c == b'.'
            && s.byte_at(1)
                .is_some_and(|d| d == b'_' || d == b'-' || d.is_ascii_alphabetic())
        {
            let start = s.pos;
            s.pos += 1;
            if let Some((_, end, _)) = css_ident(&s) {
                s.push(TokenKind::Attribute, start, end);
                s.pos = end;
            }
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // :pseudo / ::pseudo（プロパティ直後のコロンは区切り）
        if c == b':' && !after_property {
            let double = s.byte_at(1) == Some(b':');
            let name_pos = s.pos + if double { 2 } else { 1 };
            let mut probe = Scanner::new(s.line);
            probe.pos = name_pos;
            if let Some((_, end, _)) = css_ident(&probe) {
                // 関数型疑似クラス :not(...) は名前まで
                s.push(TokenKind::Attribute, s.pos, end);
                s.pos = end;
                prev = Prev::Other;
                continue;
            }
        }
        // 数値 + 単位
        if c.is_ascii_digit()
            || (c == b'.' && s.byte_at(1).is_some_and(|d| d.is_ascii_digit()))
            || (c == b'-'
                && (s.byte_at(1).is_some_and(|d| d.is_ascii_digit())
                    || (s.byte_at(1) == Some(b'.')
                        && s.byte_at(2).is_some_and(|d| d.is_ascii_digit()))))
        {
            if c == b'-' {
                s.emit_len(TokenKind::Number, 1);
            }
            let end = if s.peek_byte() == Some(b'.') {
                // .5em 形式
                let mut i = s.pos + 1;
                while i < s.bytes.len() && s.bytes[i].is_ascii_digit() {
                    i += 1;
                }
                i
            } else {
                s.number_end()
            };
            // 単位（px, em, %, s, fr 等）を数値に含める
            let mut unit_end = end;
            if s.bytes.get(unit_end) == Some(&b'%') {
                unit_end += 1;
            } else {
                while unit_end < s.bytes.len()
                    && (s.bytes[unit_end].is_ascii_alphabetic() || s.bytes[unit_end] == b'%')
                {
                    unit_end += 1;
                }
            }
            s.emit_to(TokenKind::Number, unit_end);
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // !important（残り全体を小文字化コピーしない。!!!!... のような
        // 入力で二乗にならないよう先頭 9 文字だけを見る）
        if c == b'!'
            && s.line[s.pos + 1..]
                .trim_start()
                .get(..9)
                .is_some_and(|head| head.eq_ignore_ascii_case("important"))
        {
            let start = s.pos;
            s.pos += 1;
            s.consume_whitespace();
            // 空白トークンを取り除いて !important として統合する
            if let Some(last) = s.tokens.last() {
                if last.kind == TokenKind::Plain && last.range.start == start + 1 {
                    s.tokens.pop();
                }
            }
            if let Some((_, end, _)) = css_ident(&s) {
                s.pos = end;
            }
            s.push(TokenKind::Keyword, start, s.pos);
            prev = Prev::Other;
            after_property = false;
            continue;
        }
        // 識別子
        if let Some((_, end, word)) = css_ident(&s) {
            let after = s.lookahead_non_ws(end);
            let next = s.bytes.get(after).copied();
            let is_property = next == Some(b':')
                && (contains(CSS_PROPERTIES, word)
                    || word.starts_with("--")
                    || (word.contains('-')
                        && matches!(s.bytes.get(after + 1), Some(b' ' | b'\t')))
                    || (matches!(prev, Prev::BraceComma | Prev::None)
                        && matches!(s.bytes.get(after + 1), Some(b' ' | b'\t'))));
            let kind = if word.starts_with("--") {
                if is_property {
                    TokenKind::Attribute
                } else {
                    TokenKind::Variable
                }
            } else if is_property {
                TokenKind::Attribute
            } else if next == Some(b'(') {
                TokenKind::Function
            } else if contains(CSS_VALUES, word)
                && matches!(prev, Prev::Operator | Prev::BraceComma)
            {
                TokenKind::Keyword
            } else if matches!(prev, Prev::None | Prev::BraceComma | Prev::Operator)
                && matches!(
                    next,
                    Some(b'{' | b',' | b':' | b'.' | b'#' | b'[' | b'>' | b'+' | b'~')
                )
            {
                // 要素セレクタ
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            after_property = is_property;
            s.emit_to(kind, end);
            prev = Prev::Other;
            continue;
        }
        // 記号
        let start = s.pos;
        if operator_or_punct(&mut s) {
            prev = prev_after_symbol(&s.line[start..s.pos]);
            if s.line[start..s.pos] != *":" {
                after_property = false;
            }
        } else {
            s.emit_char(TokenKind::Plain);
            prev = Prev::Other;
            after_property = false;
        }
    }
    finish(s, next_state)
}

/// CSS 識別子（ハイフン含む、カスタムプロパティ `--x` 含む）。
fn css_ident<'a>(s: &Scanner<'a>) -> Option<(usize, usize, &'a str)> {
    let start = s.pos;
    let mut i = start;
    // 先頭のハイフン（-webkit-... / --custom）
    while s.bytes.get(i) == Some(&b'-') && i - start < 2 {
        i += 1;
    }
    let mut chars = s.line[i..].char_indices();
    match chars.next() {
        Some((_, c)) if c == '_' || c.is_alphabetic() => {
            i += c.len_utf8();
        }
        _ => return None,
    }
    let mut end = i;
    while end < s.bytes.len() {
        let ch = s.line[end..].chars().next().unwrap();
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    Some((start, end, &s.line[start..end]))
}
