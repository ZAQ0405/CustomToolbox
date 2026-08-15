// 与 Rust 侧 serde 结构对齐的共享类型
// 来源：docs/02-插件规范草案.md §3 manifest 公共字段

/** 插件包安装后的落盘元数据（registry 条目，对应 Rust StoredPlugin camelCase 序列化） */
export interface PluginEntry {
  id: string;
  name: string;
  version: string;
  pluginType: string;
  description?: string;
  category?: string;
  group?: string;
  installedAt: string;
  enabled: boolean;
  grantedPermissions: string[];
  autoStart: boolean;
  exitOnClose: boolean;
  /** shortcut 专用：单击执行动作 0、双击执行动作 1 */
  doubleClickLaunch: boolean;
}

/** 安装命令返回（Rust InstallResultDto） */
export interface InstallResultDto {
  plugin: PluginEntry;
  action: "installed" | "already-current";
}

/** 安装前包摘要（Rust installer::PackageInfo camelCase） */
export interface PackageInspectDto {
  id: string;
  name: string;
  version: string;
  pluginType: string;
  description?: string;
  permissions: string[];
  packDependencies?: PackDepInfo[];
}

export interface PackDepInfo {
  id: string;
  url?: string;
  path?: string;
}

/** pack 安装结果（Rust PackInstallResultDto） */
export interface PackInstallResultDto {
  installed: PluginEntry[];
  failed: { id: string; error: string }[];
}

/** 主题信息（Rust ThemeInfo camelCase） */
export interface ThemeInfo {
  id: string;
  name: string;
  wallpaperUrl?: string;
  colors?: {
    accent?: string;
    bg?: string;
    bgPanel?: string;
    text?: string;
    textSecondary?: string;
  };
}

/** 权限中文解释（对齐插件规范草案 §5 权限清单） */
export const PERMISSION_LABELS: Record<string, string> = {
  "clipboard:read": "读取剪贴板内容",
  "clipboard:write": "写入剪贴板",
  notification: "发送系统通知",
  "net:fetch": "访问网络（发起 HTTP 请求）",
  "shell:open": "用系统默认方式打开文件/网址",
  "shell:launch": "启动外部程序（exe/脚本）",
  "fs:user": "读写你通过文件选择器授权的文件",
  "fs:userdata": "读写插件自身的数据目录",
  "screen:capture": "屏幕截图",
  "desktop:control": "操作桌面（图标排列/分区）",
  "registry:read": "读取系统注册表",
  autostart: "随工具箱开机自启（后台常驻）",
};

export function permissionLabel(p: string): string {
  return PERMISSION_LABELS[p] ?? p;
}
