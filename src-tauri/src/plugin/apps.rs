//! Windows 已安装应用枚举（内置「应用搜索」插件）
//!
//! 来源：开始菜单快捷方式（*.lnk，启动时直接打开 lnk）+ 注册表卸载项（DisplayIcon 指向 exe）。
//! 不解析 lnk 二进制结构（免 COM），按名称去重，启动统一走 opener（ShellExecuteW）。

use std::fs;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE,
};

/// 应用条目（前端搜索列表用）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    pub name: String,
    /// 启动目标：lnk 全路径 或 exe 全路径
    pub path: String,
}

/// 枚举已安装应用（按名称去重；开始菜单优先于注册表）
pub fn list_installed() -> Vec<AppEntry> {
    let mut out: Vec<AppEntry> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    // 1. 开始菜单快捷方式
    let mut start_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        start_dirs.push(PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Ok(apd) = std::env::var("APPDATA") {
        start_dirs.push(PathBuf::from(apd).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    for d in start_dirs {
        let mut lnks = Vec::new();
        collect_lnks(&d, 0, &mut lnks);
        lnks.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (name, path) in lnks {
            if seen.insert(name.to_lowercase()) {
                out.push(AppEntry { name, path });
            }
        }
    }

    // 2. 注册表卸载项（DisplayName + DisplayIcon → exe）
    // cfg(not(test))：注册表 API 在测试二进制触发 0xc0000139 链接问题
    #[cfg(not(test))]
    for (root, sub) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
    ] {
        for (name, path) in reg_uninstall_entries(root, sub) {
            if seen.insert(name.to_lowercase()) {
                out.push(AppEntry { name, path });
            }
        }
    }

    out
}

/// 递归收集目录下 *.lnk（深度 ≤ 3），名称 = 文件名去 .lnk 后缀
fn collect_lnks(dir: &Path, depth: u32, out: &mut Vec<(String, String)>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_lnks(&p, depth + 1, out);
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            let name = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push((name, p.display().to_string()));
        }
    }
}

/// 枚举注册表卸载项：DisplayName + DisplayIcon（去 ",N" 后缀，仅 .exe）
/// cfg(not(test))：注册表 API 在测试二进制触发 0xc0000139 链接问题
#[cfg(not(test))]
fn reg_uninstall_entries(root: HKEY, sub: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut hkey = HKEY(std::ptr::null_mut());
        let wide: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
        if RegOpenKeyExW(root, PCWSTR(wide.as_ptr()), None, KEY_READ, &mut hkey).is_err() {
            return out;
        }
        let mut idx: u32 = 0;
        loop {
            let mut name_buf = [0u16; 512];
            let mut name_len: u32 = 512;
            if RegEnumKeyExW(
                hkey,
                idx,
                Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
            .is_err()
            {
                break;
            }
            idx += 1;
            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let mut sub_key = HKEY(std::ptr::null_mut());
            let sub_wide: Vec<u16> = sub_name.encode_utf16().chain(Some(0)).collect();
            if RegOpenKeyExW(hkey, PCWSTR(sub_wide.as_ptr()), None, KEY_READ, &mut sub_key).is_err() {
                continue;
            }
            let display = query_string(sub_key, "DisplayName");
            let icon = query_string(sub_key, "DisplayIcon");
            let _ = RegCloseKey(sub_key);
            if display.is_empty() || icon.is_empty() {
                continue;
            }
            // DisplayIcon 形如 "C:\path\app.exe,0" 或 DLL 图标 → 仅取 .exe
            let exe = icon.split(',').next().unwrap_or("").trim().to_string();
            if exe.to_lowercase().ends_with(".exe") && Path::new(&exe).exists() {
                out.push((display, exe));
            }
        }
        let _ = RegCloseKey(hkey);
    }
    out
}

/// 读注册表字符串值（REG_SZ / REG_EXPAND_SZ）
#[cfg(not(test))]
unsafe fn query_string(hkey: HKEY, value: &str) -> String {
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut ty = REG_VALUE_TYPE(0);
    let mut size: u32 = 0;
    if RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), None, Some(&mut size)).is_err() {
        return String::new();
    }
    if size == 0 {
        return String::new();
    }
    let mut buf: Vec<u16> = vec![0; (size as usize / 2) + 1];
    if RegQueryValueExW(
        hkey,
        PCWSTR(wide.as_ptr()),
        None,
        Some(&mut ty),
        Some(buf.as_mut_ptr() as *mut u8),
        Some(&mut size),
    )
    .is_err()
    {
        return String::new();
    }
    let n = (size as usize / 2).min(buf.len().saturating_sub(1));
    String::from_utf16_lossy(&buf[..n])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lnk_collection_finds_entries() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("记事本.lnk"), b"dummy").unwrap();
        let mut out = Vec::new();
        collect_lnks(dir.path(), 0, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "记事本");
    }
}
