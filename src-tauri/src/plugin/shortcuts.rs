//! 快捷键导航栏系统（插件快捷键绑定 + 触发事件分发）
//!
//! - 插件 manifest 声明 shortcuts（动作 + 默认键）
//! - 绑定存 registry（用户可覆盖默认键）
//! - 全局快捷键触发 → 打开插件窗口 + 事件入队 → 插件页面轮询 events/poll 执行
//! - 插件窗口关闭语义 = 隐藏（常驻，页面存活，快捷键随时可达）

use crate::plugin::manifest::{Manifest, ShortcutDecl};
use crate::plugin::registry;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

/// 插件动作的绑定信息（前端展示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutInfo {
    pub plugin_id: String,
    pub plugin_name: String,
    pub action_id: String,
    pub label: String,
    /// 已绑定键（用户绑定优先，否则默认键）
    pub key: Option<String>,
    /// 是否为默认键（未自定义）
    pub is_default: bool,
}

/// 事件总线：宿主 → 插件窗口（快捷键触发等），插件页面轮询
pub struct EventBus {
    events: Mutex<HashMap<String, VecDeque<Value>>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self {
            events: Mutex::new(HashMap::new()),
        }
    }

    /// 推送事件到插件队列
    pub fn push(&self, plugin_id: &str, event: Value) {
        self.events
            .lock()
            .unwrap()
            .entry(plugin_id.to_string())
            .or_default()
            .push_back(event);
    }

    /// 取出插件全部待处理事件（清空队列）
    pub fn poll(&self, plugin_id: &str) -> Vec<Value> {
        self.events
            .lock()
            .unwrap()
            .remove(plugin_id)
            .map(|q| q.into_iter().collect())
            .unwrap_or_default()
    }
}

/// 收集插件的快捷键声明 + 绑定状态
pub fn collect_shortcuts(data_root: &PathBuf) -> Vec<ShortcutInfo> {
    let Ok(conn) = registry::open(data_root) else {
        return Vec::new();
    };
    let Ok(list) = registry::list(&conn) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in list {
        if !p.enabled {
            continue;
        }
        let Ok(manifest) = serde_json::from_str::<Manifest>(&p.manifest_json) else {
            continue;
        };
        if manifest.shortcuts.is_empty() {
            continue;
        }
        let bound = registry::list_shortcuts(&conn, &p.id).unwrap_or_default();
        for decl in &manifest.shortcuts {
            let user = bound.iter().find(|b| b.action_id == decl.id);
            let (key, is_default) = match user {
                Some(b) => (Some(b.key.clone()), false),
                None => (decl.default_key.clone(), true),
            };
            out.push(ShortcutInfo {
                plugin_id: p.id.clone(),
                plugin_name: p.name.clone(),
                action_id: decl.id.clone(),
                label: decl.label.clone(),
                key,
                is_default,
            });
        }
    }
    out
}

/// 单个插件的声明查询（事件处理用）
pub fn plugin_shortcut_decl(data_root: &PathBuf, plugin_id: &str, action_id: &str) -> Option<ShortcutDecl> {
    let conn = registry::open(data_root).ok()?;
    let plugin = registry::get(&conn, plugin_id).ok()??;
    let manifest: Manifest = serde_json::from_str(&plugin.manifest_json).ok()?;
    manifest
        .shortcuts
        .iter()
        .find(|s| s.id == action_id)
        .cloned()
}

/// 构造快捷键触发事件（下发插件窗口）
pub fn trigger_event(_plugin_id: &str, action_id: &str) -> Value {
    json!({
        "type": "shortcut-triggered",
        "actionId": action_id,
    })
}
