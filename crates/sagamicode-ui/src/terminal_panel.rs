//! ターミナルパネル（下部パネル、Ctrl+` で開閉）。
//!
//! PTY＋ANSI/VTエミュレーションは `sagamicode-terminal` クレートが持ち、
//! ここはその描画（canvasへセル格子を直接描く）・キー入力のエンコード・
//! マウス選択・スクロールバック表示・複数セッションのタブ管理を行う。
//!
//! 出力は別スレッドから届くため、セッションがある間だけティッカーで
//! ポーリングし、1回に処理する量はバイト数と時間の両方で制限する
//! （`yes` 等の大量出力でUIが固まったり、未処理バッファが際限なく
//! 膨らんだりしないように）。入力（特に貼り付け）もパネル側キューへ
//! 積んで小分けに渡す。PTY書き込みはクレート側の非同期キュー経由で
//! ブロックせず、満杯時は `WouldBlock` で返るので後で再送する。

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
    Attrs, Cell as TermCell, Color as TermColor, CursorShape, MouseButton as TermMouseButton,
    MouseEvent as TermMouseEvent, MouseMode, PtyConfig, PtySession, Terminal,
    UnderlineStyle as TermUnderlineStyle,
};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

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
/// 1回のポーリングでTerminalへ流し込む上限（バイト、全セッション合計）。
const FEED_BUDGET: usize = 512 * 1024;
/// Terminalへ流し込む時間予算。バイト数だけでは遅いマシンで
/// 1フレームを食い潰すため、こちらでも打ち切る。
const FEED_TIME_BUDGET: Duration = Duration::from_millis(6);
/// 未処理出力バッファの上限（バイト／セッション）。出力チャネルは
/// 上限付きで子へ背圧がかかるため、通常は取り出しを止めて待つ。
/// この上限を超えた場合だけ古い分を捨て、モード切替シーケンスを
/// 拾って再生する（後述）。
const PENDING_CAP: usize = 2 * 1024 * 1024;
/// 1回のポーリングでチャネルから取り出す上限（バイト、全セッション合計）。
const DRAIN_BUDGET: usize = 1024 * 1024;
/// セッション数の上限（タブ帯の溢れ・メモリ・ポーリングコスト対策）。
const MAX_SESSIONS: usize = 8;
/// 入力キューの上限（バイト／セッション）。
const INPUT_QUEUE_CAP: usize = 1024 * 1024;
/// 1回のPTY書き込みチャンク（バイト）。
const INPUT_CHUNK: usize = 8 * 1024;
/// 1回のポーリングで書き込む入力の上限（バイト／セッション）。
const INPUT_BUDGET: usize = 32 * 1024;
/// 貼り付け1回の上限（バイト）。超えたら貼らずに知らせる。
const PASTE_CAP: usize = 512 * 1024;
/// プロセス終了を検知してから、末尾出力が届くのを待つ猶予。
/// WindowsのConPTYは子終了後も出力パイプがすぐEOFにならないため、
/// チャネルが空でもこの間は「終了」表示を出さない。
const EXIT_DRAIN_GRACE: Duration = Duration::from_millis(200);
/// PTYリサイズ通知のデバウンス（ドラッグ中の通知嵐対策）。
const PTY_RESIZE_DEBOUNCE: Duration = Duration::from_millis(60);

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
    /// 未処理の出力（予算ずつTerminalへ流す）。
    pending: VecDeque<Vec<u8>>,
    /// 先頭チャンクの読み取り済みオフセット（drainのmemmove回避）。
    pending_offset: usize,
    pending_bytes: usize,
    /// 未送信の入力（貼り付け等の小分け書き込み用）。
    input_queue: VecDeque<Vec<u8>>,
    input_offset: usize,
    input_bytes: usize,
    /// プロセス終了＋末尾出力の排出が済んだか（表示上の終了）。
    exited: bool,
    /// プロセス自体の終了を検知したか（排出待ち含む）。
    process_exited: bool,
    exit_code: Option<i32>,
    /// 終了検知時刻（末尾出力の猶予判定用）。
    exit_detected_at: Option<Instant>,
    /// 最後に出力を受け取った時刻。
    last_output_at: Option<Instant>,
    /// try_waitがエラーを返し続けている回数。
    wait_error_count: u32,
    /// 出力チャネルが閉じたがプロセスは生きている（通知済みか）。
    output_closed: bool,
    /// 直前に見た代替画面状態（切替検知で選択・スクロールを捨てる）。
    was_alt_screen: bool,
    /// 直前に見たOSCタイトル（タブ表示の更新判定用）。
    last_title: Option<String>,
    /// 未確認のベル（非アクティブ／パネル閉時にタブへ出す）。
    bell: bool,
    /// ベルのフラッシュ表示期限（アクティブ時）。
    bell_flash_until: Option<Instant>,
    /// マウスレポートで押下中として報告したボタンと最終セル。
    reported_button: Option<MouseButton>,
    reported_cell: (usize, usize),
    /// AnyEventモードで最後に報告したホバーセル。
    hover_cell: Option<(usize, usize)>,
    /// 同期出力（?2026）が始まった時刻（再描画遅延の上限判定）。
    sync_output_since: Option<Instant>,
    /// PTYへ未通知のリサイズ（デバウンス中）。
    pending_pty_size: Option<(u16, u16)>,
    resize_changed_at: Option<Instant>,
    /// 出力を捨てたことを知らせたか（ステータス連投防止）。
    drop_notified: bool,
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

/// 確認待ちの操作（実行中セッションのクローズ／再起動）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalConfirm {
    Close(u64),
    Restart(u64),
}

/// 確認待ちの貼り付け（bracketed pasteでない複数行）。
struct PendingPaste {
    session_id: u64,
    /// 送信するバイト列（改行変換済み）。
    bytes: Vec<u8>,
    /// 確認バーに出すプレビュー（制御文字を除去済み、最大3行）。
    preview: String,
    lines: usize,
}

/// パネル高さのドラッグリサイズ状態。
pub(crate) struct TerminalHeightDrag {
    start_y: f32,
    start_height: f32,
}

/// 描画スナップショットのキャッシュ（キー, スナップショット）。
type SnapshotCache = Rc<std::cell::RefCell<Option<(u64, Rc<TermSnapshot>)>>>;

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
    /// ティッカーの世代（死んだティッカーの再起動と二重起動防止）。
    ticker_generation: u64,
    /// ティッカーの最終生存確認時刻。
    ticker_heartbeat: Option<Instant>,
    /// ホイールの端数（ピクセルデルタの蓄積）。
    wheel_frac: f32,
    /// ドラッグ選択中のマウス位置（ウィンドウ座標px）。
    /// 端で止めたまま自動スクロールさせるために保持する。
    selection_drag_pos: Option<(f32, f32)>,
    /// 選択自動スクロールの端数（行）と前回適用時刻。
    selection_autoscroll_frac: f32,
    selection_autoscroll_at: Option<Instant>,
    /// 確認待ちの貼り付け。
    pending_paste: Option<PendingPaste>,
    /// 確認待ちのクローズ／再起動。
    confirm: Option<TerminalConfirm>,
    /// 右クリックメニュー（グリッド内相対座標px、対象セッションID）。
    context_menu: Option<(f32, f32, u64)>,
    /// 最後に同期したグリッドサイズ（リサイズ走査の省略用）。
    last_synced_size: Option<(usize, usize)>,
    /// シェイプ済みランのキャッシュ（キー: テキスト＋スタイルのハッシュ）。
    shaped_cache: Rc<std::cell::RefCell<HashMap<u64, gpui::ShapedLine>>>,
    /// 描画スナップショットのキャッシュ（キー, スナップショット）。
    snapshot_cache: SnapshotCache,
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
            ticker_generation: 0,
            ticker_heartbeat: None,
            wheel_frac: 0.0,
            selection_drag_pos: None,
            selection_autoscroll_frac: 0.0,
            selection_autoscroll_at: None,
            pending_paste: None,
            confirm: None,
            context_menu: None,
            last_synced_size: None,
            shaped_cache: Rc::new(std::cell::RefCell::new(HashMap::new())),
            snapshot_cache: Rc::new(std::cell::RefCell::new(None)),
        }
    }
}

impl TerminalPanelState {
    /// アクティブセッションが代替画面か（scrollbar側のドラッグ遮断用）。
    pub(crate) fn active_is_alt_screen(&self) -> bool {
        self.session().is_some_and(|s| s.term.is_alt_screen())
    }

    fn session(&self) -> Option<&TermSession> {
        self.sessions.get(self.active)
    }

    fn session_mut(&mut self) -> Option<&mut TermSession> {
        let index = self.active.min(self.sessions.len().saturating_sub(1));
        self.sessions.get_mut(index)
    }
}

impl TermSession {
    /// 実際に表示するスクロール遡り量。代替画面では主画面の
    /// スクロールバックを絶対に見せない（スクロールバー側で
    /// 値が書き換わっていてもここで遮断する）。
    fn effective_scroll_offset(&self) -> usize {
        if self.term.is_alt_screen() {
            0
        } else {
            self.scroll_offset.min(self.term.scrollback_len())
        }
    }

    /// 表示範囲の先頭絶対行。代替画面は代替グリッドだけを指す。
    fn view_start_line(&self) -> usize {
        if self.term.is_alt_screen() {
            self.term.scrollback_len()
        } else {
            self.term
                .total_rows()
                .saturating_sub(self.term.rows())
                .saturating_sub(self.effective_scroll_offset())
        }
    }

    fn is_running(&self) -> bool {
        !self.exited && !self.process_exited && self.pty.is_some()
    }

    /// 入力をキューへ積む。戻り値は積めたバイト数（上限超過分は捨てる）。
    fn queue_input(&mut self, bytes: &[u8]) -> usize {
        let room = INPUT_QUEUE_CAP.saturating_sub(self.input_bytes);
        let take = bytes.len().min(room);
        if take > 0 {
            self.input_queue.push_back(bytes[..take].to_vec());
            self.input_bytes += take;
        }
        take
    }

    /// キュー先頭へ割り込ませる（DSR応答・フォーカスレポート用。
    /// 貼り付けの後ろに並ぶと応答が遅れてアプリが待つため）。
    fn queue_input_front(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || self.input_bytes + bytes.len() > INPUT_QUEUE_CAP {
            return;
        }
        if self.input_offset > 0 {
            let rest = self
                .input_queue
                .front()
                .map(|chunk| chunk[self.input_offset.min(chunk.len())..].to_vec());
            if let Some(rest) = rest {
                self.input_queue.pop_front();
                self.input_offset = 0;
                if !rest.is_empty() {
                    self.input_queue.push_front(rest);
                }
            }
        }
        self.input_queue.push_front(bytes.to_vec());
        self.input_bytes += bytes.len();
    }

    fn clear_input_queue(&mut self) {
        self.input_queue.clear();
        self.input_offset = 0;
        self.input_bytes = 0;
    }

    /// 入力キューを予算分だけPTYへ書き込む。書けたバイト数を返す。
    /// 書き込みエラー時はキューを捨てる（死んだPTYへ積み続けない）。
    fn flush_input(&mut self, budget: usize) -> usize {
        // クレート側キューへ溜め込みすぎない。パネル側に残しておけば
        // Ctrl+Cで未送信の貼り付けを破棄できる
        if self
            .pty
            .as_ref()
            .is_some_and(|pty| pty.pending_write_bytes() > 64 * 1024)
        {
            return 0;
        }
        let mut written = 0usize;
        while written < budget {
            let Some(chunk) = self.input_queue.front() else {
                break;
            };
            let available = chunk.len().saturating_sub(self.input_offset);
            if available == 0 {
                self.input_queue.pop_front();
                self.input_offset = 0;
                continue;
            }
            let take = available.min(INPUT_CHUNK).min(budget - written);
            let part: Vec<u8> = chunk[self.input_offset..self.input_offset + take].to_vec();
            let result = match &self.pty {
                Some(pty) => pty.write(&part),
                None => {
                    self.clear_input_queue();
                    return written;
                }
            };
            if let Err(error) = result {
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    // クレート側キュー満杯。データは入っていないので
                    // パネル側キューに残して次回再送する
                    return written;
                }
                self.clear_input_queue();
                return written;
            }
            written += take;
            self.input_bytes -= take;
            self.input_offset += take;
            if self.input_offset >= self.input_queue.front().map_or(0, |c| c.len()) {
                self.input_queue.pop_front();
                self.input_offset = 0;
            }
        }
        written
    }

    /// デバウンス中のPTYリサイズを即時通知する。
    fn flush_pty_resize(&mut self) {
        if let Some((cols, rows)) = self.pending_pty_size.take() {
            self.resize_changed_at = None;
            if let Some(pty) = &mut self.pty {
                let _ = pty.resize(cols, rows);
            }
        }
    }
}

/// シェル選択の解決結果（コマンド・引数・表示名）。
struct ShellChoice {
    command: OsString,
    args: Vec<OsString>,
    label: String,
}

/// PATHから実行ファイルを探す。
/// 相対パスのエントリは無視する（作業ディレクトリ依存で
/// プロジェクト内の同名実行ファイルを拾わないため）。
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
/// Unixの自動は $SHELL か /bin/sh。bash/zsh/fish 指定も受け付ける。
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
        // bash/zsh/fish 指定があれば PATH から解決し、無ければ自動に戻す
        let command = match pref {
            "bash" | "zsh" | "fish" => find_in_path(pref)
                .map(|path| path.into_os_string())
                .unwrap_or_else(sagamicode_terminal::default_shell),
            _ => sagamicode_terminal::default_shell(),
        };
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

/// 捨てた出力の末尾でパーサがどの状態にいたか（再同期用）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DropState {
    Ground,
    Escape,
    Csi,
    Osc,
    StringSeq,
    Charset,
    Utf8,
}

/// 捨てた出力から拾った、残りの出力の解釈に必要な状態。
struct ModeReplay {
    bytes: Vec<u8>,
    bell: bool,
    state: DropState,
}

/// 大量出力で古い分を捨てるとき、捨てた範囲にあったモード切替
/// （代替画面・bracketed paste・マウス・フォーカス・カーソルキー・
/// カーソル表示・自動折り返し等）とSGR・スクロール領域・タイトル・
/// 最後のカーソル位置だけを拾って再生用バイト列にする。
/// これがないと「代替画面に入るシーケンスだけ捨てて中身が主画面に
/// 流れる」「bracketed pasteが切れたまま」等の不整合が残る。
fn extract_mode_replay(dropped: &[u8]) -> ModeReplay {
    let mut private_modes: Vec<(u32, bool, usize)> = Vec::new();
    let mut insert_mode: Option<bool> = None;
    let mut keypad_app: Option<bool> = None;
    let mut sgr: Option<Vec<u8>> = None;
    let mut scroll_region: Option<Vec<u8>> = None;
    let mut cursor_pos: Option<Vec<u8>> = None;
    let mut charset: Vec<Vec<u8>> = Vec::new();
    let mut title: Option<Vec<u8>> = None;
    let mut reset = false;
    let mut bell = false;
    let mut seq = 0usize;
    let mut state = DropState::Ground;
    let mut i = 0usize;
    // 現在のシーケンス（CSI/OSC）の開始位置
    let mut seq_start = 0usize;
    while i < dropped.len() {
        let byte = dropped[i];
        match state {
            DropState::Ground => match byte {
                0x1b => state = DropState::Escape,
                0x07 => bell = true,
                0xc2..=0xf7 => state = DropState::Utf8,
                _ => {}
            },
            DropState::Utf8 => {
                if !(0x80..=0xbf).contains(&byte) {
                    state = DropState::Ground;
                    continue;
                }
                if dropped
                    .get(i + 1)
                    .is_none_or(|next| !(0x80..=0xbf).contains(next))
                {
                    state = DropState::Ground;
                }
            }
            DropState::Escape => match byte {
                b'[' => {
                    seq_start = i - 1;
                    state = DropState::Csi;
                }
                b']' => {
                    seq_start = i - 1;
                    state = DropState::Osc;
                }
                b'P' | b'X' | b'^' | b'_' => state = DropState::StringSeq,
                b'(' | b')' | b'*' | b'+' => state = DropState::Charset,
                b'=' => {
                    keypad_app = Some(true);
                    state = DropState::Ground;
                }
                b'>' => {
                    keypad_app = Some(false);
                    state = DropState::Ground;
                }
                b'c' => {
                    private_modes.clear();
                    insert_mode = None;
                    keypad_app = None;
                    sgr = None;
                    scroll_region = None;
                    cursor_pos = None;
                    charset.clear();
                    reset = true;
                    state = DropState::Ground;
                }
                _ => state = DropState::Ground,
            },
            DropState::Charset => {
                let designator = dropped[i - 1];
                charset.retain(|e: &Vec<u8>| e.get(1) != Some(&designator));
                charset.push(vec![0x1b, designator, byte]);
                state = DropState::Ground;
            }
            DropState::Csi => {
                if (0x40..=0x7e).contains(&byte) {
                    let params = &dropped[seq_start + 2..i];
                    seq += 1;
                    match byte {
                        b'h' | b'l' if params.first() == Some(&b'?') => {
                            let on = byte == b'h';
                            for part in params[1..].split(|b| *b == b';') {
                                if let Ok(mode) =
                                    std::str::from_utf8(part).unwrap_or("").parse::<u32>()
                                    && matches!(
                                        mode,
                                        1 | 6
                                            | 7
                                            | 25
                                            | 47
                                            | 1000
                                            | 1002
                                            | 1003
                                            | 1004
                                            | 1006
                                            | 1047
                                            | 1049
                                            | 2004
                                    )
                                {
                                    private_modes.retain(|(m, _, _)| *m != mode);
                                    private_modes.push((mode, on, seq));
                                }
                            }
                        }
                        b'h' | b'l' if params == b"4" => {
                            insert_mode = Some(byte == b'h');
                        }
                        b'm' => sgr = Some(dropped[seq_start..=i].to_vec()),
                        b'r' => scroll_region = Some(dropped[seq_start..=i].to_vec()),
                        b'H' | b'f' => cursor_pos = Some(dropped[seq_start..=i].to_vec()),
                        _ => {}
                    }
                    state = DropState::Ground;
                }
            }
            DropState::Osc | DropState::StringSeq => {
                if byte == 0x07 {
                    if state == DropState::Osc {
                        let body = &dropped[seq_start + 2..i];
                        if (body.starts_with(b"0;")
                            || body.starts_with(b"1;")
                            || body.starts_with(b"2;"))
                            && body.len() <= 512
                        {
                            title = Some(dropped[seq_start..=i].to_vec());
                        }
                    }
                    state = DropState::Ground;
                } else if byte == 0x1b {
                    if dropped.get(i + 1) == Some(&b'\\') {
                        if state == DropState::Osc {
                            let body = &dropped[seq_start + 2..i];
                            if (body.starts_with(b"0;")
                                || body.starts_with(b"1;")
                                || body.starts_with(b"2;"))
                                && body.len() <= 512
                            {
                                title = Some(dropped[seq_start..=i + 1].to_vec());
                            }
                        }
                        i += 1;
                        state = DropState::Ground;
                    } else {
                        state = DropState::Escape;
                    }
                }
            }
        }
        i += 1;
    }

    let mut bytes = Vec::new();
    if reset {
        bytes.extend_from_slice(b"\x1bc");
    }
    private_modes.sort_by_key(|(_, _, order)| *order);
    for (mode, on, _) in private_modes {
        bytes.extend_from_slice(format!("\x1b[?{}{}", mode, if on { 'h' } else { 'l' }).as_bytes());
    }
    if let Some(on) = insert_mode {
        bytes.extend_from_slice(if on { b"\x1b[4h" } else { b"\x1b[4l" });
    }
    if let Some(on) = keypad_app {
        bytes.extend_from_slice(if on { b"\x1b=" } else { b"\x1b>" });
    }
    for entry in charset {
        bytes.extend_from_slice(&entry);
    }
    if let Some(region) = scroll_region {
        bytes.extend_from_slice(&region);
    }
    if let Some(sgr) = sgr {
        bytes.extend_from_slice(&sgr);
    }
    if let Some(pos) = cursor_pos {
        bytes.extend_from_slice(&pos);
    }
    if let Some(title) = title {
        bytes.extend_from_slice(&title);
    }
    ModeReplay { bytes, bell, state }
}

/// 捨てた範囲の末尾でシーケンス／UTF-8が切れていた場合、残りの
/// 先頭にある「シーケンスの残骸」を何バイト飛ばすべきか。
fn resync_skip(state: DropState, next: &[u8]) -> usize {
    match state {
        DropState::Ground => 0,
        DropState::Utf8 => next
            .iter()
            .take_while(|b| (0x80..=0xbf).contains(*b))
            .count(),
        DropState::Escape => match next.first() {
            Some(b'(' | b')' | b'*' | b'+') => next.len().min(2),
            Some(_) => 1,
            None => 0,
        },
        DropState::Charset => next.len().min(1),
        DropState::Csi => next
            .iter()
            .position(|b| (0x40..=0x7e).contains(b))
            .map_or(next.len(), |pos| pos + 1),
        DropState::Osc | DropState::StringSeq => {
            let mut i = 0;
            while i < next.len() {
                match next[i] {
                    0x07 => return i + 1,
                    0x1b if next.get(i + 1) == Some(&b'\\') => return i + 2,
                    _ => i += 1,
                }
            }
            next.len()
        }
    }
}

/// 起動結果からセッションを作る（新規・再起動共通）。
#[allow(clippy::too_many_arguments)]
fn make_session(
    id: u64,
    number: usize,
    label: String,
    cols: usize,
    rows: usize,
    pty: Option<PtySession>,
    rx: Option<Receiver<Vec<u8>>>,
    spawn_error: Option<String>,
    cwd: Option<PathBuf>,
) -> TermSession {
    TermSession {
        id,
        number,
        label,
        term: Terminal::new(cols, rows),
        pty,
        rx,
        pending: VecDeque::new(),
        pending_offset: 0,
        pending_bytes: 0,
        input_queue: VecDeque::new(),
        input_offset: 0,
        input_bytes: 0,
        exited: spawn_error.is_some(),
        process_exited: spawn_error.is_some(),
        exit_code: None,
        exit_detected_at: None,
        last_output_at: None,
        wait_error_count: 0,
        output_closed: false,
        was_alt_screen: false,
        last_title: None,
        bell: false,
        bell_flash_until: None,
        reported_button: None,
        reported_cell: (0, 0),
        hover_cell: None,
        sync_output_since: None,
        pending_pty_size: None,
        resize_changed_at: None,
        drop_notified: false,
        spawn_error,
        cwd,
        scroll_offset: 0,
        selection: None,
        selecting: false,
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
    /// プロジェクトルート（エクスプローラーのルート、未設定なら
    /// 保存済みルート）→ 現在ファイルのフォルダ → ホーム。
    /// エクスプローラーを開いていない起動直後は root が未設定でも、
    /// 保存済みルートがあればプロジェクト外ファイルのフォルダにはしない。
    fn terminal_cwd(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        let home = std::env::var_os("USERPROFILE");
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME");
        choose_terminal_cwd(
            self.explorer.root.as_deref(),
            &self.config.explorer_root,
            self.tab().path.as_deref().and_then(|p| p.parent()),
            home.map(PathBuf::from),
        )
    }

    /// セッションを1つ起動して追加する（失敗してもタブは作り、
    /// エラー表示＋再起動できるようにする）。
    fn spawn_terminal_session(&mut self, cx: &mut Context<Self>) {
        if self.terminal.sessions.len() >= MAX_SESSIONS {
            self.status = tf(
                "terminal.session_limit",
                &[("max", &MAX_SESSIONS.to_string())],
            );
            return;
        }
        // タブが切り替わるので変換中文字列・メニュー・確認は持ち越さない
        self.clear_terminal_transient();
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
        self.terminal.sessions.push(make_session(
            id,
            number,
            shell.label,
            cols,
            rows,
            pty,
            rx,
            spawn_error,
            cwd,
        ));
        self.terminal.active = self.terminal.sessions.len() - 1;
        self.terminal.last_synced_size = Some((cols, rows));
        self.ensure_terminal_ticker(cx);
    }

    /// IME変換中・メニュー・確認待ちなど、タブやフォーカスを跨いで
    /// 持ち越してはいけない一時状態を捨てる。
    fn clear_terminal_transient(&mut self) {
        self.terminal.marked = None;
        self.marked_utf16 = None;
        self.terminal.context_menu = None;
        self.terminal.pending_paste = None;
        self.terminal.confirm = None;
        self.terminal.wheel_frac = 0.0;
        self.terminal.selection_drag_pos = None;
        self.terminal.selection_autoscroll_frac = 0.0;
        self.terminal.selection_autoscroll_at = None;
    }

    /// フォーカスレポート（?1004）を有効化したアプリへ通知する。
    fn send_focus_report(&mut self, index: usize, focused: bool) {
        if let Some(session) = self.terminal.sessions.get_mut(index)
            && session.is_running()
            && let Some(seq) = session.term.encode_focus_event(focused)
        {
            session.queue_input_front(&seq);
            session.flush_input(INPUT_CHUNK);
        }
    }

    /// タブを切り替える（IME持ち越し防止・ベル消去・遅延リサイズ適用）。
    fn activate_terminal_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.terminal.sessions.len() {
            return;
        }
        let previous = self.terminal.active;
        if previous != index {
            self.send_focus_report(previous, false);
        }
        self.clear_terminal_transient();
        self.terminal.active = index;
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        if let Some(session) = self.terminal.sessions.get_mut(index) {
            session.bell = false;
        }
        // 非アクティブ中に遅延したリサイズをここで適用する
        self.sync_terminal_size();
        if previous != index {
            self.send_focus_report(index, true);
        }
        self.ensure_terminal_ticker(cx);
    }

    /// 実行中セッションがあるか（アプリ終了確認用にmain側からも使う）。
    pub(crate) fn any_terminal_running(&self) -> bool {
        self.terminal.sessions.iter().any(|s| s.is_running())
    }

    /// 終了確認が要るセッションがあるか（実行中＋末尾出力排出待ち）。
    /// アプリ終了時の確認はmain側でこの判定を使うこと。
    pub(crate) fn any_terminal_unfinished(&self) -> bool {
        self.terminal
            .sessions
            .iter()
            .any(|s| s.is_running() || (s.process_exited && !s.exited))
    }

    /// パネルの開閉（Ctrl+`・表示メニュー・ボタン・コマンドパレット共通）。
    pub(crate) fn toggle_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.open && !self.terminal.closing {
            // 閉じる（アニメーションが終わるまで表示を残す）
            if self.target == FocusTarget::Terminal {
                self.send_focus_report(self.terminal.active, false);
                self.target = FocusTarget::Editor;
            }
            self.clear_terminal_transient();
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
        let was_terminal = self.target == FocusTarget::Terminal;
        if !was_terminal {
            // 他の入力欄の変換中状態を持ち込むと、on_key の
            // marked ガードで矢印・コピー等が全部止まってしまう
            self.marked_utf16 = None;
            self.terminal.marked = None;
        }
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        if let Some(session) = self.terminal.session_mut() {
            session.bell = false;
        }
        if !was_terminal && !spawned {
            self.send_focus_report(self.terminal.active, true);
        }
        // ティッカーが死んでいたらここで復活させる
        self.ensure_terminal_ticker(cx);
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

    /// タブの×ボタン。実行中なら確認を挟む（前景プロセスの有無は
    /// クレートAPIがないため、シェルが生きていれば確認する安全側）。
    fn request_close_terminal_session(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self.terminal.sessions.get(index) else {
            return;
        };
        if session.is_running() || (session.process_exited && !session.exited) {
            self.terminal.confirm = Some(TerminalConfirm::Close(session.id));
            self.terminal.marked = None;
            self.marked_utf16 = None;
            self.terminal.pending_paste = None;
            self.terminal.context_menu = None;
            return;
        }
        self.close_terminal_session(index, cx);
    }

    /// 再起動ボタン。実行中なら確認を挟む。
    fn request_restart_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.terminal.session() else {
            return;
        };
        if session.is_running() || (session.process_exited && !session.exited) {
            self.terminal.confirm = Some(TerminalConfirm::Restart(session.id));
            self.terminal.marked = None;
            self.marked_utf16 = None;
            self.terminal.pending_paste = None;
            self.terminal.context_menu = None;
            return;
        }
        self.restart_terminal(cx);
    }

    /// 確認バーの決定（Enter／ボタン共通）。
    fn resolve_terminal_confirm(&mut self, accept: bool, cx: &mut Context<Self>) {
        let Some(confirm) = self.terminal.confirm.take() else {
            return;
        };
        if !accept {
            return;
        }
        match confirm {
            TerminalConfirm::Close(id) => {
                if let Some(index) = self.terminal.sessions.iter().position(|s| s.id == id) {
                    self.close_terminal_session(index, cx);
                }
            }
            TerminalConfirm::Restart(id) => {
                if let Some(index) = self.terminal.sessions.iter().position(|s| s.id == id) {
                    self.terminal.active = index;
                    self.restart_terminal(cx);
                }
            }
        }
    }

    /// セッションを閉じる（子プロセスも終了させる）。
    /// 最後の1つを閉じたらパネルも閉じる。
    fn close_terminal_session(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.terminal.sessions.len() {
            return;
        }
        self.clear_terminal_transient();
        let mut session = self.terminal.sessions.remove(index);
        session.clear_input_queue();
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
        if let Some(session) = self.terminal.session_mut() {
            session.bell = false;
        }
        self.sync_terminal_size();
    }

    /// アクティブセッションを再起動する（同じタブ位置・作業ディレクトリで、
    /// シェルは現在の設定で解決し直す）。
    pub(crate) fn restart_terminal(&mut self, cx: &mut Context<Self>) {
        self.clear_terminal_transient();
        let index = self.terminal.active;
        let Some(old) = self.terminal.sessions.get_mut(index) else {
            return;
        };
        old.clear_input_queue();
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
        self.terminal.sessions[index] = make_session(
            id,
            number,
            shell.label,
            cols,
            rows,
            pty,
            rx,
            spawn_error,
            cwd,
        );
        self.terminal.last_synced_size = Some((cols, rows));
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        self.ensure_terminal_ticker(cx);
    }

    /// 全セッションの子プロセスを終了させる（アプリ終了時）。
    pub(crate) fn kill_all_terminals(&mut self) {
        self.clear_terminal_transient();
        for session in &mut self.terminal.sessions {
            session.clear_input_queue();
            if let Some(pty) = &mut session.pty {
                pty.kill();
            }
        }
    }

    /// パネルサイズに合わせてアクティブセッションのグリッドを
    /// リサイズする（描画の冒頭で呼ぶ）。
    /// - サイズ不変なら即return（毎フレーム全セッション走査しない）
    /// - 非アクティブはタブ切替時まで遅延（ドラッグ中に全セッションの
    ///   スクロールバックをリサイズし直す嵐を避ける）
    /// - PTY通知はデバウンス（ドラッグ中のSIGWINCH嵐対策。
    ///   入力時とポーリングで確定させる）
    pub(crate) fn sync_terminal_size(&mut self) {
        if !self.terminal.open || self.terminal.closing || self.terminal.sessions.is_empty() {
            return;
        }
        let (cols, rows) = self.terminal_grid_size();
        let index = self.terminal.active.min(self.terminal.sessions.len() - 1);
        let session = &mut self.terminal.sessions[index];
        if session.term.cols() == cols && session.term.rows() == rows {
            self.terminal.last_synced_size = Some((cols, rows));
            return;
        }
        session.term.resize(cols, rows);
        session.scroll_offset = session.effective_scroll_offset();
        if session.selection.is_some_and(|(start, end)| {
            start.0 >= session.term.total_rows() || end.0 >= session.term.total_rows()
        }) {
            session.selection = None;
        }
        session.pending_pty_size = Some((cols as u16, rows as u16));
        session.resize_changed_at = Some(Instant::now());
        self.terminal.last_synced_size = Some((cols, rows));
    }

    /// 出力ポーリングのティッカー（セッションがある間だけ回る）。
    /// ハートビートが止まっていたら死んだものとして再起動する
    /// （世代番号で旧ティッカーは次回ループで自滅する）。
    fn ensure_terminal_ticker(&mut self, cx: &mut Context<Self>) {
        if self.terminal.sessions.is_empty() {
            return;
        }
        let heartbeat_fresh = self
            .terminal
            .ticker_heartbeat
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        if self.terminal.ticker_running && heartbeat_fresh {
            return;
        }
        self.terminal.ticker_running = true;
        self.terminal.ticker_generation += 1;
        let generation = self.terminal.ticker_generation;
        self.terminal.ticker_heartbeat = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            loop {
                // 状態に応じた間隔: 入力待ち・出力中は速く、
                // パネルが閉じている間や全終了後はゆっくり
                let interval_ms = this.update(cx, |this, _| {
                    if this.terminal.ticker_generation != generation {
                        return None;
                    }
                    this.terminal.ticker_heartbeat = Some(Instant::now());
                    let sessions = &this.terminal.sessions;
                    let open = this.terminal.open && !this.terminal.closing;
                    let interval = if open && sessions.iter().any(|s| s.selecting) {
                        16
                    } else if sessions.iter().any(|s| s.input_bytes > 0) {
                        if open { 8 } else { 50 }
                    } else if sessions.iter().any(|s| s.pending_bytes > 0) {
                        if open { 16 } else { 100 }
                    } else if sessions
                        .iter()
                        .any(|s| (s.process_exited && !s.exited) || s.bell_flash_until.is_some())
                    {
                        50
                    } else if sessions.iter().any(|s| !s.exited) {
                        if open { 33 } else { 250 }
                    } else {
                        500
                    };
                    Some(interval)
                });
                let Ok(Some(interval_ms)) = interval_ms else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(interval_ms))
                    .await;
                let alive = this.update(cx, |this, cx| this.poll_terminals(cx));
                if !matches!(alive, Ok(true)) {
                    // 世代が一致するときだけ停止フラグを下ろす
                    let _ = this.update(cx, |this, _| {
                        if this.terminal.ticker_generation == generation {
                            this.terminal.ticker_running = false;
                        }
                    });
                    break;
                }
            }
        })
        .detach();
    }

    /// 全セッションの出力を取り込み、Terminalへ流す。
    /// 戻り値はティッカーを続けるか。
    fn poll_terminals(&mut self, cx: &mut Context<Self>) -> bool {
        self.terminal.ticker_heartbeat = Some(Instant::now());
        if self.terminal.sessions.is_empty() {
            return false;
        }
        let panel_open = self.terminal.open && !self.terminal.closing;
        let terminal_focused = self.target == FocusTarget::Terminal;
        let palette = self.palette();
        let active_index = self.terminal.active.min(self.terminal.sessions.len() - 1);
        let mut visible_changed = false;
        let mut tab_changed = false;
        let mut status_message: Option<String> = None;
        let mut clipboard_text: Option<String> = None;
        let mut clear_wheel_and_menu = false;
        let mut clear_marked = false;
        let mut drain_budget = DRAIN_BUDGET;
        let mut feed_budget = FEED_BUDGET;
        let feed_deadline = Instant::now() + FEED_TIME_BUDGET;

        // アクティブを先に処理し、非アクティブで予算を食い潰さない
        let mut order: Vec<usize> = vec![active_index];
        order.extend((0..self.terminal.sessions.len()).filter(|i| *i != active_index));

        for index in order {
            let is_active = index == active_index;
            let session = &mut self.terminal.sessions[index];

            // デバウンス済みPTYリサイズの確定
            if session.pending_pty_size.is_some()
                && session
                    .resize_changed_at
                    .is_some_and(|at| at.elapsed() >= PTY_RESIZE_DEBOUNCE)
            {
                session.flush_pty_resize();
            }

            // 入力キューの送信（小分け。死んだプロセスへは送らない）
            if session.input_bytes > 0 {
                if session.process_exited {
                    session.clear_input_queue();
                } else {
                    let budget = if is_active {
                        INPUT_BUDGET
                    } else {
                        INPUT_BUDGET / 4
                    };
                    session.flush_input(budget);
                }
            }

            // ベルフラッシュの期限切れ
            if let Some(until) = session.bell_flash_until
                && until <= Instant::now()
            {
                session.bell_flash_until = None;
                if is_active {
                    visible_changed = true;
                }
            }

            // チャネルから取り出す（全体予算＋セッション別上限）。
            // チャネルは上限付きで子へ背圧がかかるため、溜まっている
            // ときは取り出さずに消化を優先する（捨てない）
            let drain_threshold = if !panel_open {
                PENDING_CAP / 8
            } else if is_active {
                PENDING_CAP
            } else {
                PENDING_CAP / 4
            };
            if session.rx.is_some() && drain_budget > 0 && session.pending_bytes < drain_threshold {
                let per_session = if is_active && panel_open {
                    512 * 1024
                } else {
                    128 * 1024
                };
                let room = drain_threshold - session.pending_bytes;
                let limit = per_session.min(room);
                let mut drained = 0usize;
                let rx = session.rx.as_ref().unwrap();
                loop {
                    if drained >= limit || drained >= drain_budget {
                        break;
                    }
                    match rx.try_recv() {
                        Ok(chunk) => {
                            drained += chunk.len();
                            session.pending_bytes += chunk.len();
                            session.pending.push_back(chunk);
                            session.last_output_at = Some(Instant::now());
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            session.rx = None;
                            break;
                        }
                    }
                }
                drain_budget = drain_budget.saturating_sub(drained);
            }

            // 溜まりすぎたら古い分を捨てる（メモリ爆発防止）。
            // ただしモード切替・SGR・タイトル等は拾って再生し、
            // 切れたシーケンスの残骸は先頭から飛ばす
            if session.pending_bytes > PENDING_CAP + 64 * 1024 {
                let mut dropped: Vec<u8> = Vec::new();
                while session.pending_bytes > PENDING_CAP {
                    let Some(chunk) = session.pending.pop_front() else {
                        break;
                    };
                    let offset = session.pending_offset.min(chunk.len());
                    session.pending_offset = 0;
                    session.pending_bytes -= chunk.len() - offset;
                    dropped.extend_from_slice(&chunk[offset..]);
                }
                if !dropped.is_empty() {
                    let replay = extract_mode_replay(&dropped);
                    // 残骸スキップ
                    let mut skip = {
                        let front: Vec<u8> = session
                            .pending
                            .front()
                            .map(|chunk| chunk[session.pending_offset.min(chunk.len())..].to_vec())
                            .unwrap_or_default();
                        resync_skip(replay.state, &front)
                    };
                    while skip > 0 {
                        let Some(chunk) = session.pending.front() else {
                            break;
                        };
                        let available = chunk.len() - session.pending_offset.min(chunk.len());
                        if skip < available {
                            session.pending_offset += skip;
                            session.pending_bytes -= skip;
                            skip = 0;
                        } else {
                            skip -= available;
                            session.pending_bytes -= available;
                            session.pending.pop_front();
                            session.pending_offset = 0;
                        }
                    }
                    if replay.bell {
                        if is_active && panel_open {
                            session.bell_flash_until =
                                Some(Instant::now() + Duration::from_millis(300));
                            visible_changed = true;
                        } else {
                            session.bell = true;
                            tab_changed = true;
                        }
                    }
                    if !replay.bytes.is_empty() {
                        session.pending_bytes += replay.bytes.len();
                        session.pending.push_front(replay.bytes);
                        session.pending_offset = 0;
                    }
                    if !session.drop_notified {
                        session.drop_notified = true;
                        status_message = Some(t("terminal.output_dropped").to_string());
                    }
                }
            } else if session.pending_bytes < PENDING_CAP / 2 {
                session.drop_notified = false;
            }

            // OSC 10/11 問い合わせへ答えられるよう既定色を伝える
            session.term.set_default_colors(
                Some((
                    (palette.text >> 16) as u8,
                    (palette.text >> 8) as u8,
                    palette.text as u8,
                )),
                Some((
                    (palette.panel >> 16) as u8,
                    (palette.panel >> 8) as u8,
                    palette.panel as u8,
                )),
            );

            // Terminalへ流す（全体のバイト＋時間予算、セッション別上限）
            if session.pending_bytes > 0 && feed_budget > 0 {
                let scrolled_before = session.term.total_scrolled();
                let scrollback_len_before = session.term.scrollback_len();
                let per_session_cap = if is_active && panel_open {
                    384 * 1024
                } else {
                    64 * 1024
                };
                let mut budget = feed_budget.min(per_session_cap);
                let mut fed_any = false;
                while budget > 0 && session.pending_bytes > 0 {
                    if fed_any && Instant::now() >= feed_deadline {
                        break;
                    }
                    let Some(chunk) = session.pending.front() else {
                        break;
                    };
                    let offset = session.pending_offset.min(chunk.len());
                    let available = chunk.len() - offset;
                    if available == 0 {
                        session.pending.pop_front();
                        session.pending_offset = 0;
                        continue;
                    }
                    let take = available.min(budget).min(32 * 1024);
                    let part: Vec<u8> = chunk[offset..offset + take].to_vec();
                    budget -= take;
                    feed_budget -= take;
                    session.pending_bytes -= take;
                    session.pending_offset += take;
                    if session.pending_offset >= chunk.len() {
                        session.pending.pop_front();
                        session.pending_offset = 0;
                    }
                    session.term.feed(&part);
                    fed_any = true;

                    // 代替画面の出入り: 選択・スクロールは画面を跨げない
                    let alt = session.term.is_alt_screen();
                    if alt != session.was_alt_screen {
                        session.was_alt_screen = alt;
                        session.scroll_offset = 0;
                        session.selection = None;
                        session.selecting = false;
                        session.reported_button = None;
                        session.hover_cell = None;
                        if is_active {
                            clear_wheel_and_menu = true;
                        }
                    }
                    // DSR等の応答は貼り付けより先に書き戻す
                    let responses = session.term.take_responses();
                    if !responses.is_empty() && !session.process_exited {
                        session.queue_input_front(&responses);
                        session.flush_input(INPUT_CHUNK);
                    }
                    if session.term.take_bell() {
                        if is_active && panel_open && terminal_focused {
                            session.bell_flash_until =
                                Some(Instant::now() + Duration::from_millis(300));
                            visible_changed = true;
                        } else if !is_active || !panel_open {
                            session.bell = true;
                            tab_changed = true;
                        } else {
                            session.bell_flash_until =
                                Some(Instant::now() + Duration::from_millis(300));
                            visible_changed = true;
                        }
                    }
                }
                if fed_any {
                    // タイトル変化はタブ表示へ
                    let title = session.term.title().map(|s| s.to_string());
                    if title != session.last_title {
                        session.last_title = title;
                        tab_changed = true;
                    }
                    // OSC 7 の作業ディレクトリは再起動時に使う
                    if let Some(cwd) = session.term.cwd().and_then(parse_osc7_cwd)
                        && cwd.is_dir()
                    {
                        session.cwd = Some(cwd);
                    }
                    // OSC 52 のクリップボード設定は、パネルが見えている
                    // ときだけ反映する（裏で勝手に書き換えない）
                    if let Some(text) = session.term.take_clipboard()
                        && panel_open
                        && text.len() <= 256 * 1024
                    {
                        clipboard_text = Some(text);
                        status_message = Some(t("terminal.clipboard_set").to_string());
                    }
                    let grew = session
                        .term
                        .total_scrolled()
                        .saturating_sub(scrolled_before) as usize;
                    let scrollback_len_after = session.term.scrollback_len();
                    if session.term.is_alt_screen() {
                        session.scroll_offset = 0;
                    } else if scrollback_len_after < scrollback_len_before {
                        // clear（ED3/RIS）でスクロールバックが消えた
                        session.scroll_offset = 0;
                        session.selection = None;
                    } else if grew > 0 {
                        if session.scroll_offset > 0 {
                            session.scroll_offset =
                                (session.scroll_offset + grew).min(scrollback_len_after);
                        }
                        let trimmed = grew - (scrollback_len_after - scrollback_len_before);
                        if trimmed > 0
                            && let Some((start, end)) = &mut session.selection
                        {
                            start.0 = start.0.saturating_sub(trimmed);
                            end.0 = end.0.saturating_sub(trimmed);
                        }
                    }
                    // 選択が現在の行範囲を外れたら捨てる
                    if session.selection.is_some_and(|(start, end)| {
                        start.0 >= session.term.total_rows() || end.0 >= session.term.total_rows()
                    }) {
                        session.selection = None;
                    }
                    if is_active {
                        // 同期出力（?2026）中は途中状態を描かず少し待つ。
                        // ただし100msを超えたら固まって見えないよう描く
                        if session.term.synchronized_output() {
                            let since = *session.sync_output_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= Duration::from_millis(100) {
                                visible_changed = true;
                            }
                        } else {
                            session.sync_output_since = None;
                            visible_changed = true;
                        }
                    }
                }
            }
            // 同期出力が終わった／長引いたら描画を解放する
            if is_active
                && session.sync_output_since.is_some()
                && (!session.term.synchronized_output()
                    || session
                        .sync_output_since
                        .is_some_and(|at| at.elapsed() >= Duration::from_millis(100)))
            {
                session.sync_output_since = None;
                visible_changed = true;
            }

            // 終了検知。try_waitを正とし、チャネル切断だけでは
            // 終了扱いにしない（孫プロセスや出力だけ閉じた場合）。
            // 検知後も末尾出力の排出が済むまで表示上の終了にしない
            if !session.process_exited {
                match session.pty.as_ref().map(|pty| pty.try_wait()) {
                    Some(Ok(Some(code))) => {
                        session.process_exited = true;
                        session.exit_code = Some(code);
                        session.exit_detected_at = Some(Instant::now());
                        session.clear_input_queue();
                        session.reported_button = None;
                    }
                    Some(Ok(None)) => {
                        session.wait_error_count = 0;
                        if session.rx.is_none() && !session.output_closed {
                            // 出力は閉じたがプロセスは生きている。
                            // 入力はまだ送れる可能性があるので残す
                            session.output_closed = true;
                            tab_changed = true;
                        }
                    }
                    Some(Err(_)) => {
                        session.wait_error_count += 1;
                        if session.wait_error_count >= 10 {
                            session.process_exited = true;
                            session.exit_code = None;
                            session.exit_detected_at = Some(Instant::now());
                            session.clear_input_queue();
                            session.reported_button = None;
                        }
                    }
                    None => {
                        session.process_exited = true;
                    }
                }
            }
            if session.process_exited && !session.exited && session.pending_bytes == 0 {
                let detected = session.exit_detected_at;
                let grace_done = session.rx.is_none()
                    || detected.is_some_and(|at| {
                        at.elapsed() >= Duration::from_secs(2)
                            || (at.elapsed() >= EXIT_DRAIN_GRACE
                                && session
                                    .last_output_at
                                    .is_none_or(|out| out.elapsed() >= EXIT_DRAIN_GRACE))
                    });
                if grace_done {
                    session.exited = true;
                    session.clear_input_queue();
                    session.reported_button = None;
                    if is_active {
                        visible_changed = true;
                        // 変換中文字列を終了画面に残さない
                        clear_marked = true;
                    } else {
                        tab_changed = true;
                    }
                }
            }
        }

        if clear_wheel_and_menu {
            self.terminal.wheel_frac = 0.0;
            self.terminal.context_menu = None;
        }
        if clear_marked {
            self.terminal.marked = None;
            self.marked_utf16 = None;
        }
        if let Some(text) = clipboard_text {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        let status_changed = status_message.is_some();
        if let Some(message) = status_message {
            self.status = message;
        }
        // ドラッグ選択を端で止めたままの自動スクロール
        if panel_open && self.terminal_selection_autoscroll() {
            visible_changed = true;
        }
        // 閉じている間の出力で全体を再描画しない。
        // ステータスバーに出るものだけは知らせる
        if status_changed || (panel_open && (visible_changed || tab_changed)) {
            cx.notify();
        }
        // 継続判定: 未終了・未処理出力・未送信入力・リサイズ確定待ち・
        // ベルフラッシュのいずれかがあれば続ける。全終了後は止める
        // （パネルを開く／タブ切替／キー入力で再起動する）
        self.terminal.sessions.iter().any(|session| {
            session.selecting
                || !session.exited
                || session.pending_bytes > 0
                || session.input_bytes > 0
                || session.pending_pty_size.is_some()
                || session.bell_flash_until.is_some()
                || session.sync_output_since.is_some()
        })
    }

    // ---------- 入力 ----------

    /// バイト列をアクティブセッションへ送る（入力したら最下部へ戻る）。
    /// 大きい入力はキューへ積んでティッカーで小分けに書き込む。
    /// 小さいキー入力だけ即時書き込みして応答性を保つ。
    /// Ctrl+C等の制御文字は、溜まった貼り付けを破棄して割り込む。
    pub(crate) fn terminal_write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut queue_full = false;
        if let Some(session) = self.terminal.session_mut() {
            if session.exited || session.process_exited {
                return;
            }
            session.scroll_offset = 0;
            session.selection = None;
            session.flush_pty_resize();
            let is_interrupt = bytes.len() == 1 && matches!(bytes[0], 0x03 | 0x1a | 0x1c);
            if is_interrupt && session.input_bytes > 0 {
                // 未送信の貼り付けより割り込みを優先する
                session.clear_input_queue();
            }
            let queued = session.queue_input(bytes);
            if queued < bytes.len() {
                queue_full = true;
            }
            // 即時分は先頭チャンクだけ（残りはティッカーが送る）
            session.flush_input(INPUT_CHUNK);
        }
        if queue_full {
            self.status = t("terminal.input_queue_full").to_string();
        }
        self.reset_caret_blink();
    }

    /// 選択範囲をクリップボードへコピーする。コピーできたら true。
    fn terminal_copy(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.terminal.session().and_then(selection_text);
        if let Some(text) = text
            && !text.is_empty()
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.status = t("terminal.copied").to_string();
            true
        } else {
            false
        }
    }

    /// 選択を解除する。
    fn terminal_clear_selection(&mut self) {
        if let Some(session) = self.terminal.session_mut() {
            session.selection = None;
            session.selecting = false;
        }
    }

    /// 全選択（主画面はスクロールバック含む、代替画面は画面だけ）。
    fn terminal_select_all(&mut self) {
        if let Some(session) = self.terminal.session_mut() {
            let (start, end) = if session.term.is_alt_screen() {
                let start = session.term.scrollback_len();
                (
                    (start, 0),
                    (
                        start + session.term.rows().saturating_sub(1),
                        session.term.cols().saturating_sub(1),
                    ),
                )
            } else {
                (
                    (0, 0),
                    (
                        session.term.total_rows().saturating_sub(1),
                        session.term.cols().saturating_sub(1),
                    ),
                )
            };
            session.selection = Some((start, end));
            session.selecting = false;
        }
    }

    /// クリップボードを貼り付ける。
    /// - bracketed paste対応アプリへは包んで送る
    /// - そうでない複数行は、実行されてしまう前に確認を挟む
    /// - 制御文字（ESC・Ctrl+C相当・DEL・C1）は取り除く
    fn terminal_paste(&mut self, cx: &mut Context<Self>) {
        self.terminal.context_menu = None;
        let Some(session) = self.terminal.session() else {
            return;
        };
        if session.exited || session.process_exited {
            return;
        }
        let session_id = session.id;
        let bracketed = session.term.bracketed_paste();
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if text.len() > PASTE_CAP {
            self.status = tf(
                "terminal.paste_too_large",
                &[("max_kb", &(PASTE_CAP / 1024).to_string())],
            );
            cx.notify();
            return;
        }
        let cleaned = sanitize_paste(&text);
        if cleaned.is_empty() {
            return;
        }
        if bracketed {
            let bytes = self
                .terminal
                .session()
                .map(|session| session.term.encode_paste(&cleaned))
                .unwrap_or_default();
            self.terminal_write(&bytes);
            self.ensure_terminal_ticker(cx);
            return;
        }
        let lines = cleaned.lines().count().max(1);
        let has_newline = cleaned.contains('\n') || cleaned.contains('\r');
        let bytes = cleaned
            .replace("\r\n", "\r")
            .replace('\n', "\r")
            .into_bytes();
        if has_newline {
            // 改行＝Enterとして実行されるため確認する
            let preview: String = cleaned
                .lines()
                .take(3)
                .map(|line| {
                    let mut shown: String = line.chars().take(80).collect();
                    if line.chars().count() > 80 {
                        shown.push('…');
                    }
                    shown
                })
                .collect::<Vec<_>>()
                .join("\n");
            self.terminal.marked = None;
            self.marked_utf16 = None;
            self.terminal.pending_paste = Some(PendingPaste {
                session_id,
                bytes,
                preview,
                lines,
            });
            self.terminal.confirm = None;
            cx.notify();
            return;
        }
        self.terminal_write(&bytes);
        self.ensure_terminal_ticker(cx);
    }

    /// 貼り付け確認の決定（Enter／ボタン共通）。
    fn resolve_pending_paste(&mut self, accept: bool, cx: &mut Context<Self>) {
        let Some(pending) = self.terminal.pending_paste.take() else {
            return;
        };
        if !accept {
            return;
        }
        // 確認中にタブが変わっていたら送らない
        if self
            .terminal
            .session()
            .is_some_and(|s| s.id == pending.session_id)
        {
            self.terminal_write(&pending.bytes);
            self.ensure_terminal_ticker(cx);
        }
    }

    /// ターミナルフォーカス中のキー処理。エディタのショートカットは
    /// 一切発火させず、Ctrl+`／Ctrl+@（開閉）とCtrl+Shift+P（パレット）
    /// だけアプリ側で受ける。文字入力そのものはIME経由で届く。
    pub(crate) fn on_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let ctrl = mods.control;
        let shift = mods.shift;
        // Win/Cmdキー併用はOS／アプリ側のもの。シェルへ送らない
        // （Win+` の誤発火対策のうちパネル側でできる分）
        if mods.platform {
            return;
        }
        self.ensure_terminal_ticker(cx);
        // 確認バー表示中はEnter/Escだけ受ける
        if self.terminal.confirm.is_some() {
            match key {
                "enter" => self.resolve_terminal_confirm(true, cx),
                "escape" => self.resolve_terminal_confirm(false, cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.terminal.pending_paste.is_some() {
            match key {
                "enter" => self.resolve_pending_paste(true, cx),
                "escape" => self.resolve_pending_paste(false, cx),
                _ => {}
            }
            cx.notify();
            return;
        }
        if self.terminal.context_menu.is_some() && key == "escape" {
            self.terminal.context_menu = None;
            cx.notify();
            return;
        }
        // IME変換中は候補選択のキー（Enter・矢印・Space等）を
        // シェルへ送らない。確定はIME経由で届く
        if self.terminal.marked.is_some() {
            return;
        }
        // 日本語配列: ` はShift+@の位置にあるためCtrl+@でも開閉する
        // （開く側はmain.rsの担当。ここは閉じる側）
        if ctrl && !shift && (key == "@" || event.keystroke.key_char.as_deref() == Some("@")) {
            self.toggle_terminal(cx);
            cx.notify();
            return;
        }
        // コマンドパレットだけはアプリのショートカットとして残す
        // （Shift併用で key が大文字になる環境もあるため大小無視）
        if ctrl && shift && key.eq_ignore_ascii_case("p") {
            self.open_palette(crate::palette::PaletteMode::Command, cx);
            cx.notify();
            return;
        }
        if (ctrl && shift && key.eq_ignore_ascii_case("c")) || (ctrl && key == "insert") {
            self.terminal_copy(cx);
            cx.notify();
            return;
        }
        // Ctrl+C は選択があればコピー（Windows Terminal 方式）。
        // コピー後は選択を解除し、もう一度 Ctrl+C で割り込みに戻る。
        if ctrl
            && !shift
            && key.eq_ignore_ascii_case("c")
            && self
                .terminal
                .session()
                .is_some_and(|session| session.selection.is_some())
            && self.terminal_copy(cx)
        {
            self.terminal_clear_selection();
            cx.notify();
            return;
        }
        if (ctrl && shift && key.eq_ignore_ascii_case("v")) || (shift && key == "insert") {
            self.terminal_paste(cx);
            cx.notify();
            return;
        }
        if ctrl && shift && key.eq_ignore_ascii_case("a") {
            self.terminal_select_all();
            cx.notify();
            return;
        }
        let session_state = self
            .terminal
            .session()
            .map(|session| (session.exited, session.process_exited));
        match session_state {
            Some((true, _)) => {
                if key == "enter" {
                    self.restart_terminal(cx);
                }
                cx.notify();
                return;
            }
            Some((false, true)) => {
                // 末尾出力の排出待ち。Enterで再起動して末尾を
                // 捨てないよう、ここでは何もしない
                cx.notify();
                return;
            }
            _ => {}
        }
        // Shift+上下／PageUp／PageDown はスクロールバック移動
        // （素の矢印はシェルの履歴移動としてそのまま送る）
        if shift
            && !ctrl
            && matches!(key, "up" | "down" | "pageup" | "pagedown")
            && self
                .terminal
                .session()
                .is_some_and(|session| !session.term.is_alt_screen())
        {
            if let Some(session) = self.terminal.session_mut() {
                let page = session.term.rows().saturating_sub(1).max(1) as isize;
                let delta = match key {
                    "up" => 1,
                    "down" => -1,
                    "pageup" => page,
                    _ => -page,
                };
                let next = session.effective_scroll_offset() as isize + delta;
                session.scroll_offset =
                    next.clamp(0, session.term.scrollback_len() as isize) as usize;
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
    /// 代替画面では代替グリッドの行だけを指す。全角の後半セルは
    /// 前半へ寄せる（選択コピーで文字が落ちないように）。
    fn terminal_cell_for_point(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let session = self.terminal.session()?;
        let bounds = self.terminal.bounds.get();
        if f32::from(bounds.size.width) <= 0.0 {
            return None;
        }
        let (cell_w, cell_h) = self.terminal_cell_metrics();
        let x = f32::from(position.x - bounds.origin.x);
        let y = f32::from(position.y - bounds.origin.y);
        let mut col = ((x / cell_w).floor() as isize)
            .clamp(0, session.term.cols().saturating_sub(1) as isize)
            as usize;
        let view_row = ((y / cell_h).floor() as isize)
            .clamp(0, session.term.rows().saturating_sub(1) as isize)
            as usize;
        let line = session.view_start_line() + view_row;
        if col > 0
            && session
                .term
                .line(line)
                .and_then(|cells| cells.get(col))
                .is_some_and(|cell| cell.width == 0)
        {
            col -= 1;
        }
        Some((line, col))
    }

    /// グリッド内セル座標（列, 行）。マウスレポート用。
    fn terminal_grid_cell_for_point(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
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
        let row = ((y / cell_h).floor() as isize)
            .clamp(0, session.term.rows().saturating_sub(1) as isize) as usize;
        Some((col, row))
    }

    /// マウスレポートを現在のモード／エンコーディングで送る。
    /// Shift併用時は呼び出し側で選択・メニューへ回す。
    fn send_mouse_report(
        &mut self,
        button: TermMouseButton,
        col: usize,
        row: usize,
        pressed: bool,
        motion: bool,
        modifiers: gpui::Modifiers,
    ) {
        if let Some(session) = self.terminal.session_mut()
            && session.is_running()
            && let Some(seq) = session.term.encode_mouse_event(TermMouseEvent {
                button,
                col,
                row,
                pressed,
                motion,
                shift: false,
                alt: modifiers.alt,
                ctrl: modifiers.control,
            })
        {
            session.queue_input(&seq);
            session.flush_input(INPUT_CHUNK);
        }
    }

    fn term_mouse_button(button: MouseButton) -> Option<TermMouseButton> {
        match button {
            MouseButton::Left => Some(TermMouseButton::Left),
            MouseButton::Middle => Some(TermMouseButton::Middle),
            MouseButton::Right => Some(TermMouseButton::Right),
            _ => None,
        }
    }

    fn mouse_reporting_active(&self) -> bool {
        self.terminal
            .session()
            .is_some_and(|session| session.is_running() && session.term.mouse_reporting())
    }

    fn on_terminal_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.show_recent = false;
        self.ensure_terminal_ticker(cx);
        let was_terminal = self.target == FocusTarget::Terminal;
        if !was_terminal {
            // 他の入力欄の変換中状態を持ち込まない
            self.marked_utf16 = None;
            self.terminal.marked = None;
            self.send_focus_report(self.terminal.active, true);
        }
        self.target = FocusTarget::Terminal;
        self.reset_caret_blink();
        if let Some(session) = self.terminal.session_mut() {
            session.bell = false;
        }
        // OSC 8 ハイパーリンクはCtrl+クリックで開く（http/httpsのみ）
        if event.button == MouseButton::Left
            && event.modifiers.control
            && let Some((line, col)) = self.terminal_cell_for_point(event.position)
            && let Some(uri) = self.terminal.session().and_then(|session| {
                let id = session.term.line(line)?.get(col)?.hyperlink;
                session.term.hyperlink_uri(id).map(|uri| uri.to_string())
            })
            && (uri.starts_with("https://") || uri.starts_with("http://"))
        {
            cx.open_url(&uri);
            cx.notify();
            return;
        }
        // マウスレポート有効時はアプリへ渡す（Shiftで通常操作へ回す）。
        // 右クリックだけは常に通常操作にし、TUI中でもコピーメニューへ
        // 到達できるようにする（Windows Terminal と同じ扱い）。
        if self.mouse_reporting_active()
            && event.button != MouseButton::Right
            && !event.modifiers.shift
            && let Some((col, row)) = self.terminal_grid_cell_for_point(event.position)
            && let Some(button) = Self::term_mouse_button(event.button)
        {
            self.terminal.context_menu = None;
            if let Some(session) = self.terminal.session_mut() {
                session.reported_button = Some(event.button);
                session.reported_cell = (col, row);
                session.selection = None;
                session.selecting = false;
            }
            self.send_mouse_report(button, col, row, true, false, event.modifiers);
            cx.notify();
            return;
        }
        match event.button {
            MouseButton::Right => {
                self.terminal.marked = None;
                self.marked_utf16 = None;
                // 選択がある右クリックはコピーして選択解除
                // （Windows Terminal／コマンドプロンプトの簡易編集方式）。
                // 選択がなければメニューを出す。
                if self
                    .terminal
                    .session()
                    .is_some_and(|session| session.selection.is_some())
                    && self.terminal_copy(cx)
                {
                    self.terminal_clear_selection();
                    self.terminal.context_menu = None;
                    cx.notify();
                    return;
                }
                // 常時ペーストはやめ、メニューを出す
                let bounds = self.terminal.bounds.get();
                let x = f32::from(event.position.x - bounds.origin.x).max(0.0);
                let y = f32::from(event.position.y - bounds.origin.y).max(0.0);
                if let Some(session) = self.terminal.session() {
                    self.terminal.context_menu = Some((x, y, session.id));
                }
            }
            MouseButton::Left => {
                self.terminal.context_menu = None;
                // 変換中文字列はクリックで確定扱いにせず捨てる
                self.terminal.marked = None;
                self.marked_utf16 = None;
                if let Some(cell) = self.terminal_cell_for_point(event.position)
                    && let Some(session) = self.terminal.session_mut()
                {
                    if event.click_count >= 2 {
                        // ダブルクリックで単語選択
                        session.selection = Some(word_selection(session, cell));
                        session.selecting = false;
                    } else {
                        session.selection = Some((cell, cell));
                        session.selecting = true;
                        self.terminal.selection_drag_pos =
                            Some((f32::from(event.position.x), f32::from(event.position.y)));
                        self.terminal.selection_autoscroll_frac = 0.0;
                        self.terminal.selection_autoscroll_at = None;
                    }
                }
            }
            MouseButton::Middle => {
                // 中クリックは貼り付け（確認フローは通る）
                self.terminal_paste(cx);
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
        // マウスレポートのドラッグ／離し取りこぼし
        let reported = self
            .terminal
            .session()
            .and_then(|session| session.reported_button);
        if let Some(button) = reported {
            let cell = self
                .terminal_grid_cell_for_point(event.position)
                .unwrap_or_else(|| {
                    self.terminal
                        .session()
                        .map(|s| s.reported_cell)
                        .unwrap_or((0, 0))
                });
            if event.pressed_button != Some(button) {
                // ウィンドウ外で離した場合もここで解放を送る
                if let Some(session) = self.terminal.session_mut() {
                    session.reported_button = None;
                }
                if let Some(button) = Self::term_mouse_button(button) {
                    self.send_mouse_report(button, cell.0, cell.1, false, false, event.modifiers);
                }
                cx.notify();
                return;
            }
            let last = self
                .terminal
                .session()
                .map(|s| s.reported_cell)
                .unwrap_or((0, 0));
            if cell != last {
                if let Some(session) = self.terminal.session_mut() {
                    session.reported_cell = cell;
                }
                if let Some(button) = Self::term_mouse_button(button) {
                    self.send_mouse_report(button, cell.0, cell.1, true, true, event.modifiers);
                }
                cx.notify();
            }
            return;
        }
        // AnyEventモードのホバー移動（グリッド内・セル変化時のみ）
        if event.pressed_button.is_none()
            && self.terminal.open
            && !self.terminal.closing
            && self
                .terminal
                .session()
                .is_some_and(|s| s.is_running() && s.term.mouse_mode() == MouseMode::AnyEvent)
        {
            let bounds = self.terminal.bounds.get();
            let inside = event.position.x >= bounds.origin.x
                && event.position.y >= bounds.origin.y
                && event.position.x < bounds.origin.x + bounds.size.width
                && event.position.y < bounds.origin.y + bounds.size.height;
            if inside
                && let Some(cell) = self.terminal_grid_cell_for_point(event.position)
                && self
                    .terminal
                    .session()
                    .is_some_and(|s| s.hover_cell != Some(cell))
            {
                if let Some(session) = self.terminal.session_mut() {
                    session.hover_cell = Some(cell);
                }
                self.send_mouse_report(
                    TermMouseButton::None,
                    cell.0,
                    cell.1,
                    true,
                    true,
                    event.modifiers,
                );
            }
            return;
        }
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
                if let Some((start, end)) = session.selection
                    && start == end
                {
                    session.selection = None;
                }
            }
            self.terminal.selection_drag_pos = None;
            self.terminal.selection_autoscroll_frac = 0.0;
            self.terminal.selection_autoscroll_at = None;
            cx.notify();
            return;
        }
        self.terminal.selection_drag_pos =
            Some((f32::from(event.position.x), f32::from(event.position.y)));
        self.ensure_terminal_ticker(cx);
        if let Some(cell) = self.terminal_cell_for_point(event.position)
            && let Some(session) = self.terminal.session_mut()
            && let Some((start, _)) = session.selection
        {
            session.selection = Some((start, cell));
        }
        cx.notify();
    }

    pub(crate) fn on_terminal_mouse_up(&mut self, cx: &mut Context<Self>) {
        self.on_terminal_mouse_up_at(None, cx);
    }

    fn on_terminal_mouse_up_at(&mut self, event: Option<&MouseUpEvent>, cx: &mut Context<Self>) {
        // マウスレポートの解放
        let reported = self
            .terminal
            .session()
            .and_then(|session| session.reported_button.map(|b| (b, session.reported_cell)));
        if let Some((button, last_cell)) = reported
            && event.is_none_or(|e| e.button == button)
        {
            let cell = event
                .and_then(|e| self.terminal_grid_cell_for_point(e.position))
                .unwrap_or(last_cell);
            if let Some(session) = self.terminal.session_mut() {
                session.reported_button = None;
            }
            let modifiers = event.map(|e| e.modifiers).unwrap_or_default();
            if let Some(button) = Self::term_mouse_button(button) {
                self.send_mouse_report(button, cell.0, cell.1, false, false, modifiers);
            }
            cx.notify();
            return;
        }
        self.terminal.selection_drag_pos = None;
        self.terminal.selection_autoscroll_frac = 0.0;
        self.terminal.selection_autoscroll_at = None;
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

    /// ドラッグ選択中にマウスが上端／下端付近・外にある間、
    /// スクロールバックを自動スクロールして選択を伸ばす。
    /// ティッカーから呼ばれるので、マウスを止めたままでも進む。
    /// 戻り値は表示が変わったか。
    fn terminal_selection_autoscroll(&mut self) -> bool {
        let Some((pos_x, pos_y)) = self.terminal.selection_drag_pos else {
            return false;
        };
        let selecting = self
            .terminal
            .session()
            .is_some_and(|s| s.selecting && !s.term.is_alt_screen());
        if !selecting {
            return false;
        }
        let bounds = self.terminal.bounds.get();
        let height = f32::from(bounds.size.height);
        if height <= 0.0 {
            return false;
        }
        let (_, cell_h) = self.terminal_cell_metrics();
        let y_rel = pos_y - f32::from(bounds.origin.y);
        let speed = selection_autoscroll_speed(y_rel, height, cell_h);
        if speed == 0.0 {
            self.terminal.selection_autoscroll_frac = 0.0;
            self.terminal.selection_autoscroll_at = None;
            return false;
        }
        let now = Instant::now();
        let dt = self
            .terminal
            .selection_autoscroll_at
            .map(|at| now.duration_since(at).as_secs_f32())
            .unwrap_or(1.0 / 30.0)
            .clamp(0.0, 0.1);
        self.terminal.selection_autoscroll_at = Some(now);
        self.terminal.selection_autoscroll_frac += speed * dt;
        let lines = self.terminal.selection_autoscroll_frac.trunc() as isize;
        if lines == 0 {
            return false;
        }
        self.terminal.selection_autoscroll_frac -= lines as f32;
        let Some(session) = self.terminal.session_mut() else {
            return false;
        };
        let next = session.effective_scroll_offset() as isize + lines;
        let clamped = next.clamp(0, session.term.scrollback_len() as isize) as usize;
        if clamped == session.effective_scroll_offset() {
            // 端まで来たら端数を捨てて無駄な再描画をしない
            self.terminal.selection_autoscroll_frac = 0.0;
            return false;
        }
        session.scroll_offset = clamped;
        // スクロール後の表示範囲で選択の終端を端のセルへ伸ばす
        let point = gpui::point(px(pos_x), px(pos_y));
        if let Some(cell) = self.terminal_cell_for_point(point)
            && let Some(session) = self.terminal.session_mut()
            && let Some((start, _)) = session.selection
        {
            session.selection = Some((start, cell));
        }
        true
    }

    fn on_terminal_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        self.terminal.context_menu = None;
        let (_, cell_h) = self.terminal_cell_metrics();
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / cell_h,
        };
        if !delta.is_finite() {
            return;
        }
        self.terminal.wheel_frac = (self.terminal.wheel_frac + delta).clamp(-200.0, 200.0);
        let lines = self.terminal.wheel_frac.trunc() as isize;
        if lines == 0 {
            return;
        }
        self.terminal.wheel_frac -= lines as f32;
        // マウスレポート有効時はホイールもアプリへ（Shiftで履歴へ）
        if self.mouse_reporting_active() && !event.modifiers.shift {
            if let Some((col, row)) = self.terminal_grid_cell_for_point(event.position) {
                let button = if lines > 0 {
                    TermMouseButton::WheelUp
                } else {
                    TermMouseButton::WheelDown
                };
                let count = lines.unsigned_abs().min(20);
                for _ in 0..count {
                    self.send_mouse_report(button, col, row, true, false, event.modifiers);
                }
            }
            cx.notify();
            return;
        }
        let Some(session) = self.terminal.session_mut() else {
            return;
        };
        if session.term.is_alt_screen() {
            // 代替画面（vim等）ではホイールを矢印キーとして送る。
            // 主画面の履歴は絶対に重ねない。Shift併用は履歴操作の
            // 意図なので、代替画面では何もしない
            session.scroll_offset = 0;
            if event.modifiers.shift {
                return;
            }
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
            if session.is_running() {
                session.queue_input(&bytes);
                session.flush_input(INPUT_CHUNK);
            }
        } else {
            // 正のdeltaは上方向（過去へ遡る）
            let next = session.effective_scroll_offset() as isize + lines;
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
        let next =
            (drag.start_height + delta).clamp(crate::config::TERMINAL_HEIGHT_MIN, max_height);
        // 1px未満の変化では再描画・リサイズを起こさない
        if (next - self.config.terminal_height).abs() >= 1.0 {
            self.config.terminal_height = next;
            cx.notify();
        }
    }

    pub(crate) fn on_terminal_height_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.terminal.height_drag.take().is_some() {
            self.save_config();
            cx.notify();
        }
    }
}

/// 貼り付け文字列から危険な制御文字を取り除く。
/// ESC（bracketed paste脱出）、Ctrl+C/D/Z相当、DEL、C1制御、
/// 双方向テキスト制御（表示偽装）を落とし、タブと改行だけ残す。
fn sanitize_paste(text: &str) -> String {
    text.chars()
        .filter(|c| {
            matches!(c, '\t' | '\n' | '\r')
                || (!c.is_control()
                    && !matches!(
                        c,
                        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
                    ))
        })
        .collect()
}

/// OSCタイトル等の表示用サニタイズ（制御・双方向制御を除去し上限付き）。
fn sanitize_display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
                )
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// OSC 7 の `file://host/path` をローカルパスへ変換する。
/// 新規ターミナルのcwd決定（実在するディレクトリだけ採用）。
/// プロジェクトルート最優先: エクスプローラーのルート →
/// 保存済みルート（config）→ 現在ファイルのフォルダ → ホーム。
fn choose_terminal_cwd(
    explorer_root: Option<&std::path::Path>,
    saved_root: &str,
    file_parent: Option<&std::path::Path>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(root) = explorer_root.filter(|root| root.is_dir()) {
        return Some(root.to_path_buf());
    }
    if !saved_root.is_empty() {
        let saved = PathBuf::from(saved_root);
        if saved.is_dir() {
            return Some(saved);
        }
    }
    if let Some(parent) = file_parent.filter(|parent| parent.is_dir()) {
        return Some(parent.to_path_buf());
    }
    home.filter(|p| p.is_dir())
}

fn parse_osc7_cwd(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = if let Some(stripped) = rest.strip_prefix("localhost") {
        stripped
    } else if rest.starts_with('/') {
        rest
    } else {
        // file://host/path 形式はホスト部を落とす（ローカル前提）
        let slash = rest.find('/')?;
        &rest[slash..]
    };
    // パーセントデコード（UTF-8前提、不正なものはそのまま）
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            decoded.push(value);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut text = String::from_utf8(decoded).ok()?;
    // Windowsの /C:/... 形式を C:\... へ
    #[cfg(windows)]
    {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() >= 3 && chars[0] == '/' && chars[2] == ':' {
            text = text[1..].replace('/', "\\");
        }
    }
    Some(PathBuf::from(text))
}

/// ダブルクリック位置の単語範囲（空白で区切る。空白上ならそのセルだけ）。
/// 選択ドラッグの自動スクロール速度（行/秒、scroll_offset の増減）。
/// 上端付近・外では正（過去へ遡る）、下端付近・外では負。
/// 端から離れるほど速く、上限で頭打ちにする。
fn selection_autoscroll_speed(y_rel: f32, height: f32, cell_h: f32) -> f32 {
    if !y_rel.is_finite() || height <= 0.0 || cell_h <= 0.0 {
        return 0.0;
    }
    let zone = cell_h;
    let distance = if y_rel < zone {
        zone - y_rel
    } else if y_rel > height - zone {
        -(y_rel - (height - zone))
    } else {
        return 0.0;
    };
    let speed = (3.0 + distance.abs() / cell_h * 20.0).min(60.0);
    speed.copysign(distance)
}

fn word_selection(session: &TermSession, cell: (usize, usize)) -> ((usize, usize), (usize, usize)) {
    let (line, col) = cell;
    let Some(cells) = session.term.line(line) else {
        return (cell, cell);
    };
    let is_word = |index: usize| {
        cells
            .get(index)
            .is_some_and(|c| c.width != 0 && !c.is_blank())
    };
    if !is_word(col) {
        return (cell, cell);
    }
    let mut start = col;
    while start > 0 && is_word(start - 1) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < cells.len() && is_word(end + 1) {
        end += 1;
    }
    ((line, start), (line, end))
}

/// 選択範囲のテキスト（行末の空白は落とし、改行でつなぐ）。
fn selection_text(session: &TermSession) -> Option<String> {
    let (a, b) = session.selection?;
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    if end.0 >= session.term.total_rows() {
        return None;
    }
    let mut out = String::new();
    let mut first = true;
    for line_index in start.0..=end.0 {
        let Some(cells) = session.term.line(line_index) else {
            continue;
        };
        let from = if line_index == start.0 {
            start.1.min(cells.len().saturating_sub(1))
        } else {
            0
        };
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
            cell.push_text(&mut text);
        }
        // 折り返し継続行は改行なしでつなぐ（行末空白も落とさない）
        let wrapped = line_index > start.0 && from == 0 && session.term.line_wrapped(line_index);
        if first {
            out.push_str(text.trim_end());
            first = false;
        } else if wrapped {
            // 直前行の行末空白を落としてしまった分は、折り返し行が
            // 空白で始まる場合を除き影響しない
            out.push_str(text.trim_end());
        } else {
            out.push('\n');
            out.push_str(text.trim_end());
        }
    }
    while out.ends_with('\n') {
        out.pop();
    }
    Some(out)
}

/// キー入力をシェルへ送るバイト列に変換する。
/// 通常の文字入力はIME経由で届くため、ここでは制御キー・特殊キー・
/// Ctrl/Alt組み合わせだけを扱い、それ以外は `None` を返す。
fn encode_key(event: &KeyDownEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let key = event.keystroke.key.as_str();
    let mods = event.keystroke.modifiers;
    if mods.platform {
        return None;
    }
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
        // プラットフォームにより "arrowup" 形式で届く場合にも対応する
        "up" | "arrowup" => return Some(csi(b'A')),
        "down" | "arrowdown" => return Some(csi(b'B')),
        "right" | "arrowright" => return Some(csi(b'C')),
        "left" | "arrowleft" => return Some(csi(b'D')),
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
        "f13" => return Some(csi_tilde(25)),
        "f14" => return Some(csi_tilde(26)),
        "f15" => return Some(csi_tilde(28)),
        "f16" => return Some(csi_tilde(29)),
        "f17" => return Some(csi_tilde(31)),
        "f18" => return Some(csi_tilde(32)),
        "f19" => return Some(csi_tilde(33)),
        "f20" => return Some(csi_tilde(34)),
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
                '^' | '6' => Some(0x1e),
                '_' | '/' | '-' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                '@' | '2' => Some(0x00),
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
    underline_style: TermUnderlineStyle,
    underline_color: Option<u32>,
    strikethrough: bool,
    overline: bool,
}

/// ランを結合してよいか。全角（幅2）が絡む場合は必ず切る
/// （字送りが2セル分と一致せず後続がずれるため）。
fn run_can_merge(prev_width: u8, current_width: u8) -> bool {
    prev_width == 1 && current_width == 1
}

/// canvasへ渡す描画スナップショット。
struct TermSnapshot {
    rows: Vec<Vec<TermRun>>,
    /// カーソル（列, 表示行, セル幅, 形状）。ブロック＋フォーカス時は
    /// セル背景で描くため、それ以外の場合だけ入る。
    cursor: Option<(usize, usize, usize, CursorShape)>,
    /// IME変換中文字列（列, 表示行, 文字列）。
    marked: Option<(usize, usize, String)>,
    cell_w: f32,
    cell_h: f32,
    font_size: f32,
    default_fg: u32,
    selection_bg: u32,
    accent: u32,
    /// ベルフラッシュ中か（枠をアクセント色にする）。
    bell_flash: bool,
}

impl NoteApp {
    /// アクティブセッションの表示範囲を描画用スナップショットにする。
    fn terminal_snapshot(&self, palette: Palette) -> Option<Rc<TermSnapshot>> {
        let session = self.terminal.session()?;
        let term = &session.term;
        let dark = self.config.dark;
        let default_fg = palette.text;
        let default_bg = palette.panel;
        let (cell_w, cell_h) = self.terminal_cell_metrics();
        let rows = term.rows();
        let start_line = session.view_start_line();
        let scroll_offset = session.effective_scroll_offset();
        let (cursor_col, cursor_row) = term.cursor();
        let cursor_view_row = cursor_row + scroll_offset;
        let cursor_in_view = cursor_view_row < rows && term.cursor_visible() && !session.exited;
        let focused = self.target == FocusTarget::Terminal;
        let blink_on = self.caret_visible();
        let cursor_shape = term.cursor_shape();
        let cursor_blink_on = if term.cursor_blinking() {
            blink_on
        } else {
            true
        };
        let selection = session
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let bell_flash = session
            .bell_flash_until
            .is_some_and(|until| until > Instant::now());

        // 変化がないフレームではラン構築を丸ごと省く
        let cache_key = {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            session.id.hash(&mut hasher);
            term.generation().hash(&mut hasher);
            (term.cols(), rows, scroll_offset).hash(&mut hasher);
            selection.hash(&mut hasher);
            (session.exited, focused, blink_on, dark, bell_flash).hash(&mut hasher);
            self.terminal.marked.hash(&mut hasher);
            (
                palette.text,
                palette.panel,
                palette.selection,
                palette.accent,
            )
                .hash(&mut hasher);
            self.config.font_size.to_bits().hash(&mut hasher);
            cell_w.to_bits().hash(&mut hasher);
            cell_h.to_bits().hash(&mut hasher);
            hasher.finish()
        };
        if let Some((key, cached)) = self.terminal.snapshot_cache.borrow().as_ref()
            && *key == cache_key
        {
            return Some(cached.clone());
        }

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
                let cursor_here =
                    cursor_in_view && view_row == cursor_view_row && col == cursor_col;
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
                let mut prev_width = 0u8;
                for (col, cell) in cells.iter().enumerate().take(last + 1) {
                    if cell.width == 0 {
                        continue;
                    }
                    let (fg, bg, underline_color) = cell_colors(
                        term,
                        cell,
                        default_fg,
                        default_bg,
                        dark,
                        is_selected(col),
                        palette.selection,
                    );
                    // 点滅属性は消灯フェーズで文字を隠す
                    let fg = if cell.attrs.blink && !blink_on {
                        bg.unwrap_or(default_bg)
                    } else {
                        fg
                    };
                    let cursor_here =
                        cursor_in_view && view_row == cursor_view_row && col == cursor_col;
                    let (fg, bg) = if cursor_here
                        && focused
                        && cursor_blink_on
                        && cursor_shape == CursorShape::Block
                    {
                        // ブロックカーソル: 文字を背景色、セルをアクセント色に
                        (default_bg, Some(palette.accent))
                    } else {
                        (fg, bg)
                    };
                    let underline = cell.attrs.underline || cell.hyperlink != 0;
                    let underline_style = if cell.hyperlink != 0 && !cell.attrs.underline {
                        TermUnderlineStyle::Single
                    } else {
                        cell.attrs.underline_style
                    };
                    let style = (
                        fg,
                        bg,
                        cell.attrs.bold,
                        cell.attrs.italic,
                        underline,
                        underline_style,
                        underline_color,
                        cell.attrs.strikethrough,
                        cell.attrs.overline,
                    );
                    // 全角文字は単独ランにする。全角の字送りは
                    // 2セル分と一致しないことがあり、同じランに
                    // 入れると後続文字の位置がずれる
                    let can_merge = run_can_merge(prev_width, cell.width)
                        && runs.last().is_some_and(|run: &TermRun| {
                            (
                                run.fg,
                                run.bg,
                                run.bold,
                                run.italic,
                                run.underline,
                                run.underline_style,
                                run.underline_color,
                                run.strikethrough,
                                run.overline,
                            ) == style
                                && run.col + run.width == col
                        });
                    if can_merge {
                        let run = runs.last_mut().unwrap();
                        cell.push_text(&mut run.text);
                        run.width += cell.width as usize;
                    } else {
                        let mut text = String::new();
                        cell.push_text(&mut text);
                        runs.push(TermRun {
                            col,
                            width: cell.width as usize,
                            text,
                            fg,
                            bg,
                            bold: cell.attrs.bold,
                            italic: cell.attrs.italic,
                            underline,
                            underline_style,
                            underline_color,
                            strikethrough: cell.attrs.strikethrough,
                            overline: cell.attrs.overline,
                        });
                    }
                    prev_width = cell.width;
                }
            }
            snapshot_rows.push(runs);
        }

        // IME変換中文字列は、カーソル非表示・スクロールバック表示中でも
        // 見える位置（表示範囲内へ寄せた行）に出す
        let marked = self.terminal.marked.as_ref().and_then(|text| {
            if text.is_empty() || !focused || session.exited {
                None
            } else {
                Some((
                    cursor_col,
                    cursor_view_row.min(rows.saturating_sub(1)),
                    text.clone(),
                ))
            }
        });
        let snapshot = Rc::new(TermSnapshot {
            rows: snapshot_rows,
            cursor: if cursor_in_view
                && (!focused || cursor_shape != CursorShape::Block)
                && (!focused || cursor_blink_on)
            {
                let width = term
                    .cell(cursor_col, cursor_row)
                    .map(|cell| (cell.width as usize).max(1))
                    .unwrap_or(1);
                Some((cursor_col, cursor_view_row, width, cursor_shape))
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
            bell_flash,
        });
        *self.terminal.snapshot_cache.borrow_mut() = Some((cache_key, snapshot.clone()));
        Some(snapshot)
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
        let narrow = self.viewport_width < 720.0;
        let any_running = self.any_terminal_running();
        let mut tabs = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .overflow_hidden();
        for (index, session) in self.terminal.sessions.iter().enumerate() {
            let active = index == active_index;
            let title = session
                .term
                .title()
                .map(|title| sanitize_display_text(title, 40))
                .filter(|title| !title.is_empty() && title != &session.label);
            let label = match (&title, self.terminal.sessions.len() > 1) {
                (Some(title), _) => format!("{} · {}", session.label, title),
                (None, true) => format!("{} {}", session.label, session.number),
                (None, false) => session.label.clone(),
            };
            let tab_id = format!("terminal-tab-{}", session.id);
            let close_id = format!("terminal-tab-close-{}", session.id);
            let bell = session.bell;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(tab_id.clone()))
                    .tooltip(text_tooltip(label.clone(), palette))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(24.0))
                    .pl_2()
                    .pr_1()
                    .rounded_md()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(200.0))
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
                            this.activate_terminal_session(index, cx);
                            cx.notify();
                        }),
                    )
                    .when(bell, |el| {
                        el.child(
                            div()
                                .flex_shrink_0()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(rgb(palette.accent)),
                        )
                    })
                    .child(div().flex_1().min_w_0().truncate().child(label))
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
                                    this.request_close_terminal_session(index, cx);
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
                             enabled: bool,
                             action: fn(&mut NoteApp, &mut Context<NoteApp>),
                             cx: &mut Context<NoteApp>| {
            div()
                .id(id)
                .tooltip(text_tooltip(tip, palette))
                .p_1()
                .flex_shrink_0()
                .rounded_md()
                .cursor_pointer()
                .opacity(if enabled { 1.0 } else { 0.4 })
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
        let header = div()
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
                    .child(icon_colored(
                        "terminal",
                        if any_running {
                            palette.accent
                        } else {
                            palette.muted
                        },
                        14.0,
                    ))
                    .when(!narrow, |el| el.child(t("common.terminal"))),
            )
            .child(tabs)
            .child(header_button(
                "terminal-new",
                "add",
                t("terminal.new_tip"),
                self.terminal.sessions.len() < MAX_SESSIONS,
                |this, cx| this.new_terminal(cx),
                cx,
            ))
            .child(header_button(
                "terminal-restart",
                "refresh",
                t("terminal.restart"),
                true,
                |this, cx| this.request_restart_terminal(cx),
                cx,
            ))
            .child(header_button(
                "terminal-close-panel",
                "chevron_down",
                t("terminal.close_tip"),
                true,
                |this, cx| this.toggle_terminal(cx),
                cx,
            ));

        // グリッド（canvas描画＋スクロールバー＋各種オーバーレイ）
        let snapshot = self.terminal_snapshot(palette);
        let bounds_cell = self.terminal.bounds.clone();
        let shaped_cache = self.terminal.shaped_cache.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let register_input = self.target == FocusTarget::Terminal;
        // 代替画面ではスクロールバーを出さない（主画面履歴と重ねない）
        let scrollbar_geom = self.terminal.session().and_then(|session| {
            if session.term.is_alt_screen() {
                return None;
            }
            let bounds = self.terminal.bounds.get();
            let track_len = f32::from(bounds.size.height) - 4.0;
            if track_len <= 0.0 {
                return None;
            }
            let total = session.term.total_rows() as f32;
            let visible = session.term.rows() as f32;
            let max_scroll = session.term.scrollback_len() as f32;
            let position = max_scroll - session.effective_scroll_offset() as f32;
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
            .on_mouse_down(
                MouseButton::Middle,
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
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.on_terminal_mouse_up_at(Some(event), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.on_terminal_mouse_up_at(Some(event), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    this.on_terminal_mouse_up_at(Some(event), cx);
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

        // 下部バー（終了／確認／貼り付け確認）の共通ボタン
        let bar_button = |id: &'static str,
                          label: &'static str,
                          primary: bool,
                          action: fn(&mut NoteApp, &mut Context<NoteApp>),
                          cx: &mut Context<NoteApp>| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(self.hover_bg(
                    id,
                    if primary {
                        Some(palette.button)
                    } else {
                        Some(palette.hover)
                    },
                    if primary {
                        palette.button_hover
                    } else {
                        palette.border
                    },
                ))
                .text_color(rgb(if primary { 0xffffff } else { palette.text }))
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
                .child(label)
        };
        let bottom_bar = |message: String| {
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
        };

        if let Some((exit_code, spawn_error)) = exited {
            let message = match (&spawn_error, exit_code) {
                (Some(error), _) => tf("terminal.spawn_failed", &[("error", error)]),
                (None, Some(code)) => tf("terminal.exited_code", &[("code", &code.to_string())]),
                (None, None) => t("terminal.exited").to_string(),
            };
            grid = grid.child(
                bottom_bar(message)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(palette.muted))
                            .child(t("terminal.press_enter_restart")),
                    )
                    .child(bar_button(
                        "terminal-restart-button",
                        t("terminal.restart"),
                        true,
                        |this, cx| this.restart_terminal(cx),
                        cx,
                    )),
            );
        }

        if let Some(confirm) = self.terminal.confirm {
            let (message, accept_label) = match confirm {
                TerminalConfirm::Close(_) => {
                    (t("terminal.close_running_confirm"), t("common.close"))
                }
                TerminalConfirm::Restart(_) => {
                    (t("terminal.restart_running_confirm"), t("terminal.restart"))
                }
            };
            grid = grid.child(
                bottom_bar(message.to_string())
                    .child(bar_button(
                        "terminal-confirm-cancel",
                        t("common.cancel"),
                        false,
                        |this, cx| this.resolve_terminal_confirm(false, cx),
                        cx,
                    ))
                    .child(bar_button(
                        "terminal-confirm-accept",
                        accept_label,
                        true,
                        |this, cx| this.resolve_terminal_confirm(true, cx),
                        cx,
                    )),
            );
        }

        if let Some(pending) = &self.terminal.pending_paste {
            let message = format!(
                "{} {}",
                tf(
                    "terminal.paste_confirm",
                    &[("lines", &pending.lines.to_string())]
                ),
                pending.preview.replace('\n', " / ")
            );
            grid = grid.child(
                bottom_bar(message)
                    .child(bar_button(
                        "terminal-paste-cancel",
                        t("common.cancel"),
                        false,
                        |this, cx| this.resolve_pending_paste(false, cx),
                        cx,
                    ))
                    .child(bar_button(
                        "terminal-paste-accept",
                        t("common.paste"),
                        true,
                        |this, cx| this.resolve_pending_paste(true, cx),
                        cx,
                    )),
            );
        }

        if let Some((menu_x, menu_y, menu_session)) = self.terminal.context_menu
            && self
                .terminal
                .session()
                .is_some_and(|session| session.id == menu_session)
        {
            let bounds = self.terminal.bounds.get();
            let menu_w = 168.0f32;
            let menu_h = 104.0f32;
            let left = menu_x.min((f32::from(bounds.size.width) - menu_w).max(0.0));
            let top = menu_y.min((f32::from(bounds.size.height) - menu_h).max(0.0));
            let has_selection = self
                .terminal
                .session()
                .is_some_and(|session| session.selection.is_some());
            let can_paste = self
                .terminal
                .session()
                .is_some_and(|session| !session.exited && !session.process_exited);
            let menu_item = |id: &'static str,
                             label: &'static str,
                             enabled: bool,
                             action: fn(&mut NoteApp, &mut Context<NoteApp>),
                             cx: &mut Context<NoteApp>| {
                div()
                    .id(id)
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .opacity(if enabled { 1.0 } else { 0.4 })
                    .text_color(rgb(palette.text))
                    .bg(self.hover_bg(id, None, palette.hover))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_hover(id, *hovered);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if enabled {
                                action(this, cx);
                            } else {
                                this.terminal.context_menu = None;
                            }
                            cx.notify();
                        }),
                    )
                    .child(label)
            };
            grid = grid.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(menu_w))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(palette.menu))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(menu_item(
                        "terminal-menu-copy",
                        t("common.copy"),
                        has_selection,
                        |this, cx| {
                            this.terminal_copy(cx);
                            this.terminal.context_menu = None;
                        },
                        cx,
                    ))
                    .child(menu_item(
                        "terminal-menu-paste",
                        t("common.paste"),
                        can_paste,
                        |this, cx| this.terminal_paste(cx),
                        cx,
                    ))
                    .child(menu_item(
                        "terminal-menu-select-all",
                        t("common.select_all"),
                        true,
                        |this, _| {
                            this.terminal_select_all();
                            this.terminal.context_menu = None;
                        },
                        cx,
                    )),
            );
        }

        div()
            .h(px(height))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            // ヘッダーの空き等、パネル内どこをクリックしても
            // ターミナルへフォーカスする（矢印・コピーがエディタ側に
            // 食われないように。ボタン類は stop_propagation 済み）
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    if this.target != FocusTarget::Terminal {
                        this.marked_utf16 = None;
                        this.terminal.marked = None;
                        this.target = FocusTarget::Terminal;
                        this.reset_caret_blink();
                        cx.notify();
                    }
                }),
            )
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
fn pack_rgb((r, g, b): (u8, u8, u8)) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// テーマ色＋OSC 4/10/11 上書きを反映して色を解決する。
fn resolve_term_color(
    term: &Terminal,
    color: TermColor,
    default: u32,
    dark: bool,
    bold: bool,
    is_fg: bool,
) -> u32 {
    match color {
        TermColor::Default => pack_rgb(term.resolve_color(
            color,
            is_fg,
            ((default >> 16) as u8, (default >> 8) as u8, default as u8),
        )),
        TermColor::Indexed(n) => match term.palette_color(n) {
            Some(rgb) => pack_rgb(rgb),
            None => resolve_color(color, default, dark, bold),
        },
        TermColor::Rgb(..) => resolve_color(color, default, dark, bold),
    }
}

fn cell_colors(
    term: &Terminal,
    cell: &TermCell,
    default_fg: u32,
    default_bg: u32,
    dark: bool,
    selected: bool,
    selection_bg: u32,
) -> (u32, Option<u32>, Option<u32>) {
    let attrs: Attrs = cell.attrs;
    let mut fg = resolve_term_color(term, cell.fg, default_fg, dark, attrs.bold, true);
    let mut bg = resolve_term_color(term, cell.bg, default_bg, dark, false, false);
    if attrs.reverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if attrs.hidden {
        fg = bg;
    }
    if attrs.dim {
        fg = anim::blend_rgb(fg, bg, 0.5);
    }
    let underline_color = match attrs.underline_color {
        TermColor::Default => None,
        color => Some(resolve_term_color(term, color, fg, dark, false, true)),
    };
    let bg = if selected {
        Some(selection_bg)
    } else if bg != default_bg {
        Some(bg)
    } else {
        None
    };
    (fg, bg, underline_color)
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
                 underline_style: TermUnderlineStyle,
                 underline_color: Option<u32>,
                 strikethrough: bool,
                 window: &mut gpui::Window|
     -> gpui::ShapedLine {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        fg.hash(&mut hasher);
        (
            bold,
            italic,
            underline,
            underline_style,
            underline_color,
            strikethrough,
        )
            .hash(&mut hasher);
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
                thickness: px(if underline_style == TermUnderlineStyle::Double {
                    2.0
                } else {
                    1.0
                }),
                color: Some(rgb(underline_color.unwrap_or(fg)).into()),
                wavy: underline_style == TermUnderlineStyle::Curly,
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
            // 全消しすると再シェイプ嵐になるので半分だけ落とす
            let mut keep = false;
            cache.retain(|_, _| {
                keep = !keep;
                keep
            });
        }
        cache.insert(key, shaped.clone());
        shaped
    };

    for (view_row, runs) in snapshot.rows.iter().enumerate() {
        let y = origin_y + view_row as f32 * snapshot.cell_h;
        if y > origin_y + f32::from(bounds.size.height) {
            break;
        }
        // 背景（選択・色付きセル・ブロックカーソル）と上線
        for run in runs {
            if run.overline {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(origin_x + run.col as f32 * snapshot.cell_w), px(y)),
                        size(px(run.width as f32 * snapshot.cell_w), px(1.0)),
                    ),
                    rgb(run.fg),
                ));
            }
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
                run.underline_style,
                run.underline_color,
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

    // カーソル（ブロック枠／下線／バー）
    if let Some((col, row, width, shape)) = snapshot.cursor {
        let x = origin_x + col as f32 * snapshot.cell_w;
        let y = origin_y + row as f32 * snapshot.cell_h;
        match shape {
            CursorShape::Block => {
                window.paint_quad(gpui::quad(
                    Bounds::new(
                        point(px(x), px(y)),
                        size(px(snapshot.cell_w * width as f32), px(snapshot.cell_h)),
                    ),
                    px(0.0),
                    gpui::rgba(0x00000000),
                    px(1.0),
                    rgb(snapshot.accent),
                    gpui::BorderStyle::default(),
                ));
            }
            CursorShape::Underline => {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(x), px(y + snapshot.cell_h - 2.0)),
                        size(px(snapshot.cell_w * width as f32), px(2.0)),
                    ),
                    rgb(snapshot.accent),
                ));
            }
            CursorShape::Bar => {
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(x), px(y)), size(px(2.0), px(snapshot.cell_h))),
                    rgb(snapshot.accent),
                ));
            }
        }
    }

    // IME変換中文字列（カーソル位置に下線付きで重ねる）。
    // 右端では収まるよう左へ寄せ、全角は1文字ずつセル位置へ置く
    if let Some((col, row, text)) = &snapshot.marked {
        let bounds_w = f32::from(bounds.size.width);
        let width = sagamicode_core::width::display_width(text) as f32 * snapshot.cell_w;
        let x =
            (origin_x + *col as f32 * snapshot.cell_w).min(origin_x + (bounds_w - width).max(0.0));
        let y = origin_y + *row as f32 * snapshot.cell_h;
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x), px(y)), size(px(width), px(snapshot.cell_h))),
            rgb(snapshot.selection_bg),
        ));
        let mut offset = 0.0f32;
        for ch in text.chars() {
            let ch_width = sagamicode_core::width::display_width(&ch.to_string()) as f32;
            if ch_width > 0.0 {
                let shaped = shape(
                    &ch.to_string(),
                    snapshot.default_fg,
                    false,
                    false,
                    true,
                    TermUnderlineStyle::Single,
                    None,
                    false,
                    window,
                );
                let _ = shaped.paint(
                    point(px(x + offset), px(y)),
                    px(snapshot.cell_h),
                    window,
                    cx,
                );
                offset += ch_width * snapshot.cell_w;
            }
        }
    }

    // ベルフラッシュ（グリッド全体の枠）
    if snapshot.bell_flash {
        window.paint_quad(gpui::quad(
            bounds,
            px(0.0),
            gpui::rgba(0x00000000),
            px(2.0),
            rgb(snapshot.accent),
            gpui::BorderStyle::default(),
        ));
    }
}

impl NoteApp {
    /// カーソルの表示位置（列, 表示行）。スクロールバック表示中は
    /// 表示範囲の下端に寄せる（IME候補ウィンドウ位置用）。
    pub(crate) fn terminal_cursor_cell(&self) -> Option<(usize, usize)> {
        let session = self.terminal.session()?;
        let (col, row) = session.term.cursor();
        let view_row =
            (row + session.effective_scroll_offset()).min(session.term.rows().saturating_sub(1));
        Some((col, view_row))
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
    fn encode_arrow_alternative_names() {
        for (key, expected) in [
            ("arrowup", b"\x1b[A".as_slice()),
            ("arrowdown", b"\x1b[B".as_slice()),
            ("arrowright", b"\x1b[C".as_slice()),
            ("arrowleft", b"\x1b[D".as_slice()),
            ("home", b"\x1b[H".as_slice()),
            ("end", b"\x1b[F".as_slice()),
        ] {
            assert_eq!(
                encode_key(&key_event(key, false, false, false), false),
                Some(expected.to_vec()),
                "{key}"
            );
        }
    }

    #[test]
    fn word_selection_picks_word() {
        let mut session = make_session(1, 1, "sh".to_string(), 20, 3, None, None, None, None);
        session.term.feed(b"echo hello world");
        let line = session.view_start_line();
        assert_eq!(word_selection(&session, (line, 7)), ((line, 5), (line, 9)));
        // 空白上はそのセルだけ
        assert_eq!(word_selection(&session, (line, 4)), ((line, 4), (line, 4)));
        session.selection = Some(word_selection(&session, (line, 12)));
        assert_eq!(selection_text(&session).unwrap(), "world");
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

    #[test]
    fn wide_chars_break_runs() {
        assert!(run_can_merge(1, 1));
        assert!(!run_can_merge(2, 1));
        assert!(!run_can_merge(1, 2));
        assert!(!run_can_merge(2, 2));
        assert!(!run_can_merge(0, 1));
    }

    #[test]
    fn sanitize_paste_strips_controls() {
        assert_eq!(
            sanitize_paste("echo hi\u{1b}[201~\u{3}\u{4}\u{7f}\u{85}\n\tok"),
            "echo hi[201~\n\tok"
        );
        assert_eq!(sanitize_paste("a\u{202e}b"), "ab");
    }

    #[test]
    fn mode_replay_recovers_modes() {
        let dropped = b"hello\x1b[?1049h\x1b[?2004h\x1b[?1000;1006h\x1b[31m\x1b]0;title\x07world";
        let replay = extract_mode_replay(dropped);
        let text = String::from_utf8_lossy(&replay.bytes);
        assert!(text.contains("\x1b[?1049h"), "{text:?}");
        assert!(text.contains("\x1b[?2004h"), "{text:?}");
        assert!(text.contains("\x1b[?1000h"), "{text:?}");
        assert!(text.contains("\x1b[?1006h"), "{text:?}");
        assert!(text.contains("\x1b[31m"), "{text:?}");
        assert!(text.contains("title"), "{text:?}");
        assert_eq!(replay.state, DropState::Ground);
        // 最後の状態が勝つ
        let replay = extract_mode_replay(b"\x1b[?2004h\x1b[?2004l");
        assert!(String::from_utf8_lossy(&replay.bytes).contains("\x1b[?2004l"));
        // RISより前のモードは無効
        let replay = extract_mode_replay(b"\x1b[?1049h\x1bc");
        let text = String::from_utf8_lossy(&replay.bytes);
        assert!(text.contains("\x1bc"), "{text:?}");
        assert!(!text.contains("1049"), "{text:?}");
    }

    #[test]
    fn resync_skip_handles_split_sequences() {
        // CSIの途中で切れたら残骸を飛ばす
        let replay = extract_mode_replay(b"abc\x1b[?10");
        assert_eq!(replay.state, DropState::Csi);
        assert_eq!(resync_skip(replay.state, b"49hhello"), 3);
        // UTF-8の途中で切れたら継続バイトを飛ばす
        let replay = extract_mode_replay("あ".as_bytes()[..1].as_ref());
        assert_eq!(replay.state, DropState::Utf8);
        assert_eq!(resync_skip(replay.state, &[0x81, 0x82, b'a']), 2);
        // OSCの途中で切れたら終端まで飛ばす
        let replay = extract_mode_replay(b"\x1b]0;tit");
        assert_eq!(replay.state, DropState::Osc);
        assert_eq!(resync_skip(replay.state, b"le\x07hi"), 3);
    }

    #[test]
    fn input_queue_caps_and_front() {
        let mut session = make_session(1, 1, "sh".to_string(), 80, 24, None, None, None, None);
        let big = vec![b'a'; INPUT_QUEUE_CAP + 10];
        assert_eq!(session.queue_input(&big), INPUT_QUEUE_CAP);
        assert_eq!(session.queue_input(b"x"), 0);
        session.clear_input_queue();
        session.queue_input(b"paste");
        session.queue_input_front(b"\x1b[I");
        let queued: Vec<u8> = session.input_queue.iter().flatten().copied().collect();
        assert_eq!(queued, b"\x1b[Ipaste");
    }

    #[test]
    fn terminal_cwd_prefers_project_root() {
        let base =
            std::env::temp_dir().join(format!("sagami-code-term-cwd-test-{}", std::process::id()));
        let root = base.join("project");
        let outside = base.join("outside");
        let home = base.join("home");
        for dir in [&root, &outside, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let saved = root.to_string_lossy().into_owned();
        // エクスプローラーのルートが最優先
        assert_eq!(
            choose_terminal_cwd(Some(&root), "", Some(&outside), Some(home.clone())),
            Some(root.clone())
        );
        // ルート未設定（エクスプローラー未オープン）でも保存済みルート優先。
        // プロジェクト外ファイルのフォルダにはしない
        assert_eq!(
            choose_terminal_cwd(None, &saved, Some(&outside), Some(home.clone())),
            Some(root.clone())
        );
        // 保存済みルートが消えていればファイルのフォルダへフォールバック
        assert_eq!(
            choose_terminal_cwd(
                None,
                &base.join("missing").to_string_lossy(),
                Some(&outside),
                Some(home.clone())
            ),
            Some(outside.clone())
        );
        // ルートもファイルも無ければホーム
        assert_eq!(
            choose_terminal_cwd(None, "", None, Some(home.clone())),
            Some(home.clone())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_osc7() {
        assert_eq!(
            parse_osc7_cwd("file://localhost/home/mi/my%20dir"),
            Some(PathBuf::from("/home/mi/my dir"))
        );
        assert_eq!(parse_osc7_cwd("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(parse_osc7_cwd("https://example.com"), None);
    }

    #[test]
    fn encode_more_keys() {
        assert_eq!(
            encode_key(&key_event("f13", false, false, false), false),
            Some(b"\x1b[25~".to_vec())
        );
        assert_eq!(
            encode_key(&key_event("-", true, false, false), false),
            Some(vec![0x1f])
        );
        assert_eq!(
            encode_key(&key_event("@", true, false, false), false),
            Some(vec![0x00])
        );
        // Win/Cmd併用は送らない
        let mut event = key_event("c", true, false, false);
        event.keystroke.modifiers.platform = true;
        assert_eq!(encode_key(&event, false), None);
    }

    #[test]
    fn selection_alt_screen_and_combining() {
        let mut session = make_session(1, 1, "sh".to_string(), 10, 3, None, None, None, None);
        session.term.feed("main".as_bytes());
        session.term.feed(b"\x1b[?1049h");
        session.term.feed("e\u{301} alt".as_bytes());
        assert!(session.term.is_alt_screen());
        assert_eq!(session.effective_scroll_offset(), 0);
        session.scroll_offset = 5;
        assert_eq!(session.effective_scroll_offset(), 0);
        let start = session.view_start_line();
        session.selection = Some(((start, 0), (start, 9)));
        let text = selection_text(&session).unwrap();
        assert!(text.contains("e\u{301} alt"), "{text:?}");
        assert!(!text.contains("main"), "{text:?}");
    }

    #[test]
    fn selection_autoscroll_speed_directions() {
        // 中央付近は動かない
        assert_eq!(selection_autoscroll_speed(100.0, 200.0, 20.0), 0.0);
        // 上端付近・外は過去へ（正）、離れるほど速い
        let near = selection_autoscroll_speed(10.0, 200.0, 20.0);
        let far = selection_autoscroll_speed(-100.0, 200.0, 20.0);
        assert!(near > 0.0 && far > near);
        // 下端付近・外は現在へ（負）
        assert!(selection_autoscroll_speed(195.0, 200.0, 20.0) < 0.0);
        assert!(selection_autoscroll_speed(300.0, 200.0, 20.0) < 0.0);
        // 上限
        assert_eq!(selection_autoscroll_speed(-10000.0, 200.0, 20.0), 60.0);
        assert_eq!(selection_autoscroll_speed(10000.0, 200.0, 20.0), -60.0);
    }
}
