//! 保存文件对话框（comdlg32 `GetSaveFileNameW`）
//!
//! 替代 tauri-plugin-dialog：该插件静态导入 comctl32 v6 专属入口点
//! （TaskDialogIndirect / SetWindowSubclass 等），而 System32 的 comctl32 是
//! v5.82（v6 只在 WinSxS，需应用清单激活）。宿主应用有清单所以正常，但
//! cargo test 生成的测试二进制无清单 → 加载即 0xc0000139（与此前
//! notification/winrt 摘除同一类问题）。comdlg32 的 GetSaveFileNameW 无此
//! 依赖，任何进程可用。
//!
//! 0xc0000139 规避：Win32 API 仅在 cfg(not(test)) 的真实实现中，测试桩返回 None。

use std::path::PathBuf;

/// 弹出保存对话框，返回用户选择的路径（取消返回 None）。
/// `default_name`：默认文件名；`filter_label`/`filter_ext`：文件类型过滤器。
#[cfg(not(test))]
pub fn save_file(default_name: &str, filter_label: &str, filter_ext: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_HIDEREADONLY, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::Win32::Foundation::HWND;

    unsafe {
        // 路径缓冲区：预填默认名，其余清零（最大 32K，防止长路径截断）
        let mut buffer: Vec<u16> = default_name.encode_utf16().collect();
        buffer.resize(32768, 0);
        // 过滤器格式："标签 (*.ext)\0*.ext\0所有文件 (*.*)\0*.*\0\0"
        let filter_text = format!(
            "{label} (*.{ext})\0*.{ext}\0所有文件 (*.*)\0*.*\0\0",
            label = filter_label,
            ext = filter_ext
        );
        let filter: Vec<u16> = filter_text.encode_utf16().collect();

        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: HWND::default(),
            lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
            lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: windows::Win32::UI::Controls::Dialogs::OPEN_FILENAME_FLAGS(
                (OFN_OVERWRITEPROMPT.0 | OFN_HIDEREADONLY.0 | OFN_PATHMUSTEXIST.0) as u32,
            ),
            ..Default::default()
        };
        if !GetSaveFileNameW(&mut ofn).as_bool() {
            return None; // 用户取消
        }
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
        let mut path = PathBuf::from(String::from_utf16_lossy(&buffer[..end]));
        if path.extension().is_none() {
            path.set_extension(filter_ext);
        }
        Some(path)
    }
}

#[cfg(test)]
pub fn save_file(_default_name: &str, _filter_label: &str, _filter_ext: &str) -> Option<PathBuf> {
    None
}
