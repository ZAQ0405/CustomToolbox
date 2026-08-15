//! 插件注册表：SQLite 持久化插件清单与元数据
//!
//! 存储位置：<data_root>/toolbox.db，表 plugins。
//! manifest 原文整体存储（manifest_json），后续执行器/管理器可反序列化使用。

use rusqlite::{params, Connection, Result as SqlResult};
use serde::Serialize;
use std::fmt;
use std::fs;
use std::path::Path;

/// 注册表中的插件条目（前端 DTO 也由此转换，字段为 camelCase）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub plugin_type: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub group: Option<String>,
    pub installed_at: String,
    pub enabled: bool,
    /// 用户安装时授予的权限快照（manifest.permissions 的子集）
    pub granted_permissions: Vec<String>,
    /// manifest.json 原文（JSON 字符串）
    pub manifest_json: String,
    /// 安装目录绝对路径
    pub root: String,
    /// 随工具箱自启动（启动时自动唤起）
    #[serde(default)]
    pub auto_start: bool,
    /// 关闭插件窗口时自动结束其进程
    #[serde(default)]
    pub exit_on_close: bool,
}

#[derive(Debug)]
pub enum RegistryError {
    Io(std::io::Error),
    Sql(rusqlite::Error),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::Io(e) => write!(f, "注册表 IO 错误：{e}"),
            RegistryError::Sql(e) => write!(f, "注册表数据库错误：{e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

impl From<std::io::Error> for RegistryError {
    fn from(e: std::io::Error) -> Self {
        RegistryError::Io(e)
    }
}

impl From<rusqlite::Error> for RegistryError {
    fn from(e: rusqlite::Error) -> Self {
        RegistryError::Sql(e)
    }
}

/// 打开（必要时创建）注册表数据库
pub fn open(data_root: &Path) -> Result<Connection, RegistryError> {
    fs::create_dir_all(data_root)?;
    let conn = Connection::open(data_root.join("toolbox.db"))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugins (
            id           TEXT PRIMARY KEY,
            name         TEXT NOT NULL,
            version      TEXT NOT NULL,
            type         TEXT NOT NULL,
            description  TEXT,
            category     TEXT,
            \"group\"     TEXT,
            installed_at TEXT NOT NULL,
            enabled      INTEGER NOT NULL DEFAULT 1,
            granted_permissions TEXT NOT NULL DEFAULT '[]',
            manifest_json TEXT NOT NULL,
            root         TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS shortcuts (
            plugin_id  TEXT NOT NULL,
            action_id  TEXT NOT NULL,
            key        TEXT NOT NULL,
            PRIMARY KEY (plugin_id, action_id)
        );
        CREATE TABLE IF NOT EXISTS app_shortcuts (
            path TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            key  TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS settings (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )?;
    migrate(&conn)?;
    Ok(conn)
}

/// 快捷键绑定条目
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutBinding {
    pub plugin_id: String,
    pub action_id: String,
    pub key: String,
}

/// 读取某插件的全部快捷键绑定
pub fn list_shortcuts(conn: &Connection, plugin_id: &str) -> Result<Vec<ShortcutBinding>, RegistryError> {
    let mut stmt = conn.prepare(
        "SELECT plugin_id, action_id, key FROM shortcuts WHERE plugin_id = ?1",
    )?;
    let rows = stmt.query_map([plugin_id], |row| {
        Ok(ShortcutBinding {
            plugin_id: row.get(0)?,
            action_id: row.get(1)?,
            key: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<SqlResult<Vec<_>>>()?)
}

/// 设置快捷键绑定（INSERT OR REPLACE）
pub fn set_shortcut(conn: &Connection, plugin_id: &str, action_id: &str, key: &str) -> Result<(), RegistryError> {
    conn.execute(
        "INSERT OR REPLACE INTO shortcuts (plugin_id, action_id, key) VALUES (?1, ?2, ?3)",
        params![plugin_id, action_id, key],
    )?;
    Ok(())
}

/// 删除快捷键绑定
pub fn delete_shortcut(conn: &Connection, plugin_id: &str, action_id: &str) -> Result<(), RegistryError> {
    conn.execute(
        "DELETE FROM shortcuts WHERE plugin_id = ?1 AND action_id = ?2",
        params![plugin_id, action_id],
    )?;
    Ok(())
}

/// 读取全部快捷键绑定
#[allow(dead_code)] // 预留管理界面使用
pub fn all_shortcuts(conn: &Connection) -> Result<Vec<ShortcutBinding>, RegistryError> {
    let mut stmt = conn.prepare("SELECT plugin_id, action_id, key FROM shortcuts")?;
    let rows = stmt.query_map([], |row| {
        Ok(ShortcutBinding {
            plugin_id: row.get(0)?,
            action_id: row.get(1)?,
            key: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<SqlResult<Vec<_>>>()?)
}

/// 老库迁移：补齐历史版本缺失的列
fn migrate(conn: &Connection) -> Result<(), RegistryError> {
    let has_granted: bool = {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('plugins') WHERE name = 'granted_permissions'",
            [],
            |r| r.get(0),
        )?;
        count > 0
    };
    if !has_granted {
        conn.execute_batch("ALTER TABLE plugins ADD COLUMN granted_permissions TEXT NOT NULL DEFAULT '[]'")?;
    }
    let has_auto_start: bool = {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('plugins') WHERE name = 'auto_start'",
            [],
            |r| r.get(0),
        )?;
        count > 0
    };
    if !has_auto_start {
        conn.execute_batch("ALTER TABLE plugins ADD COLUMN auto_start INTEGER NOT NULL DEFAULT 0")?;
    }
    let has_exit_on_close: bool = {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('plugins') WHERE name = 'exit_on_close'",
            [],
            |r| r.get(0),
        )?;
        count > 0
    };
    if !has_exit_on_close {
        conn.execute_batch("ALTER TABLE plugins ADD COLUMN exit_on_close INTEGER NOT NULL DEFAULT 0")?;
    }
    let has_app_name: bool = {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('app_shortcuts') WHERE name = 'name'",
            [],
            |r| r.get(0),
        )?;
        count > 0
    };
    if !has_app_name {
        conn.execute_batch("ALTER TABLE app_shortcuts ADD COLUMN name TEXT NOT NULL DEFAULT ''")?;
    }
    Ok(())
}

/// 权限快照序列化：JSON 数组字符串
fn perms_to_json(perms: &[String]) -> String {
    serde_json::to_string(perms).unwrap_or_else(|_| "[]".into())
}

/// 权限快照反序列化（容错：解析失败视为空）
fn json_to_perms(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

pub fn insert(conn: &Connection, p: &StoredPlugin) -> Result<(), RegistryError> {
    conn.execute(
        "INSERT OR REPLACE INTO plugins (id, name, version, type, description, category, \"group\", installed_at, enabled, granted_permissions, manifest_json, root, auto_start, exit_on_close)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            p.id,
            p.name,
            p.version,
            p.plugin_type,
            p.description,
            p.category,
            p.group,
            p.installed_at,
            p.enabled as i32,
            perms_to_json(&p.granted_permissions),
            p.manifest_json,
            p.root,
            p.auto_start as i32,
            p.exit_on_close as i32,
        ],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<StoredPlugin>, RegistryError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, version, type, description, category, \"group\", installed_at, enabled, granted_permissions, manifest_json, root, auto_start, exit_on_close
         FROM plugins WHERE id = ?1",
    )?;
    let mut rows = stmt.query_map([id], row_to_plugin)?;
    Ok(rows.next().transpose()?)
}

pub fn list(conn: &Connection) -> Result<Vec<StoredPlugin>, RegistryError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, version, type, description, category, \"group\", installed_at, enabled, granted_permissions, manifest_json, root, auto_start, exit_on_close
         FROM plugins ORDER BY installed_at",
    )?;
    let rows = stmt.query_map([], row_to_plugin)?;
    Ok(rows.collect::<SqlResult<Vec<_>>>()?)
}

pub fn remove(conn: &Connection, id: &str) -> Result<(), RegistryError> {
    conn.execute("DELETE FROM plugins WHERE id = ?1", [id])?;
    Ok(())
}

pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> Result<(), RegistryError> {
    conn.execute("UPDATE plugins SET enabled = ?1 WHERE id = ?2", params![enabled as i32, id])?;
    Ok(())
}

/// 更新插件分组（导入时手动分组 / 行业工具包分组预设）
pub fn set_group(conn: &Connection, id: &str, group: Option<&str>) -> Result<(), RegistryError> {
    conn.execute(
        "UPDATE plugins SET \"group\" = ?1 WHERE id = ?2",
        params![group, id],
    )?;
    Ok(())
}

/// 更新插件运行模式：随工具箱自启动 / 关闭窗口自动结束
pub fn set_run_mode(
    conn: &Connection,
    id: &str,
    auto_start: bool,
    exit_on_close: bool,
) -> Result<(), RegistryError> {
    conn.execute(
        "UPDATE plugins SET auto_start = ?1, exit_on_close = ?2 WHERE id = ?3",
        params![auto_start as i32, exit_on_close as i32, id],
    )?;
    Ok(())
}

/// 全部自启动插件（宿主启动时自动唤起）
pub fn list_auto_start(conn: &Connection) -> Result<Vec<StoredPlugin>, RegistryError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, version, type, description, category, \"group\", installed_at, enabled, granted_permissions, manifest_json, root, auto_start, exit_on_close
         FROM plugins WHERE auto_start = 1 AND enabled = 1",
    )?;
    let rows = stmt.query_map([], row_to_plugin)?;
    Ok(rows.collect::<SqlResult<Vec<_>>>()?)
}

// ---------- 应用启动快捷键（内置应用搜索插件） ----------

/// 应用启动器绑定条目
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppShortcut {
    pub name: String,
    pub path: String,
    pub key: String,
}

pub fn set_app_shortcut(conn: &Connection, name: &str, path: &str, key: &str) -> Result<(), RegistryError> {
    conn.execute(
        "INSERT OR REPLACE INTO app_shortcuts (path, name, key) VALUES (?1, ?2, ?3)",
        params![path, name, key],
    )?;
    Ok(())
}

pub fn delete_app_shortcut(conn: &Connection, path: &str) -> Result<(), RegistryError> {
    conn.execute("DELETE FROM app_shortcuts WHERE path = ?1", [path])?;
    Ok(())
}

pub fn all_app_shortcuts(conn: &Connection) -> Result<Vec<AppShortcut>, RegistryError> {
    let mut stmt = conn.prepare("SELECT path, name, key FROM app_shortcuts")?;
    let rows = stmt.query_map([], |row| {
        Ok(AppShortcut {
            path: row.get(0)?,
            name: row.get(1)?,
            key: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<SqlResult<Vec<_>>>()?)
}

// ---------- 宿主设置键值表（通用开关，如静默启动） ----------

/// 读取设置值（不存在返回 None）
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, RegistryError> {
    let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
    let mut rows = stmt.query_map([key], |row| row.get::<_, String>(0))?;
    Ok(rows.next().transpose()?)
}

/// 写入设置值（INSERT OR REPLACE）
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), RegistryError> {
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

fn row_to_plugin(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredPlugin> {
    Ok(StoredPlugin {
        id: row.get(0)?,
        name: row.get(1)?,
        version: row.get(2)?,
        plugin_type: row.get(3)?,
        description: row.get(4)?,
        category: row.get(5)?,
        group: row.get(6)?,
        installed_at: row.get(7)?,
        enabled: row.get::<_, i32>(8)? != 0,
        granted_permissions: json_to_perms(&row.get::<_, String>(9)?),
        manifest_json: row.get(10)?,
        root: row.get(11)?,
        auto_start: row.get::<_, i32>(12)? != 0,
        exit_on_close: row.get::<_, i32>(13)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plugin() -> StoredPlugin {
        StoredPlugin {
            id: "com.example.demo".into(),
            name: "示例".into(),
            version: "1.0.0".into(),
            plugin_type: "shortcut".into(),
            description: Some("desc".into()),
            category: Some("productivity".into()),
            group: None,
            installed_at: "1700000000".into(),
            enabled: true,
            granted_permissions: vec!["shell:launch".into()],
            manifest_json: "{}".into(),
            root: "C:/plugins/demo".into(),
            auto_start: false,
            exit_on_close: false,
        }
    }

    #[test]
    fn insert_get_list_remove_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(dir.path()).unwrap();

        insert(&conn, &sample_plugin()).unwrap();
        let got = get(&conn, "com.example.demo").unwrap().expect("应能查到");
        assert_eq!(got.name, "示例");
        assert!(got.enabled);

        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 1);

        remove(&conn, "com.example.demo").unwrap();
        assert!(get(&conn, "com.example.demo").unwrap().is_none());
    }

    #[test]
    fn set_enabled_works() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(dir.path()).unwrap();
        insert(&conn, &sample_plugin()).unwrap();
        set_enabled(&conn, "com.example.demo", false).unwrap();
        let got = get(&conn, "com.example.demo").unwrap().unwrap();
        assert!(!got.enabled);
    }

    #[test]
    fn set_run_mode_and_list_auto_start() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(dir.path()).unwrap();
        insert(&conn, &sample_plugin()).unwrap();

        // 默认不自启动
        assert!(list_auto_start(&conn).unwrap().is_empty());

        // 开启自启动 → list_auto_start 应返回该插件
        set_run_mode(&conn, "com.example.demo", true, true).unwrap();
        let auto = list_auto_start(&conn).unwrap();
        assert_eq!(auto.len(), 1);
        assert_eq!(auto[0].id, "com.example.demo");
        assert!(auto[0].exit_on_close);

        // 关闭自启动 → 列表为空
        set_run_mode(&conn, "com.example.demo", false, true).unwrap();
        assert!(list_auto_start(&conn).unwrap().is_empty());
    }

    #[test]
    fn disabled_plugin_not_in_auto_start() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(dir.path()).unwrap();
        insert(&conn, &sample_plugin()).unwrap();
        set_run_mode(&conn, "com.example.demo", true, false).unwrap();
        set_enabled(&conn, "com.example.demo", false).unwrap();
        assert!(list_auto_start(&conn).unwrap().is_empty());
    }

    #[test]
    fn settings_key_value_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(dir.path()).unwrap();

        // 不存在 → None
        assert!(get_setting(&conn, "silent_start").unwrap().is_none());

        // 写入 → 读取
        set_setting(&conn, "silent_start", "1").unwrap();
        assert_eq!(get_setting(&conn, "silent_start").unwrap().as_deref(), Some("1"));

        // 覆盖 → 新值
        set_setting(&conn, "silent_start", "0").unwrap();
        assert_eq!(get_setting(&conn, "silent_start").unwrap().as_deref(), Some("0"));
    }
}
