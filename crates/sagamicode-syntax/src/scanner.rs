//! 行内スキャナの共通部品。バイト位置で進むが、識別子など
//! マルチバイト文字を含む箇所は必ず文字境界で切る。

use crate::token::{Token, TokenKind};

/// 「この行の残りに目的の文字が無い」ことを覚えておくためのビット。
/// `[[[[...` や `${${${...` のような入力で、開始位置ごとに末尾まで
/// 探し直して二乗時間になるのを防ぐ。
pub(crate) const DEAD_CLOSE_BRACE: u32 = 1 << 0;
pub(crate) const DEAD_CLOSE_BRACKET: u32 = 1 << 1;

pub(crate) struct Scanner<'a> {
    pub line: &'a str,
    pub bytes: &'a [u8],
    pub pos: usize,
    pub tokens: Vec<Token>,
    /// 探索失敗の記憶（DEAD_* ビット）。行ごとにリセットされる。
    pub dead_searches: u32,
}

impl<'a> Scanner<'a> {
    pub fn new(line: &'a str) -> Self {
        Self {
            line,
            bytes: line.as_bytes(),
            pos: 0,
            tokens: Vec::new(),
            dead_searches: 0,
        }
    }

    pub fn eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    pub fn remaining(&self) -> &'a str {
        &self.line[self.pos..]
    }

    pub fn starts_with(&self, s: &str) -> bool {
        self.remaining().starts_with(s)
    }

    pub fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    pub fn byte_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    pub fn peek_char(&self) -> Option<char> {
        self.remaining().chars().next()
    }

    /// `start..end` をトークンとして積む。直前と同種で隣接していれば統合する。
    pub fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        if start >= end {
            return;
        }
        if let Some(last) = self.tokens.last_mut() {
            if last.kind == kind && last.range.end == start {
                last.range.end = end;
                return;
            }
        }
        self.tokens.push(Token::new(kind, start..end));
    }

    /// 現在位置から `end` までを `kind` として消費する。
    pub fn emit_to(&mut self, kind: TokenKind, end: usize) {
        let end = end.min(self.bytes.len());
        self.push(kind, self.pos, end);
        self.pos = end;
    }

    /// 現在位置から `len` バイトを `kind` として消費する。
    pub fn emit_len(&mut self, kind: TokenKind, len: usize) {
        self.emit_to(kind, self.pos + len);
    }

    /// 行末まで `kind` として消費する。
    pub fn emit_rest(&mut self, kind: TokenKind) {
        self.emit_to(kind, self.bytes.len());
    }

    /// 1 文字を `kind` として消費する（マルチバイト対応）。
    pub fn emit_char(&mut self, kind: TokenKind) {
        if let Some(c) = self.peek_char() {
            self.emit_len(kind, c.len_utf8());
        }
    }

    /// 空白（スペース・タブ・改行類）を Plain として消費する。消費したら true。
    pub fn consume_whitespace(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.peek_byte(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
        if self.pos > start {
            self.push(TokenKind::Plain, start, self.pos);
            true
        } else {
            false
        }
    }

    /// 現在位置以降で空白を飛ばした位置（消費はしない）。
    pub fn lookahead_non_ws(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.bytes.len() && matches!(self.bytes[i], b' ' | b'\t') {
            i += 1;
        }
        i
    }

    /// 識別子を読み取る。現在位置が識別子開始でなければ None。
    /// `dollar` が true なら `$` も識別子の一部として許す（JS 等）。
    /// 消費はせず、(開始, 終了, テキスト) を返す。
    pub fn peek_ident(&self, dollar: bool) -> Option<(usize, usize, &'a str)> {
        let start = self.pos;
        let mut chars = self.line[start..].char_indices();
        let (_, first) = chars.next()?;
        if !is_ident_start(first, dollar) {
            return None;
        }
        let mut end = start + first.len_utf8();
        for (off, c) in chars {
            if is_ident_continue(c, dollar) {
                end = start + off + c.len_utf8();
            } else {
                break;
            }
        }
        Some((start, end, &self.line[start..end]))
    }

    /// 数値リテラルの終了位置を返す（消費はしない）。
    /// 16/2/8進、小数、指数、桁区切り `_`、型サフィックス（`u32`, `f64`, `n` 等）に対応。
    /// `1..2` のような範囲演算子は数値に含めない。
    pub fn number_end(&self) -> usize {
        let b = self.bytes;
        let mut i = self.pos;
        // 0x / 0b / 0o
        if b.get(i) == Some(&b'0')
            && matches!(b.get(i + 1), Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O'))
        {
            i += 2;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            return i;
        }
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            i += 1;
        }
        // 小数部（`.` の次が数字のときだけ。`1.foo()` や `1..2` を避ける）
        if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
        }
        // 指数部
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(b.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if b.get(j).is_some_and(|c| c.is_ascii_digit()) {
                i = j;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
            }
        }
        // サフィックス（u32, i64, f32, L, UL, n, j 等）
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        i
    }

    /// 現在位置のクォートから始まる文字列を読み進める。
    /// 閉じクォートまで（あれば含む）進み、閉じたかどうかを返す。
    /// トークンの積み上げは呼び出し側が行う。
    pub fn scan_quoted(&mut self, quote: u8, escape: bool) -> bool {
        // 開始クォートを飛ばす
        self.pos += 1;
        self.scan_quoted_body(quote, escape)
    }

    /// 文字列の途中（開始クォート消費済み）から閉じクォートまで読み進める。
    pub fn scan_quoted_body(&mut self, quote: u8, escape: bool) -> bool {
        while self.pos < self.bytes.len() {
            let c = self.bytes[self.pos];
            if escape && c == b'\\' {
                // エスケープ対象の 1 文字を飛ばす（マルチバイトでも境界を守る）
                self.pos += 1;
                if let Some(ch) = self.peek_char() {
                    self.pos += ch.len_utf8();
                }
                continue;
            }
            if c == quote {
                self.pos += 1;
                return true;
            }
            // マルチバイト文字は 1 文字単位で進む
            match self.peek_char() {
                Some(ch) => self.pos += ch.len_utf8(),
                None => break,
            }
        }
        false
    }

    /// `terminator` を探してその直後まで進む。見つかれば true、
    /// なければ行末まで進んで false。
    pub fn scan_until(&mut self, terminator: &str) -> bool {
        if let Some(idx) = self.remaining().find(terminator) {
            self.pos += idx + terminator.len();
            true
        } else {
            self.pos = self.bytes.len();
            false
        }
    }

    /// 現在位置以降で `byte` を探し、相対位置を返す。
    /// 一度見つからなかった文字は、この行では二度と探さない
    /// （残りは短くなる一方なので、後ろでも見つからない）。
    pub fn find_byte_dead(&mut self, byte: u8, dead_bit: u32) -> Option<usize> {
        if self.dead_searches & dead_bit != 0 {
            return None;
        }
        match self.bytes[self.pos..].iter().position(|&b| b == byte) {
            Some(index) => Some(index),
            None => {
                self.dead_searches |= dead_bit;
                None
            }
        }
    }

    /// 残りを Plain として積んでトークン列を確定する。
    pub fn finish(mut self) -> Vec<Token> {
        if self.pos < self.bytes.len() {
            let end = self.bytes.len();
            self.push(TokenKind::Plain, self.pos, end);
            self.pos = end;
        }
        self.tokens
    }
}

pub(crate) fn is_ident_start(c: char, dollar: bool) -> bool {
    c == '_' || (dollar && c == '$') || c.is_alphabetic()
}

pub(crate) fn is_ident_continue(c: char, dollar: bool) -> bool {
    c == '_' || (dollar && c == '$') || c.is_alphanumeric()
}

/// ALL_CAPS（大文字・数字・アンダースコアのみで大文字を1つ以上含む）かどうか。
pub(crate) fn is_all_caps(word: &str) -> bool {
    let mut has_upper = false;
    for c in word.chars() {
        if c.is_ascii_uppercase() {
            has_upper = true;
        } else if !(c.is_ascii_digit() || c == '_') {
            return false;
        }
    }
    has_upper && word.len() > 1
}

/// 先頭が大文字かどうか（型名判定）。
pub(crate) fn starts_uppercase(word: &str) -> bool {
    word.chars().next().is_some_and(|c| c.is_uppercase())
}
