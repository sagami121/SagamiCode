//! Unix PTYで実際にシェルを起動する統合テスト（Linux/macOS）。
//! 全てタイムアウト付きで、ハングしないようにする。

#![cfg(unix)]

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use sagamicode_terminal::{PtyConfig, PtySession, Terminal};

/// 条件を満たすまで出力を集める。タイムアウトしたら panic。
fn collect_until(rx: &Receiver<Vec<u8>>, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut out = String::new();
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                out.push_str(&String::from_utf8_lossy(&chunk));
                if out.contains(needle) {
                    return out;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    panic!("timed out waiting for {needle:?}; got: {out:?}");
}

#[test]
fn shell_echo_roundtrip() {
    let (session, rx) = PtySession::spawn(PtyConfig::new("/bin/sh", 80, 24)).expect("spawn sh");
    assert!(session.is_running());
    assert!(session.pid() > 0);
    session.write(b"echo sagami-pty-ok\r").expect("write echo");
    let out = collect_until(&rx, "sagami-pty-ok", Duration::from_secs(5));
    assert!(out.contains("sagami-pty-ok"));

    // Terminalへ流し込んでも画面に残ること
    let mut term = Terminal::new(80, 24);
    term.feed(out.as_bytes());
    assert!(term.screen_text().contains("sagami-pty-ok"));

    session.write(b"exit\r").expect("write exit");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(code)) = session.try_wait() {
            assert_eq!(code, 0);
            break;
        }
        assert!(Instant::now() < deadline, "sh did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn command_with_args_and_env_and_cwd() {
    let config = PtyConfig::new("/bin/sh", 40, 10)
        .args(["-c", "echo \"cols=$COLUMNS term=$TERM\"; pwd"])
        .cwd("/tmp")
        .env("TERM", "xterm-256color");
    let (session, rx) = PtySession::spawn(config).expect("spawn sh -c");
    let out = collect_until(&rx, "/tmp", Duration::from_secs(5));
    assert!(out.contains("term=xterm-256color"), "got: {out:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.is_running() {
        assert!(Instant::now() < deadline, "sh -c did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn kill_terminates_hup_ignoring_descendants() {
    // SIGHUPを無視する孫プロセスも kill で残らないこと
    let config = PtyConfig::new("/bin/sh", 80, 24).args([
        "-c",
        "trap '' HUP; sleep 30 & echo CHILD=$!; echo ready; wait",
    ]);
    let (mut session, rx) = PtySession::spawn(config).expect("spawn sh");
    let out = collect_until(&rx, "ready", Duration::from_secs(5));
    let child_pid: u32 = out
        .split("CHILD=")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("child pid in output");
    session.kill();
    assert!(!session.is_running());
    // 孫プロセスが消えるまで少し待つ
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {child_pid} survived kill"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn resize_and_kill() {
    let (mut session, rx) = PtySession::spawn(PtyConfig::new("/bin/sh", 80, 24)).expect("spawn sh");
    session.resize(100, 30).expect("resize");
    assert_eq!(session.size(), (100, 30));
    session.write(b"stty size\r").expect("write stty");
    let out = collect_until(&rx, "30 100", Duration::from_secs(5));
    assert!(out.contains("30 100"));
    session.kill();
    assert!(!session.is_running());
}

#[test]
fn output_backpressure_does_not_drop_mode_switches() {
    // 代替画面へ入って大量出力し、抜けて終わる。受信を止めても
    // チャネル上限で背圧がかかり、モード切替を含む出力は捨てられない。
    let config = PtyConfig::new("/bin/sh", 80, 24).args([
        "-c",
        "printf '\\033[?1049h'; seq 1 200000; printf '\\033[?1049lDONE\\n'",
    ]);
    let (session, rx) = PtySession::spawn(config).expect("spawn sh");
    std::thread::sleep(Duration::from_millis(300));
    let out = collect_until(&rx, "DONE", Duration::from_secs(20));
    assert!(out.contains("\x1b[?1049h"), "alt enter lost");
    assert!(out.contains("\x1b[?1049l"), "alt leave lost");
    assert!(
        out.matches('\n').count() >= 200_000,
        "output lines lost: {}",
        out.matches('\n').count()
    );
    let _ = session.wait_timeout(Duration::from_secs(5));
}

#[test]
fn write_queue_is_nonblocking_and_bounded() {
    // 入力を読まない子への大量書き込みでUIが固まらず、
    // 上限を超えた分は WouldBlock で返る。
    let config = PtyConfig::new("/bin/sh", 80, 24).args(["-c", "sleep 30"]);
    let (mut session, _rx) = PtySession::spawn(config).expect("spawn sh");
    let chunk = vec![b'a'; 600 * 1024];
    let started = Instant::now();
    session.write(&chunk).expect("first write queued");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "write blocked the caller"
    );
    let second = session.write(&chunk);
    assert_eq!(
        second.unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "queue should reject beyond its capacity"
    );
    assert!(session.pending_write_bytes() > 0);
    let started = Instant::now();
    session.kill();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "kill blocked too long: {:?}",
        started.elapsed()
    );
    assert!(
        session
            .wait_timeout(Duration::from_secs(5))
            .expect("wait")
            .is_some()
    );
}

#[test]
fn kill_after_leader_exit_still_kills_descendants() {
    // リーダーが先に終了しても、残った孫プロセスを kill で落とせる。
    let config =
        PtyConfig::new("/bin/sh", 80, 24).args(["-c", "sleep 30 & echo CHILD=$!; echo ready"]);
    let (mut session, rx) = PtySession::spawn(config).expect("spawn sh");
    let out = collect_until(&rx, "ready", Duration::from_secs(5));
    let child_pid: u32 = out
        .split("CHILD=")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("child pid in output");
    // リーダーの終了を待ってから kill する
    assert!(
        session
            .wait_timeout(Duration::from_secs(5))
            .expect("wait")
            .is_some()
    );
    session.kill();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descendant {child_pid} survived kill after leader exit"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn default_shell_is_absolute() {
    let shell = sagamicode_terminal::default_shell();
    assert!(
        std::path::Path::new(&shell).is_absolute(),
        "default shell should be an absolute path: {shell:?}"
    );
}
