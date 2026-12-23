use dir_lens::model::{Error, Result};
use std::{
    ffi::c_void,
    time::{Duration, Instant},
};
use windows::{
    Win32::Networking::WinInet::*,
    core::{HSTRING, PCWSTR, w},
};
struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() {
            Err(windows::core::Error::from_thread())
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

pub fn download(url: &str, limit: usize, progress: impl Fn(u8)) -> Result<Vec<u8>> {
    let start = Instant::now();
    let mut bytes = Vec::with_capacity(limit.min(1 << 20));
    let mut percent = 0;
    let http = |e| Error::new("download", format!("下载失败，请检查网络后重试。{e}"));
    unsafe {
        // 桌面下载使用当前用户的 Windows 网络设置，包括手动代理和 PAC。
        let session = Handle::new(InternetOpenW(
            w!("DirLens"),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))
        .map_err(http)?;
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
            .map_err(http)?;
        }
        let url = HSTRING::from(url);
        let req = Handle::new(InternetOpenUrlW(
            session.0,
            &url,
            None,
            INTERNET_FLAG_RELOAD
                | INTERNET_FLAG_NO_CACHE_WRITE
                | INTERNET_FLAG_NO_COOKIES
                | INTERNET_FLAG_NO_AUTH
                | INTERNET_FLAG_NO_UI,
            None,
        ))
        .map_err(http)?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        HttpQueryInfoW(
            req.0,
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            Some((&raw mut status).cast()),
            &mut len,
            None,
        )
        .map_err(http)?;
        if status != 200 {
            return Err(Error::new(
                "download",
                format!("服务器请求失败（HTTP {status}），请稍后重试。"),
            ));
        }
        let mut chunk = [0u8; 32768];
        loop {
            if start.elapsed() > Duration::from_secs(300) {
                return Err(Error::new("download", "下载超时，请重试。"));
            }
            let mut read = 0;
            InternetReadFile(
                req.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )
            .map_err(http)?;
            if read == 0 {
                break;
            }
            if bytes.len() + read as usize > limit {
                return Err(Error::new("download", "响应超出大小限制"));
            }
            bytes.extend_from_slice(&chunk[..read as usize]);
            let next = (bytes.len() * 100 / limit) as u8;
            if next != percent {
                percent = next;
                progress(percent);
            }
        }
    }
    Ok(bytes)
}
