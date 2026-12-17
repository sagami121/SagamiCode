//! 編集コア: rope バッファ、カーソル / 選択、Undo / Redo、検索・置換。
//!
//! - `Pos.col` はバイト位置ではなく文字インデックス。
//! - バッファ内部の改行は常に `\n` に正規化される（行文字列に改行は含まない）。
//! - 本文は「行境界で区切った複数行チャンク（目安 2KB）」をノードとする
//!   rope（暗黙 treap）で保持する。各ノードは部分木の集計
//!   （改行数・バイト数・文字数・UTF-16 長・最大行長）を持ち、
//!   行アクセス・編集・各種オフセット変換は O(log n + チャンク内走査)。
//!   チャンク境界が行境界なので `line(i)` はチャンク内スライスで返せる。
//!   外部クレート（ropey 等）は使わない: 行境界チャンクと集計
//!   （UTF-16・最大行長）を自前 API に合わせるためと、依存を増やさないため。
//! - Undo / Redo は全文スナップショットではなく逆編集レコード方式
//!   （範囲＋削除テキスト＋挿入テキスト＋前後のカーソル / 選択）。
//!   上限は 200 件・合計 32MB。1 文字入力の履歴は数十バイトで済む。

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const ZERO: Pos = Pos { line: 0, col: 0 };

    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// 検索オプション（大文字小文字の区別・単語単位・正規表現）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

impl SearchOptions {
    pub fn literal(case_sensitive: bool) -> Self {
        Self {
            case_sensitive,
            whole_word: false,
            regex: false,
        }
    }
}

/// 収集した一致1件（置換用に削除テキストと展開済み挿入テキストも持つ）。
struct CollectedMatch {
    start: Pos,
    end: Pos,
    byte: usize,
    deleted: Arc<str>,
    inserted: Option<Arc<str>>,
}

/// 単語を構成する文字か（単語単位検索の境界判定）。
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// 正規表現をコンパイルする。大小区別なしは `(?i)`、単語単位は
/// `\b(?:...)\b` で包む。エラー時は regex クレートのメッセージを返す。
fn compile_search_regex(query: &str, options: SearchOptions) -> Result<regex::Regex, String> {
    let mut pattern = String::new();
    if !options.case_sensitive {
        pattern.push_str("(?i)");
    }
    if options.whole_word {
        pattern.push_str(r"\b(?:");
        pattern.push_str(query);
        pattern.push_str(r")\b");
    } else {
        pattern.push_str(query);
    }
    regex::Regex::new(&pattern).map_err(|error| error.to_string())
}

/// `Buffer::toggle_comment` に渡すコメント記号。
/// `Line` は行コメント（例: `//`、`#`）、`Block` は各行を囲む記号
/// （例: `<!--` と `-->`）を表す。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommentStyle {
    Line(&'static str),
    Block(&'static str, &'static str),
}

/// 拡張子（先頭の `.` の有無・大文字小文字は問わない）からコメント記号を返す。
/// 未知の拡張子やコメント記号のない形式（`json`、`txt` など）は `None`。
pub fn comment_style_for_extension(ext: &str) -> Option<CommentStyle> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let style = match ext.as_str() {
        // 行コメント `//`
        "rs" | "c" | "h" | "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "cs" | "java"
        | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "mts" | "cts" | "go" | "swift" | "kt"
        | "kts" | "scala" | "sc" | "php" | "dart" | "groovy" | "gradle" | "zig" | "d" | "m"
        | "mm" | "proto" | "sol" | "jsonc" | "json5" | "scss" | "less" | "sass" | "fs" | "fsx"
        | "pas" | "dpr" | "glsl" | "hlsl" | "wgsl" | "cu" | "cuh" => CommentStyle::Line("//"),
        // 行コメント `#`
        "py" | "pyw" | "pyi" | "toml" | "yaml" | "yml" | "sh" | "bash" | "zsh" | "fish" | "rb"
        | "rake" | "gemspec" | "pl" | "pm" | "r" | "ini" | "cfg" | "conf" | "properties"
        | "env" | "ps1" | "psm1" | "mk" | "cmake" | "jl" | "nim" | "nims" | "ex" | "exs" | "cr"
        | "coffee" | "graphql" | "gql" | "tf" | "tfvars" | "hcl" | "nix" | "awk" | "sed"
        | "gitignore" | "dockerignore" | "editorconfig" => CommentStyle::Line("#"),
        // 行コメント `--`
        "sql" | "lua" | "hs" | "lhs" | "elm" | "ada" | "adb" | "ads" | "vhd" | "vhdl" | "purs"
        | "agda" => CommentStyle::Line("--"),
        // 行コメント `%`
        "tex" | "sty" | "cls" | "bib" | "erl" | "hrl" => CommentStyle::Line("%"),
        // 行コメント `;`
        "lisp" | "cl" | "el" | "clj" | "cljs" | "cljc" | "scm" | "rkt" | "asm" => {
            CommentStyle::Line(";")
        }
        // 行コメント `'`
        "vb" | "bas" | "vbs" => CommentStyle::Line("'"),
        // ブロックコメント `<!-- -->`（Markdown もこちら）
        "html" | "htm" | "xhtml" | "xml" | "md" | "markdown" | "mdown" | "mkd" | "svg" | "vue"
        | "svelte" | "astro" | "jsp" => CommentStyle::Block("<!--", "-->"),
        // ブロックコメント `/* */` のみ（CSS は行コメントがない）
        "css" => CommentStyle::Block("/*", "*/"),
        _ => return None,
    };
    Some(style)
}

// ---------------------------------------------------------------------------
// rope: 行境界チャンクの暗黙 treap
// ---------------------------------------------------------------------------

/// チャンクの目標バイト数。行境界で区切るので実際はこの前後になる。
/// 1 行がこれより長い場合はその行単独のチャンクになる。
const CHUNK_TARGET_BYTES: usize = 2048;
/// チャンク数がこれを超え、かつ平均チャンクが小さい場合に再構築して
/// 細分化を解消する（編集を繰り返した行だけが単独チャンク化するため）。
const REBUILD_CHUNK_LIMIT: usize = 8192;
const REBUILD_AVG_BYTES: usize = 512;

/// 部分木の集計。チャンク境界が行境界なので、最大行長も集計できる。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Summary {
    newlines: usize,
    bytes: usize,
    chars: usize,
    utf16: usize,
    max_line_chars: usize,
    chunks: usize,
}

impl Summary {
    fn of_chunk(text: &str) -> Self {
        let mut summary = Summary {
            bytes: text.len(),
            chunks: 1,
            ..Summary::default()
        };
        let mut line_chars = 0usize;
        // 有効な UTF-8 前提のバイト走査: 継続バイト以外が文字の先頭。
        // 4 バイト文字だけ UTF-16 で 2 単位になる。
        for &byte in text.as_bytes() {
            if byte == b'\n' {
                summary.newlines += 1;
                summary.chars += 1;
                summary.utf16 += 1;
                summary.max_line_chars = summary.max_line_chars.max(line_chars);
                line_chars = 0;
            } else if byte & 0xC0 != 0x80 {
                summary.chars += 1;
                summary.utf16 += if byte >= 0xF0 { 2 } else { 1 };
                line_chars += 1;
            }
        }
        // 末尾が改行でないチャンク（文書末尾の行）の分。
        // 改行で終わるチャンクでは line_chars == 0 なので影響しない。
        summary.max_line_chars = summary.max_line_chars.max(line_chars);
        summary
    }

    fn combine(self, other: Summary) -> Summary {
        Summary {
            newlines: self.newlines + other.newlines,
            bytes: self.bytes + other.bytes,
            chars: self.chars + other.chars,
            utf16: self.utf16 + other.utf16,
            max_line_chars: self.max_line_chars.max(other.max_line_chars),
            chunks: self.chunks + other.chunks,
        }
    }
}

/// 行境界で区切られた複数行テキスト。末尾のチャンク以外は `\n` で終わる。
/// チャンク本文は `Arc<str>` で共有する。rope 全体が永続（persistent）
/// 構造なので、バッファ複製（分割ペインの同一ファイル同期）は
/// ルートの Arc を1つ増やすだけで済み、編集は経路上のノードだけを
/// コピーする（構造共有）。
#[derive(Clone, Debug)]
struct Chunk {
    text: Arc<str>,
    summary: Summary,
}

impl Chunk {
    fn new(text: String) -> Self {
        let summary = Summary::of_chunk(&text);
        Self {
            text: Arc::from(text),
            summary,
        }
    }

    fn from_arc(text: Arc<str>) -> Self {
        let summary = Summary::of_chunk(&text);
        Self { text, summary }
    }
}

#[derive(Clone, Debug)]
struct Node {
    chunk: Chunk,
    priority: u64,
    left: Option<Arc<Node>>,
    right: Option<Arc<Node>>,
    summary: Summary,
}

impl Node {
    fn new(chunk: Chunk, priority: u64) -> Arc<Self> {
        let summary = chunk.summary;
        Arc::new(Self {
            chunk,
            priority,
            left: None,
            right: None,
            summary,
        })
    }

    fn update(&mut self) {
        let left = self.left.as_ref().map_or(Summary::default(), |n| n.summary);
        let right = self
            .right
            .as_ref()
            .map_or(Summary::default(), |n| n.summary);
        self.summary = left.combine(self.chunk.summary).combine(right);
    }
}

fn summary_of(node: &Option<Arc<Node>>) -> Summary {
    node.as_ref().map_or(Summary::default(), |n| n.summary)
}

/// treap の merge（左の全要素が右より前）。優先度は小さい方が上。
fn merge(left: Option<Arc<Node>>, right: Option<Arc<Node>>) -> Option<Arc<Node>> {
    match (left, right) {
        (None, right) => right,
        (left, None) => left,
        (Some(left), Some(right)) => {
            if left.priority < right.priority {
                // 共有されているノードはコピーしてから書き換える（永続化）。
                // 共有がなければ make_mut はそのまま返すので追加コストはない。
                let mut left = left;
                let node = Arc::make_mut(&mut left);
                let right_child = merge(node.right.take(), Some(right));
                node.right = right_child;
                node.update();
                Some(left)
            } else {
                let mut right = right;
                let node = Arc::make_mut(&mut right);
                let left_child = merge(Some(left), node.left.take());
                node.left = left_child;
                node.update();
                Some(right)
            }
        }
    }
}

/// 先頭 `newlines` 個の改行までを左に、それ以降を右に分ける。
/// 分割点は行境界になるので、両側ともチャンク境界の不変条件を保つ。
fn split(
    root: Option<Arc<Node>>,
    newlines: usize,
    rng: &mut u64,
) -> (Option<Arc<Node>>, Option<Arc<Node>>) {
    let Some(mut node) = root else {
        return (None, None);
    };
    if newlines == 0 {
        return (None, Some(node));
    }
    let left_newlines = summary_of(&node.left).newlines;
    let chunk_newlines = node.chunk.summary.newlines;
    if newlines <= left_newlines {
        let node_mut = Arc::make_mut(&mut node);
        let (left, rest) = split(node_mut.left.take(), newlines, rng);
        node_mut.left = rest;
        node_mut.update();
        (left, Some(node))
    } else if newlines > left_newlines + chunk_newlines
        || (newlines == left_newlines + chunk_newlines && node.chunk.text.ends_with('\n'))
    {
        let node_mut = Arc::make_mut(&mut node);
        let (rest, right) = split(
            node_mut.right.take(),
            newlines - left_newlines - chunk_newlines,
            rng,
        );
        node_mut.right = rest;
        node_mut.update();
        (Some(node), right)
    } else {
        // チャンク内部の行境界で割る。チャンクが改行で終わらない場合
        // （文書末尾の行を含む）は、最後の改行の直後で割って
        // 末尾の部分行を右へ回す。
        let in_chunk = newlines - left_newlines; // 1 <= in_chunk <= chunk_newlines
        let byte = byte_after_nth_newline(&node.chunk.text, in_chunk);
        // チャンク本文は共有されているので、割った両側を新しい文字列にする
        // （チャンクは目安2KBなのでコピーは小さい）。
        let right_text: Arc<str> = Arc::from(&node.chunk.text[byte..]);
        let left_text: Arc<str> = Arc::from(&node.chunk.text[..byte]);
        let node_mut = Arc::make_mut(&mut node);
        node_mut.chunk = Chunk::from_arc(left_text);
        let right_subtree = node_mut.right.take();
        node_mut.update();
        let right_node = Node::new(Chunk::from_arc(right_text), next_priority(rng));
        (Some(node), merge(Some(right_node), right_subtree))
    }
}

/// `text` 中で `n` 個目（1 始まり）の `\n` の直後のバイト位置。
fn byte_after_nth_newline(text: &str, n: usize) -> usize {
    let mut start = 0usize;
    for _ in 0..n {
        match text[start..].find('\n') {
            Some(pos) => start += pos + 1,
            None => return text.len(),
        }
    }
    start
}

/// 行境界で区切ったチャンク範囲。空文字列では空。
fn chunk_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut chunk_start = 0usize;
    let mut line_start = 0usize;
    while line_start < text.len() {
        let line_end = match text[line_start..].find('\n') {
            Some(pos) => line_start + pos + 1,
            None => text.len(),
        };
        if line_end - chunk_start >= CHUNK_TARGET_BYTES {
            ranges.push(chunk_start..line_end);
            chunk_start = line_end;
        }
        line_start = line_end;
    }
    if chunk_start < text.len() {
        ranges.push(chunk_start..text.len());
    }
    ranges
}

/// 所有文字列をチャンク化して treap を作る。1 チャンクならコピーなし。
fn build_owned(text: String, rng: &mut u64) -> Option<Arc<Node>> {
    let ranges = chunk_ranges(&text);
    if ranges.len() <= 1 {
        if text.is_empty() {
            return None;
        }
        return Some(Node::new(Chunk::new(text), next_priority(rng)));
    }
    let mut root = None;
    for range in ranges {
        let node = Node::new(Chunk::new(text[range].to_owned()), next_priority(rng));
        root = merge(root, Some(node));
    }
    root
}

fn next_priority(rng: &mut u64) -> u64 {
    // splitmix64
    *rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *rng;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// チャンクの位置情報（行アクセス・オフセット変換用）。
struct Located<'a> {
    chunk: &'a Chunk,
    /// チャンク先頭行の行番号。
    base_line: usize,
    base_bytes: usize,
    base_chars: usize,
    base_utf16: usize,
}

#[derive(Clone, Debug)]
struct Rope {
    root: Option<Arc<Node>>,
    rng: u64,
}

impl Rope {
    fn new() -> Self {
        Self {
            root: None,
            rng: 0x853c_49e6_748f_ea9b,
        }
    }

    fn from_str(text: &str) -> Self {
        let mut rope = Self::new();
        for range in chunk_ranges(text) {
            rope.push_chunk(text[range].to_owned());
        }
        rope
    }

    /// 所有権を受け取る構築。1 チャンクに収まる場合はコピーなしで移す。
    /// 複数チャンクの場合はチャンク単位にコピーし、元の文字列は解放される
    /// （削除した部分のメモリが残らないよう共有はしない）。
    fn from_owned(text: String) -> Self {
        let mut rope = Self::new();
        rope.root = build_owned(text, &mut rope.rng);
        rope
    }

    fn push_chunk(&mut self, text: String) {
        debug_assert!(!text.is_empty());
        let node = Node::new(Chunk::new(text), next_priority(&mut self.rng));
        self.root = merge(self.root.take(), Some(node));
    }

    fn summary(&self) -> Summary {
        summary_of(&self.root)
    }

    fn line_count(&self) -> usize {
        self.summary().newlines + 1
    }

    /// 行範囲 `[start_line, end_line]` を `segment` で置き換える。
    /// `segment` は置換後のその行範囲のテキストで、`end_line` が最終行で
    /// ない場合は末尾に `\n` を含むこと（呼び出し側が付ける）。
    fn replace_line_range(
        &mut self,
        start_line: usize,
        end_line: usize,
        segment: String,
        total_lines: usize,
    ) {
        let (left, rest) = split(self.root.take(), start_line, &mut self.rng);
        let right = if end_line + 1 < total_lines {
            let (_, right) = split(rest, end_line - start_line + 1, &mut self.rng);
            right
        } else {
            None // 残り（最終行まで）は捨てる
        };
        // 優先度は自分の乱数状態から取る（毎回同じ優先度だと treap が退化する）。
        let segment_root = build_owned(segment, &mut self.rng);
        self.root = merge(merge(left, segment_root), right);
    }

    fn locate_line(&self, line: usize) -> Option<Located<'_>> {
        let mut node = self.root.as_deref()?;
        let (mut base_line, mut base_bytes, mut base_chars, mut base_utf16) = (0, 0, 0, 0);
        loop {
            let left = summary_of(&node.left);
            let chunk_line = base_line + left.newlines;
            if line < chunk_line {
                node = node.left.as_deref()?;
                continue;
            }
            let chunk = &node.chunk;
            if line < chunk_line + chunk.summary.newlines
                || (line == chunk_line + chunk.summary.newlines && !chunk.text.ends_with('\n'))
            {
                return Some(Located {
                    chunk,
                    base_line: chunk_line,
                    base_bytes: base_bytes + left.bytes,
                    base_chars: base_chars + left.chars,
                    base_utf16: base_utf16 + left.utf16,
                });
            }
            // このチャンクより後ろの行。
            base_line = chunk_line + chunk.summary.newlines;
            base_bytes += left.bytes + chunk.summary.bytes;
            base_chars += left.chars + chunk.summary.chars;
            base_utf16 += left.utf16 + chunk.summary.utf16;
            node = node.right.as_deref()?;
        }
    }

    fn line(&self, line: usize) -> &str {
        if line > self.summary().newlines {
            return "";
        }
        match self.locate_line(line) {
            Some(located) => chunk_line_text(&located.chunk.text, line - located.base_line),
            // 文書が改行で終わる場合の最終空行。
            None => "",
        }
    }

    /// `pos`（クランプ済み前提）のバイトオフセット。
    fn pos_to_byte(&self, pos: Pos) -> usize {
        match self.locate_line(pos.line) {
            None => self.summary().bytes,
            Some(located) => {
                let line_start =
                    byte_after_nth_newline(&located.chunk.text, pos.line - located.base_line);
                let line_text = chunk_line_text(&located.chunk.text, pos.line - located.base_line);
                located.base_bytes + line_start + byte_index(line_text, pos.col)
            }
        }
    }

    fn pos_to_char_offset(&self, pos: Pos) -> usize {
        match self.locate_line(pos.line) {
            None => self.summary().chars,
            Some(located) => {
                let byte = self.pos_to_byte_in_chunk(&located, pos);
                located.base_chars + located.chunk.text[..byte].chars().count()
            }
        }
    }

    fn pos_to_utf16_offset(&self, pos: Pos) -> usize {
        match self.locate_line(pos.line) {
            None => self.summary().utf16,
            Some(located) => {
                let byte = self.pos_to_byte_in_chunk(&located, pos);
                located.base_utf16
                    + located.chunk.text[..byte]
                        .chars()
                        .map(char::len_utf16)
                        .sum::<usize>()
            }
        }
    }

    /// チャンク内での `pos` のバイト位置。
    fn pos_to_byte_in_chunk(&self, located: &Located<'_>, pos: Pos) -> usize {
        let line_offset = pos.line - located.base_line;
        let line_start = byte_after_nth_newline(&located.chunk.text, line_offset);
        let line_text = chunk_line_text(&located.chunk.text, line_offset);
        line_start + byte_index(line_text, pos.col)
    }

    fn end_pos(&self) -> Pos {
        let last = self.summary().newlines;
        Pos::new(last, char_len(self.line(last)))
    }

    fn byte_to_pos(&self, offset: usize) -> Pos {
        let total = self.summary().bytes;
        if offset >= total {
            return self.end_pos();
        }
        let mut node = self.root.as_deref().expect("offset < total implies root");
        let mut base_line = 0usize;
        let mut rest = offset;
        loop {
            let left = summary_of(&node.left);
            if rest < left.bytes {
                node = node.left.as_deref().expect("left subtree");
                continue;
            }
            rest -= left.bytes;
            let chunk_line = base_line + left.newlines;
            if rest < node.chunk.summary.bytes {
                return pos_in_chunk(&node.chunk.text, chunk_line, rest);
            }
            rest -= node.chunk.summary.bytes;
            base_line = chunk_line + node.chunk.summary.newlines;
            node = node.right.as_deref().expect("right subtree");
        }
    }

    fn char_offset_to_pos(&self, offset: usize) -> Pos {
        if offset >= self.summary().chars {
            return self.end_pos();
        }
        let mut node = self.root.as_deref().expect("offset < total implies root");
        let mut base_line = 0usize;
        let mut rest = offset;
        loop {
            let left = summary_of(&node.left);
            if rest < left.chars {
                node = node.left.as_deref().expect("left subtree");
                continue;
            }
            rest -= left.chars;
            let chunk_line = base_line + left.newlines;
            if rest < node.chunk.summary.chars {
                let mut line = chunk_line;
                let mut col = 0usize;
                for (index, ch) in node.chunk.text.chars().enumerate() {
                    if index == rest {
                        return Pos::new(line, col);
                    }
                    if ch == '\n' {
                        line += 1;
                        col = 0;
                    } else {
                        col += 1;
                    }
                }
                return Pos::new(line, col);
            }
            rest -= node.chunk.summary.chars;
            base_line = chunk_line + node.chunk.summary.newlines;
            node = node.right.as_deref().expect("right subtree");
        }
    }

    /// UTF-16 オフセットを位置に変換する。サロゲートペアの途中を指す
    /// オフセットは、その文字の直後に丸める（従来の IME 変換と同じ）。
    fn utf16_offset_to_pos(&self, index: usize) -> Pos {
        if index >= self.summary().utf16 {
            return self.end_pos();
        }
        let mut node = self.root.as_deref().expect("index < total implies root");
        let mut base_line = 0usize;
        let mut rest = index;
        loop {
            let left = summary_of(&node.left);
            if rest < left.utf16 {
                node = node.left.as_deref().expect("left subtree");
                continue;
            }
            rest -= left.utf16;
            let chunk_line = base_line + left.newlines;
            if rest < node.chunk.summary.utf16 {
                let mut line = chunk_line;
                let mut col = 0usize;
                let mut count = 0usize;
                for ch in node.chunk.text.chars() {
                    if count >= rest {
                        return Pos::new(line, col);
                    }
                    if ch == '\n' {
                        line += 1;
                        col = 0;
                    } else {
                        col += 1;
                    }
                    count += ch.len_utf16();
                    if count > rest {
                        // サロゲートペアの途中: 文字の直後へ。
                        return Pos::new(line, col);
                    }
                }
                return Pos::new(line, col);
            }
            rest -= node.chunk.summary.utf16;
            base_line = chunk_line + node.chunk.summary.newlines;
            node = node.right.as_deref().expect("right subtree");
        }
    }

    /// UTF-16 オフセットをバイトオフセットに変換する（丸めは上と同じ）。
    fn utf16_to_byte(&self, index: usize) -> usize {
        let pos = self.utf16_offset_to_pos(index);
        self.pos_to_byte(pos)
    }

    fn collect_all(&self, out: &mut String) {
        fn walk(node: &Option<Arc<Node>>, out: &mut String) {
            if let Some(node) = node {
                walk(&node.left, out);
                out.push_str(&node.chunk.text);
                walk(&node.right, out);
            }
        }
        walk(&self.root, out);
    }

    /// バイト範囲 `[start, end)` のテキストを集める（全文コピーはしない）。
    fn collect_range(&self, start: usize, end: usize) -> String {
        let mut out = String::with_capacity(end.saturating_sub(start));
        fn walk(node: &Option<Arc<Node>>, base: usize, start: usize, end: usize, out: &mut String) {
            let Some(node) = node else { return };
            let left = summary_of(&node.left);
            walk(&node.left, base, start, end, out);
            let chunk_start = base + left.bytes;
            let chunk_end = chunk_start + node.chunk.summary.bytes;
            if chunk_start < end && start < chunk_end {
                let from = start.max(chunk_start) - chunk_start;
                let to = end.min(chunk_end) - chunk_start;
                out.push_str(&node.chunk.text[from..to]);
            }
            walk(&node.right, chunk_end, start, end, out);
        }
        if start < end {
            walk(&self.root, 0, start, end, &mut out);
        }
        out
    }

    /// チャンクを文書順に走査する。コールバックが `false` を返したら止める。
    /// 引数は（チャンク, 先頭行番号, 先頭バイトオフセット）。
    fn scan_chunks(&self, callback: &mut dyn FnMut(&Chunk, usize, usize) -> bool) {
        fn walk(
            node: &Option<Arc<Node>>,
            base_line: usize,
            base_byte: usize,
            callback: &mut dyn FnMut(&Chunk, usize, usize) -> bool,
        ) -> bool {
            let Some(node) = node else { return true };
            if !walk(&node.left, base_line, base_byte, callback) {
                return false;
            }
            let left = summary_of(&node.left);
            let chunk_line = base_line + left.newlines;
            let chunk_byte = base_byte + left.bytes;
            if !callback(&node.chunk, chunk_line, chunk_byte) {
                return false;
            }
            walk(
                &node.right,
                chunk_line + node.chunk.summary.newlines,
                chunk_byte + node.chunk.summary.bytes,
                callback,
            )
        }
        walk(&self.root, 0, 0, callback);
    }
}

/// チャンク内の `line_offset` 行目の文字列（改行を含まない）。
fn chunk_line_text(text: &str, line_offset: usize) -> &str {
    let start = byte_after_nth_newline(text, line_offset);
    let rest = &text[start..];
    match rest.find('\n') {
        Some(pos) => &rest[..pos],
        None => rest,
    }
}

/// チャンク内バイト位置 `byte` に対応する位置。改行自体の位置は行末を指す。
fn pos_in_chunk(text: &str, base_line: usize, byte: usize) -> Pos {
    let mut line = base_line;
    let mut col = 0usize;
    for (index, ch) in text.char_indices() {
        if byte <= index {
            return Pos::new(line, col);
        }
        if ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    Pos::new(line, col)
}

// ---------------------------------------------------------------------------
// Undo / Redo: 逆編集レコード
// ---------------------------------------------------------------------------

const UNDO_LIMIT: usize = 200;
/// Undo/Redo レコードの合計バイト上限（大きな置換を繰り返しても
/// メモリを圧迫しないため）。件数上限と併用する。
const UNDO_BYTE_LIMIT: usize = 32 * 1024 * 1024;
/// 最近の編集位置の保持件数（ハイライトキャッシュの無効化範囲判定用）。
const RECENT_EDIT_LIMIT: usize = 128;

/// 1 件の置換。`start_before` は編集前文書でのバイトオフセット、
/// `start_after` は編集後文書でのバイトオフセット
/// （複数編集レコードで前の編集によるずれを織り込んだもの）。
/// 適用は文書の後ろから行うので、前の編集の位置は影響を受けない。
#[derive(Clone, Debug)]
struct Edit {
    start_before: usize,
    start_after: usize,
    deleted: Arc<str>,
    inserted: Arc<str>,
}

/// 1 回の Undo で戻す単位。`replace_all` のような複数箇所の置換も
/// 1 レコードにまとまる（削除・挿入テキストは共有される）。
#[derive(Clone, Debug)]
struct EditRecord {
    edits: Vec<Edit>,
    cursor_before: Pos,
    anchor_before: Option<Pos>,
    cursor_after: Pos,
    anchor_after: Option<Pos>,
    /// `edits` の保持バイト数の見積もり（構築時に 1 回だけ計算する。
    /// 打鍵ごとに全レコード・全編集を走査しないため）。
    byte_len: usize,
}

impl EditRecord {
    fn new(
        edits: Vec<Edit>,
        cursor_before: Pos,
        anchor_before: Option<Pos>,
        cursor_after: Pos,
        anchor_after: Option<Pos>,
    ) -> Self {
        let byte_len = Self::compute_byte_len(&edits);
        Self {
            edits,
            cursor_before,
            anchor_before,
            cursor_after,
            anchor_after,
            byte_len,
        }
    }

    fn compute_byte_len(edits: &[Edit]) -> usize {
        // replace_all のように削除・挿入テキストを Arc で共有する場合は
        // 実体を 1 回だけ数える（共有分を重複計上して履歴を早く捨てない）。
        let mut seen: std::collections::HashSet<*const str> = std::collections::HashSet::new();
        let mut total = 64usize;
        for edit in edits {
            total += 64;
            for text in [&edit.deleted, &edit.inserted] {
                if seen.insert(Arc::as_ptr(text)) {
                    total += text.len();
                }
            }
        }
        total
    }

    fn byte_len(&self) -> usize {
        self.byte_len
    }

    /// IME 差し替えで挿入テキストを更新したときに見積もりを直す。
    fn refresh_byte_len(&mut self) {
        self.byte_len = Self::compute_byte_len(&self.edits);
    }
}

fn push_capped(stack: &mut Vec<Arc<EditRecord>>, record: Arc<EditRecord>) {
    stack.push(record);
    // 件数と合計バイトの両方で古いものから捨てる（最低1件は残す）。
    // 合計はレコード数（最大 201 件）分の整数加算だけで済む。
    let mut total: usize = stack.iter().map(|record| record.byte_len()).sum();
    while stack.len() > 1 && (stack.len() > UNDO_LIMIT || total > UNDO_BYTE_LIMIT) {
        total -= stack[0].byte_len();
        stack.remove(0);
    }
}

/// 1回の編集（版番号が1つ進む単位）の影響範囲。
///
/// `first_line..=last_line` は編集後文書での影響行範囲。
/// `line_delta` は行数の増減（編集後 − 編集前）で、編集前の影響範囲は
/// `first_line..=(last_line - line_delta)` になる。
/// 影響が文書全体に散らばる編集（全置換・Undo/Redo等）では
/// `last_line == usize::MAX` として「first_line 以降すべて」を表す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditJournalEntry {
    pub version: u64,
    pub first_line: usize,
    pub last_line: usize,
    pub line_delta: isize,
}

/// rope ベースのテキストバッファ。
pub struct Buffer {
    /// バッファ個体の一意な ID（UI キャッシュのキー用）。
    /// 再読込で作り直されたバッファと取り違えないため。
    id: u64,
    rope: Rope,
    cursor: Pos,
    anchor: Option<Pos>,
    /// レコードは Arc 共有（バッファ複製時に履歴を深くコピーしないため）。
    undo_stack: Vec<Arc<EditRecord>>,
    redo_stack: Vec<Arc<EditRecord>>,
    /// 上下移動で維持したい列。短い行を通っても元の列に戻れるようにする。
    goal_col: Option<usize>,
    /// 内容が変わるたびに増える版番号（復旧・セッション書き出しの差分検出用）。
    version: u64,
    /// 最近の編集ジャーナル。古い順。ハイライト・折り返しレイアウト・
    /// ミニマップ等の差分更新に使う。
    recent_edits: VecDeque<EditJournalEntry>,
    /// 複数編集の適用中は rope 再構築を後回しにする。
    defer_rebuild: bool,
}

impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Buffer")
            .field("lines", &self.line_count())
            .field("bytes", &self.byte_count())
            .field("cursor", &self.cursor)
            .field("version", &self.version)
            .finish()
    }
}

impl Clone for Buffer {
    /// 複製は同じ文書として扱うため ID を引き継ぐ（分割ペインの
    /// 同一ファイル同期で、ハイライト等のキャッシュが毎打鍵
    /// 作り直されないように）。再読込は `Buffer::from_string` 等で
    /// 新しい ID になるので、そちらとは区別できる。
    /// rope・Undo履歴は Arc 共有なので複製自体は O(1) に近い。
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            rope: self.rope.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
            undo_stack: self.undo_stack.clone(),
            redo_stack: self.redo_stack.clone(),
            goal_col: self.goal_col,
            version: self.version,
            recent_edits: self.recent_edits.clone(),
            defer_rebuild: false,
        }
    }
}

fn next_buffer_id() -> u64 {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffer {
    pub fn new() -> Self {
        Self {
            id: next_buffer_id(),
            rope: Rope::new(),
            cursor: Pos::ZERO,
            anchor: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            version: 0,
            recent_edits: VecDeque::new(),
            defer_rebuild: false,
        }
    }

    /// テキストから作る。`\r\n` / `\r` は `\n` に正規化される。
    /// カーソルは先頭、Undo 履歴は空。
    pub fn from_text(text: &str) -> Self {
        let normalized = normalize_newlines_cow(text);
        let mut buffer = Self::new();
        buffer.rope = Rope::from_str(&normalized);
        buffer
    }

    /// 所有権を受け取って作る（ファイル読み込み用）。
    /// 改行正規化が不要なら中間コピーを作らず、チャンク化の
    /// コピー 1 回だけで済む（1 チャンクに収まる場合はコピーなし）。
    pub fn from_string(text: String) -> Self {
        let mut buffer = Self::new();
        buffer.rope = if text.contains('\r') {
            Rope::from_str(&normalize_newlines_cow(&text))
        } else {
            Rope::from_owned(text)
        };
        buffer
    }

    /// 全文を `\n` 結合で返す。全文コピーになるので必要時のみ呼ぶこと。
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.rope.summary().bytes);
        self.rope.collect_all(&mut out);
        out
    }

    pub fn line_count(&self) -> usize {
        self.rope.line_count()
    }

    /// 指定行の文字列（改行を含まない）。範囲外なら空文字列。
    pub fn line(&self, i: usize) -> &str {
        self.rope.line(i)
    }

    /// `start..end` 行を文書順に走査する（ハイライトの状態計算など、
    /// 多くの行を順に読む場合用。`line(i)` の繰り返しより速い）。
    /// コールバックが `false` を返したら止める。
    pub fn for_each_line(
        &self,
        start: usize,
        end: usize,
        callback: &mut dyn FnMut(usize, &str) -> bool,
    ) {
        let end = end.min(self.line_count());
        if start >= end {
            return;
        }
        if self.rope.root.is_none() {
            callback(0, "");
            return;
        }
        let total_lines = self.line_count();
        self.rope.scan_chunks(&mut |chunk, base_line, _| {
            let text = &chunk.text;
            let mut line = base_line;
            let mut line_start = 0usize;
            loop {
                if line >= end {
                    return false;
                }
                if line_start >= text.len() {
                    // 改行で終わる文書の最終空行。
                    if line == total_lines - 1 && line >= start {
                        return callback(line, "");
                    }
                    return true;
                }
                let line_end = match text[line_start..].find('\n') {
                    Some(pos) => line_start + pos,
                    None => text.len(),
                };
                if line >= start && !callback(line, &text[line_start..line_end]) {
                    return false;
                }
                line += 1;
                if line_end >= text.len() {
                    return true;
                }
                line_start = line_end + 1;
            }
        });
    }

    fn line_char_len(&self, i: usize) -> usize {
        char_len(self.rope.line(i))
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    /// 全文字数（行間の `\n` を含む。`text().chars().count()` と同じ）。O(1)。
    pub fn char_count(&self) -> usize {
        self.rope.summary().chars
    }

    /// 全バイト数（`text().len()` と同じ）。O(1)。
    pub fn byte_count(&self) -> usize {
        self.rope.summary().bytes
    }

    /// 全文の UTF-16 長。O(1)。
    pub fn utf16_len(&self) -> usize {
        self.rope.summary().utf16
    }

    /// 最大行長（文字数）。横スクロールバーの計算用。O(1)。
    pub fn max_line_chars(&self) -> usize {
        self.rope.summary().max_line_chars
    }

    /// 内部チャンク数（診断・計測用）。
    pub fn chunk_count(&self) -> usize {
        self.rope.summary().chunks
    }

    /// 内容の版番号。編集・Undo・Redoで増える。
    pub fn version(&self) -> u64 {
        self.version
    }

    /// バッファ個体の一意な ID。キャッシュのキーに使う。
    pub fn id(&self) -> u64 {
        self.id
    }

    /// `since_version` 以降の編集で影響を受けた最先行。
    /// その行の開始状態（ハイライト等）は変わっていないので、
    /// キャッシュはその行まで有効。編集がなければ `None`。
    /// 記録が残っていないほど古い版を指定した場合は `Some(0)`
    /// （全無効化）を返す。
    pub fn edited_line_floor(&self, since_version: u64) -> Option<usize> {
        if since_version == self.version {
            return None;
        }
        if since_version > self.version {
            return Some(0);
        }
        match self.recent_edits.front() {
            Some(oldest) if oldest.version <= since_version + 1 => self
                .recent_edits
                .iter()
                .filter(|entry| entry.version > since_version)
                .map(|entry| entry.first_line)
                .min()
                .or(Some(0)),
            _ => Some(0),
        }
    }

    /// `since_version` 以降の編集ジャーナル（古い順）。
    /// 記録が残っていないほど古い版、または未来の版では `None`
    /// （呼び出し側は全再計算に落とすこと）。編集がなければ空。
    pub fn edit_journal_since(&self, since_version: u64) -> Option<Vec<EditJournalEntry>> {
        if since_version == self.version {
            return Some(Vec::new());
        }
        if since_version > self.version {
            return None;
        }
        match self.recent_edits.front() {
            Some(oldest) if oldest.version <= since_version + 1 => Some(
                self.recent_edits
                    .iter()
                    .filter(|entry| entry.version > since_version)
                    .copied()
                    .collect(),
            ),
            _ => None,
        }
    }

    /// 編集の影響範囲を記録する。`last_line` は編集後文書での最終影響行
    /// （散らばる編集では `usize::MAX`）、`line_delta` は行数の増減。
    /// 同じ版で複数回呼ばれたら範囲を広げて1件にまとめる。
    fn note_edit(&mut self, first_line: usize, last_line: usize, line_delta: isize) {
        if let Some(back) = self.recent_edits.back_mut()
            && back.version == self.version
        {
            back.first_line = back.first_line.min(first_line);
            back.last_line = back.last_line.max(last_line);
            back.line_delta += line_delta;
            return;
        }
        self.recent_edits.push_back(EditJournalEntry {
            version: self.version,
            first_line,
            last_line,
            line_delta,
        });
        while self.recent_edits.len() > RECENT_EDIT_LIMIT {
            self.recent_edits.pop_front();
        }
    }

    /// 順序付きの選択範囲 `(start, end)`。選択が空なら `None`。
    pub fn selection_range(&self) -> Option<(Pos, Pos)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else if anchor < self.cursor {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }

    /// 選択中のテキスト（行跨ぎは `\n` 結合）。選択が空なら `None`。
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        Some(self.range_text(start, end))
    }

    /// `[start, end)` のテキスト（クランプ済み前提の内部用）。
    fn range_text(&self, start: Pos, end: Pos) -> String {
        self.rope
            .collect_range(self.rope.pos_to_byte(start), self.rope.pos_to_byte(end))
    }

    /// カーソルを移動する。範囲外はクランプされる。
    /// `extend` が真なら選択を伸縮し、偽なら選択を解除する。
    pub fn set_cursor(&mut self, pos: Pos, extend: bool) {
        let pos = self.clamp_pos(pos);
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
        self.goal_col = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::ZERO);
        self.cursor = self.end_pos();
        self.goal_col = None;
    }

    /// 選択範囲を置換して `text` を挿入する（選択がなければカーソル位置へ挿入）。
    /// `\r\n` / `\r` は `\n` に正規化される。Undo に記録される。
    pub fn insert_text(&mut self, text: &str) {
        self.insert_inner(text, true);
    }

    /// `insert_text` と同じだが、直前の記録済み編集に吸収できる場合は
    /// 新しい Undo レコードを作らない（IME 変換中文字列の差し替え用）。
    /// 吸収できない場合は編集を失わないよう通常どおり記録する。
    /// 現在はテストでのみ使用。
    #[cfg(test)]
    pub fn insert_text_no_undo(&mut self, text: &str) {
        self.insert_inner(text, false);
    }

    fn insert_inner(&mut self, text: &str, record_undo: bool) {
        let (start, end) = self.selection_range().unwrap_or((self.cursor, self.cursor));
        self.replace_range(start, end, text, record_undo);
    }

    /// `[start, end)` を `text` で置換し、カーソルを挿入末尾へ置いて選択を解除する。
    /// `start > end` なら入れ替える。範囲外はクランプされる。
    /// 空範囲へ空文字列を入れる場合は何もしない（Undo も記録しない）。
    ///
    /// `record_undo == false` で、直前の記録済み編集が挿入した範囲を
    /// ちょうど置き換える場合は、そのレコードの挿入テキストを更新する
    /// （IME 変換中文字列の差し替えを 1 回の Undo で戻せるようにするため）。
    /// 吸収できない場合（範囲や内容が直前レコードと一致しない等）は、
    /// 記録なし編集を残して Undo で文書が壊れないよう、この編集自体を
    /// 1 件の Undo レコードとして記録する。
    pub fn replace_range(&mut self, start: Pos, end: Pos, text: &str, record_undo: bool) {
        let (start, end) = if start <= end {
            (self.clamp_pos(start), self.clamp_pos(end))
        } else {
            (self.clamp_pos(end), self.clamp_pos(start))
        };
        let normalized = normalize_newlines_cow(text);
        if start == end && normalized.is_empty() {
            return;
        }
        let cursor_after = insertion_end(start, &normalized);
        let start_byte = self.rope.pos_to_byte(start);
        // IME 変換中の差し替えなら直前レコードに吸収する。
        // 位置だけでなく現在の内容が直前の挿入テキストと一致することも確認する
        // （別の編集を挟んだ場合に誤って吸収して履歴を壊さないため）。
        let absorbed = if record_undo {
            false
        } else {
            let end_byte = self.rope.pos_to_byte(end);
            let current_text = self.range_text(start, end);
            match self.undo_stack.last_mut() {
                Some(top) if top.edits.len() == 1 => {
                    let top = Arc::make_mut(top);
                    let edit = &mut top.edits[0];
                    if edit.start_before == start_byte
                        && edit.start_before + edit.inserted.len() == end_byte
                        && current_text.as_str() == &*edit.inserted
                    {
                        edit.inserted = Arc::from(normalized.as_ref());
                        top.cursor_after = cursor_after;
                        top.anchor_after = None;
                        top.refresh_byte_len();
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            }
        };
        if !absorbed {
            let deleted = self.range_text(start, end);
            push_capped(
                &mut self.undo_stack,
                Arc::new(EditRecord::new(
                    vec![Edit {
                        start_before: start_byte,
                        start_after: start_byte,
                        deleted: Arc::from(deleted),
                        inserted: Arc::from(normalized.as_ref()),
                    }],
                    self.cursor,
                    self.anchor,
                    cursor_after,
                    None,
                )),
            );
        }
        self.redo_stack.clear();
        self.replace_range_inner(start, end, &normalized);
        self.cursor = cursor_after;
        self.anchor = None;
        self.goal_col = None;
        self.note_edit(
            start.line,
            cursor_after.line,
            cursor_after.line as isize - end.line as isize,
        );
    }

    /// 実際の置換を行い、挿入末尾の位置を返す。Undo 記録はしない。
    /// `normalized` は改行正規化済みであること。
    fn replace_range_inner(&mut self, start: Pos, end: Pos, normalized: &str) -> Pos {
        let total_lines = self.line_count();
        // 対象行範囲の置換後テキスト（前後の行の残りを含む）を組み立てる。
        // 長大行でも再確保コピーを繰り返さないよう、必要な容量を先に確保する。
        let prefix_len = byte_index(self.rope.line(start.line), start.col);
        let suffix_start = byte_index(self.rope.line(end.line), end.col);
        let suffix_len = self.rope.line(end.line).len() - suffix_start;
        let mut segment = String::with_capacity(prefix_len + normalized.len() + suffix_len + 1);
        {
            let line = self.rope.line(start.line);
            segment.push_str(&line[..prefix_len]);
        }
        segment.push_str(normalized);
        {
            let line = self.rope.line(end.line);
            segment.push_str(&line[suffix_start..]);
        }
        if end.line + 1 < total_lines {
            segment.push('\n');
        }
        self.rope
            .replace_line_range(start.line, end.line, segment, total_lines);
        self.version = self.version.wrapping_add(1);
        self.maybe_rebuild();
        insertion_end(start, normalized)
    }

    fn maybe_rebuild(&mut self) {
        if self.defer_rebuild {
            return;
        }
        let summary = self.rope.summary();
        if summary.chunks > REBUILD_CHUNK_LIMIT
            && summary.bytes / summary.chunks.max(1) < REBUILD_AVG_BYTES
        {
            let text = self.text();
            self.rope = Rope::from_owned(text);
        }
    }

    /// 選択があればそれを削除し、なければカーソル直前の 1 文字（行頭なら改行）を削除する。
    pub fn backspace(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            self.replace_range(start, end, "", true);
            return;
        }
        if self.cursor == Pos::ZERO {
            return;
        }
        let target = if self.cursor.col > 0 {
            Pos::new(self.cursor.line, self.cursor.col - 1)
        } else {
            let prev = self.cursor.line - 1;
            Pos::new(prev, self.line_char_len(prev))
        };
        self.replace_range(target, self.cursor, "", true);
    }

    /// 選択があればそれを削除し、なければカーソル直後の 1 文字（行末なら改行）を削除する。
    pub fn delete_forward(&mut self) {
        if let Some((start, end)) = self.selection_range() {
            self.replace_range(start, end, "", true);
            return;
        }
        if self.cursor == self.end_pos() {
            return;
        }
        let target = if self.cursor.col < self.line_char_len(self.cursor.line) {
            Pos::new(self.cursor.line, self.cursor.col + 1)
        } else {
            Pos::new(self.cursor.line + 1, 0)
        };
        self.replace_range(self.cursor, target, "", true);
    }

    /// 左へ 1 文字（行頭では前行末へ）。`extend` でなければ選択は左端へ畳まれる。
    pub fn move_left(&mut self, extend: bool) {
        if !extend && let Some((start, _)) = self.selection_range() {
            self.cursor = start;
            self.anchor = None;
            self.goal_col = None;
            return;
        }
        let target = if self.cursor.col > 0 {
            Pos::new(self.cursor.line, self.cursor.col - 1)
        } else if self.cursor.line > 0 {
            let prev = self.cursor.line - 1;
            Pos::new(prev, self.line_char_len(prev))
        } else {
            self.cursor
        };
        self.move_cursor_to(target, extend);
    }

    /// 右へ 1 文字（行末では次行頭へ）。`extend` でなければ選択は右端へ畳まれる。
    pub fn move_right(&mut self, extend: bool) {
        if !extend && let Some((_, end)) = self.selection_range() {
            self.cursor = end;
            self.anchor = None;
            self.goal_col = None;
            return;
        }
        let target = if self.cursor.col < self.line_char_len(self.cursor.line) {
            Pos::new(self.cursor.line, self.cursor.col + 1)
        } else if self.cursor.line + 1 < self.line_count() {
            Pos::new(self.cursor.line + 1, 0)
        } else {
            self.cursor
        };
        self.move_cursor_to(target, extend);
    }

    /// 上の行へ。列は維持され、短い行では行末にクランプされる
    /// （さらに移動すれば元の列に戻る）。先頭行では行頭へ。
    pub fn move_up(&mut self, extend: bool) {
        self.move_vertical(extend, -1);
    }

    /// 下の行へ。列の扱いは `move_up` と同じ。最終行では行末へ。
    pub fn move_down(&mut self, extend: bool) {
        self.move_vertical(extend, 1);
    }

    fn move_vertical(&mut self, extend: bool, delta: isize) {
        let goal = self.goal_col.unwrap_or(self.cursor.col);
        let target_line = self.cursor.line as isize + delta;
        let target = if target_line < 0 {
            Pos::new(0, 0)
        } else if target_line as usize >= self.line_count() {
            self.end_pos()
        } else {
            let line = target_line as usize;
            Pos::new(line, goal.min(self.line_char_len(line)))
        };
        self.move_cursor_to(target, extend);
        // move_cursor_to が消した目標列を復元する（先頭/末尾へ飛んだ場合も保持）。
        self.goal_col = Some(goal);
    }

    pub fn move_home(&mut self, extend: bool) {
        self.move_cursor_to(Pos::new(self.cursor.line, 0), extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        let line = self.cursor.line;
        self.move_cursor_to(Pos::new(line, self.line_char_len(line)), extend);
    }

    /// `delta_lines` 行だけ上下へ（正で下、負で上）。列は維持される。
    pub fn move_page(&mut self, extend: bool, delta_lines: isize) {
        let goal = self.goal_col.unwrap_or(self.cursor.col);
        let target_line = (self.cursor.line as isize + delta_lines)
            .clamp(0, self.line_count() as isize - 1) as usize;
        let target = Pos::new(target_line, goal.min(self.line_char_len(target_line)));
        self.move_cursor_to(target, extend);
        self.goal_col = Some(goal);
    }

    fn move_cursor_to(&mut self, target: Pos, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = self.clamp_pos(target);
        self.goal_col = None;
    }

    pub fn undo(&mut self) -> bool {
        let Some(record) = self.undo_stack.pop() else {
            return false;
        };
        let min_line = record
            .edits
            .first()
            .map(|edit| self.rope.byte_to_pos(edit.start_after).line)
            .unwrap_or(0);
        let lines_before = self.line_count();
        self.apply_record(&record, true);
        self.cursor = self.clamp_pos(record.cursor_before);
        self.anchor = record.anchor_before.map(|pos| self.clamp_pos(pos));
        self.goal_col = None;
        push_capped(&mut self.redo_stack, record);
        self.note_edit(
            min_line,
            usize::MAX,
            self.line_count() as isize - lines_before as isize,
        );
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(record) = self.redo_stack.pop() else {
            return false;
        };
        let min_line = record
            .edits
            .first()
            .map(|edit| self.rope.byte_to_pos(edit.start_before).line)
            .unwrap_or(0);
        let lines_before = self.line_count();
        self.apply_record(&record, false);
        self.cursor = self.clamp_pos(record.cursor_after);
        self.anchor = record.anchor_after.map(|pos| self.clamp_pos(pos));
        self.goal_col = None;
        push_capped(&mut self.undo_stack, record);
        self.note_edit(
            min_line,
            usize::MAX,
            self.line_count() as isize - lines_before as isize,
        );
        true
    }

    /// レコードを適用する（`inverse` なら Undo 方向）。
    /// 編集は文書の後ろから適用するので位置はずれない。
    fn apply_record(&mut self, record: &EditRecord, inverse: bool) {
        let version = self.version;
        if record.edits.len() > 64 {
            // 編集が多い場合（replace_all の Undo / Redo 等）は
            // 1 回の走査で組み立て直す。編集ごとに置換すると
            // 長大行で二乗になるため。
            let edits: Vec<(usize, usize, &str)> = record
                .edits
                .iter()
                .map(|edit| {
                    if inverse {
                        (edit.start_after, edit.inserted.len(), &*edit.deleted)
                    } else {
                        (edit.start_before, edit.deleted.len(), &*edit.inserted)
                    }
                })
                .collect();
            let sorted = edits
                .windows(2)
                .all(|pair| pair[0].0 + pair[0].1 <= pair[1].0);
            if sorted {
                self.splice_edits(&edits);
                self.version = version.wrapping_add(1);
                return;
            }
        }
        self.defer_rebuild = true;
        for edit in record.edits.iter().rev() {
            let (offset, remove_len, text) = if inverse {
                (edit.start_after, edit.inserted.len(), &edit.deleted)
            } else {
                (edit.start_before, edit.deleted.len(), &edit.inserted)
            };
            let start = self.rope.byte_to_pos(offset);
            let end = self.rope.byte_to_pos(offset + remove_len);
            self.replace_range_inner(start, end, text);
        }
        self.defer_rebuild = false;
        self.version = version.wrapping_add(1);
        self.maybe_rebuild();
    }

    /// 文書順に並んだ重ならない編集 `(開始バイト, 削除長, 挿入テキスト)` を
    /// 1 回の走査で適用して rope を組み立て直す。版番号は呼び出し側で進める。
    fn splice_edits(&mut self, edits: &[(usize, usize, &str)]) {
        let output_len = edits.iter().fold(self.byte_count(), |total, edit| {
            total.saturating_sub(edit.1).saturating_add(edit.2.len())
        });
        let mut new_text = String::with_capacity(output_len);
        let mut cursor_byte = 0usize;
        let mut edit_index = 0usize;
        self.rope.scan_chunks(&mut |chunk, _, base_byte| {
            let chunk_end = base_byte + chunk.text.len();
            let mut pos = cursor_byte.max(base_byte);
            while edit_index < edits.len() {
                let (start, remove_len, insert) = edits[edit_index];
                if start >= chunk_end {
                    break;
                }
                if start > pos {
                    new_text.push_str(&chunk.text[pos - base_byte..start - base_byte]);
                }
                new_text.push_str(insert);
                pos = start + remove_len;
                edit_index += 1;
                if pos >= chunk_end {
                    break;
                }
            }
            if pos < chunk_end {
                new_text.push_str(&chunk.text[pos - base_byte..]);
            }
            cursor_byte = pos.max(chunk_end);
            true
        });
        // 文書末尾への挿入など、チャンク走査で届かなかった編集。
        while edit_index < edits.len() {
            new_text.push_str(edits[edit_index].2);
            edit_index += 1;
        }
        self.rope = Rope::from_owned(new_text);
    }

    /// `from` 以降で最初に一致する範囲を返す。末尾までなければ先頭へ回り込む。
    /// クエリは単一行のみ（空、または改行を含む場合は `None`）。
    /// 一致範囲は `(開始, 終了)` で、終了は一致文字列の直後。
    pub fn find_next(&self, query: &str, case_sensitive: bool, from: Pos) -> Option<(Pos, Pos)> {
        let from = self.clamp_pos(from);
        // from より前のチャンクは走査しない（繰り返し検索で毎回先頭から
        // 全一致を数え直さないため）。回り込みが必要な場合だけ先頭から探す。
        let from_byte = self.rope.pos_to_byte(from);
        let mut found = None;
        self.scan_matches_from(query, case_sensitive, from_byte, &mut |start, end, _, _| {
            if start >= from {
                found = Some((start, end));
                return false; // 見つけたら走査を止める
            }
            true
        });
        if found.is_some() {
            return found;
        }
        let mut first = None;
        self.scan_matches(query, case_sensitive, &mut |start, end, _, _| {
            first = Some((start, end));
            false
        });
        first
    }

    /// `from` より前で最後に一致する範囲を返す。先頭までなければ末尾へ回り込む。
    /// クエリの制約は `find_next` と同じ。
    pub fn find_prev(&self, query: &str, case_sensitive: bool, from: Pos) -> Option<(Pos, Pos)> {
        let from = self.clamp_pos(from);
        let mut last_before = None;
        let mut last = None;
        self.scan_matches(query, case_sensitive, &mut |start, end, _, _| {
            if start < from {
                last_before = Some((start, end));
            } else if last_before.is_some() {
                // from 以降は回り込み用にしか要らない。前方に一致が
                // あるならここで打ち切る。
                return false;
            }
            last = Some((start, end));
            true
        });
        last_before.or(last)
    }

    /// 全ての一致（重ならないもの）を文書順にコールバックへ渡す。
    /// 引数は（開始, 終了, 開始バイトオフセット, 一致テキスト）。
    /// コールバックが `false` を返したら走査を止める。
    fn scan_matches(
        &self,
        query: &str,
        case_sensitive: bool,
        callback: &mut dyn FnMut(Pos, Pos, usize, &str) -> bool,
    ) {
        self.scan_matches_from(query, case_sensitive, 0, callback);
    }

    /// `skip_before_byte` より前で終わるチャンクを飛ばして走査する。
    /// 一致は単一行内なので、チャンク境界（行境界）を跨ぐ一致はない。
    fn scan_matches_from(
        &self,
        query: &str,
        case_sensitive: bool,
        skip_before_byte: usize,
        callback: &mut dyn FnMut(Pos, Pos, usize, &str) -> bool,
    ) {
        if query.is_empty() || query.contains(['\n', '\r']) {
            return;
        }
        let query_chars: Vec<char> = query.chars().collect();
        if case_sensitive {
            // クエリに改行がないので一致がチャンクを跨ぐことはない。
            // チャンク単位の文字列検索（memchr 系）で高速に探す。
            // 行・列は前回位置から進めて追跡する（一致ごとに先頭から
            // 数え直すと長大行で二乗になるため）。
            self.rope.scan_chunks(&mut |chunk, base_line, base_byte| {
                if base_byte + chunk.text.len() <= skip_before_byte {
                    return true;
                }
                let text = &chunk.text;
                let mut search_from = 0usize;
                let mut scanned = 0usize;
                let mut line = base_line;
                let mut col = 0usize;
                while let Some(found) = text[search_from..].find(query) {
                    let byte = search_from + found;
                    for ch in text[scanned..byte].chars() {
                        if ch == '\n' {
                            line += 1;
                            col = 0;
                        } else {
                            col += 1;
                        }
                    }
                    let start = Pos::new(line, col);
                    let end = Pos::new(line, col + query_chars.len());
                    if !callback(
                        start,
                        end,
                        base_byte + byte,
                        &text[byte..byte + query.len()],
                    ) {
                        return false;
                    }
                    // 一致分も走査済みとして列を進める（クエリに改行はない）。
                    col += query_chars.len();
                    scanned = byte + query.len();
                    search_from = scanned;
                }
                true
            });
        } else {
            // 大文字小文字を区別しない場合は KMP 法で線形に照合する。
            // 等価判定は「小文字化した列が等しい」ことであり同値関係に
            // なるので、KMP の失敗関数がそのまま使える。
            let query_len = query_chars.len();
            let mut failure = vec![0usize; query_len];
            let mut matched = 0usize;
            for i in 1..query_len {
                while matched > 0 && !chars_equal(query_chars[i], query_chars[matched], false) {
                    matched = failure[matched - 1];
                }
                if chars_equal(query_chars[i], query_chars[matched], false) {
                    matched += 1;
                }
                failure[i] = matched;
            }
            let mut keep_going = true;
            self.rope.scan_chunks(&mut |chunk, base_line, base_byte| {
                if !keep_going {
                    return false;
                }
                if base_byte + chunk.text.len() <= skip_before_byte {
                    return true;
                }
                let text = &chunk.text;
                let mut line = base_line;
                let mut line_start = 0usize;
                loop {
                    let line_end = match text[line_start..].find('\n') {
                        Some(pos) => line_start + pos,
                        None => text.len(),
                    };
                    let line_text = &text[line_start..line_end];
                    // 一致開始位置のバイト位置を引くための直近位置の輪。
                    let mut recent: VecDeque<(usize, usize)> = VecDeque::with_capacity(query_len);
                    let mut state = 0usize;
                    for (col, (byte_in_line, ch)) in line_text.char_indices().enumerate() {
                        recent.push_back((col, byte_in_line));
                        if recent.len() > query_len {
                            recent.pop_front();
                        }
                        while state > 0 && !chars_equal(ch, query_chars[state], false) {
                            state = failure[state - 1];
                        }
                        if chars_equal(ch, query_chars[state], false) {
                            state += 1;
                        }
                        if state == query_len {
                            let start_col = col + 1 - query_len;
                            let start_byte = recent
                                .front()
                                .map(|&(_, byte)| byte)
                                .unwrap_or(byte_in_line);
                            let matched_text = &line_text[start_byte..byte_in_line + ch.len_utf8()];
                            let start = Pos::new(line, start_col);
                            let end = Pos::new(line, col + 1);
                            if !callback(
                                start,
                                end,
                                base_byte + line_start + start_byte,
                                matched_text,
                            ) {
                                keep_going = false;
                                return false;
                            }
                            // 重ならない一致だけを数える。
                            state = 0;
                            recent.clear();
                        }
                    }
                    if line_end >= text.len() {
                        break;
                    }
                    line += 1;
                    line_start = line_end + 1;
                    if line_start >= text.len() {
                        break;
                    }
                }
                true
            });
        }
    }

    /// オプション付きで一致を収集する。`replacement` が Some のときは
    /// 各一致の展開済み置換文字列（正規表現の `$1` 等）も作る。
    /// 戻り値は (一致一覧, 上限で打ち切ったか)。
    /// 正規表現が不正な場合はエラーメッセージを返す。
    /// 空クエリ・改行入りリテラル・ゼロ幅一致は一致なしとして扱う。
    fn collect_matches(
        &self,
        query: &str,
        options: SearchOptions,
        replacement: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<CollectedMatch>, bool), String> {
        if query.is_empty() || limit == 0 {
            return Ok((Vec::new(), false));
        }
        let mut matches: Vec<CollectedMatch> = Vec::new();
        let mut truncated = false;
        if options.regex {
            let regex = compile_search_regex(query, options)?;
            // チャンク（行境界で区切られる）を行ごとに走査する。
            // 一致は単一行内のみ（改行を跨ぐパターンは対象外）。
            self.rope.scan_chunks(&mut |chunk, base_line, base_byte| {
                let text = &chunk.text;
                let mut line = base_line;
                let mut line_start = 0usize;
                loop {
                    let line_end = match text[line_start..].find('\n') {
                        Some(pos) => line_start + pos,
                        None => text.len(),
                    };
                    let line_text = &text[line_start..line_end];
                    // 列（文字数）は一致ごとに先頭から数え直さず進める
                    let mut counted_byte = 0usize;
                    let mut counted_col = 0usize;
                    for captures in regex.captures_iter(line_text) {
                        let Some(whole) = captures.get(0) else {
                            continue;
                        };
                        if whole.start() == whole.end() {
                            // ゼロ幅一致（`a*` 等）は選択・ハイライトできないので除く
                            continue;
                        }
                        if matches.len() >= limit {
                            truncated = true;
                            return false;
                        }
                        counted_col += line_text[counted_byte..whole.start()].chars().count();
                        let start_col = counted_col;
                        counted_col += whole.as_str().chars().count();
                        counted_byte = whole.end();
                        let inserted = replacement.map(|replacement| {
                            let mut expanded = String::new();
                            captures.expand(replacement, &mut expanded);
                            Arc::from(normalize_newlines_cow(&expanded).as_ref())
                        });
                        matches.push(CollectedMatch {
                            start: Pos::new(line, start_col),
                            end: Pos::new(line, counted_col),
                            byte: base_byte + line_start + whole.start(),
                            deleted: Arc::from(whole.as_str()),
                            inserted,
                        });
                    }
                    if line_end >= text.len() {
                        break;
                    }
                    line += 1;
                    line_start = line_end + 1;
                    if line_start >= text.len() {
                        break;
                    }
                }
                true
            });
            return Ok((matches, truncated));
        }
        if query.contains(['\n', '\r']) {
            return Ok((Vec::new(), false));
        }
        let inserted: Option<Arc<str>> =
            replacement.map(|replacement| Arc::from(normalize_newlines_cow(replacement).as_ref()));
        let shared_deleted: Option<Arc<str>> = options.case_sensitive.then(|| Arc::from(query));
        self.scan_matches(
            query,
            options.case_sensitive,
            &mut |start, end, byte, matched| {
                if options.whole_word {
                    let line_text = self.line(start.line);
                    let before = line_text.chars().take(start.col).last();
                    let after = line_text.chars().nth(end.col);
                    if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
                        return true;
                    }
                }
                if matches.len() >= limit {
                    truncated = true;
                    return false;
                }
                matches.push(CollectedMatch {
                    start,
                    end,
                    byte,
                    deleted: match &shared_deleted {
                        Some(shared) => Arc::clone(shared),
                        None => Arc::from(matched),
                    },
                    inserted: inserted.clone(),
                });
                true
            },
        );
        Ok((matches, truncated))
    }

    /// オプション付きで全一致の範囲を文書順に返す（最大 `limit` 件）。
    /// 戻り値は (一致一覧, 上限で打ち切ったか)。
    pub fn find_all(
        &self,
        query: &str,
        options: SearchOptions,
        limit: usize,
    ) -> Result<(Vec<(Pos, Pos)>, bool), String> {
        let (matches, truncated) = self.collect_matches(query, options, None, limit)?;
        Ok((
            matches.into_iter().map(|m| (m.start, m.end)).collect(),
            truncated,
        ))
    }

    /// 指定範囲が現在の検索条件の一致なら、置換文字列を展開して返す
    /// （正規表現の `$1` 等を含む）。一致でなければ None。
    pub fn replacement_for_match(
        &self,
        start: Pos,
        end: Pos,
        query: &str,
        options: SearchOptions,
        replacement: &str,
    ) -> Option<String> {
        if start.line != end.line || query.is_empty() {
            return None;
        }
        if !options.regex {
            let selected = self.range_text(start, end);
            let matches = if options.case_sensitive {
                selected == query
            } else {
                selected.to_lowercase() == query.to_lowercase()
            };
            if !matches {
                return None;
            }
            if options.whole_word {
                let line_text = self.line(start.line);
                let before = line_text.chars().take(start.col).last();
                let after = line_text.chars().nth(end.col);
                if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
                    return None;
                }
            }
            return Some(normalize_newlines_cow(replacement).into_owned());
        }
        let regex = compile_search_regex(query, options).ok()?;
        let line_text = self.line(start.line);
        for captures in regex.captures_iter(line_text) {
            let whole = captures.get(0)?;
            if whole.start() == whole.end() {
                continue;
            }
            let start_col = line_text[..whole.start()].chars().count();
            let end_col = start_col + whole.as_str().chars().count();
            if start_col == start.col && end_col == end.col {
                let mut expanded = String::new();
                captures.expand(replacement, &mut expanded);
                return Some(normalize_newlines_cow(&expanded).into_owned());
            }
            if start_col > start.col {
                break;
            }
        }
        None
    }

    /// 全ての一致を置換し、置換件数を返す。1 回の Undo でまとめて戻せる。
    /// クエリは単一行のみ（空、または改行を含む場合は 0 件で何もしない）。
    /// 置換文字列の改行は正規化され、複数行への置換も可能。
    /// カーソルは元の行・列のまま新しい本文にクランプされ、選択は解除される。
    pub fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) -> usize {
        self.replace_all_with_options(query, replacement, SearchOptions::literal(case_sensitive))
            .unwrap_or(0)
    }

    /// オプション付きの全置換。正規表現では置換文字列の `$1` 等を展開する。
    /// 正規表現が不正な場合はエラーメッセージを返し、何も置換しない。
    pub fn replace_all_with_options(
        &mut self,
        query: &str,
        replacement: &str,
        options: SearchOptions,
    ) -> Result<usize, String> {
        let (matches, _) = self.collect_matches(query, options, Some(replacement), usize::MAX)?;
        if matches.is_empty() {
            return Ok(0);
        }
        let total = matches.len();
        let first_line = matches[0].start.line;
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;

        let mut edits = Vec::with_capacity(total);
        let mut delta: isize = 0;
        for matched in &matches {
            let inserted = matched.inserted.clone().unwrap_or_else(|| Arc::from(""));
            edits.push(Edit {
                start_before: matched.byte,
                start_after: (matched.byte as isize + delta) as usize,
                deleted: Arc::clone(&matched.deleted),
                inserted: Arc::clone(&inserted),
            });
            delta += inserted.len() as isize - matched.deleted.len() as isize;
        }

        let version = self.version;
        let lines_before = self.line_count();
        if matches.len() > 64 {
            // 一致が多い場合は 1 回の走査で全文を組み立て直す。
            // 一致ごとに置換すると、長大行では行全体のコピーが
            // 一致数回繰り返されて二乗になるため。
            let edits: Vec<(usize, usize, &str)> = matches
                .iter()
                .map(|matched| {
                    (
                        matched.byte,
                        matched.deleted.len(),
                        matched.inserted.as_deref().unwrap_or(""),
                    )
                })
                .collect();
            self.splice_edits(&edits);
            self.version = version.wrapping_add(1);
        } else {
            // 後ろから適用すれば前の一致位置はずれない。
            self.defer_rebuild = true;
            for matched in matches.iter().rev() {
                let inserted = matched.inserted.as_deref().unwrap_or("");
                self.replace_range_inner(matched.start, matched.end, inserted);
            }
            self.defer_rebuild = false;
            self.version = version.wrapping_add(1);
            self.maybe_rebuild();
        }

        self.cursor = self.clamp_pos(cursor_before);
        self.anchor = None;
        self.goal_col = None;
        push_capped(
            &mut self.undo_stack,
            Arc::new(EditRecord::new(
                edits,
                cursor_before,
                anchor_before,
                self.cursor,
                None,
            )),
        );
        self.redo_stack.clear();
        self.note_edit(
            first_line,
            usize::MAX,
            self.line_count() as isize - lines_before as isize,
        );
        Ok(total)
    }

    /// 行操作の対象になる行範囲 `(先頭行, 最終行)`（両端含む）。
    /// 選択がなければカーソル行のみ。選択終端が行頭（`col == 0`）のときは
    /// その行を含めない（VSCode 式）。
    pub fn selected_line_range(&self) -> (usize, usize) {
        match self.selection_range() {
            None => (self.cursor.line, self.cursor.line),
            Some((start, end)) => {
                let last = if end.col == 0 && end.line > start.line {
                    end.line - 1
                } else {
                    end.line
                };
                (start.line, last)
            }
        }
    }

    /// 行操作共通の適用: 1 回の Undo で戻せるように記録し、
    /// `replace_range_inner` 経由で版番号を更新したうえで
    /// カーソル・選択を操作後の位置へ置く。
    fn apply_line_edit(
        &mut self,
        start: Pos,
        end: Pos,
        text: &str,
        cursor: Pos,
        anchor: Option<Pos>,
    ) {
        let start_byte = self.rope.pos_to_byte(start);
        let deleted = self.range_text(start, end);
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;
        let insert_end = insertion_end(start, text);
        self.replace_range_inner(start, end, text);
        self.cursor = self.clamp_pos(cursor);
        self.anchor = anchor.map(|pos| self.clamp_pos(pos));
        self.goal_col = None;
        push_capped(
            &mut self.undo_stack,
            Arc::new(EditRecord::new(
                vec![Edit {
                    start_before: start_byte,
                    start_after: start_byte,
                    deleted: Arc::from(deleted),
                    inserted: Arc::from(text),
                }],
                cursor_before,
                anchor_before,
                self.cursor,
                self.anchor,
            )),
        );
        self.redo_stack.clear();
        self.note_edit(
            start.line,
            insert_end.line,
            insert_end.line as isize - end.line as isize,
        );
    }

    /// 現在行、または選択範囲に含まれる行全体を下に複製する。
    /// 複製後、カーソル・選択は複製側（下の行）へ移る（VSCode 式）。
    pub fn duplicate_lines(&mut self) {
        let (first, last) = self.selected_line_range();
        let count = last - first + 1;
        let block = self.range_text(Pos::new(first, 0), Pos::new(last, self.line_char_len(last)));
        let insert_at = Pos::new(last, self.line_char_len(last));
        let shift = |pos: Pos| Pos::new(pos.line + count, pos.col);
        let cursor = shift(self.cursor);
        let anchor = self.anchor.map(shift);
        self.apply_line_edit(insert_at, insert_at, &format!("\n{block}"), cursor, anchor);
    }

    /// 選択行全体を `delta` 行だけ上下へ移動する（正で下、負で上）。
    /// 端に当たって動けない場合は何もしない（Undo にも積まない）。
    /// `delta` の絶対値が大きい場合は動ける範囲までで止まる。
    /// カーソル・選択は移動した行に追従する。
    pub fn move_lines(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        let (first, last) = self.selected_line_range();
        let max_down = (self.line_count() - 1 - last) as isize;
        let actual = delta.clamp(-(first as isize), max_down);
        if actual == 0 {
            return;
        }
        let (range_first, range_last, new_text) = if actual < 0 {
            let top = (first as isize + actual) as usize;
            let mut rows: Vec<&str> = (first..=last).map(|i| self.rope.line(i)).collect();
            rows.extend((top..first).map(|i| self.rope.line(i)));
            (top, last, rows.join("\n"))
        } else {
            let bottom = (last as isize + actual) as usize;
            let mut rows: Vec<&str> = (last + 1..=bottom).map(|i| self.rope.line(i)).collect();
            rows.extend((first..=last).map(|i| self.rope.line(i)));
            (first, bottom, rows.join("\n"))
        };
        let shift = |pos: Pos| Pos::new((pos.line as isize + actual) as usize, pos.col);
        let cursor = shift(self.cursor);
        let anchor = self.anchor.map(shift);
        let end = Pos::new(range_last, self.line_char_len(range_last));
        self.apply_line_edit(Pos::new(range_first, 0), end, &new_text, cursor, anchor);
    }

    /// 選択行全体のコメントを切り替える。
    /// 対象の空でない行がすべてコメント済みなら解除し、そうでなければ
    /// 最小インデント位置に記号とスペースを挿入する（空行はスキップ）。
    /// `Block` は各行を記号で囲む／外す。インデントは保持される。
    /// 対象が空行だけのときは何もしない（Undo にも積まない）。
    pub fn toggle_comment(&mut self, style: CommentStyle) {
        /// 行ごとの列のずれ（カーソル・選択の追従用）。
        #[derive(Clone, Copy)]
        enum Shift {
            /// `col` 位置に `len` 文字挿入された。
            Insert { col: usize, len: usize },
            /// インデント `indent` の直後から `len` 文字削除された。
            Remove { indent: usize, len: usize },
        }

        let (first, last) = self.selected_line_range();
        let lines: Vec<String> = (first..=last)
            .map(|i| self.rope.line(i).to_owned())
            .collect();
        let is_blank = |line: &str| line.trim().is_empty();
        if lines.iter().all(|l| is_blank(l)) {
            return;
        }

        // 記号の前後の空白は正規化する（挿入時にスペースを 1 つ足すため）。
        let (line_marker, block): (Option<&str>, Option<(&str, &str)>) = match style {
            CommentStyle::Line(marker) => {
                let marker = marker.trim_end();
                if marker.is_empty() {
                    return;
                }
                (Some(marker), None)
            }
            CommentStyle::Block(open, close) => {
                let (open, close) = (open.trim_end(), close.trim_start());
                if open.is_empty() || close.is_empty() {
                    return;
                }
                (None, Some((open, close)))
            }
        };

        let is_commented = |line: &str| -> bool {
            let trimmed = line.trim();
            match (line_marker, block) {
                (Some(marker), _) => trimmed.starts_with(marker),
                (_, Some((open, close))) => {
                    trimmed.len() >= open.len() + close.len()
                        && trimmed.starts_with(open)
                        && trimmed.ends_with(close)
                }
                _ => unreachable!(),
            }
        };
        let all_commented = lines
            .iter()
            .filter(|l| !is_blank(l))
            .all(|l| is_commented(l));
        let min_indent = lines
            .iter()
            .filter(|l| !is_blank(l))
            .map(|l| indent_char_len(l))
            .min()
            .unwrap_or(0);

        let mut new_lines: Vec<String> = Vec::with_capacity(lines.len());
        let mut shifts: Vec<Option<Shift>> = Vec::with_capacity(lines.len());
        for line in &lines {
            if is_blank(line) {
                new_lines.push(line.clone());
                shifts.push(None);
                continue;
            }
            let indent = indent_char_len(line);
            let indent_byte = byte_index(line, indent);
            match (line_marker, block, all_commented) {
                (Some(marker), _, true) => {
                    let rest = &line[indent_byte + marker.len()..];
                    let (rest, space) = match rest.strip_prefix(' ') {
                        Some(stripped) => (stripped, 1),
                        None => (rest, 0),
                    };
                    new_lines.push(format!("{}{rest}", &line[..indent_byte]));
                    shifts.push(Some(Shift::Remove {
                        indent,
                        len: char_len(marker) + space,
                    }));
                }
                (Some(marker), _, false) => {
                    let byte = byte_index(line, min_indent);
                    new_lines.push(format!("{}{marker} {}", &line[..byte], &line[byte..]));
                    shifts.push(Some(Shift::Insert {
                        col: min_indent,
                        len: char_len(marker) + 1,
                    }));
                }
                (_, Some((open, close)), true) => {
                    let trimmed_end = line.trim_end().len();
                    let inner = &line[indent_byte + open.len()..trimmed_end - close.len()];
                    let (inner, space) = match inner.strip_prefix(' ') {
                        Some(stripped) => (stripped, 1),
                        None => (inner, 0),
                    };
                    let inner = inner.strip_suffix(' ').unwrap_or(inner);
                    new_lines.push(format!(
                        "{}{inner}{}",
                        &line[..indent_byte],
                        &line[trimmed_end..]
                    ));
                    shifts.push(Some(Shift::Remove {
                        indent,
                        len: char_len(open) + space,
                    }));
                }
                (_, Some((open, close)), false) => {
                    let byte = byte_index(line, min_indent);
                    let rest = &line[byte..];
                    let core = rest.trim_end();
                    let trailing = &rest[core.len()..];
                    new_lines.push(format!("{}{open} {core} {close}{trailing}", &line[..byte]));
                    shifts.push(Some(Shift::Insert {
                        col: min_indent,
                        len: char_len(open) + 1,
                    }));
                }
                _ => unreachable!(),
            }
        }

        let map_pos = |pos: Pos| -> Pos {
            if pos.line < first || pos.line > last {
                return pos;
            }
            match shifts[pos.line - first] {
                Some(Shift::Insert { col, len }) if pos.col >= col => {
                    Pos::new(pos.line, pos.col + len)
                }
                Some(Shift::Remove { indent, len }) if pos.col > indent => {
                    Pos::new(pos.line, pos.col.saturating_sub(len).max(indent))
                }
                _ => pos,
            }
        };
        let cursor = map_pos(self.cursor);
        let anchor = self.anchor.map(map_pos);
        let end = Pos::new(last, self.line_char_len(last));
        self.apply_line_edit(
            Pos::new(first, 0),
            end,
            &new_lines.join("\n"),
            cursor,
            anchor,
        );
    }

    /// 現在行、または選択行全体を削除する。
    /// カーソルは同じ行位置の次行へ（最終行を消した場合は前行へ）移り、
    /// 列は可能な範囲で維持される。選択は解除される。
    pub fn delete_lines(&mut self) {
        if self.line_count() == 1 && self.rope.line(0).is_empty() {
            return;
        }
        let (first, last) = self.selected_line_range();
        let col = self.cursor.col;
        if first == 0 && last == self.line_count() - 1 {
            let end = self.end_pos();
            self.apply_line_edit(Pos::ZERO, end, "", Pos::ZERO, None);
        } else if last + 1 < self.line_count() {
            // 次行の行頭まで消すことで改行ごと取り除く。
            self.apply_line_edit(
                Pos::new(first, 0),
                Pos::new(last + 1, 0),
                "",
                Pos::new(first, col),
                None,
            );
        } else {
            // 最終行まで消す場合は前行末からの改行ごと取り除く。
            let prev = first - 1;
            let start = Pos::new(prev, self.line_char_len(prev));
            let end = self.end_pos();
            self.apply_line_edit(start, end, "", Pos::new(prev, col), None);
        }
    }

    /// 現在行の下に空行を挿入し、カーソルをそこへ移す。
    /// インデントは現在行に合わせる。選択は解除される。
    pub fn insert_line_below(&mut self) {
        let line = self.cursor.line;
        let indent = leading_indent(self.rope.line(line));
        let at = Pos::new(line, self.line_char_len(line));
        let cursor = Pos::new(line + 1, char_len(&indent));
        self.apply_line_edit(at, at, &format!("\n{indent}"), cursor, None);
    }

    /// 現在行の上に空行を挿入し、カーソルをそこへ移す。
    /// インデントは現在行に合わせる。選択は解除される。
    pub fn insert_line_above(&mut self) {
        let line = self.cursor.line;
        let indent = leading_indent(self.rope.line(line));
        let at = Pos::new(line, 0);
        let cursor = Pos::new(line, char_len(&indent));
        self.apply_line_edit(at, at, &format!("{indent}\n"), cursor, None);
    }

    /// 位置を文字オフセット（文書先頭からの文字数、行間の `\n` を含む）に変換する。
    /// 範囲外の位置はクランプされる。O(log n + チャンク内走査)。
    pub fn pos_to_offset(&self, pos: Pos) -> usize {
        self.rope.pos_to_char_offset(self.clamp_pos(pos))
    }

    /// 文字オフセットを位置に変換する。範囲外は文書末尾にクランプされる。
    /// 改行文字自体のオフセットはその行の行末を指す。
    pub fn offset_to_pos(&self, offset: usize) -> Pos {
        self.rope.char_offset_to_pos(offset)
    }

    /// 位置を UTF-16 オフセット（IME 用）に変換する。全文コピーはしない。
    pub fn pos_to_utf16_offset(&self, pos: Pos) -> usize {
        self.rope.pos_to_utf16_offset(self.clamp_pos(pos))
    }

    /// UTF-16 オフセットを位置に変換する。サロゲートペアの途中は
    /// その文字の直後に丸める。全文コピーはしない。
    pub fn utf16_offset_to_pos(&self, index: usize) -> Pos {
        self.rope.utf16_offset_to_pos(index)
    }

    /// UTF-16 範囲のテキストと、クランプ済みの範囲を返す（IME の
    /// `text_for_range` 用）。範囲外は全文長にクランプされ、
    /// サロゲートペアの途中は文字の直後に丸めて切り取る。
    pub fn utf16_range_text(&self, range: Range<usize>) -> (String, Range<usize>) {
        let len = self.utf16_len();
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        let byte_start = self.rope.utf16_to_byte(start);
        let byte_end = self.rope.utf16_to_byte(end).max(byte_start);
        (self.rope.collect_range(byte_start, byte_end), start..end)
    }

    fn end_pos(&self) -> Pos {
        self.rope.end_pos()
    }

    fn clamp_pos(&self, pos: Pos) -> Pos {
        let line = pos.line.min(self.line_count() - 1);
        Pos::new(line, pos.col.min(self.line_char_len(line)))
    }
}

/// `start` に `text`（正規化済み）を挿入したときの挿入末尾位置。
fn insertion_end(start: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        None => Pos::new(start.line, start.col + char_len(text)),
        Some(last_newline) => Pos::new(
            start.line + text.matches('\n').count(),
            char_len(&text[last_newline + 1..]),
        ),
    }
}

fn normalize_newlines_cow(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// 行頭の空白の文字数。全角スペース等の Unicode 空白も含める。
/// `trim` 系の判定（コメント済み判定など）と揃えないと、
/// 全角スペース字下げの行でコメント解除時に文字境界を割って
/// パニックするため、判定基準を統一する。
fn indent_char_len(s: &str) -> usize {
    s.chars().take_while(|c| c.is_whitespace()).count()
}

/// 行頭の空白文字列（インデントそのもの）。
fn leading_indent(s: &str) -> String {
    s.chars().take_while(|c| c.is_whitespace()).collect()
}

/// 文字インデックス `col` に対応するバイト位置。範囲外は末尾。
fn byte_index(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(byte, _)| byte)
}

fn chars_equal(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        // 小文字化して比較する（日本語などケースのない文字はそのまま一致）。
        a.to_lowercase().eq(b.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_buffer_is_one_empty_line() {
        let buf = Buffer::new();
        assert_eq!(buf.line_count(), 1);
        assert_eq!(buf.line(0), "");
        assert_eq!(buf.text(), "");
        assert_eq!(buf.cursor(), Pos::ZERO);
        assert_eq!(buf.selection_range(), None);
        assert_eq!(buf.char_count(), 0);
    }

    #[test]
    fn from_text_normalizes_newlines() {
        let buf = Buffer::from_text("a\r\nb\rc\n");
        assert_eq!(buf.line_count(), 4);
        assert_eq!(buf.line(0), "a");
        assert_eq!(buf.line(1), "b");
        assert_eq!(buf.line(2), "c");
        assert_eq!(buf.line(3), "");
        assert_eq!(buf.text(), "a\nb\nc\n");
        // 行間の \n を含む
        assert_eq!(buf.char_count(), 6);
    }

    #[test]
    fn insert_and_cursor() {
        let mut buf = Buffer::new();
        buf.insert_text("こんにちは");
        assert_eq!(buf.text(), "こんにちは");
        assert_eq!(buf.cursor(), Pos::new(0, 5));
        buf.insert_text("\r\n世界");
        assert_eq!(buf.text(), "こんにちは\n世界");
        assert_eq!(buf.cursor(), Pos::new(1, 2));
        assert_eq!(buf.line_count(), 2);
    }

    #[test]
    fn insert_replaces_selection() {
        let mut buf = Buffer::from_text("hello world");
        buf.set_cursor(Pos::new(0, 5), false);
        buf.set_cursor(Pos::new(0, 11), true);
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(0, 5), Pos::new(0, 11)))
        );
        assert_eq!(buf.selected_text().as_deref(), Some(" world"));
        buf.insert_text("!");
        assert_eq!(buf.text(), "hello!");
        assert_eq!(buf.cursor(), Pos::new(0, 6));
        assert_eq!(buf.selection_range(), None);
    }

    #[test]
    fn selection_range_is_ordered() {
        let mut buf = Buffer::from_text("abc\ndef");
        buf.set_cursor(Pos::new(1, 2), false);
        buf.set_cursor(Pos::new(0, 1), true);
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(0, 1), Pos::new(1, 2)))
        );
        assert_eq!(buf.selected_text().as_deref(), Some("bc\nde"));
        // アンカーとカーソルが一致したら選択なし
        buf.set_cursor(Pos::new(1, 2), true);
        assert_eq!(buf.selection_range(), None);
        assert_eq!(buf.selected_text(), None);
    }

    #[test]
    fn select_all_and_delete() {
        let mut buf = Buffer::from_text("ab\ncd");
        buf.select_all();
        assert_eq!(buf.selection_range(), Some((Pos::ZERO, Pos::new(1, 2))));
        assert_eq!(buf.selected_text().as_deref(), Some("ab\ncd"));
        buf.backspace();
        assert_eq!(buf.text(), "");
        assert_eq!(buf.line_count(), 1);
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab\ncd");
    }

    #[test]
    fn backspace_and_delete_forward_across_lines() {
        let mut buf = Buffer::from_text("ab\ncd");
        buf.set_cursor(Pos::new(1, 0), false);
        buf.backspace(); // 改行を消して行を結合
        assert_eq!(buf.text(), "abcd");
        assert_eq!(buf.cursor(), Pos::new(0, 2));

        let mut buf = Buffer::from_text("ab\ncd");
        buf.set_cursor(Pos::new(0, 2), false);
        buf.delete_forward();
        assert_eq!(buf.text(), "abcd");
        assert_eq!(buf.cursor(), Pos::new(0, 2));

        // 文書の端では何も起きない
        let mut buf = Buffer::from_text("x");
        buf.set_cursor(Pos::ZERO, false);
        buf.backspace();
        assert_eq!(buf.text(), "x");
        buf.set_cursor(Pos::new(0, 1), false);
        buf.delete_forward();
        assert_eq!(buf.text(), "x");
        // 空操作は Undo に積まれない
        assert!(!buf.undo());
    }

    #[test]
    fn movement_wraps_lines_and_collapses_selection() {
        let mut buf = Buffer::from_text("ab\nc");
        buf.set_cursor(Pos::new(0, 2), false);
        buf.move_right(false);
        assert_eq!(buf.cursor(), Pos::new(1, 0));
        buf.move_left(false);
        assert_eq!(buf.cursor(), Pos::new(0, 2));

        // 選択中の左右移動は選択端へ畳まれる
        buf.set_cursor(Pos::new(0, 0), false);
        buf.set_cursor(Pos::new(0, 2), true);
        buf.move_left(false);
        assert_eq!(buf.cursor(), Pos::new(0, 0));
        assert_eq!(buf.selection_range(), None);
        buf.set_cursor(Pos::new(0, 2), true);
        buf.move_right(false);
        assert_eq!(buf.cursor(), Pos::new(0, 2));

        // extend 付きは選択を伸ばす
        buf.set_cursor(Pos::new(0, 0), false);
        buf.move_right(true);
        buf.move_right(true);
        assert_eq!(buf.selection_range(), Some((Pos::ZERO, Pos::new(0, 2))));
        buf.move_left(true);
        assert_eq!(buf.selection_range(), Some((Pos::ZERO, Pos::new(0, 1))));
    }

    #[test]
    fn vertical_movement_keeps_column() {
        let mut buf = Buffer::from_text("abcdef\nxy\nabcdef");
        buf.set_cursor(Pos::new(0, 5), false);
        buf.move_down(false);
        assert_eq!(buf.cursor(), Pos::new(1, 2)); // 短い行では行末
        buf.move_down(false);
        assert_eq!(buf.cursor(), Pos::new(2, 5)); // 元の列に戻る
        buf.move_up(false);
        buf.move_up(false);
        assert_eq!(buf.cursor(), Pos::new(0, 5));
        // 先頭行で上は行頭、最終行で下は行末
        buf.move_up(false);
        assert_eq!(buf.cursor(), Pos::new(0, 0));
        buf.set_cursor(Pos::new(2, 1), false);
        buf.move_down(false);
        assert_eq!(buf.cursor(), Pos::new(2, 6));
    }

    #[test]
    fn home_end_and_page() {
        let mut buf = Buffer::from_text("abc\nde\nfghi\nj");
        buf.set_cursor(Pos::new(2, 2), false);
        buf.move_home(false);
        assert_eq!(buf.cursor(), Pos::new(2, 0));
        buf.move_end(true);
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(2, 0), Pos::new(2, 4)))
        );

        buf.set_cursor(Pos::new(0, 3), false);
        buf.move_page(false, 2);
        assert_eq!(buf.cursor(), Pos::new(2, 3));
        buf.move_page(false, 100); // 末尾でクランプ、列は維持を試みる
        assert_eq!(buf.cursor(), Pos::new(3, 1));
        buf.move_page(true, -100);
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(0, 3), Pos::new(3, 1)))
        );
    }

    #[test]
    fn set_cursor_clamps() {
        let mut buf = Buffer::from_text("ab\nc");
        buf.set_cursor(Pos::new(99, 99), false);
        assert_eq!(buf.cursor(), Pos::new(1, 1));
        buf.set_cursor(Pos::new(0, 99), false);
        assert_eq!(buf.cursor(), Pos::new(0, 2));
        assert_eq!(buf.line(99), "");
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut buf = Buffer::new();
        assert!(!buf.undo());
        assert!(!buf.redo());
        buf.insert_text("a");
        buf.insert_text("b");
        assert_eq!(buf.text(), "ab");
        assert!(buf.undo());
        assert_eq!(buf.text(), "a");
        assert_eq!(buf.cursor(), Pos::new(0, 1));
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(!buf.undo());
        assert!(buf.redo());
        assert_eq!(buf.text(), "a");
        assert!(buf.redo());
        assert_eq!(buf.text(), "ab");
        assert!(!buf.redo());
        // 新しい編集で redo は消える
        assert!(buf.undo());
        buf.insert_text("z");
        assert_eq!(buf.text(), "az");
        assert!(!buf.redo());
    }

    #[test]
    fn undo_restores_selection() {
        let mut buf = Buffer::from_text("hello");
        buf.select_all();
        buf.insert_text("bye");
        assert!(buf.undo());
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.selection_range(), Some((Pos::ZERO, Pos::new(0, 5))));
    }

    #[test]
    fn insert_no_undo_without_prior_record_is_undoable() {
        // 直前レコードに吸収できない編集は、記録なしで残して Undo で
        // 文書を壊さないよう、通常の Undo レコードとして記録される。
        let mut buf = Buffer::new();
        buf.insert_text_no_undo("変換中");
        assert_eq!(buf.text(), "変換中");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(buf.redo());
        assert_eq!(buf.text(), "変換中");
        // 直前挿入範囲ちょうどの置換は IME 差し替えとして吸収され、
        // 1 回の Undo で変換開始前に戻る
        buf.select_all();
        buf.insert_text_no_undo("確定");
        assert_eq!(buf.text(), "確定");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
    }

    #[test]
    fn ime_unabsorbed_edit_does_not_corrupt_undo() {
        // 変換開始を記録したあと、範囲がずれた差し替え（吸収できない）が
        // 来ても、各編集が順に Undo できて文書が壊れない。
        let mut buf = Buffer::from_text("hello");
        buf.set_cursor(Pos::new(0, 5), false);
        buf.replace_range(Pos::new(0, 5), Pos::new(0, 5), "か", true);
        // 直前挿入範囲 (5..6) ではない範囲への記録なし置換
        buf.replace_range(Pos::new(0, 0), Pos::new(0, 5), "HELLO", false);
        assert_eq!(buf.text(), "HELLOか");
        assert!(buf.undo());
        assert_eq!(buf.text(), "helloか");
        assert!(buf.undo());
        assert_eq!(buf.text(), "hello");
        assert!(!buf.undo());
        assert!(buf.redo());
        assert!(buf.redo());
        assert_eq!(buf.text(), "HELLOか");

        // 直前挿入範囲より広い範囲の置換は吸収せず、別レコードになる
        let mut buf = Buffer::from_text("ab");
        buf.set_cursor(Pos::new(0, 2), false);
        buf.replace_range(Pos::new(0, 2), Pos::new(0, 2), "か", true);
        buf.replace_range(Pos::new(0, 0), Pos::new(0, 3), "漢", false);
        assert_eq!(buf.text(), "漢");
        assert!(buf.undo());
        assert_eq!(buf.text(), "abか");
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab");
    }

    #[test]
    fn clone_shares_document_but_edits_are_independent() {
        // 分割ペイン同期用: 複製は同じID（キャッシュを共有できる）で、
        // 片方を編集しても他方は変わらない（永続ropeの構造共有）。
        let text = (0..5_000)
            .map(|i| format!("line {i} abcdefghij"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut buf = Buffer::from_string(text.clone());
        buf.set_cursor(Pos::new(100, 0), false);
        buf.insert_text("x");
        let mut clone = buf.clone();
        assert_eq!(clone.id(), buf.id());
        assert_eq!(clone.version(), buf.version());
        clone.set_cursor(Pos::new(200, 0), false);
        clone.insert_text("y\nz\n");
        assert_eq!(buf.line(200), "line 200 abcdefghij");
        assert_eq!(buf.line_count(), 5_000);
        assert_eq!(clone.line_count(), 5_002);
        // Undo履歴も独立（複製側のUndoが元に影響しない）
        assert!(clone.undo());
        assert_eq!(clone.line_count(), 5_000);
        assert_eq!(buf.line(100), "xline 100 abcdefghij");
        assert!(buf.undo());
        assert_eq!(buf.text(), text);
    }

    #[test]
    fn edit_journal_tracks_ranges() {
        let mut buf = Buffer::from_text("a\nb\nc\nd");
        let v0 = buf.version();
        buf.set_cursor(Pos::new(1, 1), false);
        buf.insert_text("x\ny");
        buf.set_cursor(Pos::new(0, 0), false);
        buf.backspace(); // 先頭では何も起きない
        let journal = buf.edit_journal_since(v0).unwrap();
        assert_eq!(journal.len(), 1);
        assert_eq!(journal[0].first_line, 1);
        assert_eq!(journal[0].last_line, 2);
        assert_eq!(journal[0].line_delta, 1);
        // 現在版からは空、未来版は None
        assert!(buf.edit_journal_since(buf.version()).unwrap().is_empty());
        assert!(buf.edit_journal_since(buf.version() + 1).is_none());
        // Undoは散らばる編集として記録される
        let v1 = buf.version();
        assert!(buf.undo());
        let journal = buf.edit_journal_since(v1).unwrap();
        assert_eq!(journal[0].last_line, usize::MAX);
        assert_eq!(journal[0].line_delta, -1);
    }

    #[test]
    fn undo_stack_is_capped() {
        let mut buf = Buffer::new();
        for _ in 0..(UNDO_LIMIT + 50) {
            buf.insert_text("x");
        }
        let mut undone = 0;
        while buf.undo() {
            undone += 1;
        }
        assert_eq!(undone, UNDO_LIMIT);
        assert_eq!(buf.char_count(), 50);
    }

    #[test]
    fn replace_range_multiline() {
        let mut buf = Buffer::from_text("ab\ncd\nef");
        buf.replace_range(Pos::new(0, 1), Pos::new(2, 1), "X\nY", true);
        assert_eq!(buf.text(), "aX\nYf");
        assert_eq!(buf.cursor(), Pos::new(1, 1));
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab\ncd\nef");
        // start > end は入れ替え。record_undo=false でも吸収できない
        // 編集は Undo 可能に記録される（記録なし編集を残さない）。
        buf.replace_range(Pos::new(0, 2), Pos::new(0, 0), "z", false);
        assert_eq!(buf.text(), "z\ncd\nef");
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab\ncd\nef");
        assert!(!buf.undo());
    }

    #[test]
    fn find_next_and_prev_wrap() {
        let buf = Buffer::from_text("foo bar\nFOO baz foo");
        assert_eq!(
            buf.find_next("foo", true, Pos::ZERO),
            Some((Pos::new(0, 0), Pos::new(0, 3)))
        );
        assert_eq!(
            buf.find_next("foo", true, Pos::new(0, 1)),
            Some((Pos::new(1, 8), Pos::new(1, 11)))
        );
        // 末尾の後ろから探すと先頭へ回り込む
        assert_eq!(
            buf.find_next("foo", true, Pos::new(1, 9)),
            Some((Pos::new(0, 0), Pos::new(0, 3)))
        );
        // 大文字小文字を区別しない
        assert_eq!(
            buf.find_next("foo", false, Pos::new(0, 1)),
            Some((Pos::new(1, 0), Pos::new(1, 3)))
        );
        // 前方向
        assert_eq!(
            buf.find_prev("foo", true, Pos::new(1, 8)),
            Some((Pos::new(0, 0), Pos::new(0, 3)))
        );
        // 先頭より前（=先頭位置）から探すと末尾へ回り込む
        assert_eq!(
            buf.find_prev("foo", true, Pos::ZERO),
            Some((Pos::new(1, 8), Pos::new(1, 11)))
        );
        // 見つからない / 空クエリ / 複数行クエリ
        assert_eq!(buf.find_next("zzz", true, Pos::ZERO), None);
        assert_eq!(buf.find_next("", true, Pos::ZERO), None);
        assert_eq!(buf.find_prev("a\nb", true, Pos::ZERO), None);
    }

    #[test]
    fn find_japanese() {
        let buf = Buffer::from_text("東京は日本の首都。東京タワー");
        assert_eq!(
            buf.find_next("東京", false, Pos::new(0, 1)),
            Some((Pos::new(0, 9), Pos::new(0, 11)))
        );
    }

    #[test]
    fn find_all_whole_word_and_regex() {
        let buf = Buffer::from_text("cat scatter cat\nCat CAT");
        let whole = SearchOptions {
            case_sensitive: false,
            whole_word: true,
            regex: false,
        };
        let (matches, truncated) = buf.find_all("cat", whole, 100).unwrap();
        assert!(!truncated);
        assert_eq!(
            matches,
            vec![
                (Pos::new(0, 0), Pos::new(0, 3)),
                (Pos::new(0, 12), Pos::new(0, 15)),
                (Pos::new(1, 0), Pos::new(1, 3)),
                (Pos::new(1, 4), Pos::new(1, 7)),
            ]
        );
        // 上限で打ち切る
        let (matches, truncated) = buf.find_all("cat", whole, 2).unwrap();
        assert_eq!(matches.len(), 2);
        assert!(truncated);

        let buf = Buffer::from_text("a1 b22\nc333");
        let regex = SearchOptions {
            case_sensitive: true,
            whole_word: false,
            regex: true,
        };
        let (matches, _) = buf.find_all(r"[a-z](\d+)", regex, 100).unwrap();
        assert_eq!(
            matches,
            vec![
                (Pos::new(0, 0), Pos::new(0, 2)),
                (Pos::new(0, 3), Pos::new(0, 6)),
                (Pos::new(1, 0), Pos::new(1, 4)),
            ]
        );
        // 不正な正規表現はエラー、ゼロ幅一致は除く
        assert!(buf.find_all("(", regex, 100).is_err());
        let (matches, _) = buf.find_all("x*", regex, 100).unwrap();
        assert!(matches.is_empty());
        // 大小区別なし＋単語単位の正規表現
        let buf = Buffer::from_text("Foo foobar foo");
        let options = SearchOptions {
            case_sensitive: false,
            whole_word: true,
            regex: true,
        };
        let (matches, _) = buf.find_all("foo", options, 100).unwrap();
        assert_eq!(matches.len(), 2);
    }

    #[test]
    fn replace_all_regex_expands_captures() {
        let mut buf = Buffer::from_text("a1 b22\nc333");
        let regex = SearchOptions {
            case_sensitive: true,
            whole_word: false,
            regex: true,
        };
        assert_eq!(
            buf.replace_all_with_options(r"([a-z])(\d+)", "$2$1", regex)
                .unwrap(),
            3
        );
        assert_eq!(buf.text(), "1a 22b\n333c");
        // 1回のUndoで戻る
        assert!(buf.undo());
        assert_eq!(buf.text(), "a1 b22\nc333");
        // 不正な正規表現では何も変えない
        assert!(buf.replace_all_with_options("(", "x", regex).is_err());
        assert_eq!(buf.text(), "a1 b22\nc333");
        // 単語単位の全置換
        let mut buf = Buffer::from_text("cat scatter cat");
        let whole = SearchOptions {
            case_sensitive: true,
            whole_word: true,
            regex: false,
        };
        assert_eq!(
            buf.replace_all_with_options("cat", "dog", whole).unwrap(),
            2
        );
        assert_eq!(buf.text(), "dog scatter dog");
        // 1件置換用の展開
        let buf = Buffer::from_text("key=42");
        assert_eq!(
            buf.replacement_for_match(
                Pos::new(0, 0),
                Pos::new(0, 6),
                r"(\w+)=(\d+)",
                regex,
                "$2:$1"
            )
            .as_deref(),
            Some("42:key")
        );
        assert_eq!(
            buf.replacement_for_match(Pos::new(0, 0), Pos::new(0, 3), r"(\w+)=(\d+)", regex, "x"),
            None
        );
    }

    #[test]
    fn replace_all_counts_and_single_undo() {
        let mut buf = Buffer::from_text("Foo foo FOO\nfoo");
        assert_eq!(buf.replace_all("foo", "bar", false), 4);
        assert_eq!(buf.text(), "bar bar bar\nbar");
        assert!(buf.undo()); // 1 回で全部戻る
        assert_eq!(buf.text(), "Foo foo FOO\nfoo");
        assert!(!buf.undo());

        assert_eq!(buf.replace_all("foo", "bar", true), 2);
        assert_eq!(buf.text(), "Foo bar FOO\nbar");
        // 0 件では Undo に積まれない
        assert_eq!(buf.replace_all("zzz", "bar", true), 0);
        assert_eq!(buf.replace_all("", "bar", true), 0);
        assert!(buf.undo());
        assert_eq!(buf.text(), "Foo foo FOO\nfoo");
        assert!(!buf.undo());
    }

    #[test]
    fn replace_all_multiline_replacement() {
        let mut buf = Buffer::from_text("aXbXc");
        assert_eq!(buf.replace_all("X", "\n", true), 2);
        assert_eq!(buf.text(), "a\nb\nc");
        assert_eq!(buf.line_count(), 3);
    }

    #[test]
    fn char_count_cache_stays_consistent() {
        let mut buf = Buffer::from_text("あい\nう\nえおか");
        let check = |buf: &Buffer| {
            assert_eq!(buf.char_count(), buf.text().chars().count());
        };
        check(&buf);
        let v = buf.version();
        buf.set_cursor(Pos::new(1, 1), false);
        buf.insert_text("XYZ\n改行");
        check(&buf);
        assert!(buf.version() > v);
        buf.select_all();
        buf.insert_text("");
        check(&buf);
        assert_eq!(buf.char_count(), 0);
        assert!(buf.undo());
        check(&buf);
        assert!(buf.redo());
        check(&buf);
        buf.insert_text("foo foo");
        assert_eq!(buf.replace_all("foo", "bar\nbaz", true), 2);
        check(&buf);
        buf.backspace();
        check(&buf);
    }

    #[test]
    fn duplicate_current_line() {
        let mut buf = Buffer::from_text("a\nbb\nc");
        buf.set_cursor(Pos::new(1, 1), false);
        buf.duplicate_lines();
        assert_eq!(buf.text(), "a\nbb\nbb\nc");
        // カーソルは複製側へ移る
        assert_eq!(buf.cursor(), Pos::new(2, 1));
        assert_eq!(buf.char_count(), buf.text().chars().count());
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nbb\nc");
        assert_eq!(buf.cursor(), Pos::new(1, 1));
        assert!(!buf.undo());
    }

    #[test]
    fn duplicate_selected_lines() {
        let mut buf = Buffer::from_text("a\nb\nc\nd");
        buf.set_cursor(Pos::new(0, 1), false);
        buf.set_cursor(Pos::new(1, 1), true);
        buf.duplicate_lines();
        assert_eq!(buf.text(), "a\nb\na\nb\nc\nd");
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(2, 1), Pos::new(3, 1)))
        );
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nb\nc\nd");
    }

    #[test]
    fn duplicate_selection_ending_at_line_start_excludes_that_line() {
        let mut buf = Buffer::from_text("a\nb\nc");
        buf.set_cursor(Pos::ZERO, false);
        buf.set_cursor(Pos::new(2, 0), true);
        assert_eq!(buf.selected_line_range(), (0, 1));
        buf.duplicate_lines();
        assert_eq!(buf.text(), "a\nb\na\nb\nc");
        // 選択は複製された 2 行をちょうど覆う
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(2, 0), Pos::new(4, 0)))
        );
    }

    #[test]
    fn duplicate_last_line_and_empty_buffer() {
        let mut buf = Buffer::from_text("a\nb");
        buf.set_cursor(Pos::new(1, 1), false);
        buf.duplicate_lines();
        assert_eq!(buf.text(), "a\nb\nb");
        assert_eq!(buf.cursor(), Pos::new(2, 1));

        let mut buf = Buffer::new();
        buf.duplicate_lines();
        assert_eq!(buf.text(), "\n");
        assert_eq!(buf.cursor(), Pos::new(1, 0));
        assert_eq!(buf.char_count(), 1);
    }

    #[test]
    fn move_lines_up_and_down() {
        let mut buf = Buffer::from_text("a\nb\nc");
        buf.set_cursor(Pos::new(1, 1), false);
        buf.move_lines(-1);
        assert_eq!(buf.text(), "b\na\nc");
        assert_eq!(buf.cursor(), Pos::new(0, 1));
        buf.move_lines(1);
        assert_eq!(buf.text(), "a\nb\nc");
        assert_eq!(buf.cursor(), Pos::new(1, 1));
        assert!(buf.undo());
        assert_eq!(buf.text(), "b\na\nc");
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nb\nc");
        assert!(!buf.undo());
    }

    #[test]
    fn move_lines_at_edges_is_noop() {
        let mut buf = Buffer::from_text("a\nb");
        buf.set_cursor(Pos::ZERO, false);
        buf.move_lines(-1);
        assert_eq!(buf.text(), "a\nb");
        buf.set_cursor(Pos::new(1, 0), false);
        buf.move_lines(1);
        buf.move_lines(0);
        assert_eq!(buf.text(), "a\nb");
        // 空操作は Undo に積まれない
        assert!(!buf.undo());
    }

    #[test]
    fn move_selected_lines_keeps_selection() {
        let mut buf = Buffer::from_text("a\nb\nc\nd");
        buf.set_cursor(Pos::new(1, 0), false);
        buf.set_cursor(Pos::new(2, 1), true);
        buf.move_lines(1);
        assert_eq!(buf.text(), "a\nd\nb\nc");
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(2, 0), Pos::new(3, 1)))
        );
        buf.move_lines(-1);
        buf.move_lines(-1);
        assert_eq!(buf.text(), "b\nc\na\nd");
        assert_eq!(
            buf.selection_range(),
            Some((Pos::new(0, 0), Pos::new(1, 1)))
        );
        // 端では選択ごと止まる
        buf.move_lines(-1);
        assert_eq!(buf.text(), "b\nc\na\nd");
    }

    #[test]
    fn move_lines_large_delta_clamps() {
        let mut buf = Buffer::from_text("a\nb\nc\nd");
        buf.set_cursor(Pos::new(0, 1), false);
        buf.move_lines(10);
        assert_eq!(buf.text(), "b\nc\nd\na");
        assert_eq!(buf.cursor(), Pos::new(3, 1));
        assert_eq!(buf.char_count(), buf.text().chars().count());
    }

    #[test]
    fn toggle_comment_line_style() {
        let mut buf = Buffer::from_text("fn main() {\n    let x = 1;\n}");
        buf.set_cursor(Pos::new(1, 6), false);
        buf.toggle_comment(CommentStyle::Line("//"));
        // インデントを保持して記号を入れる。カーソルはコードに追従
        assert_eq!(buf.text(), "fn main() {\n    // let x = 1;\n}");
        assert_eq!(buf.cursor(), Pos::new(1, 9));
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "fn main() {\n    let x = 1;\n}");
        assert_eq!(buf.cursor(), Pos::new(1, 6));
        assert!(buf.undo());
        assert!(buf.undo());
        assert!(!buf.undo());
    }

    #[test]
    fn toggle_comment_multiple_lines_uses_min_indent_and_skips_blank() {
        let mut buf = Buffer::from_text("    a\n\n  b\nc");
        buf.set_cursor(Pos::ZERO, false);
        buf.set_cursor(Pos::new(2, 3), true);
        buf.toggle_comment(CommentStyle::Line("#"));
        // 最小インデント（2）の位置に揃え、空行はそのまま
        assert_eq!(buf.text(), "  #   a\n\n  # b\nc");
        // 全部コメント済みなので、もう一度呼ぶと解除される
        buf.toggle_comment(CommentStyle::Line("#"));
        assert_eq!(buf.text(), "    a\n\n  b\nc");
    }

    #[test]
    fn toggle_comment_mixed_lines_comments_all() {
        let mut buf = Buffer::from_text("// a\nb");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "// // a\n// b");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "// a\nb");
    }

    #[test]
    fn toggle_comment_block_style() {
        let mut buf = Buffer::from_text("# 見出し\n\n本文です");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Block("<!--", "-->"));
        assert_eq!(buf.text(), "<!-- # 見出し -->\n\n<!-- 本文です -->");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Block("<!--", "-->"));
        assert_eq!(buf.text(), "# 見出し\n\n本文です");
        assert!(buf.undo());
        assert!(buf.undo());
        assert!(!buf.undo());
    }

    #[test]
    fn toggle_comment_block_without_spaces() {
        let mut buf = Buffer::from_text("  /*x*/  ");
        buf.set_cursor(Pos::new(0, 4), false);
        buf.toggle_comment(CommentStyle::Block("/*", "*/"));
        assert_eq!(buf.text(), "  x  ");
        // カーソルは記号分だけ左へ（インデントより左には行かない）
        assert_eq!(buf.cursor(), Pos::new(0, 2));
    }

    #[test]
    fn toggle_comment_blank_only_is_noop() {
        let mut buf = Buffer::from_text("\n  \n");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "\n  \n");
        assert!(!buf.undo());
    }

    #[test]
    fn comment_style_for_extension_cases() {
        assert_eq!(
            comment_style_for_extension("rs"),
            Some(CommentStyle::Line("//"))
        );
        assert_eq!(
            comment_style_for_extension(".TSX"),
            Some(CommentStyle::Line("//"))
        );
        assert_eq!(
            comment_style_for_extension("py"),
            Some(CommentStyle::Line("#"))
        );
        assert_eq!(
            comment_style_for_extension("toml"),
            Some(CommentStyle::Line("#"))
        );
        assert_eq!(
            comment_style_for_extension("sql"),
            Some(CommentStyle::Line("--"))
        );
        assert_eq!(
            comment_style_for_extension("md"),
            Some(CommentStyle::Block("<!--", "-->"))
        );
        assert_eq!(
            comment_style_for_extension("html"),
            Some(CommentStyle::Block("<!--", "-->"))
        );
        assert_eq!(
            comment_style_for_extension("css"),
            Some(CommentStyle::Block("/*", "*/"))
        );
        assert_eq!(comment_style_for_extension("json"), None);
        assert_eq!(comment_style_for_extension("txt"), None);
        assert_eq!(comment_style_for_extension(""), None);
        assert_eq!(comment_style_for_extension("unknown"), None);
    }

    #[test]
    fn delete_current_line() {
        let mut buf = Buffer::from_text("aaa\nb\nccc");
        buf.set_cursor(Pos::new(1, 1), false);
        buf.delete_lines();
        assert_eq!(buf.text(), "aaa\nccc");
        // 同じ行位置の次行へ、列は維持（クランプあり）
        assert_eq!(buf.cursor(), Pos::new(1, 1));
        assert!(buf.undo());
        assert_eq!(buf.text(), "aaa\nb\nccc");
        assert!(!buf.undo());
    }

    #[test]
    fn delete_last_line_goes_to_previous() {
        let mut buf = Buffer::from_text("aaa\nb");
        buf.set_cursor(Pos::new(1, 1), false);
        buf.delete_lines();
        assert_eq!(buf.text(), "aaa");
        assert_eq!(buf.cursor(), Pos::new(0, 1));
    }

    #[test]
    fn delete_selected_lines() {
        let mut buf = Buffer::from_text("a\nb\nc\nd");
        buf.set_cursor(Pos::new(1, 0), false);
        buf.set_cursor(Pos::new(3, 0), true); // 行頭終端なので d は含まない
        buf.delete_lines();
        assert_eq!(buf.text(), "a\nd");
        assert_eq!(buf.cursor(), Pos::new(1, 0));
        assert_eq!(buf.selection_range(), None);
        assert_eq!(buf.char_count(), buf.text().chars().count());
    }

    #[test]
    fn delete_all_lines() {
        let mut buf = Buffer::from_text("a\nb");
        buf.select_all();
        buf.delete_lines();
        assert_eq!(buf.text(), "");
        assert_eq!(buf.line_count(), 1);
        assert_eq!(buf.cursor(), Pos::ZERO);
        assert_eq!(buf.char_count(), 0);
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nb");

        // 空の 1 行だけなら何もしない
        let mut buf = Buffer::new();
        buf.delete_lines();
        assert_eq!(buf.text(), "");
        assert!(!buf.undo());
    }

    #[test]
    fn insert_line_below_and_above() {
        let mut buf = Buffer::from_text("a\n    b\nc");
        buf.set_cursor(Pos::new(1, 5), false);
        buf.insert_line_below();
        assert_eq!(buf.text(), "a\n    b\n    \nc");
        assert_eq!(buf.cursor(), Pos::new(2, 4));
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\n    b\nc");

        buf.set_cursor(Pos::new(1, 5), false);
        buf.insert_line_above();
        assert_eq!(buf.text(), "a\n    \n    b\nc");
        assert_eq!(buf.cursor(), Pos::new(1, 4));
    }

    #[test]
    fn insert_line_at_document_edges() {
        let mut buf = Buffer::from_text("x");
        buf.set_cursor(Pos::ZERO, false);
        buf.insert_line_above();
        assert_eq!(buf.text(), "\nx");
        assert_eq!(buf.cursor(), Pos::ZERO);
        buf.set_cursor(Pos::new(1, 1), false);
        buf.insert_line_below();
        assert_eq!(buf.text(), "\nx\n");
        assert_eq!(buf.cursor(), Pos::new(2, 0));
        assert_eq!(buf.char_count(), buf.text().chars().count());
    }

    #[test]
    fn line_ops_update_version_and_char_count() {
        let mut buf = Buffer::from_text("あ\nい\nう");
        let check = |buf: &Buffer, prev: u64| {
            assert_eq!(buf.char_count(), buf.text().chars().count());
            assert!(buf.version() > prev);
            buf.version()
        };
        let mut v = buf.version();
        buf.set_cursor(Pos::new(1, 1), false);
        buf.duplicate_lines();
        v = check(&buf, v);
        buf.move_lines(-1);
        v = check(&buf, v);
        buf.toggle_comment(CommentStyle::Line("//"));
        v = check(&buf, v);
        buf.delete_lines();
        v = check(&buf, v);
        buf.insert_line_below();
        v = check(&buf, v);
        buf.insert_line_above();
        check(&buf, v);
        // 6 操作ぶん Undo できる
        for _ in 0..6 {
            assert!(buf.undo());
        }
        assert_eq!(buf.text(), "あ\nい\nう");
        assert!(!buf.undo());
    }

    #[test]
    fn offset_conversions() {
        let buf = Buffer::from_text("あい\nう\nえおか");
        assert_eq!(buf.pos_to_offset(Pos::ZERO), 0);
        assert_eq!(buf.pos_to_offset(Pos::new(0, 2)), 2);
        assert_eq!(buf.pos_to_offset(Pos::new(1, 0)), 3);
        assert_eq!(buf.pos_to_offset(Pos::new(2, 3)), 8);
        assert_eq!(buf.offset_to_pos(0), Pos::ZERO);
        assert_eq!(buf.offset_to_pos(2), Pos::new(0, 2)); // 改行自体は行末
        assert_eq!(buf.offset_to_pos(3), Pos::new(1, 0));
        assert_eq!(buf.offset_to_pos(8), Pos::new(2, 3));
        assert_eq!(buf.offset_to_pos(999), Pos::new(2, 3)); // クランプ
        // 往復
        for offset in 0..=buf.char_count() {
            assert_eq!(buf.pos_to_offset(buf.offset_to_pos(offset)), offset);
        }
    }

    // ---- rope バッファ追加テスト ----

    struct TestRng(u64);

    impl TestRng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }

        fn pos(&mut self, buf: &Buffer) -> Pos {
            let line = self.below(buf.line_count());
            let col = self.below(buf.line(line).chars().count() + 1);
            Pos::new(line, col)
        }
    }

    fn model_splice(model: &str, start: Pos, end: Pos, text: &str) -> String {
        let to_offset = |pos: Pos| -> usize {
            model
                .split('\n')
                .take(pos.line)
                .map(|line| line.chars().count() + 1)
                .sum::<usize>()
                + pos.col
        };
        let chars: Vec<char> = model.chars().collect();
        let mut out: String = chars[..to_offset(start)].iter().collect();
        out.push_str(text);
        out.extend(&chars[to_offset(end)..]);
        out
    }

    #[test]
    fn random_edits_match_string_model() {
        // 複数チャンクになる大きさの初期文書（日本語・絵文字混じり）。
        let mut initial = String::new();
        for i in 0..300 {
            initial.push_str(&format!("行{i} 日本語テキスト 😀 value_{i}\n"));
        }
        let mut buf = Buffer::from_string(initial.clone());
        assert!(buf.chunk_count() > 1);
        let mut model = initial;
        let mut history: Vec<String> = vec![model.clone()];
        let mut history_index = 0usize;
        let pieces = [
            "a",
            "bc",
            "日本語",
            "😀🎉",
            "\n",
            "x\ny\nz",
            "  indent",
            "東京タワー",
            "e\u{301}",
            "長いテキストです。長いテキストです。長いテキストです。長いテキストです。長いテキストです。",
        ];
        let mut rng = TestRng(0x1234_5678_9abc_def0);

        for step in 0..2000 {
            // 文書が膨らみすぎたら全削除して続ける。
            if model.len() > 60_000 {
                buf.select_all();
                buf.insert_text("");
                model = String::new();
                history.truncate(history_index + 1);
                history.push(model.clone());
                history_index += 1;
                while history.len() > UNDO_LIMIT + 1 {
                    history.remove(0);
                    history_index -= 1;
                }
            }
            match rng.below(10) {
                0..=5 => {
                    // 置換（挿入・削除を含む）
                    let a = rng.pos(&buf);
                    let b = rng.pos(&buf);
                    let (start, end) = if a <= b { (a, b) } else { (b, a) };
                    let text = pieces[rng.below(pieces.len())];
                    if start == end && text.is_empty() {
                        continue;
                    }
                    buf.replace_range(start, end, text, true);
                    model = model_splice(&model, start, end, text);
                    history.truncate(history_index + 1);
                    history.push(model.clone());
                    history_index += 1;
                    while history.len() > UNDO_LIMIT + 1 {
                        history.remove(0);
                        history_index -= 1;
                    }
                }
                6 => {
                    let expected = history_index > 0;
                    assert_eq!(buf.undo(), expected, "step {step}");
                    if expected {
                        history_index -= 1;
                        model = history[history_index].clone();
                    }
                }
                7 => {
                    let expected = history_index + 1 < history.len();
                    assert_eq!(buf.redo(), expected, "step {step}");
                    if expected {
                        history_index += 1;
                        model = history[history_index].clone();
                    }
                }
                8 => {
                    // 検索が素朴なモデルと一致するか。
                    let query = ["日本", "value_1", "😀", "存在しない"][rng.below(4)];
                    let from = rng.pos(&buf);
                    let mut matches = Vec::new();
                    for (line_index, line) in model.split('\n').enumerate() {
                        let chars: Vec<char> = line.chars().collect();
                        let query_chars: Vec<char> = query.chars().collect();
                        let mut i = 0;
                        while i + query_chars.len() <= chars.len() {
                            if chars[i..i + query_chars.len()] == query_chars[..] {
                                matches.push((
                                    Pos::new(line_index, i),
                                    Pos::new(line_index, i + query_chars.len()),
                                ));
                                i += query_chars.len();
                            } else {
                                i += 1;
                            }
                        }
                    }
                    let expected_next = matches
                        .iter()
                        .find(|(start, _)| *start >= from)
                        .or_else(|| matches.first())
                        .copied();
                    assert_eq!(
                        buf.find_next(query, true, from),
                        expected_next,
                        "step {step}"
                    );
                    let expected_prev = matches
                        .iter()
                        .rev()
                        .find(|(start, _)| *start < from)
                        .or_else(|| matches.last())
                        .copied();
                    assert_eq!(
                        buf.find_prev(query, true, from),
                        expected_prev,
                        "step {step}"
                    );
                }
                _ => {
                    // 行操作（モデルは行単位で追う）
                    let line = rng.below(buf.line_count());
                    buf.set_cursor(Pos::new(line, 0), false);
                    match rng.below(3) {
                        0 => {
                            buf.duplicate_lines();
                            let mut lines: Vec<&str> = model.split('\n').collect();
                            let duplicated = lines[line];
                            lines.insert(line + 1, duplicated);
                            model = lines.join("\n");
                        }
                        1 => {
                            buf.delete_lines();
                            let mut lines: Vec<&str> = model.split('\n').collect();
                            if lines.len() == 1 && lines[0].is_empty() {
                                continue;
                            }
                            lines.remove(line);
                            if lines.is_empty() {
                                lines.push("");
                            }
                            model = lines.join("\n");
                        }
                        _ => {
                            buf.insert_line_below();
                            let indent: String = model
                                .split('\n')
                                .nth(line)
                                .unwrap_or("")
                                .chars()
                                .take_while(|c| *c == ' ' || *c == '\t')
                                .collect();
                            let mut lines: Vec<String> =
                                model.split('\n').map(str::to_owned).collect();
                            lines.insert(line + 1, indent);
                            model = lines.join("\n");
                        }
                    }
                    history.truncate(history_index + 1);
                    history.push(model.clone());
                    history_index += 1;
                    while history.len() > UNDO_LIMIT + 1 {
                        history.remove(0);
                        history_index -= 1;
                    }
                }
            }

            assert_eq!(buf.text(), model, "step {step}");
            assert_eq!(buf.char_count(), model.chars().count(), "step {step}");
            assert_eq!(buf.byte_count(), model.len(), "step {step}");
            assert_eq!(
                buf.utf16_len(),
                model.chars().map(char::len_utf16).sum::<usize>(),
                "step {step}"
            );
            assert_eq!(buf.line_count(), model.split('\n').count(), "step {step}");
            assert_eq!(
                buf.max_line_chars(),
                model
                    .split('\n')
                    .map(|line| line.chars().count())
                    .max()
                    .unwrap_or(0),
                "step {step}"
            );
            let line_index = rng.below(buf.line_count());
            assert_eq!(
                buf.line(line_index),
                model.split('\n').nth(line_index).unwrap(),
                "step {step}"
            );
            let offset = rng.below(buf.char_count() + 1);
            assert_eq!(
                buf.pos_to_offset(buf.offset_to_pos(offset)),
                offset,
                "step {step}"
            );
            let pos = rng.pos(&buf);
            assert_eq!(
                buf.utf16_offset_to_pos(buf.pos_to_utf16_offset(pos)),
                pos,
                "step {step}"
            );
        }
    }

    #[test]
    fn from_string_matches_from_text_and_normalizes() {
        let text = "a\r\nb\rc\n日本語😀\n".repeat(500);
        let from_string = Buffer::from_string(text.clone());
        let from_text = Buffer::from_text(&text);
        assert_eq!(from_string.text(), from_text.text());
        assert_eq!(from_string.line_count(), from_text.line_count());
        assert!(!from_string.text().contains('\r'));

        let small = Buffer::from_string("短い".to_string());
        assert_eq!(small.text(), "短い");
        assert_eq!(Buffer::from_string(String::new()).line_count(), 1);
        assert_eq!(Buffer::from_string(String::new()).text(), "");
    }

    #[test]
    fn large_document_line_access_and_edits() {
        let mut text = String::new();
        for i in 0..50_000 {
            text.push_str(&format!("line {i} 日本語\n"));
        }
        let mut buf = Buffer::from_string(text);
        assert_eq!(buf.line_count(), 50_001);
        assert_eq!(buf.line(0), "line 0 日本語");
        assert_eq!(buf.line(49_999), "line 49999 日本語");
        assert_eq!(buf.line(50_000), "");
        // チャンク化されている（行数よりずっと少ない）。
        assert!(buf.chunk_count() > 10);
        assert!(buf.chunk_count() < 5_000);

        buf.set_cursor(Pos::new(25_000, 5), false);
        buf.insert_text("挿入");
        assert_eq!(buf.line(25_000), "line 挿入25000 日本語");
        assert!(buf.undo());
        assert_eq!(buf.line(25_000), "line 25000 日本語");

        // チャンクを跨ぐ範囲削除と Undo。
        buf.replace_range(Pos::new(10, 0), Pos::new(40_000, 0), "", true);
        assert_eq!(buf.line_count(), 10_011);
        assert_eq!(buf.line(10), "line 40000 日本語");
        assert!(buf.undo());
        assert_eq!(buf.line_count(), 50_001);
        assert_eq!(buf.line(40_000), "line 40000 日本語");
        assert!(buf.redo());
        assert_eq!(buf.line_count(), 10_011);
    }

    #[test]
    fn undo_history_is_not_byte_capped_for_small_edits() {
        // 大きな文書への 1 文字入力は、全文スナップショット時代と違い
        // バイト上限で履歴が切り捨てられない（200 件まで戻れる）。
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str(&format!("let value_{i} = compute(); // コメント\n"));
        }
        let mut buf = Buffer::from_string(text);
        buf.set_cursor(Pos::new(10_000, 0), false);
        for _ in 0..250 {
            buf.insert_text("x");
        }
        let mut undone = 0;
        while buf.undo() {
            undone += 1;
        }
        assert_eq!(undone, UNDO_LIMIT);
    }

    #[test]
    fn ime_marked_text_amends_undo_record() {
        let mut buf = Buffer::from_text("hello");
        buf.set_cursor(Pos::new(0, 5), false);
        // 変換開始（記録あり）→ 変換中差し替え（記録なし）→ 確定（記録なし）
        buf.replace_range(Pos::new(0, 5), Pos::new(0, 5), "か", true);
        buf.replace_range(Pos::new(0, 5), Pos::new(0, 6), "漢字", false);
        buf.replace_range(Pos::new(0, 5), Pos::new(0, 7), "漢字変換", false);
        assert_eq!(buf.text(), "hello漢字変換");
        assert!(buf.undo());
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.cursor(), Pos::new(0, 5));
        assert!(buf.redo());
        assert_eq!(buf.text(), "hello漢字変換");

        // 変換を空にして確定した場合も 1 回で戻れる。
        let mut buf = Buffer::from_text("ab");
        buf.set_cursor(Pos::new(0, 2), false);
        buf.replace_range(Pos::new(0, 2), Pos::new(0, 2), "か", true);
        buf.replace_range(Pos::new(0, 2), Pos::new(0, 3), "", false);
        assert_eq!(buf.text(), "ab");
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab");
        assert!(!buf.undo());
    }

    #[test]
    fn replace_all_many_matches_single_undo() {
        let mut text = String::new();
        for i in 0..5_000 {
            text.push_str(&format!("Foo foo FOO {i}\n"));
        }
        let original = text.clone();
        let mut buf = Buffer::from_string(text);
        assert_eq!(buf.replace_all("foo", "bar\nbaz", false), 15_000);
        assert_eq!(buf.line_count(), 20_001);
        assert!(buf.undo());
        assert_eq!(buf.text(), original);
        assert!(buf.redo());
        assert_eq!(buf.line(0), "bar");
        assert_eq!(buf.line(1), "baz bar");
        assert!(buf.undo());
        assert_eq!(buf.text(), original);
        assert!(!buf.undo());
    }

    #[test]
    fn utf16_conversions_with_emoji() {
        let buf = Buffer::from_text("a😀b\n日本語🎉c");
        // a(1) 😀(2) b(1) \n(1) 日 本 語 🎉(2) c
        assert_eq!(buf.utf16_len(), 1 + 2 + 1 + 1 + 3 + 2 + 1);
        assert_eq!(buf.pos_to_utf16_offset(Pos::ZERO), 0);
        assert_eq!(buf.pos_to_utf16_offset(Pos::new(0, 1)), 1);
        assert_eq!(buf.pos_to_utf16_offset(Pos::new(0, 2)), 3);
        assert_eq!(buf.pos_to_utf16_offset(Pos::new(1, 0)), 5);
        assert_eq!(buf.pos_to_utf16_offset(Pos::new(1, 4)), 10);
        assert_eq!(buf.utf16_offset_to_pos(0), Pos::ZERO);
        assert_eq!(buf.utf16_offset_to_pos(1), Pos::new(0, 1));
        // サロゲートペアの途中は文字の直後に丸める。
        assert_eq!(buf.utf16_offset_to_pos(2), Pos::new(0, 2));
        assert_eq!(buf.utf16_offset_to_pos(3), Pos::new(0, 2));
        assert_eq!(buf.utf16_offset_to_pos(9), Pos::new(1, 4));
        assert_eq!(buf.utf16_offset_to_pos(999), Pos::new(1, 5));
        // 全位置で往復する。
        for line in 0..buf.line_count() {
            for col in 0..=buf.line(line).chars().count() {
                let pos = Pos::new(line, col);
                assert_eq!(buf.utf16_offset_to_pos(buf.pos_to_utf16_offset(pos)), pos);
            }
        }
        let (text, range) = buf.utf16_range_text(1..4);
        assert_eq!(text, "😀b");
        assert_eq!(range, 1..4);
        let (text, range) = buf.utf16_range_text(2..999);
        assert_eq!(text, "b\n日本語🎉c");
        assert_eq!(range, 2..buf.utf16_len());
        let (text, _) = buf.utf16_range_text(3..3);
        assert_eq!(text, "");
    }

    #[test]
    fn max_line_chars_tracks_edits() {
        let mut buf = Buffer::from_text("abc\n日本語日本語\nx");
        assert_eq!(buf.max_line_chars(), 6);
        buf.set_cursor(Pos::new(1, 0), false);
        buf.delete_lines();
        assert_eq!(buf.max_line_chars(), 3);
        assert!(buf.undo());
        assert_eq!(buf.max_line_chars(), 6);
        buf.set_cursor(Pos::new(2, 1), false);
        buf.insert_text("12345678");
        assert_eq!(buf.max_line_chars(), 9);
    }

    #[test]
    fn edited_line_floor_reports_min_line() {
        let mut buf = Buffer::from_text("a\nb\nc\nd\ne");
        let v0 = buf.version();
        assert_eq!(buf.edited_line_floor(v0), None);
        buf.set_cursor(Pos::new(3, 0), false);
        buf.insert_text("x");
        let v1 = buf.version();
        assert_eq!(buf.edited_line_floor(v0), Some(3));
        buf.set_cursor(Pos::new(1, 0), false);
        buf.insert_text("y");
        assert_eq!(buf.edited_line_floor(v0), Some(1));
        assert_eq!(buf.edited_line_floor(v1), Some(1));
        assert_eq!(buf.edited_line_floor(buf.version()), None);
        // Undo も編集として記録される。
        let v2 = buf.version();
        assert!(buf.undo());
        assert_eq!(buf.edited_line_floor(v2), Some(1));
        // 未来の版（別バッファ等）は全無効化。
        assert_eq!(buf.edited_line_floor(buf.version() + 10), Some(0));

        // 記録が溢れるほど編集すると古い版は全無効化になる。
        let mut buf = Buffer::from_text("x");
        let v0 = buf.version();
        for _ in 0..(RECENT_EDIT_LIMIT + 10) {
            buf.set_cursor(Pos::new(0, buf.char_count()), false);
            buf.insert_text("y");
        }
        assert_eq!(buf.edited_line_floor(v0), Some(0));
    }

    #[test]
    fn long_single_line() {
        let line = "あ".repeat(100_000);
        let mut buf = Buffer::from_string(format!("{line}\nshort"));
        assert_eq!(buf.line(0).chars().count(), 100_000);
        assert_eq!(buf.max_line_chars(), 100_000);
        buf.set_cursor(Pos::new(0, 50_000), false);
        buf.insert_text("挿");
        assert_eq!(buf.line(0).chars().count(), 100_001);
        assert!(buf.undo());
        assert_eq!(buf.line(0).chars().count(), 100_000);
        assert_eq!(
            buf.find_next("short", true, Pos::ZERO),
            Some((Pos::new(1, 0), Pos::new(1, 5)))
        );
    }

    #[test]
    fn empty_and_trailing_newline_edges() {
        let mut buf = Buffer::new();
        assert_eq!(buf.chunk_count(), 0);
        buf.insert_text("\n\n");
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.line(2), "");
        assert_eq!(buf.pos_to_offset(Pos::new(2, 0)), 2);
        assert_eq!(buf.offset_to_pos(2), Pos::new(2, 0));
        buf.select_all();
        buf.backspace();
        assert_eq!(buf.text(), "");
        assert_eq!(buf.line_count(), 1);
        assert!(buf.undo());
        assert_eq!(buf.text(), "\n\n");
    }

    #[test]
    fn for_each_line_matches_line_access() {
        for text in ["", "a", "a\n", "a\nb\nc", "\n\n", "日本語\n😀\n"] {
            let buf = Buffer::from_text(text);
            let mut seen = Vec::new();
            buf.for_each_line(0, buf.line_count(), &mut |index, line| {
                seen.push((index, line.to_owned()));
                true
            });
            let expected: Vec<(usize, String)> = (0..buf.line_count())
                .map(|i| (i, buf.line(i).to_owned()))
                .collect();
            assert_eq!(seen, expected, "text={text:?}");
        }
        // 大きな文書の部分範囲と早期終了。
        let mut text = String::new();
        for i in 0..10_000 {
            text.push_str(&format!("line {i}\n"));
        }
        let buf = Buffer::from_string(text);
        let mut seen = Vec::new();
        buf.for_each_line(9_990, 20_000, &mut |index, line| {
            seen.push((index, line.to_owned()));
            seen.len() < 5
        });
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[0], (9_990, "line 9990".to_string()));
        assert_eq!(seen[4], (9_994, "line 9994".to_string()));
    }
    #[test]
    fn toggle_comment_fullwidth_space_indent() {
        // 全角スペース字下げでもコメント解除でパニックしない（高21）
        let mut buf = Buffer::from_text("\u{3000}// let x = 1;");
        buf.set_cursor(Pos::new(0, 3), false);
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "\u{3000}let x = 1;");
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "\u{3000}// let x = 1;");

        // ブロックコメントも同様
        let mut buf = Buffer::from_text("\u{3000}<!-- text -->");
        buf.toggle_comment(CommentStyle::Block("<!--", "-->"));
        assert_eq!(buf.text(), "\u{3000}text");

        // 全角スペースのみの行は空行としてスキップされる
        let mut buf = Buffer::from_text("\u{3000}\nlet x = 1;");
        buf.select_all();
        buf.toggle_comment(CommentStyle::Line("//"));
        assert_eq!(buf.text(), "\u{3000}\n// let x = 1;");
    }

    #[test]
    fn find_case_insensitive_overlapping_pattern() {
        // KMP 化後も部分一致の重なりを正しく拾う
        let buf = Buffer::from_text("aaab AAAB aAb");
        assert_eq!(
            buf.find_next("aab", false, Pos::ZERO),
            Some((Pos::new(0, 1), Pos::new(0, 4)))
        );
        assert_eq!(
            buf.find_next("aab", false, Pos::new(0, 2)),
            Some((Pos::new(0, 6), Pos::new(0, 9)))
        );
        // 一致は重ならないものだけを数えるので、途中から探すと回り込む
        let buf = Buffer::from_text("ababab");
        assert_eq!(
            buf.find_next("abab", false, Pos::new(0, 1)),
            Some((Pos::new(0, 0), Pos::new(0, 4)))
        );
        // 長大行で一致が大量にあっても列がずれない
        let line = "a".repeat(100_000);
        let buf = Buffer::from_string(line);
        assert_eq!(
            buf.find_next("aaa", true, Pos::new(0, 99_990)),
            Some((Pos::new(0, 99_990), Pos::new(0, 99_993)))
        );
        assert_eq!(
            buf.find_prev("aaa", true, Pos::new(0, 50_000)),
            Some((Pos::new(0, 49_998), Pos::new(0, 50_001)))
        );
    }

    #[test]
    fn replace_all_long_single_line_many_matches() {
        // 長大な 1 行に大量の一致があっても正しく置換・Undo できる
        let line = "foo bar ".repeat(20_000);
        let mut buf = Buffer::from_string(line.clone());
        assert_eq!(buf.replace_all("foo", "bazqux", true), 20_000);
        assert_eq!(buf.text(), "bazqux bar ".repeat(20_000));
        assert!(buf.undo());
        assert_eq!(buf.text(), line);
        assert!(buf.redo());
        assert_eq!(buf.text(), "bazqux bar ".repeat(20_000));

        // 大文字小文字を区別しない場合も同様
        let mut buf = Buffer::from_string("Foo fOO ".repeat(5_000));
        assert_eq!(buf.replace_all("foo", "x", false), 10_000);
        assert_eq!(buf.text(), "x x ".repeat(5_000));
        assert!(buf.undo());
        assert_eq!(buf.text(), "Foo fOO ".repeat(5_000));
    }
}
