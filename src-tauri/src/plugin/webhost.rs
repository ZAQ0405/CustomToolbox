//! Web 插件运行时（M2）
//!
//! 架构（对齐 docs/04-架构设计.md §3.3.1 安全 Spike 结论）：
//! - 插件文件与桥 API 由宿主本地 HTTP 服务器（仅 127.0.0.1 随机端口）提供，插件窗口 URL 指向该服务器
//! - 插件窗口安全隔离：initialization_script 清除 __TAURI_INTERNALS__（插件失去 Tauri IPC 通道），
//!   且窗口 label 不挂任何 capability（双保险）。注：Tauri 2.11 的 WebviewWindowBuilder 无
//!   on_ipc_request 方法（API 位于 WebviewBuilder），以「清除 internals + 无 capability」为隔离层。
//! - 插件能力（toolbox.*）经同源 fetch 调桥 API，由宿主按「已授权权限快照」过滤（权限网关）
//! - 桥服务器为纯 std 手写极简 HTTP（TcpListener + 逐行解析），零第三方 HTTP 依赖
//!   （tiny_http 0.12 曾导致测试进程 0xc0000139 加载崩溃，已弃用）
//! - 插件私有数据（storage）存插件目录 .storage/ 下

use crate::plugin::registry;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// 初始化脚本：清除 Tauri internals（纵深防御）+ 注入 toolbox 桥
const INIT_SCRIPT: &str = r#"
(function() {
  // 纵深防御：插件页面不持有任何 Tauri IPC 通道
  try { delete window.__TAURI_INTERNALS__; } catch (e) {}
  window.__TAURI__ = undefined;

  // 从 location 推导桥基址：http://127.0.0.1:{port}/{pluginId}/bridge
  var m = location.pathname.match(/^\/([^/]+)\//);
  var pid = m ? m[1] : '';
  var base = location.origin + '/' + pid + '/bridge';

  function call(api, payload) {
    return fetch(base + '/' + api, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: payload ? JSON.stringify(payload) : '{}'
    }).then(function(r) { return r.json(); });
  }

  window.toolbox = {
    ping: function() { return call('ping'); },
    notify: function(title, body) { return call('notify', { title: title, body: body }); },
    storage: {
      get: function(key) { return call('storage/get', { key: key }); },
      set: function(key, value) { return call('storage/set', { key: key, value: value }); }
    },
    // 关闭窗口：经桥回调宿主执行（WebView2 的 window.close() 无法关闭宿主创建的窗口）
    close: function() { return call('window/close'); }
  };
})();
"#;

pub struct WebHost {
    /// 实际监听端口
    port: u16,
    /// 宿主数据根目录（%APPDATA%/CustomToolbox）
    data_root: PathBuf,
}

#[derive(Debug)]
pub enum WebHostError {
    Bind(String),
    PluginNotFound(String),
    NotWeb(String),
    WindowCreate(String),
    Bridge(String),
}

impl std::fmt::Display for WebHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebHostError::Bind(e) => write!(f, "Web 插件服务器启动失败：{e}"),
            WebHostError::PluginNotFound(id) => write!(f, "插件不存在：{id}"),
            WebHostError::NotWeb(id) => write!(f, "插件 {id} 不是 web 类型，无法打开"),
            WebHostError::WindowCreate(e) => write!(f, "插件窗口创建失败：{e}"),
            WebHostError::Bridge(e) => write!(f, "插件桥错误：{e}"),
        }
    }
}

impl std::error::Error for WebHostError {}

impl WebHost {
    /// 启动本地服务器（绑定随机端口），返回宿主持有实例
    pub fn start(data_root: PathBuf, app: AppHandle) -> Result<Self, WebHostError> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| WebHostError::Bind(e.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|e| WebHostError::Bind(e.to_string()))?
            .port();
        let root = data_root.clone();
        let thread_app = app.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let root = root.clone();
                let app = thread_app.clone();
                std::thread::spawn(move || {
                    handle_conn(&root, &app, stream);
                });
            }
        });
        Ok(Self { port, data_root })
    }

    /// 桥服务器监听端口（主题壁纸 URL 拼接用）
    pub fn port(&self) -> u16 {
        self.port
    }

    /// 打开 Web 插件窗口（隔离创建，前台显示）
    pub fn open_plugin(&self, app: &tauri::AppHandle, plugin_id: &str) -> Result<(), WebHostError> {
        // 窗口已存在则聚焦
        let label = format!("plugin-{}", plugin_id.replace('.', "_"));
        if let Some(existing) = app.get_webview_window(&label) {
            let _ = existing.show();
            let _ = existing.set_focus();
            return Ok(());
        }
        self.create_plugin_window(app, plugin_id)?;
        Ok(())
    }

    /// 静默确保插件窗口存在且隐藏（快捷键触发用：不打扰用户）
    pub fn ensure_hidden(&self, app: &tauri::AppHandle, plugin_id: &str) -> Result<(), WebHostError> {
        let label = format!("plugin-{}", plugin_id.replace('.', "_"));
        if let Some(existing) = app.get_webview_window(&label) {
            let _ = existing.hide();
            return Ok(());
        }
        self.create_plugin_window(app, plugin_id)?;
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
        Ok(())
    }

    /// 创建插件窗口（不控制可见性）
    fn create_plugin_window(&self, app: &tauri::AppHandle, plugin_id: &str) -> Result<(), WebHostError> {
        let root = &self.data_root;
        let conn = registry::open(root).map_err(|e| WebHostError::Bridge(e.to_string()))?;
        let plugin = registry::get(&conn, plugin_id)
            .map_err(|e| WebHostError::Bridge(e.to_string()))?
            .ok_or_else(|| WebHostError::PluginNotFound(plugin_id.to_string()))?;
        if plugin.plugin_type != "web" {
            return Err(WebHostError::NotWeb(plugin_id.to_string()));
        }
        let manifest: crate::plugin::manifest::Manifest =
            serde_json::from_str(&plugin.manifest_json)
                .map_err(|e| WebHostError::Bridge(format!("manifest 解析失败：{e}")))?;
        let (w, h) = match &manifest.entry.window {
            Some(spec) => (spec.width.unwrap_or(720.0), spec.height.unwrap_or(480.0)),
            None => (720.0, 480.0),
        };

        // Tauri 窗口 label 只允许字母数字和 -/_/:/；插件 id 含点，替换为下划线
        let label = format!("plugin-{}", plugin_id.replace('.', "_"));

        let url = format!("http://127.0.0.1:{}/{}/index.html", self.port, plugin_id);
        eprintln!("[webhost] open {plugin_id} url={url} label={label}");
        let url: tauri::Url = url
            .parse()
            .map_err(|e| WebHostError::WindowCreate(format!("URL 非法：{e}")))?;

        tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::External(url))
            .title(&plugin.name)
            .inner_size(w, h)
            .skip_taskbar(true)
            .initialization_script(INIT_SCRIPT)
            .on_page_load(|_webview, payload| {
                eprintln!("[webhost] page_load url={}", payload.url());
            })
            .build()
            .map_err(|e| WebHostError::WindowCreate(e.to_string()))?;
        Ok(())
    }
}

/// 连接处理：解析极简 HTTP 请求并响应（Connection: close，每连接一线程）
fn handle_conn(data_root: &Path, app: &AppHandle, mut stream: TcpStream) {
    use std::io::{BufRead, BufReader, Read, Write};

    let mut reader = BufReader::new(stream.try_clone().unwrap_or_else(|_| unreachable!()));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("content-length:") {
            content_length = lower
                .split(':')
                .nth(1)
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }

    // 路由：/{pluginId}/bridge/{api} 或 /{pluginId}/static 或 /{pluginId}/index.html
    // split_once 保证 rest 是剩余完整路径（含 bridge/api 两级）
    let trimmed = path.trim_start_matches('/');
    let (plugin_id, rest) = match trimmed.split_once('/') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (trimmed.to_string(), String::new()),
    };

    let response: Vec<u8> = if plugin_id.is_empty() || plugin_id == "favicon.ico" {
        http_response(404, "text/plain", b"not found".to_vec())
    } else if rest.starts_with("bridge/") {
        let api = rest.trim_start_matches("bridge/").to_string();
        let result = handle_bridge(data_root, Some(app), &plugin_id, &api, &body);
        http_response(200, "application/json", result.to_string().into_bytes())
    } else if method == "GET" {
        match serve_static(data_root, &plugin_id, &rest) {
            Some((mime, content)) => http_response(200, &mime, content),
            None => http_response(404, "text/plain", b"not found".to_vec()),
        }
    } else {
        http_response(405, "text/plain", b"method not allowed".to_vec())
    };

    let _ = stream.write_all(&response);
}

/// 极简 HTTP 响应
fn http_response(status: u16, content_type: &str, body: Vec<u8>) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut out = head.into_bytes();
    out.extend(body);
    out
}

/// 静态文件：仅允许插件目录内（canonicalize 前缀校验防穿越）
fn serve_static(data_root: &Path, plugin_id: &str, rel: &str) -> Option<(String, Vec<u8>)> {
    // 插件根目录：内置插件可能在宿主资源目录（root 存于 registry），普通插件在 data_root/plugins/{id}
    let base = match registry::open(data_root).and_then(|c| registry::get(&c, plugin_id)) {
        Ok(Some(p)) => PathBuf::from(&p.root),
        _ => data_root.join("plugins").join(plugin_id),
    };
    if !base.exists() {
        return None;
    }
    let rel_clean = rel
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "..")
        .collect::<Vec<_>>()
        .join("/");
    let full = base.join(&rel_clean);
    let full_abs = fs::canonicalize(&full).ok()?;
    let base_abs = fs::canonicalize(&base).ok()?;
    if !full_abs.starts_with(&base_abs) {
        return None;
    }
    let data = fs::read(&full_abs).ok()?;
    let mime = match full_abs.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
    .to_string();
    Some((mime, data))
}

/// 桥 API 分发（权限网关）
fn handle_bridge(data_root: &Path, app: Option<&AppHandle>, plugin_id: &str, api: &str, body: &[u8]) -> Value {
    // 测试构建不触达窗口管理（避免 wry 延迟绑定链接问题）
    #[cfg(test)]
    let _ = &app;
    // 插件必须已安装
    let conn = match registry::open(data_root) {
        Ok(c) => c,
        Err(e) => return json!({"error": e.to_string()}),
    };
    let plugin = match registry::get(&conn, plugin_id) {
        Ok(Some(p)) => p,
        Ok(None) => return json!({"error": "plugin not found"}),
        Err(e) => return json!({"error": e.to_string()}),
    };
    let granted: HashSet<&str> = plugin.granted_permissions.iter().map(String::as_str).collect();
    let need = |p: &str| -> bool { granted.contains(p) };
    let deny = |p: &str| json!({"error": format!("permission denied: {p}")});

    match api {
        "ping" => json!({"ok": true}),
        "notify" => {
            if !need("notification") {
                return deny("notification");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let title = v.get("title").and_then(Value::as_str).unwrap_or("工具箱");
            let body = v.get("body").and_then(Value::as_str).unwrap_or("");
            // 系统通知暂用宿主日志占位（tauri-plugin-notification 的 winrt 依赖曾致
            // 测试进程 0xc0000139，已摘除；后续采用稳定通知方案）
            println!("[notify:{plugin_id}] {title}: {body}");
            json!({"ok": true})
        }
        "storage/get" => {
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let key = v.get("key").and_then(Value::as_str).unwrap_or("");
            if key.is_empty() {
                return json!({"error": "missing key"});
            }
            let f = plugin_storage_file(data_root, plugin_id, key);
            match fs::read_to_string(&f) {
                Ok(s) => serde_json::from_str::<Value>(&s).unwrap_or(Value::Null),
                Err(_) => Value::Null,
            }
        }
        "storage/set" => {
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let key = v.get("key").and_then(Value::as_str).unwrap_or("");
            if key.is_empty() {
                return json!({"error": "missing key"});
            }
            let value = v.get("value").cloned().unwrap_or(Value::Null);
            let f = plugin_storage_file(data_root, plugin_id, key);
            if let Some(parent) = f.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(e) = fs::write(&f, value.to_string()) {
                return json!({"error": e.to_string()});
            }
            json!({"ok": true})
        }
        "window/close" => {
            // 关闭语义 = 隐藏（插件窗口常驻，页面存活，快捷键随时可达）
            #[cfg(not(test))]
            if let Some(app) = app {
                if let Some(w) = app.get_webview_window(&format!("plugin-{}", plugin_id.replace('.', "_"))) {
                    let _ = w.hide();
                }
            }
            json!({"ok": true})
        }
        "events/poll" => {
            // 宿主 → 插件事件（快捷键触发等）：插件页面轮询获取
            let events: Vec<Value> = if let Some(app) = app {
                let bus = app.state::<std::sync::Arc<crate::plugin::shortcuts::EventBus>>();
                bus.poll(plugin_id)
            } else {
                Vec::new()
            };
            json!({ "events": events })
        }
        "window/hide" => {
            // 区域截图前隐藏插件窗口，避免截入自身
            #[cfg(not(test))]
            if let Some(app) = app {
                if let Some(w) = app.get_webview_window(&format!("plugin-{}", plugin_id.replace('.', "_"))) {
                    let _ = w.hide();
                }
            }
            json!({"ok": true})
        }
        "window/show" => {
            #[cfg(not(test))]
            if let Some(app) = app {
                if let Some(w) = app.get_webview_window(&format!("plugin-{}", plugin_id.replace('.', "_"))) {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            json!({"ok": true})
        }
        // ---- 屏幕截图（screen:capture 权限）----
        "screen/windows" => {
            if !need("screen:capture") {
                return deny("screen:capture");
            }
            match crate::plugin::screenshot::enumerate_windows() {
                Ok(list) => json!({"windows": list}),
                Err(e) => json!({"error": e}),
            }
        }
        "screen/capture" => {
            if !need("screen:capture") {
                return deny("screen:capture");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let full = v.get("full").and_then(Value::as_bool).unwrap_or(false);
            let (x, y, w, h) = if full {
                let (sw, sh) = screen_size();
                (0, 0, sw, sh)
            } else {
                (
                    v.get("x").and_then(Value::as_i64).unwrap_or(0) as i32,
                    v.get("y").and_then(Value::as_i64).unwrap_or(0) as i32,
                    v.get("w").and_then(Value::as_i64).unwrap_or(0) as i32,
                    v.get("h").and_then(Value::as_i64).unwrap_or(0) as i32,
                )
            };
            if w <= 0 || h <= 0 {
                return json!({"error": "无效的截图区域"});
            }
            match crate::plugin::screenshot::capture_rect(x, y, w, h) {
                Ok(bmp) => json!({"image": bmp_to_data_url(&bmp)}),
                Err(e) => json!({"error": e}),
            }
        }
        "screen/capture-window" => {
            if !need("screen:capture") {
                return deny("screen:capture");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let hwnd = v.get("hwnd").and_then(Value::as_u64).unwrap_or(0);
            if hwnd == 0 {
                return json!({"error": "缺少 hwnd"});
            }
            match crate::plugin::screenshot::capture_window(hwnd) {
                Ok(bmp) => json!({"image": bmp_to_data_url(&bmp)}),
                Err(e) => json!({"error": e}),
            }
        }
        "screen/scroll-window" => {
            if !need("screen:capture") {
                return deny("screen:capture");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let hwnd = v.get("hwnd").and_then(Value::as_u64).unwrap_or(0);
            let delta = v.get("delta").and_then(Value::as_i64).unwrap_or(0) as i32;
            // 光标屏幕坐标（决定 WM_MOUSEWHEEL 投递到哪个子窗口）
            let x = v.get("x").and_then(Value::as_i64).unwrap_or(0) as i32;
            let y = v.get("y").and_then(Value::as_i64).unwrap_or(0) as i32;
            if hwnd == 0 {
                return json!({"error": "缺少 hwnd"});
            }
            match crate::plugin::screenshot::scroll_window_and_capture(hwnd, delta, x, y) {
                Ok((bmp, top, scroll_px, at_bottom)) => json!({
                    "image": bmp_to_data_url(&bmp),
                    "top": top,
                    "scrollPx": scroll_px,
                    "atBottom": at_bottom,
                }),
                Err(e) => json!({"error": e}),
            }
        }
        "screen/window-at" => {
            if !need("screen:capture") {
                return deny("screen:capture");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let x = v.get("x").and_then(Value::as_i64).unwrap_or(0) as i32;
            let y = v.get("y").and_then(Value::as_i64).unwrap_or(0) as i32;
            match crate::plugin::screenshot::window_at(x, y) {
                Some(w) => json!({"window": w}),
                None => json!({"window": Value::Null}),
            }
        }
        "screen/overlay-show" => {
            // 显示全屏覆盖层；navigate=false 时保持当前页面（截图后回显标记界面）
            #[cfg(not(test))]
            if let Some(app) = app {
                if let Some(w) = app.get_webview_window("overlay") {
                    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let should_navigate = v.get("navigate").and_then(Value::as_bool).unwrap_or(true);
                    if should_navigate {
                        let host = app.state::<WebHost>();
                        let url = format!("http://127.0.0.1:{}/{}/overlay.html", host.port(), plugin_id);
                        eprintln!("[overlay] show url={url}");
                        if let Ok(u) = url.parse::<tauri::Url>() {
                            let _ = w.navigate(u);
                        }
                    }
                    let _ = w.show();
                    let _ = w.set_focus();
                } else {
                    eprintln!("[overlay] window NOT FOUND");
                }
            }
            json!({"ok": true})
        }
        "screen/overlay-hide" => {
            #[cfg(not(test))]
            if let Some(app) = app {
                if let Some(w) = app.get_webview_window("overlay") {
                    let _ = w.hide();
                }
            }
            json!({"ok": true})
        }
        // ---- 剪贴板（clipboard:write 权限）----
        "clipboard/write-image" => {
            if !need("clipboard:write") {
                return deny("clipboard:write");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let data_url = v.get("image").and_then(Value::as_str).unwrap_or("");
            // data:image/bmp;base64,XXXX 或纯 base64
            let b64 = data_url.split(',').last().unwrap_or("");
            match base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64) {
                Ok(bytes) => match crate::plugin::screenshot::write_clipboard_bmp(&bytes) {
                    Ok(()) => json!({"ok": true}),
                    Err(e) => json!({"error": e}),
                },
                Err(e) => json!({"error": format!("base64 解码失败：{e}")}),
            }
        }
        "file/save-image" => {
            if !need("file:save") {
                return deny("file:save");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let data_url = v.get("image").and_then(Value::as_str).unwrap_or("");
            let b64 = data_url.split(',').last().unwrap_or("");
            match base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64) {
                Ok(bytes) => {
                    // 保存对话框（comdlg32，无 comctl32 v6 依赖；测试构建返回 None）
                    match crate::plugin::savefile::save_file("截图.png", "PNG 图片", "png") {
                        Some(path) => match std::fs::write(&path, &bytes) {
                            Ok(()) => json!({"ok": true, "path": path.display().to_string()}),
                            Err(e) => json!({"error": format!("写入文件失败：{e}")}),
                        },
                        None => json!({"error": "已取消保存"}),
                    }
                }
                Err(e) => json!({"error": format!("base64 解码失败：{e}")}),
            }
        }
        // ---- 内置「应用搜索」插件（apps:search / shell:launch 权限） ----
        "apps/list" => {
            if !need("apps:search") {
                return deny("apps:search");
            }
            let bound = registry::open(data_root)
                .and_then(|c| registry::all_app_shortcuts(&c))
                .unwrap_or_default();
            let apps: Vec<Value> = crate::plugin::apps::list_installed()
                .into_iter()
                .map(|a| {
                    let key = bound.iter().find(|b| b.path == a.path).map(|b| b.key.clone());
                    json!({ "name": a.name, "path": a.path, "key": key })
                })
                .collect();
            json!({ "apps": apps })
        }
        "apps/launch" => {
            if !need("shell:launch") {
                return deny("shell:launch");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                return json!({"error": "缺少 path"});
            }
            match tauri_plugin_opener::open_path(path, None::<&str>) {
                Ok(()) => json!({"ok": true}),
                Err(e) => json!({"error": e.to_string()}),
            }
        }
        "apps/bind-shortcut" => {
            if !need("apps:search") {
                return deny("apps:search");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let key = v.get("key").and_then(Value::as_str).unwrap_or("");
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() || key.is_empty() {
                return json!({"error": "缺少 path/key"});
            }
            let conn = match registry::open(data_root) {
                Ok(c) => c,
                Err(e) => return json!({"error": e.to_string()}),
            };
            if let Err(e) = registry::set_app_shortcut(&conn, name, path, key) {
                return json!({"error": e.to_string()});
            }
            if let Some(app) = app {
                crate::reload_shortcuts(app);
            }
            json!({"ok": true})
        }
        "apps/unbind-shortcut" => {
            if !need("apps:search") {
                return deny("apps:search");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let conn = match registry::open(data_root) {
                Ok(c) => c,
                Err(e) => return json!({"error": e.to_string()}),
            };
            if let Err(e) = registry::delete_app_shortcut(&conn, path) {
                return json!({"error": e.to_string()});
            }
            if let Some(app) = app {
                crate::reload_shortcuts(app);
            }
            json!({"ok": true})
        }
        // ---- 桌面图标收纳（desktop:control 权限，M1：分区自绘 + 配置面板）----
        "desktop/status" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::status()
        }
        "desktop/zones" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::zones_list()
        }
        "desktop/zone-add" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            crate::plugin::desktop::zone_add(&v)
        }
        "desktop/zone-remove" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let id = v.get("id").and_then(Value::as_str).unwrap_or("");
            crate::plugin::desktop::zone_remove(id)
        }
        "desktop/zone-update" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            crate::plugin::desktop::zone_update(&v)
        }
        "desktop/refresh" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::refresh()
        }
        "desktop/icons" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::icons()
        }
        "desktop/organize" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::organize()
        }
        "desktop/snap" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::snap()
        }
        "desktop/usage" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::usage()
        }
        "desktop/reset-usage" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::reset_usage()
        }
        "desktop/apply-top" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::apply_top()
        }
        "desktop/toggle-icons" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::toggle_icons()
        }
        "desktop/restore-layout" => {
            if !need("desktop:control") {
                return deny("desktop:control");
            }
            crate::plugin::desktop::restore_layout()
        }
        // ---- 录屏（screen:record 权限，引擎 ffmpeg.exe）----
        // BISECT-TMP-3: record 路由已停用
        _ => json!({"error": format!("unknown api: {api}")}),
    }
}

/// 主屏幕尺寸
fn screen_size() -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SYSTEM_METRICS_INDEX};
    unsafe {
        let w = GetSystemMetrics(SYSTEM_METRICS_INDEX(0)); // SM_CXSCREEN
        let h = GetSystemMetrics(SYSTEM_METRICS_INDEX(1)); // SM_CYSCREEN
        (w, h)
    }
}

/// 插件包内录屏引擎定位：优先 bin/ffmpeg.exe，回退包根 ffmpeg.exe
fn ffmpeg_path(plugin_root: &str) -> PathBuf {
    let root = PathBuf::from(plugin_root);
    let bin = root.join("bin").join("ffmpeg.exe");
    if bin.exists() {
        bin
    } else {
        root.join("ffmpeg.exe")
    }
}

/// 录屏桥（screen:record 权限）
/// cfg(not(test)) 隔离：进程创建/对话框 API 在测试二进制触发 0xc0000139
/// （与 lib.rs export_plugins 的 blocking_save_file 同一规避模式）
#[cfg(not(test))]
fn handle_record(app: Option<&AppHandle>, plugin: &registry::StoredPlugin, api: &str, body: &[u8]) -> Value {
    // BISECT-TMP-3: 当前停用
    let _ = (app, plugin, api, body);
    json!({"error": "record api unavailable"})
}

#[cfg(test)]
fn handle_record(
    _app: Option<&AppHandle>,
    _plugin: &registry::StoredPlugin,
    _api: &str,
    _body: &[u8],
) -> Value {
    json!({"error": "record api unavailable in test build"})
}

/// BMP 字节 → data URL（前端 Image 可直接加载）
fn bmp_to_data_url(bmp: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bmp);
    format!("data:image/bmp;base64,{b64}")
}

/// 插件私有存储文件：plugins/{id}/.storage/{key}.json
/// key 先按路径段过滤（排除空段/`.`/`..`），再剔除非法字符，杜绝穿越
fn plugin_storage_file(data_root: &Path, plugin_id: &str, key: &str) -> PathBuf {    let clean: String = key
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect::<Vec<_>>()
        .join("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .collect();
    data_root
        .join("plugins")
        .join(plugin_id)
        .join(".storage")
        .join(format!("{clean}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_file_key_sanitized() {
        let evil = PathBuf::from(".storage").join("evil.json");
        let ab = PathBuf::from(".storage").join("ab.json");
        let abc = PathBuf::from(".storage").join("abc.json");

        let p = plugin_storage_file(Path::new("C:/data"), "com.x", "../evil");
        assert!(p.ends_with(&evil), "路径穿越应被净化：{p:?}");
        let p2 = plugin_storage_file(Path::new("C:/data"), "com.x", "a/b");
        assert!(p2.ends_with(&ab), "斜杠应被剔除：{p2:?}");
        let p3 = plugin_storage_file(Path::new("C:/data"), "com.x", "a b#c");
        assert!(p3.ends_with(&abc), "非法字符应被剔除：{p3:?}");
    }

    #[test]
    fn static_serve_blocks_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("plugins/com.example.w");
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("index.html"), "<html>ok</html>").unwrap();

        let r = serve_static(dir.path(), "com.example.w", "index.html");
        assert!(r.is_some());

        let r2 = serve_static(dir.path(), "com.example.w", "../../toolbox.db");
        assert!(r2.is_none(), "目录穿越应被拒绝");
    }

    #[test]
    fn bridge_ping_and_permission_gate() {
        let dir = tempfile::tempdir().unwrap();
        let conn = registry::open(dir.path()).unwrap();
        registry::insert(
            &conn,
            &registry::StoredPlugin {
                id: "com.example.w".into(),
                name: "w".into(),
                version: "1.0.0".into(),
                plugin_type: "web".into(),
                description: None,
                category: None,
                group: None,
                installed_at: "0".into(),
                enabled: true,
                granted_permissions: vec![], // 未授权任何权限
                manifest_json: r#"{"specVersion":"1.0","id":"com.example.w","name":"w","version":"1.0.0","type":"web","entry":{"main":"index.html"},"permissions":[]}"#.into(),
                root: "".into(),
                auto_start: false,
                exit_on_close: false,
            },
        )
        .unwrap();

        // ping 免权限
        let r = handle_bridge(dir.path(), None, "com.example.w", "ping", b"{}");
        assert_eq!(r["ok"], json!(true));

        // notify 未授权 → permission denied
        let r2 = handle_bridge(dir.path(), None, "com.example.w", "notify", br#"{"title":"t","body":"b"}"#);
        assert!(
            r2["error"].as_str().unwrap_or("").contains("permission denied"),
            "未授权 notify 应被拒绝：{r2}"
        );

        // storage 默认可用
        let r3 = handle_bridge(dir.path(), None, "com.example.w", "storage/set", br#"{"key":"k","value":"v"}"#);
        assert_eq!(r3["ok"], json!(true));
        let r4 = handle_bridge(dir.path(), None, "com.example.w", "storage/get", br#"{"key":"k"}"#);
        assert_eq!(r4, json!("v"));
    }
}
