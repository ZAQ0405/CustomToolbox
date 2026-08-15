//! 屏幕截图能力（供 Web 插件桥调用，screen:capture / clipboard:write 权限）
//!
//! - capture_rect：全屏/区域截图（BitBlt）→ BMP 文件字节
//! - capture_window：窗口截图（PrintWindow，被遮挡也能截）→ BMP 文件字节
//! - write_clipboard_bmp：BMP 字节写入系统剪贴板（CF_DIB）
//! - enumerate_windows：可见顶层窗口列表（标题 + 句柄，供窗口截屏选择）

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
    GetDIBits, ReleaseDC, SelectObject, SRCCOPY, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    HDC, HBITMAP,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::WindowsAndMessaging::{
    ChildWindowFromPointEx, GetClassNameW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, CWP_SKIPDISABLED, CWP_SKIPINVISIBLE,
    CWP_SKIPTRANSPARENT,
};

/// 窗口信息（供前端窗口截屏选择 + 边缘识别）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub hwnd: u64,
    pub title: String,
    /// 窗口位置（屏幕坐标），供选区边缘识别
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// 实时识别屏幕坐标处的窗口（覆盖层鼠标移动用）
///
/// 覆盖层是全屏置顶窗口，WindowFromPoint 会命中它自身，因此改为
/// 按 z-order 枚举可见顶层窗口（EnumWindows 从顶到底），跳过宿主自身，
/// 找到第一个矩形包含鼠标点的窗口——即用户实际看到的窗口。
/// 精细度策略：
/// - 识别的是顶层窗口（含标题栏/边框），不选内容渲染子窗口；
/// - 排除宿主自身窗口与桌面壳（Progman/WorkerW/Shell_TrayWnd）；
/// - 无标题窗口用类名兜底，保证可选中。
pub fn window_at(x: i32, y: i32) -> Option<WindowInfo> {
    use std::cell::Cell;
    use std::cell::RefCell;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    thread_local! {
        static PT: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
        static FOUND: Cell<bool> = const { Cell::new(false) };
        static RESULT: RefCell<Option<WindowInfo>> = const { RefCell::new(None) };
    }

    PT.set((x, y));
    FOUND.set(false);
    RESULT.with(|r| r.borrow_mut().take());

    unsafe extern "system" fn enum_proc(h: HWND, _lparam: LPARAM) -> windows::core::BOOL {
        if FOUND.get() {
            return false.into();
        }
        if !IsWindowVisible(h).as_bool() {
            return true.into();
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() {
            return true.into(); // 跳过宿主自身（overlay/主面板等）
        }
        let (px, py) = PT.get();
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_err() {
            return true.into();
        }
        // 窗口矩形必须包含鼠标点（最小化窗口不在此列）
        if r.left > px || px >= r.right || r.top > py || py >= r.bottom {
            return true.into();
        }
        // 排除桌面壳窗口
        let mut cls = [0u16; 64];
        let cn = GetClassNameW(h, &mut cls);
        let class = String::from_utf16_lossy(&cls[..cn as usize]);
        if class == "Progman" || class == "WorkerW" || class == "Shell_TrayWnd" {
            return true.into();
        }
        // 标题为空（无标题窗口）用类名兜底
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, &mut buf);
        let mut title = if n > 0 {
            String::from_utf16_lossy(&buf[..n as usize]).trim().to_string()
        } else {
            String::new()
        };
        if title.is_empty() {
            title = class;
        }
        if title.is_empty() {
            return true.into();
        }
        let info = WindowInfo {
            hwnd: h.0 as u64,
            title,
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        };
        RESULT.with(|res| *res.borrow_mut() = Some(info));
        FOUND.set(true);
        false.into()
    }

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(0));
    }
    RESULT.with(|res| res.borrow_mut().clone())
}

/// 滚动窗口（长截屏）：向光标下的滚轮处理窗口同步发送垂直滚动消息后截图返回
///
/// 返回 (BMP 字节, 内容区顶部偏移, 实际滚动像素, 是否已滚动到底部)。
/// - 内容区顶部偏移：滚轮处理控件相对窗口的 Y（标题栏/菜单等非滚动区）；
/// - 实际滚动像素：GetScrollInfo 前后差值 × 行高（标准滚动控件精确）；
///   对无滚动信息窗口（Chrome 等）返回 0，前端回退像素匹配；
/// - at_bottom：nPos + nPage >= nMax（标准滚动控件），供自动滚动停止判定。
/// 要点：
/// - 用 ChildWindowFromPointEx 沿光标坐标定位到实际处理滚轮的子窗口；
/// - SendMessage 同步投递，确保滚动渲染完成后再截图；
/// - WM_MOUSEWHEEL 的 lParam 必须带窗口内真实屏幕坐标，否则会被忽略。
pub fn scroll_window_and_capture(
    hwnd: u64,
    delta: i32,
    x: i32,
    y: i32,
) -> Result<(Vec<u8>, i32, i32, bool), String> {
    use windows::Win32::Foundation::{POINT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetScrollInfo, SendMessageW, WM_MOUSEWHEEL, SB_VERT, SIF_ALL, SCROLLINFO,
    };
    let top_offset: i32;
    let mut scroll_px: i32 = 0;
    let mut at_bottom: bool = false;
    unsafe {
        let top = HWND(hwnd as *mut _);
        if top.0.is_null() {
            return Err("无效窗口句柄".into());
        }
        // 被遮挡的窗口滚动后不重绘（打印/截屏会拿到旧缓冲）→ 先把目标窗口置前
        let _ = BringWindowToTop(top);
        // 沿光标坐标定位滚轮处理窗口（坐标需转为窗口相对坐标）
        let mut wr = RECT::default();
        let _ = GetWindowRect(top, &mut wr);
        let target = ChildWindowFromPointEx(
            top,
            POINT { x: x - wr.left, y: y - wr.top },
            CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
        );
        let (target, top_off) = if target.0.is_null() {
            (top, 0)
        } else {
            // 内容区顶部偏移 = 滚轮处理窗口（内容控件）相对窗口的 Y 偏移
            let mut tr = RECT::default();
            let _ = GetWindowRect(target, &mut tr);
            (target, tr.top - wr.top)
        };
        top_offset = top_off;
        // 滚动前滚动位置（标准滚动控件：Edit/ListBox 等）
        let mut si = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_ALL,
            ..Default::default()
        };
        let has_scroll = GetScrollInfo(target, SB_VERT, &mut si).is_ok();
        let before = if has_scroll { si.nPos } else { 0 };
        // 滚动量：delta 为正向上滚、负向下滚（WM_MOUSEWHEEL 单位 120）
        let wheel = delta * 120;
        let wparam = WPARAM(((wheel as u32) << 16) as usize);
        // lParam 高位=屏幕 Y，低位=屏幕 X（滚动定位依据）
        let lparam = LPARAM((((y as u32) & 0xFFFF) << 16 | (x as u32 & 0xFFFF)) as i32 as isize);
        let _ = SendMessageW(target, WM_MOUSEWHEEL, Some(wparam), Some(lparam));
        // 滚动后位置 → 滚动行数 × 行高 = 滚动像素
        if has_scroll {
            let mut si2 = SCROLLINFO {
                cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                fMask: SIF_ALL,
                ..Default::default()
            };
            if GetScrollInfo(target, SB_VERT, &mut si2).is_ok() {
                let dl = si2.nPos - before;
                if dl != 0 && si2.nPage > 0 {
                    let mut tr = RECT::default();
                    let _ = GetWindowRect(target, &mut tr);
                    let content_h = (tr.bottom - tr.top).max(1);
                    let px_per_line = content_h / si2.nPage as i32;
                    scroll_px = dl * px_per_line;
                }
                // 是否已滚动到底部（自动滚动停止判定）
                if si2.nMax > 0 {
                    at_bottom = si2.nPos + si2.nPage as i32 >= si2.nMax;
                }
            }
        }
    }
    // 等待滚动渲染（平滑滚动场景需要稍长）
    std::thread::sleep(std::time::Duration::from_millis(350));
    let bmp = capture_window(hwnd)?;
    Ok((bmp, top_offset, scroll_px, at_bottom))
}

fn bitmap_to_bmp(hdc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Result<Vec<u8>, String> {
    unsafe {
        // GetDIBits 填充传入的 BITMAPINFO（含 biSizeImage），复用同一结构
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default()],
        };
        // 第一次：获取 biSizeImage
        if GetDIBits(hdc, bmp, 0, h as u32, None, &mut bmi, DIB_RGB_COLORS) == 0 {
            return Err("GetDIBits(尺寸)失败".into());
        }
        let image_size = bmi.bmiHeader.biSizeImage as usize;
        let mut pixels = vec![0u8; image_size];
        // 第二次：填充像素
        if GetDIBits(
            hdc,
            bmp,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        ) == 0
        {
            return Err("GetDIBits(像素)失败".into());
        }

        // 组装 BMP 文件（14 字节文件头 + 信息头 + 像素）
        let header = bmi.bmiHeader;
        let pixel_offset: u32 = 14 + header.biSize;
        let file_size = pixel_offset + pixels.len() as u32;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]); // reserved
        out.extend_from_slice(&pixel_offset.to_le_bytes());
        out.extend_from_slice(&header.biSize.to_le_bytes());
        out.extend_from_slice(&header.biWidth.to_le_bytes());
        out.extend_from_slice(&header.biHeight.to_le_bytes());
        out.extend_from_slice(&header.biPlanes.to_le_bytes());
        out.extend_from_slice(&header.biBitCount.to_le_bytes());
        out.extend_from_slice(&header.biCompression.to_le_bytes());
        out.extend_from_slice(&header.biSizeImage.to_le_bytes());
        out.extend_from_slice(&header.biXPelsPerMeter.to_le_bytes());
        out.extend_from_slice(&header.biYPelsPerMeter.to_le_bytes());
        out.extend_from_slice(&header.biClrUsed.to_le_bytes());
        out.extend_from_slice(&header.biClrImportant.to_le_bytes());
        out.extend_from_slice(&pixels);
        Ok(out)
    }
}

/// 截取屏幕区域（x,y 为屏幕坐标；全屏用 capture_rect(0,0,屏幕宽,屏幕高)）
pub fn capture_rect(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
    unsafe {
        let screen = GetDC(None); // 返回 HDC（非 Result）
        let mem = CreateCompatibleDC(Some(screen));
        if mem.is_invalid() {
            let _ = ReleaseDC(None, screen);
            return Err("创建内存 DC 失败".into());
        }
        let bmp = CreateCompatibleBitmap(screen, w, h);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return Err("创建位图失败".into());
        }
        let _ = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY);
        if ok.is_err() {
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return Err("BitBlt 失败".into());
        }
        let result = bitmap_to_bmp(mem, bmp, w, h);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = ReleaseDC(None, screen);
        result
    }
}

/// 截取窗口内容（先置前 + 强制重绘，再 BitBlt 屏幕；失败降级 PrintWindow）
///
/// 注意：调用方（覆盖层前端）需先隐藏覆盖层，否则 BitBlt 会截到覆盖层画面。
pub fn capture_window(hwnd: u64) -> Result<Vec<u8>, String> {
    unsafe {
        let h = HWND(hwnd as *mut _);
        // 先置前 + 强制完整重绘：被遮挡窗口滚动/更新后不重绘，截图会拿到旧内容
        use windows::Win32::Graphics::Gdi::{
            RedrawWindow, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_UPDATENOW,
        };
        use windows::Win32::UI::WindowsAndMessaging::BringWindowToTop;
        let _ = BringWindowToTop(h);
        let _ = RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN);
        std::thread::sleep(std::time::Duration::from_millis(120));
        let mut rect = RECT::default();
        if GetWindowRect(h, &mut rect).is_err() {
            return Err("GetWindowRect 失败".into());
        }
        let w = rect.right - rect.left;
        let hgt = rect.bottom - rect.top;
        if w <= 0 || hgt <= 0 {
            return Err("窗口尺寸无效".into());
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, hgt);
        let _ = SelectObject(mem, bmp.into());
        // 窗口已置前可见 → 优先 BitBlt 屏幕（实时内容）；失败降级 PrintWindow
        let mut ok = BitBlt(mem, 0, 0, w, hgt, Some(screen), rect.left, rect.top, SRCCOPY).is_ok();
        if !ok {
            ok = PrintWindow(h, mem, PRINT_WINDOW_FLAGS(2)).as_bool();
        }
        let _ = ReleaseDC(None, screen);
        if !ok {
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            return Err("窗口截图失败（PrintWindow/BitBlt）".into());
        }
        let result = bitmap_to_bmp(mem, bmp, w, hgt);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        result
    }
}

/// 将 BMP 文件字节写入剪贴板（CF_DIB：跳过 14 字节文件头，
/// 保留 BITMAPINFOHEADER(40) + 像素——信息头位于 offset 14..54）
pub fn write_clipboard_bmp(bmp: &[u8]) -> Result<(), String> {
    if bmp.len() < 54 || &bmp[0..2] != b"BM" {
        return Err("不是合法 BMP".into());
    }
    let dib = &bmp[14..];
    unsafe {
        if OpenClipboard(None).is_err() {
            return Err("打开剪贴板失败".into());
        }
        let _ = EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, dib.len()).map_err(|e| e.to_string())?;
        let p = GlobalLock(h);
        if p.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalLock 失败".into());
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), p as *mut u8, dib.len());
        let _ = GlobalUnlock(h);
        let r = SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(h.0)));
        let _ = CloseClipboard();
        if r.is_err() {
            // 失败时内存由系统回收（0.61 无 GlobalFree；失败场景罕见）
            return Err("SetClipboardData 失败".into());
        }
        Ok(())
    }
}

/// 枚举可见顶层窗口（供窗口截屏选择）；排除当前进程自身的窗口
/// EnumWindows 标准枚举（thread_local 传递收集数据，static fn 满足 fn pointer 要求）
pub fn enumerate_windows() -> Result<Vec<WindowInfo>, String> {
    use std::cell::RefCell;
    use std::cell::Cell;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    thread_local! {
        static OUT: RefCell<Vec<WindowInfo>> = const { RefCell::new(Vec::new()) };
        static CUR_PID: Cell<u32> = const { Cell::new(0) };
    }

    unsafe extern "system" fn enum_proc(h: HWND, _lparam: LPARAM) -> windows::core::BOOL {
        if IsWindowVisible(h).as_bool() {
            OUT.with(|out| {
                CUR_PID.with(|pid| {
                    let mut wpid: u32 = 0;
                    let _ = GetWindowThreadProcessId(h, Some(&mut wpid));
                    if wpid != pid.get() {
                        let mut buf = [0u16; 512];
                        let n = GetWindowTextW(h, &mut buf);
                        if n > 0 {
                        let title = String::from_utf16_lossy(&buf[..n as usize])
                            .trim()
                            .to_string();
                        if !title.is_empty() {
                            let mut r = RECT::default();
                            let _ = GetWindowRect(h, &mut r);
                            out.borrow_mut().push(WindowInfo {
                                hwnd: h.0 as u64,
                                title,
                                x: r.left,
                                y: r.top,
                                w: r.right - r.left,
                                h: r.bottom - r.top,
                            });
                        }
                        }
                    }
                });
            });
        }
        true.into()
    }

    OUT.with(|out| out.borrow_mut().clear());
    CUR_PID.with(|p| p.set(std::process::id()));
    unsafe {
        EnumWindows(Some(enum_proc), LPARAM(0)).map_err(|e| e.to_string())?;
    }
    Ok(OUT.with(|out| out.borrow().clone()))
}