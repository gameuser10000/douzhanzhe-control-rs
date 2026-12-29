//! OTA 更新器：通过嵌入的 `scripts/update.ps1` 走 GitHub Releases。
//!
//! 之所以不自带 HTTP 客户端：静态链接的 Rust TLS 栈不读 Windows 系统代理，
//! 而本机走的是 WinINET 代理，直连 api.github.com 会超时。PowerShell 的
//! Invoke-RestMethod / HttpWebRequest 复用系统代理与系统证书库，代理环境下
//! 开箱可用，也不用往 4MB 的 exe 里再塞一套 reqwest。
//!
//! 协议：脚本每行以 `#DZ#` 前缀输出一条 JSON。progress 行转发给前端事件
//! `dz-update`，result 行作为命令返回值。

use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use tauri::{AppHandle, Emitter};

const UPDATE_SCRIPT: &str = include_str!("../../../scripts/update.ps1");
const EVENT_NAME: &str = "dz-update";
const PREFIX: &str = "#DZ#";

/// 隐藏 PowerShell 控制台窗口，避免点击「检查更新」时闪出黑框。
#[cfg(windows)]
fn suppress_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn suppress_console(_cmd: &mut Command) {}

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 把脚本落到稳定的临时路径，避免每次更新都重新写盘。
fn script_path() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("DouzhanzheControlUpdate");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("updater.ps1");
    // 内容变化（升级了 exe）时才重写，省一次 IO 也避免文件被占用时报错。
    let stale = std::fs::read_to_string(&file).map(|s| s != UPDATE_SCRIPT).unwrap_or(true);
    if stale {
        let _ = std::fs::write(&file, UPDATE_SCRIPT);
    }
    file
}

fn spawn_script(action: &str) -> Result<std::process::Child, String> {
    let script = script_path();
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-Action")
        .arg(action)
        .arg("-CurrentVersion")
        .arg(CURRENT_VERSION)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    suppress_console(&mut cmd);
    cmd.spawn().map_err(|e| format!("无法启动更新助手: {e}"))
}

fn parse_line(line: &str) -> Option<Value> {
    let payload = line.trim().strip_prefix(PREFIX)?;
    serde_json::from_str(payload).ok()
}

/// 读取脚本输出。progress 行通过 `on_progress` 回调外抛，result 行作为返回值。
fn run_script(app: &AppHandle, action: &str) -> Result<Value, String> {
    let mut child = spawn_script(action)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "更新助手没有标准输出".to_string())?;
    let stderr_pipe = child.stderr.take();

    // stderr 必须在读 stdout 的同时持续排空：脚本一旦往 stderr 写满管道缓冲，
    // 子进程阻塞、stdout 永远等不到 EOF，界面就卡在「检查中」。
    let (tx, rx) = mpsc::channel();
    if let Some(err) = stderr_pipe {
        std::thread::spawn(move || {
            let mut raw = Vec::new();
            let _ = BufReader::new(err).read_to_end(&mut raw);
            let _ = tx.send(String::from_utf8_lossy(&raw).to_string());
        });
    }

    let mut result: Option<Value> = None;
    let mut last_error: Option<String> = None;
    let mut reader = BufReader::new(stdout);
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                last_error = Some(format!("读取更新助手输出失败: {e}"));
                break;
            }
        }
        let Some(value) = parse_line(&line) else { continue };
        match value.get("type").and_then(Value::as_str) {
            Some("progress") => {
                let _ = app.emit(EVENT_NAME, value);
            }
            Some("error") => {
                last_error = value
                    .get("error")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .or_else(|| Some("更新助手返回未知错误".to_string()));
            }
            _ => result = Some(value),
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待更新助手退出失败: {e}"))?;
    let detail = rx.recv().unwrap_or_default();
    let detail = detail.trim();
    if !detail.is_empty() && last_error.is_none() && !status.success() {
        last_error = Some(detail.to_string());
    }

    if let Some(message) = last_error {
        return Err(message);
    }
    if !status.success() {
        return Err(format!("更新助手异常退出 (code {:?})", status.code()));
    }
    result.ok_or_else(|| "更新助手没有返回结果".to_string())
}

pub fn check(app: &AppHandle) -> Result<Value, String> {
    run_script(app, "Check")
}

pub fn download(app: &AppHandle) -> Result<Value, String> {
    run_script(app, "Download")
}

/// 以管理员权限调起解压出来的 install.bat，随后本程序退出让出文件句柄。
pub fn apply(app: &AppHandle, package_dir: &str) -> Result<(), String> {
    let installer = std::path::Path::new(package_dir).join("install.bat");
    if !installer.exists() {
        return Err(format!("找不到安装器: {}", installer.display()));
    }

    let quoted = installer.display().to_string().replace('\'', "''");
    let workdir = package_dir.replace('\'', "''");
    // 延迟提权：先让本进程退出并释放 exe 句柄，否则覆盖安装会被占用挡住。
    let command = format!(
        "Start-Sleep -Milliseconds 1200; Start-Process -FilePath '{quoted}' -WorkingDirectory '{workdir}' -Verb RunAs"
    );

    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    suppress_console(&mut cmd);
    cmd.spawn().map_err(|e| format!("启动安装器失败: {e}"))?;

    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_line;

    #[test]
    fn parses_prefixed_protocol_line() {
        let value = parse_line(r#"#DZ#{"type":"progress","percent":40,"message":"x"}"#).unwrap();
        assert_eq!(value["type"], "progress");
        assert_eq!(value["percent"], 40);
    }

    #[test]
    fn ignores_noise_and_malformed_lines() {
        // PowerShell 的进度/警告噪声必须被丢弃而不是让整次检查失败
        assert!(parse_line("").is_none());
        assert!(parse_line("  ").is_none());
        assert!(parse_line("WARNING: something").is_none());
        assert!(parse_line("#DZ#not-json").is_none());
        // 行尾回车（CRLF 脚本输出）不该影响解析
        assert!(parse_line("#DZ#{\"type\":\"result\",\"ok\":true}\r").is_some());
    }
}
