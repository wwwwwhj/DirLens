use std::num::NonZeroU16;
use windows::{
    Win32::{Foundation::ERROR_SUCCESS, System::Registry::*},
    core::w,
};

pub fn port(input: &str) -> Option<NonZeroU16> {
    let input = input.trim().to_ascii_lowercase();
    let number = input.strip_prefix("http://").unwrap_or(&input);
    let number = number.strip_suffix('/').unwrap_or(number);
    let number = number
        .strip_prefix("127.0.0.1:")
        .or_else(|| number.strip_prefix("localhost:"))
        .unwrap_or(number);
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

// 只提示 Windows 中显式设置的本机代理。实际的 PAC 和绕过规则仍交给 WinINet。
pub fn system_port() -> Option<NonZeroU16> {
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
    let mut enabled = 0u32;
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    unsafe {
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut enabled).cast()),
            Some(&mut 4),
        ) != ERROR_SUCCESS
            || enabled == 0
            || RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                w!("ProxyServer"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            ) != ERROR_SUCCESS
        {
            return None;
        }
    }
    let proxy = String::from_utf16(&buf[..len as usize / 2])
        .ok()?
        .to_ascii_lowercase();
    let proxy = proxy.trim_end_matches('\0');
    let https = proxy
        .split(';')
        .find_map(|s| s.trim().strip_prefix("https="))
        .unwrap_or(proxy);
    port(https)
}
