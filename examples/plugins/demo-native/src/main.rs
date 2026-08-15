//! demo-native：Native 插件示例（stdio JSON-RPC 客户端）
//!
//! 协议（对齐 docs/02-插件规范草案.md §4.3）：
//! - 每行一个 JSON 对象（\n 分隔）
//! - 宿主 → 插件：initialize（握手）、ping（心跳）
//! - 插件 → 宿主：ready（握手响应）、bridge（请求宿主能力）
//!
//! 本示例：收到 initialize 后回 ready；收到 ping 后回 pong；
//! 启动 3 秒后主动上报一次 bridge 请求（演示插件→宿主方向）。

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

fn main() {
    // 上报线程：每 3 秒主动上报 bridge 请求（演示插件→宿主通信）
    std::thread::spawn(|| {
        let stdout = std::io::stdout();
        let mut msg_id: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_secs(3));
            msg_id += 1;
            let req = json!({
                "jsonrpc": "2.0",
                "id": msg_id,
                "method": "bridge",
                "params": {
                    "api": "notify",
                    "args": { "title": "原生插件", "body": "来自 demo-native 的周期心跳" }
                }
            });
            let mut out = stdout.lock();
            let _ = writeln!(out, "{req}");
            let _ = out.flush();
        }
    });

    // 主线程：阻塞读 stdin（宿主命令：initialize / ping）
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();

    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break, // stdin 关闭（宿主退出）
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                    let method = v.get("method").and_then(Value::as_str).unwrap_or("");
                    match method {
                        "initialize" => {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": v.get("id").cloned().unwrap_or(Value::Null),
                                "result": {
                                    "ready": true,
                                    "pluginName": "demo-native",
                                    "protocolVersion": "1.0"
                                }
                            });
                            let mut out = stdout.lock();
                            let _ = writeln!(out, "{resp}");
                            let _ = out.flush();
                        }
                        "ping" => {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": v.get("id").cloned().unwrap_or(Value::Null),
                                "result": { "pong": true }
                            });
                            let mut out = stdout.lock();
                            let _ = writeln!(out, "{resp}");
                            let _ = out.flush();
                        }
                        _ => {}
                    }
                }
            }
            Err(_) => break,
        }
    }
}
