//! PTYセッション（Windows: ConPTY / Unix: openpty）。
//!
//! ```no_run
//! use sagamicode_terminal::{PtyConfig, PtySession, Terminal};
//!
//! let (mut session, rx) = PtySession::spawn(PtyConfig::shell(80, 24)).unwrap();
//! let mut term = Terminal::new(80, 24);
//! session.write(b"echo hi\r").unwrap();
//! while let Ok(chunk) = rx.recv() {
//!     term.feed(&chunk);
//!     let responses = term.take_responses();
//!     if !responses.is_empty() {
//!         let _ = session.write(&responses);
//!     }
//! }
//! ```
//!
//! 入出力はどちらも上限付きで、UIスレッドをブロックしない:
//!
//! - 出力チャネルは [`OUTPUT_CHANNEL_CAPACITY`] チャンクまで。満杯のとき
//!   読み取りスレッドが止まってPTY側に背圧がかかる（捨てないので
//!   代替画面の出入り等のモード切替シーケンスを失わない）。UIは
//!   受け取った分を処理し続けること（止めると子も止まる）。
//! - 書き込みは専用スレッド＋上限付きキュー経由。[`PtySession::write`]
//!   はキューへ入れるだけで即座に返り、キューが満杯なら
//!   `ErrorKind::WouldBlock` を返す（部分的に入ることはない）。

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
#[path = "pty_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "pty_windows.rs"]
mod platform;
#[cfg(not(any(unix, windows)))]
mod platform {
    use super::*;
    pub struct Inner;
    pub fn spawn(_config: &PtyConfig) -> io::Result<(Inner, Receiver<Vec<u8>>)> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PTY is not supported on this platform",
        ))
    }
    impl Inner {
        pub fn write(&self, _data: &[u8]) -> io::Result<()> {
            Ok(())
        }
        pub fn pending_write_bytes(&self) -> usize {
            0
        }
        pub fn resize(&self, _cols: u16, _rows: u16) -> io::Result<()> {
            Ok(())
        }
        pub fn kill(&self) -> io::Result<()> {
            Ok(())
        }
        pub fn try_wait(&self) -> io::Result<Option<i32>> {
            Ok(Some(0))
        }
        pub fn pid(&self) -> u32 {
            0
        }
    }
}

/// 出力チャネルの上限チャンク数（1チャンク最大8KiBなので最大約512KiB）。
/// 満杯時は読み取りスレッドがブロックして子プロセスへ背圧をかける。
pub const OUTPUT_CHANNEL_CAPACITY: usize = 64;
/// 書き込みキューの上限バイト数。これを超える書き込みは
/// `WouldBlock` で拒否される（ただし空のキューへの単発の大きな
/// 書き込み（大きな貼り付け等）は1回分だけ受け付ける）。
pub const WRITE_QUEUE_CAPACITY_BYTES: usize = 1024 * 1024;
/// PTYサイズの上限（Terminal側のグリッド上限と揃える）。
pub const MAX_PTY_COLS: u16 = 512;
pub const MAX_PTY_ROWS: u16 = 512;

// ---- 非同期書き込みキュー ----

struct WriteQueueState {
    queue: VecDeque<Vec<u8>>,
    queued_bytes: usize,
    closed: bool,
    /// 書き込みスレッドで起きたエラー（以降の write はこれを返す）。
    error: Option<io::ErrorKind>,
}

/// PTYへの書き込みを専用スレッドで行う上限付きキュー。
/// UIスレッドがパイプ満杯で固まるのを防ぐ。
pub(crate) struct WriteQueue {
    state: Arc<(Mutex<WriteQueueState>, Condvar)>,
}

impl WriteQueue {
    /// `writer` を所有する書き込みスレッドを起動する。
    pub(crate) fn spawn(mut writer: File) -> io::Result<WriteQueue> {
        let state = Arc::new((
            Mutex::new(WriteQueueState {
                queue: VecDeque::new(),
                queued_bytes: 0,
                closed: false,
                error: None,
            }),
            Condvar::new(),
        ));
        let thread_state = Arc::clone(&state);
        std::thread::Builder::new()
            .name("sagamicode-pty-writer".to_string())
            .spawn(move || {
                loop {
                    let chunk = {
                        let (lock, condvar) = &*thread_state;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(chunk) = guard.queue.pop_front() {
                                // queued_bytes は書き終わるまで減らさない
                                // （書き込み中の分も上限に数える）。
                                break Some(chunk);
                            }
                            if guard.closed {
                                break None;
                            }
                            guard = condvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let Some(chunk) = chunk else { return };
                    match writer.write_all(&chunk).and_then(|()| writer.flush()) {
                        Ok(()) => {
                            let (lock, _) = &*thread_state;
                            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                            guard.queued_bytes = guard.queued_bytes.saturating_sub(chunk.len());
                        }
                        Err(e) => {
                            // 以降は書けない。溜まった分を捨ててエラーを保持し、
                            // 次の write() で呼び出し側へ知らせる。
                            let (lock, _) = &*thread_state;
                            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                            guard.queue.clear();
                            guard.queued_bytes = 0;
                            guard.error = Some(e.kind());
                            guard.closed = true;
                            return;
                        }
                    }
                }
            })?;
        Ok(WriteQueue { state })
    }

    /// キューへ入れるだけ（ブロックしない）。満杯なら `WouldBlock`。
    /// データは全部入るか全く入らないかのどちらか。
    pub(crate) fn write(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let (lock, condvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(kind) = guard.error {
            return Err(io::Error::new(kind, "PTY write failed"));
        }
        if guard.closed {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "PTY is closed"));
        }
        // 空キューへの単発書き込みは上限を超えても受け付ける
        // （大きな貼り付けを丸ごと拒否しないため。メモリは呼び出し側が
        // 既に確保した分だけ）。
        if guard.queued_bytes > 0
            && guard.queued_bytes.saturating_add(data.len()) > WRITE_QUEUE_CAPACITY_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "PTY write queue is full",
            ));
        }
        guard.queued_bytes += data.len();
        guard.queue.push_back(data.to_vec());
        condvar.notify_one();
        Ok(())
    }

    pub(crate) fn pending_bytes(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock().unwrap_or_else(|e| e.into_inner()).queued_bytes
    }

    /// 新規書き込みを止める（溜まった分は書き込みスレッドが流し切る。
    /// ただし kill 時は子が死んで書き込み自体がエラーになる）。
    pub(crate) fn close(&self) {
        let (lock, condvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        condvar.notify_all();
    }
}

impl Drop for WriteQueue {
    fn drop(&mut self) {
        // 書き込みスレッドを残さない（溜まった分は流し切ってから終わる）。
        self.close();
    }
}

/// 出力読み取りスレッドを起動し、上限付きチャネルで返す。
/// チャネル満杯時は送信でブロック＝子へ背圧（出力は捨てない）。
pub(crate) fn spawn_reader(mut reader: File) -> io::Result<Receiver<Vec<u8>>> {
    let (tx, rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) = sync_channel(OUTPUT_CHANNEL_CAPACITY);
    std::thread::Builder::new()
        .name("sagamicode-pty-reader".to_string())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    // 子終了後は Linux で EIO が返る。EOF として扱う。
                    Err(_) => break,
                }
            }
        })?;
    Ok(rx)
}

/// PTYで起動するコマンドの設定。
#[derive(Debug, Clone)]
pub struct PtyConfig {
    pub command: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// 追加・上書きする環境変数。TERM / COLORTERM は未指定なら自動で入る。
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

impl PtyConfig {
    pub fn new(command: impl AsRef<OsStr>, cols: u16, rows: u16) -> Self {
        PtyConfig {
            command: command.as_ref().to_os_string(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            cols: cols.clamp(1, MAX_PTY_COLS),
            rows: rows.clamp(1, MAX_PTY_ROWS),
        }
    }

    /// 既定シェル（Unix: $SHELL か /bin/sh、Windows: %COMSPEC% か
    /// %SystemRoot%\System32\cmd.exe）。
    pub fn shell(cols: u16, rows: u16) -> Self {
        Self::new(default_shell(), cols, rows)
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    pub fn size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols.clamp(1, MAX_PTY_COLS);
        self.rows = rows.clamp(1, MAX_PTY_ROWS);
        self
    }

    /// TERM 等の既定値を補った環境変数一覧。
    pub(crate) fn effective_env(&self) -> Vec<(OsString, OsString)> {
        let mut env = self.env.clone();
        let has = |env: &[(OsString, OsString)], key: &str| env.iter().any(|(k, _)| k == key);
        if !has(&env, "TERM") {
            env.push(("TERM".into(), "xterm-256color".into()));
        }
        if !has(&env, "COLORTERM") {
            env.push(("COLORTERM".into(), "truecolor".into()));
        }
        env
    }

    /// フィールドを直接書き換えられた場合も含め、起動前に正規化する。
    fn normalized(mut self) -> io::Result<Self> {
        if self.command.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PTY command is empty",
            ));
        }
        self.cols = self.cols.clamp(1, MAX_PTY_COLS);
        self.rows = self.rows.clamp(1, MAX_PTY_ROWS);
        Ok(self)
    }
}

/// 既定シェルのコマンドパス。
///
/// 裸の `cmd.exe` のような相対名は返さない（CreateProcessW の検索順では
/// カレントディレクトリが優先され、作業フォルダに置かれた同名exeを
/// 掴む恐れがある）。環境変数が壊れている場合も絶対パスの既定値へ倒す。
pub fn default_shell() -> OsString {
    #[cfg(windows)]
    {
        if let Some(comspec) = std::env::var_os("COMSPEC") {
            let path = PathBuf::from(&comspec);
            if path.is_absolute() && path.is_file() {
                return comspec;
            }
        }
        let system_root = std::env::var_os("SystemRoot")
            .filter(|v| Path::new(v).is_absolute())
            .unwrap_or_else(|| OsString::from(r"C:\Windows"));
        PathBuf::from(system_root)
            .join("System32")
            .join("cmd.exe")
            .into_os_string()
    }
    #[cfg(not(windows))]
    {
        if let Some(shell) = std::env::var_os("SHELL") {
            let path = PathBuf::from(&shell);
            if path.is_absolute() && path.is_file() {
                return shell;
            }
        }
        OsString::from("/bin/sh")
    }
}

/// 起動中のPTYセッション。
///
/// 出力は spawn 時に返る [`Receiver<Vec<u8>>`] へ別スレッドから届く
/// （上限付きチャネル。満杯時は子へ背圧がかかる）。
/// 子プロセスが終了して出力が尽きるとチャネルは閉じる。
/// Drop 時に子プロセス（プロセスツリー）を終了させる。
pub struct PtySession {
    inner: platform::Inner,
    cols: u16,
    rows: u16,
}

impl PtySession {
    /// コマンドをPTYで起動する。戻り値の Receiver に出力バイトが届く。
    pub fn spawn(config: PtyConfig) -> io::Result<(Self, Receiver<Vec<u8>>)> {
        let config = config.normalized()?;
        let (cols, rows) = (config.cols, config.rows);
        let (inner, rx) = platform::spawn(&config)?;
        Ok((PtySession { inner, cols, rows }, rx))
    }

    /// 簡易版: コマンド・引数・作業ディレクトリ・サイズだけ指定。
    pub fn spawn_simple(
        command: impl AsRef<OsStr>,
        args: &[&str],
        cwd: Option<PathBuf>,
        cols: u16,
        rows: u16,
    ) -> io::Result<(Self, Receiver<Vec<u8>>)> {
        let mut config = PtyConfig::new(command, cols, rows).args(args.iter().copied());
        if let Some(cwd) = cwd {
            config = config.cwd(cwd);
        }
        Self::spawn(config)
    }

    /// 既定シェルを起動する。
    pub fn spawn_shell(
        cwd: Option<PathBuf>,
        cols: u16,
        rows: u16,
    ) -> io::Result<(Self, Receiver<Vec<u8>>)> {
        let mut config = PtyConfig::shell(cols, rows);
        if let Some(cwd) = cwd {
            config = config.cwd(cwd);
        }
        Self::spawn(config)
    }

    /// 入力バイトを書き込む（キー入力・エスケープシーケンス等）。
    ///
    /// 専用スレッドの上限付きキューへ入れるだけなのでブロックしない。
    /// `Ok` は「キューに入った」意味で、実際にPTYへ書けたかは後続の
    /// `write` のエラーで分かる。キュー満杯時は `WouldBlock`
    /// （そのデータは一切入っていないので、間を置いて再送してよい）。
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        self.inner.write(data)
    }

    /// 書き込みキューに溜まっているバイト数（背圧の目安）。
    pub fn pending_write_bytes(&self) -> usize {
        self.inner.pending_write_bytes()
    }

    /// PTYサイズ変更を通知する（Unix: TIOCSWINSZ、Windows: ResizePseudoConsole）。
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let cols = cols.clamp(1, MAX_PTY_COLS);
        let rows = rows.clamp(1, MAX_PTY_ROWS);
        self.inner.resize(cols, rows)?;
        self.cols = cols;
        self.rows = rows;
        Ok(())
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// 子プロセスツリーへ終了を要求する（Unix: プロセスグループへ
    /// SIGHUP+SIGKILL、Windows: ジョブオブジェクト＋TerminateProcess）。
    ///
    /// UIスレッドを長く止めないよう、終了確認の待ちは最大でも
    /// 250ms程度に抑える。確実に終了を待ちたい場合は
    /// [`Self::wait_timeout`] を併用すること。
    pub fn kill(&mut self) {
        let _ = self.inner.kill();
    }

    /// [`Self::kill`] のエラー返却版。終了要求自体の失敗や、
    /// 短時間待っても終了しなかった場合（`TimedOut`。要求自体は
    /// 出ている）を返す。
    pub fn kill_checked(&mut self) -> io::Result<()> {
        self.inner.kill()
    }

    /// 終了していれば終了コードを返す。実行中は None。
    /// シグナル終了（Unix）は 128+シグナル番号。
    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        self.inner.try_wait()
    }

    /// 最大 `timeout` だけ終了を待つ。タイムアウト時は `Ok(None)`。
    pub fn wait_timeout(&self, timeout: Duration) -> io::Result<Option<i32>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_wait()? {
                return Ok(Some(code));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5).min(timeout));
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.try_wait(), Ok(None))
    }

    pub fn pid(&self) -> u32 {
        self.inner.pid()
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.inner.kill();
    }
}
