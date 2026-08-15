//! Native 插件运行时（M3）
//!
//! 对齐 docs/02-插件规范草案.md §4.3：
//! - 独立 exe 进程，JSON-RPC 2.0 over stdio（每行一个 JSON 对象）
//! - 生命周期：on-demand（点击启动）/ resident（宿主启动拉起）
//! - 握手：宿主发 initialize（含宿主版本、权限快照）→ 插件回 ready
//! - 安全模型：插件为独立进程，宿主通过「进程隔离 + 安装时权限告知」控制；
//!   插件→宿主的能力请求（bridge）由宿主按权限快照过滤（M3-2 Broker）
//!
//! 进程创建使用 CreateProcessW（windows crate）：lpApplicationName 直接传可执行文件路径，
//! 不经 shell 解析、无命令行拼接（与"参数列表 spawn"等价）；stdio 经匿名管道传递。

use crate::plugin::registry;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows::Win32::System::Threading::{
    CreateProcessW, TerminateProcess, STARTF_USESTDHANDLES, STARTUPINFOW, PROCESS_INFORMATION,
};

/// 握手超时
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct NativeHost {
    data_root: PathBuf,
    /// 运行中的插件进程：插件 id → 进程句柄（HANDLE 为 raw pointer 非 Send，转 usize 存储）
    processes: Mutex<HashMap<String, usize>>,
}

#[derive(Debug)]
pub enum NativeError {
    PluginNotFound(String),
    NotNative(String),
    Registry(registry::RegistryError),
    Manifest(String),
    ExeMissing(PathBuf),
    Spawn { target: String, source: String },
    Handshake(String),
    #[allow(dead_code)] // 预留管理 UI 使用
    NotRunning(String),
}

impl std::fmt::Display for NativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NativeError::PluginNotFound(id) => write!(f, "插件不存在：{id}"),
            NativeError::NotNative(id) => write!(f, "插件 {id} 不是 native 类型"),
            NativeError::Registry(e) => write!(f, "{e}"),
            NativeError::Manifest(e) => write!(f, "manifest 解析失败：{e}"),
            NativeError::ExeMissing(p) => write!(f, "插件可执行文件不存在：{}", p.display()),
            NativeError::Spawn { target, source } => write!(f, "启动原生插件失败：{target}（{source}）"),
            NativeError::Handshake(e) => write!(f, "原生插件握手失败：{e}"),
            NativeError::NotRunning(id) => write!(f, "原生插件未在运行：{id}"),
        }
    }
}

impl std::error::Error for NativeError {}

impl From<registry::RegistryError> for NativeError {
    fn from(e: registry::RegistryError) -> Self {
        NativeError::Registry(e)
    }
}

impl NativeHost {
    pub fn new(data_root: PathBuf) -> Self {
        Self {
            data_root,
            processes: Mutex::new(HashMap::new()),
        }
    }

    /// 启动（on-demand 或 resident 均走此路径）；已在运行则忽略
    pub fn open_plugin(&self, plugin_id: &str) -> Result<(), NativeError> {
        {
            let procs = self.processes.lock().unwrap();
            if procs.contains_key(plugin_id) {
                return Ok(());
            }
        }

        // 读取插件信息
        let conn = registry::open(&self.data_root)?;
        let plugin = registry::get(&conn, plugin_id)?
            .ok_or_else(|| NativeError::PluginNotFound(plugin_id.to_string()))?;
        if plugin.plugin_type != "native" {
            return Err(NativeError::NotNative(plugin_id.to_string()));
        }
        let manifest: crate::plugin::manifest::Manifest =
            serde_json::from_str(&plugin.manifest_json)
                .map_err(|e| NativeError::Manifest(e.to_string()))?;
        let exe_rel = manifest
            .entry
            .main
            .ok_or_else(|| NativeError::Manifest("native 插件缺少 entry.main".into()))?;
        let exe = Path::new(&plugin.root).join(&exe_rel);
        if !exe.exists() {
            return Err(NativeError::ExeMissing(exe.clone()));
        }

        // CreateProcessW 创建进程 + 匿名管道（stdin/stdout）
        let spawned = spawn_native(&exe).map_err(|e| NativeError::Spawn {
            target: exe.display().to_string(),
            source: e,
        })?;

        // 握手：写 initialize（JSON 行）→ 读 ready（带超时）
        let init = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "hostVersion": env!("CARGO_PKG_VERSION"),
                "permissions": plugin.granted_permissions,
                "pluginRoot": plugin.root
            }
        });
        let mut init_bytes = init.to_string().into_bytes();
        init_bytes.push(b'\n');
        if unsafe { write_pipe(spawned.stdin_write, &init_bytes) }.is_err() {
            let _ = kill_process(spawned.process);
            return Err(NativeError::Handshake("写入 initialize 失败".into()));
        }

        // 读 ready：stdout 管道读（带超时轮询）
        let mut buf = vec![0u8; 65536];
        let mut acc = Vec::new();
        let deadline = std::time::Instant::now() + HANDSHAKE_TIMEOUT;
        let mut got_ready = false;
        while std::time::Instant::now() < deadline {
            match unsafe { read_pipe_available(spawned.stdout_read, &mut buf) } {
                Some(Ok(n)) if n > 0 => {
                    acc.extend_from_slice(&buf[..n]);
                    if let Some(pos) = acc.iter().position(|&b| b == b'\n') {
                        let line = String::from_utf8_lossy(&acc[..pos]).to_string();
                        if let Ok(v) = serde_json::from_str::<Value>(&line) {
                            if v.get("result").is_some() || v.get("error").is_some() {
                                got_ready = true;
                            }
                        }
                        break;
                    }
                }
                Some(Ok(_)) => std::thread::sleep(Duration::from_millis(50)),
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        if !got_ready {
            let _ = kill_process(spawned.process);
            return Err(NativeError::Handshake("未收到 ready 响应（超时或协议错误）".into()));
        }
        println!("[native] {plugin_id} handshake ok");

        // 读线程：持续读取插件上报（bridge 请求 / 响应）
        // HANDLE 为 raw pointer 非 Send，转 usize 跨线程后再转回
        let stdout_read = spawned.stdout_read.0 as usize;
        let stdin_write = spawned.stdin_write.0 as usize;
        let plugin_id2 = plugin_id.to_string();
        let data_root2 = self.data_root.clone();
        std::thread::spawn(move || {
            let stdout_read = HANDLE(stdout_read as *mut _);
            let stdin_write = HANDLE(stdin_write as *mut _);
            let mut buf = vec![0u8; 65536];
            let mut acc: Vec<u8> = Vec::new();
            loop {
                match unsafe { read_pipe_available(stdout_read, &mut buf) } {
                    Some(Ok(n)) if n > 0 => {
                        acc.extend_from_slice(&buf[..n]);
                        while let Some(pos) = acc.iter().position(|&b| b == b'\n') {
                            let line = String::from_utf8_lossy(&acc[..pos]).to_string();
                            acc.drain(..=pos);
                            let t = line.trim();
                            if t.is_empty() {
                                continue;
                            }
                            println!("[native:{plugin_id2}] << {t}");
                            // Broker：处理插件发来的 bridge 请求（M3-2）
                            if let Ok(v) = serde_json::from_str::<Value>(t) {
                                if v.get("method").and_then(Value::as_str) == Some("bridge") {
                                    let resp = broker_handle(
                                        &data_root2,
                                        &plugin_id2,
                                        &v,
                                    );
                                    if resp != Value::Null {
                                        let mut line_out = resp.to_string().into_bytes();
                                        line_out.push(b'\n');
                                        let _ = unsafe { write_pipe(stdin_write, &line_out) };
                                    }
                                }
                            }
                        }
                    }
                    // None = 暂时无数据（正常等待）；Some(Err) = 管道断开/错误 → 退出
                    Some(Ok(_)) | None => std::thread::sleep(Duration::from_millis(100)),
                    Some(Err(_)) => break,
                }
            }
            let _ = unsafe { CloseHandle(stdout_read) };
            let _ = unsafe { CloseHandle(stdin_write) };
            println!("[native:{plugin_id2}] stdout closed");
        });

        // 记录进程句柄
        self.processes
            .lock()
            .unwrap()
            .insert(plugin_id.to_string(), spawned.process.0 as usize);
        // 后台隐藏任务栏图标：轮询该进程的可见窗口并加 WS_EX_TOOLWINDOW
        // cfg(not(test))：GetWindowLongPtrW/SetWindowLongPtrW 在测试二进制中触发
        // 0xc0000139（STATUS_ENTRYPOINT_NOT_FOUND）链接问题
        #[cfg(not(test))]
        if let Ok(pid) = get_process_id(spawned.process) {
            std::thread::spawn(move || hide_windows_from_taskbar(pid));
        }
        Ok(())
    }

    /// 停止插件进程
    pub fn stop_plugin(&self, plugin_id: &str) -> Result<(), NativeError> {
        let mut procs = self.processes.lock().unwrap();
        if let Some(h) = procs.remove(plugin_id) {
            let h = HANDLE(h as *mut _);
            let _ = kill_process(h);
            let _ = unsafe { CloseHandle(h) };
        }
        Ok(())
    }

    /// 插件是否在运行
    #[allow(dead_code)] // 预留管理 UI 使用
    pub fn is_running(&self, plugin_id: &str) -> bool {
        self.processes.lock().unwrap().contains_key(plugin_id)
    }

    /// 启动所有 resident 生命周期插件（宿主启动时调用）
    pub fn start_resident(&self) {
        let Ok(conn) = registry::open(&self.data_root) else {
            return;
        };
        let Ok(list) = registry::list(&conn) else {
            return;
        };
        for p in list {
            if p.plugin_type != "native" || !p.enabled {
                continue;
            }
            let Ok(manifest) =
                serde_json::from_str::<crate::plugin::manifest::Manifest>(&p.manifest_json)
            else {
                continue;
            };
            if manifest.entry.lifecycle.as_deref() == Some("resident") {
                let host = NativeHost::new(self.data_root.clone());
                std::thread::spawn(move || {
                    if let Err(e) = host.open_plugin(&p.id) {
                        println!("[native] resident 启动失败 {}: {e}", p.id);
                    }
                });
            }
        }
    }
}

/// 写入匿名管道
unsafe fn write_pipe(handle: HANDLE, data: &[u8]) -> Result<(), String> {
    let mut written: u32 = 0;
    WriteFile(handle, Some(data), Some(&mut written), None).map_err(|e| e.to_string())
}

/// 非阻塞读取管道可用数据（None=无数据，Some(Err)=管道关闭/错误）
unsafe fn read_pipe_available(handle: HANDLE, buf: &mut [u8]) -> Option<std::io::Result<usize>> {
    let mut avail: u32 = 0;
    let r = PeekNamedPipe(handle, None, 0, None, Some(&mut avail), None);
    if r.is_err() {
        return Some(Err(std::io::Error::last_os_error()));
    }
    if avail == 0 {
        return None;
    }
    let mut read: u32 = 0;
    let to_read = (avail as usize).min(buf.len()) as u32;
    let r2 = ReadFile(handle, Some(&mut buf[..to_read as usize]), Some(&mut read), None);
    match r2 {
        Ok(()) => Some(Ok(read as usize)),
        Err(_) => Some(Err(std::io::Error::last_os_error())),
    }
}

/// 终止进程
fn kill_process(handle: HANDLE) -> Result<(), String> {
    unsafe { TerminateProcess(handle, 1).map_err(|e| e.to_string()) }
}

/// 进程句柄 → PID
#[cfg(not(test))]
fn get_process_id(handle: HANDLE) -> Result<u32, String> {
    use windows::Win32::System::Threading::GetProcessId;
    unsafe { Ok(GetProcessId(handle)) }
}

/// 后台轮询（最长 30s）：给该进程的可见窗口加 WS_EX_TOOLWINDOW（不在任务栏显示）
#[cfg(not(test))]
fn hide_windows_from_taskbar(pid: u32) {
    use std::cell::Cell;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
        IsWindowVisible, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };

    thread_local! {
        static TARGET_PID: Cell<u32> = const { Cell::new(0) };
    }
    TARGET_PID.set(pid);

    unsafe extern "system" fn enum_proc(h: windows::Win32::Foundation::HWND, _: windows::Win32::Foundation::LPARAM) -> windows::core::BOOL {
        if !IsWindowVisible(h).as_bool() {
            return true.into();
        }
        let mut wpid: u32 = 0;
        let _ = GetWindowThreadProcessId(h, Some(&mut wpid));
        if wpid != TARGET_PID.get() {
            return true.into();
        }
        // 跳过全屏覆盖层类窗口的尺寸约束：一律加 TOOLWINDOW 即可
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize);
        let mut r = windows::Win32::Foundation::RECT::default();
        let _ = GetWindowRect(h, &mut r);
        true.into()
    }

    for _ in 0..150 {
        unsafe {
            let _ = EnumWindows(Some(enum_proc), windows::Win32::Foundation::LPARAM(0));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Broker：处理插件发来的 bridge 请求（M3-2）
/// 权限校验以「安装时授权快照」为准；未授权或未知 API 返回 error（不回 Null 表示无响应）
fn broker_handle(data_root: &Path, plugin_id: &str, req: &Value) -> Value {
    let api = req.pointer("/params/api").and_then(Value::as_str).unwrap_or("");
    let args = req.pointer("/params/args").cloned().unwrap_or(Value::Null);
    let id = req.get("id").cloned().unwrap_or(Value::Null);

    // 读取插件授权快照
    let granted: Vec<String> = match registry::open(data_root)
        .and_then(|conn| registry::get(&conn, plugin_id))
    {
        Ok(Some(p)) => p.granted_permissions,
        _ => Vec::new(),
    };
    let has = |p: &str| granted.iter().any(|g| g == p);

    let result = match api {
        "notify" => {
            if !has("notification") {
                json!({"error": "permission denied: notification"})
            } else {
                let title = args.get("title").and_then(Value::as_str).unwrap_or("工具箱");
                let body = args.get("body").and_then(Value::as_str).unwrap_or("");
                println!("[native-bridge:{plugin_id}] notify: {title}: {body}");
                json!({"ok": true})
            }
        }
        "ping" => json!({"pong": true}),
        _ => json!({"error": format!("unknown bridge api: {api}")}),
    };

    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

/// CreateProcessW 创建进程 + 匿名管道
struct Spawned {
    process: HANDLE,
    stdin_write: HANDLE,
    stdout_read: HANDLE,
}

fn spawn_native(exe: &Path) -> Result<Spawned, String> {
    unsafe {
        // 1. 创建两个匿名管道（stdin/stdout）
        let mut in_read = HANDLE::default();
        let mut in_write = HANDLE::default();
        let mut out_read = HANDLE::default();
        let mut out_write = HANDLE::default();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        CreatePipe(&mut in_read as *mut _, &mut in_write as *mut _, Some(&sa), 0)
            .map_err(|e| e.to_string())?;
        CreatePipe(&mut out_read as *mut _, &mut out_write as *mut _, Some(&sa), 0)
            .map_err(|e| e.to_string())?;
        // 父进程侧句柄不继承（子进程只继承对端）
        SetHandleInformation(in_write, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            .map_err(|e| e.to_string())?;
        SetHandleInformation(out_read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            .map_err(|e| e.to_string())?;

        // 2. STARTUPINFO + CreateProcessW
        let wide_exe: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
        let cmdline = format!("\"{}\"", exe.display());
        let wide_cmd: Vec<u16> = cmdline.encode_utf16().collect();

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            hStdInput: in_read,
            hStdOutput: out_write,
            hStdError: out_write,
            dwFlags: STARTF_USESTDHANDLES,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();

        let r = CreateProcessW(
            PCWSTR(wide_exe.as_ptr()),
            Some(PWSTR(wide_cmd.as_ptr() as *mut u16)),
            None, // 进程安全属性（无需额外句柄继承）
            None,
            true, // bInheritHandles（子进程继承管道句柄）
            Default::default(),
            None,
            PCWSTR::null(),
            &si,
            &mut pi,
        );
        // 父进程关闭继承端
        let _ = CloseHandle(in_read);
        let _ = CloseHandle(out_write);
        let _ = CloseHandle(si.hStdInput);
        let _ = CloseHandle(si.hStdOutput);
        let _ = CloseHandle(si.hStdError);
        if let Err(e) = r {
            let _ = CloseHandle(in_write);
            let _ = CloseHandle(out_read);
            return Err(format!("CreateProcessW 失败：{e}"));
        }
        let _ = CloseHandle(pi.hThread);
        Ok(Spawned {
            process: pi.hProcess,
            stdin_write: in_write,
            stdout_read: out_read,
        })
    }
}
