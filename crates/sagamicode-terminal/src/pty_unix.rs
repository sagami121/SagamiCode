//! Unix PTY: openpty + Command（pre_exec で setsid / TIOCSCTTY）。
//!
//! - master/slave とその複製は全て FD_CLOEXEC（子へ余分なfdを漏らさない。
//!   slave が子に残ると終了後もEOFにならない）。
//! - 書き込みは共通の非同期キュー、読み取りは上限付きチャネル
//!   （`pty.rs` 参照）。
//! - kill はプロセスグループ全体へ送るが、リーダー終了後に
//!   PGIDが再利用されていたら無関係なプロセスを殺さないよう確認する。

use std::fs::File;
use std::io;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use super::{PtyConfig, WriteQueue, spawn_reader};

pub struct Inner {
    child: Mutex<Child>,
    writer: WriteQueue,
    /// リサイズ（TIOCSWINSZ）用の master 複製。
    control: File,
    pid: u32,
    /// spawn直後のリーダーの開始時刻（Linuxのみ。PGID再利用検知用）。
    leader_start: Option<u64>,
    /// 終了コードのキャッシュ（回収済みかどうかも兼ねる）。
    exited: Mutex<Option<i32>>,
    /// kill 済み（2回目以降はシグナルを送らない＝PGID再利用対策）。
    killed: Mutex<bool>,
}

fn set_cloexec(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: 有効な fd への F_GETFD/F_SETFD。
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// CLOEXEC付きで fd を複製する。
fn dup_cloexec(file: &File) -> io::Result<File> {
    // SAFETY: 有効な fd への F_DUPFD_CLOEXEC。
    let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl が返した有効な fd の所有権を引き取る。
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Linux: /proc/<pid>/stat の starttime（第22フィールド）。
/// PIDが再利用されると値が変わるので同一プロセス確認に使える。
#[cfg(target_os = "linux")]
fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm は括弧内に空白・括弧を含み得るので最後の ')' の後から数える。
    let after_comm = stat.rsplit_once(')')?.1;
    // after_comm の先頭フィールドは state（全体の第3）。
    after_comm
        .split_whitespace()
        .nth(22 - 3)
        .and_then(|v| v.parse().ok())
}

#[cfg(not(target_os = "linux"))]
fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

pub fn spawn(config: &PtyConfig) -> io::Result<(Inner, Receiver<Vec<u8>>)> {
    let winsize = libc::winsize {
        ws_row: config.rows,
        ws_col: config.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let (mut master, mut slave): (libc::c_int, libc::c_int) = (-1, -1);
    // SAFETY: openpty に有効なポインタを渡している。失敗時は -1 が返る。
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            // macOSでは *mut winsize、Linuxでは *const winsize が期待される。
            &winsize as *const libc::winsize as *mut libc::winsize,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty が返した有効な fd の所有権を引き取る。
    let master_file = unsafe { File::from_raw_fd(master) };
    let slave_file = unsafe { File::from_raw_fd(slave) };
    // 子プロセスへ master/slave を漏らさない（0/1/2 への複製は
    // std が dup2 するので CLOEXEC の影響を受けない）。
    set_cloexec(master_file.as_raw_fd())?;
    set_cloexec(slave_file.as_raw_fd())?;

    let stdin = dup_cloexec(&slave_file)?;
    let stdout = dup_cloexec(&slave_file)?;
    let stderr = dup_cloexec(&slave_file)?;

    let mut cmd = Command::new(&config.command);
    cmd.args(&config.args)
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    if let Some(cwd) = &config.cwd {
        cmd.current_dir(cwd);
    }
    for (key, value) in config.effective_env() {
        cmd.env(key, value);
    }
    let slave_fd = slave_file.as_raw_fd();
    let master_fd = master_file.as_raw_fd();
    // SAFETY: pre_exec は fork 後・exec 前に子プロセスで呼ばれる。
    // ここでは async-signal-safe な libc 呼び出しだけを行う。
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(slave_fd, libc::TIOCSCTTY as libc::c_ulong, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            // 制御端末にした後、元の fd は閉じる（0/1/2 に複製済み。
            // CLOEXEC でも exec 時には閉じるが、念のため）。
            if slave_fd > 2 {
                libc::close(slave_fd);
            }
            if master_fd > 2 {
                libc::close(master_fd);
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    let pid = child.id();
    let leader_start = process_start_time(pid);
    // 親側の slave は閉じる（開いたままだと子終了後も EOF にならない）
    drop(slave_file);

    // 読み取り・リサイズ用に master を複製する（全て CLOEXEC）。
    // 失敗したら子を残さない。
    let setup = (|| -> io::Result<(WriteQueue, File, Receiver<Vec<u8>>)> {
        let reader = dup_cloexec(&master_file)?;
        let control = dup_cloexec(&master_file)?;
        let writer = WriteQueue::spawn(master_file)?;
        let rx = spawn_reader(reader)?;
        Ok((writer, control, rx))
    })();
    let (writer, control, rx) = match setup {
        Ok(parts) => parts,
        Err(e) => {
            let mut child = child;
            // SAFETY: spawn した子のプロセスグループへの終了要求。
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };

    Ok((
        Inner {
            child: Mutex::new(child),
            writer,
            control,
            pid,
            leader_start,
            exited: Mutex::new(None),
            killed: Mutex::new(false),
        },
        rx,
    ))
}

impl Inner {
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        self.writer.write(data)
    }

    pub fn pending_write_bytes(&self) -> usize {
        self.writer.pending_bytes()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let winsize = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: 有効な master fd への TIOCSWINSZ。
        // カーネルが前景プロセスグループへ SIGWINCH を送る。
        let rc = unsafe {
            libc::ioctl(
                self.control.as_raw_fd(),
                libc::TIOCSWINSZ as libc::c_ulong,
                &winsize,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// プロセスグループへシグナルを送ってよいか。
    ///
    /// リーダーが未回収なら PGID は再利用され得ない（ゾンビが
    /// PIDを保持する）ので常に可。回収済みの場合は、グループが
    /// まだ存在し、かつ同番号のリーダーが別プロセスとして
    /// 生まれ直していない場合だけ可（Linuxは開始時刻で確認）。
    fn group_signal_safe(&self, leader_reaped: bool) -> bool {
        if !leader_reaped {
            return true;
        }
        // SAFETY: 存在確認（シグナル0）。ESRCHならグループは無い。
        let exists = unsafe { libc::kill(-(self.pid as libc::pid_t), 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        match (self.leader_start, process_start_time(self.pid)) {
            // 同番号のプロセスが居て開始時刻が違う＝再利用された別物。
            (Some(start), Some(now)) => start == now,
            // リーダー自体は消えたがグループメンバーが残っている。
            _ => true,
        }
    }

    fn signal_group(&self, signal: libc::c_int, leader_reaped: bool) {
        if self.group_signal_safe(leader_reaped) {
            // SAFETY: 上の確認を通過したプロセスグループへの送信。
            // 既に空なら ESRCH で無害。
            unsafe { libc::kill(-(self.pid as libc::pid_t), signal) };
        }
    }

    pub fn kill(&self) -> io::Result<()> {
        {
            let mut killed = self.killed.lock().unwrap_or_else(|e| e.into_inner());
            if *killed {
                return Ok(());
            }
            *killed = true;
        }
        self.writer.close();
        let leader_reaped = matches!(self.try_wait(), Ok(Some(_)));
        // プロセスグループ全体へ SIGHUP（シェルのジョブも巻き込む）、
        // 続けて SIGKILL で HUPを無視する孫も確実に落とす。
        self.signal_group(libc::SIGHUP, leader_reaped);
        self.signal_group(libc::SIGKILL, leader_reaped);
        if leader_reaped {
            return Ok(());
        }
        // 終了確認は短時間だけ（UIを止めない）。SIGKILL後は通常
        // すぐ回収できる。残りは try_wait / wait_timeout 側で拾う。
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match self.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(None) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "PTY child did not exit promptly after kill",
                    ));
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        {
            let exited = self.exited.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(code) = *exited {
                return Ok(Some(code));
            }
        }
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        match child.try_wait()? {
            None => Ok(None),
            Some(status) => {
                use std::os::unix::process::ExitStatusExt;
                let code = match status.code() {
                    Some(code) => code,
                    None => 128 + status.signal().unwrap_or(0),
                };
                *self.exited.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
                Ok(Some(code))
            }
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // PtySession の Drop でも kill するが、単体でも子を残さない。
        let _ = self.kill();
    }
}
