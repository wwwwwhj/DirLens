use crate::{service, storage};
use std::{ffi::c_void, path::Path};
use windows::{
    Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::{
            ProcessStatus::{
                ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW, K32GetPerformanceInfo,
                PERFORMANCE_INFORMATION,
            },
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW},
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, Result, w},
};

#[derive(Debug)]
pub struct PageFile {
    pub path: String,
    pub allocated: u64,
    pub used: u64,
    pub peak: u64,
    pub drive_free: Option<u64>,
}

#[derive(Debug)]
pub struct VirtualMemory {
    pub files: Vec<PageFile>,
    pub system: Option<SystemDrive>,
    pub physical: u64,
    pub committed: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub checked_at: chrono::DateTime<chrono::Local>,
}

const GIB: u64 = 1 << 30;
const RESERVE: u64 = 10 * GIB;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Policy {
    Automatic,
    Managed,
    Custom { initial: u64, maximum: u64 },
    Unlisted,
    Unknown,
}

#[derive(Debug)]
pub struct SystemDrive {
    pub root: String,
    pub free: Option<u64>,
    pub allocated: u64,
    pub policy: Policy,
    pub alternative: Option<(String, u64)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pressure {
    Critical,
    Low,
    Growth,
    Normal,
    Unknown,
}

impl SystemDrive {
    pub fn consider_move(&self) -> bool {
        match self.pressure() {
            Pressure::Critical | Pressure::Low => {
                self.allocated > GIB || matches!(self.policy, Policy::Automatic | Policy::Managed)
            }
            Pressure::Growth => true,
            _ => false,
        }
    }

    pub fn pressure(&self) -> Pressure {
        let Some(free) = self.free else {
            return Pressure::Unknown;
        };
        if free <= 2 * GIB {
            return Pressure::Critical;
        }
        if free < RESERVE {
            return Pressure::Low;
        }
        // 仅提示扩容的可能性，不能用一次使用量推断 Windows 下次会分配多少。
        let may_grow = match self.policy {
            Policy::Automatic | Policy::Managed => free < 2 * RESERVE,
            Policy::Custom { maximum, .. } => {
                maximum.saturating_sub(self.allocated) > free - RESERVE
            }
            _ => false,
        };
        if may_grow {
            Pressure::Growth
        } else {
            Pressure::Normal
        }
    }
}

pub fn system_directory() -> Option<String> {
    let mut path = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if len == 0 || len >= path.len() {
        return None;
    }
    String::from_utf16(&path[..len]).ok()
}

fn paging_policy(root: &str) -> Policy {
    let mut buf = [0u16; 4096];
    let mut len = size_of_val(&buf) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management"),
            w!("PagingFiles"),
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status.is_err() || len % 2 != 0 {
        return Policy::Unknown;
    }
    match String::from_utf16(&buf[..len as usize / 2]) {
        Ok(entries) => parse_policy(root, &entries),
        Err(_) => Policy::Unknown,
    }
}

fn parse_policy(root: &str, entries: &str) -> Policy {
    for entry in entries.split('\0') {
        let mut fields = entry.split_whitespace();
        let Some(path) = fields.next() else { continue };
        if path.eq_ignore_ascii_case(r"?:\pagefile.sys") {
            return Policy::Automatic;
        }
        if !path
            .get(..root.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(root))
        {
            continue;
        }
        return match (fields.next(), fields.next(), fields.next()) {
            (None, None, None) | (Some("0"), Some("0"), None) => Policy::Managed,
            (Some(a), Some(b), None) => match (a.parse::<u32>(), b.parse::<u32>()) {
                (Ok(min), Ok(max)) if max >= min && min > 0 => Policy::Custom {
                    initial: u64::from(min) << 20,
                    maximum: u64::from(max) << 20,
                },
                _ => Policy::Unknown,
            },
            _ => Policy::Unknown,
        };
    }
    Policy::Unlisted
}

fn system_drive(files: &[PageFile]) -> Option<SystemDrive> {
    let root = system_directory()?.get(..3)?.to_ascii_uppercase();
    let allocated = files
        .iter()
        .filter(|f| {
            f.path
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case(&root))
        })
        .map(|f| f.allocated)
        .sum();
    let mut system = SystemDrive {
        free: storage::drive_free_bytes(Path::new(&root)).ok(),
        policy: paging_policy(&root),
        root,
        allocated,
        alternative: None,
    };
    if system.consider_move() {
        let id = service::volume_id(&system.root);
        if !id.is_empty() {
            system.alternative = service::drive_roots()
                .filter(|other| other != &system.root)
                .filter(|other| unsafe { GetDriveTypeW(&HSTRING::from(other.as_str())) == 3 })
                .filter_map(|other| {
                    let free = storage::drive_free_bytes(Path::new(&other)).ok()?;
                    if free < allocated + RESERVE
                        || system.free.is_some_and(|current| current >= free)
                    {
                        return None;
                    }
                    let other_id = service::volume_id(&other);
                    // 同一卷可能有多个盘符，换盘符不能缓解空间压力。
                    (!other_id.is_empty() && other_id != id).then_some((other, free))
                })
                .max_by_key(|(_, free)| *free);
        }
    }
    Some(system)
}

type RawFiles = Vec<(String, ENUM_PAGE_FILE_INFORMATION)>;

unsafe extern "system" fn collect(
    context: *mut c_void,
    info: *mut ENUM_PAGE_FILE_INFORMATION,
    name: PCWSTR,
) -> BOOL {
    // 枚举同步执行，系统提供的路径和计数只在本次回调内有效。
    let files = unsafe { &mut *context.cast::<RawFiles>() };
    let path = String::from_utf16_lossy(unsafe { name.as_wide() });
    files.push((path, unsafe { *info }));
    BOOL(1)
}

pub fn virtual_memory() -> Result<VirtualMemory> {
    let mut perf = PERFORMANCE_INFORMATION::default();
    let mut counters = RawFiles::new();
    unsafe {
        K32GetPerformanceInfo(&mut perf, size_of::<PERFORMANCE_INFORMATION>() as u32).ok()?;
        K32EnumPageFilesW(Some(collect), (&raw mut counters).cast()).ok()?;
    }
    // 两个接口都以系统页为单位，页大小由本机决定。
    let bytes = |pages: usize| pages as u64 * perf.PageSize as u64;
    let mut files = Vec::new();
    for (name, info) in counters {
        let path = name.strip_prefix(r"\??\").unwrap_or(&name);
        files.push(PageFile {
            path: path.into(),
            allocated: bytes(info.TotalSize),
            used: bytes(info.TotalInUse),
            peak: bytes(info.PeakUsage),
            drive_free: storage::drive_free_bytes(Path::new(path)).ok(),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(VirtualMemory {
        system: system_drive(&files),
        files,
        physical: bytes(perf.PhysicalTotal),
        committed: bytes(perf.CommitTotal),
        commit_limit: bytes(perf.CommitLimit),
        commit_peak: bytes(perf.CommitPeak),
        checked_at: chrono::Local::now(),
    })
}

#[test]
fn system_drive_advice_distinguishes_growth_from_a_small_fixed_file() {
    let mut drive = SystemDrive {
        root: r"C:\".into(),
        free: Some(35 << 20),
        allocated: 13 * GIB,
        policy: parse_policy(r"C:\", r"?:\pagefile.sys"),
        alternative: None,
    };
    assert_eq!(drive.pressure(), Pressure::Critical);
    assert!(drive.consider_move());

    drive.free = Some(13 * GIB);
    drive.allocated = 0;
    assert_eq!(drive.pressure(), Pressure::Growth);
    let settings = "e:\\pagefile.sys 0 0\0c:\\pagefile.sys 1024 1024\0\0";
    assert_eq!(parse_policy(r"E:\", settings), Policy::Managed);
    drive.policy = parse_policy(&drive.root, settings);
    drive.allocated = GIB;
    assert_eq!(
        drive.policy,
        Policy::Custom {
            initial: GIB,
            maximum: GIB
        }
    );
    assert_eq!(drive.pressure(), Pressure::Normal);
    assert!(!drive.consider_move());

    drive.free = Some(5 * GIB);
    assert_eq!(drive.pressure(), Pressure::Low);
    assert!(!drive.consider_move());
    drive.free = None;
    assert_eq!(drive.pressure(), Pressure::Unknown);
}
