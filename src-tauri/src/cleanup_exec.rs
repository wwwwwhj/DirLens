use crate::{
    cleanup_plan::{CleanupPlan, PlanItem, UserToken, decimal, hold_item},
    db::Db,
    model::{Error, Result, now},
};
use serde::Serialize;
use std::{
    cell::RefCell,
    fs::File,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Prefix},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{
            E_ABORT, E_ACCESSDENIED, E_UNEXPECTED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
            ERROR_SUCCESS, LPARAM, LRESULT, WPARAM,
        },
        Storage::FileSystem::GetVolumeNameForVolumeMountPointW,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            Registry::{
                HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::*,
            WindowsAndMessaging::{
                CBT_CREATEWNDW, CallNextHookEx, HCBT_CREATEWND, HHOOK, SetWindowsHookExW,
                UnhookWindowsHookEx, WH_CBT, WS_CHILD, WS_POPUP,
            },
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, Ref, implement, w},
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    pub items: Vec<ItemResult>,
    #[serde(serialize_with = "decimal")]
    pub recycled_bytes: u128,
    pub any_aborted: bool,
    pub recovery: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemResult {
    path: String,
    pub state: &'static str,
    reason: String,
    #[serde(serialize_with = "decimal")]
    recycled_bytes: u128,
    recycle_item: Option<String>,
}

impl ItemResult {
    fn new(item: &PlanItem, state: &'static str, reason: impl Into<String>) -> Self {
        Self {
            path: item.path.to_string_lossy().into_owned(),
            state,
            reason: reason.into(),
            recycled_bytes: 0,
            recycle_item: None,
        }
    }
}

struct Apartment;
impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn run(
    db: &Db,
    plan: &CleanupPlan,
    cancel: &Arc<AtomicBool>,
    progress: impl Fn(u32),
) -> CleanupResult {
    let apartment = Apartment::enter();
    let user = UserToken::current();
    let mut result = CleanupResult {
        items: Vec::with_capacity(plan.items.len()),
        recycled_bytes: 0,
        any_aborted: false,
        recovery: "如需恢复，请打开 Windows 回收站，按原路径和删除时间找到文件，再选择还原。",
    };
    for item in &plan.items {
        let row = if cancel.load(Ordering::Acquire) {
            result.any_aborted = true;
            ItemResult::new(item, "cancelled", "cancelled")
        } else if let Err(error) = plan.check(db) {
            result.any_aborted = true;
            ItemResult::new(item, "skipped", error.code)
        } else if let (Ok(_), Ok(user)) = (&apartment, &user) {
            match plan.recheck(item, user) {
                Ok(_parents) => {
                    let (row, aborted) = recycle(item, cancel, plan.expires_at, recycle_flags());
                    result.any_aborted |= aborted;
                    row
                }
                Err(reason) => ItemResult::new(item, "skipped", reason),
            }
        } else {
            result.any_aborted = true;
            ItemResult::new(item, "failed", "cleanup_init")
        };
        result.recycled_bytes += row.recycled_bytes;
        result.items.push(row);
        progress(result.items.len() as u32);
    }
    result
}

pub fn job_outcome(result: &CleanupResult) -> Result<()> {
    if result.items.iter().any(|item| item.state == "cancelled") {
        return Err(Error::new("cancelled_cleanup", "已停止处理剩余文件"));
    }
    if result.any_aborted
        || result
            .items
            .iter()
            .any(|item| matches!(item.state, "failed" | "unknown"))
    {
        return Err(Error::new(
            "cleanup_incomplete",
            "部分操作未完成，请查看逐项核验结果",
        ));
    }
    Ok(())
}

fn recycle_flags() -> FILEOPERATION_FLAGS {
    FOFX_RECYCLEONDELETE
        | FOF_ALLOWUNDO
        | FOF_WANTNUKEWARNING
        | FOF_NOERRORUI
        | FOFX_EARLYFAILURE
        | FOF_SILENT
        | FOF_NORECURSION
        | FOF_NO_CONNECTED_ELEMENTS
}

struct NoShellDialogs(HHOOK);
impl NoShellDialogs {
    fn install() -> windows::core::Result<Self> {
        unsafe {
            SetWindowsHookExW(WH_CBT, Some(veto_dialog), None, GetCurrentThreadId()).map(Self)
        }
    }
}
impl Drop for NoShellDialogs {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

unsafe extern "system" fn veto_dialog(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HCBT_CREATEWND as i32 {
        let creation = unsafe { &*(lparam.0 as *const CBT_CREATEWNDW) };
        let window = unsafe { &*creation.lpcs };
        let style = window.style as u32;
        // The application's confirmation covers recycling only. Never offer the Shell's fallback.
        if style & WS_POPUP.0 != 0 && style & WS_CHILD.0 == 0 {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn registry_dword(
    hive: HKEY,
    subkey: PCWSTR,
    value: PCWSTR,
) -> std::result::Result<Option<u32>, &'static str> {
    let mut data = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    match unsafe {
        RegGetValueW(
            hive,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut bytes),
        )
    } {
        ERROR_SUCCESS => Ok(Some(data)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        _ => Err("recycle_settings"),
    }
}

fn recycle_available(item: &PlanItem) -> std::result::Result<(), &'static str> {
    const POLICY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer");
    const BIN: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket";
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if registry_dword(hive, POLICY, w!("NoRecycleFiles"))?.is_some_and(|value| value != 0) {
            return Err("recycle_unavailable");
        }
    }

    let Some(Component::Prefix(prefix)) = item.path.components().next() else {
        return Err("outside_rule");
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err("outside_rule");
    };
    let root = [u16::from(letter), 58, 92, 0];
    let mut volume = [0; 64];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume) }
        .map_err(|_| "recycle_unavailable")?;
    let volume = String::from_utf16_lossy(volume.split(|&ch| ch == 0).next().unwrap_or_default());
    let guid = volume
        .strip_prefix(r"\\?\Volume")
        .and_then(|s| s.strip_suffix('\\'))
        .ok_or("recycle_unavailable")?;
    let global = HSTRING::from(BIN);
    let key = HSTRING::from(format!("{BIN}\\Volume\\{guid}"));
    for subkey in [PCWSTR(global.as_ptr()), PCWSTR(key.as_ptr())] {
        if registry_dword(HKEY_CURRENT_USER, subkey, w!("NukeOnDelete"))?
            .is_some_and(|value| value != 0)
        {
            return Err("recycle_unavailable");
        }
    }
    let capacity = registry_dword(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), w!("MaxCapacity"))?;
    let mut bin = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut bin) }
        .map_err(|_| "recycle_unavailable")?;
    let used = u128::try_from(bin.i64Size).map_err(|_| "recycle_unavailable")?;
    let needed = item.logical_bytes + u128::from(1024u32 * 1024);
    // Leave room for Shell metadata and avoid evicting existing items as part of this job.
    match capacity {
        Some(mib) if used + needed <= u128::from(mib) * 1024 * 1024 => Ok(()),
        None if bin.i64NumItems == 0 && item.logical_bytes <= 1024 * 1024 => Ok(()),
        // 缺省配额不能从卷容量可靠推断，避免在无提示的情况下挤出已有回收项。
        None => Err("recycle_capacity_unknown"),
        _ => Err("recycle_capacity"),
    }
}

#[derive(Default)]
struct Observed {
    guard: Option<File>,
    pre_error: Option<&'static str>,
    post: Option<(HRESULT, Option<IShellItem>)>,
}

#[implement(IFileOperationProgressSink, Agile = false)]
struct Sink {
    item: PlanItem,
    expires_at: u64,
    cancel: Arc<AtomicBool>,
    observed: Rc<RefCell<Observed>>,
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn PreDeleteItem(&self, flags: u32, item: Ref<IShellItem>) -> windows::core::Result<()> {
        let reject = |reason, code: HRESULT| {
            self.observed.borrow_mut().pre_error = Some(reason);
            Err(code.into())
        };
        if self.cancel.load(Ordering::Acquire) {
            return reject("cancelled", E_ABORT);
        }
        if now() >= self.expires_at {
            return reject("plan_expired", E_ABORT);
        }
        {
            let seen = self.observed.borrow();
            if seen.guard.is_some() || seen.pre_error.is_some() || seen.post.is_some() {
                return Err(E_UNEXPECTED.into());
            }
        }
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return reject("recycle_unavailable", E_ACCESSDENIED);
        }
        if !item
            .as_ref()
            .and_then(|item| shell_path(item, SIGDN_FILESYSPATH))
            .is_some_and(|path| crate::software::path_matches(&path, &self.item.path, false))
        {
            return reject("identity_changed", E_ACCESSDENIED);
        }
        let Ok(user) = UserToken::current() else {
            return reject("not_owner", E_ACCESSDENIED);
        };
        if let Err(reason) = recycle_available(&self.item) {
            return reject(reason, E_ACCESSDENIED);
        }
        match hold_item(&self.item, &user) {
            Ok(file) => {
                if self.cancel.load(Ordering::Acquire) {
                    return reject("cancelled", E_ABORT);
                }
                if now() >= self.expires_at {
                    return reject("plan_expired", E_ABORT);
                }
                self.observed.borrow_mut().guard = Some(file);
                Ok(())
            }
            Err(reason) => reject(reason, E_ACCESSDENIED),
        }
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        hr: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        let mut seen = self.observed.borrow_mut();
        if seen.guard.take().is_some() {
            seen.post = Some((hr, recycled.as_ref().cloned()));
        }
        Ok(())
    }

    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_UNEXPECTED.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_UNEXPECTED.into())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_UNEXPECTED.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_UNEXPECTED.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

fn shell_path(item: &IShellItem, kind: SIGDN) -> Option<std::path::PathBuf> {
    unsafe {
        let name = item.GetDisplayName(kind).ok()?;
        if name.is_null() {
            return None;
        }
        let value = std::ffi::OsString::from_wide(name.as_wide()).into();
        CoTaskMemFree(Some(name.0.cast()));
        Some(value)
    }
}

fn shell_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    shell_path(item, kind).map(|path| path.to_string_lossy().into_owned())
}

fn recycle(
    item: &PlanItem,
    cancel: &Arc<AtomicBool>,
    expires_at: u64,
    flags: FILEOPERATION_FLAGS,
) -> (ItemResult, bool) {
    let observed = Rc::new(RefCell::new(Observed::default()));
    let sink: IFileOperationProgressSink = Sink {
        item: item.clone(),
        expires_at,
        cancel: cancel.clone(),
        observed: observed.clone(),
    }
    .into();
    let setup = || unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(flags)?;
        let name: Vec<u16> = item.path.as_os_str().encode_wide().chain([0]).collect();
        let target: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        operation.DeleteItem(&target, &sink)?;
        Ok::<_, windows::core::Error>(operation)
    };
    let operation = match setup() {
        Ok(operation) => operation,
        Err(error) => {
            return (ItemResult::new(item, "failed", error.to_string()), true);
        }
    };
    let _no_dialogs = match NoShellDialogs::install() {
        Ok(hook) => hook,
        Err(error) => {
            return (ItemResult::new(item, "failed", error.to_string()), true);
        }
    };
    let status = unsafe { operation.PerformOperations() };
    let aborted =
        unsafe { operation.GetAnyOperationsAborted() }.map_or(true, |value| value.as_bool());
    let mut observed = observed.borrow_mut();
    if let Some(reason) = observed.pre_error {
        let state = if reason == "cancelled" {
            "cancelled"
        } else {
            "skipped"
        };
        return (ItemResult::new(item, state, reason), true);
    }
    if let Some((hr, recycled)) = observed.post.take() {
        if hr.is_err() {
            return (
                ItemResult::new(item, "failed", format!("HRESULT {:#010x}", hr.0)),
                aborted,
            );
        }
        if let Some(recycled) = recycled {
            let evidence = shell_name(&recycled, SIGDN_DESKTOPABSOLUTEPARSING)
                .or_else(|| shell_name(&recycled, SIGDN_NORMALDISPLAY));
            if let Some(evidence) = evidence {
                let mut row = ItemResult::new(item, "recycled_verified", "recycled_verified");
                row.recycle_item = Some(evidence);
                row.recycled_bytes = item.logical_bytes;
                return (row, aborted);
            }
            return (
                ItemResult::new(item, "unknown", "recycle_evidence_missing"),
                aborted,
            );
        }
    }
    if let Err(error) = status {
        return (ItemResult::new(item, "failed", error.to_string()), aborted);
    }
    (
        ItemResult::new(item, "unknown", "recycle_evidence_missing"),
        aborted,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cleanup_plan::test_recycle_plan, model::TestDir};
    use std::{fs, os::windows::fs::OpenOptionsExt, path::Path};

    fn restore(path: &Path) {
        let script = r#"
            $ErrorActionPreference = 'Stop'
            $shell = New-Object -ComObject Shell.Application
            $bin = $shell.Namespace(10)
            $name = [IO.Path]::GetFileName($env:M4_TEST_FILE)
            $parent = [IO.Path]::GetDirectoryName($env:M4_TEST_FILE)
            $isFixture = {
                $_.Name -ceq $name -and $_.ExtendedProperty('System.Recycle.DeletedFrom') -ceq $parent
            }
            $items = @($bin.Items() | Where-Object $isFixture)
            if ($items.Count -ne 1 -or $items[0].ExtendedProperty('System.Size') -ne 20) {
                throw 'Unique Recycle Bin test item could not be verified'
            }
            $items[0].InvokeVerb('undelete')
            for ($i = 0; $i -lt 50 -and -not (Test-Path -LiteralPath $env:M4_TEST_FILE); $i++) {
                Start-Sleep -Milliseconds 100
            }
            if (-not (Test-Path -LiteralPath $env:M4_TEST_FILE) -or
                @($shell.Namespace(10).Items() | Where-Object $isFixture).Count -ne 0) {
                throw 'Test item did not leave the Recycle Bin and return to its original path'
            }
        "#;
        let status = std::process::Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("M4_TEST_FILE", path)
            .status()
            .unwrap();
        assert!(status.success(), "restore the unique Recycle Bin test item");
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and an enabled Recycle Bin on the .work volume"]
    fn real_recycle_only_test_owned_files_and_restore() {
        let temp = TestDir::new("m4-recycle");
        let _apartment = Apartment::enter().unwrap();
        let suffix = format!("{}-{}", std::process::id(), now());
        let test_folder = temp.0.join("Temp");
        fs::create_dir(&test_folder).unwrap();
        let path = test_folder.join(format!("folder-inspector-m4-{suffix}.tmp"));
        let fixture = b"recycle-test-fixture";
        fs::write(&path, fixture).unwrap();
        let (db, plan) = test_recycle_plan(&temp.0, &path);
        let item = &plan.items[0];
        let token = UserToken::current().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let expires = now() + 30_000;

        {
            let writer = fs::OpenOptions::new()
                .write(true)
                .share_mode(1)
                .open(&path)
                .unwrap();
            assert_eq!(plan.recheck(item, &token).err(), Some("in_use"));
            drop(writer);
        }
        let replacement = temp.0.join("replacement.tmp");
        fs::rename(&path, &replacement).unwrap();
        fs::write(&path, fixture).unwrap();
        assert_eq!(plan.recheck(item, &token).err(), Some("identity_changed"));
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();

        let (blocked, aborted) = recycle(
            item,
            &cancel,
            expires,
            FOF_NOERRORUI | FOFX_EARLYFAILURE | FOF_NOCONFIRMATION,
        );
        if !path.is_file() {
            restore(&path);
        }
        assert!(aborted && blocked.recycle_item.is_none());
        assert_eq!(
            (blocked.state, blocked.reason.as_str()),
            ("skipped", "recycle_unavailable")
        );
        assert_eq!(fs::read(&path).unwrap(), fixture);
        cancel.store(true, Ordering::Release);
        let (blocked, aborted) = recycle(item, &cancel, expires, recycle_flags());
        if !path.is_file() {
            restore(&path);
        }
        assert!(aborted && blocked.state == "cancelled");
        assert_eq!(fs::read(&path).unwrap(), fixture);
        cancel.store(false, Ordering::Release);
        recycle_available(item)
            .expect("test volume must have room without evicting existing items");

        let new_file = test_folder.join("after-preview.tmp");
        fs::write(&new_file, b"outside the fixed plan").unwrap();
        let report = std::thread::spawn(move || run(&db, &plan, &cancel, |_| {}))
            .join()
            .unwrap();
        let row = &report.items[0];
        let aborted = report.any_aborted;
        let had_evidence = row.recycle_item.is_some();
        let source_was_recycled = !path.exists();
        if source_was_recycled {
            restore(&path);
            assert_eq!(fs::read(&path).unwrap(), fixture);
        }
        eprintln!(
            "recycle={} reason={} evidence={} bytes={} aborted={aborted} restored={}",
            row.state,
            row.reason,
            had_evidence,
            row.recycled_bytes,
            source_was_recycled && path.is_file()
        );
        assert!(had_evidence && source_was_recycled && !aborted);
        assert_eq!(row.state, "recycled_verified");
        assert_eq!(row.recycled_bytes, fixture.len() as u128);
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.recycled_bytes, fixture.len() as u128);
        assert_eq!(fs::read(new_file).unwrap(), b"outside the fixed plan");
    }
}
