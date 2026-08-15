//! 插件安装流水线
//!
//! 对齐 docs/02-插件规范草案.md §6 安装流程与安全基线：
//! 输入（文件夹/zip）→ 解包（防护）→ manifest 校验 → 版本比对 → 落盘 → 注册 → 完成。
//! 失败即回滚，不残留半成品。

use crate::plugin::download;
use crate::plugin::manifest::{self, Manifest, ManifestError};
use crate::plugin::registry::{self, StoredPlugin};
use serde::Serialize;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 规范 §6 安全基线
const MAX_ZIP_ENTRIES: usize = 20_000;
const MAX_UNCOMPRESSED_BYTES: u64 = 200 * 1024 * 1024; // 200MB
const MAX_COMPRESSION_RATIO: u64 = 100;

#[derive(Debug, PartialEq)]
pub enum InstallAction {
    /// 全新安装或覆盖升级
    Installed,
    /// 已存在且版本相同（幂等）
    AlreadyCurrent,
}

#[derive(Debug)]
pub struct InstallResult {
    pub plugin: StoredPlugin,
    pub action: InstallAction,
}

/// 包摘要：安装前供权限确认 UI 展示（inspect 不落盘）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub plugin_type: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
    /// pack 类型：依赖清单（供确认 UI 展示）
    #[serde(default)]
    pub pack_dependencies: Vec<PackDepInfo>,
}

/// pack 依赖信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackDepInfo {
    pub id: String,
    pub url: Option<String>,
    pub path: Option<String>,
}

/// 行业工具包安装结果
#[derive(Debug)]
pub struct PackInstallResult {
    pub installed: Vec<StoredPlugin>,
    /// (依赖 id, 错误信息)
    pub failed: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum InstallError {
    Io(io::Error),
    UnsupportedSource(PathBuf),
    Zip(String),
    ZipTraversal(String),
    ZipBomb(String),
    ZipTooLarge,
    Manifest(ManifestError),
    VersionDowngrade { id: String, current: String, incoming: String },
    PermissionNotRequested(String),
    Download(download::DownloadError),
    Registry(registry::RegistryError),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::Io(e) => write!(f, "文件操作失败：{e}"),
            InstallError::UnsupportedSource(p) => {
                write!(f, "不支持的插件来源：{}（应为 .zip 文件或插件文件夹）", p.display())
            }
            InstallError::Zip(e) => write!(f, "zip 解包失败：{e}"),
            InstallError::ZipTraversal(name) => {
                write!(f, "zip 包含非法路径（存在目录穿越风险）：{name}")
            }
            InstallError::ZipBomb(name) => {
                write!(f, "zip 压缩比异常（疑似 zip 炸弹）：{name}")
            }
            InstallError::ZipTooLarge => write!(f, "zip 解压后体积超过 200MB 上限"),
            InstallError::Manifest(e) => write!(f, "{e}"),
            InstallError::VersionDowngrade { id, current, incoming } => write!(
                f,
                "已安装版本（{current}）高于待安装版本（{incoming}），已拒绝降级：{id}"
            ),
            InstallError::PermissionNotRequested(p) => {
                write!(f, "插件并未申请权限「{p}」，不允许授予（权限授予必须是清单申请的子集）")
            }
            InstallError::Download(e) => write!(f, "{e}"),
            InstallError::Registry(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<io::Error> for InstallError {
    fn from(e: io::Error) -> Self {
        InstallError::Io(e)
    }
}

impl From<ManifestError> for InstallError {
    fn from(e: ManifestError) -> Self {
        InstallError::Manifest(e)
    }
}

impl From<registry::RegistryError> for InstallError {
    fn from(e: registry::RegistryError) -> Self {
        InstallError::Registry(e)
    }
}

impl From<download::DownloadError> for InstallError {
    fn from(e: download::DownloadError) -> Self {
        InstallError::Download(e)
    }
}

/// 解析插件包摘要（不落盘、不安装），供安装前权限确认展示
pub fn inspect(source: &Path) -> Result<PackageInfo, InstallError> {
    let (pkg_root, _tmp_guard) = prepare_package_root(source)?;
    let manifest = Manifest::load_from_dir(&pkg_root)?;
    manifest::validate(&manifest, &pkg_root)?;
    let pack_dependencies = match &manifest.entry.pack {
        Some(pack) => pack
            .dependencies
            .iter()
            .map(|d| PackDepInfo {
                id: d.id.clone(),
                url: d.url.clone(),
                path: d.path.clone(),
            })
            .collect(),
        None => Vec::new(),
    };
    Ok(PackageInfo {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        plugin_type: manifest.plugin_type.to_string(),
        description: manifest.description.clone(),
        permissions: manifest.permissions.clone(),
        pack_dependencies,
    })
}

/// 安装行业工具包（R5）：逐个安装依赖并应用分组
/// 安全模型：用户确认安装 pack = 信任整组，依赖自动授予其 manifest 声明的权限
pub fn install_pack(source: &Path, data_root: &Path) -> Result<PackInstallResult, InstallError> {
    let (pkg_root, _tmp_guard) = prepare_package_root(source)?;
    let manifest = Manifest::load_from_dir(&pkg_root)?;
    manifest::validate(&manifest, &pkg_root)?;
    let pack = manifest
        .entry
        .pack
        .ok_or(ManifestError::PackMissing)?;

    let group_name = pack.group.as_ref().and_then(|g| g.name.clone());
    let mut installed = Vec::new();
    let mut failed = Vec::new();
    for dep in &pack.dependencies {
        match install_dependency(dep, &pkg_root, data_root, group_name.as_deref()) {
            Ok(p) => installed.push(p),
            Err(e) => failed.push((dep.id.clone(), e.to_string())),
        }
    }
    Ok(PackInstallResult { installed, failed })
}

/// 安装单个 pack 依赖
fn install_dependency(
    dep: &manifest::PackDependency,
    pack_root: &Path,
    data_root: &Path,
    group_name: Option<&str>,
) -> Result<StoredPlugin, InstallError> {
    // 依赖来源：URL 下载 或 包内子包
    let src: PathBuf = if let Some(url) = &dep.url {
        download::to_temp(url)?
    } else if let Some(path) = &dep.path {
        pack_root.join(path)
    } else {
        return Err(ManifestError::PackDepInvalid {
            index: 0,
            reason: "缺少依赖来源".into(),
        }
        .into());
    };
    // 自动授予依赖声明权限（pack 级信任）
    let info = inspect(&src)?;
    let result = install(&src, data_root, &info.permissions, None)?;
    let mut plugin = result.plugin;
    // 应用分组
    if let Some(g) = group_name {
        let conn = registry::open(data_root)?;
        registry::set_group(&conn, &plugin.id, Some(g))?;
        plugin.group = Some(g.to_string());
    }
    Ok(plugin)
}

/// 安装插件：`source` 为 .zip 文件或插件文件夹。
/// `data_root`：宿主数据根目录（%APPDATA%/CustomToolbox），其下 plugins/{id} 为插件落盘位置。
/// `granted`：用户安装时确认授予的权限（必须是 manifest.permissions 的子集）。
/// `group`：用户导入时选择的分组（None = 未分组）。
pub fn install(
    source: &Path,
    data_root: &Path,
    granted: &[String],
    group: Option<&str>,
) -> Result<InstallResult, InstallError> {
    // 1. 准备包根目录
    let (pkg_root, _tmp_guard) = prepare_package_root(source)?;

    // 2. manifest 解析 + 严格校验（含 entry 文件存在性）
    let manifest = Manifest::load_from_dir(&pkg_root)?;
    manifest::validate(&manifest, &pkg_root)?;

    // 3. 权限授予必须是清单申请的子集（防越权授予）
    for p in granted {
        if !manifest.permissions.iter().any(|r| r == p) {
            return Err(InstallError::PermissionNotRequested(p.clone()));
        }
    }

    // 4. 版本比对（拒绝降级；同版本幂等）
    let plugins_dir = data_root.join("plugins");
    let target_dir = plugins_dir.join(&manifest.id);
    let conn = registry::open(data_root)?;
    if let Some(existing) = registry::get(&conn, &manifest.id)? {
        let ex_v = semver::Version::parse(&existing.version)
            .map_err(|e| ManifestError::InvalidVersion(format!("{}（{e}）", existing.version)))?;
        let in_v = semver::Version::parse(&manifest.version)
            .map_err(|e| ManifestError::InvalidVersion(format!("{}（{e}）", manifest.version)))?;
        if in_v == ex_v {
            return Ok(InstallResult {
                plugin: existing,
                action: InstallAction::AlreadyCurrent,
            });
        }
        if in_v < ex_v {
            return Err(InstallError::VersionDowngrade {
                id: manifest.id.clone(),
                current: existing.version,
                incoming: manifest.version.clone(),
            });
        }
    }

    // 5. 落盘：整体复制到目标（先清理旧版本残留）
    if target_dir.exists() {
        fs::remove_dir_all(&target_dir)?;
    }
    copy_dir(&pkg_root, &target_dir)?;

    // 6. 注册（幂等 REPLACE）
    let plugin = StoredPlugin {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        plugin_type: manifest.plugin_type.to_string(),
        description: manifest.description.clone(),
        category: manifest.category.clone(),
        group: group.map(|g| g.to_string()),
        installed_at: now_epoch_secs(),
        enabled: true,
        granted_permissions: granted.to_vec(),
        manifest_json: serde_json::to_string(&manifest)
            .map_err(|e| InstallError::Manifest(ManifestError::Json { source: e }))?,
        root: target_dir.display().to_string(),
        auto_start: false,
        exit_on_close: false,
    };
    registry::insert(&conn, &plugin)?;

    Ok(InstallResult {
        plugin,
        action: InstallAction::Installed,
    })
}

/// 准备包根目录：文件夹直接用；zip 解包到临时目录（含安全防护）
fn prepare_package_root(source: &Path) -> Result<(PathBuf, Option<tempfile::TempDir>), InstallError> {
    if source.is_dir() {
        Ok((source.to_path_buf(), None))
    } else if source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        let tmp = tempfile::tempdir().map_err(InstallError::Io)?;
        extract_zip(source, tmp.path())?;
        Ok((tmp.path().to_path_buf(), Some(tmp)))
    } else {
        Err(InstallError::UnsupportedSource(source.to_path_buf()))
    }
}

/// 解包 zip 到 dest，执行规范 §6 安全基线检查
fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), InstallError> {
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| InstallError::Zip(e.to_string()))?;

    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(InstallError::Zip(format!("条目数超过上限 {}", MAX_ZIP_ENTRIES)));
    }

    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| InstallError::Zip(e.to_string()))?;
        let raw_name = entry.name().to_string();

        // 路径穿越检测：绝对路径、../、./ 前缀一律拒绝
        let normalized = raw_name.replace('\\', "/");
        if normalized.starts_with('/')
            || normalized.starts_with("./")
            || normalized.split('/').any(|seg| seg == "..")
        {
            return Err(InstallError::ZipTraversal(raw_name));
        }

        // 压缩比检测（zip 炸弹）
        let compressed = entry.compressed_size();
        let uncompressed = entry.size();
        if uncompressed > 0 && compressed > 0 && uncompressed / compressed > MAX_COMPRESSION_RATIO {
            return Err(InstallError::ZipBomb(raw_name));
        }
        total_uncompressed += uncompressed;
        if total_uncompressed > MAX_UNCOMPRESSED_BYTES {
            return Err(InstallError::ZipTooLarge);
        }

        // 解包（路径已净化，join 安全）
        let out_path = dest.join(&normalized);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create(&out_path)?;
            io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

/// 递归复制目录
fn copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn now_epoch_secs() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _}; // zip_dir 读写 zip 需要 trait

    fn write_demo_package(root: &Path) {
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::write(
            root.join("manifest.json"),
            r#"{
                "specVersion": "1.0",
                "id": "com.example.install-test",
                "name": "安装测试",
                "version": "1.0.0",
                "type": "shortcut",
                "entry": {
                    "actions": [
                        { "label": "记事本", "exec": "C:\\Windows\\System32\\notepad.exe" },
                        { "label": "脚本", "exec": "scripts\\hello.bat" }
                    ]
                },
                "permissions": ["shell:launch"]
            }"#,
        )
        .unwrap();
        fs::write(root.join("scripts/hello.bat"), "@echo hello\n").unwrap();
    }

    fn zip_dir(src: &Path, dest_zip: &Path) {
        let file = fs::File::create(dest_zip).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let walk = |path: &Path| {
            let mut stack = vec![path.to_path_buf()];
            let mut out = Vec::new();
            while let Some(p) = stack.pop() {
                if p.is_dir() {
                    let mut entries: Vec<_> = fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()).collect();
                    entries.sort();
                    for e in entries {
                        stack.push(e);
                    }
                } else {
                    out.push(p);
                }
            }
            out
        };
        for f in walk(src) {
            let name = f.strip_prefix(src).unwrap().to_string_lossy().replace('\\', "/");
            let opts = zip::write::SimpleFileOptions::default();
            if f.extension().and_then(|e| e.to_str()) == Some("bat") {
                zip.start_file(name, opts).unwrap();
                let mut buf = Vec::new();
                fs::File::open(&f).unwrap().read_to_end(&mut buf).unwrap();
                zip.write_all(&buf).unwrap();
            } else {
                zip.start_file(name, opts).unwrap();
                let data = fs::read(&f).unwrap();
                zip.write_all(&data).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    #[test]
    fn install_from_folder() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();

        let r = install(src.path(), data.path(), &[], None).unwrap();
        assert_eq!(r.action, InstallAction::Installed);
        assert_eq!(r.plugin.id, "com.example.install-test");
        // 落盘 + 注册
        assert!(data.path().join("plugins/com.example.install-test/manifest.json").exists());
        let conn = registry::open(data.path()).unwrap();
        assert!(registry::get(&conn, "com.example.install-test").unwrap().is_some());
    }

    #[test]
    fn install_from_zip() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let zip_path = src.path().with_extension("zip");
        let zip_file = src.path().join("pkg.zip");
        zip_dir(src.path(), &zip_file);
        let data = tempfile::tempdir().unwrap();

        let r = install(&zip_file, data.path(), &[], None).unwrap();
        assert_eq!(r.action, InstallAction::Installed);
        assert!(data.path().join("plugins/com.example.install-test/scripts/hello.bat").exists());
        let _ = zip_path;
    }

    #[test]
    fn reinstall_same_version_is_idempotent() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();

        install(src.path(), data.path(), &["shell:launch".into()], None).unwrap();
        let r2 = install(src.path(), data.path(), &["shell:launch".into()], None).unwrap();
        assert_eq!(r2.action, InstallAction::AlreadyCurrent);
    }

    #[test]
    fn downgrade_rejected() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();
        install(src.path(), data.path(), &[], None).unwrap();

        // 把源包版本降到 0.9.0 再安装：registry 已有 1.0.0，应拒绝降级
        let m_path = src.path().join("manifest.json");
        let mut m: serde_json::Value = serde_json::from_str(&fs::read_to_string(&m_path).unwrap()).unwrap();
        m["version"] = serde_json::json!("0.9.0");
        fs::write(&m_path, m.to_string()).unwrap();

        let r = install(src.path(), data.path(), &[], None);
        assert!(matches!(r, Err(InstallError::VersionDowngrade { .. })), "降级应被拒绝：{r:?}");
    }

    #[test]
    fn zip_traversal_rejected() {
        // 手工构造含 ../ 条目的 zip
        let file = fs::File::create("traversal-test.zip").unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("../evil.txt", opts).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.finish().unwrap();

        let data = tempfile::tempdir().unwrap();
        let r = install(Path::new("traversal-test.zip"), data.path(), &[], None);
        fs::remove_file("traversal-test.zip").unwrap();
        assert!(matches!(r, Err(InstallError::ZipTraversal(_))), "路径穿越应被拒绝：{r:?}");
    }

    #[test]
    fn unsupported_source_rejected() {
        let data = tempfile::tempdir().unwrap();
        let r = install(Path::new("notes.txt"), data.path(), &[], None);
        assert!(matches!(r, Err(InstallError::UnsupportedSource(_))));
    }

    #[test]
    fn invalid_manifest_rejected_and_rolls_back() {
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("manifest.json"), "not json").unwrap();
        let data = tempfile::tempdir().unwrap();
        let r = install(src.path(), data.path(), &[], None);
        assert!(matches!(r, Err(InstallError::Manifest(_))));
        assert!(!data.path().join("plugins").exists(), "失败不应残留插件目录");
    }

    #[test]
    fn grant_unrequested_permission_rejected() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();
        // demo 只申请了 shell:launch，授予 clipboard:read 应被拒绝
        let r = install(src.path(), data.path(), &["clipboard:read".into()], None);
        assert!(matches!(r, Err(InstallError::PermissionNotRequested(_))), "未申请权限不得授予：{r:?}");
        assert!(!data.path().join("plugins").exists(), "失败不应残留插件目录");
    }

    #[test]
    fn granted_permissions_stored_in_registry() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();
        let r = install(src.path(), data.path(), &["shell:launch".into()], None).unwrap();
        assert_eq!(r.plugin.granted_permissions, vec!["shell:launch".to_string()]);
        let conn = registry::open(data.path()).unwrap();
        let got = registry::get(&conn, "com.example.install-test").unwrap().unwrap();
        assert_eq!(got.granted_permissions, vec!["shell:launch".to_string()]);
    }

    #[test]
    fn inspect_returns_package_info_without_installing() {
        let src = tempfile::tempdir().unwrap();
        write_demo_package(src.path());
        let data = tempfile::tempdir().unwrap();
        let info = inspect(src.path()).unwrap();
        assert_eq!(info.id, "com.example.install-test");
        assert_eq!(info.permissions, vec!["shell:launch".to_string()]);
        assert!(!data.path().join("plugins").exists(), "inspect 不应落盘");
    }
}
