use dir_lens::model::{Error, Result};
use std::{ffi::c_void, io::Write, num::NonZeroU16, time::Duration};
use windows::{
    Win32::Networking::WinInet::*,
    core::{HSTRING, PCWSTR, w},
};

pub type Proxy = Option<NonZeroU16>;

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            Err(network(windows::core::Error::from_thread()))
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = InternetCloseHandle(self.0);
        }
    }
}

fn network(e: windows::core::Error) -> Error {
    let code = match e.code().0 as u32 & 0xffff {
        ERROR_INTERNET_TIMEOUT
        | ERROR_INTERNET_NAME_NOT_RESOLVED
        | ERROR_INTERNET_CANNOT_CONNECT
        | ERROR_INTERNET_CONNECTION_ABORTED
        | ERROR_INTERNET_CONNECTION_RESET
        | ERROR_INTERNET_FORCE_RETRY
        | ERROR_INTERNET_PROXY_SERVER_UNREACHABLE
        | ERROR_HTTP_INVALID_SERVER_RESPONSE => "transient",
        _ => "download",
    };
    Error::new(code, format!("下载失败，请检查网络及代理设置。{e}"))
}

pub fn retry<T>(mut request: impl FnMut() -> Result<T>, waiting: impl Fn(u64)) -> Result<T> {
    for seconds in [2, 4, 8, 16] {
        match request() {
            Err(e) if e.code == "transient" => {
                waiting(seconds);
                std::thread::sleep(Duration::from_secs(seconds));
            }
            result => return result,
        }
    }
    request()
}

pub struct Response {
    req: Handle,
    _session: Handle,
    pub status: u32,
}

impl Response {
    pub fn open(url: &str, proxy: Proxy, offset: usize) -> Result<Self> {
        let addr = proxy.map(|port| HSTRING::from(format!("127.0.0.1:{port}")));
        let (mode, server) = match &addr {
            Some(s) => (INTERNET_OPEN_TYPE_PROXY, PCWSTR(s.as_ptr())),
            // 桌面下载使用当前用户的 Windows 网络设置，包括手动代理和 PAC。
            None => (INTERNET_OPEN_TYPE_PRECONFIG, PCWSTR::null()),
        };
        let mut headers = "Accept-Encoding: identity\r\n".to_owned();
        if offset > 0 {
            headers.push_str(&format!("Range: bytes={offset}-\r\n"));
        }
        let headers: Vec<_> = headers.encode_utf16().collect();
        unsafe {
            let session = Handle::new(InternetOpenW(
                w!("DirLens"),
                mode.0,
                server,
                PCWSTR::null(),
                0,
            ))?;
            // 慢速连接只要仍在传输，就不因总耗时过长而中断。
            let timeout = 30_000u32;
            for option in [
                INTERNET_OPTION_CONNECT_TIMEOUT,
                INTERNET_OPTION_RECEIVE_TIMEOUT,
            ] {
                InternetSetOptionW(
                    Some(session.0),
                    option,
                    Some((&raw const timeout).cast()),
                    size_of::<u32>() as u32,
                )
                .map_err(network)?;
            }
            let req = Handle::new(InternetOpenUrlW(
                session.0,
                &HSTRING::from(url),
                Some(&headers),
                INTERNET_FLAG_RELOAD
                    | INTERNET_FLAG_NO_CACHE_WRITE
                    | INTERNET_FLAG_NO_COOKIES
                    | INTERNET_FLAG_NO_AUTH
                    | INTERNET_FLAG_NO_UI,
                None,
            ))?;
            let mut status = 0u32;
            let mut len = size_of::<u32>() as u32;
            HttpQueryInfoW(
                req.0,
                HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
                Some((&raw mut status).cast()),
                &mut len,
                None,
            )
            .map_err(network)?;
            let response = Self {
                req,
                _session: session,
                status,
            };
            if status == 200 || (offset > 0 && matches!(status, 206 | 416)) {
                return Ok(response);
            }
            let temporary = matches!(status, 408 | 429 | 500 | 502 | 503 | 504);
            // 服务端要求长时间等待时交还控制权，避免提前重试或长时间锁住设置。
            let later = response
                .header(HTTP_QUERY_RETRY_AFTER)
                .is_some_and(|s| !matches!(s.parse::<u64>(), Ok(0..=2)));
            Err(Error::new(
                if temporary && !later {
                    "transient"
                } else {
                    "download"
                },
                format!("服务器请求失败（HTTP {status}），请稍后重试。"),
            ))
        }
    }

    fn header(&self, name: u32) -> Option<String> {
        let mut buf = [0u16; 128];
        let mut len = size_of_val(&buf) as u32;
        unsafe {
            HttpQueryInfoW(
                self.req.0,
                name,
                Some(buf.as_mut_ptr().cast()),
                &mut len,
                None,
            )
            .ok()?;
        }
        String::from_utf16(&buf[..len as usize / 2]).ok()
    }

    pub fn matches_range(&self, start: usize, size: usize) -> bool {
        self.status == 206
            && self.header(HTTP_QUERY_CONTENT_RANGE).is_some_and(|s| {
                s.eq_ignore_ascii_case(&format!("bytes {start}-{}/{size}", size - 1))
            })
    }

    pub fn copy(
        &self,
        out: &mut impl Write,
        start: usize,
        limit: usize,
        progress: impl Fn(u8),
    ) -> Result<usize> {
        let length = self
            .header(HTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.parse::<usize>().ok());
        let mut chunk = [0u8; 16384];
        let mut count = start;
        let mut percent = start * 100 / limit;
        loop {
            let mut read = 0;
            unsafe {
                InternetReadFile(
                    self.req.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                )
                .map_err(network)?;
            }
            if read == 0 {
                if length.is_some_and(|len| count - start < len) {
                    return Err(Error::new("transient", "下载中断，请重试。"));
                }
                return Ok(count);
            }
            count += read as usize;
            if count > limit {
                return Err(Error::new("download", "响应超出大小限制"));
            }
            out.write_all(&chunk[..read as usize])?;
            let next = count * 100 / limit;
            if next != percent {
                percent = next;
                progress(next as u8);
            }
        }
    }
}

pub fn download(url: &str, limit: usize, proxy: Proxy, progress: impl Fn(u8)) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(limit.min(1 << 20));
    Response::open(url, proxy, 0)?.copy(&mut bytes, 0, limit, progress)?;
    Ok(bytes)
}
