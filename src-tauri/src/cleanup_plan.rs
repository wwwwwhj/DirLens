use crate::{
    db::{self, Db, Node},
    model::{Deletability, Error, Level, Purpose, Result, Snapshot, Strategy, SystemScope, now},
    software::{Catalog, decode},
};
use serde::{Serialize, Serializer};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex, TryLockError},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::*,
        System::{
            Com::CoCreateGuid,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::PCWSTR,
};

const DAY: u64 = 86_400_000;
const TTL: u64 = 5 * 60 * 1000;
const MAX_FILES: usize = 200;
const MAX_ENTRIES: usize = 2000;
const DRIVE_FIXED: u32 = 3;
const RECALL_ON_OPEN: u32 = 0x0004_0000;
const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

#[derive(Default)]
pub struct Planner(Mutex<Plans>);

#[derive(Default)]
struct Plans {
    sequence: u32,
    session_nonce: Option<windows::core::GUID>,
    pending: BTreeMap<u32, PendingPlan>,
}
struct PendingPlan {
    plan: Arc<CleanupPlan>,
    receipt: Option<ConfirmationReceipt>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationReceipt {
    receipt_id: String,
    plan_id: u32,
    snapshot_revision: u32,
    expires_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPlan {
    id: u32,
    pub snapshot_id: i64,
    snapshot_revision: u32,
    policy_version: &'static str,
    created_at: u64,
    pub expires_at: u64,
    pub items: Vec<PlanItem>,
    skips: BTreeMap<&'static str, usize>,
    #[serde(serialize_with = "decimal")]
    logical_bytes: u128,
    allocation_bytes: Option<String>,
    sources: Vec<&'static str>,
    conditions: Vec<&'static str>,
    #[serde(skip)]
    local_root: Option<PathBuf>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    #[serde(serialize_with = "display_path")]
    pub path: PathBuf,
    node_id: i64,
    rule_id: &'static str,
    identity: FileIdentity,
    modified_at: u64,
    created_at: u64,
    #[serde(skip)]
    modified_ticks: u64,
    #[serde(skip)]
    created_ticks: u64,
    attributes: u32,
    #[serde(serialize_with = "decimal")]
    pub logical_bytes: u128,
    #[serde(skip)]
    policy: Policy,
}
#[derive(Clone, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
struct FileIdentity {
    volume_id: String,
    file_id: String,
}

pub fn decimal<S: Serializer>(value: &u128, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

fn display_path<S: Serializer>(path: &Path, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Policy {
    Npm,
    Temp,
    Dumps,
    Browser,
}

impl Policy {
    const ALL: [Self; 4] = [Self::Npm, Self::Temp, Self::Dumps, Self::Browser];

    fn version(self) -> &'static str {
        match self {
            Self::Npm => "npm-debug-logs-v1",
            Self::Temp => "user-temp-old-v1",
            Self::Dumps => "crash-dumps-v1",
            Self::Browser => "browser-cache-v1",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Npm => "https://docs.npmjs.com/cli/v11/using-npm/logging",
            Self::Temp => {
                "https://support.microsoft.com/windows/free-up-drive-space-in-windows-85529ccb-c365-490d-b548-831022bc9b32"
            }
            Self::Dumps => {
                "https://learn.microsoft.com/windows/win32/wer/collecting-user-mode-dumps"
            }
            Self::Browser => {
                "https://www.chromium.org/developers/design-documents/network-stack/disk-cache/"
            }
        }
    }

    fn condition(self) -> &'static str {
        match self {
            Self::Npm => "仅处理超过 30 天的 npm 调试日志，保留最新日志。请先结束排障。",
            Self::Temp => "请先结束相关应用和安装任务。仅处理创建和修改均超过 7 天的直接子文件。",
            Self::Dumps => "请先结束崩溃排障。仅处理创建和修改均超过 7 天的用户转储。",
            Self::Browser => {
                "请完全退出 Chrome 或 Edge，包括后台进程。只处理 Cache_Data 的缓存文件。"
            }
        }
    }

    fn purpose(self) -> Purpose {
        match self {
            Self::Npm | Self::Dumps => Purpose::Log,
            Self::Temp => Purpose::Temporary,
            Self::Browser => Purpose::Cache,
        }
    }

    fn rule_id(self) -> &'static str {
        match self {
            Self::Npm => "npm-debug-logs",
            Self::Temp => "win-storage-local-temp",
            Self::Dumps => "win-diag-local-crash",
            Self::Browser => "browser-cache-data",
        }
    }

    fn matches(self, root: &Path, path: &Path) -> bool {
        let mut components = path.components();
        if !root.components().all(|expected| {
            components.next().is_some_and(|actual| {
                expected
                    .as_os_str()
                    .eq_ignore_ascii_case(actual.as_os_str())
            })
        }) {
            return false;
        }
        let parts: Vec<_> = components.collect();
        let eq = |part: &Component<'_>, text: &str| matches!(part, Component::Normal(value) if value.eq_ignore_ascii_case(text));
        match (self, parts.as_slice()) {
            (Self::Npm, [npm, logs]) => eq(npm, "npm-cache") && eq(logs, "_logs"),
            (Self::Temp, [temp]) => eq(temp, "Temp"),
            (Self::Dumps, [dumps]) => eq(dumps, "CrashDumps"),
            (Self::Browser, [vendor, browser, data, profile, cache, leaf]) => {
                ((eq(vendor, "Google") && eq(browser, "Chrome"))
                    || (eq(vendor, "Microsoft") && eq(browser, "Edge")))
                    && eq(data, "User Data")
                    && matches!(profile, Component::Normal(value) if safe_component(value))
                    && eq(cache, "Cache")
                    && eq(leaf, "Cache_Data")
            }
            _ => false,
        }
    }

    fn file(self, path: &Path) -> bool {
        let Some(name) = path.file_name() else {
            return false;
        };
        match self {
            Self::Npm => log_name(name),
            Self::Temp => true,
            Self::Dumps => path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("dmp") || ext.eq_ignore_ascii_case("mdmp")
            }),
            Self::Browser => {
                // Chromium's cache backend uses index, legacy data_N/f_XXXXXX and simple-cache hashes.
                let Some(name) = name.to_str() else {
                    return false;
                };
                let hex = |value: &str, len| {
                    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
                };
                name == "index"
                    || matches!(name, "data_0" | "data_1" | "data_2" | "data_3")
                    || name.strip_prefix("f_").is_some_and(|value| hex(value, 6))
                    || name.split_once('_').is_some_and(|(key, stream)| {
                        hex(key, 16) && matches!(stream, "0" | "1" | "2" | "s")
                    })
            }
        }
    }

    fn retained(self, item: &PlanItem, index: usize, instant: u64) -> bool {
        let age = instant.saturating_sub(item.created_at.max(item.modified_at));
        match self {
            Self::Npm => index == 0 || age < 30 * DAY,
            Self::Temp | Self::Dumps => age <= 7 * DAY,
            Self::Browser => false,
        }
    }
}

fn valid_snapshot(snapshot: &Snapshot, instant: u64) -> bool {
    snapshot.current
        && snapshot.state == "complete"
        && snapshot.source == db::SOURCE
        && snapshot
            .finished
            .is_some_and(|finished| finished <= instant && instant - finished <= DAY)
}

impl Planner {
    pub fn build(
        &self,
        db: &Db,
        catalog: &Catalog,
        snapshot_id: i64,
        node_ids: Vec<i64>,
        version: &str,
    ) -> Result<Arc<CleanupPlan>> {
        let requested = Policy::ALL
            .into_iter()
            .find(|policy| policy.version() == version);
        if version != "auto" && requested.is_none() {
            return Err(Error::new(
                "plan_policy_stale",
                "规则版本已变化，请重新打开预览",
            ));
        }
        if node_ids.is_empty() || node_ids.len() > 20 {
            return Err(Error::new("limits", "每次预览请选择 1 到 20 个目录"));
        }
        let mut plans = self.0.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::new("plan_busy", "已有计划正在生成"),
            TryLockError::Poisoned(_) => Error::new("plan_busy", "计划服务需要重启"),
        })?;
        let (snapshot, nodes) = db.read(move |conn| {
            let snapshot = db::snapshot(conn, snapshot_id)?;
            if !valid_snapshot(&snapshot, now()) {
                return Err(Error::new(
                    "plan_snapshot_stale",
                    "请先采集当前范围，再从 24 小时内的有效快照选择目录",
                ));
            }
            let nodes = node_ids
                .into_iter()
                .collect::<HashSet<_>>()
                .into_iter()
                .map(|node_id| db::node(conn, snapshot_id, node_id))
                .collect::<Result<Vec<_>>>()?;
            Ok((snapshot, nodes))
        })?;
        crate::service::verify_volume(&snapshot)?;
        let local_root = catalog.roots.get("LocalAppData");
        let instant = now();
        let token = UserToken::current()?;
        let mut skips = BTreeMap::new();
        let mut plan_items = Vec::new();
        let mut paths = HashSet::new();
        let mut identities = HashSet::new();
        let mut policies = BTreeMap::new();
        for node in nodes {
            let path = decode(&node.native);
            let policy =
                match allowed_policy(&node, &path, local_root.map(PathBuf::as_path), requested) {
                    Ok(policy) => policy,
                    Err(reason) => {
                        bump(&mut skips, reason);
                        continue;
                    }
                };
            policies.insert(policy, policy.condition());
            if !paths.insert(path.clone()) {
                continue;
            }
            match inspect_files(
                &path,
                node.directory.id,
                instant,
                policy,
                &token,
                &mut skips,
                &mut identities,
            ) {
                Ok(items) => {
                    let remaining = MAX_FILES - plan_items.len();
                    if items.len() > remaining {
                        *skips.entry("file_limit").or_default() += items.len() - remaining;
                    }
                    plan_items.extend(items.into_iter().take(remaining));
                }
                Err(reason) => bump(&mut skips, reason),
            }
        }
        let revision = snapshot.revision;
        check_snapshot(db, snapshot_id, revision)?;
        let logical_bytes = plan_items.iter().map(|item| item.logical_bytes).sum();
        plans.sequence = plans
            .sequence
            .checked_add(1)
            .ok_or_else(|| Error::new("limits", "计划编号已用尽"))?;
        let mut conditions: Vec<_> = policies.values().copied().collect();
        conditions.extend([
            "仅限当前用户所有的本地 NTFS 单链接普通文件。文件身份或状态变化时跳过。",
            "所列大小为逻辑字节。移入回收站后，卷的可用空间可能不会增加。",
        ]);
        let plan = Arc::new(CleanupPlan {
            id: plans.sequence,
            snapshot_id,
            snapshot_revision: revision,
            policy_version: requested
                .or_else(|| {
                    (policies.len() == 1)
                        .then(|| policies.keys().next().copied())
                        .flatten()
                })
                .map_or("auto", Policy::version),
            created_at: instant,
            expires_at: instant + TTL,
            items: plan_items,
            skips,
            logical_bytes,
            allocation_bytes: None,
            sources: policies.keys().map(|policy| policy.source()).collect(),
            conditions,
            local_root: local_root.cloned(),
        });
        plans
            .pending
            .retain(|_, pending| pending.plan.expires_at > now());
        if plans.pending.len() == 16 {
            plans.pending.pop_first();
        }
        plans.pending.insert(
            plan.id,
            PendingPlan {
                plan: plan.clone(),
                receipt: None,
            },
        );
        Ok(plan)
    }

    pub fn confirm(&self, db: &Db, id: u32, revision: u32) -> Result<ConfirmationReceipt> {
        let mut plans = self.0.lock().expect("plan lock");
        let pending = plans.pending.get(&id).ok_or_else(missing_plan)?;
        pending.plan.check(db)?;
        if revision != pending.plan.snapshot_revision {
            return Err(stale_snapshot());
        }
        if pending.plan.items.is_empty() {
            return Err(Error::new("plan_empty", "计划没有可执行的候选文件"));
        }
        let expires_at = pending.plan.expires_at;
        let nonce = match plans.session_nonce {
            Some(nonce) => nonce,
            None => *plans.session_nonce.insert(new_guid()?),
        };
        let receipt = ConfirmationReceipt {
            receipt_id: format!("{nonce:?}/{:?}", new_guid()?),
            plan_id: id,
            snapshot_revision: revision,
            expires_at,
        };
        plans.pending.get_mut(&id).expect("checked plan").receipt = Some(receipt.clone());
        Ok(receipt)
    }

    pub fn execute<T>(
        &self,
        db: &Db,
        id: u32,
        receipt_id: &str,
        start: impl FnOnce(Arc<CleanupPlan>) -> Result<T>,
    ) -> Result<T> {
        let mut plans = self.0.lock().expect("plan lock");
        let pending = plans.pending.get(&id).ok_or_else(missing_plan)?;
        pending.plan.check(db)?;
        if !pending
            .receipt
            .as_ref()
            .is_some_and(|receipt| receipt.receipt_id == receipt_id)
        {
            return Err(Error::new(
                "plan_receipt",
                "确认收据无效，请重新确认清理计划",
            ));
        }
        let result = start(pending.plan.clone())?;
        // The lock serializes execution requests, including a simultaneous replay.
        plans.pending.remove(&id);
        Ok(result)
    }
}

fn new_guid() -> Result<windows::core::GUID> {
    unsafe { CoCreateGuid() }.map_err(|_| Error::new("plan_identity", "无法生成清理确认收据"))
}

fn missing_plan() -> Error {
    Error::new("plan_missing", "计划已执行或会话中已无此计划，请重新预览")
}

fn stale_snapshot() -> Error {
    Error::new("plan_snapshot_stale", "当前快照已变化，请重新预览")
}

fn check_snapshot(db: &Db, id: i64, revision: u32) -> Result<()> {
    db.call(move |conn| {
        let latest = db::snapshot(conn, id).map_err(|_| stale_snapshot())?;
        crate::service::verify_volume(&latest)?;
        if latest.revision != revision || !valid_snapshot(&latest, now()) {
            return Err(stale_snapshot());
        }
        Ok(())
    })
}

impl CleanupPlan {
    pub fn check(&self, db: &Db) -> Result<()> {
        if now() >= self.expires_at {
            return Err(Error::new(
                "plan_expired",
                "清理计划已超过 5 分钟，请重新预览",
            ));
        }
        check_snapshot(db, self.snapshot_id, self.snapshot_revision)
    }
}

pub fn policy_version(node: &Node, catalog: &Catalog) -> Option<&'static str> {
    let root = catalog.roots.get("LocalAppData")?;
    allowed_policy(node, &decode(&node.native), Some(root), None)
        .ok()
        .map(Policy::version)
}

fn allowed_policy(
    node: &Node,
    path: &Path,
    root: Option<&Path>,
    requested: Option<Policy>,
) -> std::result::Result<Policy, &'static str> {
    let attribution = &node.directory.attribution;
    if attribution.strategy == Strategy::Protected
        || attribution.classification.system_scope == SystemScope::SystemCore
        || matches!(
            attribution.classification.deletability,
            Deletability::DoNotDelete | Deletability::OfficialToolOnly
        )
    {
        return Err("protected");
    }
    if !attribution.conflicts.is_empty()
        || attribution.owner_level == Level::Conflicting
        || attribution.purpose_level == Level::Conflicting
    {
        return Err("conflict");
    }
    let policy = Policy::ALL
        .into_iter()
        .find(|&policy| {
            requested.is_none_or(|requested| requested == policy)
                && root.is_some_and(|root| policy.matches(root, path))
        })
        .ok_or("outside_rule")?;
    if let Some((saved, _)) = &node.saved
        && (saved.annotation.ignored
            || saved
                .annotation
                .purpose
                .is_some_and(|p| p != policy.purpose())
            || (!saved.annotation.owner.is_empty()
                && (attribution.candidates.is_empty()
                    || attribution.candidates.iter().any(|candidate| {
                        !saved.annotation.owner.eq_ignore_ascii_case(&candidate.name)
                    }))))
    {
        return Err("annotation");
    }
    if attribution.purpose != policy.purpose() || attribution.purpose_level == Level::Unknown {
        return Err("unknown");
    }
    Ok(policy)
}
fn bump(skips: &mut BTreeMap<&'static str, usize>, reason: &'static str) {
    *skips.entry(reason).or_default() += 1;
}
fn log_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str().and_then(|s| s.strip_suffix("-debug-0.log")) else {
        return false;
    };
    name.len() == 24
        && name.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 | 19 => byte == b'_',
            23 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}
fn timestamp(t: windows::Win32::Foundation::FILETIME) -> Option<u64> {
    file_ticks(t)
        .checked_sub(116_444_736_000_000_000)
        .map(|ticks| ticks / 10_000)
}
fn file_ticks(t: windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
fn ordinary(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_ENCRYPTED.0
            | RECALL_ON_OPEN
            | RECALL_ON_DATA_ACCESS)
        == 0
}
fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}
fn safe_component(name: &OsStr) -> bool {
    let units = name.encode_wide();
    !units
        .clone()
        .any(|u| matches!(u, 0..=31 | 34 | 42 | 58 | 60 | 62 | 63 | 124))
        && units.last().is_some_and(|u| !matches!(u, 32 | 46))
}
fn metadata(file: &File) -> std::result::Result<BY_HANDLE_FILE_INFORMATION, &'static str> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle(file), &mut info) }.map_err(|_| "unreadable")?;
    if !ordinary(info.dwFileAttributes) {
        return Err("special_file");
    }
    Ok(info)
}
fn open(path: &Path, directory: bool, recycle: bool) -> std::result::Result<File, &'static str> {
    let access = if directory {
        FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0
    } else {
        FILE_READ_DATA.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0
    };
    let sharing = if recycle {
        FILE_SHARE_READ | FILE_SHARE_DELETE
    } else {
        FILE_SHARE_READ
    };
    OpenOptions::new()
        .access_mode(access)
        .share_mode(sharing.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)
        .map_err(|err| match err.raw_os_error() {
            Some(2 | 3) => "missing",
            Some(32 | 33) if recycle => "in_use",
            _ => "locked_or_unreadable",
        })
}
fn directory_chain(path: &Path) -> std::result::Result<Vec<File>, &'static str> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err("outside_rule");
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err("outside_rule");
    };
    if parts.next() != Some(Component::RootDir) {
        return Err("outside_rule");
    }
    let root = [u16::from(drive), 58, 92, 0];
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return Err("unsupported_volume");
    }
    let mut base = PathBuf::from(format!("{}:\\", char::from(drive)));
    let root = open(&base, true, false)?;
    let info = metadata(&root)?;
    check_case_sensitivity(&root)?;
    let mut format = [0; 32];
    unsafe {
        GetVolumeInformationByHandleW(handle(&root), None, None, None, None, Some(&mut format))
    }
    .map_err(|_| "unsupported_volume")?;
    if !format.starts_with(&[78, 84, 70, 83, 0]) {
        return Err("unsupported_volume");
    }
    let mut chain = vec![root];
    // Holding the parent handles without delete sharing protects the route during enumeration.
    for part in parts {
        let Component::Normal(part) = part else {
            return Err("outside_rule");
        };
        if !safe_component(part) {
            return Err("outside_rule");
        }
        base.push(part);
        let dir = open(&base, true, false)?;
        let observed = metadata(&dir)?;
        check_case_sensitivity(&dir)?;
        if observed.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
            || observed.dwVolumeSerialNumber != info.dwVolumeSerialNumber
        {
            return Err("outside_rule");
        }
        chain.push(dir);
    }
    Ok(chain)
}
fn check_case_sensitivity(dir: &File) -> std::result::Result<(), &'static str> {
    let mut info = FILE_CASE_SENSITIVE_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle(dir),
            FileCaseSensitiveInfo,
            (&mut info as *mut FILE_CASE_SENSITIVE_INFO).cast(),
            size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    }
    .map_err(|_| "unsupported_volume")?;
    if info.Flags != 0 {
        return Err("case_sensitive");
    }
    Ok(())
}
pub struct UserToken(Vec<usize>);
impl UserToken {
    pub fn current() -> Result<Self> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|_| Error::new("plan_identity", "无法读取当前用户令牌"))?;
            let mut len = 0;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            let mut data = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
            let result = GetTokenInformation(
                token,
                TokenUser,
                Some(data.as_mut_ptr().cast()),
                len,
                &mut len,
            );
            let _ = CloseHandle(token);
            result.map_err(|_| Error::new("plan_identity", "无法读取当前用户 SID"))?;
            Ok(Self(data))
        }
    }
    fn owns(&self, file: &File) -> bool {
        unsafe {
            let mut owner = PSID::default();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            let result = GetSecurityInfo(
                handle(file),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut descriptor),
            );
            let is_owner = result == ERROR_SUCCESS
                && !owner.0.is_null()
                && EqualSid((*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid, owner).is_ok();
            if !descriptor.0.is_null() {
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            }
            is_owner
        }
    }
}
fn identity(file: &File) -> std::result::Result<FileIdentity, &'static str> {
    let mut id = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(|_| "unreadable")?;
    if id.FileId.Identifier == [0; 16] {
        return Err("unreadable");
    }
    Ok(FileIdentity {
        volume_id: format!("{:016x}", id.VolumeSerialNumber),
        file_id: id
            .FileId
            .Identifier
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    })
}
fn inspect_files(
    path: &Path,
    node_id: i64,
    instant: u64,
    policy: Policy,
    user: &UserToken,
    skips: &mut BTreeMap<&'static str, usize>,
    ids: &mut HashSet<FileIdentity>,
) -> std::result::Result<Vec<PlanItem>, &'static str> {
    let chain = directory_chain(path)?;
    let folder = chain.last().expect("absolute directory chain");
    if !user.owns(folder) {
        return Err("not_owner");
    }
    let volume = metadata(folder)?.dwVolumeSerialNumber;
    let mut logs = Vec::new();
    for (index, entry) in fs::read_dir(path).map_err(|_| "unreadable")?.enumerate() {
        if index >= MAX_ENTRIES {
            if matches!(policy, Policy::Npm) {
                return Err("scan_limit");
            }
            bump(skips, "scan_limit");
            break;
        }
        let Ok(entry) = entry else {
            bump(skips, "unreadable");
            continue;
        };
        let path = entry.path();
        if !policy.file(&path) || !safe_component(&entry.file_name()) {
            bump(skips, "other_file");
            continue;
        }
        let candidate = (|| {
            let file = open(&path, false, false)?;
            inspect_item(path, node_id, policy, &file, volume, user)
        })();
        match candidate {
            Ok(item) => logs.push(item),
            Err(reason) => bump(skips, reason),
        }
    }
    logs.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut items = Vec::new();
    for (index, item) in logs.into_iter().enumerate() {
        // The newest observed eligible log stays available for troubleshooting.
        if policy.retained(&item, index, instant) {
            bump(skips, "retained");
        } else if items.len() >= MAX_FILES {
            bump(skips, "file_limit");
        } else if !ids.insert(item.identity.clone()) {
            bump(skips, "duplicate");
        } else {
            items.push(item);
        }
    }
    Ok(items)
}

fn inspect_item(
    path: PathBuf,
    node_id: i64,
    policy: Policy,
    file: &File,
    volume: u32,
    user: &UserToken,
) -> std::result::Result<PlanItem, &'static str> {
    let info = metadata(file)?;
    if info.dwVolumeSerialNumber != volume
        || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        || info.nNumberOfLinks != 1
    {
        return Err("special_file");
    }
    if !user.owns(file) {
        return Err("not_owner");
    }
    Ok(PlanItem {
        path,
        node_id,
        rule_id: policy.rule_id(),
        policy,
        identity: identity(file)?,
        modified_at: timestamp(info.ftLastWriteTime).ok_or("unreadable")?,
        created_at: timestamp(info.ftCreationTime).ok_or("unreadable")?,
        modified_ticks: file_ticks(info.ftLastWriteTime),
        created_ticks: file_ticks(info.ftCreationTime),
        attributes: info.dwFileAttributes,
        logical_bytes: (u128::from(info.nFileSizeHigh) << 32) | u128::from(info.nFileSizeLow),
    })
}

impl CleanupPlan {
    pub fn recheck(
        &self,
        item: &PlanItem,
        user: &UserToken,
    ) -> std::result::Result<Vec<File>, &'static str> {
        let parent = item.path.parent().ok_or("outside_rule")?;
        if !self
            .local_root
            .as_ref()
            .is_some_and(|root| item.policy.matches(root, parent))
            || !item.policy.file(&item.path)
            || !item.path.file_name().is_some_and(safe_component)
        {
            return Err("outside_rule");
        }
        let guards = directory_chain(parent)?;
        let folder = guards.last().expect("absolute directory chain");
        if !user.owns(folder) {
            return Err("not_owner");
        }
        let file = open(&item.path, false, true)?;
        verify_item(item, &file, metadata(folder)?.dwVolumeSerialNumber, user)?;
        // Parent handles stay open through Shell execution. The file is checked again in PreDeleteItem.
        Ok(guards)
    }
}

pub fn hold_item(item: &PlanItem, user: &UserToken) -> std::result::Result<File, &'static str> {
    let file = open(&item.path, false, true)?;
    // Shell 需要共享删除权限，同用户仍可能在最终校验后重命名文件。
    let parent = item.path.parent().ok_or("identity_changed")?;
    let folder = open(parent, true, false)?;
    verify_item(item, &file, metadata(&folder)?.dwVolumeSerialNumber, user)?;
    Ok(file)
}

fn verify_item(
    item: &PlanItem,
    file: &File,
    volume: u32,
    user: &UserToken,
) -> std::result::Result<(), &'static str> {
    let current = inspect_item(
        item.path.clone(),
        item.node_id,
        item.policy,
        file,
        volume,
        user,
    )?;
    if current.identity != item.identity
        || current.modified_ticks != item.modified_ticks
        || current.created_ticks != item.created_ticks
        || current.logical_bytes != item.logical_bytes
        || current.attributes != item.attributes
    {
        return Err("identity_changed");
    }
    Ok(())
}

#[cfg(test)]
pub fn test_recycle_plan(root: &Path, file: &Path) -> (Db, Arc<CleanupPlan>) {
    use std::{
        os::windows::fs::FileTimesExt,
        time::{Duration, SystemTime},
    };

    let at = SystemTime::now() - Duration::from_secs(8 * 86_400);
    OpenOptions::new()
        .write(true)
        .open(file)
        .unwrap()
        .set_times(fs::FileTimes::new().set_created(at).set_modified(at))
        .unwrap();
    let mut catalog = Catalog::default();
    catalog.roots.insert("LocalAppData".into(), root.to_owned());
    let scope = root
        .ancestors()
        .last()
        .unwrap()
        .to_str()
        .unwrap()
        .to_ascii_uppercase();
    let db = Db::open(root.join("db")).unwrap();
    let rows = db::prepare(
        &scope,
        vec![crate::model::NativeRow {
            path: file.parent().unwrap().to_owned(),
            bytes: None,
            attributes: None,
        }],
        &crate::rules::Rules::load(&catalog).unwrap(),
        &db.home,
    )
    .unwrap();
    let (snapshot, node) = db
        .call(move |conn| {
            let id = db::begin(conn, &scope, db::SOURCE, false, false, None)?;
            db::insert(conn, id, rows)?;
            let snapshot = db::finish(conn, id, "complete")?;
            let node = db::page(
                conn,
                snapshot.id,
                snapshot.revision,
                db::View {
                    mode: db::Mode::All,
                    ..db::View::default()
                },
                None,
                1,
            )?
            .rows[0]
                .id;
            Ok((snapshot, node))
        })
        .unwrap();
    let planner = Planner::default();
    let plan = planner
        .build(&db, &catalog, snapshot.id, vec![node], "auto")
        .unwrap();
    assert_eq!(plan.items.len(), 1, "{:?}", plan.skips);
    (db, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::NativeRow, rules::Rules};
    use std::{
        os::windows::fs::FileTimesExt,
        time::{Duration, SystemTime},
    };

    fn seed(path: &Path, age: u64) {
        let file = File::create_new(path).unwrap();
        use std::io::Write;
        (&file).write_all(b"fixture").unwrap();
        let at = SystemTime::now() - Duration::from_secs(age * 86_400);
        file.set_times(fs::FileTimes::new().set_created(at).set_modified(at))
            .unwrap();
    }

    #[test]
    fn windows_preview_fixes_candidates_and_excludes_unsafe_paths() {
        let temporary = crate::model::TestDir::new("preview");
        let workspace = temporary.0.clone();
        let logs = workspace.join("npm-cache").join("_logs");
        let neighboring = workspace.join("npm-cache");
        let protected = workspace.join("protected");
        let outside = workspace.join("outside");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir(&outside).unwrap();
        let older = logs.join("2025-12-01T01_02_03_004Z-debug-0.log");
        let newest = logs.join("2025-12-02T01_02_03_004Z-debug-0.log");
        let linked = logs.join("2025-12-03T01_02_03_004Z-debug-0.log");
        let second_link = logs.join("linked-by-test.log");
        let locked = logs.join("2025-12-04T01_02_03_004Z-debug-0.log");
        let added = logs.join("2025-12-05T01_02_03_004Z-debug-0.log");
        let junction = logs.join("2025-12-06T01_02_03_004Z-debug-0.log");
        let unrelated = logs.join("debug-0.log");
        seed(&newest, 40);
        seed(&older, 60);
        seed(&linked, 50);
        seed(&locked, 50);
        seed(&unrelated, 50);
        fs::hard_link(&linked, &second_link).unwrap();
        assert!(
            std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile", "-NonInteractive", "-Command",
                    "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:PLAN_TEST_LINK -Target $env:PLAN_TEST_TARGET | Out-Null",
                ])
                .env("PLAN_TEST_LINK", &junction)
                .env("PLAN_TEST_TARGET", &outside)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(directory_chain(&junction).err(), Some("special_file"));
        let writer = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&locked)
            .unwrap();
        let mut catalog = Catalog::default();
        catalog
            .roots
            .insert("LocalAppData".into(), workspace.clone());
        catalog.roots.insert("Windows".into(), protected.clone());
        let scope = workspace
            .ancestors()
            .last()
            .unwrap()
            .to_str()
            .unwrap()
            .to_ascii_uppercase();
        let db = Db::open(workspace.join("db")).unwrap();
        let prepared = db::prepare(
            &scope,
            [logs.clone(), neighboring, protected, outside.clone()]
                .into_iter()
                .map(|path| NativeRow {
                    path,
                    bytes: None,
                    attributes: None,
                })
                .collect(),
            &Rules::load(&catalog).unwrap(),
            &db.home,
        )
        .unwrap();
        let snapshot = db
            .call(move |conn| {
                let id = db::begin(conn, &scope, db::SOURCE, false, false, None)?;
                db::insert(conn, id, prepared)?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
        let id = snapshot.id;
        let rows = db
            .call(move |conn| {
                db::page(
                    conn,
                    id,
                    snapshot.revision,
                    db::View {
                        mode: db::Mode::All,
                        ..db::View::default()
                    },
                    None,
                    20,
                )
            })
            .unwrap()
            .rows;
        let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
        let planner = Planner::default();
        assert_eq!(
            planner
                .build(&db, &catalog, id, ids.clone(), "old-policy")
                .err()
                .unwrap()
                .code,
            "plan_policy_stale"
        );
        let plan = planner
            .build(
                &db,
                &catalog,
                id,
                [ids.clone(), ids].concat(),
                Policy::Npm.version(),
            )
            .unwrap();
        assert_eq!(
            plan.items
                .iter()
                .map(|item| item.path.as_path())
                .collect::<Vec<_>>(),
            [older.as_path()]
        );
        assert_eq!(plan.logical_bytes, 7);
        for reason in [
            "protected",
            "outside_rule",
            "other_file",
            "special_file",
            "retained",
            "locked_or_unreadable",
        ] {
            assert!(
                plan.skips.contains_key(reason),
                "{reason}: {:?}",
                plan.skips
            );
        }
        let revision = snapshot.revision;
        let stale = Snapshot {
            finished: Some(now() - DAY - 1),
            ..snapshot
        };
        assert!(!valid_snapshot(&stale, now()));
        let superseded = Snapshot {
            current: false,
            ..stale
        };
        assert!(!valid_snapshot(&superseded, now()));
        assert!(plan.expires_at > plan.created_at);
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["snapshotRevision"], revision);
        assert_eq!(json["logicalBytes"], "7");
        seed(&added, 55);
        assert_eq!(plan.items.len(), 1);
        assert!(older.is_file() && added.is_file());
        let receipt = planner.confirm(&db, plan.id, revision).unwrap();
        assert_eq!(
            planner
                .execute(&db, plan.id, "wrong-receipt", |_| Ok(()))
                .err()
                .unwrap()
                .code,
            "plan_receipt"
        );
        planner
            .execute(&db, plan.id, &receipt.receipt_id, |fixed| {
                assert_eq!(fixed.items.len(), 1);
                assert_eq!(fixed.items[0].path, older);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            planner
                .execute(&db, plan.id, &receipt.receipt_id, |_| Ok(()))
                .err()
                .unwrap()
                .code,
            "plan_missing"
        );
        let expiring = planner
            .build(&db, &catalog, id, vec![plan.items[0].node_id], "auto")
            .unwrap();
        let stale_plan = planner
            .build(&db, &catalog, id, vec![plan.items[0].node_id], "auto")
            .unwrap();
        let stale_receipt = planner.confirm(&db, stale_plan.id, revision).unwrap();
        let expire_id = expiring.id;
        drop(expiring);
        {
            let mut cache = planner.0.lock().unwrap();
            Arc::get_mut(&mut cache.pending.get_mut(&expire_id).unwrap().plan)
                .unwrap()
                .expires_at = now();
        }
        assert_eq!(
            planner
                .confirm(&db, expire_id, revision)
                .err()
                .unwrap()
                .code,
            "plan_expired"
        );
        db.call(move |conn| {
            conn.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            planner
                .confirm(&db, stale_plan.id, revision)
                .err()
                .unwrap()
                .code,
            "plan_snapshot_stale"
        );
        assert_eq!(
            planner
                .execute(&db, stale_plan.id, &stale_receipt.receipt_id, |_| Ok(()))
                .err()
                .unwrap()
                .code,
            "plan_snapshot_stale"
        );
        drop(writer);
        fs::remove_dir(&junction).unwrap();
        fs::remove_dir(&outside).unwrap();
        for file in [older, newest, linked, second_link, locked, added, unrelated] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(logs).unwrap();
        drop(db);
    }

    #[test]
    fn reviewed_policies_match_only_their_exact_user_directories_and_files() {
        let local = Path::new(r"C:\Profile\Local");
        for (policy, relative, accepted, rejected) in [
            (
                Policy::Npm,
                r"npm-cache\_logs",
                "2025-12-01T01_02_03_004Z-debug-0.log",
                "debug-0.log",
            ),
            (Policy::Temp, "Temp", "installer.tmp", ""),
            (Policy::Dumps, "CrashDumps", "app.MDMP", "app.log"),
            (
                Policy::Browser,
                r"Google\Chrome\User Data\Default\Cache\Cache_Data",
                "01ab23456789abcd_0",
                "Cookies",
            ),
            (
                Policy::Browser,
                r"Microsoft\Edge\User Data\Profile 1\Cache\Cache_Data",
                "index",
                "History",
            ),
        ] {
            let path = local.join(relative);
            assert!(policy.matches(local, &path));
            assert!(policy.file(Path::new(accepted)));
            assert!(!policy.file(Path::new(rejected)));
            assert!(!policy.matches(local, &path.join("nested")));
            assert!(!policy.matches(local, &Path::new(r"C:\Windows").join(relative)));
            for other in Policy::ALL {
                assert_eq!(other.matches(local, &path), other == policy);
            }
        }
        let catalog = Catalog::default();
        let rules = Rules::load(&catalog).unwrap();
        let users = rules.explain(Path::new(r"C:\Users"), None);
        assert_eq!(
            users.classification.system_scope,
            SystemScope::SystemComponent
        );
        assert_eq!(
            users.classification.junk_class,
            crate::model::JunkClass::UserContent
        );
        assert_eq!(users.classification.deletability, Deletability::DoNotDelete);
    }

    #[test]
    fn ai_explanation_rules_do_not_authorize_cleanup() {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("../../rules/builtin.json")).unwrap();
        let local = Path::new(r"C:\Profile\Local");
        let mut catalog = Catalog::default();
        catalog.roots.insert("LocalAppData".into(), local.into());
        catalog
            .roots
            .insert("UserProfile".into(), r"C:\Profile".into());
        let rules = Rules::load(&catalog).unwrap();
        let temporary = crate::model::TestDir::new("ai-explanation-only");
        let db = Db::open(temporary.0.clone()).unwrap();
        let rows = file["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|rule| rule["id"].as_str().unwrap().starts_with("ai-"))
            .filter(|rule| rule["file"] != true)
            .map(|rule| {
                let mut path = catalog.roots[rule["root"].as_str().unwrap()].clone();
                for part in rule["parts"].as_array().unwrap() {
                    let part = part.as_str().unwrap();
                    path.push(if part == "*" { "models--fixture" } else { part });
                }
                assert!(
                    Policy::ALL
                        .iter()
                        .all(|policy| !policy.matches(local, &path)),
                    "{}",
                    path.display()
                );
                NativeRow {
                    path,
                    bytes: Some(1024),
                    attributes: None,
                }
            })
            .collect();
        let rows = db::prepare(r"C:\", rows, &rules, &db.home).unwrap();
        db.call(move |conn| {
            let id = db::begin(conn, r"C:\", db::SOURCE, false, false, None)?;
            db::insert(conn, id, rows)?;
            let snapshot = db::finish(conn, id, "complete")?;
            let page = db::page(
                conn,
                id,
                snapshot.revision,
                db::View {
                    mode: db::Mode::All,
                    ..db::View::default()
                },
                None,
                200,
            )?;
            assert_eq!(page.rows.len(), 25);
            for row in page.rows {
                let node = db::node(conn, id, row.id)?;
                let path = decode(&node.native);
                assert!(
                    matches!(
                        allowed_policy(&node, &path, Some(local), None),
                        Err("protected")
                    ),
                    "{}",
                    path.display()
                );
            }
            let summary = db::classification_summary(conn, id)?;
            assert_eq!(summary.top_candidate_count, 0);
            assert_eq!(summary.top_candidate_bytes.as_deref(), Some("0"));
            Ok(())
        })
        .unwrap();
    }
}
