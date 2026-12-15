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

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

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
        pub fn resize(&self, _cols: u16, _rows: u16) -> io::Result<()> {
            Ok(())
        }
        pub fn kill(&self) {}
        pub fn try_wait(&self) -> io::Result<Option<i32>> {
            Ok(Some(0))
        }
        pub fn pid(&self) -> u32 {
            0
        }
    }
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
            cols: cols.max(1),
            rows: rows.max(1),
        }
    }

    /// 既定シェル（Unix: $SHELL か /bin/sh、Windows: %COMSPEC% か cmd.exe）。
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
        self.cols = cols.max(1);
        self.rows = rows.max(1);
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
}

/// 既定シェルのコマンド名/パス。
pub fn default_shell() -> OsString {
    #[cfg(windows)]
    {
        std::env::var_os("COMSPEC").unwrap_or_else(|| OsString::from("cmd.exe"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/sh"))
    }
}

/// 起動中のPTYセッション。
///
/// 出力は spawn 時に返る [`Receiver<Vec<u8>>`] へ別スレッドから届く。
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
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        self.inner.write(data)
    }

    /// PTYサイズ変更を通知する（Unix: TIOCSWINSZ、Windows: ResizePseudoConsole）。
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.inner.resize(cols, rows)?;
        self.cols = cols;
        self.rows = rows;
        Ok(())
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// 子プロセスツリーを確実に終了させる（Unix: プロセスグループへ
    /// SIGHUP+SIGKILL、Windows: ジョブオブジェクト＋TerminateProcess）。
    pub fn kill(&mut self) {
        self.inner.kill();
    }

    /// 終了していれば終了コードを返す。実行中は None。
    /// シグナル終了（Unix）は 128+シグナル番号。
    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        self.inner.try_wait()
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
        self.inner.kill();
    }
}
