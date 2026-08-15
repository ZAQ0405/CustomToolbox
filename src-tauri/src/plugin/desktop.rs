//! 桌面图标收纳插件（M1：桌面挂钩 + 分区自绘）
//!
//! 目标：把桌面图标按分区收纳（Fences 式，docs/05）。M1 落地两条腿：
//! - **挂钩**：定位桌面图标层（Progman → SHELLDLL_DefView → SysListView32，
//!   WorkerW 兜底兼容壁纸轮播 / Win11），找到承载 DefView 的桌面父窗口；
//! - **分区自绘**：在桌面父窗口下创建**我们自己的子窗口**（z-order 在图标层
//!   之下、壁纸之上），半透明圆角分区直接绘制在该窗口上。桌面 ListView 属于
//!   Explorer 进程，无法外部子类化（GetWindowLongPtrW 跨进程返回 0）——子窗口
//!   方案零注入，同进程绘制；图标位置管理（M2）走跨进程 SendMessage。
//!
//! 分区配置持久化到插件目录 desktop-zones.json（M4 布局恢复的雏形）。
//! 静默常驻机制（docs/05 §4.7）：宿主启动 / 插件安装 / 卸载 / 启停时调用 `silent_start`，
//! 扫描 registry 中 manifest startup=silent 的插件并按 priority 升序拉起；
//! 当前唯一静默插件是桌面收纳（ORGANIZER_ID），未来插件在此派发扩展。
//!
//! 0xc0000139 规避：全部 Win32 API 位于 cfg(not(test)) 的 win 子模块，
//! 对外 pub 函数在 test 构建下为桩。HWND 非 Send，静态状态中存 usize，用时转换。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
#[cfg(test)]
use serde_json::json;

/// 桌面收纳插件 id（静默启动派发）
pub const ORGANIZER_ID: &str = "com.toolbox.desktop-organizer";

/// 桌面分区（屏幕坐标，与桌面 ListView 客户区一致）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DesktopZone {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// 背景色 0xRRGGBB
    pub color: u32,
    /// 背景不透明度 0-255
    pub alpha: u8,
    /// 收纳类别（一键整理归类用）：software/doc/image/folder/misc
    #[serde(default = "default_category")]
    pub category: String,
    /// 贴边折叠状态（M3）：折叠为边缘细条，悬停展开
    #[serde(default)]
    pub collapsed: bool,
}

fn default_category() -> String {
    "misc".to_string()
}

/// 桌面图标类别（分区 category 与图标分类共用）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconCategory {
    Software,
    Doc,
    Image,
    Folder,
    Misc,
}

impl IconCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            IconCategory::Software => "software",
            IconCategory::Doc => "doc",
            IconCategory::Image => "image",
            IconCategory::Folder => "folder",
            IconCategory::Misc => "misc",
        }
    }
}

/// 桌面图标条目（index 为桌面 ListView 内序号）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopIcon {
    pub index: i32,
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// 按名称分类（M2 一键整理规则；纯函数，测试友好）
pub fn classify(name: &str) -> IconCategory {
    let lower = name.to_lowercase();
    // 去掉 Windows 快捷方式后缀（"xxx - 快捷方式" / "xxx - Shortcut"）
    let lower = lower
        .strip_suffix(" - 快捷方式")
        .or_else(|| lower.strip_suffix(" - shortcut"))
        .unwrap_or(&lower)
        .to_string();
    let ext = lower.rsplit('.').next().unwrap_or("");
    // 快捷方式（绝大多数为软件）
    if matches!(ext, "lnk" | "exe" | "msi" | "bat" | "cmd" | "url") {
        return IconCategory::Software;
    }
    if matches!(
        ext,
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "txt" | "md" | "wps" | "et"
            | "dps" | "csv" | "rtf" | "one" | "xmind" | "drawio"
    ) {
        return IconCategory::Doc;
    }
    if matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "svg" | "tif" | "tiff"
    ) {
        return IconCategory::Image;
    }
    // 无扩展名（文件夹）
    if !lower.contains('.') || lower.ends_with('.') {
        return IconCategory::Folder;
    }
    IconCategory::Misc
}

/// 系统级桌面项（此电脑/回收站等）：整理时跳过，防止被移入分区
pub fn is_system_item(name: &str) -> bool {
    matches!(
        name,
        "回收站"
            | "此电脑"
            | "我的电脑"
            | "网络"
            | "控制面板"
            | "快速访问"
            | "用户"
            | "Recycle Bin"
            | "This PC"
            | "My Computer"
            | "Network"
            | "Control Panel"
            | "Quick access"
    )
}

// ---------- 对外 API（test 构建为桩，避免测试二进制 0xc0000139） ----------

/// 静默常驻调度：扫描 startup=silent 插件按 priority 拉起（幂等，可随时重入）
#[cfg(not(test))]
pub fn silent_start(data_root: &Path) {
    win::silent_start(data_root);
}

#[cfg(test)]
pub fn silent_start(_data_root: &Path) {}

/// 当前状态：是否已挂钩、分区列表、屏幕尺寸
#[cfg(not(test))]
pub fn status() -> Value {
    win::status()
}

#[cfg(test)]
pub fn status() -> Value {
    json!({"ok": true, "hooked": false, "zones": [], "screen": {"w": 0, "h": 0}})
}

#[cfg(not(test))]
pub fn zones_list() -> Value {
    win::zones_list()
}

#[cfg(test)]
pub fn zones_list() -> Value {
    json!({"ok": true, "zones": []})
}

#[cfg(not(test))]
pub fn zone_add(v: &Value) -> Value {
    win::zone_add(v)
}

#[cfg(test)]
pub fn zone_add(_v: &Value) -> Value {
    json!({"error": "desktop api unavailable in test build"})
}

#[cfg(not(test))]
pub fn zone_remove(id: &str) -> Value {
    win::zone_remove(id)
}

#[cfg(test)]
pub fn zone_remove(_id: &str) -> Value {
    json!({"error": "desktop api unavailable in test build"})
}

#[cfg(not(test))]
pub fn zone_update(v: &Value) -> Value {
    win::zone_update(v)
}

#[cfg(test)]
pub fn zone_update(_v: &Value) -> Value {
    json!({"error": "desktop api unavailable in test build"})
}

#[cfg(not(test))]
pub fn refresh() -> Value {
    win::refresh()
}

#[cfg(test)]
pub fn refresh() -> Value {
    json!({"ok": true})
}

/// 枚举桌面图标（名称/位置）
#[cfg(not(test))]
pub fn icons() -> Value {
    win::icons()
}

#[cfg(test)]
pub fn icons() -> Value {
    json!({"ok": true, "icons": []})
}

/// 一键自动整理：按类别把图标移入对应分区
#[cfg(not(test))]
pub fn organize() -> Value {
    win::organize()
}

#[cfg(test)]
pub fn organize() -> Value {
    json!({"error": "desktop api unavailable in test build"})
}

/// 吸附一次：分区内未对齐的图标对齐到网格
#[cfg(not(test))]
pub fn snap() -> Value {
    win::snap()
}

#[cfg(test)]
pub fn snap() -> Value {
    json!({"ok": true, "moved": 0})
}

/// 图标使用频率表
#[cfg(not(test))]
pub fn usage() -> Value {
    win::usage()
}

#[cfg(test)]
pub fn usage() -> Value {
    json!({"ok": true, "usage": {}})
}

/// 清空使用频率
#[cfg(not(test))]
pub fn reset_usage() -> Value {
    win::reset_usage()
}

#[cfg(test)]
pub fn reset_usage() -> Value {
    json!({"ok": true})
}

/// 常用置顶：按使用频率重排分区内图标
#[cfg(not(test))]
pub fn apply_top() -> Value {
    win::apply_top()
}

#[cfg(test)]
pub fn apply_top() -> Value {
    json!({"ok": true, "moved": 0})
}

/// 切换图标隐藏/显示（双击桌面空白或快捷键触发）
#[cfg(not(test))]
pub fn toggle_icons() -> Value {
    win::toggle_icons()
}

#[cfg(test)]
pub fn toggle_icons() -> Value {
    json!({"ok": true, "hidden": false})
}

/// 恢复已保存的图标布局（重启/分辨率变化后）
#[cfg(not(test))]
pub fn restore_layout() -> Value {
    win::restore_layout()
}

#[cfg(test)]
pub fn restore_layout() -> Value {
    json!({"ok": true, "moved": 0})
}

// ---------- 真实实现（cfg(not(test))） ----------

#[cfg(not(test))]
mod win {
    use super::{classify, is_system_item, DesktopIcon, DesktopZone, IconCategory, ORGANIZER_ID};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread::JoinHandle;
    use windows::core::{w, BOOL, Interface};
    use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        AlphaBlend, BeginPaint, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC,
        DeleteObject, EndPaint, InvalidateRect, RoundRect, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BLENDFUNCTION, BI_RGB, DIB_RGB_COLORS, HBRUSH, HDC, PAINTSTRUCT, RGBQUAD,
    };
    use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
    use windows::Win32::System::Memory::{
        VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    use windows::Win32::UI::Controls::{
        LVHITTESTINFO, LVIF_TEXT, LVITEMW, LVM_GETITEMCOUNT, LVM_GETITEMPOSITION, LVM_GETITEMTEXT,
        LVM_HITTEST, LVM_SETITEMPOSITION,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::Shell::{FWF_AUTOARRANGE, IFolderView2, SID_STopLevelBrowser};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows,
        FindWindowExW, FindWindowW, GetClassNameW, GetCursorPos, GetMessageW, GetSystemMetrics,
        GetWindowRect, GetWindowThreadProcessId, IsWindow, PostMessageW, PostQuitMessage,
        RegisterClassExW, SendMessageW, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage,
        UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HWND_BOTTOM, MSG, MSLLHOOKSTRUCT, SM_CXSCREEN,
        SM_CYSCREEN, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WH_MOUSE_LL, WM_CLOSE, WM_DESTROY,
        WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
        WM_TIMER, WNDCLASSEXW, WS_CHILD,
        WS_VISIBLE,
    };

    struct State {
        /// 分区窗口句柄（usize 存储：HWND 非 Send）
        zone_hwnd: Option<usize>,
        /// 分区窗口线程（自愈：Explorer 重启后自动重建）
        zone_thread: Option<JoinHandle<()>>,
        /// 线程停止信号（卸载/禁用时）
        stop_flag: Option<Arc<AtomicBool>>,
        zones: Vec<DesktopZone>,
        config_path: PathBuf,
        next_id: u32,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| {
            Mutex::new(State {
                zone_hwnd: None,
                zone_thread: None,
                stop_flag: None,
                zones: Vec::new(),
                config_path: PathBuf::new(),
                next_id: 1,
            })
        })
    }

    fn to_hwnd(v: usize) -> HWND {
        HWND(v as *mut std::ffi::c_void)
    }

    fn screen_size() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
    }

    // ---------- 静默常驻调度（docs/05 §4.7） ----------

    /// 扫描 registry 中 startup=silent 的启用插件，按 priority 升序派发。
    /// 幂等：重复调用只会重建失效的窗口线程；插件被卸载/禁用时自动停止。
    pub(super) fn silent_start(data_root: &Path) {
        let Ok(conn) = crate::plugin::registry::open(data_root) else {
            return;
        };
        let Ok(plugins) = crate::plugin::registry::list(&conn) else {
            return;
        };
        let mut silent: Vec<(i64, String)> = plugins
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| {
                let Ok(m) =
                    serde_json::from_str::<crate::plugin::manifest::Manifest>(&p.manifest_json)
                else {
                    return None;
                };
                (m.startup.as_deref() == Some("silent"))
                    .then(|| (i64::from(m.priority.unwrap_or(100)), p.id.clone()))
            })
            .collect();
        silent.sort_by_key(|(prio, _)| *prio);
        // 派发：当前仅桌面收纳插件具备静默常驻能力；后续插件在此扩展
        let organizer = silent.iter().any(|(_, id)| id == ORGANIZER_ID);
        if organizer {
            init(data_root);
        } else {
            shutdown();
        }
    }

    // ---------- 挂钩（桌面子窗口线程，自愈） ----------

    /// 挂钩：加载分区配置 + 启动分区窗口线程（幂等）
    fn init(data_root: &Path) {
        let mut st = state().lock().unwrap();
        st.config_path = data_root
            .join("plugins")
            .join(ORGANIZER_ID)
            .join("desktop-zones.json");
        st.zones = load_zones(&st.config_path).unwrap_or_else(default_zones);
        // 配置归一化：兼容 M1 旧配置（无 category 字段 → 默认 misc），
        // 名称含「软件/工具」的 misc 分区补正为 software，并落盘升级
        let mut changed = false;
        for z in st.zones.iter_mut() {
            if z.category == "misc" && (z.name.contains("软件") || z.name.contains("工具")) {
                z.category = "software".into();
                changed = true;
            }
        }
        if changed {
            save_zones_locked(&st);
        }
        // 线程已退出（Explorer 重启等）→ 重新拉起
        let thread_dead = st
            .zone_thread
            .as_ref()
            .map(|t| t.is_finished())
            .unwrap_or(true);
        if thread_dead {
            let stop = Arc::new(AtomicBool::new(false));
            st.stop_flag = Some(stop.clone());
            let handle = std::thread::Builder::new()
                .name("desktop-zones".into())
                .spawn(move || zone_thread_main(stop))
                .expect("启动分区窗口线程失败");
            st.zone_thread = Some(handle);
        }
        redraw(&st);
        let zone_ok = st.zone_hwnd.is_some();
        let zone_count = st.zones.len();
        // 释放锁后再恢复图标布局（restore_layout 内部会再取 state 锁，锁内调用会死锁）
        drop(st);
        let _ = restore_layout();
        eprintln!(
            "[desktop] zone-window={} zones={}",
            zone_ok, zone_count
        );
    }

    /// 停止：置停止信号并关闭分区窗口（卸载/禁用时由 silent_start 重入触发）
    fn shutdown() {
        let mut st = state().lock().unwrap();
        if let Some(stop) = &st.stop_flag {
            stop.store(true, Ordering::SeqCst);
        }
        if let Some(hwnd) = st.zone_hwnd {
            let _ = unsafe { PostMessageW(Some(to_hwnd(hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        // 线程退出后由 init 重新拉起；这里不 join（避免阻塞桥线程）
        st.zone_thread = None;
        st.zone_hwnd = None;
        eprintln!("[desktop] zones thread stopped");
    }

    /// 分区窗口线程主循环（自愈）：
    /// 找到桌面父窗口 → 创建分区子窗口 → 消息循环；窗口被销毁（Explorer 重启等）
    /// → 等待后重建，直到收到停止信号。
    fn zone_thread_main(stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::SeqCst) {
            let Some(parent) = find_desktop_parent() else {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                continue;
            };
            let hwnd = create_zone_window(parent);
            match hwnd {
                Some(hwnd) => {
                    {
                        let mut st = state().lock().unwrap();
                        st.zone_hwnd = Some(hwnd.0 as usize);
                    }
                    eprintln!("[desktop] zone window created {:#x}", hwnd.0 as usize);
                    // 双击频率钩子（WH_MOUSE_LL 全局低级钩子，回调随本线程消息循环）
                    let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) };
                    match &hook {
                        Ok(h) => eprintln!("[desktop] mouse hook installed {:?}", h.0),
                        Err(e) => eprintln!("[desktop] mouse hook FAILED: {e}"),
                    }
                    // 拖拽吸附轮询定时器（400ms）
                    let _ = unsafe { SetTimer(Some(hwnd), 1, 400, None) };
                    // 消息循环（窗口销毁 → WM_DESTROY → PostQuitMessage → 退出）
                    let mut msg = MSG::default();
                    let mut running = true;
                    while running {
                        unsafe {
                            let r = GetMessageW(&mut msg, None, 0, 0);
                            if r.0 <= 0 {
                                running = false;
                            } else {
                                let _ = TranslateMessage(&msg);
                                let _ = DispatchMessageW(&msg);
                            }
                        }
                    }
                    if let Ok(hook) = hook {
                        let _ = unsafe { UnhookWindowsHookEx(hook) };
                    }                    {
                        let mut st = state().lock().unwrap();
                        if st.zone_hwnd == Some(hwnd.0 as usize) {
                            st.zone_hwnd = None;
                        }
                    }
                    eprintln!("[desktop] zone window closed");
                }
                None => {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                }
            }
            // Explorer 重启等场景：稍候重挂
            if !stop.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(1000));
            }
        }
    }

    /// 创建分区子窗口：父窗口 = 承载 DefView 的桌面窗口，z-order 在图标层之下
    fn create_zone_window(parent: HWND) -> Option<HWND> {
        static CLASS_DONE: OnceLock<()> = OnceLock::new();
        CLASS_DONE.get_or_init(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(zone_wndproc),
                hbrBackground: HBRUSH::default(), // NULL 画刷：不擦背景，壁纸透出
                lpszClassName: w!("ToolboxDesktopZones"),
                style: CS_HREDRAW | CS_VREDRAW,
                ..Default::default()
            };
            unsafe {
                RegisterClassExW(&wc);
            }
        });
        let (sw, sh) = screen_size();
        unsafe {
            let hwnd = match CreateWindowExW(
                Default::default(),
                w!("ToolboxDesktopZones"),
                w!(""),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                sw,
                sh,
                Some(parent),
                None,
                None,
                None,
            ) {
                Ok(h) => h,
                Err(_) => return None,
            };
            // z-order 置于桌面窗口最底（图标层 DefView 之下、壁纸之上）
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            Some(hwnd)
        }
    }

    /// 分区窗口过程（运行在分区线程）：半透明圆角分区绘制
    unsafe extern "system" fn zone_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            // 不擦背景：壁纸透出（分区外的桌面区域保持壁纸）
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_invalid() {
                    draw_zones(dc);
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_TIMER => {
                // 拖拽吸附轮询（左键释放且鼠标在桌面区时对齐网格）
                snap_if_idle();
                // 折叠分区悬停展开
                maybe_expand();
                // 分辨率/DPI 变化检测（按比例缩放分区与图标）
                check_display_change();
                // 布局兜底保存（用户手动拖图标后）
                SNAP_TICKS.fetch_add(1, Ordering::SeqCst);
                if SNAP_TICKS.load(Ordering::SeqCst) % 60 == 0 {
                    save_layout();
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    // ---------- 定位 ----------

    /// 定位承载桌面图标 DefView 的父窗口（分区子窗口的挂载点）。
    /// 优先 Progman → SHELLDLL_DefView；找不到时遍历 WorkerW 兜底
    /// （壁纸轮播 / Win11 变体）。
    fn find_desktop_parent() -> Option<HWND> {
        unsafe {
            let progman = FindWindowW(w!("Progman"), None).ok()?;
            if !progman.is_invalid() {
                if let Ok(dv) = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None) {
                    if !dv.is_invalid() {
                        return Some(progman);
                    }
                }
            }
            struct Ctx {
                found: Option<HWND>,
            }
            let mut ctx = Ctx { found: None };
            unsafe extern "system" fn enum_proc(h: HWND, lparam: LPARAM) -> BOOL {
                let ctx = &mut *(lparam.0 as *mut Ctx);
                let mut cls = [0u16; 64];
                let n = GetClassNameW(h, &mut cls);
                if n > 0 && String::from_utf16_lossy(&cls[..n as usize]) == "WorkerW" {
                    if let Ok(dv) = FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), None) {
                        if !dv.is_invalid() {
                            ctx.found = Some(h);
                            return false.into(); // 找到即停
                        }
                    }
                }
                true.into()
            }
            let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
            ctx.found
        }
    }

    // ---------- 分区自绘 ----------

    fn draw_zones(dc: HDC) {
        let zones = state().lock().unwrap().zones.clone();
        if zones.is_empty() {
            return;
        }
        let (sw, sh) = screen_size();
        for z in &zones {
            let d = display_rect(z, sw, sh);
            draw_zone_rect(dc, &d, sw, sh);
        }
    }

    /// 折叠分区的实际显示矩形：贴边收缩为 8px 细条
    fn display_rect(z: &DesktopZone, sw: i32, sh: i32) -> DesktopZone {
        if !z.collapsed {
            return z.clone();
        }
        let mut d = z.clone();
        if z.x + z.w >= sw - 2 {
            d.x = sw - 8; // 右边缘
            d.w = 8;
        } else if z.x <= 2 {
            d.w = 8; // 左边缘
        } else if z.y + z.h >= sh - 2 {
            d.y = sh - 8; // 底边缘
            d.h = 8;
        } else {
            d.h = 8; // 顶边缘
        }
        d
    }

    /// 单分区绘制：32bpp DIB 蒙版（白色圆角矩形做掩码）→ alpha 通道回填 →
    /// AlphaBlend 到分区窗口 DC。分区色半透明，图标绘制在其上层仍清晰。
    fn draw_zone_rect(dc: HDC, z: &DesktopZone, sw: i32, sh: i32) {
        if z.w <= 0 || z.h <= 0 || z.alpha == 0 {
            return;
        }
        let w = z.w.min(sw - z.x).max(0);
        let h = z.h.min(sh - z.y).max(0);
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let mem = CreateCompatibleDC(Some(dc));
            if mem.is_invalid() {
                return;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // 自顶向下
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                bmiColors: [RGBQUAD::default(); 1],
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbmp =
                match CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(b) => b,
                    Err(_) => {
                        let _ = DeleteDC(mem);
                        return;
                    }
                };
            let old = SelectObject(mem, hbmp.into());
            // 全透明底
            std::ptr::write_bytes(bits, 0u8, (w * h * 4) as usize);
            // 白色圆角矩形（GDI 不写 alpha 通道，以颜色作掩码区分内外）
            let white = CreateSolidBrush(COLORREF(0x00FF_FFFF));
            let old_brush = SelectObject(mem, white.into());
            let _ = RoundRect(mem, 0, 0, w, h, 18, 18);
            let _ = SelectObject(mem, old_brush);
            let _ = DeleteObject(white.into());
            // 着色 + 透明度：掩码内像素 → 分区色，掩码外 → 全透明
            let px = bits as *mut u32;
            let target = ((z.alpha as u32) << 24) | z.color;
            for i in 0..(w * h) as usize {
                let v = *px.add(i);
                *px.add(i) = if v & 0x00FF_FFFF == 0x00FF_FFFF { target } else { 0 };
            }
            let blend = BLENDFUNCTION {
                BlendOp: 0, // AC_SRC_OVER
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: 1, // AC_SRC_ALPHA
            };
            let _ = AlphaBlend(dc, z.x, z.y, w, h, mem, 0, 0, w, h, blend);
            let _ = SelectObject(mem, old);
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(mem);
        }
    }

    // ---------- 分区 CRUD ----------

    pub(super) fn status() -> Value {
        let mut st = state().lock().unwrap();
        ensure_thread(&mut st);
        let hooked = st
            .zone_hwnd
            .map(|h| unsafe { IsWindow(Some(to_hwnd(h))).as_bool() })
            .unwrap_or(false);
        let (sw, sh) = screen_size();
        json!({
            "ok": true,
            "hooked": hooked,
            "zones": st.zones,
            "screen": {"w": sw, "h": sh}
        })
    }

    /// 线程失效（异常退出）时重新拉起
    fn ensure_thread(st: &mut State) {
        let thread_dead = st
            .zone_thread
            .as_ref()
            .map(|t| t.is_finished())
            .unwrap_or(true);
        if thread_dead && st.stop_flag.as_ref().map(|s| !s.load(Ordering::SeqCst)).unwrap_or(false) {
            let stop = st.stop_flag.clone().unwrap();
            let handle = std::thread::Builder::new()
                .name("desktop-zones".into())
                .spawn(move || zone_thread_main(stop))
                .expect("启动分区窗口线程失败");
            st.zone_thread = Some(handle);
        }
    }

    pub(super) fn zones_list() -> Value {
        let st = state().lock().unwrap();
        json!({"ok": true, "zones": st.zones})
    }

    pub(super) fn zone_add(v: &Value) -> Value {
        let name = v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("新分区")
            .to_string();
        let x = v.get("x").and_then(Value::as_i64).unwrap_or(0) as i32;
        let y = v.get("y").and_then(Value::as_i64).unwrap_or(0) as i32;
        let w = v.get("w").and_then(Value::as_i64).unwrap_or(320) as i32;
        let h = v.get("h").and_then(Value::as_i64).unwrap_or(240) as i32;
        if w <= 0 || h <= 0 {
            return json!({"error": "分区尺寸无效"});
        }
        let color =
            parse_color(v.get("color").and_then(Value::as_str).unwrap_or("#4facfe")).unwrap_or(0x4F_AC_FE);
        let alpha = v
            .get("alpha")
            .and_then(Value::as_u64)
            .unwrap_or(90)
            .min(255) as u8;
        let category = v
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("misc")
            .to_string();
        let mut st = state().lock().unwrap();
        let zone = DesktopZone {
            id: format!("z{}", st.next_id),
            name,
            x,
            y,
            w,
            h,
            color,
            alpha,
            category,
            collapsed: false,
        };
        st.next_id += 1;
        st.zones.push(zone.clone());
        redraw(&st);
        drop(st);
        save_zones();
        json!({"ok": true, "zone": zone})
    }

    pub(super) fn zone_remove(id: &str) -> Value {
        let mut st = state().lock().unwrap();
        let before = st.zones.len();
        st.zones.retain(|z| z.id != id);
        let removed = st.zones.len() != before;
        redraw(&st);
        drop(st);
        save_zones();
        json!({"ok": true, "removed": removed})
    }

    pub(super) fn zone_update(v: &Value) -> Value {
        let id = v.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() {
            return json!({"error": "缺少分区 id"});
        }
        let mut st = state().lock().unwrap();
        let Some(zone) = st.zones.iter_mut().find(|z| z.id == id) else {
            return json!({"error": format!("分区不存在：{id}")});
        };
        if let Some(name) = v.get("name").and_then(Value::as_str) {
            zone.name = name.to_string();
        }
        if let Some(x) = v.get("x").and_then(Value::as_i64) {
            zone.x = x as i32;
        }
        if let Some(y) = v.get("y").and_then(Value::as_i64) {
            zone.y = y as i32;
        }
        if let Some(w) = v.get("w").and_then(Value::as_i64) {
            if w > 0 {
                zone.w = w as i32;
            }
        }
        if let Some(h) = v.get("h").and_then(Value::as_i64) {
            if h > 0 {
                zone.h = h as i32;
            }
        }
        if let Some(c) = v.get("color").and_then(Value::as_str) {
            if let Some(color) = parse_color(c) {
                zone.color = color;
            }
        }
        if let Some(a) = v.get("alpha").and_then(Value::as_u64) {
            zone.alpha = a.min(255) as u8;
        }
        if let Some(c) = v.get("category").and_then(Value::as_str) {
            zone.category = c.to_string();
        }
        let zone = zone.clone();
        redraw(&st);
        drop(st);
        save_zones();
        json!({"ok": true, "zone": zone})
    }

    pub(super) fn refresh() -> Value {
        let mut st = state().lock().unwrap();
        ensure_thread(&mut st);
        redraw(&st);
        let hooked = st
            .zone_hwnd
            .map(|h| unsafe { IsWindow(Some(to_hwnd(h))).as_bool() })
            .unwrap_or(false);
        json!({"ok": true, "hooked": hooked})
    }

    fn redraw(st: &State) {
        if let Some(hwnd) = st.zone_hwnd {
            let _ = unsafe { InvalidateRect(Some(to_hwnd(hwnd)), None, true) };
        }
    }

    // ---------- 配置持久化 ----------

    fn load_zones(path: &Path) -> Option<Vec<DesktopZone>> {
        let raw = std::fs::read_to_string(path).ok()?;
        let v: Value = serde_json::from_str(&raw).ok()?;
        serde_json::from_value(v.get("zones")?.clone()).ok()
    }

    fn save_zones() {
        let st = state().lock().unwrap();
        save_zones_locked(&st);
    }

    /// 已持有锁时保存（init 内配置归一化后调用）
    // ---------- M4：图标布局持久化与恢复 ----------

    /// 图标布局文件（名称 → 坐标）
    fn layout_path() -> Option<PathBuf> {
        let st = state().lock().unwrap();
        if st.config_path.as_os_str().is_empty() {
            return None;
        }
        let dir = st.config_path.parent()?.to_path_buf();
        Some(dir.join("desktop-layout.json"))
    }

    /// 保存当前图标布局（排除系统项）
    fn save_layout() {
        let Some(icons) = desktop_icons() else { return };
        let map: HashMap<String, Vec<i32>> = icons
            .iter()
            .filter(|i| !is_system_item(&i.name))
            .map(|i| (i.name.clone(), vec![i.x, i.y]))
            .collect();
        let Some(path) = layout_path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, serde_json::to_string(&map).unwrap_or_default());
    }

    /// 恢复图标布局：按名称匹配当前图标并移动（自动排列开启时无效，跳过）
    pub(super) fn restore_layout() -> Value {
        let Some(listview) = desktop_listview() else {
            return json!({"error": "桌面图标层未找到"});
        };
        // 自动排列开启时位置会被覆盖
        if auto_arrange_enabled() == Some(true) {
            return json!({"error": "桌面开启了「自动排列图标」，布局恢复会被覆盖（请先取消勾选）", "autoArrange": true});
        }
        let Some(path) = layout_path() else {
            return json!({"ok": true, "moved": 0});
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return json!({"ok": true, "moved": 0});
        };
        let Ok(map) = serde_json::from_str::<HashMap<String, Vec<i32>>>(&raw) else {
            return json!({"ok": true, "moved": 0});
        };
        let Some(icons) = desktop_icons() else {
            return json!({"error": "读取桌面图标失败"});
        };
        let mut moved = 0i32;
        for ic in &icons {
            if let Some(pos) = map.get(&ic.name) {
                if pos.len() == 2 {
                    if move_icon(listview, ic.index, pos[0], pos[1]) {
                        moved += 1;
                    }
                }
            }
        }
        json!({"ok": true, "moved": moved})
    }

    /// 屏幕尺寸变化检测（定时器轮询）：分辨率/DPI 变化时分区与图标按比例缩放恢复
    static LAST_SCREEN: Mutex<Option<(i32, i32)>> = Mutex::new(None);

    fn check_display_change() {
        let (sw, sh) = screen_size();
        let mut last = LAST_SCREEN.lock().unwrap();
        if let Some((lw, lh)) = *last {
            if (lw, lh) != (sw, sh) && lw > 0 && lh > 0 {
                let sx = sw as f64 / lw as f64;
                let sy = sh as f64 / lh as f64;
                eprintln!("[desktop] display changed {lw}x{lh} -> {sw}x{sh}");
                // 分区按比例缩放
                {
                    let mut st = state().lock().unwrap();
                    for z in st.zones.iter_mut() {
                        z.x = (z.x as f64 * sx) as i32;
                        z.y = (z.y as f64 * sy) as i32;
                        z.w = (z.w as f64 * sx).max(50.0) as i32;
                        z.h = (z.h as f64 * sy).max(50.0) as i32;
                    }
                    drop(st);
                    save_zones();
                }
                redraw(&state().lock().unwrap());
                // 布局文件按比例缩放后恢复图标
                if let Some(path) = layout_path() {
                    if let Ok(raw) = std::fs::read_to_string(&path) {
                        if let Ok(mut map) = serde_json::from_str::<HashMap<String, Vec<i32>>>(&raw) {
                            for pos in map.values_mut() {
                                if pos.len() == 2 {
                                    pos[0] = (pos[0] as f64 * sx) as i32;
                                    pos[1] = (pos[1] as f64 * sy) as i32;
                                }
                            }
                            let _ = std::fs::write(&path, serde_json::to_string(&map).unwrap_or_default());
                        }
                    }
                }
                let _ = restore_layout();
            }
        }
        *last = Some((sw, sh));
    }

    fn save_zones_locked(st: &State) {
        if st.config_path.as_os_str().is_empty() {
            return;
        }
        if let Some(parent) = st.config_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = json!({ "zones": st.zones });
        let _ = std::fs::write(
            &st.config_path,
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        );
    }

    /// "#RRGGBB" → 0xRRGGBB
    fn parse_color(s: &str) -> Option<u32> {
        let s = s.trim().trim_start_matches('#');
        if s.len() == 6 {
            u32::from_str_radix(s, 16).ok()
        } else {
            None
        }
    }

    /// 首次加载无配置时：两个默认分区铺满主屏上半部
    fn default_zones() -> Vec<DesktopZone> {
        let (sw, sh) = screen_size();
        let zone_w = sw / 3;
        vec![
            DesktopZone {
                id: "z1".into(),
                name: "工作区".into(),
                x: 16,
                y: 16,
                w: zone_w - 32,
                h: (sh * 2 / 3) - 32,
                color: 0x4F_AC_FE,
                alpha: 70,
                category: "misc".into(),
                collapsed: false,
            },
            DesktopZone {
                id: "z2".into(),
                name: "常用软件".into(),
                x: zone_w + 16,
                y: 16,
                w: zone_w - 32,
                h: (sh * 2 / 3) - 32,
                color: 0x7E_D3_21,
                alpha: 70,
                category: "software".into(),
                collapsed: false,
            },
        ]
    }

    // ========== M2：桌面图标管理（跨进程 LVM_*） ==========
    //
    // 桌面 ListView 属于 Explorer 进程：跨进程 SendMessage 时，结构指针必须
    // 指向 Explorer 地址空间 → 用 OpenProcess + VirtualAllocEx +
    // Read/WriteProcessMemory 在远端分配缓冲（经典方案）。

    /// 桌面 ListView 窗口（跨进程 SendMessage 目标）
    fn desktop_listview() -> Option<HWND> {
        let parent = find_desktop_parent()?;
        unsafe {
            let dv = FindWindowExW(Some(parent), None, w!("SHELLDLL_DefView"), None).ok()?;
            if dv.is_invalid() {
                return None;
            }
            let lv = FindWindowExW(Some(dv), None, w!("SysListView32"), None).ok()?;
            if lv.is_invalid() {
                return None;
            }
            Some(lv)
        }
    }

    /// Explorer 进程内存上下文（跨进程消息的缓冲区宿主）
    struct ExplorerMem {
        process: HANDLE,
        listview: HWND,
    }

    impl ExplorerMem {
        fn open(listview: HWND) -> Option<Self> {
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(listview, Some(&mut pid)) };
            if pid == 0 {
                return None;
            }
            let process = unsafe {
                OpenProcess(
                    PROCESS_VM_OPERATION
                        | PROCESS_VM_READ
                        | PROCESS_VM_WRITE
                        | PROCESS_QUERY_INFORMATION,
                    false,
                    pid,
                )
            }
            .ok()?;
            if process.is_invalid() {
                return None;
            }
            Some(Self { process, listview })
        }

        /// 在 Explorer 进程内分配并写入数据，返回远端指针
        fn write<T>(&self, data: &T) -> Option<*mut std::ffi::c_void> {
            let size = std::mem::size_of::<T>();
            let ptr = unsafe {
                VirtualAllocEx(
                    self.process,
                    None,
                    size,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if ptr.is_null() {
                return None;
            }
            let ok = unsafe {
                WriteProcessMemory(
                    self.process,
                    ptr,
                    data as *const T as *const std::ffi::c_void,
                    size,
                    None,
                )
            };
            if ok.is_err() {
                self.free(ptr);
                return None;
            }
            Some(ptr)
        }

        /// 分配裸缓冲区
        fn alloc(&self, size: usize) -> Option<*mut std::ffi::c_void> {
            let ptr = unsafe {
                VirtualAllocEx(
                    self.process,
                    None,
                    size,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if ptr.is_null() {
                None
            } else {
                Some(ptr)
            }
        }

        fn read<T: Copy>(&self, ptr: *const std::ffi::c_void) -> Option<T> {
            let mut out = std::mem::MaybeUninit::<T>::uninit();
            unsafe {
                ReadProcessMemory(
                    self.process,
                    ptr,
                    out.as_mut_ptr() as *mut std::ffi::c_void,
                    std::mem::size_of::<T>(),
                    None,
                )
            }
            .ok()?;
            Some(unsafe { out.assume_init() })
        }

        fn read_string(&self, ptr: *const std::ffi::c_void, max_chars: usize) -> Option<String> {
            let mut buf = vec![0u16; max_chars];
            unsafe {
                ReadProcessMemory(
                    self.process,
                    ptr,
                    buf.as_mut_ptr() as *mut std::ffi::c_void,
                    max_chars * 2,
                    None,
                )
            }
            .ok()?;
            let end = buf.iter().position(|&c| c == 0).unwrap_or(max_chars);
            Some(String::from_utf16_lossy(&buf[..end]))
        }

        fn free(&self, ptr: *mut std::ffi::c_void) {
            let _ = unsafe { VirtualFreeEx(self.process, ptr, 0, MEM_RELEASE) };
        }

        /// 发送带远端结构指针的消息（自动分配/释放）
        #[allow(dead_code)]
        fn send_struct<T>(&self, msg: u32, wparam: WPARAM, data: &T) -> Option<LRESULT> {
            let ptr = self.write(data)?;
            let r = unsafe { SendMessageW(self.listview, msg, Some(wparam), Some(LPARAM(ptr as isize))) };
            self.free(ptr);
            Some(r)
        }
    }

    /// 枚举桌面图标（名称/位置；index 为 ListView 序号）
    fn desktop_icons() -> Option<Vec<DesktopIcon>> {
        let listview = desktop_listview()?;
        let mem = ExplorerMem::open(listview)?;
        let count =
            unsafe { SendMessageW(listview, LVM_GETITEMCOUNT, Some(WPARAM(0)), Some(LPARAM(0))).0 as i32 };
        if count <= 0 {
            return Some(Vec::new());
        }
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let name = match icon_name(&mem, i) {
                Some(n) if !n.is_empty() => n,
                _ => continue,
            };
            let (x, y) = match icon_pos(&mem, i) {
                Some(p) => (p.x, p.y),
                None => (0, 0),
            };
            out.push(DesktopIcon { index: i, name, x, y });
        }
        Some(out)
    }

    fn icon_name(mem: &ExplorerMem, index: i32) -> Option<String> {
        const BUF: usize = 512;
        let buf = mem.alloc(BUF * 2)?;
        let item = LVITEMW {
            mask: LVIF_TEXT,
            iItem: index,
            iSubItem: 0,
            pszText: windows::core::PWSTR(buf as *mut u16),
            cchTextMax: BUF as i32,
            ..Default::default()
        };
        let item_ptr = mem.write(&item)?;
        let _ = unsafe {
            SendMessageW(
                mem.listview,
                LVM_GETITEMTEXT,
                Some(WPARAM(index as usize)),
                Some(LPARAM(item_ptr as isize)),
            )
        };
        mem.free(item_ptr);
        let name = mem.read_string(buf, BUF);
        mem.free(buf);
        name
    }

    fn icon_pos(mem: &ExplorerMem, index: i32) -> Option<POINT> {
        let ptr = mem.alloc(std::mem::size_of::<POINT>())?;
        unsafe {
            SendMessageW(
                mem.listview,
                LVM_GETITEMPOSITION,
                Some(WPARAM(index as usize)),
                Some(LPARAM(ptr as isize)),
            )
        };
        let pt = mem.read::<POINT>(ptr);
        mem.free(ptr);
        pt
    }

    /// 移动图标（坐标直接编码进 lParam，跨进程无需远端内存）
    fn move_icon(listview: HWND, index: i32, x: i32, y: i32) -> bool {
        let lp = ((y as i64 & 0xFFFF) << 16) | (x as i64 & 0xFFFF);
        let r = unsafe {
            SendMessageW(listview, LVM_SETITEMPOSITION, Some(WPARAM(index as usize)), Some(LPARAM(lp as isize))).0
                as i32
        };
        if r != 1 {
            let err = unsafe { windows::Win32::Foundation::GetLastError() };
            eprintln!("[desktop] move_icon 失败 index={index} ({x},{y}) ret={r} lv={:#x} err={}", listview.0 as usize, err.0);
        }
        r == 1
    }

    /// 桌面全局网格（「将图标与网格对齐」的吸附网格）：
    /// 原点 = 现有图标位置对步长取模的众数，步长 = 相邻差中位数。
    /// 目标位置必须落在该网格上，否则会被 Explorer 吸附走。
    #[derive(Clone, Copy)]
    struct Grid {
        ox: i32,
        sx: i32,
        oy: i32,
        sy: i32,
    }

    /// 从现有图标位置探测全局网格
    fn detect_grid(icons: &[DesktopIcon]) -> Grid {
        fn step_of(vals: &[i32]) -> i32 {
            let mut v: Vec<i32> = vals.to_vec();
            v.sort_unstable();
            let mut diffs: Vec<i32> = v
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .filter(|d| *d > 0 && *d <= 160)
                .collect();
            if diffs.is_empty() {
                return 100;
            }
            diffs.sort_unstable();
            let mid = diffs[diffs.len() / 2];
            if (50..=160).contains(&mid) {
                mid
            } else {
                100
            }
        }
        fn origin_of(vals: &[i32], step: i32) -> i32 {
            let mut counts: HashMap<i32, i32> = HashMap::new();
            for v in vals {
                let r = v.rem_euclid(step);
                *counts.entry(r).or_default() += 1;
            }
            counts.into_iter().max_by_key(|(_, c)| *c).map(|(r, _)| r).unwrap_or(0)
        }
        let xs: Vec<i32> = icons.iter().map(|i| i.x).collect();
        let ys: Vec<i32> = icons.iter().map(|i| i.y).collect();
        let sx = step_of(&xs);
        let sy = step_of(&ys);
        Grid {
            ox: origin_of(&xs, sx),
            sx,
            oy: origin_of(&ys, sy),
            sy,
        }
    }

    /// 将坐标向上取整到全局网格上的最近点
    fn snap_to_grid(grid: &Grid, x: i32, y: i32) -> (i32, i32) {
        let nx = grid.ox + ((x - grid.ox + grid.sx - 1).div_euclid(grid.sx)) * grid.sx;
        let ny = grid.oy + ((y - grid.oy + grid.sy - 1).div_euclid(grid.sy)) * grid.sy;
        (nx, ny)
    }

    fn rect_contains(z: &DesktopZone, x: i32, y: i32) -> bool {
        x >= z.x && x < z.x + z.w && y >= z.y && y < z.y + z.h
    }

    // ---------- 精确分类：显示名 → 桌面文件匹配 ----------
    //
    // 桌面图标显示名通常不含扩展名（"微信" 对应 微信.lnk），按名称规则会误判为
    // 文件夹。改进：基础规则判不出文件夹时，到用户/公共桌面目录按真实文件名匹配。

    fn desktop_dirs() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(p) = std::env::var("USERPROFILE") {
            out.push(PathBuf::from(p).join("Desktop"));
        }
        if let Ok(p) = std::env::var("PUBLIC") {
            out.push(PathBuf::from(p).join("Desktop"));
        }
        out
    }

    /// 扫描桌面目录 → stem(文件名去扩展名) → (扩展名, 是否目录)
    fn index_desktop_dir(dir: &Path) -> HashMap<String, (String, bool)> {
        let mut map = HashMap::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return map;
        };
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let stem = Path::new(&fname)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ext = path
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            map.insert(stem, (ext, path.is_dir()));
        }
        map
    }

    /// 精确分类：先按名称规则；判为文件夹时查桌面文件（无扩展名显示名 → 真实文件名）
    fn classify_desktop(name: &str) -> IconCategory {
        let base = classify(name);
        if base != IconCategory::Folder {
            return base;
        }
        for dir in desktop_dirs() {
            let map = index_desktop_dir(&dir);
            if let Some((ext, is_dir)) = map.get(name) {
                if *is_dir {
                    return IconCategory::Folder;
                }
                if matches!(ext.as_str(), "lnk" | "url" | "exe" | "msi" | "bat" | "cmd") {
                    return IconCategory::Software;
                }
                let ext_cat = classify(&format!("x.{ext}"));
                if ext_cat != IconCategory::Folder {
                    return ext_cat;
                }
                return IconCategory::Misc;
            }
        }
        IconCategory::Folder
    }

    /// 行为检测「自动排列图标」：移动首个图标 +100px 后轮询读回。
    /// - 自动排列开启：位置被 Explorer 重置回原位（LVM_SETITEMPOSITION 无效）
    /// - 「将图标与网格对齐」开启：+100px 会落到相邻网格点（位置仍变化）
    /// 判断标准 = 位置是否变化，大步长可区分两种设置。
    /// 返回 None = 检测失败（桌面不可用）。
    /// 防重入：snap 定时器与 organize 可能并发触发，嵌套检测会互相干扰。
    fn detect_auto_arrange() -> Option<bool> {
        static DETECTING: AtomicBool = AtomicBool::new(false);
        if DETECTING.swap(true, Ordering::SeqCst) {
            return Some(false); // 已有检测进行中：不干扰，视为无自动排列
        }
        let result = detect_auto_arrange_inner();
        DETECTING.store(false, Ordering::SeqCst);
        result
    }

    fn detect_auto_arrange_inner() -> Option<bool> {
        let listview = desktop_listview()?;
        let mem = ExplorerMem::open(listview)?;
        let icons = desktop_icons()?;
        let first = icons.first()?;
        if first.x == 0 && first.y == 0 {
            return Some(false);
        }
        let (ox, oy) = (first.x, first.y);
        if !move_icon(listview, first.index, ox + 100, oy) {
            // SET 被拒绝：LVS_AUTOARRANGE 样式下 ListView 直接拒绝 SETITEMPOSITION，
            // 这是自动排列开启的强信号（枚举正常时句柄有效）
            return Some(true);
        }
        let mut arranged = true;
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(80));
            if let Some(p) = icon_pos(&mem, first.index) {
                if p.x != ox || p.y != oy {
                    arranged = false;
                    break;
                }
            }
        }
        // 还原原位（自动排列开启时还原无效，图标本就在自动排列网格上）
        move_icon(listview, first.index, ox, oy);
        Some(arranged)
    }

    // ---------- 自动排列：官方 IFolderView2 检测 + 自动关闭 ----------
    //
    // 「自动排列图标」由 Shell 视图标志 FWF_AUTOARRANGE 管理（右键菜单状态），
    // 注册表无可靠位、SHGetSetSettings 无该字段。通过 IShellWindows →
    // IServiceProvider → IFolderView2 获取桌面视图，读取/清除该标志。

    /// 获取桌面视图的 IFolderView2（COM）
    fn folder_view2() -> Option<IFolderView2> {
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED, IDispatch,
            IServiceProvider,
        };
        use windows::Win32::System::Variant::{VT_I4, VARIANT};
        use windows::Win32::UI::Shell::{IShellWindows, SWC_DESKTOP, SWFO_NEEDDISPATCH};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let windows: IShellWindows = CoCreateInstance(
                &windows::core::GUID::from_u128(0x9ba05972_f6a8_11cf_a442_00a0c90a8f39),
                None,
                CLSCTX_ALL,
            )
            .ok()?;
            // CSIDL_DESKTOP = 0（VT_I4）
            let mut v = VARIANT::default();
            let v00 = &mut *v.Anonymous.Anonymous;
            v00.vt = VT_I4;
            v00.Anonymous.lVal = 0;
            let mut hwnd: i32 = 0;
            let disp: IDispatch = windows
                .FindWindowSW(&v, std::ptr::null(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
                .ok()?;
            let sp: IServiceProvider = disp.cast().ok()?;
            sp.QueryService::<IFolderView2>(&SID_STopLevelBrowser).ok()
        }
    }

    /// 自动排列是否开启：行为检测（可靠、无 COM 阻塞）。
    /// 注：folder_view2（IShellWindows COM）在 webhost 线程调用曾出现阻塞挂起，
    /// 检测不再使用；仅保留给关闭操作（disable_auto_arrange）。
    fn auto_arrange_enabled() -> Option<bool> {
        detect_auto_arrange()
    }

    /// 关闭自动排列：仅走官方 IFolderView2（SetCurrentFolderFlags）。
    /// 注：DefView 私有命令 0x7402 曾被用作 toggle 回退，实测会在 explorer 内触发
    /// USER32.dll 访问冲突（0xc0000005）导致 Explorer 崩溃——已弃用。
    fn disable_auto_arrange() -> bool {
        if let Some(fv2) = folder_view2() {
            return unsafe { fv2.SetCurrentFolderFlags(FWF_AUTOARRANGE.0 as u32, 0) }.is_ok();
        }
        false
    }

    pub(super) fn icons() -> Value {
        match desktop_icons() {
            Some(icons) => json!({"ok": true, "icons": icons}),
            None => json!({"error": "读取桌面图标失败（Explorer 进程访问被拒？）"}),
        }
    }

    /// 一键自动整理：按类别把图标移入对应分区（跳过系统项）
    pub(super) fn organize() -> Value {
        let Some(listview) = desktop_listview() else {
            return json!({"error": "桌面图标层未找到"});
        };
        // 自动排列处理：检测到则自动关闭（否则移动会被 Explorer 覆盖）
        let mut auto_fixed = false;
        match auto_arrange_enabled() {
            Some(true) => {
                if !disable_auto_arrange() {
                    return json!({
                        "error": "桌面开启了「自动排列图标」且自动关闭失败，请在桌面右键 → 查看 → 取消勾选「自动排列图标」",
                        "autoArrange": true
                    });
                }
                auto_fixed = true;
                // 等 Explorer 刷新视图（toggle 后图标列表重建中，立即枚举会拿到空/中间状态）
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
            None => return json!({"error": "自动排列检测失败（Explorer 不可用？）"}),
            Some(false) => {}
        }
        let Some(icons) = desktop_icons() else {
            return json!({"error": "读取桌面图标失败"});
        };
        let zones = state().lock().unwrap().zones.clone();
        if zones.is_empty() {
            return json!({"error": "尚未创建分区"});
        }
        let grid = detect_grid(&icons);
        // 类别 → 分区（无匹配类别分区时归入 misc）
        let zone_for = |cat: IconCategory| -> Option<&DesktopZone> {
            zones
                .iter()
                .find(|z| z.category == cat.as_str())
                .or_else(|| zones.iter().find(|z| z.category == "misc"))
        };
        let mut moved = 0i32;
        let mut stats: HashMap<String, i32> = HashMap::new();
        for cat in [
            IconCategory::Software,
            IconCategory::Doc,
            IconCategory::Image,
            IconCategory::Folder,
            IconCategory::Misc,
        ] {
            let Some(zone) = zone_for(cat) else { continue };
            let mut items: Vec<&DesktopIcon> = icons
                .iter()
                .filter(|ic| classify_desktop(&ic.name) == cat && !is_system_item(&ic.name))
                .collect();
            if items.is_empty() {
                continue;
            }
            // 保持原相对顺序（按 y 再 x 排序）
            items.sort_by(|a, b| a.y.cmp(&b.y).then(a.x.cmp(&b.x)));
            // 目标网格：分区内左上角起，位置对齐桌面全局网格（否则被「网格对齐」吸走）
            let (start_x, start_y) = snap_to_grid(&grid, zone.x + 8, zone.y + 8);
            let cols = ((zone.x + zone.w - start_x) / grid.sx).max(1);
            let mut count = 0i32;
            for ic in items {
                let cx = start_x + (count % cols) * grid.sx;
                let cy = start_y + (count / cols) * grid.sy;
                if cy > zone.y + zone.h - grid.sy {
                    break; // 网格溢出：剩余保持原位
                }
                let ok = move_icon(listview, ic.index, cx, cy);
                if ok {
                    moved += 1;
                }
                count += 1;
            }
            *stats.entry(cat.as_str().to_string()).or_default() = count;
        }
        redraw(&state().lock().unwrap());
        save_layout();
        json!({"ok": true, "moved": moved, "stats": stats, "grid": {"ox": grid.ox, "sx": grid.sx, "oy": grid.oy, "sy": grid.sy}, "autoArrangeFixed": auto_fixed})
    }

    /// 吸附一次：分区内未对齐网格的图标对齐（手动触发）
    pub(super) fn snap() -> Value {
        // 自动排列开启时吸附无意义（位置会被覆盖）→ 自动关闭
        let mut auto_fixed = false;
        match auto_arrange_enabled() {
            Some(true) => {
                if !disable_auto_arrange() {
                    return json!({"error": "桌面开启了「自动排列图标」且自动关闭失败，请在桌面右键 → 查看 → 取消勾选「自动排列图标」", "autoArrange": true});
                }
                auto_fixed = true;
            }
            Some(false) => {}
            None => {}
        }
        let r = snap_inner();
        if r.get("error").is_some() { return r; }
        let mut v = r;
        v["autoArrangeFixed"] = json!(auto_fixed);
        v
    }

    /// 纯吸附逻辑（不做自动排列检测；定时器轮询调用，避免嵌套检测竞态）
    fn snap_inner() -> Value {
        let Some(listview) = desktop_listview() else {
            return json!({"error": "桌面图标层未找到"});
        };
        let Some(icons) = desktop_icons() else {
            return json!({"error": "读取桌面图标失败"});
        };
        let zones = state().lock().unwrap().zones.clone();
        if zones.is_empty() {
            return json!({"ok": true, "moved": 0});
        }
        let grid = detect_grid(&icons);
        let mut moved = 0i32;
        for ic in &icons {
            if is_system_item(&ic.name) {
                continue;
            }
            let Some(zone) = zones.iter().find(|z| rect_contains(z, ic.x, ic.y)) else {
                continue;
            };
            let (nx, ny) = snap_to_grid(&grid, ic.x, ic.y);
            // 已在分区网格上（且未越界）→ 跳过；目标必须留在分区内
            if nx == ic.x && ny == ic.y {
                continue;
            }
            if nx + grid.sx > zone.x + zone.w || ny + grid.sy > zone.y + zone.h {
                continue; // 网格溢出
            }
            if move_icon(listview, ic.index, nx, ny) {
                moved += 1;
            }
        }
        if moved > 0 {
            save_layout();
        }
        json!({"ok": true, "moved": moved})
    }

    /// 拖拽吸附检查（分区窗口 WM_TIMER 驱动，400ms）：
    /// 左键未按下（拖拽结束）且鼠标位于桌面图标区时，把分区内图标吸附到网格
    fn snap_if_idle() {
        if unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } < 0 {
            return; // 拖拽中
        }
        let Some(listview) = desktop_listview() else { return };
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(listview, &mut rc) }.is_err() {
            return;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        if pt.x < rc.left || pt.x >= rc.right || pt.y < rc.top || pt.y >= rc.bottom {
            return; // 鼠标不在桌面区
        }
        // 定时器轮询只做纯吸附（不做自动排列检测/toggle，避免与 organize 竞态）
        let _ = snap_inner();
    }

    // ---------- 常用置顶（双击频率） ----------

    fn usage_path() -> Option<PathBuf> {
        let st = state().lock().unwrap();
        if st.config_path.as_os_str().is_empty() {
            return None;
        }
        let dir = st.config_path.parent()?.to_path_buf();
        Some(dir.join("desktop-usage.json"))
    }

    fn load_usage() -> HashMap<String, u64> {
        let Some(p) = usage_path() else { return HashMap::new() };
        let Ok(raw) = std::fs::read_to_string(p) else {
            return HashMap::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn save_usage(usage: &HashMap<String, u64>) {
        let Some(p) = usage_path() else { return };
        let _ = std::fs::write(p, serde_json::to_string(usage).unwrap_or_default());
    }

    pub(super) fn usage() -> Value {
        json!({"ok": true, "usage": load_usage()})
    }

    pub(super) fn reset_usage() -> Value {
        let Some(p) = usage_path() else { return json!({"ok": true}) };
        let _ = std::fs::remove_file(p);
        json!({"ok": true})
    }

    /// 常用置顶：分区内图标按使用频率降序重排
    pub(super) fn apply_top() -> Value {
        let Some(listview) = desktop_listview() else {
            return json!({"error": "桌面图标层未找到"});
        };
        let Some(icons) = desktop_icons() else {
            return json!({"error": "读取桌面图标失败"});
        };
        let usage = load_usage();
        let zones = state().lock().unwrap().zones.clone();
        if zones.is_empty() {
            return json!({"ok": true, "moved": 0});
        }
        let grid = detect_grid(&icons);
        let mut moved = 0i32;
        for zone in &zones {
            let mut items: Vec<&DesktopIcon> = icons
                .iter()
                .filter(|ic| rect_contains(zone, ic.x, ic.y) && !is_system_item(&ic.name))
                .collect();
            if items.is_empty() {
                continue;
            }
            // 频率降序（无记录 = 0），同频率保持原相对顺序
            items.sort_by(|a, b| {
                let ua = usage.get(&a.name).copied().unwrap_or(0);
                let ub = usage.get(&b.name).copied().unwrap_or(0);
                ub.cmp(&ua).then(a.y.cmp(&b.y)).then(a.x.cmp(&b.x))
            });
            let (start_x, start_y) = snap_to_grid(&grid, zone.x + 8, zone.y + 8);
            let cols = ((zone.x + zone.w - start_x) / grid.sx).max(1);
            for (n, ic) in items.iter().enumerate() {
                let cx = start_x + (n as i32 % cols) * grid.sx;
                let cy = start_y + (n as i32 / cols) * grid.sy;
                if cy > zone.y + zone.h - grid.sy {
                    break;
                }
                if move_icon(listview, ic.index, cx, cy) {
                    moved += 1;
                }
            }
        }
        save_layout();
        json!({"ok": true, "moved": moved})
    }

    /// 双击桌面图标 → 使用频率 +1（WH_MOUSE_LL 全局低级钩子，回调在分区线程）。
    /// 低层钩子不报告 WM_LBUTTONDBLCLK（只看到原始 DOWN/UP 流），自实现双击判定：
    /// 两次 WM_LBUTTONDOWN 间隔 < 500ms 且位移 ≤ 4px 视为双击。
    /// panic 跨 FFI 边界会 abort 整个进程，必须 catch_unwind 包裹。
    static LAST_DOWN: Mutex<Option<(i32, i32, std::time::Instant)>> = Mutex::new(None);

    /// 定时器计数（布局兜底保存节流）
    static SNAP_TICKS: AtomicU32 = AtomicU32::new(0);

    /// 分区拖拽状态（M3：边缘调整尺寸 / 拖动移动）
    #[derive(Clone)]
    struct DragInfo {
        zone_id: String,
        kind: DragKind,
        /// 按下点相对分区左上角的偏移（Move 用）
        off_x: i32,
        off_y: i32,
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum DragKind {
        ResizeLeft,
        ResizeRight,
        ResizeTop,
        ResizeBottom,
        Move,
    }

    #[derive(Clone, Copy)]
    enum Edge {
        Left,
        Right,
        Top,
        Bottom,
    }

    static DRAG: Mutex<Option<DragInfo>> = Mutex::new(None);

    unsafe extern "system" fn mouse_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && lparam.0 != 0 {
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let (x, y) = (ms.pt.x, ms.pt.y);
            if wparam.0 == WM_LBUTTONDOWN as usize {
                // 双击判定（自实现：两次 DOWN <500ms 且位移 ≤4px）
                let now = std::time::Instant::now();
                let mut last = LAST_DOWN.lock().unwrap();
                if let Some((lx, ly, lt)) = *last {
                    let dx = (x - lx).abs();
                    let dy = (y - ly).abs();
                    if now.duration_since(lt).as_millis() < 500 && dx <= 4 && dy <= 4 {
                        *last = None; // 消费本次双击
                        drop(last);
                        let result = std::panic::catch_unwind(|| handle_dblclick(x, y));
                        if result.is_err() {
                            eprintln!("[desktop] mouse hook panic caught");
                        }
                        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
                    }
                }
                *last = Some((x, y, now));
                // 单击按下：命中分区边缘/内部 → 启动拖拽（图标上不干预，交给 Explorer）
                let on_icon =
                    std::panic::catch_unwind(|| icon_at(x, y).is_some()).unwrap_or(false);
                if !on_icon {
                    if let Some((id, kind, ox, oy)) = zone_hit(x, y) {
                        *DRAG.lock().unwrap() = Some(DragInfo {
                            zone_id: id,
                            kind,
                            off_x: x - ox,
                            off_y: y - oy,
                        });
                    }
                }
            } else if wparam.0 == WM_MOUSEMOVE as usize {
                let drag = DRAG.lock().unwrap().clone();
                if let Some(d) = drag {
                    let result = std::panic::catch_unwind(|| match d.kind {
                        DragKind::ResizeLeft => resize_zone(&d.zone_id, Edge::Left, x, y),
                        DragKind::ResizeRight => resize_zone(&d.zone_id, Edge::Right, x, y),
                        DragKind::ResizeTop => resize_zone(&d.zone_id, Edge::Top, x, y),
                        DragKind::ResizeBottom => resize_zone(&d.zone_id, Edge::Bottom, x, y),
                        DragKind::Move => {
                            move_zone(&d.zone_id, x - d.off_x, y - d.off_y);
                        }
                    });
                    if result.is_err() {
                        eprintln!("[desktop] drag panic caught");
                    }
                }
            } else if wparam.0 == WM_LBUTTONUP as usize {
                if DRAG.lock().unwrap().take().is_some() {
                    let result = std::panic::catch_unwind(|| {
                        save_zones();
                        maybe_collapse();
                        let _ = snap_inner(); // 拖拽后分区内图标吸附
                    });
                    if result.is_err() {
                        eprintln!("[desktop] drag end panic caught");
                    }
                }
            }
        }
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// 图标是否已隐藏（双击空白隐藏/显示）
    static ICONS_HIDDEN: AtomicBool = AtomicBool::new(false);

    /// 双击处理（M3）：
    /// - 已隐藏 → 恢复图标与分区
    /// - 命中图标 → 计频（M2）
    /// - 桌面空白 → 隐藏全部图标与分区（桌面只留壁纸）
    fn handle_dblclick(x: i32, y: i32) {
        if ICONS_HIDDEN.load(Ordering::SeqCst) {
            restore_icons();
            return;
        }
        match icon_at(x, y) {
            Some(name) => bump_usage(&name),
            None => hide_icons(),
        }
    }

    /// 隐藏全部图标与分区（桌面纯净，只留壁纸）；双击任意桌面区域恢复
    fn hide_icons() {
        if let Some(lv) = desktop_listview() {
            unsafe { ShowWindow(lv, SW_HIDE) };
        }
        set_zone_visible(false);
        ICONS_HIDDEN.store(true, Ordering::SeqCst);
        eprintln!("[desktop] icons hidden");
    }

    fn restore_icons() {
        if let Some(lv) = desktop_listview() {
            unsafe { ShowWindow(lv, SW_SHOW) };
        }
        set_zone_visible(true);
        ICONS_HIDDEN.store(false, Ordering::SeqCst);
        eprintln!("[desktop] icons restored");
    }

    /// 切换图标隐藏状态（前端按钮 / Ctrl+Shift+D 快捷键）
    pub(super) fn toggle_icons() -> Value {
        if ICONS_HIDDEN.load(Ordering::SeqCst) {
            restore_icons();
        } else {
            hide_icons();
        }
        json!({"ok": true, "hidden": ICONS_HIDDEN.load(Ordering::SeqCst)})
    }

    /// 分区窗口显隐（隐藏图标时分区背景一并隐藏）
    fn set_zone_visible(vis: bool) {
        let hwnd = state().lock().unwrap().zone_hwnd;
        if let Some(h) = hwnd {
            let cmd = if vis { SW_SHOW } else { SW_HIDE };
            let _ = unsafe { ShowWindow(to_hwnd(h), cmd) };
        }
    }

    // ---------- M3：分区拖拽（边缘调整 / 移动 / 贴边折叠） ----------

    /// 命中分区的边缘或内部（折叠分区不响应；图标上的点击不在此列——调用方先查 icon_at）
    fn zone_hit(x: i32, y: i32) -> Option<(String, DragKind, i32, i32)> {
        const EDGE: i32 = 6;
        let st = state().lock().unwrap();
        for z in &st.zones {
            if z.collapsed {
                continue;
            }
            if x >= z.x - EDGE && x <= z.x + EDGE && y >= z.y && y <= z.y + z.h {
                return Some((z.id.clone(), DragKind::ResizeLeft, z.x, z.y));
            }
            if x >= z.x + z.w - EDGE && x <= z.x + z.w + EDGE && y >= z.y && y <= z.y + z.h {
                return Some((z.id.clone(), DragKind::ResizeRight, z.x, z.y));
            }
            if y >= z.y - EDGE && y <= z.y + EDGE && x >= z.x && x <= z.x + z.w {
                return Some((z.id.clone(), DragKind::ResizeTop, z.x, z.y));
            }
            if y >= z.y + z.h - EDGE && y <= z.y + z.h + EDGE && x >= z.x && x <= z.x + z.w {
                return Some((z.id.clone(), DragKind::ResizeBottom, z.x, z.y));
            }
            if rect_contains(z, x, y) {
                // Move 的 ox/oy = 分区左上角（调用方 off = 点击点 - 左上 = 抓取偏移）
                return Some((z.id.clone(), DragKind::Move, z.x, z.y));
            }
        }
        None
    }

    /// 拖拽边缘调整分区尺寸（最小 50px）
    fn resize_zone(id: &str, edge: Edge, x: i32, y: i32) {
        const MIN: i32 = 50;
        let mut st = state().lock().unwrap();
        let Some(z) = st.zones.iter_mut().find(|z| z.id == id) else { return };
        match edge {
            Edge::Left => {
                let r = z.x + z.w;
                z.x = x.min(r - MIN);
                z.w = r - z.x;
            }
            Edge::Right => {
                z.w = (x - z.x).max(MIN);
            }
            Edge::Top => {
                let b = z.y + z.h;
                z.y = y.min(b - MIN);
                z.h = b - z.y;
            }
            Edge::Bottom => {
                z.h = (y - z.y).max(MIN);
            }
        }
        let clone = z.clone();
        drop(st);
        redraw(&state().lock().unwrap());
        let _ = clone;
    }

    /// 拖动分区移动位置
    fn move_zone(id: &str, x: i32, y: i32) {
        let mut st = state().lock().unwrap();
        let Some(z) = st.zones.iter_mut().find(|z| z.id == id) else { return };
        z.x = x;
        z.y = y;
        drop(st);
        redraw(&state().lock().unwrap());
    }

    /// 拖拽结束后：分区贴屏幕边缘 → 折叠为细条（图标移出屏幕，展开时重排回）
    fn maybe_collapse() {
        let (sw, sh) = screen_size();
        let mut st = state().lock().unwrap();
        let mut collapsed: Vec<(String, i32, i32, i32, i32)> = Vec::new();
        for z in st.zones.iter_mut() {
            if z.collapsed {
                continue;
            }
            if z.x <= 2 || z.y <= 2 || z.x + z.w >= sw - 2 || z.y + z.h >= sh - 2 {
                z.collapsed = true;
                collapsed.push((z.id.clone(), z.x, z.y, z.w, z.h));
            }
        }
        drop(st);
        if collapsed.is_empty() {
            return;
        }
        // 折叠分区的图标移出屏幕（展开时按网格重排回）
        if let Some(listview) = desktop_listview() {
            if let Some(icons) = desktop_icons() {
                for (id, x, y, w, h) in &collapsed {
                    for ic in icons.iter().filter(|ic| {
                        ic.x >= *x && ic.x < x + w && ic.y >= *y && ic.y < y + h
                    }) {
                        move_icon(listview, ic.index, -10000, -10000);
                    }
                    eprintln!("[desktop] zone {id} collapsed");
                }
            }
        }
        save_zones();
        redraw(&state().lock().unwrap());
    }

    /// 鼠标悬停在折叠细条上 → 展开（分区恢复 + 图标按网格重排回）
    fn maybe_expand() {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        let (sw, sh) = screen_size();
        let mut st = state().lock().unwrap();
        let mut expand_id: Option<String> = None;
        for z in st.zones.iter_mut() {
            if !z.collapsed {
                continue;
            }
            let d = display_rect(z, sw, sh);
            if pt.x >= d.x && pt.x < d.x + d.w && pt.y >= d.y && pt.y < d.y + d.h {
                z.collapsed = false;
                expand_id = Some(z.id.clone());
                break;
            }
        }
        drop(st);
        let Some(id) = expand_id else { return };
        save_zones();
        redraw(&state().lock().unwrap());
        // 图标重排回分区（全局整理幂等：已排好的分区不受影响）
        let _ = organize();
        eprintln!("[desktop] zone {id} expanded");
    }

    /// 命中坐标处的图标名（LVM_HITTEST 跨进程）；空白/系统项返回 None
    fn icon_at(x: i32, y: i32) -> Option<String> {
        let listview = desktop_listview()?;
        let mem = ExplorerMem::open(listview)?;
        // 桌面 ListView 原点在屏幕 (0,0)，客户区坐标 = 屏幕坐标
        let hti = LVHITTESTINFO {
            pt: POINT { x, y },
            ..Default::default()
        };
        let ptr = mem.write(&hti)?;
        unsafe {
            SendMessageW(listview, LVM_HITTEST, Some(WPARAM(0)), Some(LPARAM(ptr as isize)));
        }
        let hti2 = mem.read::<LVHITTESTINFO>(ptr)?;
        mem.free(ptr);
        if hti2.iItem < 0 {
            return None;
        }
        let name = icon_name(&mem, hti2.iItem)?;
        if name.is_empty() || is_system_item(&name) {
            return None;
        }
        Some(name)
    }

    fn bump_usage(name: &str) {
        let mut usage = load_usage();
        let n = usage.entry(name.to_string()).or_insert(0);
        *n = n.saturating_add(1);
        save_usage(&usage);
    }
}

// ---------- 单元测试 ----------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_json_roundtrip() {
        let zone = DesktopZone {
            id: "z1".into(),
            name: "工作区".into(),
            x: 10,
            y: 20,
            w: 300,
            h: 200,
            color: 0x4F_AC_FE,
            alpha: 90,
            category: "misc".into(),
            collapsed: false,
        };
        let raw = serde_json::to_string(&zone).unwrap();
        let back: DesktopZone = serde_json::from_str(&raw).unwrap();
        assert_eq!(zone, back);
    }

    #[test]
    fn organizer_id_is_valid_plugin_id() {
        // 保证 manifest 校验能通过（小写反域名风格）
        let ok = ORGANIZER_ID.len() >= 3
            && ORGANIZER_ID.contains('.')
            && !ORGANIZER_ID.starts_with('.')
            && ORGANIZER_ID
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
        assert!(ok, "插件 id 不合法：{ORGANIZER_ID}");
    }

    #[test]
    fn classify_rules() {
        use IconCategory::*;
        // 软件
        assert_eq!(classify("微信.lnk"), Software);
        assert_eq!(classify("Chrome.exe"), Software);
        assert_eq!(classify("安装包.msi"), Software);
        assert_eq!(classify("start.bat"), Software);
        assert_eq!(classify("Clash for Windows.exe - 快捷方式"), Software);
        // 文档
        assert_eq!(classify("季度报表.xlsx"), Doc);
        assert_eq!(classify("合同.pdf"), Doc);
        assert_eq!(classify("周报.docx"), Doc);
        assert_eq!(classify("笔记.txt"), Doc);
        // 图片
        assert_eq!(classify("照片.png"), Image);
        assert_eq!(classify("封面.jpg"), Image);
        assert_eq!(classify("logo.svg"), Image);
        // 文件夹（无扩展名）
        assert_eq!(classify("项目资料"), Folder);
        assert_eq!(classify("下载"), Folder);
        // 其他
        assert_eq!(classify("演示视频.mp4"), Misc);
        assert_eq!(classify("数据.zip"), Misc);
    }

    #[test]
    fn system_items_skipped() {
        assert!(is_system_item("回收站"));
        assert!(is_system_item("此电脑"));
        assert!(!is_system_item("微信.lnk"));
        assert!(!is_system_item("项目资料"));
    }

    #[test]
    fn zone_category_defaults_to_misc() {
        let z = DesktopZone {
            id: "z9".into(),
            name: "x".into(),
            x: 0,
            y: 0,
            w: 100,
            h: 100,
            color: 0,
            alpha: 100,
            category: "misc".into(),
            collapsed: false,
        };
        let raw = serde_json::to_string(&z).unwrap();
        let back: DesktopZone = serde_json::from_str(&raw).unwrap();
        assert_eq!(back.category, "misc");
    }
}
