use crate::{
    model::{Error, Result, now},
    settings::{read_json, write_json},
    software::path_matches,
};
use rusqlite::{Connection, OpenFlags, backup::Backup};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{
    Win32::Foundation::HANDLE,
    Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle, GetVolumeInformationW,
    },
    core::PCWSTR,
};

const STORAGE_FILE: &str = "storage.json";
const STORAGE_STATE: &str = "storage-state.json";
const APP_LOCK_FILE: &str = "app.lock";
const DATA_LOCK_FILE: &str = "data.lock";
const LEGACY_LOCK_FILE: &str = "session.lock";
const DATA_MARKER_FILE: &str = ".dir-lens-data";
const DATA_MARKER: &[u8] = b"dir-lens-data\n";
const DEFAULT_SUBDIR: &str = "DirLensData";
pub(crate) const CLEANUP_CACHE: &str = "cleanup-cache";
const DATABASE_FILES: [&str; 3] = [
    "inventory.sqlite3",
    "inventory.sqlite3-wal",
    "inventory.sqlite3-shm",
];
const PREFERENCE_FILES: [&str; 2] = ["settings.json", "user-rules.json"];
const FREE_MARGIN_BYTES: u64 = 64 * 1024 * 1024;
static BACKUP_SEQ: AtomicU64 = AtomicU64::new(0);
static STORAGE_MUTEX: Mutex<()> = Mutex::new(());

fn storage_guard() -> std::sync::MutexGuard<'static, ()> {
    STORAGE_MUTEX.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct StorageConfig {
    pub data_dir: Option<String>,
    pub pending_data_dir: Option<String>,
    pub pending_copy: bool,
    pub cleanup_dir: Option<String>,
    pub legacy_checked: bool,
    // 盘符和目录名可能被复用，不能仅凭一条旧路径授权清理。
    data_id: Option<String>,
    cleanup_id: Option<String>,
    pending_preferences: Vec<String>,
    target_id: Option<String>,
    published: Vec<PublishedFile>,
}

// 切换路径时先记录两侧状态。若写入指引前断电，仍能按旧路径找回未完成的计划。
#[derive(Serialize, Deserialize)]
struct StorageState {
    current: StorageConfig,
    previous: Option<StorageConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PublishedFile {
    name: String,
    identity: String,
}

pub struct StoragePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub is_default_data_dir: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub _app_lock: Arc<File>,
    pub _data_lock: Arc<File>,
}

#[derive(Clone, Debug)]
pub struct ReadonlyStoragePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub is_default_data_dir: bool,
    pub db_exists: bool,
}

// 快捷方式和终端的工作目录可能不同，桌面端和 CLI 始终以各自的 exe 为准。
pub fn default_home() -> std::io::Result<PathBuf> {
    let root = crate::update::root()?;
    crate::update::Distribution::detect(&root)?.home(&root)
}

/// Resolves the active DirLens config & data directory purely read-only (no locks, no writes, no dir creation).
pub fn resolve_readonly_data_dir(override_dir: Option<PathBuf>) -> Result<ReadonlyStoragePaths> {
    let base = match override_dir {
        Some(path) => path,
        None => {
            if let Some(env_dir) = std::env::var_os("DIR_LENS_DATA_DIR")
                && !env_dir.is_empty()
            {
                PathBuf::from(env_dir)
            } else {
                default_home()?
            }
        }
    };
    let config_dir = std::path::absolute(base)?;
    // 指引才是迁移的提交点。CLI 不能抢先打开目标库，甚至只读连接也可能创建 WAL 旁文件。
    let cfg = match read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))? {
        Some(pointer) => published_state(pointer, read_json(&config_dir.join(STORAGE_STATE))?),
        None => StorageConfig::default(),
    };
    let data_dir = cfg
        .data_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.clone());
    if cfg.data_dir.is_some() || cfg.data_id.is_some() || config_dir.try_exists()? {
        verified_directory_id(&data_dir, &config_dir, cfg.data_id.as_deref())?;
    }
    if data_dir.join("analysis/inventory.sqlite3").try_exists()?
        && is_reparse_point(&data_dir.join("analysis/inventory.sqlite3"))?
    {
        return Err(Error::new("storage_path", "数据库不能是重解析点"));
    }
    let is_default_data_dir = same_path(&data_dir, &config_dir);
    let db_exists = data_dir
        .join("analysis")
        .join("inventory.sqlite3")
        .is_file();
    Ok(ReadonlyStoragePaths {
        config_dir,
        data_dir,
        is_default_data_dir,
        db_exists,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDirProposal {
    pub target_path: String,
    pub current_path: String,
    pub required_bytes: String,
    pub free_bytes: String,
    pub is_default: bool,
}

fn acquire_lock(path: &Path) -> Result<File> {
    if path.try_exists()? && is_reparse_point(path)? {
        return Err(Error::new("storage_path", "锁文件包含重解析点，已拒绝"));
    }
    for attempt in 0..25 {
        match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path)
        {
            Ok(file) => return Ok(file),
            Err(err)
                if attempt < 24
                    && (err.kind() == ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(32 | 33))) =>
            {
                thread::sleep(Duration::from_millis(120));
            }
            Err(err) => {
                return Err(Error::new(
                    "app_lock",
                    format!("本地目录无法独占，请检查是否已经打开应用 ({err})"),
                ));
            }
        }
    }
    unreachable!("lock loop returns on final attempt")
}

pub fn local_folder(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // 映射网络盘也有盘符。仅接受可移动、本机固定卷和 RAM 盘。
    matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
}

pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    path_matches(left, right, false)
}

fn trim_trailing_separators(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return PathBuf::from(format!("{}:\\", bytes[0] as char));
    }
    if bytes.len() == 2 && bytes[1] == b':' {
        return PathBuf::from(format!("{}:\\", bytes[0] as char));
    }
    let stripped = trimmed.trim_end_matches(['\\', '/']);
    if stripped.len() == 2 && stripped.as_bytes()[1] == b':' {
        PathBuf::from(format!("{stripped}\\"))
    } else {
        PathBuf::from(stripped)
    }
}

fn drive_root(path: &Path) -> Option<[u16; 4]> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    Some([letter as u16, b':' as u16, b'\\' as u16, 0])
}

pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

fn volume_is_ntfs_or_refs(path: &Path) -> Result<bool> {
    let Some(root) = drive_root(path) else {
        return Ok(false);
    };
    let mut fs_name = [0u16; 32];
    unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            None,
            None,
            None,
            None,
            Some(&mut fs_name),
        )
    }
    .map_err(|e| Error::new("storage_path", format!("无法读取目标卷文件系统 ({e})")))?;
    let end = fs_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name.len());
    let name = String::from_utf16_lossy(&fs_name[..end]);
    Ok(name.eq_ignore_ascii_case("NTFS") || name.eq_ignore_ascii_case("ReFS"))
}

pub(crate) fn drive_free_bytes(path: &Path) -> Result<u64> {
    let Some(root) = drive_root(path) else {
        return Err(Error::new("storage_path", "请选择带本机盘符的目录"));
    };
    let mut available = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut available), None, None) }
        .map_err(|e| Error::new("storage_path", format!("无法读取目标磁盘可用空间 ({e})")))?;
    Ok(available)
}

// 持有各级目录句柄，不共享删除权限，避免检查后目录被替换为联接点。
pub(crate) fn pin_directory(dir: &Path) -> Result<File> {
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).0)
        .open(dir)?;
    let meta = file.metadata()?;
    let flags = crate::inspect::decode_attributes(Some(meta.file_attributes()));
    if !meta.is_dir() || flags.reparse_point || flags.offline || flags.cloud_placeholder || flags.cloud_partial {
        return Err(Error::new("storage_path", "路径包含链接、离线或无效目录"));
    }
    Ok(file)
}

pub(crate) fn is_reparse_point(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

pub fn has_reparse_ancestor(path: &Path) -> bool {
    path.ancestors().any(|ancestor| {
        fs::symlink_metadata(ancestor)
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
    })
}

fn verify_marker(dir: &Path) -> Result<()> {
    let marker = dir.join(DATA_MARKER_FILE);
    if is_reparse_point(&marker)?
        || fs::metadata(&marker)?.len() != DATA_MARKER.len() as u64
        || fs::read(marker)? != DATA_MARKER
    {
        return Err(Error::new("storage_path", "数据目录标记无效"));
    }
    Ok(())
}

fn directory_id(dir: &Path, config_dir: &Path) -> Result<String> {
    if !local_folder(dir) || !dir.is_dir() || has_reparse_ancestor(dir) {
        return Err(Error::new("storage_path", "数据目录不可用或包含重解析点"));
    }
    if !same_path(dir, config_dir) {
        verify_marker(dir)?;
    }
    for name in ["analysis", CLEANUP_CACHE, "webview"] {
        let path = dir.join(name);
        if path.try_exists()? && (!path.is_dir() || is_reparse_point(&path)?) {
            return Err(Error::new("storage_path", "应用子目录不是普通目录"));
        }
    }
    file_id(dir)
}

fn file_id(path: &Path) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    handle_id(&file)
}

pub(crate) fn handle_info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // 句柄在调用期间保持打开。卷序列号和文件索引共同标识当前目录。
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| Error::new("storage_path", format!("无法核验数据目录身份 ({e})")))?;
    Ok(info)
}

fn handle_id(file: &File) -> Result<String> {
    let info = handle_info(file)?;
    Ok(format!(
        "{:08x}:{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

pub(crate) fn payload_id(file: &File) -> Result<String> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(Error::new("snapshot_file", "快照文件已替换"));
    }
    Ok(format!("{}:{}", handle_id(file)?, meta.creation_time()))
}

// 先取得删除句柄，再核对该句柄指向的文件。名字在验证后变化也不会删到另一个文件。
pub(crate) fn unlink_payload(path: &Path, expected: &str) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let file = OpenOptions::new()
        .access_mode((FILE_READ_ATTRIBUTES | DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    if payload_id(&file)? != expected {
        return Err(Error::new("snapshot_file", "快照身份已改变，已保留文件"));
    }
    unlink_handle(&file)
        .map_err(|e| Error::new("snapshot_file", format!("暂时无法释放快照 ({e})")))?;
    Ok(())
}

pub(crate) fn unlink_handle(file: &File) -> windows::core::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: 句柄保持打开，传入结构的大小和信息类完全匹配。
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    }
}

fn verified_directory_id(dir: &Path, config_dir: &Path, expected: Option<&str>) -> Result<String> {
    let id = directory_id(dir, config_dir)?;
    if expected.is_some_and(|value| value != id) {
        return Err(Error::new("storage_path", "数据目录或所在卷已更换"));
    }
    Ok(id)
}

fn lock_data_dir(dir: &Path, config_dir: &Path, expected: Option<&str>) -> Result<(File, String)> {
    let id = verified_directory_id(dir, config_dir, expected)?;
    let lock = acquire_lock(&dir.join(DATA_LOCK_FILE))?;
    if directory_id(dir, config_dir)? != id {
        return Err(Error::new("storage_path", "锁定期间数据目录已变化"));
    }
    Ok((lock, id))
}

fn probe_writable(dir: &Path) -> Result<()> {
    let probe = dir.join(format!(
        ".dir-lens-probe-{}-{}.tmp",
        now(),
        BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
        .map_err(|e| Error::new("storage_path", format!("目标目录不可写 ({e})")))?;
    file.write_all(b"ok")?;
    drop(file);
    let _ = fs::remove_file(probe);
    Ok(())
}

pub fn validate_target(
    target: &Path,
    config_dir: &Path,
    current_data_dir: &Path,
    required_bytes: u64,
    allow_existing_db: bool,
) -> Result<u64> {
    if target
        .to_string_lossy()
        .split(['\\', '/'])
        .any(|seg| seg == "." || seg == "..")
        || target.components().any(|c| match c {
            Component::ParentDir | Component::CurDir => true,
            Component::Prefix(p) => matches!(
                p.kind(),
                Prefix::Verbatim(_) | Prefix::VerbatimUNC(..) | Prefix::VerbatimDisk(_)
            ),
            _ => false,
        })
    {
        return Err(Error::new(
            "storage_path",
            "目标路径不能包含相对导航（.. / .）或原生设备前缀（\\\\?\\）",
        ));
    }
    let target = trim_trailing_separators(target);
    if target.as_os_str().is_empty() || !target.is_absolute() || !local_folder(&target) {
        return Err(Error::new(
            "storage_path",
            "数据目录必须位于本机固定盘或可移动驱动器，不能使用网络位置",
        ));
    }
    if target.parent().is_none() {
        return Err(Error::new(
            "storage_path",
            "不能直接将驱动器根目录作为数据目录",
        ));
    }
    if same_path(&target, current_data_dir) {
        return Err(Error::new("storage_path", "目标目录与当前数据目录相同"));
    }
    let returning_default = same_path(&target, config_dir);
    if !returning_default
        && (path_matches(&target, current_data_dir, true)
            || path_matches(current_data_dir, &target, true)
            || path_matches(&target, config_dir, true)
            || path_matches(config_dir, &target, true))
    {
        return Err(Error::new(
            "storage_path",
            "目标目录不能位于当前数据目录或配置目录之内，也不能包含它们",
        ));
    }
    let mut nearest_existing = None;
    for ancestor in target.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(Error::new(
                    "storage_path",
                    "目标路径或其上级目录包含符号链接或联接点，为避免跨盘异常已拒绝",
                ));
            }
            if nearest_existing.is_none() {
                if !meta.is_dir() {
                    return Err(Error::new("storage_path", "目标路径不是有效目录"));
                }
                nearest_existing = Some(ancestor.to_path_buf());
            }
        }
    }
    let existing = nearest_existing
        .ok_or_else(|| Error::new("storage_path", "找不到目标路径所在的上级目录"))?;
    let canonical = fs::canonicalize(&existing)?;
    if !local_folder(&canonical) {
        return Err(Error::new(
            "storage_path",
            "目标目录实际解析到非本机位置，已拒绝",
        ));
    }
    if !volume_is_ntfs_or_refs(&canonical)? {
        return Err(Error::new(
            "storage_path",
            "数据目录必须位于 NTFS 或 ReFS 卷，以确保 SQLite 与原子迁移安全",
        ));
    }
    let tail = target
        .strip_prefix(&existing)
        .map_err(|_| Error::new("storage_path", "目标路径与上级目录结构不一致"))?;
    let resolved_target = trim_trailing_separators(&strip_verbatim_prefix(&canonical).join(tail));
    let canon_config = fs::canonicalize(config_dir)
        .map(|p| trim_trailing_separators(&strip_verbatim_prefix(&p)))
        .unwrap_or_else(|_| trim_trailing_separators(config_dir));
    let canon_current = fs::canonicalize(current_data_dir)
        .map(|p| trim_trailing_separators(&strip_verbatim_prefix(&p)))
        .unwrap_or_else(|_| trim_trailing_separators(current_data_dir));
    if resolved_target.parent().is_none() {
        return Err(Error::new(
            "storage_path",
            "不能直接将驱动器根目录作为数据目录",
        ));
    }
    if same_path(&resolved_target, &canon_current) {
        return Err(Error::new("storage_path", "目标目录与当前数据目录相同"));
    }
    let returning_default = returning_default || same_path(&resolved_target, &canon_config);
    if !returning_default
        && (path_matches(&resolved_target, &canon_current, true)
            || path_matches(&canon_current, &resolved_target, true)
            || path_matches(&resolved_target, &canon_config, true)
            || path_matches(&canon_config, &resolved_target, true))
    {
        return Err(Error::new(
            "storage_path",
            "目标目录不能位于当前数据目录或配置目录之内，也不能包含它们",
        ));
    }
    if target.exists() && !returning_default {
        if !target.is_dir() || is_reparse_point(&target)? {
            return Err(Error::new("storage_path", "目标路径不是普通目录"));
        }
        if verify_marker(&target).is_err() {
            return Err(Error::new(
                "storage_path",
                "目标目录已存在且未标记为 DirLens 数据目录，请选择其他位置",
            ));
        }
    }
    if !allow_existing_db {
        let dest = if returning_default {
            config_dir
        } else {
            &target
        };
        for db_file in DATABASE_FILES
            .into_iter()
            .chain(["inventory.sqlite3-journal"])
        {
            if dest.join("analysis").join(db_file).try_exists()?
                || dest.join(CLEANUP_CACHE).join(db_file).try_exists()? {
                return Err(Error::new(
                    "storage_path",
                    if returning_default {
                        "默认目录中仍残留旧数据库或日志文件，请先清理后再迁回"
                    } else {
                        "目标目录已包含快照数据库或日志文件，请先清空后再迁移"
                    },
                ));
            }
        }
        for name in PREFERENCE_FILES
            .into_iter()
            .chain(["activity.log", "activity.previous.log"])
        {
            if current_data_dir.join(name).try_exists()? && dest.join(name).try_exists()? {
                return Err(Error::new(
                    "storage_path",
                    format!("目标目录已存在同名文件 {name}，请先清理后再迁移"),
                ));
            }
        }
    }
    probe_writable(&existing)?;
    let free = drive_free_bytes(&existing)?;
    let needed = required_bytes.saturating_add(FREE_MARGIN_BYTES);
    if free < needed {
        return Err(Error::new(
            "storage_space",
            "目标驱动器可用空间不足（需保留至少 64 MiB 余量）",
        ));
    }
    Ok(free)
}

pub fn resolve_picked_dir(
    picked: &Path,
    config_dir: &Path,
    current_data_dir: &Path,
    required_bytes: u64,
) -> Result<(PathBuf, u64)> {
    let normalized = trim_trailing_separators(picked);
    if normalized.as_os_str().is_empty() || !normalized.is_absolute() {
        return Err(Error::new("storage_path", "请选择有效的本机目录"));
    }
    if same_path(&normalized, config_dir) {
        let free = validate_target(
            &normalized,
            config_dir,
            current_data_dir,
            required_bytes,
            false,
        )?;
        return Ok((normalized, free));
    }
    // 未标记的文件夹可能已有用户数据。只使用专用子目录，无需枚举内容判断是否为空。
    let resolved = if normalized.parent().is_some() && normalized.join(DATA_MARKER_FILE).is_file() {
        normalized
    } else {
        normalized.join(DEFAULT_SUBDIR)
    };
    let free = validate_target(
        &resolved,
        config_dir,
        current_data_dir,
        required_bytes,
        false,
    )?;
    Ok((resolved, free))
}

fn legacy_pointer(pointer: &StorageConfig) -> bool {
    pointer.pending_data_dir.is_some() || pointer.cleanup_dir.is_some() || pointer.data_id.is_some()
}

fn published_state(pointer: StorageConfig, state: Option<StorageState>) -> StorageConfig {
    if !legacy_pointer(&pointer)
        && let Some(state) = state
    {
        if state.current.data_dir == pointer.data_dir {
            return state.current;
        }
        if let Some(previous) = state.previous
            && previous.data_dir == pointer.data_dir
        {
            return previous;
        }
    }
    pointer
}

fn resolve_state_with_recovery(
    config_dir: &Path,
    pointer: StorageConfig,
) -> Result<(StorageConfig, Option<String>)> {
    // 旧版直接把计划放在指引中。没有绑定目标身份的计划需重新确认。
    if legacy_pointer(&pointer) {
        return Ok((pointer, None));
    }
    let state_path = config_dir.join(STORAGE_STATE);
    match read_json::<StorageState>(&state_path) {
        Ok(state) => Ok((published_state(pointer, state), None)),
        Err(e) if matches!(e.code, "encoding" | "limits") => {
            let backup = config_dir.join(format!(
                "storage-state.invalid-{}-{}.json",
                now(),
                BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::rename(&state_path, &backup)?;
            Ok((
                pointer,
                Some(format!(
                    "存储状态文件损坏，已忽略异常状态并备份至 {}",
                    backup.display()
                )),
            ))
        }
        Err(e) => Err(e),
    }
}

fn resolve_state(config_dir: &Path, pointer: StorageConfig) -> Result<StorageConfig> {
    resolve_state_with_recovery(config_dir, pointer).map(|(cfg, _)| cfg)
}

fn load_config(config_dir: &Path) -> Result<(StorageConfig, Option<String>)> {
    let path = config_dir.join(STORAGE_FILE);
    match read_json::<StorageConfig>(&path) {
        Ok(Some(pointer)) => resolve_state_with_recovery(config_dir, pointer),
        Ok(None) => Ok((StorageConfig::default(), None)),
        Err(e) if matches!(e.code, "encoding" | "limits") => {
            let seq = BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
            let ts = now();
            let backup = config_dir.join(format!("storage.invalid-{ts}-{seq}.json"));
            fs::rename(&path, &backup)?;
            let state_path = config_dir.join(STORAGE_STATE);
            if state_path.try_exists()? {
                let state_backup =
                    config_dir.join(format!("storage-state.invalid-{ts}-{seq}.json"));
                let _ = fs::rename(&state_path, state_backup);
            }
            let defaults = StorageConfig {
                legacy_checked: true,
                ..Default::default()
            };
            write_pointer(config_dir, &defaults)?;
            Ok((
                defaults,
                Some(format!(
                    "存储配置损坏，已重置为默认设置并备份至 {}",
                    backup.display()
                )),
            ))
        }
        Err(e) => Err(e),
    }
}

pub fn read_pending(config_dir: &Path) -> Option<String> {
    let _guard = storage_guard();
    read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))
        .ok()
        .flatten()
        .and_then(|cfg| resolve_state(config_dir, cfg).ok())
        .and_then(|cfg| cfg.pending_data_dir)
}

fn write_pointer(config_dir: &Path, config: &StorageConfig) -> Result<()> {
    // 旧版严格拒绝未知字段。仅共享当前路径，避免旧版执行未经身份核验的迁移或清理。
    write_json(
        &config_dir.join(STORAGE_FILE),
        &serde_json::json!({
            "dataDir": config.data_dir,
            "legacyChecked": config.legacy_checked,
            "pendingCopy": true
        }),
    )
}

fn save_config(config_dir: &Path, config: &StorageConfig) -> Result<()> {
    let pointer = read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))?;
    let unchanged = pointer.as_ref().is_some_and(|old| {
        old.data_dir == config.data_dir
            && old.legacy_checked == config.legacy_checked
            && old.pending_data_dir.is_none()
            && old.cleanup_dir.is_none()
            && old.data_id.is_none()
            && old.cleanup_id.is_none()
            && old.pending_preferences.is_empty()
            && config_dir.join(STORAGE_STATE).is_file()
    });
    let previous = match pointer {
        Some(old) if old.data_dir != config.data_dir => Some(resolve_state(config_dir, old)?),
        _ => None,
    };
    let state = StorageState {
        current: config.clone(),
        previous,
    };
    write_json(&config_dir.join(STORAGE_STATE), &state)?;
    if !unchanged {
        write_pointer(config_dir, config)?;
    }
    Ok(())
}

fn copy_sqlite_database(
    src_db: &Path,
    dst_analysis_dir: &Path,
    read_only: bool,
    install: impl FnOnce(&Path, &Path) -> Result<()>,
) -> Result<()> {
    fs::create_dir_all(dst_analysis_dir)?;
    let name = format!(
        "inventory.sqlite3.{}-{}.migrating",
        now(),
        BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let migrating = dst_analysis_dir.join(&name);
    File::create_new(&migrating)?;
    let result = (|| -> Result<()> {
        {
            let flags = if read_only {
                OpenFlags::SQLITE_OPEN_READ_ONLY
            } else {
                OpenFlags::SQLITE_OPEN_READ_WRITE
            };
            let src_conn = Connection::open_with_flags(src_db, flags)?;
            src_conn.execute_batch("PRAGMA busy_timeout=5000;")?;
            crate::db::supported_version(&src_conn)?;
            let mut dst_conn = Connection::open_with_flags(
                &migrating,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )?;
            // 先匹配源库页大小，迁移旧快照不会顺带重排整库。
            let page: u32 = src_conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
            dst_conn.pragma_update(None, "page_size", page)?;
            dst_conn.execute_batch("PRAGMA synchronous=FULL;")?;
            let backup = Backup::new(&src_conn, &mut dst_conn)?;
            backup.run_to_completion(1024, Duration::from_millis(20), None)?;
        }
        if src_db.file_name().is_some_and(|n| n == "inventory.sqlite3") {
            crate::db::files::migrated(&migrating)?;
        }
        OpenOptions::new()
            .write(true)
            .open(&migrating)?
            .sync_all()?;
        {
            let check = Connection::open_with_flags(&migrating, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let verdict: String = check.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
            if verdict != "ok" {
                return Err(Error::new(
                    "database",
                    format!("迁移后的数据库完整性校验未通过: {verdict}"),
                ));
            }
        }
        let target = src_db
            .file_name()
            .ok_or_else(|| Error::new("storage_path", "源数据库路径无效"))?;
        install(&migrating, &dst_analysis_dir.join(target))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(migrating);
    }
    // 只读校验也可能创建临时 WAL，不能触碰目标目录原有的同名数据库文件。
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = fs::remove_file(dst_analysis_dir.join(format!("{name}{suffix}")));
    }
    result
}

fn remove_dir_retry(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    for attempt in 0..10 {
        match fs::remove_dir_all(path) {
            Ok(()) => return true,
            Err(_) if attempt < 9 => thread::sleep(Duration::from_millis(150)),
            Err(_) => return false,
        }
    }
    !path.exists()
}

fn cleanup_managed_data(dir: &Path, config_dir: &Path, expected: &str) -> bool {
    let Ok((lock, _)) = lock_data_dir(dir, config_dir, Some(expected)) else {
        return false;
    };
    let mut ok = true;
    // 只移除应用管理的文件，目录中若有其他数据则原样保留。
    for analysis in [dir.join("analysis"), dir.join(CLEANUP_CACHE)] {
        if !analysis.exists() {
            continue;
        }
        if !matches!(is_reparse_point(&analysis), Ok(false)) {
            return false;
        }
        // 删除管理库前完成已登记文件的清理，失败重试时仍能从管理库取回准确名称。
        if crate::db::files::cleanup_source(&analysis.join("inventory.sqlite3")).is_err() {
            return false;
        }
        // 只读 quick_check 也可能为迁移中的数据库留下 WAL 和共享内存文件。
        for name in DATABASE_FILES.into_iter().chain([
            "inventory.sqlite3-journal",
            "inventory.sqlite3.migrating",
            "inventory.sqlite3.migrating-wal",
            "inventory.sqlite3.migrating-shm",
            "inventory.sqlite3.migrating-journal",
        ]) {
            if let Err(err) = fs::remove_file(analysis.join(name))
                && err.kind() != ErrorKind::NotFound
            {
                ok = false;
            }
        }
        let _ = fs::remove_dir(&analysis);
    }
    let webview = dir.join("webview");
    if webview.exists() {
        if matches!(is_reparse_point(&webview), Ok(false)) {
            ok &= remove_dir_retry(&webview);
        } else {
            ok = false;
        }
    }
    for file in [
        "activity.log",
        "activity.previous.log",
        "settings.json",
        "user-rules.json",
    ] {
        let target = dir.join(file);
        if target.exists() && fs::remove_file(&target).is_err() {
            ok = false;
        }
    }
    // 清理被占用的文件失败时保留标记，下次仍需核对同一个目录。
    if ok && !same_path(dir, config_dir) {
        ok = fs::remove_file(dir.join(DATA_MARKER_FILE)).is_ok();
    }
    drop(lock);
    let _ = fs::remove_file(dir.join(DATA_LOCK_FILE));
    if ok && !same_path(dir, config_dir) {
        let _ = fs::remove_dir(dir);
    }
    ok
}

fn write_marker(dir: &Path) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(DATA_MARKER_FILE))?;
    file.write_all(DATA_MARKER)?;
    file.sync_all()?;
    Ok(())
}

fn install_new(temp: &Path, dst: &Path) -> Result<()> {
    use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
    // MoveFileW 在目标已存在时失败，避免检查与提交之间出现的同名文件被覆盖。
    unsafe {
        MoveFileW(
            &HSTRING::from(temp.as_os_str()),
            &HSTRING::from(dst.as_os_str()),
        )
    }
    .map_err(|e| Error::new("storage_path", format!("无法写入 {} ({e})", dst.display())))
}

fn copy_file_atomic(
    src: &Path,
    dst: &Path,
    install: impl FnOnce(&Path, &Path) -> Result<()>,
) -> Result<()> {
    let mut input = File::open(src)?;
    let temp = dst.with_extension(format!(
        "{}-{}.migrating",
        now(),
        BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if let Err(err) = result
        .map_err(Error::from)
        .and_then(|_| install(&temp, dst))
    {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

// 只回滚本次新建的文件。目标可能是已有的默认目录，不能整目录清理。
#[derive(Default)]
struct PendingFiles<'a> {
    created: Vec<(PathBuf, String)>,
    plan: Option<(&'a Path, &'a mut StorageConfig)>,
}

fn copy_identity(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_reparse_point(path)? {
        return Err(Error::new("storage_path", "迁移文件已被替换"));
    }
    Ok(format!(
        "{}:{}:{}",
        file_id(path)?,
        meta.len(),
        meta.last_write_time()
    ))
}

impl PendingFiles<'_> {
    fn install(&mut self, temp: &Path, dst: &Path) -> Result<()> {
        let identity = copy_identity(temp)?;
        if let Some((dir, cfg)) = &mut self.plan {
            // 先记下临时文件身份，同卷重命名保持文件 ID。意外退出时只撤销本次已发布的副本。
            let mut name = dst.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if dst.parent().is_some_and(|p| p.ends_with(CLEANUP_CACHE)) {
                name = format!("{CLEANUP_CACHE}/{name}");
            }
            cfg.published.push(PublishedFile {
                name,
                identity: identity.clone(),
            });
            save_config(dir, cfg)?;
        }
        install_new(temp, dst)?;
        self.created.push((dst.to_owned(), identity));
        Ok(())
    }

    fn copy(&mut self, src: &Path, dst: &Path, names: &[&str]) -> Result<()> {
        for name in names {
            let from = src.join(name);
            if !from.try_exists()? {
                continue;
            }
            let to = dst.join(name);
            if to.try_exists()? || is_reparse_point(&from)? {
                return Err(Error::new(
                    "storage_path",
                    format!("无法安全迁移 {name}，请检查源文件或目标同名文件"),
                ));
            }
            copy_file_atomic(&from, &to, |temp, dst| self.install(temp, dst))?;
        }
        Ok(())
    }

    fn database(&mut self, src: &Path, dst: &Path, read_only: bool) -> Result<()> {
        let folder = if src.parent().is_some_and(|p| p.ends_with(CLEANUP_CACHE)) {
            CLEANUP_CACHE
        } else {
            "analysis"
        };
        let analysis = dst.join(folder);
        if analysis.try_exists()? && is_reparse_point(&analysis)? {
            return Err(Error::new("storage_path", "目标数据库目录包含重解析点"));
        }
        for name in DATABASE_FILES
            .into_iter()
            .chain(["inventory.sqlite3-journal"])
        {
            if analysis.join(name).try_exists()? {
                return Err(Error::new("storage_path", "目标目录已有数据库或日志文件"));
            }
        }
        let home = src
            .parent()
            .ok_or_else(|| Error::new("storage_path", "源数据库路径无效"))?;
        for name in crate::db::files::registered(src, true)? {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                if analysis.join(format!("{name}{suffix}")).try_exists()? {
                    return Err(Error::new("storage_path", "目标目录中存在同名快照或日志"));
                }
            }
            copy_sqlite_database(&home.join(&name), &analysis, read_only, |temp, dst| {
                self.install(temp, dst)
            })?;
        }
        copy_sqlite_database(src, &analysis, read_only, |temp, dst| {
            self.install(temp, dst)
        })?;
        Ok(())
    }

    fn commit(mut self) {
        self.created.clear();
    }
}

impl Drop for PendingFiles<'_> {
    fn drop(&mut self) {
        for (path, identity) in self.created.iter().rev() {
            if copy_identity(path).is_ok_and(|id| id == *identity) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn recover_copies(cfg: &mut StorageConfig, target: &Path) -> Result<()> {
    for file in cfg.published.iter().rev() {
        let path = match file.name.as_str() {
            "settings.json" | "user-rules.json" | "activity.log" | "activity.previous.log" => {
                target.join(&file.name)
            }
            path => {
                let (folder, name) = match path.strip_prefix("cleanup-cache/") {
                    Some(name) => (CLEANUP_CACHE, name),
                    None => ("analysis", path),
                };
                if name != "inventory.sqlite3" && !crate::db::files::valid_name(name) {
                    return Err(Error::new("storage_path", "迁移记录包含未知文件"));
                }
                let analysis = target.join(folder);
                if analysis.try_exists()? && is_reparse_point(&analysis)? {
                    return Err(Error::new("storage_path", "目标数据库目录包含重解析点"));
                }
                for suffix in ["-wal", "-shm", "-journal"] {
                    if analysis.join(format!("{name}{suffix}")).try_exists()? {
                        return Err(Error::new(
                            "storage_path",
                            "目标库有额外写入记录，已保留，请先核对数据",
                        ));
                    }
                }
                analysis.join(name)
            }
        };
        if !path.try_exists()? {
            continue;
        }
        if copy_identity(&path)? != file.identity {
            return Err(Error::new(
                "storage_path",
                format!(
                    "{} 已变化，已保留目标文件，请核对后重新迁移",
                    path.display()
                ),
            ));
        }
        fs::remove_file(path)?;
    }
    cfg.published.clear();
    Ok(())
}

fn sync_preferences_to_data_dir(config_dir: &Path, data_dir: &Path) -> Result<()> {
    if same_path(config_dir, data_dir) {
        return Ok(());
    }
    for name in PREFERENCE_FILES {
        let src = config_dir.join(name);
        let dst = data_dir.join(name);
        if src.try_exists()? && !dst.try_exists()? {
            copy_file_atomic(&src, &dst, install_new)?;
            let _ = fs::remove_file(&src);
        }
    }
    Ok(())
}

pub fn preference_file_sizes(dir: &Path) -> u64 {
    PREFERENCE_FILES
        .iter()
        .map(|name| fs::metadata(dir.join(name)).map_or(0, |m| m.len()))
        .sum()
}

fn try_legacy_import(
    config_dir: &Path,
    legacy_dirs: &[PathBuf],
) -> Result<Option<(StorageConfig, String)>> {
    if config_dir.join("analysis/inventory.sqlite3").try_exists()? {
        return Ok(None);
    }
    let Some(legacy_dir) = legacy_dirs.iter().find(|dir| {
        !same_path(dir, config_dir)
            && (dir.join(STORAGE_FILE).exists()
                || dir.join("settings.json").exists()
                || dir.join("user-rules.json").exists()
                || dir.join("analysis").join("inventory.sqlite3").exists())
    }) else {
        return Ok(None);
    };
    let lock_name =
        if legacy_dir.join(STORAGE_FILE).exists() || legacy_dir.join(APP_LOCK_FILE).exists() {
            APP_LOCK_FILE
        } else {
            LEGACY_LOCK_FILE
        };
    let legacy_lock = legacy_dir.join(lock_name);
    if legacy_lock.try_exists()? && is_reparse_point(&legacy_lock)? {
        return Err(Error::new(
            "storage_path",
            "旧目录锁文件包含重解析点，已拒绝",
        ));
    }
    let _guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(&legacy_lock)
        .map_err(|_| {
            Error::new(
                "app_lock",
                "检测到旧版应用正在运行，请先关闭旧版后再启动 DirLens 目录镜",
            )
        })?;
    // 兼容旧版本在复制配置后中断的导入。只有内容完全相同才可续传，保留用户改过的配置。
    let mut missing = Vec::new();
    for name in PREFERENCE_FILES {
        let current = config_dir.join(name);
        if !current.try_exists()? {
            missing.push(name);
            continue;
        }
        let legacy = legacy_dir.join(name);
        if config_dir.join(STORAGE_FILE).try_exists()?
            || !legacy.try_exists()?
            || fs::metadata(&current)?.len() > 32 * 1024 * 1024
            || fs::metadata(&legacy)?.len() != fs::metadata(&current)?.len()
            || fs::read(current)? != fs::read(legacy)?
        {
            return Ok(None);
        }
    }
    let mut files = PendingFiles::default();
    files.copy(legacy_dir, config_dir, &missing)?;
    let mut imported_cfg = StorageConfig {
        legacy_checked: true,
        ..Default::default()
    };
    let custom_data_dir = match read_json::<StorageConfig>(&legacy_dir.join(STORAGE_FILE)) {
        Ok(cfg) => cfg
            .and_then(|old| old.data_dir)
            .filter(|dir| !same_path(Path::new(dir), legacy_dir)),
        Err(e) if matches!(e.code, "encoding" | "limits") => None,
        Err(e) => return Err(e),
    };
    if let Some(custom) = custom_data_dir {
        imported_cfg.data_dir = Some(custom);
    } else {
        let db = legacy_dir.join("analysis").join("inventory.sqlite3");
        if db.try_exists()? {
            files.database(&db, config_dir, true)?;
        }
    }
    save_config(config_dir, &imported_cfg)?;
    files.commit();
    Ok(Some((
        imported_cfg,
        format!(
            "已从旧目录 {} 导入配置与数据（原目录已保留，可在确认无误后手动清理）。",
            legacy_dir.display()
        ),
    )))
}

fn migrate(
    cfg: &mut StorageConfig,
    config_dir: &Path,
    source: &Path,
    source_id: &str,
    target: &Path,
) -> Result<(StorageConfig, File)> {
    if !cfg.pending_copy || cfg.target_id.is_none() {
        return Err(Error::new("storage_path", "请取消旧计划并重新选择迁移目录"));
    }
    let db = source.join("analysis").join("inventory.sqlite3");
    if !db.is_file() || is_reparse_point(&db)? || fs::metadata(&db)?.len() == 0 {
        return Err(Error::new("storage_path", "源数据库不可用，迁移已暂停"));
    }
    for name in &cfg.pending_preferences {
        if !PREFERENCE_FILES.contains(&name.as_str()) || !source.join(name).is_file() {
            return Err(Error::new(
                "storage_path",
                format!("源文件 {name} 不可用，迁移已暂停"),
            ));
        }
    }
    let (target_lock, target_id) = lock_data_dir(target, config_dir, cfg.target_id.as_deref())?;
    if source_id == target_id {
        return Err(Error::new("storage_path", "源目录和目标目录身份相同"));
    }
    recover_copies(cfg, target)?;
    let (cache, logs) = managed_file_sizes(source)?;
    let required = cache
        .saturating_add(logs)
        .saturating_add(preference_file_sizes(source));
    validate_target(target, config_dir, source, required, false)?;
    let mut files = PendingFiles {
        plan: Some((config_dir, cfg)),
        created: Vec::new(),
    };
    files.copy(source, target, &PREFERENCE_FILES)?;
    files.copy(source, target, &["activity.log", "activity.previous.log"])?;
    files.database(&db, target, false)?;
    let cleanup = source.join(CLEANUP_CACHE).join("inventory.sqlite3");
    if cleanup.try_exists()? {
        files.database(&cleanup, target, false)?;
    }
    if directory_id(source, config_dir)? != source_id
        || directory_id(target, config_dir)? != target_id
    {
        return Err(Error::new("storage_path", "迁移期间目录身份发生变化"));
    }

    // 指引落盘后才能清理旧目录。写入失败时由 PendingFiles 撤销本次复制。
    let next = StorageConfig {
        data_dir: (!same_path(target, config_dir)).then(|| target.to_string_lossy().into_owned()),
        data_id: (!same_path(target, config_dir)).then_some(target_id),
        cleanup_dir: Some(source.to_string_lossy().into_owned()),
        cleanup_id: Some(source_id.to_owned()),
        legacy_checked: true,
        ..Default::default()
    };
    save_config(config_dir, &next)?;
    files.commit();
    Ok((next, target_lock))
}

fn finish_cleanup(cfg: &mut StorageConfig, config_dir: &Path, current: &Path) -> Result<()> {
    let Some(old) = cfg.cleanup_dir.as_deref().map(Path::new) else {
        return Ok(());
    };
    // 旧版本的清理计划只有路径，可能指向仍保存设置的启动目录，不能扩大其删除范围。
    if let Some(id) = cfg.cleanup_id.as_deref()
        && !same_path(old, current)
        && !cleanup_managed_data(old, config_dir, id)
    {
        return Ok(());
    }
    cfg.cleanup_dir = None;
    cfg.cleanup_id = None;
    save_config(config_dir, cfg)
}

pub fn initialize(
    config_dir: PathBuf,
    legacy_dirs: &[PathBuf],
    acceptance_mode: bool,
    fixture: bool,
) -> Result<StoragePaths> {
    fs::create_dir_all(&config_dir)?;
    let app_lock = Arc::new(acquire_lock(&config_dir.join(APP_LOCK_FILE))?);
    let (mut cfg, mut err_note) = load_config(&config_dir)?;
    // 将已发布过扩展字段的指引转换成旧版也能读取的格式。
    if config_dir.join(STORAGE_FILE).is_file() && !config_dir.join(STORAGE_STATE).try_exists()? {
        save_config(&config_dir, &cfg)?;
    }
    let mut notice = None;

    if !acceptance_mode
        && !fixture
        && !cfg.legacy_checked
        && cfg.data_dir.is_none()
        && cfg.pending_data_dir.is_none()
    {
        if let Some((imported, msg)) = try_legacy_import(&config_dir, legacy_dirs)? {
            cfg = imported;
            notice = Some(msg);
        } else {
            cfg.legacy_checked = true;
            save_config(&config_dir, &cfg)?;
        }
    }

    let mut data_dir = cfg
        .data_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.clone());
    let source = lock_data_dir(&data_dir, &config_dir, cfg.data_id.as_deref()).and_then(|locked| {
        // Db::open 会自动建库，不能让后续重试把重建的空库当成原库。
        if cfg.pending_data_dir.is_some() && !data_dir.join("analysis/inventory.sqlite3").is_file()
        {
            return Err(Error::new("storage_path", "待迁移的源数据库缺失"));
        }
        Ok(locked)
    });
    let (mut data_lock, source_id) = match source {
        Ok(locked) => locked,
        Err(err) if cfg.data_dir.is_some() || cfg.pending_data_dir.is_some() => {
            // 回退期间产生的快照不能占用“恢复默认目录”的目标，也不能混入待迁移的数据。
            let fallback = config_dir.join("fallback");
            if !fallback.try_exists()? {
                fs::create_dir(&fallback)?;
                if let Err(marker_err) = write_marker(&fallback) {
                    let _ = fs::remove_dir(&fallback);
                    return Err(marker_err);
                }
            } else if !fallback.join(DATA_MARKER_FILE).try_exists()?
                && !is_reparse_point(&fallback)?
            {
                write_marker(&fallback)?;
            }
            let (lock, _) = lock_data_dir(&fallback, &config_dir, None)?;
            return Ok(StoragePaths {
                error: Some(format!(
                    "数据目录 {} 不可用（{}）。已保留原配置和迁移计划。临时数据不会自动合并，请恢复原目录后重启。",
                    data_dir.display(),
                    err.detail
                )),
                config_dir,
                data_dir: fallback,
                is_default_data_dir: true,
                notice: None,
                _app_lock: app_lock,
                _data_lock: Arc::new(lock),
            });
        }
        Err(err) => return Err(err),
    };

    if cfg.data_id.is_none() && cfg.data_dir.is_some() {
        sync_preferences_to_data_dir(&config_dir, &data_dir)?;
        cfg.data_id = Some(source_id.clone());
        save_config(&config_dir, &cfg)?;
    }
    finish_cleanup(&mut cfg, &config_dir, &data_dir)?;

    if let Some(target) = cfg.pending_data_dir.as_deref().map(PathBuf::from) {
        match migrate(&mut cfg, &config_dir, &data_dir, &source_id, &target) {
            Ok((next, target_lock)) => {
                cfg = next;
                data_lock = target_lock;
                data_dir = target;
                notice = Some(format!("数据目录已迁移至 {}", data_dir.display()));
                finish_cleanup(&mut cfg, &config_dir, &data_dir)?;
            }
            Err(err) => {
                err_note = Some(format!(
                    "迁移失败，已保留原目录和计划，重启可重试：{}",
                    err.detail
                ));
            }
        }
    }
    let is_default_data_dir = same_path(&data_dir, &config_dir);
    Ok(StoragePaths {
        config_dir,
        data_dir,
        is_default_data_dir,
        notice,
        error: err_note,
        _app_lock: app_lock,
        _data_lock: Arc::new(data_lock),
    })
}

pub fn schedule_migration(
    config_dir: &Path,
    current_data_dir: &Path,
    target: Option<PathBuf>,
    required_bytes: u64,
    copy_existing: bool,
) -> Result<()> {
    let _guard = storage_guard();
    let (mut cfg, _) = load_config(config_dir)?;
    let configured = cfg.data_dir.as_deref().map(Path::new).unwrap_or(config_dir);
    if !same_path(configured, current_data_dir) || !copy_existing {
        return Err(Error::new(
            "storage_path",
            "请恢复原数据目录后再迁移全部数据",
        ));
    }
    let source_id = directory_id(current_data_dir, config_dir)?;
    if cfg.data_id.as_ref().is_some_and(|id| id != &source_id) {
        return Err(Error::new("storage_path", "数据目录或所在卷已更换"));
    }
    let target = target.unwrap_or_else(|| config_dir.to_path_buf());
    let target = trim_trailing_separators(&target);
    validate_target(&target, config_dir, current_data_dir, required_bytes, false)?;
    // 确认计划后即保留专用目录并绑定卷和目录 ID，不能等重启后再信任同一路径。
    let created_target = if !target.try_exists()? {
        // 迁移计划与重启之间目标可能被占用，不能接管或清理其他程序创建的目录。
        fs::create_dir(&target)?;
        if let Err(err) = write_marker(&target) {
            let _ = fs::remove_dir(&target);
            return Err(err);
        }
        true
    } else {
        false
    };
    let (_target_lock, target_id) = match lock_data_dir(&target, config_dir, None) {
        Ok(locked) => locked,
        Err(err) => {
            if created_target {
                let _ = fs::remove_file(target.join(DATA_MARKER_FILE));
                let _ = fs::remove_dir(&target);
            }
            return Err(err);
        }
    };
    if target_id == source_id {
        return Err(Error::new("storage_path", "源目录和目标目录身份相同"));
    }
    cfg.target_id = Some(target_id);
    cfg.published.clear();
    cfg.data_id = Some(source_id);
    cfg.pending_preferences.clear();
    for name in PREFERENCE_FILES {
        if current_data_dir.join(name).try_exists()? {
            cfg.pending_preferences.push(name.to_owned());
        }
    }
    cfg.pending_data_dir = Some(target.to_string_lossy().into_owned());
    cfg.pending_copy = copy_existing;
    save_config(config_dir, &cfg)
}

pub fn cancel_migration(config_dir: &Path) -> Result<()> {
    let _guard = storage_guard();
    let (mut cfg, _) = load_config(config_dir)?;
    if !cfg.published.is_empty() {
        // 撤回失败时保留计划和文件身份，重试不能误删后来写入的内容。
        let target = cfg
            .pending_data_dir
            .as_deref()
            .zip(cfg.target_id.as_deref())
            .ok_or_else(|| Error::new("storage_path", "迁移目标身份缺失，已保留计划和副本"))?;
        let path = PathBuf::from(target.0);
        let (_lock, _) = lock_data_dir(&path, config_dir, Some(target.1))?;
        recover_copies(&mut cfg, &path)?;
    }
    cfg.pending_data_dir = None;
    cfg.target_id = None;
    cfg.published.clear();
    cfg.pending_preferences.clear();
    if cfg.data_dir.is_none() {
        cfg.data_id = None;
    }
    cfg.pending_copy = true;
    save_config(config_dir, &cfg)
}

pub struct DataUsage {
    pub analysis: u64,
    pub cleanup: u64,
    pub logs: u64,
}

pub fn managed_file_sizes(dir: &Path) -> Result<(u64, u64)> {
    let usage = data_usage(dir)?;
    Ok((usage.analysis.saturating_add(usage.cleanup), usage.logs))
}

// 仅核算迁移涉及的已知文件。WebView 缓存在新位置重建，无需遍历缓存目录。
pub(crate) fn data_usage(dir: &Path) -> Result<DataUsage> {
    let size = |path: PathBuf| -> Result<u64> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 => {
                Ok(m.len())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            _ => Err(Error::new("storage_path", "无法核验数据文件大小")),
        }
    };
    let database = |analysis: PathBuf| -> Result<u64> {
        let mut cache = 0u64;
        if analysis.try_exists()? && is_reparse_point(&analysis)? {
            return Err(Error::new("storage_path", "数据库目录包含重解析点"));
        }
        for name in DATABASE_FILES {
            cache = cache.saturating_add(size(analysis.join(name))?);
        }
        for name in crate::db::files::registered(&analysis.join("inventory.sqlite3"), false)? {
            for suffix in ["", "-journal", "-shm", "-wal"] {
                cache = cache.saturating_add(size(analysis.join(format!("{name}{suffix}")))?);
            }
        }
        Ok(cache)
    };
    Ok(DataUsage {
        analysis: database(dir.join("analysis"))?,
        cleanup: database(dir.join(CLEANUP_CACHE))?,
        logs: size(dir.join("activity.log"))?.saturating_add(size(dir.join("activity.previous.log"))?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TestDir;

    #[test]
    fn default_init_and_full_startup_migration_roundtrip() {
        let sandbox = TestDir::new("storage-migrate");
        let config_dir = sandbox.0.join("config");
        let custom_parent = sandbox.0.join("custom");
        fs::create_dir_all(&custom_parent).unwrap();

        // 1. Default init places data_dir == config_dir.
        let initial = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&initial.data_dir, &config_dir));
        assert!(initial.is_default_data_dir);

        // Populate settings, user-rules, SQLite DB (with WAL data), webview cache, and logs.
        fs::write(config_dir.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        fs::write(config_dir.join("user-rules.json"), "[]").unwrap();
        let analysis = config_dir.join("analysis");
        fs::create_dir_all(&analysis).unwrap();
        {
            let conn = Connection::open(analysis.join("inventory.sqlite3")).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE test_items(v TEXT); INSERT INTO test_items VALUES ('migrated-ok');",
            )
            .unwrap();
        }
        let payload = "snapshot-0123456789abcdef0123456789abcdef.sqlite3";
        {
            let db = Connection::open(analysis.join("inventory.sqlite3")).unwrap();
            db.execute_batch(
                "CREATE TABLE snapshot(id INTEGER PRIMARY KEY);
                CREATE TABLE snapshot_file(id INTEGER PRIMARY KEY,name TEXT,ready INTEGER);
                INSERT INTO snapshot VALUES(1); PRAGMA user_version=9;",
            )
            .unwrap();
            db.execute("INSERT INTO snapshot_file VALUES(1,?1,1)", [payload])
                .unwrap();
            let part = Connection::open(analysis.join(payload)).unwrap();
            part.execute_batch(
                "CREATE TABLE payload(id INTEGER PRIMARY KEY,name TEXT); PRAGMA user_version=9;",
            )
            .unwrap();
            part.execute("INSERT INTO payload VALUES(1,?1)", [payload])
                .unwrap();
        }
        fs::create_dir_all(config_dir.join("webview")).unwrap();
        fs::write(config_dir.join("webview").join("cache.bin"), b"wv").unwrap();
        fs::write(config_dir.join("activity.log"), b"log-line\n").unwrap();
        let cleanup = config_dir.join(CLEANUP_CACHE);
        fs::create_dir(&cleanup).unwrap();
        let cleanup_db = cleanup.join("inventory.sqlite3");
        Connection::open(&cleanup_db).unwrap().execute_batch("CREATE TABLE cleanup_only(id INTEGER);").unwrap();
        let database_bytes = fs::metadata(analysis.join("inventory.sqlite3"))
            .unwrap()
            .len()
            + fs::metadata(analysis.join(payload)).unwrap().len()
            + fs::metadata(&cleanup_db).unwrap().len();
        fs::write(analysis.join("unrelated.bin"), b"not part of the database").unwrap();
        assert_eq!(
            managed_file_sizes(&config_dir).unwrap(),
            (database_bytes, 9)
        );
        let (empty_target, _) =
            resolve_picked_dir(&custom_parent, &config_dir, &config_dir, 0).unwrap();
        assert!(same_path(
            &empty_target,
            &custom_parent.join(DEFAULT_SUBDIR)
        ));

        // Non-empty directory resolves to <picked>\DirLensData.
        fs::write(custom_parent.join("existing.txt"), b"keep-me").unwrap();
        let (resolved, _) =
            resolve_picked_dir(&custom_parent, &config_dir, &config_dir, 0).unwrap();
        assert!(same_path(&resolved, &custom_parent.join(DEFAULT_SUBDIR)));

        // Overlap is rejected.
        assert_eq!(
            validate_target(&config_dir.join("sub"), &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );

        // 2. Schedule migration and drop initial locks to simulate app restart.
        schedule_migration(&config_dir, &config_dir, Some(resolved.clone()), 0, true).unwrap();
        drop(initial);

        let migrated = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&migrated.data_dir, &resolved));
        assert!(!migrated.is_default_data_dir);
        assert!(migrated.notice.is_some());
        assert!(!config_dir.join("settings.json").exists());
        assert!(!config_dir.join("user-rules.json").exists());
        assert!(config_dir.join(STORAGE_FILE).is_file());
        assert_eq!(
            fs::read_to_string(resolved.join("settings.json")).unwrap(),
            r#"{"theme":"dark"}"#
        );
        assert_eq!(
            fs::read_to_string(resolved.join("user-rules.json")).unwrap(),
            "[]"
        );
        assert!(!analysis.join("inventory.sqlite3").exists());
        assert!(!analysis.join(payload).exists());
        assert!(resolved.join("analysis").join(payload).is_file());
        assert!(!cleanup_db.exists());
        assert!(Connection::open(resolved.join(CLEANUP_CACHE).join("inventory.sqlite3")).unwrap()
            .table_exists(None, "cleanup_only").unwrap());
        assert!(analysis.join("unrelated.bin").is_file());
        assert!(!config_dir.join("webview").exists());
        assert!(custom_parent.join("existing.txt").is_file());
        assert!(resolved.join(DATA_MARKER_FILE).is_file());
        assert!(resolved.join("activity.log").is_file());

        let conn = Connection::open(resolved.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM test_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "migrated-ok");
        drop(conn);

        // 3. Migrate back to default (config_dir).
        schedule_migration(&config_dir, &resolved, None, 0, true).unwrap();
        drop(migrated);
        let restored = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&restored.data_dir, &config_dir));
        assert!(restored.is_default_data_dir);
        assert!(!resolved.exists());
        assert_eq!(
            fs::read_to_string(config_dir.join("settings.json")).unwrap(),
            r#"{"theme":"dark"}"#
        );
        assert_eq!(
            fs::read_to_string(config_dir.join("user-rules.json")).unwrap(),
            "[]"
        );
        let conn = Connection::open(config_dir.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM test_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "migrated-ok");
    }

    #[test]
    fn legacy_import_copies_settings_rules_and_db_without_deleting_legacy() {
        let sandbox = TestDir::new("storage-legacy");
        let app_local = sandbox.0.join("AppDataLocal");
        let legacy_dir = app_local.join("local.folder-inspector.desktop");
        let config_dir = sandbox.0.join("UserHome").join(".dir-lens");
        fs::create_dir_all(legacy_dir.join("analysis")).unwrap();
        fs::write(legacy_dir.join("settings.json"), r#"{"theme":"light"}"#).unwrap();
        fs::write(legacy_dir.join("user-rules.json"), "[]").unwrap();
        {
            let conn =
                Connection::open(legacy_dir.join("analysis").join("inventory.sqlite3")).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE legacy(v TEXT); INSERT INTO legacy VALUES ('old-snap');",
            )
            .unwrap();
        }

        // 首次导入在配置已复制后遇到不可读的旧库，修复后仍应重新导入。
        let db = legacy_dir.join("analysis/inventory.sqlite3");
        let held = acquire_lock(&db).unwrap();
        assert!(
            initialize(
                config_dir.clone(),
                std::slice::from_ref(&legacy_dir),
                false,
                false
            )
            .is_err()
        );
        assert!(!config_dir.join("settings.json").exists());
        assert!(!config_dir.join("user-rules.json").exists());
        assert!(!config_dir.join("analysis/inventory.sqlite3").exists());
        drop(held);

        fs::copy(
            legacy_dir.join("settings.json"),
            config_dir.join("settings.json"),
        )
        .unwrap();
        let init = initialize(
            config_dir.clone(),
            std::slice::from_ref(&legacy_dir),
            false,
            false,
        )
        .unwrap();
        assert!(
            init.notice
                .as_deref()
                .is_some_and(|n| n.contains("已从旧目录"))
        );
        assert!(config_dir.join("settings.json").is_file());
        assert!(config_dir.join("user-rules.json").is_file());
        assert!(legacy_dir.join("settings.json").is_file());
        assert!(
            legacy_dir
                .join("analysis")
                .join("inventory.sqlite3")
                .is_file()
        );
        let conn = Connection::open(config_dir.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM legacy", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "old-snap");
    }

    #[test]
    fn legacy_import_from_appdata_dir_lens_preserves_custom_data_dir() {
        let sandbox = TestDir::new("storage-legacy-dirlens");
        let old_appdata = sandbox
            .0
            .join("AppDataLocal")
            .join("local.dir-lens.desktop");
        let custom_data = sandbox.0.join("CustomData");
        let config_dir = sandbox.0.join("UserHome").join(".dir-lens");
        fs::create_dir_all(&old_appdata).unwrap();
        fs::create_dir_all(&custom_data).unwrap();
        write_marker(&custom_data).unwrap();
        fs::write(old_appdata.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        save_config(
            &old_appdata,
            &StorageConfig {
                data_dir: Some(custom_data.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();

        let init = initialize(config_dir.clone(), &[old_appdata], false, false).unwrap();
        assert!(
            init.notice
                .as_deref()
                .is_some_and(|n| n.contains("已从旧目录"))
        );
        assert!(same_path(&init.data_dir, &custom_data));
        assert!(!init.is_default_data_dir);
        assert!(!config_dir.join("settings.json").exists());
        assert_eq!(
            fs::read_to_string(custom_data.join("settings.json")).unwrap(),
            r#"{"theme":"dark"}"#
        );
    }

    #[test]
    fn upgrade_moves_existing_preferences_from_config_dir_to_custom_data_dir() {
        let sandbox = TestDir::new("storage-sync-prefs");
        let config_dir = sandbox.0.join("config");
        let custom_data = sandbox.0.join("custom");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&custom_data).unwrap();
        write_marker(&custom_data).unwrap();
        fs::write(config_dir.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        fs::write(config_dir.join("user-rules.json"), r#"[{"id":"r1"}]"#).unwrap();
        fs::write(custom_data.join("settings.json"), r#"{"theme":"light"}"#).unwrap();
        save_config(
            &config_dir,
            &StorageConfig {
                data_dir: Some(custom_data.to_string_lossy().into_owned()),
                cleanup_dir: Some(config_dir.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();

        let paths = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&paths.data_dir, &custom_data));
        assert!(load_config(&config_dir).unwrap().0.cleanup_dir.is_none());
        assert!(config_dir.join("settings.json").exists());
        // Existing file in custom_data is never clobbered.
        assert_eq!(
            fs::read_to_string(custom_data.join("settings.json")).unwrap(),
            r#"{"theme":"light"}"#
        );
        // Missing file in custom_data is moved from config_dir.
        assert!(!config_dir.join("user-rules.json").exists());
        assert_eq!(
            fs::read_to_string(custom_data.join("user-rules.json")).unwrap(),
            r#"[{"id":"r1"}]"#
        );
    }

    #[test]
    fn missing_custom_dir_falls_back_without_erasing_configured_path() {
        let sandbox = TestDir::new("storage-fallback");
        let config_dir = sandbox.0.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        // Use a non-existent drive letter (Z:\ or Q:\) or invalid local path; pick a bogus UNC-like or missing drive:
        let missing = PathBuf::from(r"\\missing-server\share\DirLensData");
        let cfg = StorageConfig {
            data_dir: Some(missing.to_string_lossy().into_owned()),
            legacy_checked: true,
            ..Default::default()
        };
        save_config(&config_dir, &cfg).unwrap();
        let paths = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&paths.data_dir, &config_dir.join("fallback")));
        assert!(paths.is_default_data_dir);
        assert!(paths.error.is_some());
        let persisted = read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(
            persisted.data_dir.as_deref(),
            Some(r"\\missing-server\share\DirLensData")
        );
    }

    #[test]
    fn target_identity_and_interrupted_copy_survive_restart() {
        let sandbox = TestDir::new("storage-publish");
        let cfg = sandbox.0.join("config");
        let target = sandbox.0.join("target");
        let original = sandbox.0.join("original");
        fs::create_dir_all(cfg.join("analysis")).unwrap();
        let db = cfg.join("analysis/inventory.sqlite3");
        Connection::open(&db)
            .unwrap()
            .execute_batch("CREATE TABLE test(v TEXT);")
            .unwrap();
        fs::write(cfg.join("settings.json"), r#"{"theme":"light"}"#).unwrap();
        schedule_migration(&cfg, &cfg, Some(target.clone()), 0, true).unwrap();
        // 旧版本拒绝未知字段，且不能让它代为执行新计划。
        let check_pointer = || {
            let wire: serde_json::Value = read_json(&cfg.join(STORAGE_FILE)).unwrap().unwrap();
            assert!(
                wire.as_object()
                    .unwrap()
                    .keys()
                    .all(|k| matches!(k.as_str(), "dataDir" | "pendingCopy" | "legacyChecked"))
            );
            wire
        };
        assert!(check_pointer()["dataDir"].is_null());
        fs::rename(&target, &original).unwrap();
        fs::create_dir(&target).unwrap();
        write_marker(&target).unwrap();
        let restart = || initialize(cfg.clone(), &[], true, false).unwrap();
        assert!(restart().error.is_some());
        assert!(db.is_file() && read_pending(&cfg).is_some());
        assert!(!target.join("settings.json").exists());
        assert!(!target.join("analysis").exists());
        fs::rename(&target, sandbox.0.join("replacement")).unwrap();
        fs::rename(original, &target).unwrap();

        // 模拟所有文件已完成重命名、指引尚未切换时进程终止，跳过内存回滚。
        let mut plan = load_config(&cfg).unwrap().0;
        let mut files = PendingFiles {
            plan: Some((&cfg, &mut plan)),
            created: Vec::new(),
        };
        files.copy(&cfg, &target, &PREFERENCE_FILES).unwrap();
        files.database(&db, &target, false).unwrap();
        files.commit();
        assert_eq!(load_config(&cfg).unwrap().0.published.len(), 2);
        let sidecar = target.join("analysis/inventory.sqlite3-shm");
        fs::write(&sidecar, b"external").unwrap();
        assert!(cancel_migration(&cfg).is_err());
        assert_eq!(load_config(&cfg).unwrap().0.published.len(), 2);
        fs::remove_file(&sidecar).unwrap();
        // 模拟写完 state 后、切换指引前断电。CLI 必须继续读源，不能打开未发布副本。
        let state = StorageState {
            current: StorageConfig {
                data_dir: Some(target.to_string_lossy().into_owned()),
                data_id: Some("wrong-id".into()),
                ..Default::default()
            },
            previous: Some(plan),
        };
        write_json(&cfg.join(STORAGE_STATE), &state).unwrap();
        let readonly = || resolve_readonly_data_dir(Some(cfg.clone()));
        assert_eq!(readonly().unwrap().data_dir, cfg);
        write_pointer(&cfg, &state.current).unwrap();
        assert_eq!(readonly().unwrap_err().code, "storage_path");
        write_pointer(&cfg, &StorageConfig::default()).unwrap();
        fs::write(cfg.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        let result = restart();
        assert_eq!(result.data_dir, target, "{:?}", result.error);
        assert_eq!(
            fs::read_to_string(target.join("settings.json")).unwrap(),
            r#"{"theme":"dark"}"#
        );
        assert!(target.join("analysis/inventory.sqlite3").is_file());
        assert!(!db.exists());
        assert!(read_pending(&cfg).is_none());
        assert_eq!(
            check_pointer()["dataDir"],
            target.to_string_lossy().as_ref()
        );
    }

    #[test]
    fn interrupted_return_to_default_retries_only_with_the_original_source() {
        let sandbox = TestDir::new("storage-return");
        let cfg = sandbox.0.join("config");
        let source = sandbox.0.join("custom");
        let disconnected = sandbox.0.join("disconnected");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(source.join("analysis")).unwrap();
        write_marker(&source).unwrap();
        Connection::open(source.join("analysis/inventory.sqlite3"))
            .unwrap()
            .execute_batch("CREATE TABLE example(v TEXT); INSERT INTO example VALUES ('original');")
            .unwrap();
        fs::write(source.join("settings.json"), "{}").unwrap();
        fs::write(source.join("user-rules.json"), "[]").unwrap();
        save_config(
            &cfg,
            &StorageConfig {
                data_dir: Some(source.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();
        schedule_migration(&cfg, &source, None, 0, true).unwrap();
        fs::rename(&source, &disconnected).unwrap();
        let restart = || initialize(cfg.clone(), &[], true, false).unwrap();
        assert!(restart().error.is_some());
        assert!(!source.exists());
        assert!(read_pending(&cfg).is_some());

        // 同一盘符的新目录即使带有别的安装留下的标记，也不能接管。
        fs::create_dir_all(source.join("webview")).unwrap();
        let notes = source.join("webview/notes.txt");
        fs::write(&notes, "keep").unwrap();
        assert!(restart().error.is_some());
        assert!(!source.join(DATA_MARKER_FILE).exists());
        write_marker(&source).unwrap();
        assert!(restart().error.is_some());
        assert_eq!(fs::read_to_string(notes).unwrap(), "keep");
        fs::rename(&source, sandbox.0.join("unrelated")).unwrap();
        fs::rename(&disconnected, &source).unwrap();

        let held = acquire_lock(&source.join("user-rules.json")).unwrap();
        let failed = restart();
        assert!(failed.error.is_some());
        assert_eq!(failed.data_dir, source);
        assert!(!cfg.join("settings.json").exists());
        assert!(!cfg.join("analysis/inventory.sqlite3").exists());
        assert!(read_pending(&cfg).is_some());
        drop(failed);
        drop(held);

        let restored = restart();
        assert_eq!(restored.data_dir, cfg);
        assert!(restored.error.is_none());
        assert!(read_pending(&cfg).is_none());
        assert_eq!(
            fs::read_to_string(cfg.join("user-rules.json")).unwrap(),
            "[]"
        );
        let conn = Connection::open(cfg.join("analysis/inventory.sqlite3")).unwrap();
        let value: String = conn
            .query_row("SELECT v FROM example", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, "original");
    }

    #[test]
    fn readonly_backup_preserves_uncheckpointed_wal_without_modifying_source() {
        let sandbox = TestDir::new("storage-wal-backup");
        let src_dir = sandbox.0.join("src");
        let dst_dir = sandbox.0.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        let src_db = src_dir.join("inventory.sqlite3");
        let conn = Connection::open(&src_db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE items(v TEXT);
             INSERT INTO items VALUES ('wal-only-row');",
        )
        .unwrap();
        let wal = src_dir.join("inventory.sqlite3-wal");
        let wal_len_before = fs::metadata(&wal).unwrap().len();
        assert!(wal_len_before > 0);

        copy_sqlite_database(&src_db, &dst_dir, true, install_new).unwrap();
        assert_eq!(fs::metadata(&wal).unwrap().len(), wal_len_before);
        drop(conn);
        let dst_conn = Connection::open(dst_dir.join("inventory.sqlite3")).unwrap();
        let val: String = dst_conn
            .query_row("SELECT v FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(val, "wal-only-row");
    }

    #[test]
    fn deferred_cleanup_dir_removes_managed_files_on_next_startup() {
        let sandbox = TestDir::new("storage-deferred-cleanup");
        let config_dir = sandbox.0.join("config");
        let old_dir = sandbox.0.join("old-data");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(old_dir.join("analysis")).unwrap();
        fs::write(old_dir.join("analysis").join("inventory.sqlite3"), b"stale").unwrap();
        fs::write(old_dir.join(DATA_MARKER_FILE), b"dir-lens-data\n").unwrap();
        fs::write(old_dir.join("keep.txt"), b"user-file").unwrap();
        save_config(
            &config_dir,
            &StorageConfig {
                cleanup_dir: Some(old_dir.to_string_lossy().into_owned()),
                cleanup_id: Some(directory_id(&old_dir, &config_dir).unwrap()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();

        let saved = sandbox.0.join("original");
        fs::rename(&old_dir, &saved).unwrap();
        fs::create_dir_all(old_dir.join("webview")).unwrap();
        write_marker(&old_dir).unwrap();
        fs::write(old_dir.join("webview/notes.txt"), "keep").unwrap();
        drop(initialize(config_dir.clone(), &[], true, false).unwrap());
        assert!(old_dir.join("webview/notes.txt").is_file());
        fs::rename(&old_dir, sandbox.0.join("replacement")).unwrap();
        fs::rename(saved, &old_dir).unwrap();
        let _paths = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(!old_dir.join("analysis").exists());
        assert!(!old_dir.join(DATA_MARKER_FILE).exists());
        assert!(old_dir.join("keep.txt").is_file());
        assert!(load_config(&config_dir).unwrap().0.cleanup_dir.is_none());
    }

    #[test]
    fn validate_target_rejects_traversal_verbatim_and_preflight_conflicts() {
        let sandbox = TestDir::new("storage-validate");
        let config_dir = sandbox.0.join("config");
        let target = sandbox.0.join("target");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&target).unwrap();
        write_marker(&target).unwrap();

        let parent_traversal = sandbox.0.join("other").join("..").join("config");
        assert_eq!(
            validate_target(&parent_traversal, &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );
        let cur_dir = sandbox.0.join(".").join("target");
        assert_eq!(
            validate_target(&cur_dir, &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );
        let verbatim = PathBuf::from(format!(r"\\?\{}", target.display()));
        assert_eq!(
            validate_target(&verbatim, &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );

        // Preflight must catch conflicting settings/WAL files before restart.
        fs::write(config_dir.join("settings.json"), "{}").unwrap();
        fs::write(target.join("settings.json"), "{}").unwrap();
        assert_eq!(
            validate_target(&target, &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );
        fs::remove_file(target.join("settings.json")).unwrap();
        fs::create_dir_all(target.join("analysis")).unwrap();
        fs::write(target.join("analysis/inventory.sqlite3-wal"), b"wal").unwrap();
        assert_eq!(
            validate_target(&target, &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );
    }

    #[test]
    fn corrupt_storage_state_and_pointer_recover_without_resurrecting_plans() {
        let sandbox = TestDir::new("storage-recover");
        let config_dir = sandbox.0.join("config");
        let target = sandbox.0.join("target");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&target).unwrap();
        write_marker(&target).unwrap();

        save_config(
            &config_dir,
            &StorageConfig {
                pending_data_dir: Some(target.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();

        // Corrupt storage-state.json: startup must recover instead of failing.
        fs::write(config_dir.join(STORAGE_STATE), b"{not-json").unwrap();
        let recovered_state = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(recovered_state.error.is_some());
        assert!(same_path(&recovered_state.data_dir, &config_dir));
        drop(recovered_state);

        // Re-create a state with pending plan, then corrupt storage.json.
        save_config(
            &config_dir,
            &StorageConfig {
                pending_data_dir: Some(target.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();
        fs::write(config_dir.join(STORAGE_FILE), b"{corrupt").unwrap();
        let reset = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(reset.error.is_some());
        assert!(read_pending(&config_dir).is_none());
    }
}

include!("import.rs");
