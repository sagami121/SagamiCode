//! テキスト系言語（Markdown / シェル / PowerShell / バッチ）のトークナイザ。

use crate::highlight::{continuation, line_comment, number, quoted};
use crate::keywords::*;
use crate::language::Language;
use crate::scanner::{DEAD_CLOSE_BRACE, DEAD_CLOSE_BRACKET, Scanner};
use crate::token::{CommentTerminator, Mode, State, Token, TokenKind};

fn finish(s: Scanner, state: Option<State>) -> (Vec<Token>, State) {
    (s.finish(), state.unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

pub(crate) fn markdown(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    // フェンスコードブロックの続き
    if let Mode::MarkdownFence {
        marker,
        len,
        language,
        inner,
    } = &state.mode
    {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let run = trimmed.bytes().take_while(|&c| c == *marker).count();
        let rest = trimmed[run..].trim();
        if indent <= 3 && run >= *len as usize && rest.is_empty() {
            // 閉じフェンス
            s.emit_rest(TokenKind::Code);
            return finish(s, None);
        }
        return match language {
            Some(lang) => {
                let (tokens, next_inner) = crate::highlight::highlight_line(*lang, line, inner);
                s.tokens = tokens;
                s.pos = s.bytes.len();
                finish(
                    s,
                    Some(State::from_mode(Mode::MarkdownFence {
                        marker: *marker,
                        len: *len,
                        language: *language,
                        inner: Box::new(next_inner),
                    })),
                )
            }
            None => {
                s.emit_rest(TokenKind::Code);
                finish(s, Some(state.clone()))
            }
        };
    }

    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();

    // フェンス開始 ```lang / ~~~lang
    if indent <= 3 && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
        let marker = trimmed.as_bytes()[0];
        let run = trimmed.bytes().take_while(|&c| c == marker).count();
        let info = trimmed[run..].trim();
        // バッククォートフェンスの情報文字列に ` は含められない
        if marker == b'~' || !info.contains('`') {
            s.consume_whitespace();
            s.emit_len(TokenKind::Punctuation, run);
            s.consume_whitespace();
            if !info.is_empty() {
                let info_start = s.pos;
                let info_end = info_start + info.len();
                s.emit_to(TokenKind::Attribute, info_end);
            }
            let language = info.split_whitespace().next().and_then(Language::from_name);
            return finish(
                s,
                Some(State::from_mode(Mode::MarkdownFence {
                    marker,
                    len: run as u32,
                    language,
                    inner: Box::new(State::normal()),
                })),
            );
        }
    }

    // ATX 見出し
    if indent <= 3 && trimmed.starts_with('#') {
        let run = trimmed.bytes().take_while(|&c| c == b'#').count();
        if run <= 6 && matches!(trimmed.as_bytes().get(run), None | Some(b' ' | b'\t')) {
            s.consume_whitespace();
            s.emit_len(TokenKind::Punctuation, run);
            if !s.eof() {
                s.emit_rest(TokenKind::Heading);
            }
            return finish(s, None);
        }
    }

    // 水平線 / Setext 見出しの下線（行全体をコピーせずに判定する）
    let is_rule = {
        let mut marker: Option<u8> = None;
        let mut count = 0usize;
        let mut valid = true;
        for &byte in trimmed.as_bytes() {
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => {}
                b'-' | b'*' | b'_' | b'=' => {
                    if marker.is_some_and(|m| m != byte) {
                        valid = false;
                        break;
                    }
                    marker = Some(byte);
                    count += 1;
                }
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        valid && count >= 3
    };
    if indent <= 3 && is_rule {
        s.emit_rest(TokenKind::Punctuation);
        return finish(s, None);
    }

    // インデントコード（4 スペース / タブ）
    if (line.starts_with("    ") || line.starts_with('\t')) && !trimmed.is_empty() {
        s.emit_rest(TokenKind::Code);
        return finish(s, None);
    }

    // 引用
    if indent <= 3 && trimmed.starts_with('>') {
        s.consume_whitespace();
        // 連続する > マーカー
        while s.peek_byte() == Some(b'>') {
            s.emit_len(TokenKind::Punctuation, 1);
            s.consume_whitespace();
        }
        markdown_inline(&mut s);
        return finish(s, None);
    }

    // リスト項目
    if let Some(marker_len) = list_marker_len(trimmed) {
        s.consume_whitespace();
        s.emit_len(TokenKind::Punctuation, marker_len);
        s.consume_whitespace();
        // チェックボックス [ ] / [x]
        if s.starts_with("[ ]") || s.starts_with("[x]") || s.starts_with("[X]") {
            s.emit_len(TokenKind::Attribute, 3);
            s.consume_whitespace();
        }
        markdown_inline(&mut s);
        return finish(s, None);
    }

    // リンク参照定義 [id]: url "title"
    if indent <= 3 && trimmed.starts_with('[') {
        if let Some(close) = trimmed.find("]:") {
            s.consume_whitespace();
            s.emit_len(TokenKind::Punctuation, 1);
            let id_end = s.pos + close - 1;
            s.emit_to(TokenKind::Link, id_end);
            s.emit_len(TokenKind::Punctuation, 2);
            s.consume_whitespace();
            // URL
            let start = s.pos;
            while !s.eof() && !matches!(s.peek_byte(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                s.pos += 1;
            }
            if s.pos > start {
                s.push(TokenKind::Link, start, s.pos);
            }
            markdown_inline(&mut s);
            return finish(s, None);
        }
    }

    markdown_inline(&mut s);
    finish(s, None)
}

/// リストマーカー（`-`, `*`, `+`, `1.`, `1)`）の長さ。後ろに空白が必要。
fn list_marker_len(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    match bytes.first() {
        Some(b'-' | b'*' | b'+') => {
            if matches!(bytes.get(1), Some(b' ' | b'\t')) {
                Some(1)
            } else {
                None
            }
        }
        Some(c) if c.is_ascii_digit() => {
            let digits = bytes.iter().take_while(|c| c.is_ascii_digit()).count();
            if digits <= 9
                && matches!(bytes.get(digits), Some(b'.' | b')'))
                && matches!(bytes.get(digits + 1), Some(b' ' | b'\t'))
            {
                Some(digits + 1)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Markdown インライン要素（強調・コード・リンク等）を処理する。
fn markdown_inline(s: &mut Scanner) {
    // 対応する `]` を 1 回の走査で求めておく。`[[[[...` のような入力で
    // `[` ごとに末尾まで探し直す二乗時間を避けるため。
    let bracket_matches = bracket_match_map(s.line, s.pos);
    // 探索失敗の記憶（残りは短くなる一方なので、再探索は無駄になる）。
    let mut next_gt: Option<Option<usize>> = None; // 次の '>' の絶対位置
    let mut dead_code_run: Option<usize> = None; // これ以上の長さのコードフェンスは閉じない
    let mut dead_emphasis: Vec<(u8, usize)> = Vec::new(); // 閉じが無い (マーカー, 長さ)
    while !s.eof() {
        let c = s.peek_byte().unwrap();
        match c {
            b'\\' => {
                // エスケープ
                s.emit_len(TokenKind::Punctuation, 1);
                if !s.eof() {
                    s.emit_char(TokenKind::Plain);
                }
            }
            b'`' => {
                let run = s.remaining().bytes().take_while(|&b| b == b'`').count();
                let start = s.pos;
                s.pos += run;
                if dead_code_run.is_some_and(|dead| run >= dead) {
                    s.push(TokenKind::Plain, start, s.pos);
                    continue;
                }
                let fence = "`".repeat(run);
                if let Some(idx) = s.remaining().find(&fence) {
                    s.pos += idx + run;
                    s.push(TokenKind::Code, start, s.pos);
                } else {
                    // これより長いフェンスも、残りの中では閉じない。
                    dead_code_run = Some(match dead_code_run {
                        Some(dead) => dead.min(run),
                        None => run,
                    });
                    s.push(TokenKind::Plain, start, s.pos);
                }
            }
            b'!' if s.byte_at(1) == Some(b'[') => {
                if !markdown_link(s, true, &bracket_matches) {
                    s.emit_len(TokenKind::Plain, 1);
                }
            }
            b'[' => {
                if !markdown_link(s, false, &bracket_matches) {
                    s.emit_len(TokenKind::Plain, 1);
                }
            }
            b'<' => {
                if !markdown_autolink_or_tag(s, &mut next_gt) {
                    s.emit_len(TokenKind::Plain, 1);
                }
            }
            b'&' => {
                if let Some(len) = crate::lang_data::html_entity_len(s.remaining()) {
                    s.emit_len(TokenKind::Constant, len);
                } else {
                    s.emit_len(TokenKind::Plain, 1);
                }
            }
            b'*' | b'_' | b'~' => {
                if !markdown_emphasis(s, c, &mut dead_emphasis) {
                    s.emit_len(TokenKind::Plain, 1);
                }
            }
            b'|' => {
                s.emit_len(TokenKind::Punctuation, 1);
            }
            _ => {
                // 通常テキスト（特殊文字の手前まで）
                let start = s.pos;
                while !s.eof() {
                    let b = s.peek_byte().unwrap();
                    if matches!(
                        b,
                        b'\\' | b'`' | b'!' | b'[' | b'<' | b'&' | b'*' | b'_' | b'~' | b'|'
                    ) {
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
                    s.push(TokenKind::Plain, start, s.pos);
                }
            }
        }
    }
}

/// `from` 以降の `[` について、対応する `]` の位置を 1 回の走査で求める。
/// エスケープされた括弧は数えない（従来の markdown_link の数え方と同じ）。
fn bracket_match_map(line: &str, from: usize) -> std::collections::HashMap<usize, usize> {
    let bytes = line.as_bytes();
    let mut stack: Vec<usize> = Vec::new();
    let mut matches = std::collections::HashMap::new();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => stack.push(i),
            b']' => {
                if let Some(open) = stack.pop() {
                    matches.insert(open, i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    matches
}

/// `[text](url)` / `![alt](url)` / `[text][ref]` を処理する。
/// リンクらしくなければ消費せず false。
fn markdown_link(
    s: &mut Scanner,
    image: bool,
    bracket_matches: &std::collections::HashMap<usize, usize>,
) -> bool {
    let start = s.pos;
    let bracket_start = start + if image { 1 } else { 0 };
    // 対応する ] は事前に求めた対応表から引く
    let bytes = s.bytes;
    let Some(&close) = bracket_matches.get(&bracket_start) else {
        return false;
    };
    let after = bytes.get(close + 1).copied();
    if after != Some(b'(') && after != Some(b'[') {
        return false;
    }
    if image {
        s.emit_len(TokenKind::Punctuation, 1);
    }
    s.emit_len(TokenKind::Punctuation, 1); // [
    if close > s.pos {
        s.emit_to(TokenKind::Link, close);
    }
    s.emit_len(TokenKind::Punctuation, 1); // ]
    if after == Some(b'(') {
        s.emit_len(TokenKind::Punctuation, 1); // (
        s.consume_whitespace();
        // URL（<...> 形式も可）
        if s.peek_byte() == Some(b'<') {
            if let Some(gt) = s.remaining().find('>') {
                let end = s.pos + gt + 1;
                s.emit_to(TokenKind::Link, end);
            }
        } else {
            let url_start = s.pos;
            let mut paren_depth = 0i32;
            while !s.eof() {
                match s.peek_byte().unwrap() {
                    b'(' => paren_depth += 1,
                    b')' => {
                        if paren_depth == 0 {
                            break;
                        }
                        paren_depth -= 1;
                    }
                    b' ' | b'\t' => break,
                    _ => {}
                }
                s.pos += 1;
            }
            if s.pos > url_start {
                s.push(TokenKind::Link, url_start, s.pos);
            }
        }
        s.consume_whitespace();
        // タイトル "..." / '...' / (...)
        if matches!(s.peek_byte(), Some(b'"' | b'\'')) {
            let q = s.peek_byte().unwrap();
            quoted(s, q, true, false);
            s.consume_whitespace();
        }
        if s.peek_byte() == Some(b')') {
            s.emit_len(TokenKind::Punctuation, 1);
        }
    } else {
        // [ref] 形式
        s.emit_len(TokenKind::Punctuation, 1); // [
        if let Some(end) = s.remaining().find(']') {
            let ref_end = s.pos + end;
            if ref_end > s.pos {
                s.emit_to(TokenKind::Link, ref_end);
            }
            s.emit_len(TokenKind::Punctuation, 1); // ]
        } else {
            s.emit_rest(TokenKind::Link);
        }
    }
    true
}

/// `<https://...>` 自動リンク、または `<b>` のような HTML タグ。
fn markdown_autolink_or_tag(s: &mut Scanner, next_gt: &mut Option<Option<usize>>) -> bool {
    // 次の '>' の位置を覚えておく（<<<<... のような入力で
    // '<' ごとに末尾まで探し直さないため）。
    let gt_abs = match *next_gt {
        Some(Some(gt)) if gt >= s.pos => Some(gt),
        Some(None) => None,
        _ => {
            let found = s.remaining().find('>').map(|idx| s.pos + idx);
            *next_gt = Some(found);
            found
        }
    };
    let Some(gt_abs) = gt_abs else {
        return false;
    };
    let rest = s.remaining();
    let gt = gt_abs - s.pos;
    let inner = &rest[1..gt];
    if inner.contains("://")
        || inner.starts_with("mailto:")
        || (inner.contains('@') && !inner.contains(' '))
    {
        s.emit_len(TokenKind::Link, gt + 1);
        return true;
    }
    let inner_trim = inner.trim_start_matches('/');
    if inner_trim.chars().next().is_some_and(|c| c.is_alphabetic()) && !inner.contains('\n') {
        s.emit_len(TokenKind::Attribute, gt + 1);
        return true;
    }
    false
}

/// `**太字**` / `*斜体*` / `__太字__` / `_斜体_` / `~~打ち消し~~`。
fn markdown_emphasis(s: &mut Scanner, marker: u8, dead_emphasis: &mut Vec<(u8, usize)>) -> bool {
    let rest = s.remaining();
    let run = rest.bytes().take_while(|&b| b == marker).count();
    // 打ち消しは ~~ のみ
    if marker == b'~' && run < 2 {
        return false;
    }
    // 単語内アンダースコア（snake_case）は強調にしない
    if marker == b'_'
        && s.pos > 0
        && s.line[..s.pos]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric())
    {
        return false;
    }
    let use_len = if run >= 2 { 2 } else { 1 };
    let fence = (marker as char).to_string().repeat(use_len);
    let after_open = &rest[use_len..];
    // 開きの直後が空白なら強調でない
    if after_open.starts_with([' ', '\t']) || after_open.is_empty() {
        return false;
    }
    if dead_emphasis.contains(&(marker, use_len)) {
        return false;
    }
    let Some(idx) = after_open.find(&fence) else {
        // このマーカー・長さの閉じは残りの中に無い。
        dead_emphasis.push((marker, use_len));
        return false;
    };
    if idx == 0 {
        return false;
    }
    // 閉じの直前が空白なら強調でない
    if after_open[..idx].ends_with([' ', '\t']) {
        return false;
    }
    // 単一マーカーの場合、閉じ側が二重マーカーの一部でないこと
    s.emit_len(TokenKind::Emphasis, use_len + idx + use_len);
    true
}

// ---------------------------------------------------------------------------
// シェル（sh / bash / zsh）
// ---------------------------------------------------------------------------

pub(crate) fn shell(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    // ヒアドキュメントの続き
    if let Mode::ShellHeredoc { delimiters } = &state.mode {
        if let Some(first) = delimiters.first() {
            if line.trim() == first {
                s.emit_rest(TokenKind::String);
                let rest: Vec<String> = delimiters[1..].to_vec();
                let next = if rest.is_empty() {
                    None
                } else {
                    Some(State::from_mode(Mode::ShellHeredoc { delimiters: rest }))
                };
                return finish(s, next);
            }
            s.emit_rest(TokenKind::String);
            return finish(s, Some(state.clone()));
        }
    }
    if let Some(next) = continuation(&mut s, Language::Shell, state) {
        return finish(s, Some(next));
    }
    let mut next_state = None;
    let mut pending_heredocs: Vec<String> = Vec::new();
    let mut command_pos = true;
    let mut word_start = true;
    while !s.eof() {
        if s.consume_whitespace() {
            word_start = true;
            continue;
        }
        let c = s.peek_byte().unwrap();
        // コメント（単語の先頭の #）
        if c == b'#' && word_start {
            line_comment(&mut s);
            break;
        }
        // ヒアドキュメント / ヒアストリング
        if s.starts_with("<<<") {
            s.emit_len(TokenKind::Operator, 3);
            command_pos = false;
            word_start = true;
            continue;
        }
        if s.starts_with("<<") {
            s.emit_len(TokenKind::Operator, 2);
            if s.peek_byte() == Some(b'-') {
                s.emit_len(TokenKind::Operator, 1);
            }
            s.consume_whitespace();
            if let Some(delim) = shell_heredoc_delimiter(&mut s) {
                pending_heredocs.push(delim);
            }
            command_pos = false;
            word_start = true;
            continue;
        }
        // 文字列
        if c == b'\'' {
            next_state = quoted(&mut s, b'\'', false, true);
            if next_state.is_some() {
                break;
            }
            command_pos = false;
            word_start = false;
            continue;
        }
        if c == b'"' {
            next_state = shell_double_quoted(&mut s);
            if next_state.is_some() {
                break;
            }
            command_pos = false;
            word_start = false;
            continue;
        }
        // $'...' ANSI-C クォート
        if s.starts_with("$'") {
            s.emit_len(TokenKind::String, 1);
            next_state = quoted(&mut s, b'\'', true, true);
            if next_state.is_some() {
                break;
            }
            command_pos = false;
            word_start = false;
            continue;
        }
        // 変数展開・コマンド置換
        if c == b'$' {
            if shell_dollar(&mut s) {
                command_pos = false;
                word_start = false;
                continue;
            }
        }
        if c == b'`' {
            let start = s.pos;
            s.pos += 1;
            let closed = s.scan_quoted_body(b'`', true);
            let _ = closed;
            s.push(TokenKind::String, start, s.pos);
            command_pos = false;
            word_start = false;
            continue;
        }
        // 演算子
        if matches!(c, b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')') {
            let start = s.pos;
            while matches!(s.peek_byte(), Some(b'|' | b'&' | b';' | b'<' | b'>')) {
                s.pos += 1;
            }
            if s.pos == start {
                s.pos += 1; // ( )
            }
            // リダイレクト先はコマンド位置ではない
            let op = &s.line[start..s.pos];
            command_pos = matches!(op, "|" | "||" | "&" | "&&" | ";" | ";;" | "(");
            s.push(TokenKind::Operator, start, s.pos);
            word_start = true;
            continue;
        }
        // 単語
        if let Some((start, end, word)) = shell_word(&s) {
            // 代入 VAR=value（コマンド位置、または export/local 等の後）
            if let Some(eq) = word.find('=') {
                let name = &word[..eq];
                if !name.is_empty()
                    && name.chars().all(|ch| ch == '_' || ch.is_alphanumeric())
                    && name
                        .chars()
                        .next()
                        .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
                    && !word[eq..].starts_with("==")
                {
                    s.emit_to(TokenKind::Key, start + eq);
                    s.emit_len(TokenKind::Operator, 1);
                    // 値部分は通常の単語/文字列として続けて処理されるよう
                    // ここでは残りを値としてそのまま色付けする
                    if s.pos < end {
                        let value = &s.line[s.pos..end];
                        let kind = if value.bytes().all(|b| b.is_ascii_digit()) {
                            TokenKind::Number
                        } else {
                            TokenKind::Plain
                        };
                        s.emit_to(kind, end);
                    }
                    // 代入の後はまだコマンド位置（VAR=1 cmd 形式）
                    word_start = true;
                    continue;
                }
            }
            let is_keyword = contains(SHELL_KEYWORDS, word)
                && (command_pos
                    || matches!(word, "then" | "do" | "else" | "fi" | "done" | "esac" | "in"));
            let kind = if is_keyword {
                TokenKind::Keyword
            } else if word == "[[" || word == "]]" || word == "[" || word == "]" {
                TokenKind::Keyword
            } else if word.starts_with('-') && word.len() > 1 && !command_pos {
                TokenKind::Attribute
            } else if command_pos {
                TokenKind::Function
            } else if word.bytes().all(|b| b.is_ascii_digit()) {
                TokenKind::Number
            } else {
                TokenKind::Plain
            };
            s.emit_to(kind, end);
            command_pos = is_keyword
                && matches!(
                    word,
                    "if" | "then"
                        | "else"
                        | "elif"
                        | "while"
                        | "until"
                        | "do"
                        | "for"
                        | "case"
                        | "select"
                        | "time"
                        | "!"
                        | "coproc"
                );
            // export/local 等の後は代入が来るのでコマンド位置扱いを維持する
            if is_keyword
                && matches!(
                    word,
                    "export" | "local" | "readonly" | "declare" | "typeset"
                )
            {
                command_pos = true;
            }
            word_start = true;
            continue;
        }
        s.emit_char(TokenKind::Plain);
        word_start = false;
    }
    if next_state.is_none() && !pending_heredocs.is_empty() {
        next_state = Some(State::from_mode(Mode::ShellHeredoc {
            delimiters: pending_heredocs,
        }));
    }
    finish(s, next_state)
}

/// シェルの単語（空白・演算子・クォートの手前まで）。
fn shell_word<'a>(s: &Scanner<'a>) -> Option<(usize, usize, &'a str)> {
    let start = s.pos;
    let mut i = start;
    while i < s.bytes.len() {
        let ch = s.line[i..].chars().next().unwrap();
        if matches!(
            ch,
            ' ' | '\t'
                | '\n'
                | '\r'
                | ';'
                | '|'
                | '&'
                | '<'
                | '>'
                | '('
                | ')'
                | '\''
                | '"'
                | '$'
                | '`'
        ) {
            break;
        }
        if ch == '\\' {
            // エスケープされた次文字も単語に含める
            i += 1;
            if let Some(next) = s.line[i..].chars().next() {
                i += next.len_utf8();
            }
            continue;
        }
        i += ch.len_utf8();
    }
    if i == start {
        None
    } else {
        Some((start, i, &s.line[start..i]))
    }
}

/// ヒアドキュメントの区切り語を読み、区切り文字列を返す。
fn shell_heredoc_delimiter(s: &mut Scanner) -> Option<String> {
    match s.peek_byte() {
        Some(q @ (b'\'' | b'"')) => {
            let start = s.pos;
            s.scan_quoted(q, false);
            let text = &s.line[start..s.pos];
            let delim = text.trim_matches(q as char).to_string();
            s.push(TokenKind::String, start, s.pos);
            Some(delim)
        }
        Some(b'\\') => {
            s.emit_len(TokenKind::String, 1);
            let (_, end, word) = shell_word(s)?;
            let delim = word.to_string();
            s.emit_to(TokenKind::String, end);
            Some(delim)
        }
        _ => {
            let (_, end, word) = shell_word(s)?;
            let delim = word.to_string();
            s.emit_to(TokenKind::String, end);
            Some(delim)
        }
    }
}

/// 二重引用符文字列。中の `$VAR` 等は変数として分ける。
fn shell_double_quoted(s: &mut Scanner) -> Option<State> {
    let mut segment_start = s.pos;
    s.pos += 1; // 開きクォート
    while !s.eof() {
        match s.peek_byte().unwrap() {
            b'\\' => {
                s.pos += 1;
                if let Some(ch) = s.peek_char() {
                    s.pos += ch.len_utf8();
                }
            }
            b'"' => {
                s.pos += 1;
                s.push(TokenKind::String, segment_start, s.pos);
                return None;
            }
            b'$' => {
                // 変数展開の手前までを文字列として積む
                if s.pos > segment_start {
                    s.push(TokenKind::String, segment_start, s.pos);
                }
                if !shell_dollar(s) {
                    segment_start = s.pos;
                    s.pos += 1;
                    continue;
                }
                segment_start = s.pos;
            }
            b'`' => {
                if s.pos > segment_start {
                    s.push(TokenKind::String, segment_start, s.pos);
                }
                let start = s.pos;
                s.pos += 1;
                s.scan_quoted_body(b'`', true);
                s.push(TokenKind::String, start, s.pos);
                segment_start = s.pos;
            }
            _ => {
                let ch = s.peek_char().unwrap();
                s.pos += ch.len_utf8();
            }
        }
    }
    if s.pos > segment_start {
        s.push(TokenKind::String, segment_start, s.pos);
    }
    Some(State::from_mode(Mode::MultilineString {
        quote: b'"',
        escape: true,
    }))
}

/// `$VAR` / `${VAR}` / `$(cmd)` / `$((expr))` / `$1` / `$@` 等を処理する。
fn shell_dollar(s: &mut Scanner) -> bool {
    let start = s.pos;
    match s.byte_at(1) {
        Some(b'(') => {
            // コマンド置換 / 算術展開: 対応する ) まで
            let arithmetic = s.byte_at(2) == Some(b'(');
            let inner_start = start + if arithmetic { 3 } else { 2 };
            if let Some(close) = find_matching_paren(s.line, inner_start) {
                if arithmetic {
                    s.emit_to(TokenKind::Variable, close + 2);
                } else {
                    s.emit_len(TokenKind::Operator, 2);
                    let inner = &s.line[inner_start..close];
                    let (tokens, _) =
                        crate::highlight::highlight_line(Language::Shell, inner, &State::normal());
                    crate::lang_data::push_offset_tokens(s, tokens, inner_start);
                    s.pos = close;
                    s.emit_len(TokenKind::Operator, 1);
                }
            } else {
                s.emit_rest(TokenKind::Variable);
            }
            true
        }
        Some(b'{') => {
            // ${${${... のような入力で末尾まで探し直さない
            if let Some(close) = s.find_byte_dead(b'}', DEAD_CLOSE_BRACE) {
                s.emit_len(TokenKind::Variable, close + 1);
            } else {
                s.emit_rest(TokenKind::Variable);
            }
            true
        }
        Some(c) if c == b'_' || c.is_ascii_alphabetic() => {
            s.pos += 1;
            if let Some((_, end, _)) = s.peek_ident(false) {
                s.push(TokenKind::Variable, start, end);
                s.pos = end;
            }
            true
        }
        Some(c)
            if c.is_ascii_digit()
                || matches!(c, b'@' | b'#' | b'?' | b'$' | b'!' | b'-' | b'*') =>
        {
            s.emit_len(TokenKind::Variable, 2);
            true
        }
        _ => false,
    }
}

/// `from` から括弧の対応を探し、閉じ `)` の位置を返す（クォート内は除く）。
fn find_matching_paren(line: &str, from: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut depth = 1i32;
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if quote == b'"' && bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// PowerShell
// ---------------------------------------------------------------------------

pub(crate) fn powershell(line: &str, state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    // ヒアストリングの続き
    if let Mode::PowerShellHereString { quote } = state.mode {
        let closer = format!("{}@", quote as char);
        if line.starts_with(&closer) {
            s.emit_len(TokenKind::String, 2);
            // 後続は通常処理へ（下のループに任せるため状態なしで続行）
            return powershell_rest(s, true);
        }
        s.emit_rest(TokenKind::String);
        return finish(s, Some(state.clone()));
    }
    if let Some(next) = continuation(&mut s, Language::PowerShell, state) {
        return finish(s, Some(next));
    }
    powershell_rest(s, true)
}

fn powershell_rest(mut s: Scanner, mut command_pos: bool) -> (Vec<Token>, State) {
    let mut next_state = None;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        let c = s.peek_byte().unwrap();
        if s.starts_with("<#") {
            next_state = crate::highlight::block_comment(
                &mut s,
                Language::PowerShell,
                2,
                CommentTerminator::PowerShell,
            );
            if next_state.is_some() {
                break;
            }
            continue;
        }
        if c == b'#' {
            line_comment(&mut s);
            break;
        }
        // ヒアストリング開始 @" / @'（行末にある場合）
        if (s.starts_with("@\"") || s.starts_with("@'")) && s.remaining()[2..].trim().is_empty() {
            let quote = s.byte_at(1).unwrap();
            s.emit_rest(TokenKind::String);
            next_state = Some(State::from_mode(Mode::PowerShellHereString { quote }));
            break;
        }
        // 文字列
        if c == b'\'' {
            // '' がエスケープ。複数行も可
            let start = s.pos;
            s.pos += 1;
            let mut closed = false;
            while !s.eof() {
                if s.peek_byte() == Some(b'\'') {
                    if s.byte_at(1) == Some(b'\'') {
                        s.pos += 2;
                        continue;
                    }
                    s.pos += 1;
                    closed = true;
                    break;
                }
                let ch = s.peek_char().unwrap();
                s.pos += ch.len_utf8();
            }
            s.push(TokenKind::String, start, s.pos);
            if !closed {
                next_state = Some(State::from_mode(Mode::MultilineString {
                    quote: b'\'',
                    escape: false,
                }));
                break;
            }
            command_pos = false;
            continue;
        }
        if c == b'"' {
            next_state = powershell_double_quoted(&mut s);
            if next_state.is_some() {
                break;
            }
            command_pos = false;
            continue;
        }
        // 変数 $name / $env:PATH / ${name} / スプラッティング @name
        if c == b'$'
            || (c == b'@'
                && s.byte_at(1)
                    .is_some_and(|d| d == b'_' || d.is_ascii_alphabetic()))
        {
            if powershell_variable(&mut s) {
                command_pos = false;
                continue;
            }
        }
        // 型リテラル [string] / [System.IO.File] / 属性 [Parameter(...)]
        if c == b'[' {
            if let Some(end) = powershell_type_literal_end(&mut s) {
                let inner = &s.line[s.pos + 1..end - 1];
                let kind = if inner.chars().next().is_some_and(|ch| ch.is_uppercase())
                    && s.bytes.get(end) == Some(&b'(')
                {
                    TokenKind::Attribute
                } else {
                    TokenKind::Type
                };
                s.emit_to(kind, end);
                command_pos = false;
                continue;
            }
        }
        // パラメータ -Name / 演算子 -eq / 負数
        if c == b'-' {
            if let Some((_, end, word)) = s.peek_ident(false) {
                let _ = word;
                let _ = end;
            }
            // -Name 形式
            let rest = s.remaining();
            let name_len = rest[1..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                .count();
            if name_len > 0 && rest.as_bytes()[1].is_ascii_alphabetic() {
                let token = &rest[..1 + name_len];
                let kind = if contains_ci(POWERSHELL_OPERATORS, token) {
                    TokenKind::Keyword
                } else {
                    TokenKind::Attribute
                };
                s.emit_len(kind, 1 + name_len);
                command_pos = false;
                continue;
            }
            if s.byte_at(1).is_some_and(|d| d.is_ascii_digit()) {
                s.emit_len(TokenKind::Number, 1);
                number(&mut s);
                command_pos = false;
                continue;
            }
        }
        if c.is_ascii_digit() {
            number(&mut s);
            command_pos = false;
            continue;
        }
        // 識別子（コマンドレット Verb-Noun 含む）
        if let Some((_, end, word)) = powershell_ident(&s) {
            let kind = if contains_ci(POWERSHELL_KEYWORDS, word) {
                TokenKind::Keyword
            } else if command_pos {
                TokenKind::Function
            } else if s.bytes.get(end) == Some(&b'(') {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            s.emit_to(kind, end);
            command_pos = kind == TokenKind::Keyword
                && matches!(
                    word.to_ascii_lowercase().as_str(),
                    "if" | "elseif"
                        | "else"
                        | "while"
                        | "for"
                        | "foreach"
                        | "do"
                        | "switch"
                        | "try"
                        | "catch"
                        | "finally"
                        | "function"
                        | "filter"
                        | "return"
                        | "throw"
                );
            continue;
        }
        // 演算子・句読点
        let start = s.pos;
        if crate::highlight::operator_or_punct(&mut s) {
            let op = &s.line[start..s.pos];
            command_pos = matches!(op, "|" | ";" | "&" | "{" | "(" | "=" | "&&" | "||");
            continue;
        }
        s.emit_char(TokenKind::Plain);
        command_pos = false;
    }
    finish(s, next_state)
}

/// PowerShell 識別子（コマンドレットのハイフンを含む）。
fn powershell_ident<'a>(s: &Scanner<'a>) -> Option<(usize, usize, &'a str)> {
    let (_, mut end, _) = s.peek_ident(false)?;
    // Verb-Noun 形式
    if s.bytes.get(end) == Some(&b'-')
        && s.bytes
            .get(end + 1)
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        let mut probe = Scanner::new(s.line);
        probe.pos = end + 1;
        if let Some((_, noun_end, _)) = probe.peek_ident(false) {
            end = noun_end;
        }
    }
    Some((s.pos, end, &s.line[s.pos..end]))
}

fn powershell_variable(s: &mut Scanner) -> bool {
    let start = s.pos;
    let prefix = s.peek_byte().unwrap();
    s.pos += 1;
    if s.peek_byte() == Some(b'{') {
        if let Some(close) = s.find_byte_dead(b'}', DEAD_CLOSE_BRACE) {
            s.pos += close + 1;
            s.push(TokenKind::Variable, start, s.pos);
            return true;
        }
        s.pos = start;
        return false;
    }
    // スコープ修飾 $env:PATH / $script:x
    let mut consumed = false;
    while let Some((_, end, _)) = s.peek_ident(false) {
        s.pos = end;
        consumed = true;
        if s.peek_byte() == Some(b':')
            && s.byte_at(1)
                .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        {
            s.pos += 1;
            continue;
        }
        break;
    }
    if !consumed {
        // $_ / $? / $$ など
        if s.peek_byte()
            .is_some_and(|c| matches!(c, b'_' | b'?' | b'$' | b'^'))
        {
            s.pos += 1;
            consumed = true;
        }
    }
    if consumed {
        let word = &s.line[start + 1..s.pos];
        let kind = if prefix == b'$'
            && matches!(
                word.to_ascii_lowercase().as_str(),
                "true" | "false" | "null"
            ) {
            TokenKind::Keyword
        } else {
            TokenKind::Variable
        };
        s.push(kind, start, s.pos);
        true
    } else {
        s.pos = start;
        false
    }
}

/// `[string]` `[int[]]` `[System.IO.FileInfo]` の終了位置。
fn powershell_type_literal_end(s: &mut Scanner) -> Option<usize> {
    // [[[[... のような入力で ']' を末尾まで探し直さない
    let close = s.find_byte_dead(b']', DEAD_CLOSE_BRACKET)?;
    let rest = s.remaining();
    let inner = &rest[1..close];
    if inner.is_empty()
        || !inner
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '[' | ']' | ',' | ' '))
    {
        return None;
    }
    // 既知の型名か、大文字始まりか、ドットを含む場合のみ型とみなす
    let first = inner.chars().next().unwrap();
    let known = matches!(
        inner.to_ascii_lowercase().as_str(),
        "string"
            | "int"
            | "long"
            | "double"
            | "bool"
            | "boolean"
            | "array"
            | "hashtable"
            | "pscustomobject"
            | "void"
            | "object"
            | "datetime"
            | "char"
            | "byte"
            | "float"
            | "decimal"
            | "switch"
            | "scriptblock"
            | "regex"
            | "xml"
            | "guid"
            | "timespan"
    );
    if known || first.is_uppercase() || inner.contains('.') {
        Some(s.pos + close + 1)
    } else {
        None
    }
}

/// PowerShell 二重引用符文字列（エスケープはバッククォート、$変数を分ける）。
fn powershell_double_quoted(s: &mut Scanner) -> Option<State> {
    let mut segment_start = s.pos;
    s.pos += 1;
    while !s.eof() {
        match s.peek_byte().unwrap() {
            b'`' => {
                s.pos += 1;
                if let Some(ch) = s.peek_char() {
                    s.pos += ch.len_utf8();
                }
            }
            b'"' => {
                // "" はエスケープされたクォート
                if s.byte_at(1) == Some(b'"') {
                    s.pos += 2;
                    continue;
                }
                s.pos += 1;
                s.push(TokenKind::String, segment_start, s.pos);
                return None;
            }
            b'$' => {
                if s.pos > segment_start {
                    s.push(TokenKind::String, segment_start, s.pos);
                }
                if !powershell_variable(s) {
                    segment_start = s.pos;
                    s.pos += 1;
                    continue;
                }
                segment_start = s.pos;
            }
            _ => {
                let ch = s.peek_char().unwrap();
                s.pos += ch.len_utf8();
            }
        }
    }
    if s.pos > segment_start {
        s.push(TokenKind::String, segment_start, s.pos);
    }
    Some(State::from_mode(Mode::MultilineString {
        quote: b'"',
        escape: false,
    }))
}

// ---------------------------------------------------------------------------
// バッチ（.bat / .cmd）
// ---------------------------------------------------------------------------

pub(crate) fn batch(line: &str, _state: &State) -> (Vec<Token>, State) {
    let mut s = Scanner::new(line);
    let mut command_pos = true;
    while !s.eof() {
        if s.consume_whitespace() {
            continue;
        }
        let c = s.peek_byte().unwrap();
        // @echo off の @
        if c == b'@' && command_pos {
            s.emit_len(TokenKind::Operator, 1);
            continue;
        }
        // ラベル :label / :: コメント
        if c == b':' && command_pos {
            if s.byte_at(1) == Some(b':') {
                line_comment(&mut s);
                break;
            }
            let start = s.pos;
            s.pos += 1;
            while let Some(ch) = s.peek_char() {
                if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                    s.pos += ch.len_utf8();
                } else {
                    break;
                }
            }
            s.push(TokenKind::Attribute, start, s.pos);
            command_pos = false;
            continue;
        }
        // REM コメント
        if command_pos {
            if let Some((_, end, word)) = s.peek_ident(false) {
                if word.eq_ignore_ascii_case("rem")
                    && matches!(s.bytes.get(end), None | Some(b' ' | b'\t'))
                {
                    line_comment(&mut s);
                    break;
                }
            }
        }
        // 変数 %VAR% / %1 / %~dp0 / %%i / !VAR!
        if c == b'%' || c == b'!' {
            if batch_variable(&mut s, c) {
                command_pos = false;
                continue;
            }
        }
        if c == b'"' {
            quoted(&mut s, b'"', false, false);
            command_pos = false;
            continue;
        }
        // フラグ /Q /S /A-D 等
        if c == b'/' && s.byte_at(1).is_some_and(|d| d.is_ascii_alphabetic()) && !command_pos {
            let start = s.pos;
            s.pos += 1;
            while let Some(ch) = s.peek_char() {
                if ch.is_alphanumeric() || matches!(ch, '-' | ':' | '+' | '*') {
                    s.pos += ch.len_utf8();
                } else {
                    break;
                }
            }
            s.push(TokenKind::Attribute, start, s.pos);
            continue;
        }
        if c.is_ascii_digit() {
            number(&mut s);
            command_pos = false;
            continue;
        }
        // 単語（パス含む）
        if let Some((start, end, word)) = batch_word(&s) {
            // set VAR=value のキー
            if let Some(eq) = word.find('=') {
                let name = &word[..eq];
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|ch| ch == '_' || ch.is_alphanumeric() || ch == ' ')
                {
                    s.emit_to(TokenKind::Key, start + eq);
                    s.emit_len(TokenKind::Operator, 1);
                    if s.pos < end {
                        s.emit_to(TokenKind::Plain, end);
                    }
                    command_pos = false;
                    continue;
                }
            }
            let kind = if contains_ci(BATCH_KEYWORDS, word)
                && (command_pos
                    || matches!(
                        word.to_ascii_lowercase().as_str(),
                        "in" | "do"
                            | "exist"
                            | "defined"
                            | "else"
                            | "equ"
                            | "neq"
                            | "lss"
                            | "leq"
                            | "gtr"
                            | "geq"
                            | "not"
                            | "errorlevel"
                    )) {
                TokenKind::Keyword
            } else if command_pos {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            s.emit_to(kind, end);
            command_pos = kind == TokenKind::Keyword
                && matches!(
                    word.to_ascii_lowercase().as_str(),
                    "if" | "else" | "do" | "call" | "for"
                );
            continue;
        }
        // 演算子・記号
        if matches!(
            c,
            b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'^' | b',' | b';' | b'='
        ) {
            let start = s.pos;
            while matches!(s.peek_byte(), Some(b'&' | b'|' | b'<' | b'>')) {
                s.pos += 1;
            }
            if s.pos == start {
                s.pos += 1;
            }
            let op = &s.line[start..s.pos];
            command_pos = matches!(op, "&" | "&&" | "|" | "||" | "(");
            s.push(TokenKind::Operator, start, s.pos);
            continue;
        }
        s.emit_char(TokenKind::Plain);
        command_pos = false;
    }
    finish(s, None)
}

fn batch_variable(s: &mut Scanner, marker: u8) -> bool {
    let start = s.pos;
    if marker == b'%' {
        // %%i（for 変数）
        if s.byte_at(1) == Some(b'%') && s.byte_at(2).is_some_and(|c| c.is_ascii_alphabetic()) {
            s.emit_len(TokenKind::Variable, 3);
            return true;
        }
        // %1 / %* / %~dp0
        if s.byte_at(1)
            .is_some_and(|c| c.is_ascii_digit() || c == b'*')
        {
            s.emit_len(TokenKind::Variable, 2);
            return true;
        }
        if s.byte_at(1) == Some(b'~') {
            let mut i = s.pos + 2;
            while i < s.bytes.len() && (s.bytes[i].is_ascii_alphabetic() || s.bytes[i] == b'$') {
                i += 1;
            }
            if i > s.pos + 2 {
                s.emit_to(TokenKind::Variable, i);
                return true;
            }
        }
    }
    // %VAR% / !VAR!（置換構文 %VAR:~0,3% 含む）
    let rest = &s.remaining()[1..];
    if let Some(close) = rest.find(marker as char) {
        if close > 0 && !rest[..close].contains([' ', '\t', '"']) {
            s.emit_len(TokenKind::Variable, close + 2);
            return true;
        }
    }
    let _ = start;
    false
}

/// バッチの単語（パス区切り `\` や `:` `.` `-` を含む）。
fn batch_word<'a>(s: &Scanner<'a>) -> Option<(usize, usize, &'a str)> {
    let start = s.pos;
    let mut i = start;
    while i < s.bytes.len() {
        let ch = s.line[i..].chars().next().unwrap();
        if matches!(
            ch,
            ' ' | '\t'
                | '\n'
                | '\r'
                | '&'
                | '|'
                | '<'
                | '>'
                | '('
                | ')'
                | '"'
                | '^'
                | ','
                | ';'
                | '%'
                | '!'
        ) {
            break;
        }
        i += ch.len_utf8();
    }
    if i == start {
        None
    } else {
        Some((start, i, &s.line[start..i]))
    }
}
