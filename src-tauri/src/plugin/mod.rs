//! 插件体系核心模块
//!
//! - manifest: manifest.json 解析与严格校验（M1 任务 2）
//! - registry: SQLite 插件清单存储（M1 任务 3）
//! - installer: 安装流水线（M1 任务 3）
//! - executor: shortcut 动作执行（M1 任务 4）
//! - webhost: Web 插件运行时（M2-1）
//! - download: 插件包 URL 下载（M2-2）
//! - native_host: Native 插件运行时（M3-1）

pub mod download;
pub mod desktop;
pub mod executor;
pub mod installer;
pub mod manifest;
pub mod native_host;
// pub mod recorder; // BISECT-TMP-3
pub mod registry;
pub mod savefile;
pub mod screenshot;
pub mod shortcuts;
pub mod webhost;
pub mod apps;
