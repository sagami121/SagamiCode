//! Windows PTY: ConPTY（CreatePseudoConsole）＋ジョブオブジェクト。
//! 出力パイプは子終了だけではEOFにならないため、終了監視スレッドが
//! プロセス終了時に ClosePseudoConsole して読み取りを終わらせる。
//!
//! 必要な windows-sys feature は Cargo.toml に明記:
//! Win32_Foundation / Win32_Security（CreatePipe・CreateProcessW のゲート）/
//! Win32_System_Console / Win32_System_JobObjects /
//! Win32_System_Pipes / Win32_System_Threading。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    ResumeThread, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::PtyConfig;

/// 所有権付き HANDLE。Drop で CloseHandle する。
struct OwnedHandle(HANDLE);

// HANDLE はスレッド間で受け渡し・同時使用が可能（Win32 の仕様）。
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 as isize != -1 {
            // SAFETY: 所有している有効なハンドルを1回だけ閉じる。
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct Inner {
    writer: Mutex<File>,
    /// 疑似コンソール。終了監視スレッドと共有する（1回だけ閉じる）。
    hpc: Arc<Mutex<Option<HPCON>>>,
    process: OwnedHandle,
    job: Mutex<Option<OwnedHandle>>,
    pid: u32,
    exited: Mutex<Option<i32>>,
}

/// 疑似コンソールを1回だけ閉じる。旧Windowsでは出力パイプが
/// 排出されるまでブロックし得るため、呼び出し側は読み取りが
/// 続いていること（読み取りスレッドがチャネルへ流し続ける）。
fn close_pseudo_console(hpc: &Arc<Mutex<Option<HPCON>>>) {
    if let Ok(mut guard) = hpc.lock()
        && let Some(hpc) = guard.take()
    {
        // SAFETY: 作成済み疑似コンソールを1回だけ閉じる。
        unsafe { ClosePseudoConsole(hpc) };
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// CommandLineToArgvW の規則で1引数を引用する。
fn quote_arg(arg: &std::ffi::OsStr) -> OsString {
    let s = arg.to_string_lossy();
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return arg.to_os_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in s.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    OsString::from(out)
}

/// 現在の環境に config の上書きを適用した環境ブロック（UTF-16、二重NUL終端）。
fn env_block(config: &PtyConfig) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (key, value) in config.effective_env() {
        let key_str = key.to_string_lossy().to_string();
        if let Some(slot) = vars
            .iter_mut()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(&key_str))
        {
            slot.1 = value;
        } else {
            vars.push((key, value));
        }
    }
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in &vars {
        block.extend(key.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

pub fn spawn(config: &PtyConfig) -> io::Result<(Inner, Receiver<Vec<u8>>)> {
    // 入力パイプ（親→ConPTY）と出力パイプ（ConPTY→親）
    let (mut input_read, mut input_write): (HANDLE, HANDLE) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut output_read, mut output_write): (HANDLE, HANDLE) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: 有効な出力ポインタを渡している。セキュリティ属性は既定（継承不可）。
    unsafe {
        if CreatePipe(&mut input_read, &mut input_write, std::ptr::null(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        if CreatePipe(&mut output_read, &mut output_write, std::ptr::null(), 0) == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(input_read);
            CloseHandle(input_write);
            return Err(err);
        }
    }
    let input_read = OwnedHandle(input_read);
    let input_write = OwnedHandle(input_write);
    let output_read = OwnedHandle(output_read);
    let output_write = OwnedHandle(output_write);

    let size = COORD {
        X: config.cols.min(i16::MAX as u16) as i16,
        Y: config.rows.min(i16::MAX as u16) as i16,
    };
    let mut hpc: HPCON = 0;
    // SAFETY: パイプのConPTY側端とサイズを渡している。
    let hr =
        unsafe { CreatePseudoConsole(size, input_read.raw(), output_write.raw(), 0, &mut hpc) };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "CreatePseudoConsole failed: HRESULT {hr:#010x}"
        )));
    }

    // ジョブオブジェクト（KILL_ON_JOB_CLOSE）でプロセスツリーごと落とせるようにする。
    // 失敗しても起動自体は続行する（kill は TerminateProcess にフォールバック）。
    // SAFETY: 名前なしジョブの作成。
    let job = unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            None
        } else {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Some(OwnedHandle(handle))
        }
    };

    // プロセス属性リストに疑似コンソールを登録
    let mut attr_size: usize = 0;
    // SAFETY: サイズ問い合わせ（NULL渡しで必要サイズが返る）。
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let mut attr_buf = vec![0u8; attr_size];
    let attr_list = attr_buf.as_mut_ptr() as *mut std::ffi::c_void;
    // SAFETY: 確保したバッファに対して初期化・更新する。
    let attr_ok = unsafe {
        InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) != 0
            && UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const std::ffi::c_void,
                std::mem::size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0
    };
    if !attr_ok {
        let err = io::Error::last_os_error();
        // SAFETY: 作成済みの疑似コンソールを閉じる。
        unsafe { ClosePseudoConsole(hpc) };
        return Err(err);
    }

    // コマンドライン組み立て
    let mut cmdline = quote_arg(&config.command);
    for arg in &config.args {
        cmdline.push(" ");
        cmdline.push(quote_arg(arg));
    }
    let mut cmdline_wide = wide(&cmdline);
    let env = env_block(config);
    let cwd_wide = config.cwd.as_ref().map(|c| wide(c.as_os_str()));

    // SAFETY: STARTUPINFOEXW はゼロ初期化が有効。
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = attr_list;

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 各ポインタは呼び出し中有効。サスペンド状態で起動し、
    // ジョブへ割り当ててから再開することで子孫の取りこぼしを防ぐ。
    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            cmdline_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | windows_sys::Win32::System::Threading::CREATE_SUSPENDED,
            env.as_ptr() as *const std::ffi::c_void,
            cwd_wide
                .as_ref()
                .map(|c| c.as_ptr())
                .unwrap_or(std::ptr::null()),
            &startup.StartupInfo,
            &mut pi,
        )
    };
    // SAFETY: 属性リストは CreateProcessW 完了後に破棄してよい。
    unsafe { DeleteProcThreadAttributeList(attr_list) };
    if created == 0 {
        let err = io::Error::last_os_error();
        // SAFETY: 作成済みの疑似コンソールを閉じる。
        unsafe { ClosePseudoConsole(hpc) };
        return Err(err);
    }
    let process = OwnedHandle(pi.hProcess);
    let thread = OwnedHandle(pi.hThread);
    let pid = pi.dwProcessId;

    if let Some(job) = &job {
        // SAFETY: ジョブとサスペンド中のプロセスへの割り当て。失敗は無視。
        unsafe { AssignProcessToJobObject(job.raw(), process.raw()) };
    }
    // SAFETY: サスペンド中の主スレッドを再開する。
    unsafe { ResumeThread(thread.raw()) };
    drop(thread);

    // ConPTY側の端は疑似コンソールが保持するので親側では閉じる
    drop(input_read);
    drop(output_write);

    // 親側の端を File として引き取る
    // SAFETY: パイプハンドルの所有権を File へ移す（二重クローズしない）。
    let writer = unsafe { File::from_raw_handle(input_write.0 as *mut std::ffi::c_void) };
    std::mem::forget(input_write);
    let mut reader = unsafe { File::from_raw_handle(output_read.0 as *mut std::ffi::c_void) };
    std::mem::forget(output_read);

    let hpc = Arc::new(Mutex::new(Some(hpc)));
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
                    Err(_) => break,
                }
            }
        });
    if let Err(e) = reader_thread {
        // 読み取りスレッドを作れなければ子も疑似コンソールも残さない
        drop(job); // KILL_ON_JOB_CLOSE でツリーごと終了
        // SAFETY: 所有しているプロセスハンドルへの終了要求（保険）。
        unsafe { TerminateProcess(process.raw(), 1) };
        close_pseudo_console(&hpc);
        return Err(e);
    }

    // 終了監視: ConPTYの出力パイプは子が終了してもEOFにならず、
    // ClosePseudoConsole して初めて読み取りが終わる。そのため
    // プロセス終了を待って疑似コンソールを閉じるスレッドを置く
    // （これが無いと `exit` してもチャネルが閉じず、UIが終了を
    // 検知できない）。監視に失敗しても起動は続行する
    // （UI側の try_wait ポーリングが保険になる）。
    let mut dup: HANDLE = std::ptr::null_mut();
    // SAFETY: 自プロセス内でプロセスハンドルを複製する。
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            process.raw(),
            GetCurrentProcess(),
            &mut dup,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if duplicated != 0 && !dup.is_null() {
        let watch_process = OwnedHandle(dup);
        let watch_hpc = Arc::clone(&hpc);
        let _ = std::thread::Builder::new()
            .name("sagamicode-pty-watcher".to_string())
            .spawn(move || {
                // SAFETY: 複製したプロセスハンドルの終了待ち。
                unsafe { WaitForSingleObject(watch_process.raw(), INFINITE) };
                close_pseudo_console(&watch_hpc);
            });
    }

    Ok((
        Inner {
            writer: Mutex::new(writer),
            hpc,
            process,
            job: Mutex::new(job),
            pid,
            exited: Mutex::new(None),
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
        let hpc = self.hpc.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hpc) = *hpc {
            let size = COORD {
                X: cols.min(i16::MAX as u16) as i16,
                Y: rows.min(i16::MAX as u16) as i16,
            };
            // SAFETY: 有効な疑似コンソールへのリサイズ通知。
            let hr = unsafe { ResizePseudoConsole(hpc, size) };
            if hr < 0 {
                return Err(io::Error::other(format!(
                    "ResizePseudoConsole failed: HRESULT {hr:#010x}"
                )));
            }
        }
        Ok(())
    }

    pub fn kill(&self) {
        if matches!(self.try_wait(), Ok(Some(_))) {
            // 終了済みでも疑似コンソールは閉じて読み取りを終わらせる
            self.close_pseudo_console();
            return;
        }
        // ジョブを閉じると KILL_ON_JOB_CLOSE でツリー全体が終了する
        if let Ok(mut job) = self.job.lock() {
            drop(job.take());
        }
        // SAFETY: 所有しているプロセスハンドルへの終了要求（保険）。
        unsafe { TerminateProcess(self.process.raw(), 1) };
        self.close_pseudo_console();
        // SAFETY: 終了を短時間待つ（ハング防止のため上限付き）。
        unsafe { WaitForSingleObject(self.process.raw(), 3000) };
    }

    fn close_pseudo_console(&self) {
        close_pseudo_console(&self.hpc);
    }

    pub fn try_wait(&self) -> io::Result<Option<i32>> {
        let mut exited = self.exited.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(code) = *exited {
            return Ok(Some(code));
        }
        // SAFETY: 所有しているプロセスハンドルの状態確認（即時復帰）。
        let wait = unsafe { WaitForSingleObject(self.process.raw(), 0) };
        if wait == WAIT_OBJECT_0 {
            let mut code: u32 = 0;
            // SAFETY: 終了済みプロセスの終了コード取得。
            unsafe { GetExitCodeProcess(self.process.raw(), &mut code) };
            *exited = Some(code as i32);
            Ok(Some(code as i32))
        } else {
            Ok(None)
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}
