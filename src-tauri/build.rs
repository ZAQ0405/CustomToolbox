//! 构建脚本：tauri-build + comctl32 v6 激活清单（统一由链接器注入）
//!
//! 问题背景：tauri / wry / muda 在 Windows 上静态导入 comctl32 v6 专属入口点
//! （TaskDialogIndirect、SetWindowSubclass、DefSubclassProc、RemoveWindowSubclass），
//! 而 System32 的 comctl32.dll 是 v5.82（v6 只在 WinSxS，必须由应用清单激活）。
//! cargo test 生成的测试二进制没有清单 → 加载即 0xc0000139。
//!
//! 解法：禁用 winres 的清单嵌入（其默认清单 = common-controls v6 依赖，与下方
//! 一致），改为 /MANIFESTINPUT 统一合并进所有链接产物（bin + test）。
//! 单一清单源，无重复资源（CVT1100）。

use std::path::{Component, PathBuf};
use tauri_build::{Attributes, WindowsAttributes};

fn main() {
    // OUT_DIR 由 cargo 注入（绝对构建目录）。路径安全闭环：
    // canonicalize 规范化 → 组件校验（无父目录引用）→ starts_with 限制在 OUT_DIR 内。
    let out_dir_raw = std::env::var("OUT_DIR").expect("OUT_DIR 应存在");
    let out_dir = std::fs::canonicalize(&out_dir_raw).expect("OUT_DIR 规范化失败");

    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*" />
    </dependentAssembly>
  </dependency>
</assembly>
"#;

    let manifest_path: PathBuf = out_dir.join("app.manifest");
    // 校验：绝对路径、无父目录引用、且必须位于规范化后的 OUT_DIR 内
    if !manifest_path.is_absolute()
        || manifest_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        || !manifest_path.starts_with(&out_dir)
    {
        panic!("清单路径必须为 OUT_DIR 内的绝对路径，且禁止父目录引用");
    }
    std::fs::write(&manifest_path, manifest).expect("写入应用清单失败");
    // 写后复核：解析到的真实路径仍在 OUT_DIR 内
    let resolved = std::fs::canonicalize(&manifest_path).expect("清单文件规范化失败");
    if !resolved.starts_with(&out_dir) {
        panic!("清单文件必须位于 OUT_DIR 内");
    }

    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", resolved.display());
    println!("cargo:rerun-if-changed=build.rs");

    // 禁用 winres 清单嵌入（避免与链接器清单重复资源），其余（图标/版本信息）保留
    tauri_build::try_build(
        Attributes::new().windows_attributes(WindowsAttributes::new_without_app_manifest()),
    )
    .expect("tauri-build 失败");
}
