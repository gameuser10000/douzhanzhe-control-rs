//! Named Pipe 异步客户端，负责将 Tauri 命令转发给 `dz-daemon`。
//!
//! 使用异步互斥锁 + `ERROR_PIPE_BUSY (231)` 重试，彻底避免并发 RPC 抢占管道导致请求丢包或卡顿。

use dz_protocol::{IpcEnvelope, IpcRequest, IpcResponse, PIPE_NAME};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::Mutex;

static REQ_ID: AtomicU64 = AtomicU64::new(1);
static PIPE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub async fn send_request(request: IpcRequest) -> Result<serde_json::Value, String> {
    let _guard = PIPE_LOCK.get_or_init(|| Mutex::new(())).lock().await;
    let id = REQ_ID.fetch_add(1, Ordering::Relaxed);

    let client = open_pipe_with_retry().await?;

    let (read_half, mut write_half) = tokio::io::split(client);
    let envelope = IpcEnvelope { id, request };
    let mut line = serde_json::to_string(&envelope).map_err(|e| e.to_string())?;
    line.push('\n');

    write_half
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("写入 Named Pipe 失败: {e}"))?;
    write_half
        .flush()
        .await
        .map_err(|e| format!("刷新 Named Pipe 失败: {e}"))?;

    let mut reader = BufReader::new(read_half);
    let mut resp_line = String::new();
    reader
        .read_line(&mut resp_line)
        .await
        .map_err(|e| format!("读取 Named Pipe 响应失败: {e}"))?;

    let resp: IpcResponse =
        serde_json::from_str(resp_line.trim()).map_err(|e| format!("解析响应失败: {e}"))?;
    if resp.ok {
        Ok(resp.data.unwrap_or(serde_json::Value::Null))
    } else {
        Err(resp.error.unwrap_or_else(|| "守护进程返回未知错误".into()))
    }
}

async fn open_pipe_with_retry() -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
    const ERROR_PIPE_BUSY: i32 = 231;
    for attempt in 0..20 {
        match ClientOptions::new().open(PIPE_NAME) {
            Ok(c) => return Ok(c),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 19 => {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            Err(e) => {
                return Err(format!(
                    "无法连接到 dz-daemon 守护服务 ({PIPE_NAME}): {e}"
                ));
            }
        }
    }
    Err(format!("连接 dz-daemon 守护服务超时 ({PIPE_NAME})"))
}
