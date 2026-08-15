//! 录屏引擎（screen:record 权限）
//!
//! 架构：web 插件 UI → 桥 API → 宿主以 CreateProcessW 拉起 ffmpeg.exe 子进程，
//! gdigrab/ddagrab 采集屏幕、dshow 采集摄像头/麦克风/立体声混音、libx264/AAC
//! 编码合成 MP4；停止 = 向子进程 stdin 写 'q' 优雅收尾（正确写入 moov）。
//! 进程/管道 API 全部 cfg(not(test)) 隔离（沿用 0xc0000139 规避模式）。

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// 采集设备（dshow 枚举结果）
#[derive(Default, Clone, Serialize)]
pub struct Devices {
    pub cameras: Vec<String>,
    pub microphones: Vec<String>,
    /// 可作系统声音采集的设备（立体声混音/虚拟声卡等，启发式分类）
    pub system_audio: Vec<String>,
}

/// 录制状态（前端轮询计时）
#[derive(Default, Clone, Serialize)]
pub struct RecordStatus {
    pub running: bool,
    pub seconds: u64,
    pub output: String,
}

/// 录制模式
#[derive(Clone)]
pub enum Mode {
    Fullscreen,
    Window { hwnd: u64, title: String },
}

/// 开始录制参数（由桥 API 从 UI 配置组装）
#[derive(Clone)]
pub struct StartSpec {
    pub mode: Mode,
    pub camera: Option<String>,
    pub mic: Option<String>,
    pub system_audio: Option<String>,
    pub output: Option<String>,
}

// ---------- 全局状态 ----------

/// HANDLE 非 Send，但句柄生命周期由本模块严格串行管理（同一时刻仅一个录制进程），
/// 跨线程仅用于排空 stderr 管道（只读），此处显式标记 Send/Sync。
#[derive(Clone, Copy)]
struct SafeHandle(pub windows::Win32::Foundation::HANDLE);
unsafe impl Send for SafeHandle {}
unsafe impl Sync for SafeHandle {}

impl SafeHandle {
    fn get(&self) -> windows::Win32::Foundation::HANDLE {
        self.0
    }
}

struct Running {
    process: SafeHandle,
    stdin: SafeHandle,
    output: String,
    started: Instant,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static SELECTED_WINDOW: Mutex<Option<(u64, String)>> = Mutex::new(None);
static DEVICES_CACHE: Mutex<Option<(String, Devices)>> = Mutex::new(None);

/// 抗毒化取锁（录制过程不允许被 panic 卡死）
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 暂存「覆盖层点选的窗口」；index.html 读取（记录选择结果）
pub fn select_window(hwnd: u64, title: &str) {
    *lock(&SELECTED_WINDOW) = Some((hwnd, title.to_string()));
}

/// 读取最近一次点选的窗口
pub fn selected_window() -> Option<(u64, String)> {
    lock(&SELECTED_WINDOW).clone()
}

/// 当前录制状态
pub fn status() -> RecordStatus {
    let g = lock(&RUNNING);
    match g.as_ref() {
        Some(r) => RecordStatus {
            running: true,
            seconds: r.started.elapsed().as_secs(),
            output: r.output.clone(),
        },
        None => RecordStatus::default(),
    }
}

#[cfg(not(test))]
mod imp {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, SetHandleInformation, WAIT_OBJECT_0, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT,
    };
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
    use windows::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
    use windows::Win32::System::Threading::{
        CreateProcessW, TerminateProcess, WaitForSingleObject, STARTF_USESTDHANDLES,
        STARTUPINFOW, PROCESS_INFORMATION,
    };

    struct Spawned {
        process: HANDLE,
        stdin_write: HANDLE,
        stdout_read: HANDLE,
    }

    /// 参数 → 命令行片段（含空格/引号时加引号，防拼接注入）
    fn quote_arg(s: &str) -> String {
        if s.is_empty() {
            return "\"\"".to_string();
        }
        if s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./\\:=".contains(&b)) {
            s.to_string()
        } else {
            format!("\"{}\"", s.replace('"', "\\\""))
        }
    }

    /// CreateProcessW 创建进程 + 匿名管道（stdin 可写、stdout/stderr 合并到读端）
    fn spawn_with_pipes(exe: &Path, args: &[&str]) -> Result<Spawned, String> {
        unsafe {
            let mut in_read = HANDLE::default();
            let mut in_write = HANDLE::default();
            let mut out_read = HANDLE::default();
            let mut out_write = HANDLE::default();
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: std::ptr::null_mut(),
                bInheritHandle: true.into(),
            };
            CreatePipe(&mut in_read as *mut _, &mut in_write as *mut _, Some(&sa), 0)
                .map_err(|e| e.to_string())?;
            CreatePipe(&mut out_read as *mut _, &mut out_write as *mut _, Some(&sa), 0)
                .map_err(|e| e.to_string())?;
            SetHandleInformation(in_write, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                .map_err(|e| e.to_string())?;
            SetHandleInformation(out_read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                .map_err(|e| e.to_string())?;

            let wide_exe: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut cmdline = format!("\"{}\"", exe.display());
            for a in args {
                cmdline.push(' ');
                cmdline.push_str(&quote_arg(a));
            }
            let wide_cmd: Vec<u16> = cmdline.encode_utf16().collect();

            let si = STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                hStdInput: in_read,
                hStdOutput: out_write,
                hStdError: out_write,
                dwFlags: STARTF_USESTDHANDLES,
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            let r = CreateProcessW(
                PCWSTR(wide_exe.as_ptr()),
                Some(PWSTR(wide_cmd.as_ptr() as *mut u16)),
                None,
                None,
                true,
                Default::default(),
                None,
                PCWSTR::null(),
                &si,
                &mut pi,
            );
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(out_write);
            if let Err(e) = r {
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
                return Err(format!("CreateProcessW 失败：{e}"));
            }
            let _ = CloseHandle(pi.hThread);
            Ok(Spawned {
                process: pi.hProcess,
                stdin_write: in_write,
                stdout_read: out_read,
            })
        }
    }

    /// 跑一条命令并读回全部输出（stdout+stderr），等待进程退出
    fn run_and_read(exe: &Path, args: &[&str]) -> Result<String, String> {
        let s = spawn_with_pipes(exe, args)?;
        unsafe {
            let _ = CloseHandle(s.stdin_write); // 列表命令无需写 stdin
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            loop {
                let st = WaitForSingleObject(s.process, 100);
                // 排空当前可用数据
                loop {
                    let mut avail: u32 = 0;
                    let r = PeekNamedPipe(s.stdout_read, None, 0, None, Some(&mut avail), None);
                    if r.is_err() || avail == 0 {
                        break;
                    }
                    let to_read = (avail as usize).min(tmp.len()) as u32;
                    let mut read: u32 = 0;
                    let r2 = ReadFile(
                        s.stdout_read,
                        Some(&mut tmp[..to_read as usize]),
                        Some(&mut read),
                        None,
                    );
                    if r2.is_err() {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..read as usize]);
                }
                if st == WAIT_OBJECT_0 {
                    break;
                }
            }
            let _ = CloseHandle(s.process);
            let _ = CloseHandle(s.stdout_read);
            Ok(String::from_utf8_lossy(&buf).into_owned())
        }
    }

    /// 排空管道直到关闭（录制进程 stderr 若不排空，写满会阻塞 ffmpeg）
    fn drain_until_closed(h: HANDLE) {
        unsafe {
            let mut tmp = [0u8; 8192];
            loop {
                let mut avail: u32 = 0;
                let r = PeekNamedPipe(h, None, 0, None, Some(&mut avail), None);
                if r.is_err() {
                    break;
                }
                if avail == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                }
                let to_read = (avail as usize).min(tmp.len()) as u32;
                let mut read: u32 = 0;
                if ReadFile(h, Some(&mut tmp[..to_read as usize]), Some(&mut read), None).is_err() {
                    break;
                }
            }
        }
    }

    /// 枚举 dshow 设备（结果缓存，同一 ffmpeg 路径只枚举一次）
    pub fn list_devices(ffmpeg: &Path) -> Result<Devices, String> {
        let key = ffmpeg.display().to_string();
        if let Some((k, d)) = lock(&DEVICES_CACHE).as_ref() {
            if k == &key {
                return Ok(d.clone());
            }
        }
        let out = run_and_read(
            ffmpeg,
            &["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"],
        )?;
        let mut d = Devices::default();
        for line in out.lines() {
            // 形如: [dshow @ 0000021c] "Integrated Camera" (video)
            let Some(q) = line.find('"') else { continue };
            let rest = &line[q + 1..];
            let Some(e) = rest.find('"') else { continue };
            let name = rest[..e].to_string();
            if name.trim().is_empty() {
                continue;
            }
            if line.contains("(video)") {
                d.cameras.push(name);
            } else if line.contains("(audio)") {
                let low = name.to_lowercase();
                if low.contains("麦克风") || low.contains("microphone") || low.contains("mic")
                    || low.contains("麦克风阵列")
                {
                    d.microphones.push(name);
                } else {
                    // 立体声混音 / 虚拟声卡 / 线路输入等 → 系统声音候选
                    d.system_audio.push(name);
                }
            }
        }
        *lock(&DEVICES_CACHE) = Some((key, d.clone()));
        Ok(d)
    }

    /// 默认输出目录：%USERPROFILE%\Videos\Toolbox录屏\rec_时间戳.mp4（UTC 时间戳保证唯一）
    fn default_output() -> String {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
        let dir = PathBuf::from(home).join("Videos").join("Toolbox录屏");
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let ts = format!("{secs}");
        dir.join(format!("rec_{ts}.mp4")).display().to_string()
    }

    /// 实际屏幕捕获方式（窗口模式含降级链：DDA → gdigrab title）
    enum CaptureMode {
        Fullscreen,
        DdaWindow { hwnd: u64 },
        GdigrabTitle { title: String },
    }

    /// 组装 ffmpeg 参数（屏幕 + 摄像头画中画 + 麦克风/系统声音混音 + 编码）
    fn build_args(mode: &CaptureMode, spec: &StartSpec, output: &str) -> Vec<String> {
        let mut args = vec![
            "-hide_banner".to_string(),
            "-y".to_string(),
            "-loglevel".to_string(),
            "warning".to_string(),
        ];
        // 1. 屏幕输入（输入 0）
        match mode {
            CaptureMode::Fullscreen => {
                args.extend(["-f", "gdigrab", "-framerate", "30", "-i", "desktop"].map(String::from));
            }
            CaptureMode::DdaWindow { hwnd } => {
                // DDA 窗口捕获：被遮挡也能录、跟随窗口；启动即失败由 start 降级
                args.extend(
                    [
                        "-f", "ddagrab", "-capture", "window", "-hwnd", &format!("0x{hwnd:x}"),
                        "-i", "desktop",
                    ]
                    .map(String::from),
                );
            }
            CaptureMode::GdigrabTitle { title } => {
                args.extend(
                    ["-f", "gdigrab", "-framerate", "30", "-i", &format!("title={title}")]
                        .map(String::from),
                );
            }
        }
        // 2. 摄像头（输入 1..n，画中画）
        let mut idx = 1usize;
        let cam_idx = spec.camera.as_ref().map(|cam| {
            args.extend(["-f", "dshow", "-i", &format!("video={cam}")].map(String::from));
            let i = idx;
            idx += 1;
            i
        });
        let mic_idx = spec.mic.as_ref().map(|m| {
            args.extend(["-f", "dshow", "-i", &format!("audio={m}")].map(String::from));
            let i = idx;
            idx += 1;
            i
        });
        let sys_idx = spec.system_audio.as_ref().map(|m| {
            args.extend(["-f", "dshow", "-i", &format!("audio={m}")].map(String::from));
            let i = idx;
            idx += 1;
            i
        });

        let mut fc: Vec<String> = Vec::new();
        let mut maps: Vec<String> = Vec::new();

        // 3. 视频输出映射（摄像头 → overlay 右上角画中画）
        if let Some(ci) = cam_idx {
            fc.push(format!(
                "[{ci}:v]scale=320:-2:force_original_aspect_ratio=decrease,format=yuva420p[pip0]"
            ));
            fc.push(
                "[0:v][pip0]overlay=x=main_w-overlay_w-24:y=24:format=auto[vout]".to_string(),
            );
            maps.extend(["-map".to_string(), "[vout]".to_string()]);
        } else {
            maps.extend(["-map".to_string(), "0:v".to_string()]);
        }

        // 4. 音频映射（麦克风 + 系统声音 → amix 混音）
        match (mic_idx, sys_idx) {
            (Some(m), Some(s)) => {
                fc.push(format!("[{m}:a]aresample=48000[a2]"));
                fc.push(format!("[{s}:a]aresample=48000[a3]"));
                fc.push(
                    "[a2][a3]amix=inputs=2:duration=longest:dropout_transition=3[aout]".to_string(),
                );
                maps.extend(["-map".to_string(), "[aout]".to_string()]);
            }
            (Some(m), None) => {
                maps.extend(["-map".to_string(), format!("{m}:a")]);
            }
            (None, Some(s)) => {
                maps.extend(["-map".to_string(), format!("{s}:a")]);
            }
            (None, None) => {}
        }

        if !fc.is_empty() {
            args.push("-filter_complex".to_string());
            args.push(fc.join(";"));
        }
        args.extend(maps);
        // 5. 编码
        args.extend(
            [
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
            ]
            .map(String::from),
        );
        if mic_idx.is_some() || sys_idx.is_some() {
            args.extend(["-c:a", "aac", "-b:a", "192k", "-ac", "2"].map(String::from));
        }
        args.extend(["-movflags", "+faststart"].map(String::from));
        args.push(output.to_string());
        args
    }

    /// 开始录制；窗口模式 ddagrab 启动即失败时自动降级 gdigrab title
    pub fn start(spec: StartSpec, ffmpeg: &Path) -> Result<String, String> {
        if lock(&RUNNING).is_some() {
            return Err("已在录制中".to_string());
        }
        if !ffmpeg.exists() {
            return Err(format!("未找到录屏引擎：{}", ffmpeg.display()));
        }
        let output = spec.output.clone().unwrap_or_else(default_output);
        if let Some(parent) = Path::new(&output).parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let try_spawn = |mode: &CaptureMode| -> Result<(Spawned, Vec<String>), String> {
            let args = build_args(mode, &spec, &output);
            let s = spawn_with_pipes(ffmpeg, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
            Ok((s, args))
        };

        let mode = match &spec.mode {
            Mode::Fullscreen => CaptureMode::Fullscreen,
            Mode::Window { hwnd, .. } => CaptureMode::DdaWindow { hwnd: *hwnd },
        };
        let mut s = try_spawn(&mode)?;

        // 窗口模式：ddagrab 进程 1.5s 内退出视为不支持/失败 → 降级 gdigrab title
        if let Mode::Window { title, .. } = &spec.mode {
            let dead = unsafe { WaitForSingleObject(s.0.process, 1500) == WAIT_OBJECT_0 };
            if dead {
                unsafe {
                    let _ = CloseHandle(s.0.process);
                    let _ = CloseHandle(s.0.stdin_write);
                    let _ = CloseHandle(s.0.stdout_read);
                }
                match try_spawn(&CaptureMode::GdigrabTitle { title: title.clone() }) {
                    Ok(v) => s = v,
                    Err(e) => return Err(format!("窗口捕获降级失败：{e}")),
                }
            }
        }

        // 录制进程 stderr 需持续排空，否则管道写满会阻塞 ffmpeg
        let drain_handle = SafeHandle(s.0.stdout_read);
        std::thread::spawn(move || drain_until_closed(drain_handle.get()));

        *lock(&RUNNING) = Some(Running {
            process: SafeHandle(s.0.process),
            stdin: SafeHandle(s.0.stdin_write),
            output: output.clone(),
            started: Instant::now(),
        });
        Ok(output)
    }

    /// 停止录制：stdin 写 'q' 优雅收尾（最长 8s），超时强杀
    pub fn stop() -> Result<RecordStatus, String> {
        let mut guard = lock(&RUNNING);
        let r = guard.take().ok_or_else(|| "当前没有录制".to_string())?;
        drop(guard);
        unsafe {
            let mut written: u32 = 0;
            let _ = WriteFile(r.stdin.0, Some(b"q"), Some(&mut written), None);
            let mut waited: u32 = 0;
            loop {
                let st = WaitForSingleObject(r.process.0, 500);
                if st == WAIT_OBJECT_0 {
                    break;
                }
                waited += 500;
                if waited > 8000 {
                    let _ = TerminateProcess(r.process.0, 1);
                    break;
                }
            }
            let _ = CloseHandle(r.process.0);
            let _ = CloseHandle(r.stdin.0);
        }
        Ok(RecordStatus {
            running: false,
            seconds: r.started.elapsed().as_secs(),
            output: r.output,
        })
    }
}

#[cfg(test)]
mod imp {
    use super::*;

    pub fn list_devices(_ffmpeg: &Path) -> Result<Devices, String> {
        Ok(Devices::default())
    }
    pub fn start(_spec: StartSpec, _ffmpeg: &Path) -> Result<String, String> {
        Err("test stub".to_string())
    }
    pub fn stop() -> Result<RecordStatus, String> {
        Err("test stub".to_string())
    }
}

pub use imp::*;
