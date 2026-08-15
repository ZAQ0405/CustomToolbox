//! 插件包 URL 下载（M2-2）
//!
//! 对齐需求 R3.2：粘贴插件包 URL → 下载到本地临时文件 → 复用统一安装流程。
//! 安全：仅允许 http/https；Content-Length 与流式写入双重大小限制（200MB，与解包上限一致）。

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;

/// 下载体积上限（与 installer 解压上限一致）
const MAX_DOWNLOAD_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug)]
pub enum DownloadError {
    InvalidUrl(String),
    Http(String),
    Io(io::Error),
    TooLarge(u64),
    WriteTemp { path: String, source: io::Error },
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DownloadError::InvalidUrl(u) => write!(f, "不支持的 URL：{u}（仅允许 http/https）"),
            DownloadError::Http(e) => write!(f, "下载失败：{e}"),
            DownloadError::Io(e) => write!(f, "下载 IO 错误：{e}"),
            DownloadError::TooLarge(n) => {
                write!(f, "插件包超过 200MB 上限（当前约 {}MB）", n / 1024 / 1024)
            }
            DownloadError::WriteTemp { path, source } => {
                write!(f, "写入临时文件失败：{path}（{source}）")
            }
        }
    }
}

impl std::error::Error for DownloadError {}

impl From<io::Error> for DownloadError {
    fn from(e: io::Error) -> Self {
        DownloadError::Io(e)
    }
}

/// 下载插件包到系统临时目录，返回 zip 本地路径
pub fn to_temp(url: &str) -> Result<PathBuf, DownloadError> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(DownloadError::InvalidUrl(url.to_string()));
    }

    let resp = ureq::get(url)
        .call()
        .map_err(|e| DownloadError::Http(e.to_string()))?;

    // Content-Length 预检
    if let Some(len) = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok()) {
        if len > MAX_DOWNLOAD_BYTES {
            return Err(DownloadError::TooLarge(len));
        }
    }

    // 临时文件：系统临时目录 + 随机后缀
    let tmp_path = std::env::temp_dir().join(format!(
        "customtoolbox-pkg-{}.zip",
        std::process::id()
    ));
    let mut file = fs::File::create(&tmp_path).map_err(|e| DownloadError::WriteTemp {
        path: tmp_path.display().to_string(),
        source: e,
    })?;

    // 流式写入 + 大小限制
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 8192];
    let mut total: u64 = 0;
    loop {
        let n = reader.read(&mut buf).map_err(DownloadError::Io)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_DOWNLOAD_BYTES {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(DownloadError::TooLarge(total));
        }
        file.write_all(&buf[..n]).map_err(|e| DownloadError::WriteTemp {
            path: tmp_path.display().to_string(),
            source: e,
        })?;
    }
    Ok(tmp_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_url_rejected() {
        let r = to_temp("ftp://example.com/x.zip");
        assert!(matches!(r, Err(DownloadError::InvalidUrl(_))));
        let r2 = to_temp("file:///C:/x.zip");
        assert!(matches!(r2, Err(DownloadError::InvalidUrl(_))));
    }

    #[test]
    fn downloads_http_content() {
        // 极简本地 HTTP 服务器（纯 std），serve 一段字节
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let payload = b"PK\x03\x04 fake zip body".to_vec();
        let payload_len = payload.len();
        let payload_clone = payload.clone();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::Read as _;
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_len
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&payload_clone);
            }
        });

        let url = format!("http://127.0.0.1:{port}/demo.zip");
        let path = to_temp(&url).expect("应能下载");
        assert!(path.exists());
        let data = fs::read(&path).unwrap();
        assert_eq!(data, payload);
        let _ = fs::remove_file(&path);
    }
}
