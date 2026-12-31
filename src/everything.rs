use crate::model::{
    Attribution, Error, FileEntry, FilePage, FileSort, NativeRow, ProviderStatus, Result,
};
use libloading::os::windows::Library;
use std::{
    cell::Cell,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const FULL_PATH: u32 = 4;
const SIZE: u32 = 16;
const DATE_MODIFIED: u32 = 64;
const ATTRIBUTES: u32 = 256;
const NAME_ASC: u32 = 1;
const NAME_DESC: u32 = 2;
const PATH_ASC: u32 = 3;
const SIZE_ASC: u32 = 5;
const SIZE_DESC: u32 = 6;
const DATE_MODIFIED_ASC: u32 = 13;
const DATE_MODIFIED_DESC: u32 = 14;
const FIELD_FILE_SIZE: u32 = 1;
const FIELD_FOLDER_SIZE: u32 = 2;
const FIELD_DATE_MODIFIED: u32 = 4;
const FIELD_ATTRIBUTES: u32 = 6;
const WAIT: Duration = Duration::from_secs(12);
pub const FIRST_BATCH: u32 = 2048;
// 采集时原始页、解析页和正在写入的页可能重叠。补算只持有一页，保持原来的文件预算。
pub const BATCH: u32 = 8192;
const ROLLUP_BATCH: u32 = 16384;
type Reply = unsafe extern "system" fn(u32, WPARAM, LPARAM, u32) -> i32;

static ACTIVE_WORKER: AtomicBool = AtomicBool::new(false);

macro_rules! sdk {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        #[allow(non_snake_case)]
        struct Sdk { _dll: Library, $( $name: $ty, )+ }
        impl Drop for Sdk {
            fn drop(&mut self) {
                ACTIVE_WORKER.store(false, Ordering::Release);
            }
        }
        impl Sdk {
            fn load(path: &Path) -> Result<Self> {
                if !path.is_absolute() || !path.is_file() { return Err(Error::new("sdk_missing", "应用资源缺少 Everything64.dll")); }
                if ACTIVE_WORKER.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                    return Err(Error::new("sdk_busy", "Everything SDK 工作线程已在运行"));
                }
                // Search dependencies only in System32 and the fixed directory containing this absolute DLL.
                let loaded = unsafe {
                    Library::load_with_flags(path, 0x900)
                        .map_err(|e| Error::new("sdk_load", e.to_string()))
                        .and_then(|dll| {
                            Ok(Self { $( $name: *dll.get(concat!(stringify!($name), "\0").as_bytes()).map_err(|e| Error::new("sdk_load", e.to_string()))?, )+ _dll: dll })
                        })
                };
                if loaded.is_err() {
                    ACTIVE_WORKER.store(false, Ordering::Release);
                }
                loaded
            }
        }
    };
}
sdk! {
    Everything_SetSearchW: unsafe extern "system" fn(*const u16),
    Everything_SetMax: unsafe extern "system" fn(u32),
    Everything_SetOffset: unsafe extern "system" fn(u32),
    Everything_SetReplyWindow: unsafe extern "system" fn(HWND),
    Everything_SetReplyID: unsafe extern "system" fn(u32),
    Everything_SetSort: unsafe extern "system" fn(u32),
    Everything_SetRequestFlags: unsafe extern "system" fn(u32),
    Everything_QueryW: unsafe extern "system" fn(i32) -> i32,
    Everything_IsQueryReply: Reply,
    Everything_GetNumResults: unsafe extern "system" fn() -> u32,
    Everything_GetTotResults: unsafe extern "system" fn() -> u32,
    Everything_IsFileResult: unsafe extern "system" fn(u32) -> i32,
    Everything_IsFolderResult: unsafe extern "system" fn(u32) -> i32,
    Everything_IsVolumeResult: unsafe extern "system" fn(u32) -> i32,
    Everything_GetResultFullPathNameW: unsafe extern "system" fn(u32, *mut u16, u32) -> u32,
    Everything_GetResultListRequestFlags: unsafe extern "system" fn() -> u32,
    Everything_GetResultSize: unsafe extern "system" fn(u32, *mut i64) -> i32,
    Everything_GetResultDateModified: unsafe extern "system" fn(u32, *mut [u32; 2]) -> i32,
    Everything_GetResultAttributes: unsafe extern "system" fn(u32) -> u32,
    Everything_GetLastError: unsafe extern "system" fn() -> u32,
    Everything_GetMajorVersion: unsafe extern "system" fn() -> u32,
    Everything_GetMinorVersion: unsafe extern "system" fn() -> u32,
    Everything_GetRevision: unsafe extern "system" fn() -> u32,
    Everything_GetBuildNumber: unsafe extern "system" fn() -> u32,
    Everything_IsDBLoaded: unsafe extern "system" fn() -> i32,
    Everything_IsFileInfoIndexed: unsafe extern "system" fn(u32) -> i32,
    Everything_Reset: unsafe extern "system" fn(),
}
#[derive(Clone, Copy)]
struct Pending {
    id: u32,
    hwnd: HWND,
    max: u32,
    reply: Reply,
}
thread_local! {
    static PENDING: Cell<Option<Pending>> = const { Cell::new(None) };
    static REPLY_STATE: Cell<i8> = const { Cell::new(0) };
}

fn filetime_to_unix_ms(ft: [u32; 2]) -> Option<i64> {
    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    let ticks = (ft[0] as u64) | ((ft[1] as u64) << 32);
    (ticks != 0 && ticks != u64::MAX && ticks >= WINDOWS_TO_UNIX_EPOCH_100NS)
        .then(|| ((ticks - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000) as i64)
}

fn valid_reply(data: &[u8], max: u32) -> bool {
    let read = |offset: usize| -> Option<usize> {
        let end = offset.checked_add(4)?;
        Some(u32::from_le_bytes(data.get(offset..end)?.try_into().ok()?) as usize)
    };
    let (Some(n), Some(flags)) = (read(4), read(12)) else {
        return false;
    };
    let Some(header) = n.checked_mul(8).and_then(|bytes| bytes.checked_add(20)) else {
        return false;
    };
    if n > max as usize
        || header > data.len()
        || flags & !(FULL_PATH | SIZE | DATE_MODIFIED | ATTRIBUTES) as usize != 0
        || (n > 0 && flags & FULL_PATH as usize == 0)
    {
        return false;
    }
    let extra = if flags & SIZE as usize != 0 {
        8usize
    } else {
        0
    } + if flags & DATE_MODIFIED as usize != 0 {
        8
    } else {
        0
    } + if flags & ATTRIBUTES as usize != 0 {
        4
    } else {
        0
    };
    (0..n).all(|i| {
        let Some(ptr_offset) = i.checked_mul(8).and_then(|bytes| bytes.checked_add(24)) else {
            return false;
        };
        let offset = read(ptr_offset).unwrap_or(0);
        if offset < header {
            return false;
        }
        let Some(length) = read(offset) else {
            return false;
        };
        if length == 0 || length > 32767 {
            return false;
        }
        let Some(text_start) = offset.checked_add(4) else {
            return false;
        };
        let Some(end) = length
            .checked_mul(2)
            .and_then(|bytes| text_start.checked_add(bytes))
        else {
            return false;
        };
        let Some(tail_end) = end.checked_add(2).and_then(|v| v.checked_add(extra)) else {
            return false;
        };
        let Some(text) = data.get(text_start..end) else {
            return false;
        };
        data.get(end..tail_end)
            .is_some_and(|rest| rest.starts_with(&[0, 0]))
            && text.as_chunks::<2>().0.iter().all(|c| *c != [0, 0])
    })
}
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // The DLL's IsQueryReply copies the buffer but does not validate its offsets.
    if msg == WM_COPYDATA
        && lparam.0 != 0
        && let Some(active) = PENDING.get()
        && active.hwnd == hwnd
    {
        let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData == active.id as usize && REPLY_STATE.get() == 0 {
            let len = cds.cbData as usize;
            if len > 72 * 1024 * 1024 {
                REPLY_STATE.set(-2);
            } else if len < 20
                || cds.lpData.is_null()
                || !valid_reply(
                    unsafe { std::slice::from_raw_parts(cds.lpData.cast::<u8>(), len) },
                    active.max,
                )
            {
                REPLY_STATE.set(-1);
            } else if unsafe { (active.reply)(msg, wparam, lparam, active.id) } != 0 {
                REPLY_STATE.set(1);
                return LRESULT(1);
            } else {
                REPLY_STATE.set(-1);
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
fn reply_window() -> Result<HWND> {
    let class = w!("DirLens.EverythingSdk2.Reply");
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            lpszClassName: class,
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .map_err(|e| Error::new("reply_window", e.to_string()))
    }
}

#[derive(Debug)]
pub struct Batch {
    pub rows: Vec<NativeRow>,
    pub received: u32,
    pub total: u32,
}
impl Batch {
    pub fn file_page(
        self,
        parent: &Path,
        offset: u32,
        explain: impl Fn(&Path, Option<u32>) -> Attribution,
    ) -> Result<FilePage> {
        let mut total_bytes = Some(0_u128);
        let mut rows = Vec::with_capacity(self.rows.len());
        for row in self.rows {
            let name = row
                .path
                .file_name()
                .filter(|_| row.path.parent() == Some(parent));
            let Some(name) = name else {
                return Err(Error::new("sdk_scope", "SDK 返回了目标目录以外的文件"));
            };
            total_bytes = total_bytes
                .zip(row.bytes)
                .map(|(sum, bytes)| sum + bytes as u128);
            rows.push(FileEntry {
                name: name.to_string_lossy().into_owned(),
                path: row.path.to_string_lossy().into_owned(),
                bytes: row.bytes.map(|bytes| bytes.to_string()),
                size_state: if row.bytes.is_some() {
                    "indexed"
                } else {
                    "not_indexed"
                },
                attributes: row.attributes,
                modified: row.modified,
                attribution: explain(&row.path, row.attributes),
            });
        }
        let next = offset.saturating_add(self.received);
        Ok(FilePage {
            parent_path: parent.to_string_lossy().into_owned(),
            total_count: self.total,
            page_bytes: total_bytes.map(|bytes| bytes.to_string()),
            rows,
            next_offset: (self.received != 0 && next < self.total).then_some(next),
        })
    }
}

struct Query {
    search: Vec<u16>,
    offset: u32,
    max: u32,
    flags: u32,
    sort: u32,
    files: bool,
    require_size: bool,
}

impl Query {
    fn restrict_to_index(&mut self, indexed: impl Fn(u32) -> bool) -> Result<()> {
        // 每次发送都核对索引，避免采集中途关闭某个字段后由 Everything 逐项回读磁盘。
        let size = if self.files {
            FIELD_FILE_SIZE
        } else {
            FIELD_FOLDER_SIZE
        };
        for (flag, field) in [
            (SIZE, size),
            (DATE_MODIFIED, FIELD_DATE_MODIFIED),
            (ATTRIBUTES, FIELD_ATTRIBUTES),
        ] {
            if self.flags & flag != 0 && !indexed(field) {
                self.flags &= !flag;
            }
        }
        match self.sort {
            SIZE_ASC | SIZE_DESC if self.flags & SIZE == 0 => Err(Error::new(
                "file_size_unindexed",
                "Everything 未开启文件大小索引",
            )),
            PATH_ASC if self.require_size && self.flags & SIZE == 0 => Err(Error::new(
                "file_size_unindexed",
                "Everything 文件大小索引不可用，已停止补算",
            )),
            DATE_MODIFIED_ASC | DATE_MODIFIED_DESC if self.flags & DATE_MODIFIED == 0 => Err(
                Error::new("date_unindexed", "Everything 未开启修改日期索引"),
            ),
            _ => Ok(()),
        }
    }
}

fn path_search(prefix: &str, path: &Path) -> Vec<u16> {
    prefix
        .encode_utf16()
        .chain([34])
        .chain(path.as_os_str().encode_wide())
        .chain([34, 0])
        .collect()
}

pub(crate) fn cleanup_search(scope: &str, roots: &[PathBuf], minimum: i64) -> Vec<u16> {
    let all = || path_search("file: path:", Path::new(scope));
    // 根目录规则覆盖整盘，过多分支也会让 Everything 在每次翻页时重复做昂贵的路径匹配。
    if roots.len() > 8 {
        return all();
    }
    let mut query = format!(r#"file: path:"{scope}" <size:{minimum}..{}"#, i64::MAX);
    for root in roots {
        let Some(path) = root.to_str() else {
            return all();
        };
        if root.parent().is_none()
            || !crate::model::valid_absolute_path(path)
            || !crate::model::in_scope(scope, root)
            || path.contains('%')
        {
            return all();
        }
        query.push_str(&format!(r#"|path:"{path}\""#));
    }
    query.push('>');
    if query.len() > 4096 {
        return all();
    }
    query.encode_utf16().chain([0]).collect()
}

fn direct_file_search_with_prefix(prefix: &str, path: &Path) -> Vec<u16> {
    if !path
        .as_os_str()
        .encode_wide()
        .any(|unit| matches!(unit, 34 | 42 | 63))
    {
        return path_search(&format!("{prefix}parent:"), path);
    }
    regex_path_search(prefix, path, r"\\[^\\]+$")
}

fn regex_path_search(prefix: &str, path: &Path, suffix: &str) -> Vec<u16> {
    // Everything 1.4 treats ampersands literally and has no quote escape inside parent:"…".
    let mut search: Vec<_> = format!("{prefix}path:regex:\"^").encode_utf16().collect();
    for unit in path.as_os_str().encode_wide() {
        if unit == 34 {
            search.extend(r"\x22".encode_utf16());
        } else {
            if unit < 128 && br"\.^$|?*+()[]{}".contains(&(unit as u8)) {
                search.push(92);
            }
            search.push(unit);
        }
    }
    search.extend(suffix.encode_utf16().chain([34, 0]));
    search
}

fn direct_file_search(path: &Path) -> Vec<u16> {
    direct_file_search_with_prefix("file: case:", path)
}

fn subtree_path_with_sep(dir: &Path) -> PathBuf {
    let raw = dir.as_os_str().to_string_lossy();
    if raw.ends_with('\\') || raw.ends_with('/') {
        dir.to_path_buf()
    } else {
        let mut os = OsString::from(dir.as_os_str());
        os.push("\\");
        PathBuf::from(os)
    }
}

enum Request {
    Status(SyncSender<ProviderStatus>, Arc<AtomicBool>),
    Query {
        query: Query,
        cancel: Arc<AtomicBool>,
        started: SyncSender<()>,
        reply: SyncSender<Result<Batch>>,
    },
}
#[derive(Clone)]
pub struct Everything(
    SyncSender<Request>,
    Arc<AtomicBool>,
    Arc<Mutex<Option<JoinHandle<()>>>>,
);
impl Everything {
    pub fn disconnected() -> Self {
        let (tx, _) = mpsc::sync_channel(1);
        Self(tx, Arc::default(), Arc::default())
    }

    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        let handle = std::thread::Builder::new()
            .name("everything-sdk2".into())
            .spawn(move || run(rx, path))
            .expect("spawn Everything worker");
        Self(tx, Arc::default(), Arc::new(Mutex::new(Some(handle))))
    }

    pub fn shutdown(self) {
        let Everything(tx, _, handle) = self;
        drop(tx);
        if let Some(join) = handle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = join.join();
        }
    }
    pub fn status(&self) -> ProviderStatus {
        let (tx, rx) = mpsc::sync_channel(1);
        let queued = !self.1.swap(true, Ordering::AcqRel);
        if queued
            && self
                .0
                .try_send(Request::Status(tx, self.1.clone()))
                .is_err()
        {
            self.1.store(false, Ordering::Release);
        }
        if queued && let Ok(status) = rx.recv_timeout(Duration::from_secs(2)) {
            return status;
        }
        let mut status = ProviderStatus::new("busy");
        status.error = Some(Error::new(
            "provider_busy",
            "SDK 工作线程尚未返回；不会启动第二个工作线程",
        ));
        status
    }
    pub fn query(
        &self,
        root: &Path,
        offset: u32,
        folder_size: bool,
        attributes: bool,
        date_modified: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        self.request(
            Query {
                search: path_search("folder: path:", root),
                offset,
                max: if offset == 0 { FIRST_BATCH } else { BATCH },
                // Unindexed attributes make Everything fetch metadata per result.
                flags: FULL_PATH
                    | if attributes { ATTRIBUTES } else { 0 }
                    | if folder_size { SIZE } else { 0 }
                    | if date_modified { DATE_MODIFIED } else { 0 },
                sort: PATH_ASC,
                files: false,
                require_size: false,
            },
            cancel,
        )
    }
    pub(crate) fn query_branch(
        &self,
        root: &Path,
        files: bool,
        offset: u32,
        status: &ProviderStatus,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        // 必须同时命中目录本身，才能区分空目录和未被索引的路径。
        let (search, size) = if files {
            (
                path_search("file: case:path:", &subtree_path_with_sep(root)),
                status.file_size,
            )
        } else {
            (
                regex_path_search("folder: case:", root, r"(?:\\|$)"),
                status.folder_size,
            )
        };
        self.request(
            Query {
                search,
                offset,
                max: if files { ROLLUP_BATCH } else { BATCH },
                flags: FULL_PATH
                    | if size == Some(true) { SIZE } else { 0 }
                    | if status.attributes == Some(true) {
                        ATTRIBUTES
                    } else {
                        0
                    }
                    | if status.date_modified == Some(true) {
                        DATE_MODIFIED
                    } else {
                        0
                    },
                sort: PATH_ASC,
                files,
                require_size: files && size == Some(true),
            },
            cancel,
        )
    }
    pub fn query_direct_files(
        &self,
        dir: &Path,
        sort: FileSort,
        offset: u32,
        limit: u32,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        self.request(
            Query {
                search: direct_file_search(dir),
                offset,
                max: limit,
                flags: FULL_PATH | SIZE | DATE_MODIFIED | ATTRIBUTES,
                sort: match sort {
                    FileSort::SizeDesc => SIZE_DESC,
                    FileSort::SizeAsc => SIZE_ASC,
                    FileSort::NameAsc => NAME_ASC,
                    FileSort::NameDesc => NAME_DESC,
                    FileSort::DateModifiedDesc => DATE_MODIFIED_DESC,
                    FileSort::DateModifiedAsc => DATE_MODIFIED_ASC,
                },
                files: true,
                require_size: false,
            },
            cancel,
        )
    }
    pub(crate) fn cleanup_children(
        &self,
        dir: &Path,
        offset: u32,
        modified: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        // 规则中的目录大小写可能与索引不同，且只请求已开启索引的字段。
        // 先按路径前缀缩小范围，避免 parent: 在全索引逐项比较。调用方仍复核直接父目录。
        let search = match dir.to_str() {
            Some(path) if crate::model::valid_absolute_path(path) && !path.contains('%') => {
                path_search("file: path:", &subtree_path_with_sep(dir))
            }
            _ => direct_file_search_with_prefix("file: ", dir),
        };
        self.request(
            Query {
                search,
                offset,
                max: ROLLUP_BATCH,
                flags: FULL_PATH | SIZE | ATTRIBUTES | if modified { DATE_MODIFIED } else { 0 },
                sort: PATH_ASC,
                files: true,
                require_size: false,
            },
            cancel,
        )
    }
    pub fn largest_files(
        &self,
        root: &Path,
        date_modified: bool,
        attributes: bool,
    ) -> Result<Batch> {
        self.request(
            Query {
                search: path_search("file: path:", root),
                offset: 0,
                max: 1000,
                flags: FULL_PATH
                    | SIZE
                    | if date_modified { DATE_MODIFIED } else { 0 }
                    | if attributes { ATTRIBUTES } else { 0 },
                sort: SIZE_DESC,
                files: true,
                require_size: false,
            },
            Arc::new(AtomicBool::new(false)),
        )
    }

    pub fn query_direct_files_ext(
        &self,
        dir: &Path,
        ext: &str,
        max: u32,
        date_modified: bool,
        attributes: bool,
    ) -> Result<Batch> {
        let prefix = if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            format!("file: ext:{ext} ")
        } else {
            "file: ".to_owned()
        };
        let search = direct_file_search_with_prefix(&prefix, dir);
        self.request(
            Query {
                search,
                offset: 0,
                max,
                flags: FULL_PATH
                    | SIZE
                    | if date_modified { DATE_MODIFIED } else { 0 }
                    | if attributes { ATTRIBUTES } else { 0 },
                sort: SIZE_DESC,
                files: true,
                require_size: false,
            },
            Arc::new(AtomicBool::new(false)),
        )
    }

    pub fn query_subtree_files(
        &self,
        dir: &Path,
        ext_filter: Option<&str>,
        max: u32,
        date_modified: bool,
        attributes: bool,
    ) -> Result<Batch> {
        let bounded = subtree_path_with_sep(dir);
        let search = match ext_filter {
            Some(ext) if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                path_search(&format!("file: ext:{ext} path:"), &bounded)
            }
            _ => path_search("file: path:", &bounded),
        };
        self.request(
            Query {
                search,
                offset: 0,
                max,
                flags: FULL_PATH
                    | SIZE
                    | if date_modified { DATE_MODIFIED } else { 0 }
                    | if attributes { ATTRIBUTES } else { 0 },
                sort: SIZE_DESC,
                files: true,
                require_size: false,
            },
            Arc::new(AtomicBool::new(false)),
        )
    }

    pub fn query_all_files(
        &self,
        scope: &str,
        offset: u32,
        file_size: bool,
        attributes: bool,
        date_modified: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        let flags = FULL_PATH
            | if file_size { SIZE } else { 0 }
            | if attributes { ATTRIBUTES } else { 0 }
            | if date_modified { DATE_MODIFIED } else { 0 };
        self.index_batch(
            &path_search("file: path:", Path::new(scope)),
            offset,
            flags,
            true,
            4 * ROLLUP_BATCH,
            cancel,
        )
    }

    pub(crate) fn cleanup_directories(
        &self,
        scope: &str,
        offset: u32,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        self.index_batch(
            &path_search("folder: path:", Path::new(scope)),
            offset,
            FULL_PATH | ATTRIBUTES,
            false,
            ROLLUP_BATCH,
            cancel,
        )
    }

    pub(crate) fn cleanup_files(
        &self,
        search: &[u16],
        offset: u32,
        modified: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        let flags = FULL_PATH | SIZE | ATTRIBUTES | if modified { DATE_MODIFIED } else { 0 };
        // 文件预筛会在每次翻页时重新执行。适当扩大文件页，同时给预取和匹配各留一页空间。
        self.index_batch(search, offset, flags, true, 3 * BATCH, cancel)
    }

    fn index_batch(
        &self,
        search: &[u16],
        offset: u32,
        flags: u32,
        files: bool,
        mut max: u32,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        // 减少整卷 IPC 往返。超长路径使回复超限时仅重取当前页，格式或内容校验失败仍直接报错。
        loop {
            let result = self.request(
                Query {
                    search: search.to_vec(),
                    offset,
                    max,
                    flags,
                    sort: PATH_ASC,
                    files,
                    require_size: false,
                },
                cancel.clone(),
            );
            match result {
                Err(e) if e.code == "sdk_reply_size" && max > ROLLUP_BATCH => max /= 2,
                result => return result,
            }
        }
    }

    pub fn query_rollup(&self, scope: &str, offset: u32, cancel: Arc<AtomicBool>) -> Result<Batch> {
        self.request(
            Query {
                search: path_search("file: path:", Path::new(scope)),
                offset,
                max: ROLLUP_BATCH,
                flags: FULL_PATH | SIZE,
                sort: PATH_ASC,
                files: true,
                require_size: true,
            },
            cancel,
        )
    }
    fn request(&self, query: Query, cancel: Arc<AtomicBool>) -> Result<Batch> {
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .try_send(Request::Query {
                query,
                cancel: cancel.clone(),
                started: started_tx,
                reply: tx,
            })
            .map_err(|_| Error::new("provider_busy", "SDK 工作线程队列不可用"))?;
        match started_rx.recv_timeout(WAIT) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => {
                cancel.store(true, Ordering::Release);
                return Err(Error::new(
                    "provider_busy",
                    "SDK 工作线程正忙，排队超时，请稍后重试",
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::new("provider_busy", "SDK 工作线程不可用"));
            }
        }
        rx.recv_timeout(WAIT * 2 + Duration::from_secs(2))
            .map_err(|_| {
                cancel.store(true, Ordering::Release);
                Error::new(
                    "sdk_unconfirmed",
                    "应用已停止等待。SDK 仍未返回，底层取消未确认",
                )
            })?
    }
}

#[derive(Clone, Copy)]
enum State {
    Idle,
    Querying(u32),
    Cancelling(u32),
    Faulted,
}
struct Worker {
    hwnd: HWND,
    sdk: Sdk,
    sequence: u32,
    state: State,
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            (self.sdk.Everything_Reset)();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
fn run(rx: Receiver<Request>, path: PathBuf) {
    let mut worker = Sdk::load(&path).and_then(|sdk| {
        Ok(Worker {
            hwnd: reply_window()?,
            sdk,
            sequence: 0,
            state: State::Idle,
        })
    });
    while let Ok(request) = rx.recv() {
        pump();
        match request {
            Request::Status(reply, pending) => {
                let status = match &worker {
                    Ok(w) => w.status(),
                    Err(e) => {
                        let mut status = ProviderStatus::new(e.code);
                        status.error = Some(e.clone());
                        status
                    }
                };
                pending.store(false, Ordering::Release);
                let _ = reply.send(status);
            }
            Request::Query {
                query,
                cancel,
                started,
                reply,
            } => {
                let _ = started.send(());
                let result = match &mut worker {
                    Ok(w) => {
                        let mut query = query;
                        query
                            .restrict_to_index(|field| unsafe {
                                (w.sdk.Everything_IsFileInfoIndexed)(field) != 0
                                    && w.sdk_error() == 0
                            })
                            .and_then(|()| w.query(&query, &cancel))
                    }
                    Err(e) => Err(e.clone()),
                };
                let _ = reply.send(result);
            }
        }
    }
}
fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}
fn probe_ipc() -> std::result::Result<(), (&'static str, Error)> {
    let Ok(client) =
        (unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()) })
    else {
        return Err((
            "disconnected",
            Error::new(
                "ipc_unavailable",
                "当前会话未找到默认实例。客户端、命名实例、Lite 或 IPC 设置均可能影响连接",
            ),
        ));
    };
    let live = unsafe {
        SendMessageTimeoutW(
            client,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            700,
            None,
        )
    };
    if live.0 == 0 {
        return Err((
            "unavailable",
            Error::new("ipc_unavailable", "默认实例未响应 Win32 消息"),
        ));
    }
    Ok(())
}

impl Worker {
    fn sdk_error(&self) -> u32 {
        unsafe { (self.sdk.Everything_GetLastError)() }
    }
    fn status(&self) -> ProviderStatus {
        let mut status = ProviderStatus::new("unavailable");
        status.sdk_loaded = true;
        if matches!(self.state, State::Faulted) {
            status.state = "faulted";
            status.error = Some(Error::new(
                "sdk_unconfirmed",
                "替代查询未确认，重启应用后可重试",
            ));
            return status;
        }
        if let Err((state, err)) = probe_ipc() {
            status.state = state;
            status.error = Some(err);
            return status;
        }
        unsafe {
            (self.sdk.Everything_Reset)();
            let major = (self.sdk.Everything_GetMajorVersion)();
            if major == 0 {
                status.error = Some(Error::new(
                    "ipc_unavailable",
                    format!("Everything SDK 错误 {}", self.sdk_error()),
                ));
                return status;
            }
            let version = (
                major,
                (self.sdk.Everything_GetMinorVersion)(),
                (self.sdk.Everything_GetRevision)(),
                (self.sdk.Everything_GetBuildNumber)(),
            );
            status.version = Some(format!(
                "{}.{}.{}.{}",
                version.0, version.1, version.2, version.3
            ));
            if version < (1, 4, 1, 859) {
                status.state = "unsupported";
                return status;
            }
            let ready = (self.sdk.Everything_IsDBLoaded)() != 0;
            if !ready && self.sdk_error() != 0 {
                status.error = Some(Error::new(
                    "ipc_unavailable",
                    format!("Everything SDK 错误 {}", self.sdk_error()),
                ));
                return status;
            }
            status.db_loaded = Some(ready);
            status.state = if ready { "ready" } else { "loading" };
            if ready {
                let size = (self.sdk.Everything_IsFileInfoIndexed)(FIELD_FOLDER_SIZE) != 0;
                status.folder_size = (self.sdk_error() == 0).then_some(size);
                let size = (self.sdk.Everything_IsFileInfoIndexed)(FIELD_FILE_SIZE) != 0;
                status.file_size = (self.sdk_error() == 0).then_some(size);
                let attrs = (self.sdk.Everything_IsFileInfoIndexed)(FIELD_ATTRIBUTES) != 0;
                status.attributes = (self.sdk_error() == 0).then_some(attrs);
                let modified = (self.sdk.Everything_IsFileInfoIndexed)(FIELD_DATE_MODIFIED) != 0;
                status.date_modified = (self.sdk_error() == 0).then_some(modified);
            }
        }
        status
    }
    fn send(&mut self, query: &Query, cancelling: bool) -> Result<()> {
        probe_ipc().map_err(|(_, e)| e)?;
        loop {
            let nonce = unsafe { windows::Win32::System::Com::CoCreateGuid() }
                .map_err(|_| Error::new("sdk_unconfirmed", "无法生成回复 ID"))?
                .data1;
            if nonce != 0 && nonce != self.sequence {
                self.sequence = nonce;
                break;
            }
        }
        let id = self.sequence;
        self.state = if cancelling {
            State::Cancelling(id)
        } else {
            State::Querying(id)
        };
        REPLY_STATE.set(0);
        unsafe {
            (self.sdk.Everything_Reset)();
            (self.sdk.Everything_SetSearchW)(query.search.as_ptr());
            (self.sdk.Everything_SetMax)(query.max);
            (self.sdk.Everything_SetOffset)(query.offset);
            (self.sdk.Everything_SetSort)(query.sort);
            (self.sdk.Everything_SetRequestFlags)(query.flags);
            (self.sdk.Everything_SetReplyWindow)(self.hwnd);
            (self.sdk.Everything_SetReplyID)(id);
            PENDING.set(Some(Pending {
                id,
                hwnd: self.hwnd,
                max: query.max,
                reply: self.sdk.Everything_IsQueryReply,
            }));
            if (self.sdk.Everything_QueryW)(0) == 0 {
                return Err(Error::new(
                    "sdk_query",
                    format!("Everything SDK 错误 {}", self.sdk_error()),
                ));
            }
        }
        Ok(())
    }
    fn wait(&self, cancel: Option<&AtomicBool>) -> WaitResult {
        let deadline = Instant::now() + WAIT;
        let id = match self.state {
            State::Querying(id) | State::Cancelling(id) => id,
            _ => return WaitResult::Invalid,
        };
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return WaitResult::Cancelled;
            }
            pump();
            match (PENDING.get().map(|p| p.id), REPLY_STATE.get()) {
                (Some(active), 1) if active == id => return WaitResult::Reply,
                (_, -2) => return WaitResult::TooLarge,
                (_, -1) => return WaitResult::Invalid,
                _ if Instant::now() >= deadline => return WaitResult::Timeout,
                _ => {}
            }
            unsafe {
                MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
    fn query(&mut self, query: &Query, cancel: &AtomicBool) -> Result<Batch> {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::new("cancelled_before_send", "查询尚未发送"));
        }
        if matches!(self.state, State::Faulted) {
            return Err(Error::new("sdk_unconfirmed", "SDK 已隔离，需重启应用"));
        }
        let started = std::time::Instant::now();
        let sent = self.send(query, false);
        let result = match sent {
            Err(e) => Err(e),
            Ok(()) => match self.wait(Some(cancel)) {
                WaitResult::Reply => {
                    if !query.files {
                        crate::db::elapsed("sdk_wait_us", started);
                    }
                    let copying = std::time::Instant::now();
                    let res = self.copy(query, cancel);
                    if !query.files {
                        crate::db::elapsed("sdk_copy_us", copying);
                    }
                    res
                }
                WaitResult::TooLarge => Err(Error::new("sdk_reply_size", "SDK2 回复超过大小限制")),
                WaitResult::Invalid => Err(Error::new("sdk_reply", "SDK2 回复格式或字段无效")),
                reason => {
                    let outcome = self.send(&replacement_query(), true);
                    let confirmed = outcome.is_ok()
                        && matches!(self.wait(None), WaitResult::Reply)
                        && self.sdk_error() == 0;
                    if !confirmed {
                        self.state = State::Faulted;
                        Err(Error::new(
                            "sdk_unconfirmed",
                            if outcome.is_ok() {
                                "应用已停止等待，替代查询已发送，底层取消未确认"
                            } else {
                                "应用已停止等待，替代查询发送失败，底层取消未确认"
                            },
                        ))
                    } else if matches!(reason, WaitResult::Cancelled) {
                        Err(Error::new(
                            "cancelled_confirmed",
                            "已收到同一回复窗口的替代查询响应",
                        ))
                    } else {
                        Err(Error::new(
                            "timeout_cancelled",
                            "查询超时，已收到替代查询响应",
                        ))
                    }
                }
            },
        };
        PENDING.set(None);
        if !matches!(self.state, State::Faulted) {
            unsafe { (self.sdk.Everything_Reset)() };
            self.state = State::Idle;
        }
        result
    }
    fn copy(&self, query: &Query, cancel: &AtomicBool) -> Result<Batch> {
        unsafe {
            if self.sdk_error() != 0 {
                return Err(Error::new(
                    "sdk_reply",
                    format!("Everything SDK 错误 {}", self.sdk_error()),
                ));
            }
            let received = (self.sdk.Everything_GetNumResults)();
            let total = (self.sdk.Everything_GetTotResults)();
            let flags = (self.sdk.Everything_GetResultListRequestFlags)();
            if received > query.max || (received > 0 && flags != query.flags) {
                return Err(Error::new("sdk_reply", "SDK2 回复数量或字段无效"));
            }
            let mut rows = Vec::with_capacity(received as usize);
            let mut buf = Vec::new();
            for index in 0..received {
                if cancel.load(Ordering::Acquire) {
                    return Err(Error::new("cancelled_after_reply", "已停止读取 SDK 回复"));
                }
                let expected = if query.files {
                    (self.sdk.Everything_IsFileResult)(index) != 0
                } else {
                    (self.sdk.Everything_IsFolderResult)(index) != 0
                        || (self.sdk.Everything_IsVolumeResult)(index) != 0
                };
                if !expected {
                    return Err(Error::new("sdk_reply", "SDK2 回复包含错误的条目类型"));
                }
                let len =
                    (self.sdk.Everything_GetResultFullPathNameW)(index, std::ptr::null_mut(), 0);
                if !(1..=32767).contains(&len) {
                    return Err(Error::new("sdk_reply", "SDK 返回无效宽字符路径长度"));
                }
                buf.resize(len as usize + 1, 0);
                let copied =
                    (self.sdk.Everything_GetResultFullPathNameW)(index, buf.as_mut_ptr(), len + 1);
                if copied != len || buf[len as usize] != 0 {
                    return Err(Error::new("sdk_reply", "SDK 路径长度变化"));
                }
                let mut size = -1;
                let bytes = (flags & SIZE != 0
                    && (self.sdk.Everything_GetResultSize)(index, &mut size) != 0
                    && size >= 0)
                    .then_some(size);
                let mut ft = [0_u32; 2];
                let modified = (flags & DATE_MODIFIED != 0
                    && (self.sdk.Everything_GetResultDateModified)(index, &mut ft) != 0)
                    .then(|| filetime_to_unix_ms(ft))
                    .flatten();
                let attrs = if flags & ATTRIBUTES != 0 {
                    (self.sdk.Everything_GetResultAttributes)(index)
                } else {
                    u32::MAX
                };
                rows.push(NativeRow {
                    path: PathBuf::from(OsString::from_wide(&buf[..len as usize])),
                    bytes,
                    attributes: (attrs != u32::MAX).then_some(attrs),
                    modified,
                });
            }
            Ok(Batch {
                rows,
                total,
                received,
            })
        }
    }
}
fn replacement_query() -> Query {
    Query {
        search: "folder:regex:^$".encode_utf16().chain([0]).collect(),
        offset: 0,
        max: 0,
        flags: FULL_PATH,
        sort: PATH_ASC,
        files: false,
        require_size: false,
    }
}
enum WaitResult {
    Reply,
    TooLarge,
    Cancelled,
    Timeout,
    Invalid,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TestDir, in_scope};

    #[test]
    fn cleanup_search_covers_large_files_and_all_target_subtrees() {
        let query = |roots: &[PathBuf]| {
            let encoded = cleanup_search(r"D:\", roots, 2097152);
            String::from_utf16(&encoded[..encoded.len() - 1]).unwrap()
        };
        assert_eq!(
            query(&[r"d:\chat files".into()]),
            r#"file: path:"D:\" <size:2097152..9223372036854775807|path:"d:\chat files\">"#
        );
        for root in [r"D:\", r"C:\other", r"D:\%temp%", r"D:\bad|query"] {
            assert_eq!(query(&[root.into()]), r#"file: path:"D:\""#);
        }
    }

    #[test]
    fn rejects_truncated_or_inconsistent_sdk_buffers() {
        let mut empty = vec![0; 20];
        assert!(valid_reply(&empty, 0));
        empty[4] = 1;
        assert!(!valid_reply(&empty, 0));
        assert!(!valid_reply(&empty, 1));
    }

    #[test]
    fn converts_filetime_and_validates_date_modified_reply() {
        assert_eq!(filetime_to_unix_ms([0, 0]), None);
        assert_eq!(filetime_to_unix_ms([u32::MAX, u32::MAX]), None);
        // 1969-12-31 (before Unix epoch)
        assert_eq!(filetime_to_unix_ms([0xD53E_8000, 0x019D_B1DD]), None);
        // Exact Unix epoch 1970-01-01T00:00:00Z = 116_444_736_000_000_000 (0x019DB1DED53E8000)
        assert_eq!(filetime_to_unix_ms([0xD53E_8000, 0x019D_B1DE]), Some(0));
        // 2025-01-01T00:00:00Z (1735689600000 ms)
        let ticks = 116_444_736_000_000_000_u64 + 1_735_689_600_000_u64 * 10_000;
        assert_eq!(
            filetime_to_unix_ms([ticks as u32, (ticks >> 32) as u32]),
            Some(1_735_689_600_000)
        );

        let mut buf = vec![0_u8; 28];
        buf[4..8].copy_from_slice(&1_u32.to_le_bytes());
        buf[12..16].copy_from_slice(&(FULL_PATH | DATE_MODIFIED).to_le_bytes());
        buf[24..28].copy_from_slice(&28_u32.to_le_bytes());
        let name: Vec<u16> = "C:\\a".encode_utf16().collect();
        buf.extend_from_slice(&(name.len() as u32).to_le_bytes());
        for ch in name {
            buf.extend_from_slice(&ch.to_le_bytes());
        }
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(&[0_u8; 8]);
        assert!(valid_reply(&buf, 1));
        buf.pop();
        assert!(!valid_reply(&buf, 1));
    }

    #[test]
    fn missing_index_fields_are_never_requested_or_used_for_sorting() {
        let mut query = Query {
            flags: FULL_PATH | SIZE | DATE_MODIFIED | ATTRIBUTES,
            ..replacement_query()
        };
        query
            .restrict_to_index(|field| field == FIELD_FILE_SIZE)
            .unwrap();
        assert_eq!(query.flags, FULL_PATH);
        query.files = true;
        query.require_size = true;
        query.sort = NAME_ASC;
        query.flags |= SIZE | DATE_MODIFIED | ATTRIBUTES;
        query.restrict_to_index(|_| false).unwrap();
        assert_eq!(query.flags, FULL_PATH);
        for sort in [
            SIZE_ASC,
            SIZE_DESC,
            DATE_MODIFIED_ASC,
            DATE_MODIFIED_DESC,
            PATH_ASC,
        ] {
            query.sort = sort;
            assert!(query.restrict_to_index(|_| false).is_err());
        }
    }

    #[test]
    fn parent_search_preserves_native_units_and_escapes_quotes() {
        let query = |path| String::from_utf16(&direct_file_search(Path::new(path))).unwrap();
        assert_eq!(query("C:\\"), "file: case:parent:\"C:\\\"\0");
        assert_eq!(
            query("C:\\中文 空格 & 目录"),
            "file: case:parent:\"C:\\中文 空格 & 目录\"\0"
        );
        assert_eq!(
            query("C:\\中文 (a)\"b"),
            concat!(
                r#"file: case:path:regex:"^C:\\中文 \(a\)\x22b\\[^\\]+$""#,
                "\0"
            )
        );
        let path = PathBuf::from(OsString::from_wide(&[69, 58, 92, 0xd800]));
        assert!(direct_file_search(&path).ends_with(&[69, 58, 92, 0xd800, 34, 0]));
    }

    // DLL 全局只有一个查询上下文，测试结束必须等待其线程真正释放。
    static SDK_TEST: Mutex<()> = Mutex::new(());

    #[test]
    #[ignore = "requires a real Everything index with file sizes"]
    fn real_sdk_large_file_ranking() {
        let _guard = SDK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/everything/Everything64.dll");
        let sdk = Everything::spawn(dll);
        let status = sdk.status();
        assert_eq!(status.state, "ready");
        let root = Path::new("C:\\");
        let batch = sdk
            .largest_files(
                root,
                status.date_modified == Some(true),
                status.attributes == Some(true),
            )
            .unwrap();
        assert!((1..=1000).contains(&batch.rows.len()));
        assert!(batch.rows.iter().all(|row| row.path.starts_with(root)));
        assert!(batch.rows[0].bytes.is_some_and(|size| size > 0));
        assert!(
            batch
                .rows
                .windows(2)
                .all(|pair| pair[0].bytes >= pair[1].bytes)
        );
        sdk.shutdown();
    }

    #[test]
    #[ignore = "requires indexed C: and workspace paths in the real default Everything instance"]
    fn real_sdk_direct_file_queries() {
        let _guard = SDK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/everything/Everything64.dll");
        let sdk = Everything::spawn(dll);
        let status = sdk.status();
        assert_eq!(status.state, "ready");
        let query = |dir: &Path, sort, offset, limit| {
            sdk.query_direct_files(dir, sort, offset, limit, Arc::new(AtomicBool::new(false)))
                .unwrap()
                .file_page(dir, offset, |_, _| Attribution::default())
                .unwrap()
        };
        let start = Instant::now();
        let root = query(Path::new("C:\\"), FileSort::SizeDesc, 0, 200);
        eprintln!(
            "parent=C:\\ elapsed_ms={} count={} provider={status:?}",
            start.elapsed().as_millis(),
            root.total_count
        );
        assert!(root.total_count > 0);
        assert!(root.rows.windows(2).all(|pair| {
            let size = |row: &FileEntry| {
                row.bytes
                    .as_deref()
                    .map(|bytes| bytes.parse::<u64>().unwrap())
            };
            size(&pair[0]) >= size(&pair[1])
        }));
        for dir in ["C:\\Windows", "C:\\Program Files"] {
            let page = query(Path::new(dir), FileSort::NameAsc, 0, 200);
            eprintln!("parent={dir} count={}", page.total_count);
            assert!(page.total_count > 0);
        }
        let quote = query(
            Path::new("C:\\Windows\" | parent:C:\\"),
            FileSort::NameAsc,
            0,
            200,
        );
        assert_eq!(quote.total_count, 0);

        let temporary = TestDir::new("sdk-files");
        let dir = temporary.0.join("中文 空格 & 目录 (a)[1]+");
        std::fs::create_dir(temporary.0.join("中文 空格 & 目录 (a)[1]+2")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), [0; 3]).unwrap();
        std::fs::write(dir.join("b.dat"), [0; 17]).unwrap();
        std::fs::create_dir(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested").join("ignored.txt"), [0; 40]).unwrap();
        let deadline = Instant::now() + WAIT;
        let first = loop {
            let page = query(&dir, FileSort::SizeDesc, 0, 1);
            if page.total_count >= 2 || Instant::now() >= deadline {
                break page;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        eprintln!(
            "parent=中文 空格 & 目录 count={} first_page_bytes={:?}",
            first.total_count, first.page_bytes
        );
        assert_eq!(first.total_count, 2);
        assert_eq!(first.rows[0].name, "b.dat");
        assert_eq!(first.page_bytes.as_deref(), Some("17"));
        assert_eq!(first.next_offset, Some(1));
        let second = query(&dir, FileSort::SizeDesc, first.next_offset.unwrap(), 1);
        assert_eq!(second.rows[0].name, "a.txt");
        assert_eq!(second.page_bytes.as_deref(), Some("3"));
        assert_eq!(second.next_offset, None);
        let named = query(&dir, FileSort::NameAsc, 0, 2);
        assert_eq!(named.rows[0].name, "a.txt");
        assert_eq!(named.page_bytes.as_deref(), Some("20"));
        let branch = |files| {
            sdk.query_branch(&dir, files, 0, &status, Arc::new(AtomicBool::new(false)))
                .unwrap()
        };
        let dirs = branch(false);
        assert_eq!(dirs.total, 2);
        assert!(dirs.rows.iter().any(|r| r.path == dir));
        assert!(dirs.rows.iter().any(|r| r.path == dir.join("nested")));
        let files = branch(true);
        assert_eq!(files.total, 3);
        assert!(files.rows.iter().all(|r| r.path.starts_with(&dir)));
        sdk.shutdown();
    }

    #[test]
    #[ignore = "requires a controlled real Everything process on a Windows test desktop"]
    fn real_sdk_reports_controlled_state() {
        let _guard = SDK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let expected = std::env::var("DIR_LENS_EXPECT_SDK_STATE")
            .or_else(|_| std::env::var("FOLDER_INSPECTOR_EXPECT_SDK_STATE"))
            .expect("set the expected SDK state");
        let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/everything/Everything64.dll");
        let sdk = Everything::spawn(dll);
        let start = Instant::now();
        let status = loop {
            let status = sdk.status();
            if status.state == expected || start.elapsed() >= WAIT {
                break status;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        eprintln!(
            "time_ms={} provider={status:?}",
            start.elapsed().as_millis()
        );
        assert_eq!(status.state, expected);
        assert!(status.sdk_loaded);
        match expected.as_str() {
            "loading" => {
                assert!(status.version.is_some());
                assert_eq!(status.db_loaded, Some(false));
                assert!(status.error.is_none());
            }
            "ready" => {
                let root = PathBuf::from(
                    std::env::var_os("DIR_LENS_SDK_SIZED_ROOT")
                        .or_else(|| std::env::var_os("FOLDER_INSPECTOR_SDK_SIZED_ROOT"))
                        .expect("size fixture root"),
                );
                assert_eq!(status.db_loaded, Some(true));
                assert_eq!(status.folder_size, Some(true));
                let batch = sdk
                    .query(
                        &root,
                        0,
                        true,
                        status.attributes == Some(true),
                        status.date_modified == Some(true),
                        Arc::new(AtomicBool::new(false)),
                    )
                    .unwrap();
                let fixture = root.join("known-size");
                assert!(batch.rows.iter().any(|row| {
                    std::os::windows::ffi::OsStrExt::encode_wide(row.path.as_os_str()).eq(
                        std::os::windows::ffi::OsStrExt::encode_wide(fixture.as_os_str()),
                    ) && row.bytes == Some(4096)
                }));
            }
            "unavailable" => {
                assert!(start.elapsed() < Duration::from_secs(3));
                assert_eq!(status.error.unwrap().code, "ipc_unavailable");
            }
            _ => panic!("unsupported controlled state: {expected}"),
        }
        sdk.shutdown();
    }

    #[test]
    #[ignore = "requires an actual default-instance Everything 1.4.1.859+ client in this Windows session"]
    fn real_sdk_queries_scopes_and_replaces_pending_reply() {
        let _guard = SDK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/everything/Everything64.dll");
        let missing = Everything::spawn(dll.with_file_name("missing-sdk-for-test.dll")).status();
        assert_eq!(missing.state, "sdk_missing");
        let sdk = Everything::spawn(dll.clone());
        let status = sdk.status();
        eprintln!("provider={status:?}");
        assert_eq!(status.state, "ready");
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| {
                sdk.query(
                    Path::new("C:\\"),
                    0,
                    status.folder_size == Some(true),
                    status.attributes == Some(true),
                    status.date_modified == Some(true),
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap()
            });
            let b = scope.spawn(|| {
                sdk.query(
                    Path::new("E:\\"),
                    0,
                    status.folder_size == Some(true),
                    status.attributes == Some(true),
                    status.date_modified == Some(true),
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap()
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        eprintln!(
            "C: first={} total={} E: first={} total={}",
            a.received, a.total, b.received, b.total
        );
        assert!(a.total > 0);
        assert_eq!(a.received, FIRST_BATCH.min(a.total));
        let clock = Instant::now();
        let large = sdk
            .query(
                Path::new("C:\\"),
                a.received,
                status.folder_size == Some(true),
                status.attributes == Some(true),
                status.date_modified == Some(true),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        eprintln!(
            "C: next_batch={} elapsed_ms={}",
            large.received,
            clock.elapsed().as_millis()
        );
        assert_eq!(
            large.received,
            BATCH.min(large.total.saturating_sub(a.received))
        );
        if status.folder_size == Some(false) {
            assert!(a.rows.iter().all(|row| row.bytes.is_none()));
        }
        assert!(
            a.rows
                .iter()
                .all(|r| in_scope("C:\\", &r.path) || r.path == Path::new("C:"))
        );
        assert!(
            b.rows
                .iter()
                .all(|r| in_scope("E:\\", &r.path) || r.path == Path::new("E:"))
        );
        sdk.shutdown();
        let mut worker = Worker {
            hwnd: reply_window().unwrap(),
            sdk: Sdk::load(&dll).unwrap(),
            sequence: 0,
            state: State::Idle,
        };
        let mut query = Query {
            search: path_search("folder: path:", Path::new("C:\\")),
            ..replacement_query()
        };
        query.max = BATCH;
        worker.send(&query, false).unwrap();
        let previous = worker.sequence;
        assert!(matches!(
            worker.wait(Some(&AtomicBool::new(true))),
            WaitResult::Cancelled
        ));
        let mut replacement = replacement_query();
        worker.send(&replacement, true).unwrap();
        assert_ne!(worker.sequence, previous);
        assert!(matches!(worker.wait(None), WaitResult::Reply));
        let active = AtomicBool::new(false);
        assert_eq!(worker.copy(&replacement, &active).unwrap().received, 0);
        query.max = 1;
        let next = worker.query(&query, &active).unwrap();
        assert_eq!(next.received, 1);
        replacement.max = 1;
        let empty = worker.query(&replacement, &active).unwrap();
        assert_eq!(empty.total, 0);
        if let Some(root) = std::env::var_os("DIR_LENS_TEST_PATH")
            .or_else(|| std::env::var_os("FOLDER_INSPECTOR_TEST_PATH"))
        {
            let dir = root.encode_wide().collect::<Vec<_>>();
            assert!(dir.len() > 260);
            let root = PathBuf::from(root);
            query.search = path_search("folder: path:", &root);
            query.max = BATCH;
            let result = worker.query(&query, &active).unwrap();
            assert!(result.rows.iter().any(|row| row.path == root));
        }
    }
}
