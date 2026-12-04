use crate::model::{Error, NativeRow, ProviderStatus, Result};
use libloading::os::windows::Library;
use std::{
    cell::Cell,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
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
const ATTRIBUTES: u32 = 256;
const PATH_ASC: u32 = 3;
const FIELD_FOLDER_SIZE: u32 = 2;
const FIELD_ATTRIBUTES: u32 = 6;
const WAIT: Duration = Duration::from_secs(12);
pub const BATCH: u32 = 1024;
type Reply = unsafe extern "system" fn(u32, WPARAM, LPARAM, u32) -> i32;

macro_rules! sdk {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        #[allow(non_snake_case)]
        struct Sdk { _dll: Library, $( $name: $ty, )+ }
        impl Sdk {
            fn load(path: &Path) -> Result<Self> {
                if !path.is_absolute() || !path.is_file() { return Err(Error::new("sdk_missing", "应用资源缺少 Everything64.dll")); }
                // Search dependencies only in System32 and the fixed directory containing this absolute DLL.
                unsafe {
                    let dll = Library::load_with_flags(path, 0x900).map_err(|e| Error::new("sdk_load", e.to_string()))?;
                    Ok(Self { $( $name: *dll.get(concat!(stringify!($name), "\0").as_bytes()).map_err(|e| Error::new("sdk_load", e.to_string()))?, )+ _dll: dll })
                }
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
    Everything_IsFolderResult: unsafe extern "system" fn(u32) -> i32,
    Everything_IsVolumeResult: unsafe extern "system" fn(u32) -> i32,
    Everything_GetResultFullPathNameW: unsafe extern "system" fn(u32, *mut u16, u32) -> u32,
    Everything_GetResultListRequestFlags: unsafe extern "system" fn() -> u32,
    Everything_GetResultSize: unsafe extern "system" fn(u32, *mut i64) -> i32,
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

fn valid_reply(data: &[u8], max: u32) -> bool {
    let read = |offset: usize| -> Option<usize> {
        Some(u32::from_le_bytes(data.get(offset..offset + 4)?.try_into().ok()?) as usize)
    };
    let (Some(n), Some(flags)) = (read(4), read(12)) else {
        return false;
    };
    let header = 20 + n * 8;
    if n > max as usize
        || header > data.len()
        || flags & !(FULL_PATH | SIZE | ATTRIBUTES) as usize != 0
        || (n > 0 && flags & FULL_PATH as usize == 0)
    {
        return false;
    }
    (0..n).all(|i| {
        let offset = read(24 + i * 8).unwrap_or(0);
        if offset < header {
            return false;
        }
        let Some(length) = read(offset) else {
            return false;
        };
        if length == 0 || length > 32767 {
            return false;
        }
        let end = offset + 4 + length * 2;
        let extra = if flags & SIZE as usize != 0 { 8 } else { 0 }
            + if flags & ATTRIBUTES as usize != 0 {
                4
            } else {
                0
            };
        let Some(text) = data.get(offset + 4..end) else {
            return false;
        };
        data.get(end..end + 2 + extra)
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
            if !(20..=72 * 1024 * 1024).contains(&len)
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
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
fn reply_window() -> Result<HWND> {
    let class = w!("FolderInspector.EverythingSdk2.Reply");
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
enum Request {
    Status(SyncSender<ProviderStatus>),
    Query {
        search: Vec<u16>,
        offset: u32,
        max: u32,
        folder_size: bool,
        cancel: Arc<AtomicBool>,
        reply: SyncSender<Result<Batch>>,
    },
}
#[derive(Clone)]
pub struct Everything(SyncSender<Request>);
impl Everything {
    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("everything-sdk2".into())
            .spawn(move || run(rx, path))
            .expect("spawn Everything worker");
        Self(tx)
    }
    pub fn status(&self) -> ProviderStatus {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.0.try_send(Request::Status(tx)).is_ok()
            && let Ok(status) = rx.recv_timeout(Duration::from_secs(2))
        {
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
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        use std::ffi::OsStr;
        let search = OsStr::new("folder: path:\"")
            .encode_wide()
            .chain(root.as_os_str().encode_wide())
            .chain([34, 0])
            .collect();
        self.request(search, offset, BATCH, folder_size, cancel)
    }
    fn request(
        &self,
        search: Vec<u16>,
        offset: u32,
        max: u32,
        folder_size: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Batch> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .try_send(Request::Query {
                search,
                offset,
                max,
                folder_size,
                cancel: cancel.clone(),
                reply: tx,
            })
            .map_err(|_| Error::new("provider_busy", "SDK 工作线程队列不可用"))?;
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
    sdk: Sdk,
    hwnd: HWND,
    sequence: u32,
    state: State,
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
fn run(rx: Receiver<Request>, path: PathBuf) {
    let mut worker = Sdk::load(&path).and_then(|sdk| {
        Ok(Worker {
            sdk,
            hwnd: reply_window()?,
            sequence: 0,
            state: State::Idle,
        })
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(Request::Status(reply)) => {
                let status = match &worker {
                    Ok(w) => w.status(),
                    Err(e) => {
                        let mut status = ProviderStatus::new(e.code);
                        status.error = Some(e.clone());
                        status
                    }
                };
                let _ = reply.send(status);
            }
            Ok(Request::Query {
                search,
                offset,
                max,
                folder_size,
                cancel,
                reply,
            }) => {
                let result = match &mut worker {
                    Ok(w) => w.query(&search, offset, max, folder_size, &cancel, &rx),
                    Err(e) => Err(e.clone()),
                };
                let _ = reply.send(result);
            }
            Err(RecvTimeoutError::Timeout) => pump(),
            Err(RecvTimeoutError::Disconnected) => break,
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
        let Ok(client) =
            (unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()) })
        else {
            status.state = "disconnected";
            status.error = Some(Error::new(
                "ipc_unavailable",
                "当前会话未找到默认实例。客户端、命名实例、Lite 或 IPC 设置均可能影响连接",
            ));
            return status;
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
            status.error = Some(Error::new("ipc_unavailable", "默认实例未响应 Win32 消息"));
            return status;
        }
        unsafe {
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
                let attrs = (self.sdk.Everything_IsFileInfoIndexed)(FIELD_ATTRIBUTES) != 0;
                status.attributes = (self.sdk_error() == 0).then_some(attrs);
            }
        }
        status
    }
    fn send(
        &mut self,
        search: &[u16],
        offset: u32,
        max: u32,
        flags: u32,
        cancelling: bool,
    ) -> Result<()> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| Error::new("sdk_unconfirmed", "回复 ID 已耗尽"))?;
        let id = self.sequence;
        self.state = if cancelling {
            State::Cancelling(id)
        } else {
            State::Querying(id)
        };
        REPLY_STATE.set(0);
        unsafe {
            (self.sdk.Everything_Reset)();
            (self.sdk.Everything_SetSearchW)(search.as_ptr());
            (self.sdk.Everything_SetMax)(max);
            (self.sdk.Everything_SetOffset)(offset);
            (self.sdk.Everything_SetSort)(PATH_ASC);
            (self.sdk.Everything_SetRequestFlags)(flags);
            (self.sdk.Everything_SetReplyWindow)(self.hwnd);
            (self.sdk.Everything_SetReplyID)(id);
            PENDING.set(Some(Pending {
                id,
                hwnd: self.hwnd,
                max,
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
    fn wait(&self, cancel: Option<&AtomicBool>, rx: &Receiver<Request>) -> WaitResult {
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
                (_, -1) => return WaitResult::Invalid,
                _ if Instant::now() >= deadline => return WaitResult::Timeout,
                _ => {}
            }
            // The queue may contain another query. Only the active worker consumes it after this exchange.
            let _ = rx;
            unsafe {
                MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
    fn query(
        &mut self,
        search: &[u16],
        offset: u32,
        max: u32,
        folder_size: bool,
        cancel: &AtomicBool,
        rx: &Receiver<Request>,
    ) -> Result<Batch> {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::new("cancelled_before_send", "查询尚未发送"));
        }
        if matches!(self.state, State::Faulted) {
            return Err(Error::new("sdk_unconfirmed", "SDK 已隔离，需重启应用"));
        }
        let flags = FULL_PATH | ATTRIBUTES | if folder_size { SIZE } else { 0 };
        let sent = self.send(search, offset, max, flags, false);
        let result = match sent {
            Err(e) => Err(e),
            Ok(()) => match self.wait(Some(cancel), rx) {
                WaitResult::Reply => self.copy(max),
                WaitResult::Invalid => Err(Error::new("sdk_reply", "SDK2 回复格式或字段无效")),
                reason => {
                    let empty = "folder:regex:^$"
                        .encode_utf16()
                        .chain([0])
                        .collect::<Vec<_>>();
                    let outcome = self.send(&empty, 0, 0, FULL_PATH | ATTRIBUTES, true);
                    let confirmed = outcome.is_ok()
                        && matches!(self.wait(None, rx), WaitResult::Reply)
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
            self.state = State::Idle;
        }
        result
    }
    fn copy(&self, max: u32) -> Result<Batch> {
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
            if received > max || (received > 0 && flags & FULL_PATH == 0) {
                return Err(Error::new("sdk_reply", "缺少完整路径字段"));
            }
            let mut rows = Vec::with_capacity(received as usize);
            for index in 0..received {
                if (self.sdk.Everything_IsFolderResult)(index) == 0
                    && (self.sdk.Everything_IsVolumeResult)(index) == 0
                {
                    continue;
                }
                let len =
                    (self.sdk.Everything_GetResultFullPathNameW)(index, std::ptr::null_mut(), 0);
                if !(1..=32767).contains(&len) {
                    return Err(Error::new("sdk_reply", "SDK 返回无效宽字符路径长度"));
                }
                let mut buf = vec![0; len as usize + 1];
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
                let attrs = if flags & ATTRIBUTES != 0 {
                    (self.sdk.Everything_GetResultAttributes)(index)
                } else {
                    u32::MAX
                };
                rows.push(NativeRow {
                    path: PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize])),
                    bytes,
                    attributes: (attrs != u32::MAX).then_some(attrs),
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
enum WaitResult {
    Reply,
    Cancelled,
    Timeout,
    Invalid,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::in_scope;

    #[test]
    fn rejects_truncated_or_inconsistent_sdk_buffers() {
        let mut empty = vec![0; 20];
        assert!(valid_reply(&empty, 0));
        empty[4] = 1;
        assert!(!valid_reply(&empty, 0));
        assert!(!valid_reply(&empty, 1));
    }

    #[test]
    #[ignore = "requires an actual default-instance Everything 1.4.1.859+ client in this Windows session"]
    fn real_sdk_queries_scopes_and_replaces_pending_reply() {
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
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap()
            });
            let b = scope.spawn(|| {
                sdk.query(
                    Path::new("E:\\"),
                    0,
                    status.folder_size == Some(true),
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
        drop(sdk);
        let mut worker = Worker {
            sdk: Sdk::load(&dll).unwrap(),
            hwnd: reply_window().unwrap(),
            sequence: 0,
            state: State::Idle,
        };
        let (_, rx) = mpsc::sync_channel(1);
        let search = "folder: path:\"C:\\\""
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        worker
            .send(&search, 0, BATCH, FULL_PATH | ATTRIBUTES, false)
            .unwrap();
        let previous = worker.sequence;
        assert!(matches!(
            worker.wait(Some(&AtomicBool::new(true)), &rx),
            WaitResult::Cancelled
        ));
        let replacement = "folder:regex:^$"
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        worker
            .send(&replacement, 0, 0, FULL_PATH | ATTRIBUTES, true)
            .unwrap();
        assert_ne!(worker.sequence, previous);
        assert!(matches!(worker.wait(None, &rx), WaitResult::Reply));
        assert_eq!(worker.copy(0).unwrap().received, 0);
        let next = worker
            .query(&search, 0, 1, false, &AtomicBool::new(false), &rx)
            .unwrap();
        assert_eq!(next.received, 1);
        let empty = worker
            .query(&replacement, 0, 1, false, &AtomicBool::new(false), &rx)
            .unwrap();
        assert_eq!(empty.total, 0);
        if let Some(root) = std::env::var_os("FOLDER_INSPECTOR_TEST_PATH") {
            let dir = root.encode_wide().collect::<Vec<_>>();
            assert!(dir.len() > 260);
            let root = PathBuf::from(root);
            let search = "folder: path:\""
                .encode_utf16()
                .chain(dir)
                .chain([34, 0])
                .collect::<Vec<_>>();
            let result = worker
                .query(&search, 0, BATCH, false, &AtomicBool::new(false), &rx)
                .unwrap();
            assert!(result.rows.iter().any(|row| row.path == root));
        }
    }
}
