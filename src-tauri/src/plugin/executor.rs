//! shortcut 插件动作执行器
//!
//! 对齐 docs/02-插件规范草案.md §4.1。
//! 安全约定：不直接构造进程命令；统一经系统「默认打开」机制（opener，底层 ShellExecuteW "open"）
//! 执行：exe → 运行；bat/cmd → cmd 解释执行；其它 → 关联程序打开；url → 默认浏览器。
//! 零 shell 字符串拼接面，无命令注入风险。
//!
//! 已知限制（M1）：exec 带 args、asAdmin 提权暂不支持，返回明确错误；
//! 与权限体系（任务 6）一并补齐。

use crate::plugin::manifest::{Manifest, PluginType, ShortcutAction};
use crate::plugin::registry;
use rusqlite::Connection;
use serde::Serialize;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionInfo {
    pub label: String,
    pub icon: Option<String>,
}

#[derive(Debug)]
pub enum RunError {
    PluginNotFound(String),
    NotShortcut(String),
    Manifest(serde_json::Error),
    ActionIndexOutOfRange { plugin: String, index: usize, count: usize },
    Registry(registry::RegistryError),
    Open { target: String, source: String },
    AdminUnsupported { target: String },
    ExecMissing { plugin: String, target: String },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::PluginNotFound(id) => write!(f, "插件不存在：{id}"),
            RunError::NotShortcut(id) => write!(f, "插件 {id} 不是 shortcut 类型，无法执行动作"),
            RunError::Manifest(e) => write!(f, "插件 manifest 解析失败：{e}"),
            RunError::ActionIndexOutOfRange { plugin, index, count } => {
                write!(f, "插件 {plugin} 只有 {count} 个动作，无法执行第 {} 个", index + 1)
            }
            RunError::Registry(e) => write!(f, "{e}"),
            RunError::Open { target, source } => write!(f, "打开失败：{target}（{source}）"),
            RunError::AdminUnsupported { target } => {
                write!(f, "「{target}」请求提权启动暂不支持（M1 限制，后续版本提供）")
            }
            RunError::ExecMissing { plugin, target } => write!(
                f,
                "插件「{plugin}」的程序文件缺失：{target}（可能被杀毒软件删除。请重新导入插件包，或重新安装工具箱恢复内置插件）"
            ),
        }
    }
}

impl std::error::Error for RunError {}

impl From<registry::RegistryError> for RunError {
    fn from(e: registry::RegistryError) -> Self {
        RunError::Registry(e)
    }
}

/// 列出插件的动作（供前端展示/选择）
pub fn list_actions(conn: &Connection, plugin_id: &str) -> Result<Vec<ActionInfo>, RunError> {
    let plugin = registry::get(conn, plugin_id)?
        .ok_or_else(|| RunError::PluginNotFound(plugin_id.to_string()))?;
    let manifest: Manifest =
        serde_json::from_str(&plugin.manifest_json).map_err(RunError::Manifest)?;
    if manifest.plugin_type != PluginType::Shortcut {
        return Err(RunError::NotShortcut(plugin_id.to_string()));
    }
    Ok(manifest
        .entry
        .actions
        .iter()
        .map(|a| ActionInfo {
            label: a.label.clone(),
            icon: a.icon.clone(),
        })
        .collect())
}

/// 执行插件的第 index 个动作
pub fn run_action(
    conn: &Connection,
    plugin_id: &str,
    action_index: usize,
) -> Result<(), RunError> {
    let plugin = registry::get(conn, plugin_id)?
        .ok_or_else(|| RunError::PluginNotFound(plugin_id.to_string()))?;
    let manifest: Manifest =
        serde_json::from_str(&plugin.manifest_json).map_err(RunError::Manifest)?;
    if manifest.plugin_type != PluginType::Shortcut {
        return Err(RunError::NotShortcut(plugin_id.to_string()));
    }
    let action = manifest
        .entry
        .actions
        .get(action_index)
        .ok_or(RunError::ActionIndexOutOfRange {
            plugin: plugin_id.to_string(),
            index: action_index,
            count: manifest.entry.actions.len(),
        })?;

    match (&action.exec, &action.url) {
        (Some(exec), None) => run_exec(&plugin.root, exec, action),
        (None, Some(url)) => open_url(url),
        _ => unreachable!("manifest 校验已保证 exec/url 二选一"),
    }
}

/// 打开可执行目标（绝对路径或包内相对路径），经系统默认机制执行
/// args：经 ShellExecuteW 的 lpParameters 传递（等号格式参数，如 tray=false）
fn run_exec(root: &str, exec: &str, action: &ShortcutAction) -> Result<(), RunError> {
    if action.as_admin {
        return Err(RunError::AdminUnsupported {
            target: exec.to_string(),
        });
    }

    let path = resolve_target(root, exec);
    let path_str = path.to_string_lossy().into_owned();
    // 启动前校验可执行文件存在：缺失时给出明确指引（被杀软删除 / 安装不完整）
    if !path.is_file() {
        return Err(RunError::ExecMissing {
            plugin: action.label.clone(),
            target: path_str,
        });
    }
    if action.args.is_empty() {
        tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|e| RunError::Open {
            target: path_str,
            source: e.to_string(),
        })
    } else {
        run_with_args(&path, &action.args).map_err(|e| RunError::Open {
            target: path_str,
            source: e,
        })
    }
}

/// ShellExecuteW "open" + 参数（opener 不支持参数；零 shell 拼接面）
#[cfg(not(test))]
fn run_with_args(target: &Path, args: &[String]) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    let params_str = args.join(" ");
    let params: Vec<u16> = params_str.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let open: Vec<u16> = "open".encode_utf16().chain(Some(0)).collect();
        let r = ShellExecuteW(
            None,
            PCWSTR(open.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        let code = r.0 as isize;
        if code <= 32 {
            return Err(format!("ShellExecuteW 返回错误码 {code}"));
        }
        Ok(())
    }
}

/// 测试环境桩（test 二进制不链接 ShellExecuteW）
#[cfg(test)]
fn run_with_args(_target: &Path, _args: &[String]) -> Result<(), String> {
    Err("测试环境不支持带参数执行".into())
}

/// 相对路径锚定插件根目录；绝对路径原样使用
fn resolve_target(root: &str, exec: &str) -> PathBuf {
    let p = Path::new(exec);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        Path::new(root).join(p)
    }
}

fn open_url(url: &str) -> Result<(), RunError> {
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| RunError::Open {
        target: url.to_string(),
        source: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_target_handles_relative_and_absolute() {
        // 相对路径锚定根目录
        let p = resolve_target(r"C:\plugins\demo", r"scripts\clean.bat");
        assert_eq!(p, PathBuf::from(r"C:\plugins\demo\scripts\clean.bat"));
        // 绝对路径原样
        let p2 = resolve_target(r"C:\plugins\demo", r"C:\Windows\System32\notepad.exe");
        assert_eq!(p2, PathBuf::from(r"C:\Windows\System32\notepad.exe"));
    }

    #[test]
    fn run_action_missing_plugin_or_index() {
        let dir = tempfile::tempdir().unwrap();
        let conn = registry::open(dir.path()).unwrap();

        let r = run_action(&conn, "com.example.nope", 0);
        assert!(matches!(r, Err(RunError::PluginNotFound(_))));

        // 注册一个 shortcut 插件后，越界索引应报错
        registry::insert(
            &conn,
            &registry::StoredPlugin {
                id: "com.example.t".into(),
                name: "t".into(),
                version: "1.0.0".into(),
                plugin_type: "shortcut".into(),
                description: None,
                category: None,
                group: None,
                installed_at: "0".into(),
                enabled: true,
                granted_permissions: vec![],
                manifest_json: r#"{
                    "specVersion":"1.0","id":"com.example.t","name":"t","version":"1.0.0",
                    "type":"shortcut",
                    "entry":{"actions":[{"label":"a","url":"https://example.com"}]},
                    "permissions":[]
                }"#
                .into(),
                root: dir.path().display().to_string(),
                auto_start: false,
                exit_on_close: false,
            },
        )
        .unwrap();
        let r = run_action(&conn, "com.example.t", 5);
        assert!(matches!(r, Err(RunError::ActionIndexOutOfRange { .. })));
    }

    #[test]
    fn as_admin_and_args_rejected_for_now() {
        let dir = tempfile::tempdir().unwrap();
        let conn = registry::open(dir.path()).unwrap();
        registry::insert(
            &conn,
            &registry::StoredPlugin {
                id: "com.example.limits".into(),
                name: "limits".into(),
                version: "1.0.0".into(),
                plugin_type: "shortcut".into(),
                description: None,
                category: None,
                group: None,
                installed_at: "0".into(),
                enabled: true,
                granted_permissions: vec![],
                manifest_json: r#"{
                    "specVersion":"1.0","id":"com.example.limits","name":"limits","version":"1.0.0",
                    "type":"shortcut",
                    "entry":{"actions":[
                        {"label":"admin","exec":"C:\\Windows\\System32\\notepad.exe","asAdmin":true},
                        {"label":"args","exec":"C:\\Windows\\System32\\notepad.exe","args":["a.txt"]}
                    ]},
                    "permissions":["shell:launch"]
                }"#
                .into(),
                root: dir.path().display().to_string(),
                auto_start: false,
                exit_on_close: false,
            },
        )
        .unwrap();
        let r = run_action(&conn, "com.example.limits", 0);
        assert!(matches!(r, Err(RunError::AdminUnsupported { .. })));
        // args 已支持（M1 限制解除）；测试环境桩返回 Open 错误
        let r2 = run_action(&conn, "com.example.limits", 1);
        assert!(matches!(r2, Err(RunError::Open { .. })));
    }
}
