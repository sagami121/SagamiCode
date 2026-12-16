//! Unix PTY: openpty + Command（pre_exec で setsid / TIOCSCTTY）。

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

use super::PtyConfig;

pub struct Inner {
    child: Mutex<Child>,
    writer: Mutex<File>,
    pid: u32,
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
            std::ptr::null(),
            &winsize,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty が返した有効な fd の所有権を引き取る。
    let master_file = unsafe { File::from_raw_fd(master) };
    let slave_file = unsafe { File::from_raw_fd(slave) };

    let stdin = slave_file.try_clone()?;
    let stdout = slave_file.try_clone()?;
    let stderr = slave_file.try_clone()?;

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
            if libc::ioctl(slave_fd, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            // 制御端末にした後、元の fd は閉じる（0/1/2 に複製済み）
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
    // 親側の slave は閉じる（開いたままだと子終了後も EOF にならない）
    drop(slave_file);

    // 読み取り用に master を複製し、別スレッドでチャネルへ流す
    // SAFETY: dup は有効な fd に対して呼んでいる。
    let reader_fd = unsafe { libc::dup(master_file.as_raw_fd()) };
    if reader_fd < 0 {
        let mut child = child;
        let _ = child.kill();
        return Err(io::Error::last_os_error());
    }
    // SAFETY: dup が返した有効な fd の所有権を引き取る。
    let mut reader = unsafe { File::from_raw_fd(reader_fd) };
    let (tx, rx) = channel::<Vec<u8>>();
    let reader_thread = std::thread::Builder::new()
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
        });
    if let Err(e) = reader_thread {
        // 読み取りスレッドを作れなければ子も残さない（ゾンビ防止）
        let mut child = child;
        // SAFETY: spawn した子のプロセスグループへの終了要求。
        unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }

    Ok((
        Inner {
            child: Mutex::new(child),
            writer: Mutex::new(master_file),
            pid,
        },
        rx,
    ))
}

impl Inner {
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        writer.write_all(data)?;
        writer.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let winsize = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: 有効な master fd への TIOCSWINSZ。
        // カーネルが前景プロセスグループへ SIGWINCH を送る。
        let rc = unsafe { libc::ioctl(writer.as_raw_fd(), libc::TIOCSWINSZ, &winsize) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn kill(&self) {
        // プロセスグループ全体へ SIGHUP（シェルのジョブも巻き込む）、
        // リーダーは SIGKILL で確実に落とし、HUPを無視して残った
        // グループメンバー（nohup等）も最後に SIGKILL する。
        // SAFETY: pid は spawn した子のもの。既に終了していれば ESRCH で無害。
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGHUP);
        }
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // SAFETY: 同上。グループが空なら ESRCH で無害。
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL);
        }
    }

    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        match child.try_wait()? {
            None => Ok(None),
            Some(status) => {
                use std::os::unix::process::ExitStatusExt;
                let code = match status.code() {
                    Some(code) => code,
                    None => 128 + status.signal().unwrap_or(0),
                };
                Ok(Some(code))
            }
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}
