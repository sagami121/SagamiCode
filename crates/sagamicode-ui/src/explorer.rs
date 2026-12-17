//! ファイルエクスプローラー（左パネル、Fluent寄りのカード型リスト）。
//!
//! ルートフォルダを起点にツリー表示する。子フォルダは展開時に初めて
//! 読み込む（遅延読み込み）ので、大きなフォルダでも固まらない。
//! `.git` は除外し、バイナリらしいファイルは薄く表示する。
//! gitリポジトリ内では `.gitignore` 対象を文字・アイコンとも灰色にする
//! （判定は `git check-ignore` をバックグラウンドでまとめて実行）。

use crate::anim;
#[cfg(windows)]
use crate::file_dialog;
use crate::scrollbar::{self, ScrollTarget};
use crate::tooltip::text_tooltip;
use crate::translations::{t, tf};
use crate::{FocusTarget, NoteApp, Palette, git, icon, icon_colored};
use gpui::{
    Context, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, ScrollHandle,
    Styled, div, prelude::*, px, rgb,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// 平坦化した表示行のキャッシュ（世代, 行列）。
type ExplorerRowsCache = std::cell::RefCell<Option<(u64, Rc<Vec<(usize, ExplorerEntry)>>)>>;

/// 1フォルダあたり表示する最大件数（超えた分は件数だけ表示）。
const MAX_ENTRIES: usize = 2000;
/// ツリー全体の最大行数。
const MAX_ROWS: usize = 3000;

#[derive(Clone)]
pub struct ExplorerEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// バイナリらしい拡張子（薄表示・開くときは確認なしだが注意喚起）
    pub binary: bool,
}

/// 名前入力（新規作成・名前変更）の種別。
#[derive(Clone)]
pub enum InputKind {
    NewFile { dir: PathBuf },
    NewFolder { dir: PathBuf },
    Rename { path: PathBuf },
}

impl InputKind {
    fn label(&self) -> &'static str {
        match self {
            InputKind::NewFile { .. } => t("explorer.new_file_name"),
            InputKind::NewFolder { .. } => t("explorer.new_folder_name"),
            InputKind::Rename { .. } => t("explorer.new_name"),
        }
    }
}

pub struct ExplorerState {
    pub root: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// クリックで選択した行（ハイライト表示）。
    selected: Option<PathBuf>,
    /// 「すべて折りたたむ」で選択をクリアした直後か。
    /// クリア後は現在ファイルのハイライトも出さず、次のクリックで復帰する。
    selection_cleared: bool,
    children: HashMap<PathBuf, Vec<ExplorerEntry>>,
    truncated: HashSet<PathBuf>,
    /// 読み込み済みフォルダの更新時刻（外部変更の反映用）
    dir_stamps: HashMap<PathBuf, Option<std::time::SystemTime>>,
    /// 行数上限で切り捨てたか（表示で知らせる）
    pub rows_truncated: std::cell::Cell<bool>,
    /// 表示行の世代（ツリーが変わるたびに増える）
    rows_generation: u64,
    /// 平坦化した表示行のキャッシュ（世代が同じ間は作り直さない。
    /// 毎フレーム全エントリをcloneしていたため）
    rows_cache: ExplorerRowsCache,
    /// 右クリックメニュー（表示位置、対象パス、フォルダか）
    pub context: Option<(Point<Pixels>, PathBuf, bool)>,
    /// 名前入力欄の文字列（IME対象）
    pub input: String,
    pub input_kind: Option<InputKind>,
    /// 削除確認中のパス
    pub delete_confirm: Option<PathBuf>,
    pub scroll: ScrollHandle,
    /// 右クリックメニューのスクロール位置（長いメニュー用）
    pub context_scroll: ScrollHandle,
    /// `.gitignore` 対象と判定されたパス（灰色表示）。
    ignored: HashSet<PathBuf>,
    /// ignore判定の再実行が必要か（読み込み・保存・git操作のたびに立つ）。
    pub ignore_dirty: bool,
    /// ignore判定をバックグラウンド実行中か。
    ignore_loading: bool,
    /// 古い判定結果を捨てるための世代番号。
    ignore_generation: u64,
}

impl Default for ExplorerState {
    fn default() -> Self {
        Self {
            root: None,
            expanded: HashSet::new(),
            selected: None,
            selection_cleared: false,
            children: HashMap::new(),
            truncated: HashSet::new(),
            dir_stamps: HashMap::new(),
            rows_truncated: std::cell::Cell::new(false),
            rows_generation: 0,
            rows_cache: std::cell::RefCell::new(None),
            context: None,
            input: String::new(),
            input_kind: None,
            delete_confirm: None,
            scroll: ScrollHandle::new(),
            context_scroll: ScrollHandle::new(),
            ignored: HashSet::new(),
            ignore_dirty: false,
            ignore_loading: false,
            ignore_generation: 0,
        }
    }
}

impl ExplorerState {
    /// 表示行キャッシュを捨てる（外部からツリーを直接触ったとき用）。
    pub fn invalidate_rows(&mut self) {
        self.rows_generation += 1;
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.rows_generation += 1;
        self.root = Some(root.clone());
        self.expanded.clear();
        self.selected = None;
        self.selection_cleared = false;
        self.children.clear();
        self.truncated.clear();
        self.dir_stamps.clear();
        self.context = None;
        self.ignored.clear();
        self.load(&root);
    }

    /// フォルダの中身を読み込む（キャッシュがあれば何もしない）。
    fn load(&mut self, dir: &Path) {
        if self.children.contains_key(dir) {
            return;
        }
        let mut entries: Vec<ExplorerEntry> = Vec::new();
        let mut truncated = false;
        if let Ok(read) = std::fs::read_dir(dir) {
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".git" {
                    continue;
                }
                if entries.len() >= MAX_ENTRIES {
                    truncated = true;
                    break;
                }
                let path = entry.path();
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                entries.push(ExplorerEntry {
                    binary: !is_dir && is_binary_name(&name),
                    name,
                    path,
                    is_dir,
                });
            }
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        if truncated {
            self.truncated.insert(dir.to_path_buf());
        } else {
            self.truncated.remove(dir);
        }
        self.dir_stamps.insert(
            dir.to_path_buf(),
            std::fs::metadata(dir).and_then(|meta| meta.modified()).ok(),
        );
        self.children.insert(dir.to_path_buf(), entries);
        self.rows_generation += 1;
        // 新しく表示されるエントリのignore判定が必要。
        self.ignore_dirty = true;
    }

    /// 読み込み済みエントリ（表示されうるもの）のパス一覧。
    fn loaded_paths(&self) -> Vec<PathBuf> {
        self.children
            .values()
            .flat_map(|entries| entries.iter().map(|entry| entry.path.clone()))
            .collect()
    }

    /// `.gitignore` 対象か。ignore対象フォルダの配下も灰色にする
    /// （展開直後で子の判定がまだ返っていない間も揃って見える）。
    fn is_ignored(&self, path: &Path) -> bool {
        path.ancestors()
            .any(|ancestor| self.ignored.contains(ancestor))
    }

    /// 指定フォルダのキャッシュを捨てて読み直す。
    pub fn refresh_dir(&mut self, dir: &Path) {
        self.children.remove(dir);
        self.truncated.remove(dir);
        self.load(dir);
    }

    /// 外部で変わった読み込み済みフォルダを読み直す。変化があれば true。
    pub fn refresh_changed_dirs(&mut self) -> bool {
        let dirs: Vec<PathBuf> = self.children.keys().cloned().collect();
        let mut changed = false;
        for dir in dirs {
            let stamp = std::fs::metadata(&dir)
                .and_then(|meta| meta.modified())
                .ok();
            if self.dir_stamps.get(&dir).copied() != Some(stamp) {
                // 消えたフォルダはキャッシュから外す（ルートは残して通知側に任せる）
                if stamp.is_none() && Some(&dir) != self.root.as_ref() {
                    self.children.remove(&dir);
                    self.dir_stamps.remove(&dir);
                    self.expanded.remove(&dir);
                    self.rows_generation += 1;
                } else {
                    self.refresh_dir(&dir);
                }
                changed = true;
            }
        }
        changed
    }

    pub fn toggle(&mut self, dir: &Path) {
        self.rows_generation += 1;
        if self.expanded.remove(dir) {
            return;
        }
        self.load(dir);
        self.expanded.insert(dir.to_path_buf());
    }

    /// 展開中のフォルダをすべて閉じて初期状態に戻す（選択・スクロールもクリア）。
    /// 読み込み済みキャッシュは残すので、再展開は速い。
    pub fn collapse_all(&mut self) {
        self.rows_generation += 1;
        self.expanded.clear();
        self.selected = None;
        self.selection_cleared = true;
        self.context = None;
        self.cancel_input();
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
    }

    /// 行がハイライト表示されるか（選択行、または選択クリア前は現在ファイル）。
    fn is_highlighted(&self, path: &Path, current: Option<&PathBuf>) -> bool {
        if self.selected.as_deref() == Some(path) {
            return true;
        }
        !self.selection_cleared && current.map(|c| c.as_path()) == Some(path)
    }

    /// 改名に合わせてルート・展開・キャッシュのパスを付け替える。
    pub fn remap_path(&mut self, old: &Path, new: &Path) {
        self.rows_generation += 1;
        let remap = |path: &PathBuf| -> PathBuf {
            match path.strip_prefix(old) {
                Ok(rest) => new.join(rest),
                Err(_) => path.clone(),
            }
        };
        if let Some(root) = &self.root {
            self.root = Some(remap(root));
        }
        self.expanded = self.expanded.iter().map(remap).collect();
        if let Some(selected) = &self.selected {
            self.selected = Some(remap(selected));
        }
        self.children = self
            .children
            .drain()
            .map(|(dir, mut entries)| {
                for entry in &mut entries {
                    entry.path = remap(&entry.path);
                }
                (remap(&dir), entries)
            })
            .collect();
        self.truncated = self.truncated.iter().map(remap).collect();
        self.dir_stamps = self
            .dir_stamps
            .drain()
            .map(|(dir, stamp)| (remap(&dir), stamp))
            .collect();
        self.ignored = self.ignored.iter().map(remap).collect();
        self.ignore_dirty = true;
    }

    pub fn cancel_input(&mut self) {
        self.input_kind = None;
        self.input.clear();
    }

    /// 表示行（深さ、エントリ）を平坦化する。展開中のフォルダだけ潜る。
    /// ツリーが変わっていない間はキャッシュを返す。
    fn rows(&self) -> Rc<Vec<(usize, ExplorerEntry)>> {
        if let Some((generation, rows)) = &*self.rows_cache.borrow()
            && *generation == self.rows_generation
        {
            return rows.clone();
        }
        let mut rows = Vec::new();
        if let Some(root) = &self.root {
            self.collect_rows(root, 0, &mut rows);
        }
        self.rows_truncated.set(rows.len() >= MAX_ROWS);
        let rows = Rc::new(rows);
        *self.rows_cache.borrow_mut() = Some((self.rows_generation, rows.clone()));
        rows
    }

    fn collect_rows(&self, dir: &Path, depth: usize, rows: &mut Vec<(usize, ExplorerEntry)>) {
        let Some(entries) = self.children.get(dir) else {
            return;
        };
        for entry in entries {
            if rows.len() >= MAX_ROWS {
                return;
            }
            rows.push((depth, entry.clone()));
            if entry.is_dir && self.expanded.contains(&entry.path) {
                self.collect_rows(&entry.path, depth + 1, rows);
            }
        }
    }
}

/// ファイル／フォルダ名として安全か。
/// Windows予約名・ADS（コロン）・末尾ドット/空白・.git・禁止文字・長さを弾く。
pub fn validate_entry_name(name: &str) -> bool {
    if name.is_empty()
        || name.trim() != name
        || name == "."
        || name == ".."
        || name.eq_ignore_ascii_case(".git")
        || name.ends_with('.')
        || name.len() > 255
    {
        return false;
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 0x20
    }) {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    if (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem[3..]
            .chars()
            .all(|c| matches!(c, '1'..='9' | '¹' | '²' | '³'))
    {
        return false;
    }
    true
}

/// バイナリらしい拡張子か（薄表示用）。
fn is_binary_name(name: &str) -> bool {
    let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_lowercase().as_str(),
        "exe"
            | "dll"
            | "so"
            | "dylib"
            | "bin"
            | "o"
            | "obj"
            | "a"
            | "lib"
            | "class"
            | "jar"
            | "mp3"
            | "mp4"
            | "wav"
            | "avi"
            | "mov"
            | "zip"
            | "7z"
            | "gz"
            | "tar"
            | "xz"
            | "pdf"
            | "db"
            | "sqlite"
            | "pyc"
            | "wasm"
            | "rlib"
            | "pdb"
    )
}

impl NoteApp {
    /// ルートフォルダを選ぶダイアログを開く。
    pub(crate) fn explorer_pick_root(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            cx.spawn(async move |this, cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { file_dialog::pick_folder_blocking() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match picked {
                        Ok(Some(path)) => this.explorer_set_root(path, cx),
                        Ok(None) => {}
                        Err(_) => {
                            this.status = t("msg.dialog_failed").to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(not(windows))]
        {
            let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(t("common.open_folder").into()),
            });
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Some(paths))) = receiver.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = this.update(cx, |this, cx| {
                        this.explorer_set_root(path, cx);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// エクスプローラーを初期状態（全フォルダ折りたたみ・選択クリア）に戻す。
    pub(crate) fn explorer_collapse_all(&mut self) {
        self.explorer.collapse_all();
        if self.target == FocusTarget::ExplorerInput {
            self.target = FocusTarget::Editor;
        }
    }

    pub(crate) fn explorer_set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.config.explorer_root = root.to_string_lossy().into_owned();
        self.save_config();
        self.explorer.set_root(root);
        self.status = t("explorer.root_changed").to_string();
        // ルートが変わった時点でgit状態・履歴を先読みする
        // （ソース管理パネルを開いたとき即表示できる）
        self.scm_stale = true;
        self.refresh_scm(cx);
    }

    /// `.gitignore` 判定が必要ならバックグラウンドで実行する。
    /// render のたびに呼ばれるが、dirty でなければ何もしない。
    /// 判定中に新たな読み込みがあれば、完了後の render で再実行される。
    pub(crate) fn maybe_refresh_explorer_ignored(&mut self, cx: &mut Context<Self>) {
        if !self.show_explorer || !self.explorer.ignore_dirty || self.explorer.ignore_loading {
            return;
        }
        let paths = self.explorer.loaded_paths();
        self.explorer.ignore_dirty = false;
        if paths.is_empty() {
            self.explorer.ignored.clear();
            return;
        }
        self.explorer.ignore_loading = true;
        self.explorer.ignore_generation += 1;
        let generation = self.explorer.ignore_generation;
        cx.spawn(async move |this, cx| {
            let ignored = cx
                .background_executor()
                .spawn(async move { git::ignored_paths(&paths) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.explorer.ignore_generation == generation {
                    this.explorer.ignored = ignored;
                    this.explorer.ignore_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 名前入力を開始する。
    pub(crate) fn explorer_start_input(&mut self, kind: InputKind, initial: String) {
        self.explorer.context = None;
        self.explorer.input = initial;
        self.explorer.input_kind = Some(kind);
        self.focus_field_end(FocusTarget::ExplorerInput);
    }

    /// 名前入力を確定する（新規ファイル／フォルダ／名前変更）。
    pub(crate) fn explorer_confirm_input(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.explorer.input_kind.take() else {
            return;
        };
        let raw_name = self.explorer.input.clone();
        let name = raw_name.trim().to_string();
        self.explorer.input.clear();
        self.target = FocusTarget::Editor;
        // 前後の空白・末尾ドット等は勝手に変形せず不正として知らせる
        if raw_name != name || !validate_entry_name(&name) {
            self.status = t("explorer.invalid_name").to_string();
            return;
        }
        match kind {
            InputKind::NewFile { dir } => {
                let path = dir.join(&name);
                match std::fs::File::create_new(&path) {
                    Ok(_) => {
                        self.explorer.refresh_dir(&dir);
                        self.open_path(path, cx);
                    }
                    Err(e) => {
                        self.status = tf("explorer.create_failed", &[("error", &e.to_string())])
                    }
                }
            }
            InputKind::NewFolder { dir } => {
                let path = dir.join(&name);
                match std::fs::create_dir(&path) {
                    Ok(()) => {
                        self.explorer.refresh_dir(&dir);
                        self.status = tf("explorer.folder_created", &[("name", &name)]);
                    }
                    Err(e) => {
                        self.status = tf("explorer.create_failed", &[("error", &e.to_string())])
                    }
                }
            }
            InputKind::Rename { path } => {
                let Some(parent) = path.parent().map(|p| p.to_path_buf()) else {
                    return;
                };
                let new_path = parent.join(&name);
                if new_path == path {
                    return;
                }
                // 既存パスへの改名は上書きになるため拒否する
                // （大文字小文字だけの変更は同一ファイルとして許す）
                if new_path.exists() && !crate::paths_equal(&new_path, &path) {
                    self.status = t("explorer.invalid_name").to_string();
                    return;
                }
                match std::fs::rename(&path, &new_path) {
                    Ok(()) => {
                        // 開いているタブのパスも追従させる
                        for tab in &mut self.tabs {
                            if let Some(tab_path) = &tab.path.clone()
                                && let Ok(rest) = tab_path.strip_prefix(&path)
                            {
                                let updated = new_path.join(rest);
                                tab.title = updated
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| name.clone());
                                tab.path = Some(updated);
                                tab.disk_stamp = crate::file_stamp(tab.path.as_ref().unwrap());
                                // 画像タブは拡張子変更に形式を追従させる
                                // （中身との一致は再読込時に確認される）
                                if let Some(state) = &mut tab.image_tab
                                    && let Some(kind) =
                                        crate::image_tab::kind_for_path(tab.path.as_ref().unwrap())
                                {
                                    state.kind = kind;
                                }
                            }
                            if let Some(diff) = &mut tab.diff_tab
                                && let Ok(rest) = diff.root.strip_prefix(&path)
                            {
                                diff.root = new_path.join(rest);
                            }
                        }
                        // エクスプローラールート／展開状態も追従させる
                        self.explorer.remap_path(&path, &new_path);
                        if let Some(root) = &self.explorer.root.clone() {
                            self.config.explorer_root = root.to_string_lossy().into_owned();
                            self.save_config();
                        }
                        self.explorer.refresh_dir(&parent);
                        self.scm_stale = true;
                        self.status = tf("explorer.renamed", &[("name", &name)]);
                    }
                    Err(e) => {
                        self.status = tf("explorer.rename_failed", &[("error", &e.to_string())])
                    }
                }
            }
        }
    }

    /// 削除を実行する（確認ダイアログ経由）。
    pub(crate) fn explorer_delete(&mut self, path: PathBuf) {
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => {
                // 削除したファイル（配下含む）を開いている未編集タブを閉じる。
                // 未保存タブは内容を保持し、その旨を知らせる。
                let dirty_kept = self
                    .tabs
                    .iter()
                    .filter(|tab| {
                        tab.dirty && tab.path.as_ref().is_some_and(|p| p.starts_with(&path))
                    })
                    .count();
                let mut index = 0;
                while index < self.tabs.len() {
                    let under = self.tabs[index]
                        .path
                        .as_ref()
                        .is_some_and(|p| p.starts_with(&path));
                    if under && !self.tabs[index].dirty {
                        self.do_close_tab(index);
                    } else {
                        index += 1;
                    }
                }
                if self
                    .explorer
                    .root
                    .as_ref()
                    .is_some_and(|root| root.starts_with(&path))
                {
                    self.explorer.root = None;
                    self.explorer.children.clear();
                    self.explorer.expanded.clear();
                    self.explorer.invalidate_rows();
                    self.config.explorer_root = String::new();
                    self.save_config();
                } else if let Some(parent) = path.parent() {
                    let parent = parent.to_path_buf();
                    self.explorer.refresh_dir(&parent);
                }
                self.scm_stale = true;
                self.status = if dirty_kept > 0 {
                    tf(
                        "explorer.deleted_dirty_tabs",
                        &[("count", &dirty_kept.to_string())],
                    )
                } else {
                    tf("explorer.deleted", &[("name", &path.display().to_string())])
                };
            }
            Err(e) => self.status = tf("explorer.delete_failed", &[("error", &e.to_string())]),
        }
    }
}

/// OSのファイルマネージャーで表示する。
pub(crate) fn reveal_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        let arg = format!("/select,{}", path.display());
        let _ = std::process::Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let dir = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

/// エクスプローラーパネル本体。
pub fn render_panel(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let root = app.explorer.root.clone();
    let root_name = root
        .as_ref()
        .and_then(|r| r.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| t("common.explorer").to_string());
    let current_path = app.tab().path.clone();

    let mut panel = div()
        .w(px(app.panel_width()))
        .flex_shrink_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette.bg))
        .border_r_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .h(px(37.0))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(root_name),
                )
                .child(header_button(
                    app,
                    "explorer-new-file",
                    "note_add",
                    t("explorer.new_file_at_root"),
                    light,
                    palette,
                    cx,
                    |this, _| {
                        if let Some(root) = this.explorer.root.clone() {
                            this.explorer_start_input(
                                InputKind::NewFile { dir: root },
                                String::new(),
                            );
                        }
                    },
                ))
                .child(header_button(
                    app,
                    "explorer-new-folder",
                    "folder_open",
                    t("explorer.new_folder_at_root"),
                    light,
                    palette,
                    cx,
                    |this, _| {
                        if let Some(root) = this.explorer.root.clone() {
                            this.explorer_start_input(
                                InputKind::NewFolder { dir: root },
                                String::new(),
                            );
                        }
                    },
                ))
                .child(header_button(
                    app,
                    "explorer-refresh",
                    "refresh",
                    t("common.refresh"),
                    light,
                    palette,
                    cx,
                    |this, cx| {
                        if let Some(root) = this.explorer.root.clone() {
                            this.explorer.set_root(root);
                            this.scm_stale = true;
                            this.refresh_scm(cx);
                        }
                    },
                ))
                .child(header_button(
                    app,
                    "explorer-collapse-all",
                    "unfold_less",
                    t("explorer.collapse_all"),
                    light,
                    palette,
                    cx,
                    |this, _| this.explorer_collapse_all(),
                ))
                .child(header_button(
                    app,
                    "explorer-new-project",
                    "note_add",
                    t("common.new_project"),
                    light,
                    palette,
                    cx,
                    |this, _| this.open_new_project_dialog(),
                ))
                .child(header_button(
                    app,
                    "explorer-open-folder",
                    "folder",
                    t("explorer.open_another_folder"),
                    light,
                    palette,
                    cx,
                    |this, cx| this.explorer_pick_root(cx),
                )),
        );

    // 名前入力欄
    if let Some(kind) = &app.explorer.input_kind {
        panel = panel.child(anim::fade_slide(
            div().child(render_input_row(app, kind.label(), palette, cx)),
            "explorer-input-anim",
            app.animations_enabled(),
            -4.0,
            0.0,
        ));
    }

    let Some(root) = root else {
        return panel.child(
            div()
                .px_3()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(palette.muted))
                        .child(t("explorer.open_folder_hint")),
                )
                .child(
                    div()
                        .id("explorer-pick-root")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .text_color(rgb(0xffffff))
                        .bg(app.hover_bg(
                            "explorer-pick-root",
                            Some(palette.button),
                            palette.button_hover,
                        ))
                        .cursor_pointer()
                        .active(|s| s.opacity(0.85))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.set_hover("explorer-pick-root", *hovered);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.explorer_pick_root(cx);
                                cx.notify();
                            }),
                        )
                        .child(t("common.open_folder")),
                )
                .child(
                    div()
                        .id("explorer-new-project-empty")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .bg(rgb(palette.hover))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.open_new_project_dialog();
                                cx.notify();
                            }),
                        )
                        .child(t("common.new_project")),
                ),
        );
    };

    let rows = app.explorer.rows();
    // 表示範囲の行だけ要素を作る（展開が多いと数百〜3000行の要素が
    // 毎フレーム作られ、打鍵・点滅の再描画まで重くなっていた）。
    // 見えない分は上下のスペーサーで高さを保つ。行高は26px固定。
    const ROW_HEIGHT: f32 = 26.0;
    let scroll_y = -f32::from(app.explorer.scroll.offset().y);
    let visible_count = ((app.viewport_height / ROW_HEIGHT) as usize).max(10) + 20;
    let total_rows = rows.len();
    let start_index = ((scroll_y / ROW_HEIGHT) as usize)
        .saturating_sub(10)
        .min(total_rows.saturating_sub(visible_count.min(total_rows)));
    let end_index = (start_index + visible_count).min(total_rows);
    // 外側はスクロール専用、内側flex列に行を並べる（行はshrink禁止）。
    // スクロールバーはrelativeなラッパーにオーバーレイする。
    let mut list = div().flex().flex_col().pb_2();
    if start_index > 0 {
        list = list.child(div().flex_shrink_0().h(px(start_index as f32 * ROW_HEIGHT)));
    }
    for (index, (depth, entry)) in rows[start_index..end_index].iter().enumerate() {
        let index = start_index + index;
        let depth = *depth;
        let is_current = app
            .explorer
            .is_highlighted(&entry.path, current_path.as_ref());
        let expanded = app.explorer.expanded.contains(&entry.path);
        // .gitignore対象は文字・アイコンとも灰色（バイナリの薄表示より優先）
        let ignored = app.explorer.is_ignored(&entry.path);
        let icon_color = if ignored {
            palette.ignored
        } else if light {
            0x1b1b1b
        } else {
            0xffffff
        };
        let path = entry.path.clone();
        let path_right = entry.path.clone();
        let is_dir = entry.is_dir;
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("explorer-row-{index}")))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(26.0))
                .flex_shrink_0()
                .mx_2()
                .pl(px(6.0 + depth as f32 * 14.0))
                .pr_2()
                .rounded_lg()
                .text_sm()
                .text_color(rgb(if ignored {
                    palette.ignored
                } else if entry.binary {
                    palette.muted
                } else {
                    palette.text
                }))
                .when(is_current, |el| el.bg(rgb(palette.selection)))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(palette.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.explorer.context = None;
                        this.explorer.selected = Some(path.clone());
                        this.explorer.selection_cleared = false;
                        if is_dir {
                            this.explorer.toggle(&path);
                        } else {
                            this.open_path(path.clone(), cx);
                            if this.show_scm {
                                this.refresh_scm(cx);
                            }
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.tab_context = None;
                        this.explorer.context = Some((event.position, path_right.clone(), is_dir));
                        cx.notify();
                    }),
                )
                .child(if entry.is_dir {
                    icon_colored(
                        if expanded {
                            "chevron_down"
                        } else {
                            "chevron_right"
                        },
                        icon_color,
                        14.0,
                    )
                    .into_any_element()
                } else {
                    div().w(px(14.0)).flex_shrink_0().into_any_element()
                })
                .child(icon_colored(
                    if entry.is_dir {
                        if expanded { "folder_open" } else { "folder" }
                    } else {
                        "description"
                    },
                    icon_color,
                    16.0,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(entry.name.clone()),
                ),
        );
    }
    if end_index < total_rows {
        list = list.child(
            div()
                .flex_shrink_0()
                .h(px((total_rows - end_index) as f32 * ROW_HEIGHT)),
        );
    }
    if app.explorer.rows_truncated.get() {
        list = list.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(t("explorer.truncated_rows")),
        );
    }
    if app.explorer.truncated.contains(&root) {
        list = list.child(
            div()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(tf(
                    "explorer.truncated",
                    &[("count", &MAX_ENTRIES.to_string())],
                )),
        );
    }
    // 空き領域の右クリックでルートに対するメニュー
    let root_for_menu = root.clone();
    panel.child(
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("explorer-list")
                    .absolute()
                    .inset_0()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&app.explorer.scroll)
                    .child(list)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if this.explorer.context.is_none() {
                                this.explorer.context =
                                    Some((event.position, root_for_menu.clone(), true));
                                cx.notify();
                            }
                        }),
                    ),
            )
            .child(scrollbar::render_bar(
                app,
                ScrollTarget::Explorer,
                scrollbar::handle_geom(&app.explorer.scroll),
                palette,
                cx,
            )),
    )
}

// 描画・計算に必要な値が多く、構造体にまとめるより引数の方が読みやすいため許容する。
#[allow(clippy::too_many_arguments)]
fn header_button(
    app: &NoteApp,
    id: &'static str,
    icon_name: &'static str,
    tip: &'static str,
    light: bool,
    palette: Palette,
    cx: &mut Context<NoteApp>,
    action: fn(&mut NoteApp, &mut Context<NoteApp>),
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(text_tooltip(tip, palette))
        .p_1()
        .flex_shrink_0()
        .rounded_md()
        .cursor_pointer()
        .bg(app.hover_bg(id, None, palette.hover))
        .active(|s| s.opacity(0.8))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.set_hover(id, *hovered);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                action(this, cx);
                cx.notify();
            }),
        )
        .child(icon(icon_name, light, 16.0))
}

/// 名前入力欄（IME対応、変換中下線・点滅カーソル）。
fn render_input_row(
    app: &NoteApp,
    label: &'static str,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let value = app.explorer.input.clone();
    div()
        .px_3()
        .pb_2()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(tf("explorer.input_hint", &[("label", label)])),
        )
        .child(
            div()
                .relative()
                .h(px(30.0))
                .flex()
                .flex_row()
                .items_center()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.accent))
                .bg(rgb(palette.input))
                .text_sm()
                .text_color(rgb(palette.text))
                .overflow_hidden()
                .child(crate::line_input::render_line_input(
                    app,
                    FocusTarget::ExplorerInput,
                    &value,
                    None,
                    palette,
                    cx,
                )),
        )
}

/// 右クリックメニュー（最前面オーバーレイ）。
pub fn render_context_menu(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let (position, path, is_dir) = app.explorer.context.clone().unwrap();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    type Item = (
        &'static str,
        fn(&mut NoteApp, PathBuf, bool, &mut Context<NoteApp>),
    );
    let mut items: Vec<Item> = Vec::new();
    if !is_dir {
        items.push((t("common.open"), |this, path, _, cx| {
            this.open_path(path, cx);
        }));
    }
    if is_dir {
        items.push((t("explorer.new_file"), |this, path, _, _| {
            this.explorer_start_input(InputKind::NewFile { dir: path }, String::new());
        }));
        items.push((t("explorer.new_folder"), |this, path, _, _| {
            this.explorer_start_input(InputKind::NewFolder { dir: path }, String::new());
        }));
        items.push((t("explorer.make_root"), |this, path, _, cx| {
            this.explorer_set_root(path, cx);
        }));
    }
    items.push((t("explorer.reveal"), |_, path, _, _| {
        reveal_in_file_manager(&path);
    }));
    items.push((t("explorer.rename"), |this, path, _, _| {
        let initial = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        this.explorer_start_input(InputKind::Rename { path }, initial);
    }));
    items.push((t("common.delete"), |this, path, _, _| {
        this.explorer.delete_confirm = Some(path);
    }));

    // 右端・下端ではみ出さないよう位置を寄せる
    let menu_x = f32::from(position.x)
        .min((app.viewport_width - 248.0).max(0.0))
        .max(0.0);
    // 低いウィンドウでもはみ出さないよう高さに上限を付け、
    // 超えた分はスクロールさせる（ドロップダウンと同じ形）。
    let content_height = 32.0 + items.len() as f32 * 28.0;
    let menu_height = content_height.min(scrollbar::menu_max_height(app.viewport_height, 8.0));
    let scrollable = content_height > menu_height + 0.5;
    let menu_y = f32::from(position.y)
        .min((app.viewport_height - menu_height - 8.0).max(0.0))
        .max(0.0);
    let mut list = div()
        .flex()
        .flex_col()
        .when(scrollable, |el| el.pr(px(10.0)))
        .child(
            div()
                .flex_shrink_0()
                .h(px(24.0))
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .truncate()
                .child(name),
        );
    for (index, (label, action)) in items.into_iter().enumerate() {
        let path = path.clone();
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("explorer-menu-{index}")))
                .flex_shrink_0()
                .h(px(28.0))
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .text_color(rgb(palette.text))
                .cursor_pointer()
                .bg(app.hover_bg(label, None, palette.hover))
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(label, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.explorer.context = None;
                        action(this, path.clone(), is_dir, cx);
                        cx.notify();
                    }),
                )
                .child(label),
        );
    }
    let menu = div()
        .absolute()
        .left(px(menu_x))
        .top(px(menu_y))
        .w(px(240.0))
        .h(px(menu_height))
        .p_1()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("explorer-menu-scroll")
                        .absolute()
                        .inset_0()
                        .overflow_y_scroll()
                        .overflow_x_hidden()
                        .track_scroll(&app.explorer.context_scroll)
                        .child(list),
                )
                .child(scrollbar::render_bar(
                    app,
                    ScrollTarget::ExplorerMenu,
                    scrollbar::handle_geom(&app.explorer.context_scroll),
                    palette,
                    cx,
                )),
        );
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.explorer.context = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.explorer.context = None;
                        cx.notify();
                    }),
                ),
        )
        .child(anim::fade_slide(
            menu,
            "explorer-context-anim",
            app.animations_enabled(),
            -6.0,
            0.0,
        ))
}

/// 削除確認ダイアログ。
pub fn render_delete_confirm(
    app: &NoteApp,
    palette: Palette,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let path = app.explorer.delete_confirm.clone().unwrap();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let is_dir = path.is_dir();
    anim::backdrop_fade(
        div()
            .absolute()
            .occlude()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000066))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.explorer.delete_confirm = None;
                    cx.notify();
                }),
            )
            .child(anim::fade_slide(
                div()
                    .w(px(420.0))
                    .max_w(gpui::relative(0.92))
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(palette.menu))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_base()
                            .text_color(rgb(palette.text))
                            .child(if is_dir {
                                t("explorer.delete_folder_q")
                            } else {
                                t("explorer.delete_file_q")
                            }),
                    )
                    .child(div().text_sm().text_color(rgb(palette.muted)).child({
                        let dirty_count = app
                            .tabs
                            .iter()
                            .filter(|tab| {
                                tab.dirty && tab.path.as_ref().is_some_and(|p| p.starts_with(&path))
                            })
                            .count();
                        if dirty_count > 0 {
                            tf(
                                "explorer.delete_confirm_dirty",
                                &[("name", &name), ("count", &dirty_count.to_string())],
                            )
                        } else {
                            tf("explorer.delete_confirm", &[("name", &name)])
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("explorer-delete-cancel")
                                    .px_4()
                                    .py_2()
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .bg(app.hover_bg(
                                        "explorer-delete-cancel",
                                        Some(palette.hover),
                                        anim::blend_rgb(palette.hover, palette.text, 0.14),
                                    ))
                                    .text_color(rgb(palette.text))
                                    .active(|s| s.opacity(0.85))
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        this.set_hover("explorer-delete-cancel", *hovered);
                                        cx.notify();
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.explorer.delete_confirm = None;
                                            cx.notify();
                                        }),
                                    )
                                    .child(t("common.cancel")),
                            )
                            .child(
                                div()
                                    .id("explorer-delete-ok")
                                    .px_4()
                                    .py_2()
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .bg(app.hover_bg(
                                        "explorer-delete-ok",
                                        Some(0xc42b1c),
                                        anim::blend_rgb(0xc42b1c, 0xffffff, 0.14),
                                    ))
                                    .text_color(rgb(0xffffff))
                                    .active(|s| s.opacity(0.85))
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        this.set_hover("explorer-delete-ok", *hovered);
                                        cx.notify();
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.explorer.delete_confirm = None;
                                            this.explorer_delete(path.clone());
                                            cx.notify();
                                        }),
                                    )
                                    .child(t("common.delete")),
                            ),
                    ),
                "explorer-delete-card-anim",
                app.animations_enabled(),
                12.0,
                0.0,
            )),
        "explorer-delete-backdrop-anim",
        app.animations_enabled(),
        0.4,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_all_resets_expansion_and_selection() {
        let dir =
            std::env::temp_dir().join(format!("sagamicode-collapse-test-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.txt"), "x").unwrap();
        let mut state = ExplorerState::default();
        state.set_root(dir.clone());
        state.toggle(&sub);
        state.selected = Some(sub.join("a.txt"));
        assert_eq!(state.rows().len(), 2);
        assert!(state.is_highlighted(&sub.join("a.txt"), None));
        state.collapse_all();
        assert!(state.expanded.is_empty());
        assert_eq!(state.rows().len(), 1);
        // 選択クリア後は現在ファイルでもハイライトしない
        let current = sub.join("a.txt");
        assert!(!state.is_highlighted(&current, Some(&current)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn entry_name_validation() {
        assert!(validate_entry_name("main.rs"));
        assert!(validate_entry_name(".gitignore"));
        assert!(!validate_entry_name("CON"));
        assert!(!validate_entry_name("con.txt"));
        assert!(!validate_entry_name("COM1"));
        assert!(!validate_entry_name("file.txt:ads"));
        assert!(!validate_entry_name("name."));
        assert!(!validate_entry_name(" name"));
        assert!(!validate_entry_name(".git"));
        assert!(!validate_entry_name("a/b"));
    }

    #[test]
    fn binary_name_detection() {
        assert!(is_binary_name("app.exe"));
        // 画像はプレビュータブで開けるので薄表示しない
        assert!(!is_binary_name("photo.PNG"));
        assert!(!is_binary_name("icon.ico"));
        assert!(is_binary_name("archive.zip"));
        assert!(!is_binary_name("main.rs"));
        assert!(!is_binary_name("README.md"));
        assert!(!is_binary_name("Makefile"));
    }
}
