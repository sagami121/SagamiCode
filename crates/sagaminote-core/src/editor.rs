//! 編集コア: 行ベースのテキストバッファ、カーソル / 選択、Undo / Redo、検索・置換。
//!
//! - `Pos.col` はバイト位置ではなく文字インデックス。
//! - バッファ内部の改行は常に `\n` に正規化される（行文字列に改行は含まない）。
//! - Undo / Redo は `(text, cursor, anchor)` のスナップショット方式（上限 200 件）。
//!   連続入力の結合は行わない。

/// バッファ内の位置。`col` は文字インデックス（0 始まり）。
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

/// Undo / Redo 用スナップショット。
#[derive(Clone, Debug)]
struct Snapshot {
    text: String,
    cursor: Pos,
    anchor: Option<Pos>,
}

const UNDO_LIMIT: usize = 200;
/// Undo/Redo スナップショットの合計バイト上限（大きなファイルで
/// 200件×全文を保持してメモリを圧迫しないため）。
const UNDO_BYTE_LIMIT: usize = 32 * 1024 * 1024;

/// 行ベースのテキストバッファ。
#[derive(Clone, Debug)]
pub struct Buffer {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    /// 上下移動で維持したい列。短い行を通っても元の列に戻れるようにする。
    goal_col: Option<usize>,
    /// 全文字数キャッシュ（行間の `\n` 含む）。描画のたびに数え直さない。
    char_count: usize,
    /// 内容が変わるたびに増える版番号（復旧・セッション書き出しの差分検出用）。
    version: u64,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor: Pos::ZERO,
            anchor: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            char_count: 0,
            version: 0,
        }
    }

    /// テキストから作る。`\r\n` / `\r` は `\n` に正規化される。
    /// カーソルは先頭、Undo 履歴は空。
    pub fn from_text(text: &str) -> Self {
        let normalized = normalize_newlines(text);
        let char_count = normalized.chars().count();
        let lines: Vec<String> = normalized.split('\n').map(str::to_owned).collect();
        Self {
            // split は空文字列でも 1 要素を返すので lines は常に 1 行以上。
            lines,
            cursor: Pos::ZERO,
            anchor: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            goal_col: None,
            char_count,
            version: 0,
        }
    }

    /// 全文を `\n` 結合で返す。
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 指定行の文字列（改行を含まない）。範囲外なら空文字列。
    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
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
        if start.line == end.line {
            let line = &self.lines[start.line];
            let s = byte_index(line, start.col);
            let e = byte_index(line, end.col);
            Some(line[s..e].to_owned())
        } else {
            let mut out = String::new();
            let first = &self.lines[start.line];
            out.push_str(&first[byte_index(first, start.col)..]);
            for line in &self.lines[start.line + 1..end.line] {
                out.push('\n');
                out.push_str(line);
            }
            out.push('\n');
            let last = &self.lines[end.line];
            out.push_str(&last[..byte_index(last, end.col)]);
            Some(out)
        }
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

    /// `insert_text` と同じだが Undo に記録しない（IME 変換中文字列の差し替え用）。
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
    pub fn replace_range(&mut self, start: Pos, end: Pos, text: &str, record_undo: bool) {
        let (start, end) = if start <= end {
            (self.clamp_pos(start), self.clamp_pos(end))
        } else {
            (self.clamp_pos(end), self.clamp_pos(start))
        };
        let normalized = normalize_newlines(text);
        if start == end && normalized.is_empty() {
            return;
        }
        if record_undo {
            self.push_undo();
        }
        self.cursor = self.replace_range_inner(start, end, &normalized);
        self.anchor = None;
        self.goal_col = None;
    }

    /// 実際の置換を行い、挿入末尾の位置を返す。Undo 記録はしない。
    fn replace_range_inner(&mut self, start: Pos, end: Pos, normalized: &str) -> Pos {
        let prefix: String = {
            let line = &self.lines[start.line];
            line[..byte_index(line, start.col)].to_owned()
        };
        let suffix: String = {
            let line = &self.lines[end.line];
            line[byte_index(line, end.col)..].to_owned()
        };

        let inserted: Vec<&str> = normalized.split('\n').collect();
        let mut new_lines: Vec<String> = Vec::with_capacity(inserted.len());
        if inserted.len() == 1 {
            new_lines.push(format!("{prefix}{}{suffix}", inserted[0]));
        } else {
            new_lines.push(format!("{prefix}{}", inserted[0]));
            for mid in &inserted[1..inserted.len() - 1] {
                new_lines.push((*mid).to_owned());
            }
            new_lines.push(format!("{}{suffix}", inserted[inserted.len() - 1]));
        }

        let cursor = if inserted.len() == 1 {
            Pos::new(start.line, start.col + char_len(inserted[0]))
        } else {
            Pos::new(
                start.line + inserted.len() - 1,
                char_len(inserted[inserted.len() - 1]),
            )
        };

        // 全文字数キャッシュを差分更新する（置換範囲の行だけ数える）。
        let removed: usize = self.lines[start.line..=end.line]
            .iter()
            .map(|l| char_len(l))
            .sum::<usize>()
            + (end.line - start.line);
        let added: usize =
            new_lines.iter().map(|l| char_len(l)).sum::<usize>() + new_lines.len() - 1;
        self.char_count = self.char_count + added - removed;
        self.lines.splice(start.line..=end.line, new_lines);
        self.version = self.version.wrapping_add(1);
        cursor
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
            Pos::new(prev, char_len(&self.lines[prev]))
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
        let target = if self.cursor.col < char_len(&self.lines[self.cursor.line]) {
            Pos::new(self.cursor.line, self.cursor.col + 1)
        } else {
            Pos::new(self.cursor.line + 1, 0)
        };
        self.replace_range(self.cursor, target, "", true);
    }

    /// 左へ 1 文字（行頭では前行末へ）。`extend` でなければ選択は左端へ畳まれる。
    pub fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.anchor = None;
                self.goal_col = None;
                return;
            }
        }
        let target = if self.cursor.col > 0 {
            Pos::new(self.cursor.line, self.cursor.col - 1)
        } else if self.cursor.line > 0 {
            let prev = self.cursor.line - 1;
            Pos::new(prev, char_len(&self.lines[prev]))
        } else {
            self.cursor
        };
        self.move_cursor_to(target, extend);
    }

    /// 右へ 1 文字（行末では次行頭へ）。`extend` でなければ選択は右端へ畳まれる。
    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.anchor = None;
                self.goal_col = None;
                return;
            }
        }
        let target = if self.cursor.col < char_len(&self.lines[self.cursor.line]) {
            Pos::new(self.cursor.line, self.cursor.col + 1)
        } else if self.cursor.line + 1 < self.lines.len() {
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
        } else if target_line as usize >= self.lines.len() {
            self.end_pos()
        } else {
            let line = target_line as usize;
            Pos::new(line, goal.min(char_len(&self.lines[line])))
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
        self.move_cursor_to(Pos::new(line, char_len(&self.lines[line])), extend);
    }

    /// `delta_lines` 行だけ上下へ（正で下、負で上）。列は維持される。
    pub fn move_page(&mut self, extend: bool, delta_lines: isize) {
        let goal = self.goal_col.unwrap_or(self.cursor.col);
        let target_line = (self.cursor.line as isize + delta_lines)
            .clamp(0, self.lines.len() as isize - 1) as usize;
        let target = Pos::new(target_line, goal.min(char_len(&self.lines[target_line])));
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
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        push_capped(&mut self.redo_stack, current);
        self.apply_snapshot(snapshot);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        push_capped(&mut self.undo_stack, current);
        self.apply_snapshot(snapshot);
        true
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.char_count = snapshot.text.chars().count();
        self.lines = snapshot.text.split('\n').map(str::to_owned).collect();
        self.version = self.version.wrapping_add(1);
        self.cursor = self.clamp_pos(snapshot.cursor);
        self.anchor = snapshot.anchor.map(|p| self.clamp_pos(p));
        self.goal_col = None;
    }

    fn push_undo(&mut self) {
        let snapshot = self.snapshot();
        push_capped(&mut self.undo_stack, snapshot);
        self.redo_stack.clear();
    }

    /// 全文字数（行間の `\n` を含む。`text().chars().count()` と同じ）。O(1)。
    pub fn char_count(&self) -> usize {
        self.char_count
    }

    /// 内容の版番号。編集・Undo・Redoで増える。
    pub fn version(&self) -> u64 {
        self.version
    }

    /// `from` 以降で最初に一致する範囲を返す。末尾までなければ先頭へ回り込む。
    /// クエリは単一行のみ（空、または改行を含む場合は `None`）。
    /// 一致範囲は `(開始, 終了)` で、終了は一致文字列の直後。
    pub fn find_next(&self, query: &str, case_sensitive: bool, from: Pos) -> Option<(Pos, Pos)> {
        let from = self.clamp_pos(from);
        let matches = self.find_all(query, case_sensitive);
        matches
            .iter()
            .find(|(start, _)| *start >= from)
            .or_else(|| matches.first())
            .copied()
    }

    /// `from` より前で最後に一致する範囲を返す。先頭までなければ末尾へ回り込む。
    /// クエリの制約は `find_next` と同じ。
    pub fn find_prev(&self, query: &str, case_sensitive: bool, from: Pos) -> Option<(Pos, Pos)> {
        let from = self.clamp_pos(from);
        let matches = self.find_all(query, case_sensitive);
        matches
            .iter()
            .rev()
            .find(|(start, _)| *start < from)
            .or_else(|| matches.last())
            .copied()
    }

    /// 全ての一致（重ならないもの）を文書順に返す。
    fn find_all(&self, query: &str, case_sensitive: bool) -> Vec<(Pos, Pos)> {
        let mut out = Vec::new();
        if query.is_empty() || query.contains(['\n', '\r']) {
            return out;
        }
        let query_chars: Vec<char> = query.chars().collect();
        for (line_idx, line) in self.lines.iter().enumerate() {
            let line_chars: Vec<char> = line.chars().collect();
            for start in match_starts(&line_chars, &query_chars, case_sensitive) {
                out.push((
                    Pos::new(line_idx, start),
                    Pos::new(line_idx, start + query_chars.len()),
                ));
            }
        }
        out
    }

    /// 全ての一致を置換し、置換件数を返す。1 回の Undo でまとめて戻せる。
    /// クエリは単一行のみ（空、または改行を含む場合は 0 件で何もしない）。
    /// 置換文字列の改行は正規化され、複数行への置換も可能。
    /// カーソルは元の行・列のまま新しい本文にクランプされ、選択は解除される。
    pub fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) -> usize {
        if query.is_empty() || query.contains(['\n', '\r']) {
            return 0;
        }
        let query_chars: Vec<char> = query.chars().collect();
        let replacement = normalize_newlines(replacement);

        // 先に件数を数え、0 件なら Undo 履歴に触れない。
        let mut per_line: Vec<Vec<usize>> = Vec::with_capacity(self.lines.len());
        let mut total = 0usize;
        for line in &self.lines {
            let line_chars: Vec<char> = line.chars().collect();
            let starts = match_starts(&line_chars, &query_chars, case_sensitive);
            total += starts.len();
            per_line.push(starts);
        }
        if total == 0 {
            return 0;
        }

        self.push_undo();

        let mut new_lines: Vec<String> = Vec::with_capacity(self.lines.len());
        for (line, starts) in self.lines.iter().zip(per_line.iter()) {
            if starts.is_empty() {
                new_lines.push(line.clone());
                continue;
            }
            let line_chars: Vec<char> = line.chars().collect();
            let mut rebuilt = String::new();
            let mut pos = 0usize;
            for &start in starts {
                rebuilt.extend(&line_chars[pos..start]);
                rebuilt.push_str(&replacement);
                pos = start + query_chars.len();
            }
            rebuilt.extend(&line_chars[pos..]);
            // 置換文字列に改行が含まれうるので行に分割し直す。
            new_lines.extend(rebuilt.split('\n').map(str::to_owned));
        }
        self.char_count =
            new_lines.iter().map(|l| char_len(l)).sum::<usize>() + new_lines.len() - 1;
        self.lines = new_lines;
        self.version = self.version.wrapping_add(1);
        self.cursor = self.clamp_pos(self.cursor);
        self.anchor = None;
        self.goal_col = None;
        total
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
    /// `replace_range_inner` 経由で `char_count` / `version` を更新したうえで
    /// カーソル・選択を操作後の位置へ置く。
    fn apply_line_edit(
        &mut self,
        start: Pos,
        end: Pos,
        text: &str,
        cursor: Pos,
        anchor: Option<Pos>,
    ) {
        self.push_undo();
        self.replace_range_inner(start, end, text);
        self.cursor = self.clamp_pos(cursor);
        self.anchor = anchor.map(|p| self.clamp_pos(p));
        self.goal_col = None;
    }

    /// 現在行、または選択範囲に含まれる行全体を下に複製する。
    /// 複製後、カーソル・選択は複製側（下の行）へ移る（VSCode 式）。
    pub fn duplicate_lines(&mut self) {
        let (first, last) = self.selected_line_range();
        let count = last - first + 1;
        let block = self.lines[first..=last].join("\n");
        let insert_at = Pos::new(last, char_len(&self.lines[last]));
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
        let max_down = (self.lines.len() - 1 - last) as isize;
        let actual = delta.clamp(-(first as isize), max_down);
        if actual == 0 {
            return;
        }
        let (range_first, range_last, new_text) = if actual < 0 {
            let top = (first as isize + actual) as usize;
            let mut rows: Vec<&str> = self.lines[first..=last]
                .iter()
                .map(String::as_str)
                .collect();
            rows.extend(self.lines[top..first].iter().map(String::as_str));
            (top, last, rows.join("\n"))
        } else {
            let bottom = (last as isize + actual) as usize;
            let mut rows: Vec<&str> = self.lines[last + 1..=bottom]
                .iter()
                .map(String::as_str)
                .collect();
            rows.extend(self.lines[first..=last].iter().map(String::as_str));
            (first, bottom, rows.join("\n"))
        };
        let shift = |pos: Pos| Pos::new((pos.line as isize + actual) as usize, pos.col);
        let cursor = shift(self.cursor);
        let anchor = self.anchor.map(shift);
        let end = Pos::new(range_last, char_len(&self.lines[range_last]));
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
        let is_blank = |line: &str| line.trim().is_empty();
        if self.lines[first..=last].iter().all(|l| is_blank(l)) {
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
        let all_commented = self.lines[first..=last]
            .iter()
            .filter(|l| !is_blank(l))
            .all(|l| is_commented(l));
        let min_indent = self.lines[first..=last]
            .iter()
            .filter(|l| !is_blank(l))
            .map(|l| indent_char_len(l))
            .min()
            .unwrap_or(0);

        let mut new_lines: Vec<String> = Vec::with_capacity(last - first + 1);
        let mut shifts: Vec<Option<Shift>> = Vec::with_capacity(last - first + 1);
        for line in &self.lines[first..=last] {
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
        let end = Pos::new(last, char_len(&self.lines[last]));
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
        if self.lines.len() == 1 && self.lines[0].is_empty() {
            return;
        }
        let (first, last) = self.selected_line_range();
        let col = self.cursor.col;
        if first == 0 && last == self.lines.len() - 1 {
            let end = self.end_pos();
            self.apply_line_edit(Pos::ZERO, end, "", Pos::ZERO, None);
        } else if last + 1 < self.lines.len() {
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
            let start = Pos::new(prev, char_len(&self.lines[prev]));
            let end = self.end_pos();
            self.apply_line_edit(start, end, "", Pos::new(prev, col), None);
        }
    }

    /// 現在行の下に空行を挿入し、カーソルをそこへ移す。
    /// インデントは現在行に合わせる。選択は解除される。
    pub fn insert_line_below(&mut self) {
        let line = self.cursor.line;
        let indent = leading_indent(&self.lines[line]);
        let at = Pos::new(line, char_len(&self.lines[line]));
        let cursor = Pos::new(line + 1, char_len(&indent));
        self.apply_line_edit(at, at, &format!("\n{indent}"), cursor, None);
    }

    /// 現在行の上に空行を挿入し、カーソルをそこへ移す。
    /// インデントは現在行に合わせる。選択は解除される。
    pub fn insert_line_above(&mut self) {
        let line = self.cursor.line;
        let indent = leading_indent(&self.lines[line]);
        let at = Pos::new(line, 0);
        let cursor = Pos::new(line, char_len(&indent));
        self.apply_line_edit(at, at, &format!("{indent}\n"), cursor, None);
    }

    /// 位置を文字オフセット（文書先頭からの文字数、行間の `\n` を含む）に変換する。
    /// 範囲外の位置はクランプされる。
    pub fn pos_to_offset(&self, pos: Pos) -> usize {
        let pos = self.clamp_pos(pos);
        self.lines[..pos.line]
            .iter()
            .map(|l| char_len(l) + 1)
            .sum::<usize>()
            + pos.col
    }

    /// 文字オフセットを位置に変換する。範囲外は文書末尾にクランプされる。
    /// 改行文字自体のオフセットはその行の行末を指す。
    pub fn offset_to_pos(&self, offset: usize) -> Pos {
        let mut remaining = offset;
        for (i, line) in self.lines.iter().enumerate() {
            let len = char_len(line);
            if remaining <= len {
                return Pos::new(i, remaining);
            }
            remaining -= len + 1;
        }
        self.end_pos()
    }

    fn end_pos(&self) -> Pos {
        let last = self.lines.len() - 1;
        Pos::new(last, char_len(&self.lines[last]))
    }

    fn clamp_pos(&self, pos: Pos) -> Pos {
        let line = pos.line.min(self.lines.len() - 1);
        Pos::new(line, pos.col.min(char_len(&self.lines[line])))
    }
}

fn push_capped(stack: &mut Vec<Snapshot>, snapshot: Snapshot) {
    stack.push(snapshot);
    // 件数と合計バイトの両方で古いものから捨てる（最低1件は残す）。
    let mut total: usize = stack.iter().map(|s| s.text.len()).sum();
    while stack.len() > 1 && (stack.len() > UNDO_LIMIT || total > UNDO_BYTE_LIMIT) {
        total -= stack[0].text.len();
        stack.remove(0);
    }
}

fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// 行頭の空白（スペース・タブ）の文字数。
fn indent_char_len(s: &str) -> usize {
    s.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

/// 行頭の空白文字列（インデントそのもの）。
fn leading_indent(s: &str) -> String {
    s.chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// 文字インデックス `col` に対応するバイト位置。範囲外は末尾。
fn byte_index(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(byte, _)| byte)
}

fn chars_equal(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        // 小文字化して比較する（日本語などケースのない文字はそのまま一致）。
        a.to_lowercase().eq(b.to_lowercase())
    }
}

/// `line` 内で `query` に一致する開始位置（文字インデックス、重ならないもの）を返す。
fn match_starts(line: &[char], query: &[char], case_sensitive: bool) -> Vec<usize> {
    let mut starts = Vec::new();
    if query.is_empty() || query.len() > line.len() {
        return starts;
    }
    let mut i = 0usize;
    while i + query.len() <= line.len() {
        if line[i..i + query.len()]
            .iter()
            .zip(query.iter())
            .all(|(&a, &b)| chars_equal(a, b, case_sensitive))
        {
            starts.push(i);
            i += query.len();
        } else {
            i += 1;
        }
    }
    starts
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
    fn insert_no_undo_does_not_record() {
        let mut buf = Buffer::new();
        buf.insert_text_no_undo("変換中");
        assert_eq!(buf.text(), "変換中");
        assert!(!buf.undo());
        // 選択置換もできる
        buf.select_all();
        buf.insert_text_no_undo("確定");
        assert_eq!(buf.text(), "確定");
        assert!(!buf.undo());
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
        // start > end は入れ替え、record_undo=false は記録しない
        buf.replace_range(Pos::new(0, 2), Pos::new(0, 0), "z", false);
        assert_eq!(buf.text(), "z\ncd\nef");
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
}
