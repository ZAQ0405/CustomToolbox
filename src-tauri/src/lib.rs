// 定制化工具箱 · Tauri 宿主
//
// M1 任务 1：主面板窗口（托盘常驻 + 关闭到托盘）
// M1 任务 2：插件清单解析与校验（plugin/manifest.rs）
// M1 任务 3：安装流水线（plugin/installer.rs, registry.rs）+ 拖拽导入

mod plugin;

use plugin::executor::{self, ActionInfo};
use plugin::installer::{self, InstallAction};
use plugin::native_host::NativeHost;
use plugin::registry::{self, StoredPlugin};
use plugin::webhost::WebHost;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_autostart::MacosLauncher;

// ---------- 前端 DTO ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntryDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub plugin_type: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub group: Option<String>,
    pub installed_at: String,
    pub enabled: bool,
    pub granted_permissions: Vec<String>,
    /// 随工具箱自启动
    pub auto_start: bool,
    /// 关闭窗口自动结束进程
    pub exit_on_close: bool,
    /// shortcut 专用：单击执行动作 0、双击执行动作 1
    pub double_click_launch: bool,
}

impl From<StoredPlugin> for PluginEntryDto {
    fn from(p: StoredPlugin) -> Self {
        // 从 manifest 原文提取 doubleClickLaunch（无需落库）
        let double_click_launch = serde_json::from_str::<plugin::manifest::Manifest>(&p.manifest_json)
            .map(|m| m.double_click_launch)
            .unwrap_or(false);
        Self {
            id: p.id,
            name: p.name,
            version: p.version,
            plugin_type: p.plugin_type,
            description: p.description,
            category: p.category,
            group: p.group,
            installed_at: p.installed_at,
            enabled: p.enabled,
            granted_permissions: p.granted_permissions,
            auto_start: p.auto_start,
            exit_on_close: p.exit_on_close,
            double_click_launch,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResultDto {
    pub plugin: PluginEntryDto,
    pub action: String, // "installed" | "already-current"
}

// ---------- 宿主数据目录 ----------

fn data_root(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法定位应用数据目录：{e}"))?;
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建数据目录：{e}"))?;
    Ok(dir)
}

// ---------- Tauri commands ----------

/// 解析插件包摘要（安装前权限确认用，不落盘）
#[tauri::command]
fn inspect_plugin_package(
    app: tauri::AppHandle,
    path: String,
) -> Result<installer::PackageInfo, String> {
    let _ = data_root(&app)?;
    installer::inspect(Path::new(&path)).map_err(|e| e.to_string())
}

/// 下载插件包（URL）到本地临时文件，返回 zip 路径（前端复用统一安装流程）
#[tauri::command]
fn download_plugin_package(_app: tauri::AppHandle, url: String) -> Result<String, String> {
    plugin::download::to_temp(&url)
        .map(|p| p.display().to_string())
        .map_err(|e| e.to_string())
}

/// 安装插件（拖拽/对话框导入共用入口；granted_permissions 为用户确认授予的权限；group 为导入时选择的分组，空 = 未分组）
#[tauri::command]
fn install_plugin_from_path(
    app: tauri::AppHandle,
    path: String,
    granted_permissions: Vec<String>,
    group: Option<String>,
) -> Result<InstallResultDto, String> {
    let root = data_root(&app)?;
    let group_filtered = group.as_deref().filter(|g| !g.trim().is_empty());
    let result = installer::install(
        Path::new(&path),
        &root,
        &granted_permissions,
        group_filtered,
    )
    .map_err(|e| e.to_string())?;
    let dto = InstallResultDto {
        plugin: result.plugin.into(),
        action: match result.action {
            InstallAction::Installed => "installed".into(),
            InstallAction::AlreadyCurrent => "already-current".into(),
        },
    };
    let _ = app.emit("plugins-changed", ());
    reload_shortcuts(&app);
    // 静默常驻插件（桌面收纳等）按 priority 拉起/摘除（docs/05 §4.7）
    plugin::desktop::silent_start(&root);
    Ok(dto)
}

/// 安装行业工具包（R5）：一次导入批量安装依赖插件并自动分组
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackFailDto {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackInstallResultDto {
    pub installed: Vec<PluginEntryDto>,
    pub failed: Vec<PackFailDto>,
}

#[tauri::command]
fn install_pack_from_path(
    app: tauri::AppHandle,
    path: String,
) -> Result<PackInstallResultDto, String> {
    let root = data_root(&app)?;
    let result = installer::install_pack(Path::new(&path), &root).map_err(|e| e.to_string())?;
    let dto = PackInstallResultDto {
        installed: result.installed.into_iter().map(Into::into).collect(),
        failed: result
            .failed
            .into_iter()
            .map(|(id, error)| PackFailDto { id, error })
            .collect(),
    };
    let _ = app.emit("plugins-changed", ());
    reload_shortcuts(&app);
    // 工具包可能含静默常驻插件，重入 reconcile
    plugin::desktop::silent_start(&root);
    Ok(dto)
}

/// 插件清单列表
#[tauri::command]
fn registry_list(app: tauri::AppHandle) -> Result<Vec<PluginEntryDto>, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    let list = registry::list(&conn).map_err(|e| e.to_string())?;
    Ok(list.into_iter().map(Into::into).collect())
}

/// 卸载插件
#[tauri::command]
fn uninstall_plugin(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    if let Some(p) = registry::get(&conn, &id).map_err(|e| e.to_string())? {
        // 删除落盘目录
        let dir = Path::new(&p.root);
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|e| format!("删除插件目录失败：{e}"))?;
        }
    }
    registry::remove(&conn, &id).map_err(|e| e.to_string())?;
    let _ = app.emit("plugins-changed", ());
    reload_shortcuts(&app);
    // 静默插件被卸载 → 摘除桌面挂钩
    plugin::desktop::silent_start(&root);
    Ok(())
}

/// 启用/禁用插件
#[tauri::command]
fn set_plugin_enabled(app: tauri::AppHandle, id: String, enabled: bool) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::set_enabled(&conn, &id, enabled).map_err(|e| e.to_string())?;
    let _ = app.emit("plugins-changed", ());
    reload_shortcuts(&app);
    // 禁用 → 摘除挂钩；启用 → 拉起
    plugin::desktop::silent_start(&root);
    Ok(())
}

/// 列出 shortcut 插件的动作（前端点击卡片后展示/选择）
#[tauri::command]
fn get_shortcut_actions(app: tauri::AppHandle, id: String) -> Result<Vec<ActionInfo>, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    executor::list_actions(&conn, &id).map_err(|e| e.to_string())
}

/// 执行 shortcut 插件的第 index 个动作
#[tauri::command]
fn run_shortcut_action(
    app: tauri::AppHandle,
    id: String,
    action_index: usize,
) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    executor::run_action(&conn, &id, action_index).map_err(|e| e.to_string())
}

/// 开机自启状态
#[tauri::command]
fn get_autostart(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// 设置开机自启
#[tauri::command]
fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let autostart = app.autolaunch();
    if enabled {
        autostart.enable().map_err(|e| e.to_string())?;
    } else {
        autostart.disable().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 静默启动：启动时不显示主窗口（仅托盘常驻，配合开机自启后台运行）
#[tauri::command]
fn get_silent_start(app: tauri::AppHandle) -> Result<bool, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    Ok(registry::get_setting(&conn, "silent_start")
        .map_err(|e| e.to_string())?
        .as_deref()
        == Some("1"))
}

/// 设置静默启动（持久化，下次启动生效）
#[tauri::command]
fn set_silent_start(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::set_setting(&conn, "silent_start", if enabled { "1" } else { "0" })
        .map_err(|e| e.to_string())
}

/// 打开 Web 插件窗口（隔离沙盒）
/// async：避免同步命令阻塞主线程导致 WebView 初始化失败（实测：同步命令创建的窗口空白）
#[tauri::command]
async fn open_web_plugin(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let host = app.state::<WebHost>();
    host.open_plugin(&app, &id).map_err(|e| e.to_string())
}

/// 启动 Native 插件进程（on-demand）
#[tauri::command]
fn open_native_plugin(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let host = app.state::<NativeHost>();
    host.open_plugin(&id).map_err(|e| e.to_string())
}

/// 停止 Native 插件进程
#[tauri::command]
fn stop_native_plugin(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let host = app.state::<NativeHost>();
    host.stop_plugin(&id).map_err(|e| e.to_string())
}

// ---------- 插件导出 / 运行模式（个性化配置） ----------

/// 递归收集目录下全部文件（相对路径）
fn collect_files(dir: &Path, base: &Path, out: &mut Vec<(PathBuf, PathBuf)>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_files(&p, base, out);
            } else {
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push((p.clone(), rel.to_path_buf()));
                }
            }
        }
    }
}

/// 导出插件：单个 = 平铺 zip（可直接再导入）；批量 = 行业工具包（pack 结构）
#[tauri::command]
fn export_plugins(app: tauri::AppHandle, ids: Vec<String>) -> Result<String, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    if ids.is_empty() {
        return Err("未选择插件".into());
    }
    let plugins: Vec<registry::StoredPlugin> = ids
        .iter()
        .map(|id| {
            registry::get(&conn, id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("插件不存在：{id}"))
        })
        .collect::<Result<_, String>>()?;

    // 保存对话框
    let default_name = if plugins.len() == 1 {
        format!("{}.zip", plugins[0].id)
    } else {
        "plugins-bundle.zip".to_string()
    };
    // 保存对话框（comdlg32 GetSaveFileNameW，无 comctl32 v6 依赖；测试构建返回 None）
    let Some(out_path) = plugin::savefile::save_file(&default_name, "插件包", "zip") else {
        return Err("已取消导出".into());
    };
    let file = fs::File::create(&out_path).map_err(|e| format!("创建导出文件失败：{e}"))?;
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();

    let mut pack_deps: Vec<serde_json::Value> = Vec::new();
    for p in &plugins {
        let dir = Path::new(&p.root);
        if !dir.is_dir() {
            return Err(format!("插件目录不存在：{}", dir.display()));
        }
        let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
        collect_files(dir, dir, &mut files);
        // 目录遍历顺序稳定（避免 zip 条目随机顺序）
        files.sort_by(|a, b| a.1.cmp(&b.1));
        for (abs, rel) in files {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let zip_name = if plugins.len() == 1 {
                rel_str
            } else {
                format!("{}/{}", p.id, rel_str)
            };
            zw.start_file(zip_name, opts)
                .map_err(|e| format!("zip 打包失败：{e}"))?;
            let data = fs::read(&abs).map_err(|e| format!("读取文件失败：{e}"))?;
            use std::io::Write;
            zw.write_all(&data).map_err(|e| format!("zip 写入失败：{e}"))?;
        }
        pack_deps.push(serde_json::json!({ "id": p.id, "path": format!("{}/", p.id) }));
    }

    // 批量导出：生成 pack manifest（安装时自动批量导入并应用分组）
    if plugins.len() > 1 {
        let pack_manifest = serde_json::json!({
            "specVersion": "1.0",
            "id": "com.toolbox.export-bundle",
            "name": "插件集合包",
            "version": "1.0.0",
            "type": "pack",
            "entry": { "pack": { "dependencies": pack_deps } },
            "permissions": []
        });
        zw.start_file("manifest.json", opts)
            .map_err(|e| format!("zip 打包失败：{e}"))?;
        use std::io::Write;
        zw.write_all(serde_json::to_string_pretty(&pack_manifest).unwrap().as_bytes())
            .map_err(|e| format!("zip 写入失败：{e}"))?;
    }
    zw.finish().map_err(|e| format!("zip 完成失败：{e}"))?;
    Ok(out_path.display().to_string())
}

/// 设置插件运行模式：随工具箱自启动 / 关闭窗口自动结束（立即生效）
#[tauri::command]
fn set_plugin_run_mode(
    app: tauri::AppHandle,
    id: String,
    auto_start: bool,
    exit_on_close: bool,
) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::set_run_mode(&conn, &id, auto_start, exit_on_close).map_err(|e| e.to_string())?;
    // 立即生效：开启自启动 → 立即唤起（web 静默创建 / native 启动 / shortcut 执行动作）
    #[cfg(not(test))]
    if auto_start {
        launch_plugin(&app, &id);
    }
    let _ = app.emit("plugins-changed", ());
    Ok(())
}

/// 插件 id ↔ 窗口 label（label = id 中 `.` 替换为 `_`）；反查遍历注册表
fn plugin_id_by_label(conn: &rusqlite::Connection, label: &str) -> Option<String> {
    registry::list(conn)
        .ok()?
        .into_iter()
        .map(|p| p.id)
        .find(|id| id.replace('.', "_") == label)
}

/// 预装宿主内置插件（应用搜索 / 桌面收纳盒 / 截图助手），仅首次注册，不覆盖用户安装版本。
/// 卸载重装工具箱后自动恢复，插件可执行文件随安装包分发（不再依赖手动导入 zip）。
#[cfg(not(test))]
fn preload_builtin_plugin(app: &tauri::AppHandle, root: &Path) {
    /// (资源子目录, 内置插件 id)
    const BUILTINS: &[(&str, &str)] = &[
        ("app-launcher", "com.toolbox.app-launcher"),
        ("desktop-tidy-launcher", "com.toolbox.desktop-tidy"),
        ("screencapture", "com.toolbox.screencapture"),
    ];
    let Ok(conn) = registry::open(root) else { return };
    for (sub, builtin_id) in BUILTINS {
        // 已存在（用户安装/上次预装）→ 不覆盖
        if registry::get(&conn, builtin_id).ok().flatten().is_some() {
            continue;
        }
        // 内置插件目录候选：
        // 1) 安装版/便携版：resource_dir()（实测 = exe 目录）下 resources/{sub}
        // 2) 兼容：resource_dir()/{sub}（个别版本返回含 resources 的路径）
        // 3) dev：CARGO_MANIFEST_DIR/resources/{sub}
        let mut dir = app
            .path()
            .resource_dir()
            .ok()
            .map(|d| d.join("resources").join(sub))
            .filter(|d| d.is_dir());
        if dir.is_none() {
            dir = app
                .path()
                .resource_dir()
                .ok()
                .map(|d| d.join(sub))
                .filter(|d| d.is_dir());
        }
        if dir.is_none() {
            let fallback = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("resources/{sub}"));
            if fallback.is_dir() {
                dir = Some(fallback);
            }
        }
        let Some(dir) = dir else { continue };
        if !dir.join("manifest.json").is_file() {
            continue;
        }
        // 从内置包 manifest 读取，整包注册（root 指向资源目录，随安装包分发）
        let Ok(manifest) = plugin::manifest::Manifest::load_from_dir(&dir) else {
            eprintln!("[builtin] {sub} manifest 解析失败，跳过");
            continue;
        };
        let plugin = StoredPlugin {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            plugin_type: manifest.plugin_type.to_string(),
            description: manifest.description.clone(),
            category: manifest.category.clone(),
            group: None,
            installed_at: "0".into(),
            enabled: true,
            granted_permissions: manifest.permissions.clone(),
            manifest_json: serde_json::to_string(&manifest).unwrap_or_default(),
            root: dir.display().to_string(),
            auto_start: false,
            exit_on_close: false,
        };
        let _ = registry::insert(&conn, &plugin);
        println!("[builtin] 预装插件 {}", manifest.id);
    }
}

/// 宿主退出时关闭全部插件进程：遍历启用插件的 manifest，
/// 收集 shortcut 动作与 native 入口的可执行文件名（如 DesktopTidyBox.exe、ScreenCapture.exe），
/// 逐个 taskkill /F /IM。web 插件窗口随宿主销毁，无需处理。
#[cfg(not(test))]
fn kill_plugin_processes(app: &tauri::AppHandle) {
    let Ok(root) = data_root(app) else { return };
    let Ok(conn) = registry::open(&root) else { return };
    let Ok(list) = registry::list(&conn) else { return };
    let mut seen = std::collections::HashSet::new();
    for p in list {
        if !p.enabled {
            continue;
        }
        let Ok(manifest) = serde_json::from_str::<plugin::manifest::Manifest>(&p.manifest_json) else {
            continue;
        };
        let names: Vec<String> = match manifest.plugin_type.to_string().as_str() {
            "shortcut" => manifest
                .entry
                .actions
                .iter()
                .filter_map(|a| a.exec.as_ref())
                .map(|e| {
                    Path::new(e)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .filter(|n| !n.is_empty())
                .collect(),
            "native" => manifest
                .entry
                .main
                .as_ref()
                .map(|m| {
                    Path::new(m)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .into_iter()
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        for name in names {
            if seen.insert(name.clone()) {
                let _ = std::process::Command::new("taskkill")
                    .args(["/F", "/IM", &name])
                    .spawn();
                eprintln!("[quit] 关闭插件进程 {name}");
            }
        }
    }
    // native 插件：停止宿主管理的进程（taskkill 兜底外，清理内部句柄）
    let host = app.state::<NativeHost>();
    let ids: Vec<String> = registry::list(&conn)
        .map(|list| {
            list.into_iter()
                .filter(|p| p.plugin_type == "native" && p.enabled)
                .map(|p| p.id)
                .collect()
        })
        .unwrap_or_default();
    for id in ids {
        let _ = host.stop_plugin(&id);
    }
}

/// 按类型唤起插件（自启动/快捷键共用）
#[cfg(not(test))]
fn launch_plugin(app: &tauri::AppHandle, id: &str) {    let root = match data_root(app) {
        Ok(r) => r,
        Err(_) => return,
    };
    let Ok(conn) = registry::open(&root) else { return };
    let Ok(Some(p)) = registry::get(&conn, id) else { return };
    match p.plugin_type.as_str() {
        "web" => {
            let host = app.state::<WebHost>();
            let _ = host.ensure_hidden(app, id);
        }
        "native" => {
            let host = app.state::<NativeHost>();
            let _ = host.open_plugin(id);
        }
        "shortcut" => {
            let _ = executor::run_action(&conn, id, 0);
        }
        _ => {}
    }
}

/// 宿主启动时唤起「随工具箱自启」的启用插件（插件管理中用户手动勾选）
#[cfg(not(test))]
fn launch_auto_start_plugins(app: &tauri::AppHandle) {
    let Ok(root) = data_root(app) else { return };
    let Ok(conn) = registry::open(&root) else { return };
    let Ok(list) = registry::list_auto_start(&conn) else { return };
    for p in list {
        eprintln!("[autostart] 唤起插件 {}", p.id);
        launch_plugin(app, &p.id);
    }
}

// ---------- 内置「应用搜索」插件（Windows 应用枚举 + 快捷键启动） ----------

/// 枚举 Windows 已安装应用（含快捷键绑定状态）
#[tauri::command]
fn apps_list(app: tauri::AppHandle) -> Result<Vec<serde_json::Value>, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    let bound = registry::all_app_shortcuts(&conn).map_err(|e| e.to_string())?;
    Ok(plugin::apps::list_installed()
        .into_iter()
        .map(|a| {
            let key = bound
                .iter()
                .find(|b| b.path == a.path)
                .map(|b| b.key.clone());
            serde_json::json!({ "name": a.name, "path": a.path, "key": key })
        })
        .collect())
}

/// 打开应用（exe 或 .lnk，经系统默认机制）
#[tauri::command]
fn apps_launch(_app: tauri::AppHandle, path: String) -> Result<(), String> {
    tauri_plugin_opener::open_path(&path, None::<&str>).map_err(|e| e.to_string())
}

/// 绑定应用启动快捷键（注册全局键 + 持久化；支持任意 exe/lnk 路径）
#[tauri::command]
fn apps_bind_shortcut(
    app: tauri::AppHandle,
    name: String,
    path: String,
    key: String,
) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::set_app_shortcut(&conn, &name, &path, &key).map_err(|e| e.to_string())?;
    reload_shortcuts(&app);
    Ok(())
}

/// 已绑定的应用启动快捷键（设置界面管理）
#[tauri::command]
fn list_app_shortcuts(app: tauri::AppHandle) -> Result<Vec<registry::AppShortcut>, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::all_app_shortcuts(&conn).map_err(|e| e.to_string())
}

/// 解绑应用启动快捷键
#[tauri::command]
fn apps_unbind_shortcut(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::delete_app_shortcut(&conn, &path).map_err(|e| e.to_string())?;
    reload_shortcuts(&app);
    Ok(())
}

// ---------- 快捷搜索（M2-3） ----------

// ---------- 快捷键导航栏（插件快捷键绑定 + 触发） ----------

/// 列出所有可绑定快捷键（插件声明 + 绑定状态）
#[tauri::command]
fn list_shortcuts(app: tauri::AppHandle) -> Result<Vec<plugin::shortcuts::ShortcutInfo>, String> {
    let root = data_root(&app)?;
    Ok(plugin::shortcuts::collect_shortcuts(&root))
}

/// 绑定快捷键（注册全局键 + 存 registry）
#[tauri::command]
fn bind_shortcut(app: tauri::AppHandle, plugin_id: String, action_id: String, key: String) -> Result<(), String> {
    // 校验插件声明了该动作
    let root = data_root(&app)?;
    if plugin::shortcuts::plugin_shortcut_decl(&root, &plugin_id, &action_id).is_none() {
        return Err("插件未声明该快捷键动作".into());
    }
    // 注册全局键
    let shortcut: tauri_plugin_global_shortcut::Shortcut = key
        .as_str()
        .try_into()
        .map_err(|e| format!("快捷键格式不合法：{e}"))?;
    let bus: std::sync::Arc<plugin::shortcuts::EventBus> =
        app.state::<std::sync::Arc<plugin::shortcuts::EventBus>>().inner().clone();
    let pid = plugin_id.clone();
    let aid = action_id.clone();
    app.global_shortcut()
        .on_shortcut(shortcut, move |app2, _s, event| {
            if event.state == ShortcutState::Pressed {
                // 打开插件窗口 + 事件入队
                let host = app2.state::<WebHost>();
                let _ = host.ensure_hidden(app2, &pid);
                let ev = plugin::shortcuts::trigger_event(&pid, &aid);
                bus.push(&pid, ev);
            }
        })
        .map_err(|e| format!("快捷键注册失败：{e}"))?;
    // 存 registry
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    registry::set_shortcut(&conn, &plugin_id, &action_id, &key).map_err(|e| e.to_string())?;
    let _ = app.emit("shortcuts-changed", ());
    Ok(())
}

/// 解绑快捷键（注销全局键 + 删 registry）
#[tauri::command]
fn unbind_shortcut(app: tauri::AppHandle, plugin_id: String, action_id: String) -> Result<(), String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    if let Some(b) = registry::list_shortcuts(&conn, &plugin_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|b| b.action_id == action_id)
    {
        // 注销全局键（仅当无其他绑定使用该键——简化：unregister 当前键）
        let shortcut: tauri_plugin_global_shortcut::Shortcut = match b.key.as_str().try_into() {
            Ok(s) => s,
            Err(e) => return Err(format!("快捷键不合法：{e}")),
        };
        let _ = app.global_shortcut().unregister(shortcut);
        registry::delete_shortcut(&conn, &plugin_id, &action_id).map_err(|e| e.to_string())?;
    }
    let _ = app.emit("shortcuts-changed", ());
    Ok(())
}

/// 手动触发插件快捷键动作（设置界面触发，静默）
#[tauri::command]
fn trigger_shortcut(app: tauri::AppHandle, plugin_id: String, action_id: String) -> Result<(), String> {
    let host = app.state::<WebHost>();
    host.ensure_hidden(&app, &plugin_id).map_err(|e| e.to_string())?;
    let bus = app.state::<std::sync::Arc<plugin::shortcuts::EventBus>>().inner().clone();
    let ev = plugin::shortcuts::trigger_event(&plugin_id, &action_id);
    bus.push(&plugin_id, ev);
    Ok(())
}

/// 全量重建快捷键：Alt+Space（搜索）+ 所有插件的已绑定/默认键。
/// 在启动、插件安装/卸载/启停后调用（插件可能晚于 setup 安装，必须动态重建）。
pub(crate) fn reload_shortcuts(app: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::Shortcut;
    let _ = app.global_shortcut().unregister_all();

    // Alt+Space：快捷搜索（toggle）
    if let Ok(sc) = Shortcut::try_from("Alt+Space") {
        let _ = app.global_shortcut().on_shortcut(sc, |app2, _s, event| {
            if event.state == ShortcutState::Pressed {
                if let Some(w) = app2.get_webview_window("search") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ = w.set_focus();
                    }
                }
                let _ = app2.emit("search-show", ());
            }
        });
    }

    // 插件快捷键
    let Ok(root) = data_root(app) else { return };
    let list = plugin::shortcuts::collect_shortcuts(&root);
    eprintln!("[shortcuts] collect {} items", list.len());
    for s in list {
        let Some(key) = s.key else { continue };
        let Ok(sc) = Shortcut::try_from(key.as_str()) else {
            eprintln!("[shortcuts] parse fail: {key}");
            continue;
        };
        let bus: std::sync::Arc<plugin::shortcuts::EventBus> =
            app.state::<std::sync::Arc<plugin::shortcuts::EventBus>>().inner().clone();
        let pid = s.plugin_id.clone();
        let aid = s.action_id.clone();
        match app.global_shortcut().on_shortcut(sc, move |app2, _s, event| {
            if event.state == ShortcutState::Pressed {
                // shortcut 类型插件：热键 = 执行第一个动作（如启动截图工具）
                if let Ok(root) = data_root(app2) {
                    if let Ok(conn) = registry::open(&root) {
                        if let Ok(Some(p)) = registry::get(&conn, &pid) {
                            if p.plugin_type == "shortcut" {
                                if let Err(e) = executor::run_action(&conn, &pid, 0) {
                                    eprintln!("[shortcut] 执行动作失败 {pid}: {e}");
                                }
                                return;
                            }
                        }
                    }
                }
                // web 插件：静默创建窗口 + 事件总线下发
                let host = app2.state::<WebHost>();
                let _ = host.ensure_hidden(app2, &pid);
                let ev = plugin::shortcuts::trigger_event(&pid, &aid);
                bus.push(&pid, ev);
            }
        }) {
            Ok(_) => eprintln!("[shortcut] registered {key}"),
            Err(e) => eprintln!("[shortcut] 注册失败 {key}: {e}"),
        }
    }

    // 应用启动快捷键（内置应用搜索插件绑定）
    // cfg(not(test))：避免测试二进制额外链接问题
    #[cfg(not(test))]
    if let Ok(conn) = registry::open(&root) {
        if let Ok(bound) = registry::all_app_shortcuts(&conn) {
            for b in bound {
                if let Ok(sc) = Shortcut::try_from(b.key.as_str()) {
                    let path = b.path.clone();
                    let _ = app.global_shortcut().on_shortcut(sc, move |_app2, _s, event| {
                        if event.state == ShortcutState::Pressed {
                            let _ = tauri_plugin_opener::open_path(&path, None::<&str>);
                        }
                    });
                }
            }
        }
    }
}

/// 主题信息（供设置界面选择与前端应用）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeInfo {
    /// 来源插件 id（"default" 表示宿主默认主题）
    pub id: String,
    pub name: String,
    /// 壁纸完整 URL（经 WebHost 静态服务）
    pub wallpaper_url: Option<String>,
    pub colors: Option<ThemeColorsDto>,
}

/// 与 manifest::ThemeColors 序列化对齐的轻量结构
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeColorsDto {
    pub accent: Option<String>,
    pub bg: Option<String>,
    pub bg_panel: Option<String>,
    pub text: Option<String>,
    pub text_secondary: Option<String>,
}

/// 列出可用主题：宿主默认 + 已安装插件的主题声明
#[tauri::command]
fn list_themes(app: tauri::AppHandle) -> Result<Vec<ThemeInfo>, String> {
    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    let host = app.state::<WebHost>();
    let port = host.port();

    let mut out = vec![ThemeInfo {
        id: "default".into(),
        name: "默认主题".into(),
        wallpaper_url: None,
        colors: None,
    }];
    for p in registry::list(&conn).map_err(|e| e.to_string())? {
        if !p.enabled {
            continue;
        }
        let Ok(manifest) =
            serde_json::from_str::<plugin::manifest::Manifest>(&p.manifest_json)
        else {
            continue;
        };
        if let Some(t) = manifest.theme {
            let wallpaper_url = t.wallpaper.as_ref().map(|w| {
                format!("http://127.0.0.1:{port}/{}/{}", p.id, w.trim_start_matches('/'))
            });
            let colors = t.colors.as_ref().map(|c| ThemeColorsDto {
                accent: c.accent.clone(),
                bg: c.bg.clone(),
                bg_panel: c.bg_panel.clone(),
                text: c.text.clone(),
                text_secondary: c.text_secondary.clone(),
            });
            out.push(ThemeInfo {
                id: p.id.clone(),
                name: t.name.clone(),
                wallpaper_url,
                colors,
            });
        }
    }
    Ok(out)
}

/// 搜索索引项
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchItem {
    pub kind: String, // "plugin" | "action"
    pub id: String,
    pub label: String,
    pub plugin_name: String,
    pub plugin_type: String,
    pub action_index: Option<usize>,
}

/// 构建搜索索引：启用插件的「插件项」+ shortcut 插件的「动作项」
#[tauri::command]
fn search_index(app: tauri::AppHandle) -> Result<Vec<SearchItem>, String> {    let root = data_root(&app)?;
    let conn = registry::open(&root).map_err(|e| e.to_string())?;
    let mut out: Vec<SearchItem> = Vec::new();
    for p in registry::list(&conn).map_err(|e| e.to_string())? {
        if !p.enabled {
            continue;
        }
        out.push(SearchItem {
            kind: "plugin".into(),
            id: p.id.clone(),
            label: p.name.clone(),
            plugin_name: p.name.clone(),
            plugin_type: p.plugin_type.clone(),
            action_index: None,
        });
        if p.plugin_type == "shortcut" {
            if let Ok(actions) = executor::list_actions(&conn, &p.id) {
                for (i, a) in actions.iter().enumerate() {
                    out.push(SearchItem {
                        kind: "action".into(),
                        id: p.id.clone(),
                        label: a.label.clone(),
                        plugin_name: p.name.clone(),
                        plugin_type: p.plugin_type.clone(),
                        action_index: Some(i),
                    });
                }
            }
        }
    }
    Ok(out)
}

// ---------- 托盘 ----------

/// 开发自测钩子（仅 debug 构建）：
/// - CUSTOMTOOLBOX_TEST_INSTALL=插件路径 → 启动后自动安装
/// - CUSTOMTOOLBOX_TEST_URLINSTALL=插件包URL → 启动后自动下载并安装
/// - CUSTOMTOOLBOX_TEST_RUN=插件id:动作序号 → 启动后自动执行动作（如 demo-shortcut:0）
/// - CUSTOMTOOLBOX_TEST_OPENWEB=插件id → 启动后自动打开 web 插件窗口
/// - CUSTOMTOOLBOX_TEST_OPENNATIVE=插件id → 启动后自动启动 native 插件进程
/// - CUSTOMTOOLBOX_TEST_AUTOSTART=插件id → 启动后开启该插件「随工具箱自启」（端到端验证自启动链路）
#[cfg(debug_assertions)]
fn debug_install_hook(handle: &tauri::AppHandle) {
    let test_install = std::env::var("CUSTOMTOOLBOX_TEST_INSTALL").ok();
    let test_url_install = std::env::var("CUSTOMTOOLBOX_TEST_URLINSTALL").ok();
    let test_run = std::env::var("CUSTOMTOOLBOX_TEST_RUN").ok();
    let test_openweb = std::env::var("CUSTOMTOOLBOX_TEST_OPENWEB").ok();
    let test_opennative = std::env::var("CUSTOMTOOLBOX_TEST_OPENNATIVE").ok();
    let test_installpack = std::env::var("CUSTOMTOOLBOX_TEST_INSTALLPACK").ok();
    let test_autostart = std::env::var("CUSTOMTOOLBOX_TEST_AUTOSTART").ok();
    if test_install.is_none()
        && test_url_install.is_none()
        && test_run.is_none()
        && test_openweb.is_none()
        && test_opennative.is_none()
        && test_installpack.is_none()
        && test_autostart.is_none()
    {
        return;
    }
    let handle = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3)); // 等前端 ready
        if let Some(test_path) = test_install {
            // 测试钩子模拟"用户全选权限"
            let granted = match installer::inspect(Path::new(&test_path)) {
                Ok(info) => info.permissions,
                Err(e) => {
                    println!("TEST_INSTALL_RESULT:inspect_failed:{e}");
                    return;
                }
            };
            let result = install_plugin_from_path(handle.clone(), test_path, granted, None);
            println!("TEST_INSTALL_RESULT:{result:?}");
        }
        if let Some(url) = test_url_install {
            let granted = match plugin::download::to_temp(&url) {
                Ok(path) => match installer::inspect(&path) {
                    Ok(info) => {
                        let result = install_plugin_from_path(handle.clone(), path.display().to_string(), info.permissions, None);
                        println!("TEST_URLINSTALL_RESULT:{result:?}");
                    }
                    Err(e) => println!("TEST_URLINSTALL_RESULT:inspect_failed:{e}"),
                },
                Err(e) => println!("TEST_URLINSTALL_RESULT:download_failed:{e}"),
            };
            let _ = granted;
        }
        if let Some(spec) = test_run {
            if let Some((id, idx)) = spec.split_once(':') {
                let index: usize = idx.parse().unwrap_or(0);
                let result = run_shortcut_action(handle.clone(), id.to_string(), index);
                println!("TEST_RUN_RESULT:{result:?}");
            }
        }
        if let Some(id) = test_openweb {
            let result = tauri::async_runtime::block_on(open_web_plugin(handle.clone(), id));
            println!("TEST_OPENWEB_RESULT:{result:?}");
        }
        if let Some(id) = test_opennative {
            let result = open_native_plugin(handle.clone(), id);
            println!("TEST_OPENNATIVE_RESULT:{result:?}");
        }
        if let Some(pack_path) = test_installpack {
            let result = install_pack_from_path(handle.clone(), pack_path);
            println!("TEST_INSTALLPACK_RESULT:{result:?}");
        }
        if let Some(id) = test_autostart {
            // 开启「随工具箱自启」（立即生效会唤起插件，重启后由 launch_auto_start_plugins 唤起）
            let result = set_plugin_run_mode(handle.clone(), id, true, false);
            println!("TEST_AUTOSTART_RESULT:{result:?}");
        }
    });
}

/// 全局快捷键（Alt+Space 搜索 + 插件键）统一由 reload_shortcuts 管理（见上方定义）

/// 显示并聚焦主面板窗口
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let show_i = MenuItem::with_id(app, "show", "显示面板", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_i, &quit_i])?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| tauri::Error::AssetNotFound("default window icon".into()))?;

    TrayIconBuilder::with_id("main-tray")
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => {
                // 退出前先关闭全部插件进程（用户要求：工具箱退出，插件一并退出）
                #[cfg(not(test))]
                kill_plugin_processes(app);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    println!("[tray] main-tray created");
    Ok(())
}

// ---------- 入口 ----------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            inspect_plugin_package,
            download_plugin_package,
            install_plugin_from_path,
            install_pack_from_path,
            registry_list,
            uninstall_plugin,
            set_plugin_enabled,
            get_shortcut_actions,
            run_shortcut_action,
            open_web_plugin,
            open_native_plugin,
            stop_native_plugin,
            search_index,
            list_themes,
            get_autostart,
            set_autostart,
            get_silent_start,
            set_silent_start,
            list_shortcuts,
            bind_shortcut,
            unbind_shortcut,
            trigger_shortcut,
            apps_list,
            apps_launch,
            apps_bind_shortcut,
            apps_unbind_shortcut,
            list_app_shortcuts,
            set_plugin_run_mode,
            export_plugins
        ])
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .setup(|app| {
            setup_tray(app)?;
            // 先 manage 全部 state（窗口前端可能在 setup 期间 invoke，state 必须先就绪）
            let root = data_root(app.handle())?;
            let host = WebHost::start(root.clone(), app.handle().clone())
                .map_err(|e| format!("WebHost 启动失败：{e}"))?;
            app.manage(host);
            // Native 插件运行时：进程管理（按需唤起，不自动拉起）
            let native = NativeHost::new(root.clone());
            app.manage(native);
            app.manage(std::sync::Arc::new(plugin::shortcuts::EventBus::new()));
            // 内置插件预装（应用搜索等宿主能力，免手动导入）
            #[cfg(not(test))]
            preload_builtin_plugin(app.handle(), &root);
            // 静默常驻插件（桌面收纳等）：按 manifest priority 拉起（docs/05 §4.7）
            plugin::desktop::silent_start(&root);
            // 快捷键全量重建（Alt+Space 搜索 + 插件键）
            reload_shortcuts(app.handle());
            // 用户勾选「随工具箱自启」的插件：宿主启动即唤起
            #[cfg(not(test))]
            launch_auto_start_plugins(app.handle());
            // 主窗口默认隐藏（tauri.conf visible:false）；非静默启动时显示。
            // 静默启动 = 仅托盘常驻（设置 → 通用 → 静默启动）。
            #[cfg(not(test))]
            {
                let silent = registry::get_setting(&registry::open(&root).expect("registry 已打开"), "silent_start")
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some("1");
                if !silent {
                    show_main_window(app.handle());
                }
            }
            // 插件保持静默：启动时不唤起任何插件，等待快捷键/点击调用
            #[cfg(debug_assertions)]
            debug_install_hook(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // 关闭按钮 → 主窗口隐藏到托盘；插件窗口按运行模式处理
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
                #[cfg(not(test))]
                {
                    if window.label().starts_with("plugin-") {
                        // exit_on_close 插件：关闭窗口时终止其 native 进程
                        let app = window.app_handle();
                        if let Ok(root) = data_root(app) {
                            if let Ok(conn) = registry::open(&root) {
                                if let Some(id) = plugin_id_by_label(&conn, window.label()) {
                                    if let Ok(Some(p)) = registry::get(&conn, &id) {
                                        if p.exit_on_close {
                                            let host = app.state::<NativeHost>();
                                            let _ = host.stop_plugin(&id);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // 搜索窗失焦自动关闭（启动器标准行为）
            tauri::WindowEvent::Focused(false) => {
                if window.label() == "search" {
                    let _ = window.hide();
                }
            }
            // 拖拽导入：WebView2 前端无法读取拖入文件的完整路径，必须原生处理
            tauri::WindowEvent::DragDrop(dd) => match dd {
                tauri::DragDropEvent::Over { position, .. } => {
                    let _ = window.emit("drag-over", position);
                }
                tauri::DragDropEvent::Leave => {
                    let _ = window.emit("drag-leave", ());
                }
                tauri::DragDropEvent::Drop { paths, .. } => {
                    // 只转发路径给前端；安装统一走「inspect → 权限确认 → install」流程
                    if let Some(p) = paths.first() {
                        let _ = window.emit("file-dropped", p.to_string_lossy().into_owned());
                    }
                }
                _ => {}
            },
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
