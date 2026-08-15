//! 插件清单（manifest.json）解析与校验
//!
//! 对齐 docs/02-插件规范草案.md §3（公共字段）/ §4（三种类型 entry）/ §5（权限清单）。
//! 设计原则：强类型 + 严格校验（未知字段拒绝、必填缺失/类型错误报精确原因）。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// 当前支持的规范版本（草案 §3 specVersion）
pub const SPEC_VERSION: &str = "1.0";
/// 宿主（工具箱）自身版本，用于 minHostVersion 校验
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 规范 §5 已知权限全集（插件只能申请这些权限）
pub const KNOWN_PERMISSIONS: &[&str] = &[
    "clipboard:read",
    "clipboard:write",
    "notification",
    "net:fetch",
    "shell:open",
    "shell:launch",
    "fs:user",
    "fs:userdata",
    "screen:capture",
    "screen:record",
    "file:save",
    "apps:search",
    "desktop:control",
    "registry:read",
    "autostart",
];

// ---------- 数据结构（serde 强类型） ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginType {
    Shortcut,
    Web,
    Native,
    /// 行业工具包：依赖清单 + 分组预设（R5）
    Pack,
}

impl fmt::Display for PluginType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            PluginType::Shortcut => "shortcut",
            PluginType::Web => "web",
            PluginType::Native => "native",
            PluginType::Pack => "pack",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Author {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
}

/// entry 结构：各类型字段均为可选，由 validate 按 manifest.type 强校验对应字段。
/// deny_unknown_fields 保证「shortcut 插件不许带 web/native 字段」这类类型污染直接报错。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// shortcut：动作列表
    #[serde(default)]
    pub actions: Vec<ShortcutAction>,
    /// web / native：入口文件（web 为 .html，native 为可执行文件）
    #[serde(default)]
    pub main: Option<String>,
    /// web：预加载脚本
    #[serde(default)]
    pub preload: Option<String>,
    /// web：窗口规格
    #[serde(default)]
    pub window: Option<WebWindowSpec>,
    /// native：通信协议（草案仅 jsonrpc-stdio）
    #[serde(default)]
    pub protocol: Option<String>,
    /// native：生命周期（on-demand | resident）
    #[serde(default)]
    pub lifecycle: Option<String>,
    /// native：崩溃重启策略
    #[serde(default)]
    pub restart_policy: Option<RestartPolicy>,
    /// pack：依赖清单 + 分组预设（R5 行业工具包）
    #[serde(default)]
    pub pack: Option<Pack>,
}

/// 行业工具包（R5）：一次导入批量安装一组插件并自动分组
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Pack {
    pub dependencies: Vec<PackDependency>,
    #[serde(default)]
    pub group: Option<PackGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PackDependency {
    pub id: String,
    /// 远程插件包（http/https）
    #[serde(default)]
    pub url: Option<String>,
    /// 包内自带子包（相对包根）
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PackGroup {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ShortcutAction {
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// 启动目标：可执行文件/脚本（绝对路径或包内相对路径）
    #[serde(default)]
    pub exec: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub workdir: Option<String>,
    #[serde(default)]
    pub as_admin: bool,
    /// 打开网址（与 exec 二选一）
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WebWindowSpec {
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub resizable: Option<bool>,
    #[serde(default)]
    pub frameless: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RestartPolicy {
    #[serde(default)]
    pub max_retries: Option<u32>,
    #[serde(default)]
    pub backoff_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Manifest {
    #[serde(rename = "specVersion")]
    pub spec_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(rename = "type")]
    pub plugin_type: PluginType,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<Author>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub industries: Vec<String>,
    pub entry: Entry,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(rename = "minHostVersion", default)]
    pub min_host_version: Option<String>,
    /// 主题声明（可选增强）：插件可提供主题（颜色 + 壁纸）供宿主应用
    #[serde(default)]
    pub theme: Option<Theme>,
    /// 快捷键动作声明：插件可绑定全局快捷键（宿主快捷键导航栏）
    #[serde(default)]
    pub shortcuts: Vec<ShortcutDecl>,
    /// 启动优先级：数值越小越先启动（配合 startup=silent 的常驻插件，docs/05 §4.7）
    #[serde(default)]
    pub priority: Option<i32>,
    /// 启动模式：silent = 随宿主静默常驻（无窗口无托盘，等待快捷键/桥调用）
    #[serde(default)]
    pub startup: Option<String>,
    /// 双击启动：shortcut 插件专用——单击执行动作 0，双击执行动作 1（如桌面收纳盒：
    /// 单击打开应用、双击新建盒子）。要求恰好两个动作。
    #[serde(rename = "doubleClickLaunch", default)]
    pub double_click_launch: bool,
}

/// 插件可绑定快捷键的动作
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ShortcutDecl {
    /// 动作 id（插件内部识别，触发时随事件下发）
    pub id: String,
    /// 显示名（导航栏/设置界面）
    pub label: String,
    /// 默认快捷键（如 Ctrl+Shift+A），可被用户覆盖
    #[serde(default)]
    pub default_key: Option<String>,
}

/// 插件主题声明（R6 定制化）：颜色覆盖 + 壁纸
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Theme {
    pub name: String,
    /// 壁纸图片相对路径（如 theme/wallpaper.jpg）
    #[serde(default)]
    pub wallpaper: Option<String>,
    /// 颜色覆盖（CSS 变量值）
    #[serde(default)]
    pub colors: Option<ThemeColors>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ThemeColors {
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub bg: Option<String>,
    #[serde(default)]
    pub bg_panel: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub text_secondary: Option<String>,
}

// ---------- 错误类型（面向用户的中文信息） ----------

#[derive(Debug)]
pub enum ManifestError {
    Io { path: PathBuf, source: std::io::Error },
    Json { source: serde_json::Error },
    UnsupportedSpec(String),
    InvalidId(String),
    InvalidVersion(String),
    MissingField(&'static str),
    EmptyActions,
    ActionMissingLabel { index: usize },
    ActionMissingTarget { index: usize },
    ActionBothTargets { index: usize },
    InvalidUrl { index: usize, url: String },
    EntryFileMissing { field: &'static str, path: PathBuf },
    WebMainNotHtml(String),
    FieldNotAllowedForType { field: &'static str, plugin_type: PluginType },
    PackMissing,
    EmptyPackDependencies,
    PackDepInvalid { index: usize, reason: String },
    UnknownPermission(String),
    HostVersionTooNew { required: String, host: String },
    UnknownProtocol(String),
    InvalidLifecycle(String),
    InvalidStartup(String),
    DoubleClickLaunchNotShortcut(PluginType),
    DoubleClickLaunchNeedsTwoActions(usize),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Io { path, source } => {
                write!(f, "读取文件失败：{}（{}）", path.display(), source)
            }
            ManifestError::Json { source } => write!(f, "manifest.json 不是合法 JSON：{}", source),
            ManifestError::UnsupportedSpec(v) => {
                write!(f, "不支持的规范版本 specVersion={v}（当前支持 {SPEC_VERSION}）")
            }
            ManifestError::InvalidId(v) => write!(
                f,
                "插件 id 不合法：{v}（应为小写反域名风格，如 com.example.demo）"
            ),
            ManifestError::InvalidVersion(v) => write!(f, "版本号不合法：{v}（应为 semver 格式，如 1.0.0）"),
            ManifestError::MissingField(name) => write!(f, "缺少必填字段：{name}"),
            ManifestError::EmptyActions => write!(f, "shortcut 插件的 entry.actions 不能为空"),
            ManifestError::ActionMissingLabel { index } => {
                write!(f, "第 {} 个动作缺少 label", index + 1)
            }
            ManifestError::ActionMissingTarget { index } => {
                write!(f, "第 {} 个动作缺少 exec 或 url（二者至少其一）", index + 1)
            }
            ManifestError::ActionBothTargets { index } => {
                write!(f, "第 {} 个动作同时声明了 exec 和 url（二者只能选一）", index + 1)
            }
            ManifestError::InvalidUrl { index, url } => {
                write!(f, "第 {} 个动作的 url 不合法：{url}（应使用 http:// 或 https://）", index + 1)
            }
            ManifestError::EntryFileMissing { field, path } => {
                write!(f, "entry.{field} 指向的文件不存在：{}", path.display())
            }
            ManifestError::WebMainNotHtml(v) => {
                write!(f, "web 插件的 entry.main 应为 .html 文件，当前：{v}")
            }
            ManifestError::FieldNotAllowedForType { field, plugin_type } => {
                write!(f, "entry.{field} 是 {plugin_type} 类型插件不允许的字段（类型字段污染）")
            }
            ManifestError::PackMissing => write!(f, "pack 插件缺少 entry.pack（依赖清单）"),
            ManifestError::EmptyPackDependencies => write!(f, "pack 插件的依赖清单不能为空"),
            ManifestError::PackDepInvalid { index, reason } => {
                write!(f, "pack 第 {} 个依赖不合法：{reason}", index + 1)
            }
            ManifestError::UnknownPermission(p) => write!(f, "未知权限：{p}（权限必须从规范清单中选择）"),
            ManifestError::HostVersionTooNew { required, host } => {
                write!(f, "插件要求宿主版本 ≥ {required}，当前宿主版本为 {host}")
            }
            ManifestError::UnknownProtocol(p) => {
                write!(f, "native 插件不支持的通信协议：{p}（当前仅支持 jsonrpc-stdio）")
            }
            ManifestError::InvalidLifecycle(l) => {
                write!(f, "native 插件生命周期不合法：{l}（应为 on-demand 或 resident）")
            }
            ManifestError::InvalidStartup(s) => {
                write!(f, "startup 值不合法：{s}（仅支持 silent）")
            }
            ManifestError::DoubleClickLaunchNotShortcut(t) => {
                write!(f, "doubleClickLaunch 仅 shortcut 类型插件可用（当前类型：{t}）")
            }
            ManifestError::DoubleClickLaunchNeedsTwoActions(n) => {
                write!(f, "doubleClickLaunch 要求恰好 2 个动作（动作 0 = 单击，动作 1 = 双击），当前 {n} 个")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

// ---------- 解析与校验 ----------

impl Manifest {
    /// 从磁盘读取并解析 manifest.json
    pub fn load_from_dir(package_root: &Path) -> Result<Self, ManifestError> {
        let path = package_root.join("manifest.json");
        let raw = std::fs::read_to_string(&path).map_err(|e| ManifestError::Io {
            path: path.clone(),
            source: e,
        })?;
        let m: Manifest = serde_json::from_str(&raw).map_err(|e| ManifestError::Json { source: e })?;
        Ok(m)
    }
}

/// 解析 JSON 字符串（测试与 URL 导入均可用）
#[allow(dead_code)] // 当前安装走 load_from_dir；URL 导入（M1 后期）将直接消费原始字符串
pub fn parse(raw: &str) -> Result<Manifest, ManifestError> {
    serde_json::from_str(raw).map_err(|e| ManifestError::Json { source: e })
}

/// 校验 manifest 完整合法性。
/// `package_root`：插件包根目录（manifest.json 所在目录），用于相对路径文件存在性检查。
pub fn validate(manifest: &Manifest, package_root: &Path) -> Result<(), ManifestError> {
    // specVersion
    if manifest.spec_version != SPEC_VERSION {
        return Err(ManifestError::UnsupportedSpec(manifest.spec_version.clone()));
    }
    validate_id(&manifest.id)?;
    // version 须为合法 semver
    if let Err(e) = semver::Version::parse(&manifest.version) {
        return Err(ManifestError::InvalidVersion(format!("{}（{}）", manifest.version, e)));
    }
    if manifest.name.trim().is_empty() {
        return Err(ManifestError::MissingField("name"));
    }
    // 权限须在已知清单内
    for p in &manifest.permissions {
        if !KNOWN_PERMISSIONS.contains(&p.as_str()) {
            return Err(ManifestError::UnknownPermission(p.clone()));
        }
    }
    // startup（可选）：仅支持 silent（随宿主静默常驻）
    if let Some(s) = &manifest.startup {
        if s != "silent" {
            return Err(ManifestError::InvalidStartup(s.clone()));
        }
    }
    // doubleClickLaunch（可选）：仅 shortcut 可用，且要求恰好 2 个动作
    if manifest.double_click_launch {
        if manifest.plugin_type != PluginType::Shortcut {
            return Err(ManifestError::DoubleClickLaunchNotShortcut(manifest.plugin_type));
        }
        if manifest.entry.actions.len() != 2 {
            return Err(ManifestError::DoubleClickLaunchNeedsTwoActions(
                manifest.entry.actions.len(),
            ));
        }
    }
    // minHostVersion ≤ 宿主版本
    if let Some(min) = &manifest.min_host_version {
        let min_v = semver::Version::parse(min).map_err(|e| {
            ManifestError::InvalidVersion(format!("minHostVersion={min}（{e}）"))
        })?;
        let host_v = semver::Version::parse(HOST_VERSION).expect("宿主版本应为合法 semver");
        if host_v < min_v {
            return Err(ManifestError::HostVersionTooNew {
                required: min.clone(),
                host: HOST_VERSION.to_string(),
            });
        }
    }
    // theme（可选）：name 必填；壁纸文件必须存在于包内
    if let Some(t) = &manifest.theme {
        if t.name.trim().is_empty() {
            return Err(ManifestError::MissingField("theme.name"));
        }
        if let Some(w) = &t.wallpaper {
            let full = package_root.join(w);
            if !full.exists() {
                return Err(ManifestError::EntryFileMissing {
                    field: "theme.wallpaper",
                    path: full,
                });
            }
        }
    }
    // entry 按类型校验
    match manifest.plugin_type {
        PluginType::Shortcut => validate_shortcut(manifest, package_root),
        PluginType::Web => validate_web(manifest, package_root),
        PluginType::Native => validate_native(manifest, package_root),
        PluginType::Pack => validate_pack(manifest, package_root),
    }
}

fn validate_pack(m: &Manifest, root: &Path) -> Result<(), ManifestError> {
    // 类型污染检查：pack 不允许携带其他类型的专属字段
    for (field, present) in [
        ("actions", !m.entry.actions.is_empty()),
        ("main", m.entry.main.is_some()),
        ("window", m.entry.window.is_some()),
        ("preload", m.entry.preload.is_some()),
        ("protocol", m.entry.protocol.is_some()),
        ("lifecycle", m.entry.lifecycle.is_some()),
    ] {
        if present {
            return Err(ManifestError::FieldNotAllowedForType {
                field,
                plugin_type: PluginType::Pack,
            });
        }
    }
    let pack = m
        .entry
        .pack
        .as_ref()
        .ok_or(ManifestError::PackMissing)?;
    if pack.dependencies.is_empty() {
        return Err(ManifestError::EmptyPackDependencies);
    }
    for (i, d) in pack.dependencies.iter().enumerate() {
        if d.id.trim().is_empty() {
            return Err(ManifestError::PackDepInvalid {
                index: i,
                reason: "缺少 id".into(),
            });
        }
        match (&d.url, &d.path) {
            (None, None) => {
                return Err(ManifestError::PackDepInvalid {
                    index: i,
                    reason: "缺少 url 或 path（依赖来源）".into(),
                })
            }
            (Some(_), Some(_)) => {
                return Err(ManifestError::PackDepInvalid {
                    index: i,
                    reason: "url 与 path 只能二选一".into(),
                })
            }
            (Some(url), None) => {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(ManifestError::PackDepInvalid {
                        index: i,
                        reason: format!("url 不合法：{url}（应使用 http/https）"),
                    });
                }
            }
            (None, Some(path)) => {
                let full = root.join(path);
                if !full.exists() {
                    return Err(ManifestError::PackDepInvalid {
                        index: i,
                        reason: format!("包内子包不存在：{}", full.display()),
                    });
                }
            }
        }
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), ManifestError> {
    let ok = id.len() >= 3
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id.contains('.')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(ManifestError::InvalidId(id.to_string()))
    }
}

fn validate_shortcut(m: &Manifest, root: &Path) -> Result<(), ManifestError> {
    // 类型污染检查：shortcut 不允许携带 web/native/pack 专属字段
    for (field, present) in [
        ("main", m.entry.main.is_some()),
        ("window", m.entry.window.is_some()),
        ("preload", m.entry.preload.is_some()),
        ("protocol", m.entry.protocol.is_some()),
        ("lifecycle", m.entry.lifecycle.is_some()),
        ("restart_policy", m.entry.restart_policy.is_some()),
        ("pack", m.entry.pack.is_some()),
    ] {
        if present {
            return Err(ManifestError::FieldNotAllowedForType {
                field,
                plugin_type: PluginType::Shortcut,
            });
        }
    }
    if m.entry.actions.is_empty() {
        return Err(ManifestError::EmptyActions);
    }
    for (i, a) in m.entry.actions.iter().enumerate() {
        if a.label.trim().is_empty() {
            return Err(ManifestError::ActionMissingLabel { index: i });
        }
        match (&a.exec, &a.url) {
            (None, None) => return Err(ManifestError::ActionMissingTarget { index: i }),
            (Some(_), Some(_)) => return Err(ManifestError::ActionBothTargets { index: i }),
            (Some(exec), None) => {
                // 相对路径必须存在于包内（安装时随包分发）；绝对路径不强制存在（运行时用户可改）
                let p = Path::new(exec);
                if p.is_relative() {
                    let full = root.join(exec);
                    if !full.exists() {
                        return Err(ManifestError::EntryFileMissing {
                            field: "actions[i].exec",
                            path: full,
                        });
                    }
                }
            }
            (None, Some(url)) => {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err(ManifestError::InvalidUrl { index: i, url: url.clone() });
                }
            }
        }
    }
    Ok(())
}

fn validate_web(m: &Manifest, root: &Path) -> Result<(), ManifestError> {
    // 类型污染检查：web 不允许携带 shortcut/native 专属字段
    if !m.entry.actions.is_empty() {
        return Err(ManifestError::FieldNotAllowedForType {
            field: "actions",
            plugin_type: PluginType::Web,
        });
    }
    for (field, present) in [
        ("protocol", m.entry.protocol.is_some()),
        ("lifecycle", m.entry.lifecycle.is_some()),
        ("restart_policy", m.entry.restart_policy.is_some()),
        ("pack", m.entry.pack.is_some()),
    ] {
        if present {
            return Err(ManifestError::FieldNotAllowedForType {
                field,
                plugin_type: PluginType::Web,
            });
        }
    }
    let main = m.entry.main.as_deref().ok_or(ManifestError::MissingField("entry.main"))?;
    if !(main.ends_with(".html") || main.ends_with(".htm")) {
        return Err(ManifestError::WebMainNotHtml(main.to_string()));
    }
    let full = root.join(main);
    if !full.exists() {
        return Err(ManifestError::EntryFileMissing {
            field: "main",
            path: full,
        });
    }
    Ok(())
}

fn validate_native(m: &Manifest, root: &Path) -> Result<(), ManifestError> {
    // 类型污染检查：native 不允许携带 shortcut/web 专属字段
    if !m.entry.actions.is_empty() {
        return Err(ManifestError::FieldNotAllowedForType {
            field: "actions",
            plugin_type: PluginType::Native,
        });
    }
    for (field, present) in [
        ("window", m.entry.window.is_some()),
        ("preload", m.entry.preload.is_some()),
        ("pack", m.entry.pack.is_some()),
    ] {
        if present {
            return Err(ManifestError::FieldNotAllowedForType {
                field,
                plugin_type: PluginType::Native,
            });
        }
    }
    let main = m.entry.main.as_deref().ok_or(ManifestError::MissingField("entry.main"))?;
    let full = root.join(main);
    if !full.exists() {
        return Err(ManifestError::EntryFileMissing {
            field: "main",
            path: full,
        });
    }
    if let Some(proto) = &m.entry.protocol {
        if proto != "jsonrpc-stdio" {
            return Err(ManifestError::UnknownProtocol(proto.clone()));
        }
    }
    if let Some(lc) = &m.entry.lifecycle {
        if lc != "on-demand" && lc != "resident" {
            return Err(ManifestError::InvalidLifecycle(lc.clone()));
        }
    }
    Ok(())
}

// ---------- 单元测试 ----------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 构造合法 shortcut manifest（JSON 值）
    fn valid_shortcut_json() -> serde_json::Value {
        json!({
            "specVersion": "1.0",
            "id": "com.example.demo-shortcut",
            "name": "快捷启动示例",
            "version": "1.0.0",
            "type": "shortcut",
            "description": "测试夹具",
            "author": { "name": "Test" },
            "category": "productivity",
            "entry": {
                "actions": [
                    { "label": "记事本", "exec": "C:\\Windows\\System32\\notepad.exe" },
                    { "label": "文档", "url": "https://example.com" }
                ]
            },
            "permissions": ["shell:launch", "shell:open"]
        })
    }

    fn validate_json(v: &serde_json::Value, root: &Path) -> Result<(), ManifestError> {
        let m = parse(&v.to_string())?;
        validate(&m, root)
    }

    #[test]
    fn shortcut_valid_passes() {
        let dir = tempfile::tempdir().unwrap();
        let r = validate_json(&valid_shortcut_json(), dir.path());
        assert!(r.is_ok(), "应通过：{r:?}");
    }

    #[test]
    fn double_click_launch_rules() {
        let dir = tempfile::tempdir().unwrap();
        // 合法：shortcut + 恰好 2 个动作
        let mut v = valid_shortcut_json();
        v["doubleClickLaunch"] = json!(true);
        assert!(validate_json(&v, dir.path()).is_ok(), "doubleClickLaunch shortcut 两动作应通过");

        // 非法：动作数不是 2（夹具自带 2 个动作，改成 1 个）
        let mut v1 = valid_shortcut_json();
        v1["doubleClickLaunch"] = json!(true);
        v1["entry"]["actions"] = json!([{ "label": "仅一个", "exec": "C:\\Windows\\System32\\notepad.exe" }]);
        let r1 = validate_json(&v1, dir.path());
        assert!(matches!(r1, Err(ManifestError::DoubleClickLaunchNeedsTwoActions(1))), "应报动作数错误：{r1:?}");

        // 非法：非 shortcut 类型
        let mut v2 = valid_shortcut_json();
        v2["type"] = json!("web");
        v2["entry"] = json!({ "main": "index.html" });
        v2["doubleClickLaunch"] = json!(true);
        let r2 = validate_json(&v2, dir.path());
        assert!(matches!(r2, Err(ManifestError::DoubleClickLaunchNotShortcut(_))), "应报类型错误：{r2:?}");
    }

    #[test]
    fn shortcut_with_relative_exec_checks_existence() {
        let dir = tempfile::tempdir().unwrap();
        // 包内存在 → 通过
        std::fs::write(dir.path().join("clean.bat"), "@echo off\n").unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["actions"] = json!([{ "label": "清理", "exec": "clean.bat" }]);
        assert!(validate_json(&v, dir.path()).is_ok());

        // 包内不存在 → 报文件缺失
        let mut v2 = valid_shortcut_json();
        v2["entry"]["actions"] = json!([{ "label": "清理", "exec": "missing.bat" }]);
        let r = validate_json(&v2, dir.path());
        assert!(matches!(r, Err(ManifestError::EntryFileMissing { .. })), "应报文件缺失：{r:?}");
    }

    #[test]
    fn missing_required_field_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v.as_object_mut().unwrap().remove("id");
        let r = validate_json(&v, dir.path());
        // id 缺失 → serde 报缺字段（Json 错误）或 MissingField
        assert!(r.is_err(), "缺少 id 应报错");
    }

    #[test]
    fn unknown_field_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["bogusField"] = json!(1);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::Json { .. })), "未知字段应被拒绝：{r:?}");
    }

    #[test]
    fn empty_actions_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["actions"] = json!([]);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::EmptyActions)), "空 actions 应报错：{r:?}");
    }

    #[test]
    fn action_missing_target_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["actions"] = json!([{ "label": "无目标" }]);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::ActionMissingTarget { .. })), "应报缺目标：{r:?}");
    }

    #[test]
    fn action_both_targets_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["actions"] = json!([{ "label": "双目标", "exec": "a.exe", "url": "https://x.com" }]);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::ActionBothTargets { .. })), "应报双目标冲突：{r:?}");
    }

    #[test]
    fn invalid_url_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["actions"] = json!([{ "label": "坏链接", "url": "ftp://x.com" }]);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::InvalidUrl { .. })), "应报 url 不合法：{r:?}");
    }

    #[test]
    fn unknown_permission_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["permissions"] = json!(["sudo:root"]);
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::UnknownPermission(_))), "未知权限应报错：{r:?}");
    }

    #[test]
    fn unsupported_spec_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["specVersion"] = json!("9.9");
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::UnsupportedSpec(_))), "应报不支持版本：{r:?}");
    }

    #[test]
    fn invalid_id_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["id"] = json!("NoDotsHere");
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::InvalidId(_))), "应报 id 不合法：{r:?}");
    }

    #[test]
    fn invalid_version_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["version"] = json!("abc");
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::InvalidVersion(_))), "应报版本不合法：{r:?}");
    }

    #[test]
    fn web_valid_and_invalid() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html></html>").unwrap();

        let web_ok = json!({
            "specVersion": "1.0",
            "id": "com.example.demo-web",
            "name": "网页插件示例",
            "version": "1.0.0",
            "type": "web",
            "entry": { "main": "index.html", "preload": "preload.js", "window": { "width": 720, "height": 480 } }
        });
        assert!(validate_json(&web_ok, dir.path()).is_ok(), "合法 web 应通过");

        let mut not_html = web_ok.clone();
        not_html["entry"]["main"] = json!("app.js");
        let r = validate_json(&not_html, dir.path());
        assert!(matches!(r, Err(ManifestError::WebMainNotHtml(_))), "应报 main 非 html：{r:?}");

        let mut missing_file = web_ok.clone();
        missing_file["entry"]["main"] = json!("missing.html");
        let r = validate_json(&missing_file, dir.path());
        assert!(matches!(r, Err(ManifestError::EntryFileMissing { .. })), "应报文件缺失：{r:?}");
    }

    #[test]
    fn native_valid_and_invalid() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plugin.exe"), "MZ").unwrap();

        let native_ok = json!({
            "specVersion": "1.0",
            "id": "com.example.demo-native",
            "name": "原生插件示例",
            "version": "1.0.0",
            "type": "native",
            "entry": { "main": "plugin.exe", "protocol": "jsonrpc-stdio", "lifecycle": "on-demand" }
        });
        assert!(validate_json(&native_ok, dir.path()).is_ok(), "合法 native 应通过");

        let mut bad_proto = native_ok.clone();
        bad_proto["entry"]["protocol"] = json!("tcp");
        let r = validate_json(&bad_proto, dir.path());
        assert!(matches!(r, Err(ManifestError::UnknownProtocol(_))), "应报协议不支持：{r:?}");

        let mut bad_lifecycle = native_ok.clone();
        bad_lifecycle["entry"]["lifecycle"] = json!("always");
        let r = validate_json(&bad_lifecycle, dir.path());
        assert!(matches!(r, Err(ManifestError::InvalidLifecycle(_))), "应报生命周期不合法：{r:?}");
    }

    #[test]
    fn host_version_too_new_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["minHostVersion"] = json!("99.0.0");
        let r = validate_json(&v, dir.path());
        assert!(matches!(r, Err(ManifestError::HostVersionTooNew { .. })), "应报宿主版本过低：{r:?}");
    }

    #[test]
    fn type_pollution_rejected() {        // shortcut 插件的 entry 里带 web 专属字段 → 类型污染报错
        let dir = tempfile::tempdir().unwrap();
        let mut v = valid_shortcut_json();
        v["entry"]["main"] = json!("index.html");
        let r = validate_json(&v, dir.path());
        assert!(
            matches!(r, Err(ManifestError::FieldNotAllowedForType { field: "main", plugin_type: PluginType::Shortcut })),
            "类型污染应报 FieldNotAllowedForType：{r:?}"
        );

        // web 插件带 shortcut 的 actions → 同样拒绝
        let w = json!({
            "specVersion": "1.0",
            "id": "com.example.demo-web",
            "name": "网页插件示例",
            "version": "1.0.0",
            "type": "web",
            "entry": { "main": "index.html", "actions": [{ "label": "x", "exec": "a.exe" }] }
        });
        std::fs::write(dir.path().join("index.html"), "<html></html>").unwrap();
        let r = validate_json(&w, dir.path());
        assert!(
            matches!(r, Err(ManifestError::FieldNotAllowedForType { field: "actions", plugin_type: PluginType::Web })),
            "web 带 actions 应报类型污染：{r:?}"
        );
    }

    #[test]
    fn demo_fixture_validates_end_to_end() {
        // 端到端：examples/plugins/demo-shortcut 夹具应整体通过解析 + 校验
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/plugins/demo-shortcut");
        let m = Manifest::load_from_dir(&root).expect("夹具 manifest 应可读取");
        validate(&m, &root).expect("夹具应通过全部校验");
    }

    #[test]
    fn startup_silent_valid_and_invalid() {
        let dir = tempfile::tempdir().unwrap();
        // silent + priority 合法
        let ok = json!({
            "specVersion": "1.0",
            "id": "com.example.silent",
            "name": "常驻插件",
            "version": "1.0.0",
            "type": "web",
            "entry": { "main": "index.html" },
            "priority": 1,
            "startup": "silent"
        });
        std::fs::write(dir.path().join("index.html"), "<html></html>").unwrap();
        let m = parse(&ok.to_string()).unwrap();
        assert_eq!(m.priority, Some(1));
        assert_eq!(m.startup.as_deref(), Some("silent"));
        assert!(validate(&m, dir.path()).is_ok(), "silent + priority 应通过");

        // 非 silent 值 → 拒绝
        let mut bad = ok.clone();
        bad["startup"] = json!("popup");
        let r = validate_json(&bad, dir.path());
        assert!(matches!(r, Err(ManifestError::InvalidStartup(_))), "startup 非 silent 应拒绝：{r:?}");
    }

    #[test]
    fn theme_validation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("wall.jpg"), b"img").unwrap();

        // 合法主题（壁纸存在）
        let ok = json!({
            "specVersion": "1.0",
            "id": "com.example.theme",
            "name": "主题插件",
            "version": "1.0.0",
            "type": "web",
            "entry": { "main": "index.html" },
            "theme": { "name": "我的主题", "wallpaper": "wall.jpg", "colors": { "accent": "#ff0000" } }
        });
        std::fs::write(dir.path().join("index.html"), "<html></html>").unwrap();
        assert!(validate_json(&ok, dir.path()).is_ok(), "合法主题应通过");

        // 壁纸文件缺失 → 报错
        let mut missing = ok.clone();
        missing["theme"]["wallpaper"] = json!("nope.jpg");
        let r = validate_json(&missing, dir.path());
        assert!(matches!(r, Err(ManifestError::EntryFileMissing { .. })), "壁纸缺失应报错：{r:?}");

        // theme.name 缺失 → serde 强类型直接拒绝
        let mut no_name = ok.clone();
        no_name["theme"].as_object_mut().unwrap().remove("name");
        let r = validate_json(&no_name, dir.path());
        assert!(r.is_err(), "缺主题名应报错");
    }
}
