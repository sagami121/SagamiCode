//! ターミナルパネル（下部パネル、Ctrl+` で開閉）。
//!
//! PTY＋ANSI/VTエミュレーションは `sagamicode-terminal` クレートが持ち、
//! ここはその描画（canvasへセル格子を直接描く）・キー入力のエンコード・
//! マウス選択・スクロールバック表示・複数セッションのタブ管理を行う。
//!
//! 出力は別スレッドから届くため、セッションがある間だけ約60fpsの
//! ティッカーでポーリングし、1回に処理するバイト量に上限を設ける
//! （`yes` 等の大量出力でUIが固まったり、未処理バッファが際限なく
//! 膨らんだりしないように。溜まりすぎた分は古い方から捨てる）。

use crate::anim;
use crate::scrollbar::{self, ScrollTarget};
use crate::tooltip::text_tooltip;
use crate::translations::{t, tf};
use crate::{FocusTarget, NoteApp, Palette, editor_font, icon, icon_colored};
use gpui::{
    Bounds, Context, ElementInputHandler, FontStyle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, SharedString, Styled, TextRun, UnderlineStyle, canvas, div,
    point, prelude::*, px, rgb, size,
};
use sagamicode_terminal::{
    Attrs, Cell as TermCell, Color as TermColor, PtyConfig, PtySession, Terminal,
};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// パネル上辺のドラッグハンドルの高さ（px）。
const HANDLE_HEIGHT: f32 = 6.0;
/// パネルヘッダー（タブ帯）の高さ（px）。
const HEADER_HEIGHT: f32 = 32.0;
/// グリッド左右の余白（px）。
const PAD_X: f32 = 8.0;
/// グリッド上下の余白（px）。
const PAD_Y: f32 = 6.0;
/// スクロールバー用に右端へ確保する幅（px）。
const SCROLLBAR_RESERVE: f32 = 14.0;
/// 1回のポーリングでTerminalへ流し込む上限（バイト）。
const FEED_BUDGET: usize = 256 * 1024;
/// 未処理出力バッファの上限（バイト）。超えたら古い分を捨てる。
const PENDING_CAP: usize = 8 * 1024 * 1024;
/// 1回のポーリングでチャネルから取り出す上限（バイト）。
const DRAIN_BUDGET: usize = 4 * 1024 * 1024;

/// ターミナル1セッション分。
pub(crate) struct TermSession {
    /// 要素ID用の安定ID。
    pub(crate) id: u64,
    /// 表示番号（同じシェルが複数あるときの区別用）。
    number: usize,
    /// シェルの表示名（"pwsh" 等）。
    label: String,
    term: Terminal,
    pty: Option<PtySession>,
    rx: Option<Receiver<Vec<u8>>>,
    /// 未処理の出力（FEED_BUDGETずつTerminalへ流す）。
    pending: VecDeque<Vec<u8>>,
    pending_bytes: usize,
    /// プロセスが終了したか。
    exited: bool,
    exit_code: Option<i32>,
    /// 起動に失敗したときのエラー文。
    spawn_error: Option<String>,
    /// 作業ディレクトリ（再起動時に再利用）。
    cwd: Option<PathBuf>,
    /// スクロールバックを何行遡って表示しているか（0=最下部）。
    pub(crate) scroll_offset: usize,
    /// テキスト選択（開始・終了とも絶対行, 列。順序は問わない）。
    selection: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
}

/// パネル高さのドラッグリサイズ状態。
pub(crate) struct TerminalHeightDrag {
    start_y: f32,
    start_height: f32,
}

/// ターミナルパネル全体の状態（NoteAppが保持する）。
pub(crate) struct TerminalPanelState {
    /// パネルを開いているか（閉じるアニメーション中も true のまま
    /// `closing` が立つ。左パネルと同じ作法）。
    pub(crate) open: bool,
    pub(crate) closing: bool,
    pub(crate) anim: Option<anim::Tween>,
    pub(crate) sessions: Vec<TermSession>,
    pub(crate) active: usize,
    next_id: u64,
    next_number: usize,
    pub(crate) height_drag: Option<TerminalHeightDrag>,
    /// グリッド領域のbounds（マウス→セル変換・IME候補位置用）。
    pub(crate) bounds: Rc<Cell<Bounds<Pixels>>>,
    /// IME変換中の文字列（カーソル位置に重ねて表示する）。
    pub(crate) marked: Option<String>,
    /// 出力ポーリングのティッカーが動いているか。
    ticker_running: bool,
    /// ホイールの端数（ピクセルデルタの蓄積）。
    wheel_frac: f32,
    /// シェイプ済みランのキャッシュ（キー: テキスト＋スタイルのハッシュ）。
    shaped_cache: Rc<std::cell::RefCell<HashMap<u64, gpui::ShapedLine>>>,
}

impl Default for TerminalPanelState {
    fn default() -> Self {
        Self {
            open: false,
            closing: false,
            anim: None,
            sessions: Vec::new(),
            active: 0,
            next_id: 1,
            next_number: 1,
            height_drag: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            marked: None,
            ticker_running: false,
            wheel_frac: 0.0,
            shaped_cache: Rc::new(std::cell::RefCell::new(HashMap::new())),
        }
    }
}

impl TerminalPanelState {
    fn session(&self) -> Option<&TermSession> {
        self.sessions.get(self.active)
    }

    fn session_mut(&mut self) -> Option<&mut TermSession> {
        let index = self.active.min(self.sessions.len().saturating_sub(1));
        self.sessions.get_mut(index)
    }
}

/// シェル選択の解決結果（コマンド・引数・表示名）。
struct ShellChoice {
    command: OsString,
    args: Vec<OsString>,
    label: String,
}

/// PATHから実行ファイルを探す（Windows用）。
/// 相対パスのエントリは無視する（作業ディレクトリ依存で
/// プロジェクト内の同名exeを拾わないため）。
#[cfg(windows)]
fn find_in_path(name: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 設定値（"auto" / "pwsh" / "powershell" / "cmd"）から起動するシェルを決める。
/// Windowsの自動は pwsh があれば pwsh、なければ Windows PowerShell。
/// 指定したシェルが見つからない場合は次の候補へフォールバックする
/// （タブの表示名は実際に起動するシェル名になる）。
/// コマンドは絶対パスで渡す。裸の名前だと CreateProcess の探索順で
/// 作業ディレクトリ（プロジェクトフォルダ）内の同名exeが
/// PATHやSystem32より先に実行されてしまうため。
/// Unixは自動（$SHELL か /bin/sh）のみで、他の値は自動として扱う。
fn resolve_shell(pref: &str) -> ShellChoice {
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let pwsh_path = || {
            find_in_path("pwsh.exe").or_else(|| {
                let mut candidates = Vec::new();
                if let Some(program_files) = std::env::var_os("ProgramFiles") {
                    candidates.push(PathBuf::from(program_files).join(r"PowerShell\7\pwsh.exe"));
                }
                candidates.push(PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"));
                candidates.into_iter().find(|p| p.is_file())
            })
        };
        let powershell_path = || {
            system_root
                .as_ref()
                .map(|root| root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
                .filter(|p| p.is_file())
                .or_else(|| find_in_path("powershell.exe"))
        };
        let cmd_path = || {
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_file())
                .or_else(|| {
                    system_root
                        .as_ref()
                        .map(|root| root.join(r"System32\cmd.exe"))
                        .filter(|p| p.is_file())
                })
        };
        let pwsh = |path: PathBuf| ShellChoice {
            command: path.into_os_string(),
            args: vec![OsString::from("-NoLogo")],
            label: "pwsh".to_string(),
        };
        let powershell = |path: PathBuf| ShellChoice {
            command: path.into_os_string(),
            args: vec![OsString::from("-NoLogo")],
            label: "powershell".to_string(),
        };
        let cmd = || ShellChoice {
            command: cmd_path()
                .map(|p| p.into_os_string())
                .unwrap_or_else(|| OsString::from("cmd.exe")),
            args: Vec::new(),
            label: "cmd".to_string(),
        };
        // pwsh → powershell → cmd の順に、見つかった最初のもの
        let pwsh_or_fallback = || match pwsh_path() {
            Some(path) => pwsh(path),
            None => match powershell_path() {
                Some(path) => powershell(path),
                None => cmd(),
            },
        };
        match pref {
            "pwsh" => pwsh_or_fallback(),
            "powershell" => match powershell_path() {
                Some(path) => powershell(path),
                None => cmd(),
            },
            "cmd" => cmd(),
            _ => pwsh_or_fallback(),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pref;
        let command = sagamicode_terminal::default_shell();
        let label = PathBuf::from(&command)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sh".to_string());
        ShellChoice {
            command,
            args: Vec::new(),
            label,
        }
    }
}

impl NoteApp {
    /// ターミナルのセル寸法（幅px, 高さpx）。フォントはエディタと共通
    /// （Consolas系）で、サイズもエディタのズームに連動する。
    pub(crate) fn terminal_cell_metrics(&self) -> (f32, f32) {
        let cell_w = self.editor_char_widths().0.max(1.0);
        let cell_h = (self.config.font_size * 1.3).max(15.0);
        (cell_w, cell_h)
    }

    /// パネルサイズから求めたグリッドの列数・行数。
    pub(crate) fn terminal_grid_size(&self) -> (usize, usize) {
        let (cell_w, cell_h) = self.terminal_cell_metrics();
        let width = (self.viewport_width - PAD_X * 2.0 - SCROLLBAR_RESERVE).max(cell_w);
        let height = (self.terminal_target_height() - HANDLE_HEIGHT - HEADER_HEIGHT - PAD_Y * 2.0)
            .max(cell_h);
        let cols = ((width / cell_w).floor() as usize).clamp(10, 512);
        let rows = ((height / cell_h).floor() as usize).clamp(3, 512);
        (cols, rows)
    }

    /// パネルの目標高さ（設定値。ウィンドウが小さいときは
    /// エディタとステータスバーが潰れないよう抑える）。
    fn terminal_target_height(&self) -> f32 {
        let max_height = (self.viewport_height - 160.0).max(0.0);
        self.config.terminal_height.min(max_height)
    }

    /// パネルの表示高さ（開閉アニメーション中は補間値）。
    pub(crate) fn terminal_panel_height(&self) -> f32 {
        let max_height = (self.viewport_height - 160.0).max(0.0);
        match &self.terminal.anim {
            Some(tween) => tween.value().clamp(0.0, max_height),
            None => {
                if self.terminal.open {
                    self.terminal_target_height()
                } else {
                    0.0
                }
            }
        }
    }

    pub(crate) fn terminal_panel_opacity(&self) -> f32 {
        match &self.terminal.anim {
            Some(tween) => {
                let t = tween.progress();
                if self.terminal.closing { 1.0 - t } else { t }
            }
            None => 1.0,
        }
    }

    /// 新規ターミナルの作業ディレクトリ:
    /// エクスプローラーのルート → 現在ファイルのフォルダ → ホーム。
    fn terminal_cwd(&self) -> Option<PathBuf> {
        if let Some(root) = &self.explorer.root
            && root.is_dir()
        {
            return Some(root.clone());
        }
        if let Some(parent) = self.tab().path.as_ref().and_then(|p| p.parent())
            && parent.is_dir()
        {
            return Some(parent.to_path_buf());
        }
        #[cfg(windows)]
        let home = std::env::var_os("USERPROFILE");
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME");
        home.map(PathBuf::from).filter(|p| p.is_dir())
    }

    /// セッションを1つ起動して追加する（失敗してもタブは作り、
    /// エラー表示＋再起動できるようにする）。
    fn spawn_terminal_session(&mut self, cx: &mut Context<Self>) {
        let cwd = self.terminal_cwd();
        let (cols, rows) = self.terminal_grid_size();
        let shell = resolve_shell(&self.config.terminal_shell);
        let mut config = PtyConfig::new(&shell.command, cols as u16, rows as u16).args(shell.args);
        if let Some(cwd) = &cwd {
            config = config.cwd(cwd.clone());
        }
        let (pty, rx, spawn_error) = match PtySession::spawn(config) {
            Ok((pty, rx)) => (Some(pty), Some(rx), None),
            Err(e) => (None, None, Some(e.to_string())),
        };
        if let Some(error) = &spawn_error {
            self.status = tf("terminal.spawn_failed", &[("error", error)]);
        }
        let id = self.terminal.next_id;
        self.terminal.next_id += 1;
        let number = self.terminal.next_number;
        self.terminal.next_number += 1;
        self.terminal.sessions.push(TermSession {
            id,
            number,
            label: shell.label,
            term: Terminal::new(cols, rows),
            pty,
            rx,
            pending: VecDeque::new(),
            pending_bytes: 0,
            exited: spawn_error.is_some(),
            exit_code: None,
            spawn_error,
            cwd,
            scroll_offset: 0,
            selection: None,
            selecting: false,
        });
        self.terminal.active = self.terminal.sessions.len() - 1;
        self.ensure_terminal_ticker(cx);
    }

    /// パネルの開閉（Ctrl+`・表示メニュー・ボタン・コマンドパレット共通）。
    pub(crate) fn toggle_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.open && !self.terminal.closing {
            // 閉じる（アニメーションが終わるまで表示を残す）
            if self.target == FocusTarget::Terminal {
                self.target = FocusTarget::Editor;
            }
            self.terminal.marked = None;
            self.marked_utf16 = None;
            if self.animations_enabled() {
                self.terminal.closing = true;
                let current = self.terminal_panel_height();
                self.terminal.anim = Some(anim::Tween::new(current, 0.0, anim::DUR_PANEL));
            } else {
                self.terminal.open = false;
                self.terminal.anim = None;
            }
            return;
        }
        self.open_terminal_panel(cx);
    }

    /// パネルを開き、セッションがなければ1つ起動してフォーカスする。
    /// セッションを新規起動したら true。
    fn open_terminal_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let current = self.terminal_panel_height();
        self.terminal.open = true;
        self.terminal.closing = false;
        self.terminal.anim = if self.animations_enabled() {
            Some(anim::Tween::new(
                current,
                self.terminal_target_height(),
                anim::DUR_PANEL,
            ))
        } else {
            None
        };
        let spawned = self.terminal.sessions.is_empty();
        if spawned {
            self.spawn_terminal_session(cx);
        }
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        spawned
    }

    /// 新しいターミナルを追加する（パネルが閉じていれば開く）。
    pub(crate) fn new_terminal(&mut self, cx: &mut Context<Self>) {
        if (!self.terminal.open || self.terminal.closing) && self.open_terminal_panel(cx) {
            // 開くときに最初の1つを起動した場合は追加しない
            return;
        }
        self.spawn_terminal_session(cx);
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
    }

    /// セッションを閉じる（子プロセスも終了させる）。
    /// 最後の1つを閉じたらパネルも閉じる。
    fn close_terminal_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.terminal.sessions.len() {
            return;
        }
        let mut session = self.terminal.sessions.remove(index);
        if let Some(pty) = &mut session.pty {
            pty.kill();
        }
        if self.terminal.sessions.is_empty() {
            self.terminal.active = 0;
            if self.terminal.open && !self.terminal.closing {
                self.toggle_terminal(cx);
            }
            return;
        }
        if self.terminal.active >= self.terminal.sessions.len() {
            self.terminal.active = self.terminal.sessions.len() - 1;
        } else if index < self.terminal.active {
            self.terminal.active -= 1;
        }
    }

    /// アクティブセッションを再起動する（同じタブ位置・作業ディレクトリで、
    /// シェルは現在の設定で解決し直す）。
    pub(crate) fn restart_terminal(&mut self, cx: &mut Context<Self>) {
        let index = self.terminal.active;
        let Some(old) = self.terminal.sessions.get_mut(index) else {
            return;
        };
        if let Some(pty) = &mut old.pty {
            pty.kill();
        }
        let (id, number, old_cwd) = (old.id, old.number, old.cwd.clone());
        // 作業ディレクトリが消えていたら現在の既定へ寄せる
        // （消えたまま再起動を繰り返して失敗し続けないように）
        let cwd = old_cwd
            .filter(|dir| dir.is_dir())
            .or_else(|| self.terminal_cwd());
        let (cols, rows) = self.terminal_grid_size();
        let shell = resolve_shell(&self.config.terminal_shell);
        let mut config = PtyConfig::new(&shell.command, cols as u16, rows as u16).args(shell.args);
        if let Some(cwd) = &cwd {
            config = config.cwd(cwd.clone());
        }
        let (pty, rx, spawn_error) = match PtySession::spawn(config) {
            Ok((pty, rx)) => (Some(pty), Some(rx), None),
            Err(e) => (None, None, Some(e.to_string())),
        };
        if let Some(error) = &spawn_error {
            self.status = tf("terminal.spawn_failed", &[("error", error)]);
        }
        self.terminal.sessions[index] = TermSession {
            id,
            number,
            label: shell.label,
            term: Terminal::new(cols, rows),
            pty,
            rx,
            pending: VecDeque::new(),
            pending_bytes: 0,
            exited: spawn_error.is_some(),
            exit_code: None,
            spawn_error,
            cwd,
            scroll_offset: 0,
            selection: None,
            selecting: false,
        };
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        self.ensure_terminal_ticker(cx);
    }

    /// 全セッションの子プロセスを終了させる（アプリ終了時）。
    pub(crate) fn kill_all_terminals(&mut self) {
        for session in &mut self.terminal.sessions {
            if let Some(pty) = &mut session.pty {
                pty.kill();
            }
        }
    }

    /// パネルサイズに合わせて全セッションのグリッド／PTYをリサイズする
    /// （描画の冒頭で呼ぶ。サイズが変わったときだけ通知する）。
    pub(crate) fn sync_terminal_size(&mut self) {
        if !self.terminal.open || self.terminal.closing || self.terminal.sessions.is_empty() {
            return;
        }
        let (cols, rows) = self.terminal_grid_size();
        for session in &mut self.terminal.sessions {
            if session.term.cols() != cols || session.term.rows() != rows {
                session.term.resize(cols, rows);
                if let Some(pty) = &mut session.pty {
                    let _ = pty.resize(cols as u16, rows as u16);
                }
                session.scroll_offset = session.scroll_offset.min(session.term.scrollback_len());
            }
        }
    }

    /// 出力ポーリングのティッカー（セッションがある間だけ回る）。
    fn ensure_terminal_ticker(&mut self, cx: &mut Context<Self>) {
        if self.terminal.ticker_running || self.terminal.sessions.is_empty() {
            return;
        }
        self.terminal.ticker_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                // 出力が続いている間は約60fps、静かな間は間引き、
                // 全セッション終了後は末尾出力の取りこぼし防止に
                // ゆっくり回すだけにする
                let interval_ms = this
                    .update(cx, |this, _| {
                        let sessions = &this.terminal.sessions;
                        if sessions.iter().any(|s| s.pending_bytes > 0) {
                            16
                        } else if sessions.iter().any(|s| !s.exited) {
                            33
                        } else {
                            500
                        }
                    })
                    .unwrap_or(500);
                cx.background_executor()
                    .timer(Duration::from_millis(interval_ms))
                    .await;
                let alive = this.update(cx, |this, cx| this.poll_terminals(cx));
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// 全セッションの出力を取り込み、Terminalへ流す。
    /// 戻り値はセッションが残っているか（ティッカー継続判定）。
    fn poll_terminals(&mut self, cx: &mut Context<Self>) -> bool {
        if self.terminal.sessions.is_empty() {
            self.terminal.ticker_running = false;
            return false;
        }
        let mut changed = false;
        for session in &mut self.terminal.sessions {
            // チャネルから取り出す（上限付き。残りは次回）
            if let Some(rx) = &session.rx {
                let mut drained = 0usize;
                loop {
                    if drained >= DRAIN_BUDGET {
                        break;
                    }
                    match rx.try_recv() {
                        Ok(chunk) => {
                            drained += chunk.len();
                            session.pending_bytes += chunk.len();
                            session.pending.push_back(chunk);
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            session.rx = None;
                            break;
                        }
                    }
                }
                // 溜まりすぎたら古い分を捨てる（メモリ爆発防止。
                // 捨てた箇所でエスケープシーケンスが切れても
                // パーサは次のシーケンスから復帰する）
                while session.pending_bytes > PENDING_CAP {
                    let Some(chunk) = session.pending.pop_front() else {
                        break;
                    };
                    session.pending_bytes -= chunk.len();
                }
            }
            // Terminalへ流す（1回分の上限付き）
            if session.pending_bytes > 0 {
                // 上限到達後は scrollback_len が増えないため累計で見る
                let scrolled_before = session.term.total_scrolled();
                let scrollback_len_before = session.term.scrollback_len();
                let mut budget = FEED_BUDGET;
                while budget > 0 {
                    let Some(chunk) = session.pending.front() else {
                        break;
                    };
                    if chunk.len() <= budget {
                        let chunk = session.pending.pop_front().unwrap();
                        budget -= chunk.len();
                        session.pending_bytes -= chunk.len();
                        session.term.feed(&chunk);
                    } else {
                        let part: Vec<u8> = chunk[..budget].to_vec();
                        session.pending.front_mut().unwrap().drain(..budget);
                        session.pending_bytes -= budget;
                        budget = 0;
                        session.term.feed(&part);
                    }
                }
                // DSR等の応答は必ずPTYへ書き戻す
                let responses = session.term.take_responses();
                if !responses.is_empty()
                    && let Some(pty) = &session.pty
                {
                    let _ = pty.write(&responses);
                }
                let _ = session.term.take_bell();
                // スクロールバック表示中は、増えた行数分だけ遡り量を
                // 増やして見ている内容が流れないようにする。
                // 選択範囲の絶対行も、古い行が捨てられた分だけずらす
                let grew = session
                    .term
                    .total_scrolled()
                    .saturating_sub(scrolled_before) as usize;
                let scrollback_len_after = session.term.scrollback_len();
                if scrollback_len_after < scrollback_len_before {
                    // clear（ED3/RIS）でスクロールバックが消えた
                    session.scroll_offset = 0;
                    session.selection = None;
                } else if grew > 0 {
                    if session.scroll_offset > 0 {
                        session.scroll_offset =
                            (session.scroll_offset + grew).min(scrollback_len_after);
                    }
                    // 上限で捨てられた分だけ既存行の絶対行がずれる
                    let trimmed = grew - (scrollback_len_after - scrollback_len_before);
                    if trimmed > 0
                        && let Some((start, end)) = &mut session.selection
                    {
                        start.0 = start.0.saturating_sub(trimmed);
                        end.0 = end.0.saturating_sub(trimmed);
                    }
                }
                changed = true;
            }
            // 終了検知: プロセス終了（try_wait）か、出力が尽きて
            // チャネルが閉じたら終了扱い。WindowsのConPTYは子終了
            // だけでは出力がEOFにならない／Unixでも孫プロセスが
            // PTYを掴んでいるとEOFにならないため、try_waitを正とする
            if !session.exited {
                let process_exit = session
                    .pty
                    .as_ref()
                    .and_then(|pty| pty.try_wait().ok().flatten());
                if process_exit.is_some() || (session.rx.is_none() && session.pending_bytes == 0) {
                    session.exited = true;
                    session.exit_code = process_exit;
                    changed = true;
                }
            }
        }
        if changed {
            cx.notify();
        }
        // 全セッションが終了して出力も尽きたらティッカーを止める
        // （再起動・新規追加で ensure_terminal_ticker が再開する）。
        // 終了後もチャネルが開いている間は末尾出力を拾うため続ける
        let alive =
            self.terminal.sessions.iter().any(|session| {
                !session.exited || session.pending_bytes > 0 || session.rx.is_some()
            });
        if !alive {
            self.terminal.ticker_running = false;
        }
        alive
    }

    // ---------- 入力 ----------

    /// バイト列をアクティブセッションへ送る（入力したら最下部へ戻る）。
    pub(crate) fn terminal_write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(session) = self.terminal.session_mut() {
            if session.exited {
                return;
            }
            session.scroll_offset = 0;
            session.selection = None;
            if let Some(pty) = &session.pty {
                let _ = pty.write(bytes);
            }
        }
        self.reset_caret_blink();
    }

    /// 選択範囲をクリップボードへコピーする。
    fn terminal_copy(&mut self, cx: &mut Context<Self>) {
        let text = self
            .terminal
            .session()
            .and_then(|session| selection_text(session));
        if let Some(text) = text
            && !text.is_empty()
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    /// クリップボードを貼り付ける（bracketed paste対応）。
    fn terminal_paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let bracketed = self
            .terminal
            .session()
            .is_some_and(|session| session.term.bracketed_paste());
        // 貼り付け内容に含まれるESCでシーケンスを抜け出せないようにする
        let cleaned: String = text.chars().filter(|c| *c != '\u{1b}').collect();
        let bytes = if bracketed {
            format!("\u{1b}[200~{cleaned}\u{1b}[201~").into_bytes()
        } else {
            cleaned
                .replace("\r\n", "\r")
                .replace('\n', "\r")
                .into_bytes()
        };
        self.terminal_write(&bytes);
    }

    /// ターミナルフォーカス中のキー処理。エディタのショートカットは
    /// 一切発火させず、Ctrl+`（開閉）とCtrl+Shift+P（パレット）だけ
    /// アプリ側で受ける（どちらも呼び出し側／ここで処理）。
    /// 文字入力そのものはIME経由（EntityInputHandler）で届く。
    pub(crate) fn on_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let ctrl = event.keystroke.modifiers.control;
        let shift = event.keystroke.modifiers.shift;
        // コマンドパレットだけはアプリのショートカットとして残す
        if ctrl && shift && key == "p" {
            self.open_palette(crate::palette::PaletteMode::Command, cx);
            cx.notify();
            return;
        }
        if ctrl && shift && key == "c" {
            self.terminal_copy(cx);
            cx.notify();
            return;
        }
        if ctrl && shift && key == "v" {
            self.terminal_paste(cx);
            cx.notify();
            return;
        }
        let exited = self
            .terminal
            .session()
            .is_some_and(|session| session.exited);
        if exited {
            if key == "enter" {
                self.restart_terminal(cx);
            }
            cx.notify();
            return;
        }
        let app_cursor = self
            .terminal
            .session()
            .is_some_and(|session| session.term.application_cursor_keys());
        if let Some(bytes) = encode_key(event, app_cursor) {
            self.terminal_write(&bytes);
        }
        cx.notify();
    }

    // ---------- マウス ----------

    /// マウス位置（ウィンドウ座標）からセル位置（絶対行, 列）を求める。
    fn terminal_cell_for_point(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let session = self.terminal.session()?;
        let bounds = self.terminal.bounds.get();
        if f32::from(bounds.size.width) <= 0.0 {
            return None;
        }
        let (cell_w, cell_h) = self.terminal_cell_metrics();
        let x = f32::from(position.x - bounds.origin.x);
        let y = f32::from(position.y - bounds.origin.y);
        let col = ((x / cell_w).floor() as isize)
            .clamp(0, session.term.cols().saturating_sub(1) as isize) as usize;
        let view_row = ((y / cell_h).floor() as isize)
            .clamp(0, session.term.rows().saturating_sub(1) as isize)
            as usize;
        let start_line = session
            .term
            .total_rows()
            .saturating_sub(session.term.rows())
            .saturating_sub(session.scroll_offset);
        Some((start_line + view_row, col))
    }

    fn on_terminal_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.show_recent = false;
        if self.target != FocusTarget::Terminal {
            // 他の入力欄の変換中状態を持ち込まない
            self.marked_utf16 = None;
            self.terminal.marked = None;
        }
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        match event.button {
            MouseButton::Right => {
                // 右クリックで貼り付け
                self.terminal_paste(cx);
            }
            MouseButton::Left => {
                if let Some(cell) = self.terminal_cell_for_point(event.position)
                    && let Some(session) = self.terminal.session_mut()
                {
                    session.selection = Some((cell, cell));
                    session.selecting = true;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn on_terminal_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let selecting = self
            .terminal
            .session()
            .is_some_and(|session| session.selecting);
        if !selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            if let Some(session) = self.terminal.session_mut() {
                session.selecting = false;
                // 動かさずに離した（クリック）場合は選択を消す
                if let Some((start, end)) = session.selection
                    && start == end
                {
                    session.selection = None;
                }
            }
            cx.notify();
            return;
        }
        if let Some(cell) = self.terminal_cell_for_point(event.position)
            && let Some(session) = self.terminal.session_mut()
            && let Some((start, _)) = session.selection
        {
            session.selection = Some((start, cell));
        }
        cx.notify();
    }

    pub(crate) fn on_terminal_mouse_up(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.terminal.session_mut()
            && session.selecting
        {
            session.selecting = false;
            if let Some((start, end)) = session.selection
                && start == end
            {
                session.selection = None;
            }
            cx.notify();
        }
    }

    fn on_terminal_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let (_, cell_h) = self.terminal_cell_metrics();
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / cell_h,
        };
        self.terminal.wheel_frac += delta;
        let lines = self.terminal.wheel_frac.trunc() as isize;
        if lines == 0 {
            return;
        }
        self.terminal.wheel_frac -= lines as f32;
        let Some(session) = self.terminal.session_mut() else {
            return;
        };
        if session.term.is_alt_screen() {
            // 代替画面（vim等）ではホイールを矢印キーとして送る
            let app_cursor = session.term.application_cursor_keys();
            let seq: &[u8] = match (lines > 0, app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let count = lines.unsigned_abs().min(20);
            let mut bytes = Vec::with_capacity(seq.len() * count);
            for _ in 0..count {
                bytes.extend_from_slice(seq);
            }
            if let Some(pty) = &session.pty {
                let _ = pty.write(&bytes);
            }
        } else {
            // 正のdeltaは上方向（過去へ遡る）
            let next = session.scroll_offset as isize + lines;
            session.scroll_offset = next.clamp(0, session.term.scrollback_len() as isize) as usize;
        }
        cx.notify();
    }

    // ---------- 高さドラッグ ----------

    fn on_terminal_handle_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.click_count >= 2 {
            self.terminal.height_drag = None;
            self.config.terminal_height = crate::config::TERMINAL_HEIGHT_DEFAULT;
            self.save_config();
            cx.notify();
            return;
        }
        self.terminal.height_drag = Some(TerminalHeightDrag {
            start_y: f32::from(event.position.y),
            start_height: self.config.terminal_height,
        });
        cx.notify();
    }

    pub(crate) fn on_terminal_height_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = &self.terminal.height_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.on_terminal_height_drag_end(cx);
            return;
        }
        // 上へドラッグすると高くなる。エディタが潰れないよう上限も設ける
        let max_height = (self.viewport_height - 200.0).clamp(
            crate::config::TERMINAL_HEIGHT_MIN,
            crate::config::TERMINAL_HEIGHT_MAX,
        );
        let delta = drag.start_y - f32::from(event.position.y);
        self.config.terminal_height =
            (drag.start_height + delta).clamp(crate::config::TERMINAL_HEIGHT_MIN, max_height);
        cx.notify();
    }

    pub(crate) fn on_terminal_height_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.terminal.height_drag.take().is_some() {
            self.save_config();
            cx.notify();
        }
    }
}

/// 選択範囲のテキスト（行末の空白は落とし、改行でつなぐ）。
fn selection_text(session: &TermSession) -> Option<String> {
    let (a, b) = session.selection?;
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut lines = Vec::new();
    for line_index in start.0..=end.0 {
        let Some(cells) = session.term.line(line_index) else {
            continue;
        };
        let from = if line_index == start.0 { start.1 } else { 0 };
        let to = if line_index == end.0 {
            end.1.min(cells.len().saturating_sub(1))
        } else {
            cells.len().saturating_sub(1)
        };
        let mut text = String::new();
        for cell in cells.iter().take(to + 1).skip(from) {
            if cell.width == 0 {
                continue;
            }
            text.push(cell.ch);
        }
        lines.push(text.trim_end().to_string());
    }
    Some(lines.join("\n"))
}

/// キー入力をシェルへ送るバイト列に変換する。
/// 通常の文字入力はIME経由で届くため、ここでは制御キー・特殊キー・
/// Ctrl/Alt組み合わせだけを扱い、それ以外は `None` を返す。
fn encode_key(event: &KeyDownEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let key = event.keystroke.key.as_str();
    let mods = event.keystroke.modifiers;
    let (ctrl, alt, shift) = (mods.control, mods.alt, mods.shift);
    // CSIの修飾パラメータ（1=なし、2=Shift、3=Alt、5=Ctrl…）
    let mod_param = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let has_mods = mod_param > 1;

    let csi = |final_byte: u8| -> Vec<u8> {
        if has_mods {
            format!("\u{1b}[1;{mod_param}{}", final_byte as char).into_bytes()
        } else if app_cursor {
            vec![0x1b, b'O', final_byte]
        } else {
            vec![0x1b, b'[', final_byte]
        }
    };
    // F1〜F4は修飾なしでは常にSS3形式（ESC O P 等）
    let ss3 = |final_byte: u8| -> Vec<u8> {
        if has_mods {
            format!("\u{1b}[1;{mod_param}{}", final_byte as char).into_bytes()
        } else {
            vec![0x1b, b'O', final_byte]
        }
    };
    let csi_tilde = |number: u8| -> Vec<u8> {
        if has_mods {
            format!("\u{1b}[{number};{mod_param}~").into_bytes()
        } else {
            format!("\u{1b}[{number}~").into_bytes()
        }
    };

    match key {
        "up" => return Some(csi(b'A')),
        "down" => return Some(csi(b'B')),
        "right" => return Some(csi(b'C')),
        "left" => return Some(csi(b'D')),
        "home" => return Some(csi(b'H')),
        "end" => return Some(csi(b'F')),
        "delete" => return Some(csi_tilde(3)),
        "insert" => return Some(csi_tilde(2)),
        "pageup" => return Some(csi_tilde(5)),
        "pagedown" => return Some(csi_tilde(6)),
        "f1" => return Some(ss3(b'P')),
        "f2" => return Some(ss3(b'Q')),
        "f3" => return Some(ss3(b'R')),
        "f4" => return Some(ss3(b'S')),
        "f5" => return Some(csi_tilde(15)),
        "f6" => return Some(csi_tilde(17)),
        "f7" => return Some(csi_tilde(18)),
        "f8" => return Some(csi_tilde(19)),
        "f9" => return Some(csi_tilde(20)),
        "f10" => return Some(csi_tilde(21)),
        "f11" => return Some(csi_tilde(23)),
        "f12" => return Some(csi_tilde(24)),
        "enter" => {
            if ctrl {
                return Some(vec![b'\n']);
            }
            if alt {
                return Some(vec![0x1b, b'\r']);
            }
            return Some(vec![b'\r']);
        }
        "backspace" => {
            if ctrl {
                return Some(vec![0x08]);
            }
            if alt {
                return Some(vec![0x1b, 0x7f]);
            }
            return Some(vec![0x7f]);
        }
        "tab" => {
            if shift {
                return Some(b"\x1b[Z".to_vec());
            }
            return Some(vec![b'\t']);
        }
        "escape" => return Some(vec![0x1b]),
        "space" if ctrl => return Some(vec![0x00]),
        "space" if alt => return Some(vec![0x1b, b' ']),
        _ => {}
    }

    // Ctrl+文字・記号は制御文字にする（Ctrl+C=0x03 等）
    if ctrl && !alt {
        let mut chars = key.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            let byte = match ch {
                'a'..='z' => Some(ch as u8 - b'a' + 1),
                'A'..='Z' => Some(ch as u8 - b'A' + 1),
                '[' => Some(0x1b),
                '\\' => Some(0x1c),
                ']' => Some(0x1d),
                '^' => Some(0x1e),
                '_' | '/' => Some(0x1f),
                '?' => Some(0x7f),
                _ => None,
            };
            if let Some(byte) = byte {
                return Some(vec![byte]);
            }
        }
        return None;
    }

    // Alt+文字はESC前置（Metaキーとして扱う）
    if alt && !ctrl {
        let text = event
            .keystroke
            .key_char
            .as_deref()
            .filter(|text| text.chars().count() == 1)
            .unwrap_or(key);
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && !ch.is_control()
        {
            let ch = if shift && ch.is_ascii_lowercase() {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            let mut bytes = vec![0x1b];
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            return Some(bytes);
        }
        return None;
    }

    None
}

// ---------- 描画 ----------

/// 基本16色（ダーク／ライト）。
const BASE16_DARK: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
];
const BASE16_LIGHT: [u32; 16] = [
    0x000000, 0xcd3131, 0x00bc00, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666,
    0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
];

/// セルの色を0xRRGGBBへ解決する。太字の基本8色は明るい方へ寄せる
/// （多くのターミナルの既定挙動）。
fn resolve_color(color: TermColor, default: u32, dark: bool, bold: bool) -> u32 {
    match color {
        TermColor::Default => default,
        TermColor::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
        TermColor::Indexed(n) if n < 16 => {
            let index = if bold && n < 8 { n + 8 } else { n } as usize;
            if dark {
                BASE16_DARK[index]
            } else {
                BASE16_LIGHT[index]
            }
        }
        TermColor::Indexed(n) => {
            let (r, g, b) = sagamicode_terminal::indexed_to_rgb(n);
            ((r as u32) << 16) | ((g as u32) << 8) | b as u32
        }
    }
}

/// 描画用ラン（同じスタイルが連続するセル列）。
struct TermRun {
    col: usize,
    /// セル数（全角は2）。
    width: usize,
    text: String,
    fg: u32,
    bg: Option<u32>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
}

/// canvasへ渡す描画スナップショット。
struct TermSnapshot {
    rows: Vec<Vec<TermRun>>,
    /// カーソル位置（列, 表示行）と、枠だけ描くか（非フォーカス時）。
    cursor: Option<(usize, usize, bool)>,
    /// IME変換中文字列（列, 表示行, 文字列）。
    marked: Option<(usize, usize, String)>,
    cell_w: f32,
    cell_h: f32,
    font_size: f32,
    default_fg: u32,
    selection_bg: u32,
    accent: u32,
}

impl NoteApp {
    /// アクティブセッションの表示範囲を描画用スナップショットにする。
    fn terminal_snapshot(&self, palette: Palette) -> Option<TermSnapshot> {
        let session = self.terminal.session()?;
        let term = &session.term;
        let dark = self.config.dark;
        let default_fg = palette.text;
        let default_bg = palette.panel;
        let (cell_w, cell_h) = self.terminal_cell_metrics();
        let rows = term.rows();
        let start_line = term
            .total_rows()
            .saturating_sub(rows)
            .saturating_sub(session.scroll_offset);
        let (cursor_col, cursor_row) = term.cursor();
        let cursor_in_view = session.scroll_offset == 0 && term.cursor_visible() && !session.exited;
        let focused = self.target == FocusTarget::Terminal;
        let blink_on = self.caret_visible();
        let selection = session
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });

        let mut snapshot_rows = Vec::with_capacity(rows);
        for view_row in 0..rows {
            let line_index = start_line + view_row;
            let Some(cells) = term.line(line_index) else {
                snapshot_rows.push(Vec::new());
                continue;
            };
            let is_selected = |col: usize| {
                selection.is_some_and(|(start, end)| {
                    (line_index, col) >= start && (line_index, col) <= end
                })
            };
            // 描く必要のある最後のセル（非空白・背景色・選択・カーソル）
            let mut last = None;
            for (col, cell) in cells.iter().enumerate() {
                let cursor_here = cursor_in_view && view_row == cursor_row && col == cursor_col;
                if cell.width != 0
                    && (!cell.is_blank()
                        || cell.bg != TermColor::Default
                        || cell.attrs.reverse
                        || is_selected(col)
                        || cursor_here)
                {
                    last = Some(col);
                }
            }
            let mut runs: Vec<TermRun> = Vec::new();
            if let Some(last) = last {
                for (col, cell) in cells.iter().enumerate().take(last + 1) {
                    if cell.width == 0 {
                        continue;
                    }
                    let (fg, bg) = cell_colors(
                        cell,
                        default_fg,
                        default_bg,
                        dark,
                        is_selected(col),
                        palette.selection,
                    );
                    let cursor_here = cursor_in_view && view_row == cursor_row && col == cursor_col;
                    let (fg, bg) = if cursor_here && focused && blink_on {
                        // ブロックカーソル: 文字を背景色、セルをアクセント色に
                        (default_bg, Some(palette.accent))
                    } else {
                        (fg, bg)
                    };
                    let style = (
                        fg,
                        bg,
                        cell.attrs.bold,
                        cell.attrs.italic,
                        cell.attrs.underline,
                        cell.attrs.strikethrough,
                    );
                    // 全角文字の直後はランを切る（字送りが2セル分と
                    // 一致せず、後続文字がずれるため）
                    let can_merge = runs.last().is_some_and(|run: &TermRun| {
                        (
                            run.fg,
                            run.bg,
                            run.bold,
                            run.italic,
                            run.underline,
                            run.strikethrough,
                        ) == style
                            && run.col + run.width == col
                    });
                    if can_merge {
                        let run = runs.last_mut().unwrap();
                        run.text.push(cell.ch);
                        run.width += cell.width as usize;
                    } else {
                        runs.push(TermRun {
                            col,
                            width: cell.width as usize,
                            text: cell.ch.to_string(),
                            fg,
                            bg,
                            bold: cell.attrs.bold,
                            italic: cell.attrs.italic,
                            underline: cell.attrs.underline,
                            strikethrough: cell.attrs.strikethrough,
                        });
                    }
                }
            }
            snapshot_rows.push(runs);
        }

        let marked = self.terminal.marked.as_ref().and_then(|text| {
            if text.is_empty() || !cursor_in_view {
                None
            } else {
                Some((cursor_col, cursor_row, text.clone()))
            }
        });
        Some(TermSnapshot {
            rows: snapshot_rows,
            cursor: if cursor_in_view && (!focused || !blink_on) {
                // 非フォーカス時は枠、点滅の消灯時は描かない
                if focused {
                    None
                } else {
                    Some((cursor_col, cursor_row, true))
                }
            } else {
                None
            },
            marked,
            cell_w,
            cell_h,
            font_size: self.config.font_size,
            default_fg,
            selection_bg: palette.selection,
            accent: palette.accent,
        })
    }

    /// ターミナルパネル全体（ハンドル＋ヘッダー＋グリッド）。
    pub(crate) fn render_terminal_panel(
        &self,
        palette: Palette,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let height = self.terminal_panel_height();
        let dragging = self.terminal.height_drag.is_some();
        let active_index = self.terminal.active;
        let mut header = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child(icon_colored("terminal", palette.muted, 14.0))
                    .child(t("common.terminal")),
            );
        for (index, session) in self.terminal.sessions.iter().enumerate() {
            let active = index == active_index;
            let label = if self.terminal.sessions.len() > 1 {
                format!("{} {}", session.label, session.number)
            } else {
                session.label.clone()
            };
            let tab_id = format!("terminal-tab-{}", session.id);
            let close_id = format!("terminal-tab-close-{}", session.id);
            header = header.child(
                div()
                    .id(SharedString::from(tab_id.clone()))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(24.0))
                    .pl_2()
                    .pr_1()
                    .rounded_md()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(if active && !session.exited {
                        palette.text
                    } else {
                        palette.muted
                    }))
                    .bg(self.hover_bg(
                        &tab_id,
                        if active { Some(palette.hover) } else { None },
                        palette.hover,
                    ))
                    .active(|s| s.opacity(0.85))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(&tab_id, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.terminal.active = index;
                            this.target = FocusTarget::Terminal;
                            this.reset_caret_blink();
                            cx.notify();
                        }),
                    )
                    .child(label)
                    .child(
                        div()
                            .id(SharedString::from(close_id.clone()))
                            .tooltip(text_tooltip(t("terminal.close_tab_tip"), palette))
                            .p(px(2.0))
                            .rounded_sm()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .bg(self.hover_bg(&close_id, None, palette.border))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.set_hover(&close_id, *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_terminal_session(index, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icon("close", light, 12.0)),
                    ),
            );
        }
        let header_button = |id: &'static str,
                             icon_name: &'static str,
                             tip: &'static str,
                             action: fn(&mut NoteApp, &mut Context<NoteApp>),
                             cx: &mut Context<NoteApp>| {
            div()
                .id(id)
                .tooltip(text_tooltip(tip, palette))
                .p_1()
                .flex_shrink_0()
                .rounded_md()
                .cursor_pointer()
                .bg(self.hover_bg(id, None, palette.hover))
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(id, *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        action(this, cx);
                        cx.notify();
                    }),
                )
                .child(icon(icon_name, light, 16.0))
        };
        header = header
            .child(header_button(
                "terminal-new",
                "add",
                t("terminal.new_tip"),
                |this, cx| this.new_terminal(cx),
                cx,
            ))
            .child(div().flex_1())
            .child(header_button(
                "terminal-restart",
                "refresh",
                t("terminal.restart"),
                |this, cx| this.restart_terminal(cx),
                cx,
            ))
            .child(header_button(
                "terminal-close-panel",
                "chevron_down",
                t("terminal.close_tip"),
                |this, cx| this.toggle_terminal(cx),
                cx,
            ));

        // グリッド（canvas描画＋スクロールバー＋終了オーバーレイ）
        let snapshot = self.terminal_snapshot(palette);
        let bounds_cell = self.terminal.bounds.clone();
        let shaped_cache = self.terminal.shaped_cache.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let register_input = self.target == FocusTarget::Terminal;
        let scrollbar_geom = self.terminal.session().and_then(|session| {
            let bounds = self.terminal.bounds.get();
            let track_len = f32::from(bounds.size.height) - 4.0;
            if track_len <= 0.0 {
                return None;
            }
            let total = session.term.total_rows() as f32;
            let visible = session.term.rows() as f32;
            let max_scroll = session.term.scrollback_len() as f32;
            let position = max_scroll - session.scroll_offset as f32;
            scrollbar::BarGeom::from_content(
                f32::from(bounds.origin.y) + 2.0,
                track_len,
                2.0,
                2.0,
                total,
                visible,
                position,
                max_scroll,
            )
        });
        let exited = self
            .terminal
            .session()
            .filter(|session| session.exited)
            .map(|session| (session.exit_code, session.spawn_error.clone()));

        let mut grid = div()
            .id("terminal-grid")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .ml(px(PAD_X))
            .mr(px(PAD_X))
            .my(px(PAD_Y))
            .cursor_text()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.on_terminal_mouse_down(event, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.on_terminal_mouse_down(event, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.on_terminal_mouse_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.on_terminal_mouse_up(cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                this.on_terminal_scroll(event, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                    },
                    move |bounds, _, window, cx| {
                        // IME登録はターミナルが入力対象のときだけ
                        // （GPUIは最後に登録したハンドラだけを有効にするため、
                        // エディタ側の登録と排他にする）
                        if register_input {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity.clone()),
                                cx,
                            );
                        }
                        if let Some(snapshot) = &snapshot {
                            paint_terminal_snapshot(snapshot, bounds, &shaped_cache, window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(scrollbar::render_bar(
                self,
                ScrollTarget::Terminal,
                scrollbar_geom,
                palette,
                cx,
            ));
        if let Some((exit_code, spawn_error)) = exited {
            let message = match (&spawn_error, exit_code) {
                (Some(error), _) => tf("terminal.spawn_failed", &[("error", error)]),
                (None, Some(code)) => tf("terminal.exited_code", &[("code", &code.to_string())]),
                (None, None) => t("terminal.exited").to_string(),
            };
            grid = grid.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(palette.menu))
                    .border_t_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .border_color(rgb(palette.border))
                    .text_xs()
                    .text_color(rgb(palette.text))
                    .child(div().flex_1().min_w_0().truncate().child(message))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(palette.muted))
                            .child(t("terminal.press_enter_restart")),
                    )
                    .child(
                        div()
                            .id("terminal-restart-button")
                            .tooltip(text_tooltip(t("terminal.restart"), palette))
                            .flex_shrink_0()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(self.hover_bg(
                                "terminal-restart-button",
                                Some(palette.commit_button),
                                palette.accent,
                            ))
                            .text_color(rgb(0xffffff))
                            .active(|s| s.opacity(0.85))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                this.set_hover("terminal-restart-button", *hovered);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.restart_terminal(cx);
                                    cx.notify();
                                }),
                            )
                            .child(t("terminal.restart")),
                    ),
            );
        }

        div()
            .h(px(height))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(palette.panel))
            .border_t_1()
            .border_color(rgb(palette.border))
            .opacity(self.terminal_panel_opacity())
            .child(
                // 上辺のドラッグハンドル（ダブルクリックで既定の高さ）
                div()
                    .id("terminal-resize")
                    .h(px(HANDLE_HEIGHT))
                    .flex_shrink_0()
                    .cursor_ns_resize()
                    .when(dragging, |el| el.bg(rgb(palette.accent)))
                    .hover(|style| style.bg(rgb(palette.accent)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.on_terminal_handle_down(event, cx);
                        }),
                    ),
            )
            .child(header)
            .child(grid)
    }
}

/// セルの前景色・背景色を解決する（反転・非表示・薄字・選択を反映）。
/// 背景が既定色なら `None`（パネル背景をそのまま見せる）。
fn cell_colors(
    cell: &TermCell,
    default_fg: u32,
    default_bg: u32,
    dark: bool,
    selected: bool,
    selection_bg: u32,
) -> (u32, Option<u32>) {
    let attrs: Attrs = cell.attrs;
    let mut fg = resolve_color(cell.fg, default_fg, dark, attrs.bold);
    let mut bg = resolve_color(cell.bg, default_bg, dark, false);
    if attrs.reverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if attrs.hidden {
        fg = bg;
    }
    if attrs.dim {
        fg = anim::blend_rgb(fg, bg, 0.5);
    }
    let bg = if selected {
        Some(selection_bg)
    } else if bg != default_bg {
        Some(bg)
    } else {
        None
    };
    (fg, bg)
}

/// スナップショットをcanvasへ描く（背景→文字→カーソル枠→IME変換中）。
fn paint_terminal_snapshot(
    snapshot: &TermSnapshot,
    bounds: Bounds<Pixels>,
    shaped_cache: &Rc<std::cell::RefCell<HashMap<u64, gpui::ShapedLine>>>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let origin_x = f32::from(bounds.origin.x);
    let origin_y = f32::from(bounds.origin.y);
    let shape = |text: &str,
                 fg: u32,
                 bold: bool,
                 italic: bool,
                 underline: bool,
                 strikethrough: bool,
                 window: &mut gpui::Window|
     -> gpui::ShapedLine {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        fg.hash(&mut hasher);
        (bold, italic, underline, strikethrough).hash(&mut hasher);
        snapshot.font_size.to_bits().hash(&mut hasher);
        let key = hasher.finish();
        if let Some(shaped) = shaped_cache.borrow().get(&key) {
            return shaped.clone();
        }
        let mut font = editor_font();
        if bold {
            font.weight = FontWeight::BOLD;
        }
        if italic {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: rgb(fg).into(),
            background_color: None,
            underline: underline.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(rgb(fg).into()),
                wavy: false,
            }),
            strikethrough: strikethrough.then(|| gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: Some(rgb(fg).into()),
            }),
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(text.to_string()),
            px(snapshot.font_size),
            &[run],
            None,
        );
        let mut cache = shaped_cache.borrow_mut();
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(key, shaped.clone());
        shaped
    };

    for (view_row, runs) in snapshot.rows.iter().enumerate() {
        let y = origin_y + view_row as f32 * snapshot.cell_h;
        if y > origin_y + f32::from(bounds.size.height) {
            break;
        }
        // 背景（選択・色付きセル・ブロックカーソル）
        for run in runs {
            if let Some(bg) = run.bg {
                let width = run.width as f32 * snapshot.cell_w;
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(origin_x + run.col as f32 * snapshot.cell_w), px(y)),
                        size(px(width), px(snapshot.cell_h)),
                    ),
                    rgb(bg),
                ));
            }
        }
        // 文字
        for run in runs {
            if run.text.trim().is_empty() {
                continue;
            }
            let shaped = shape(
                &run.text,
                run.fg,
                run.bold,
                run.italic,
                run.underline,
                run.strikethrough,
                window,
            );
            let _ = shaped.paint(
                point(px(origin_x + run.col as f32 * snapshot.cell_w), px(y)),
                px(snapshot.cell_h),
                window,
                cx,
            );
        }
    }

    // 非フォーカス時のカーソル枠
    if let Some((col, row, _)) = snapshot.cursor {
        window.paint_quad(gpui::quad(
            Bounds::new(
                point(
                    px(origin_x + col as f32 * snapshot.cell_w),
                    px(origin_y + row as f32 * snapshot.cell_h),
                ),
                size(px(snapshot.cell_w), px(snapshot.cell_h)),
            ),
            px(0.0),
            gpui::rgba(0x00000000),
            px(1.0),
            rgb(snapshot.accent),
            gpui::BorderStyle::default(),
        ));
    }

    // IME変換中文字列（カーソル位置に下線付きで重ねる）
    if let Some((col, row, text)) = &snapshot.marked {
        let x = origin_x + *col as f32 * snapshot.cell_w;
        let y = origin_y + *row as f32 * snapshot.cell_h;
        let width = sagamicode_core::width::display_width(text) as f32 * snapshot.cell_w;
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x), px(y)), size(px(width), px(snapshot.cell_h))),
            rgb(snapshot.selection_bg),
        ));
        let shaped = shape(text, snapshot.default_fg, false, false, true, false, window);
        let _ = shaped.paint(point(px(x), px(y)), px(snapshot.cell_h), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn key_event(key: &str, ctrl: bool, alt: bool, shift: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers {
                    control: ctrl,
                    alt,
                    shift,
                    platform: false,
                    function: false,
                },
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
        }
    }

    #[test]
    fn encode_special_keys() {
        assert_eq!(
            encode_key(&key_event("enter", false, false, false), false),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("backspace", false, false, false), false),
            Some(vec![0x7f])
        );
        assert_eq!(
            encode_key(&key_event("tab", false, false, true), false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("escape", false, false, false), false),
            Some(vec![0x1b])
        );
        assert_eq!(
            encode_key(&key_event("delete", false, false, false), false),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("pageup", false, false, false), false),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("f1", false, false, false), false),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("f5", false, false, false), false),
            Some(b"\x1b[15~".to_vec())
        );
    }

    #[test]
    fn encode_arrows_and_app_cursor() {
        assert_eq!(
            encode_key(&key_event("up", false, false, false), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("up", false, false, false), true),
            Some(b"\x1bOA".to_vec())
        );
        // 修飾付きはapplication cursor keysでもCSI形式
        assert_eq!(
            encode_key(&key_event("left", true, false, false), true),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("right", false, true, false), false),
            Some(b"\x1b[1;3C".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("home", false, false, false), true),
            Some(b"\x1bOH".to_vec())
        );
    }

    #[test]
    fn encode_ctrl_and_alt() {
        assert_eq!(
            encode_key(&key_event("c", true, false, false), false),
            Some(vec![0x03])
        );
        assert_eq!(
            encode_key(&key_event("d", true, false, false), false),
            Some(vec![0x04])
        );
        assert_eq!(
            encode_key(&key_event("z", true, false, false), false),
            Some(vec![0x1a])
        );
        assert_eq!(
            encode_key(&key_event("[", true, false, false), false),
            Some(vec![0x1b])
        );
        assert_eq!(
            encode_key(&key_event("b", false, true, false), false),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("b", false, true, true), false),
            Some(b"\x1bB".to_vec())
        );
        // 通常の文字はIME経由なのでここでは扱わない
        assert_eq!(
            encode_key(&key_event("a", false, false, false), false),
            None
        );
        assert_eq!(encode_key(&key_event("a", false, false, true), false), None);
    }

    #[test]
    fn resolve_colors() {
        assert_eq!(
            resolve_color(TermColor::Default, 0x112233, true, false),
            0x112233
        );
        assert_eq!(
            resolve_color(TermColor::Rgb(1, 2, 3), 0, true, false),
            0x010203
        );
        // 太字の赤（1）は明るい赤（9）になる
        assert_eq!(
            resolve_color(TermColor::Indexed(1), 0, true, true),
            BASE16_DARK[9]
        );
        assert_eq!(
            resolve_color(TermColor::Indexed(1), 0, true, false),
            BASE16_DARK[1]
        );
        // 256色はxtermパレット
        assert_eq!(
            resolve_color(TermColor::Indexed(196), 0, true, false),
            0xff0000
        );
    }
}

impl NoteApp {
    /// カーソルの表示位置（列, 表示行）。スクロールバック表示中は
    /// 表示範囲の下端に寄せる（IME候補ウィンドウ位置用）。
    pub(crate) fn terminal_cursor_cell(&self) -> Option<(usize, usize)> {
        let session = self.terminal.session()?;
        let (col, row) = session.term.cursor();
        let view_row = (row + session.scroll_offset).min(session.term.rows().saturating_sub(1));
        Some((col, view_row))
    }
}
