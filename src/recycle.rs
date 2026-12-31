//! 回收站按批次记录原路径。清理只移动文件，永久删除只接受已回收条目的键。
use crate::{
    db::preview,
    inspect,
    model::{Error, Result, now},
    settings::write_atomic,
    storage::{self, pin_directory as pin},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ, FileRenameInfo,
        SetFileInformationByHandle,
    },
};

const SAMPLES: [(&str, usize); 3] = [
    ("预览缓存.bin", 65536),
    ("会话日志.log", 8192),
    ("临时数据.tmp", 1024),
];

pub enum Action {
    List,
    Simulate,
    Move(preview::Report),
    Restore(Vec<Key>),
    Purge(Vec<Key>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    pub batch: u64,
    slot: usize,
    identity: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Moving,
    Stored,
    Restoring,
    Deleting,
    Review,
    Restored,
    Deleted,
    Skipped,
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub key: Key,
    pub state: State,
    #[serde(default)]
    pub issue: Option<String>,
    #[serde(default)]
    pub original: PathBuf,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub sample: bool,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.original
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    }

    fn stored(&self, root: &Path) -> PathBuf {
        root.join(format!("{}-{}.bin", self.key.batch, self.key.slot))
    }

    fn contents(&self) -> Vec<u8> {
        let mut bytes =
            format!("DirLens sample {} {}\r\n", self.key.batch, self.name()).into_bytes();
        bytes.resize(SAMPLES[self.key.slot].1, b' ');
        bytes
    }

    // 移入成功后才记下回收站内的文件，恢复和清空沿用同一份记录。
    fn record(&mut self, file: &File) -> Result<()> {
        let info = storage::handle_info(file)?;
        self.bytes = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        self.key.identity = identity(&info);
        Ok(())
    }

    fn verified(&self, path: &Path, modify: bool) -> Result<File> {
        if !self.sample {
            let file = open_file(path, modify)?;
            if self.key.identity != identity(&storage::handle_info(&file)?) {
                return Err(invalid("回收站中的文件已被替换，已保留"));
            }
            return Ok(file);
        }
        let mut file = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ.0 | if modify { DELETE.0 } else { 0 })
            .share_mode(if modify { 0 } else { FILE_SHARE_READ.0 })
            .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).0)
            .open(path)?;
        let meta = file.metadata()?;
        let flags = inspect::decode_attributes(Some(meta.file_attributes()));
        if !meta.is_file()
            || flags.reparse_point
            || flags.offline
            || flags.cloud_placeholder
            || flags.cloud_partial
            || flags.system
            || flags.readonly
            || meta.len() != self.bytes
            || storage::handle_info(&file)?.nNumberOfLinks != 1
            || storage::payload_id(&file)? != self.key.identity
        {
            return Err(invalid("文件已替换、存在链接或属性异常，已保留"));
        }
        let mut bytes = vec![0; SAMPLES[self.key.slot].1];
        file.read_exact(&mut bytes)?;
        if bytes != self.contents() {
            return Err(invalid("模拟文件内容已改变，已保留"));
        }
        Ok(file)
    }

    // 中断后只核对两端现状，不自动重放移动或永久删除。
    fn reconcile(&mut self, root: &Path) -> Result<()> {
        let stored = self.stored(root);
        if stored.try_exists()? {
            // 中断时可能根本没有完成移动，不能凭目标同名认领、继而清空别人的文件。
            if !self.sample && self.key.identity.is_empty() {
                self.state = State::Review;
                self.issue = Some(format!(
                    "回收中断，无法确认归属，请手动核对 {}",
                    stored.display()
                ));
                return Ok(());
            }
            self.verified(&stored, false)?;
            self.state = State::Stored;
        } else if !self.sample && self.state == State::Moving {
            self.state = State::Skipped;
            self.issue = Some("回收中断，未找到回收文件".into());
        } else if matches!(self.state, State::Moving | State::Restoring) {
            let _dir = pin(self.original.parent().unwrap())?;
            self.verified(&self.original, false)?;
            self.state = if self.state == State::Restoring {
                State::Restored
            } else {
                State::Skipped
            };
        } else {
            return Err(invalid("未找到回收文件，无法确认操作结果"));
        }
        Ok(())
    }

    fn execute(&mut self, root: &Path) -> Result<State> {
        let stored = self.stored(root);
        if self.state == State::Moving && !self.sample {
            let file = open_file(&self.original, true)?;
            rename(&file, &stored)?;
            self.state = State::Review;
            self.record(&file)?;
            return Ok(State::Stored);
        }
        if self.state == State::Deleting {
            let file = self.verified(&stored, true)?;
            storage::unlink_handle(&file).map_err(|e| invalid(format!("无法删除：{e}")))?;
            return Ok(State::Deleted);
        }
        let dir = self.original.parent().unwrap();
        if self.state == State::Restoring && !dir.try_exists()? {
            fs::create_dir_all(dir)?;
        }
        let _dir = pin(dir)?;
        let (from, to, done) = match self.state {
            State::Moving => (&self.original, &stored, State::Stored),
            State::Restoring => (&stored, &self.original, State::Restored),
            _ => return Err(invalid("回收记录状态无效")),
        };
        if to.try_exists()? {
            return Err(invalid("目标已有同名文件，未覆盖"));
        }
        rename(&self.verified(from, true)?, to)?;
        Ok(done)
    }
}

#[derive(Default)]
pub struct Report {
    pub entries: Vec<Entry>,
    pub completed: usize,
    pub failed: usize,
}

fn valid_original(path: &Path, root: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    crate::model::valid_absolute_path(raw)
        && raw.as_bytes().get(1) == Some(&b':')
        && path.file_name().is_some()
        && !crate::software::path_matches(path, root, true)
        && !raw[3..]
            .split(['/', '\\'])
            .next()
            .is_some_and(|part| part.eq_ignore_ascii_case(".dir-lens-recycle"))
}

fn open_file(path: &Path, modify: bool) -> Result<File> {
    Ok(OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | if modify { DELETE.0 } else { 0 })
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).0)
        .open(path)?)
}

fn identity(info: &BY_HANDLE_FILE_INFORMATION) -> String {
    format!(
        "{:08x}:{:08x}{:08x}:{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    )
}

// 只在源盘内重命名。其他盘不可写时单独报错，不退回到复制后删除。
fn bin<'a>(
    root: &'a Path,
    entry: &Entry,
    create: bool,
    bins: &'a mut HashMap<PathBuf, Result<File>>,
) -> Result<&'a Path> {
    if entry.sample || entry.original.components().next() == root.components().next() {
        return Ok(root);
    }
    let drive = entry
        .original
        .ancestors()
        .last()
        .ok_or_else(|| invalid("原路径无效"))?;
    let dir = drive.join(".dir-lens-recycle");
    if !bins.contains_key(&dir) {
        let opened = (|| {
            if !storage::local_folder(&dir) {
                return Err(invalid("原盘不可用"));
            }
            if create {
                fs::create_dir_all(&dir)?;
            }
            pin(&dir)
        })();
        bins.insert(dir.clone(), opened);
    }
    let (path, opened) = bins.get_key_value(&dir).unwrap();
    opened.as_ref().map_err(Clone::clone)?;
    Ok(path)
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new("recycle", message)
}

fn rename(file: &File, to: &Path) -> Result<()> {
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    let len = size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    let mut buffer = vec![0usize; len.div_ceil(size_of::<usize>())];
    // SAFETY: 缓冲按指针对齐，留有完整 UTF-16 尾数组和终止符。零初始化禁止替换目标。
    unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.cast(),
            len as u32,
        )
    }
    .map_err(|e| invalid(format!("同盘移动失败，未覆盖目标：{e}")))
}

fn simulate(root: &Path, batch: u64) -> Result<Vec<Entry>> {
    let dir = root.join(batch.to_string());
    fs::create_dir(&dir)?;
    let _dir = pin(&dir)?;
    let mut entries = Vec::new();
    for (slot, (name, size)) in SAMPLES.iter().enumerate() {
        let mut entry = Entry {
            key: Key {
                batch,
                slot,
                identity: String::new(),
            },
            original: dir.join(name),
            sample: true,
            bytes: *size as u64,
            state: State::Moving,
            issue: None,
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&entry.original)?;
        file.write_all(&entry.contents())?;
        file.sync_all()?;
        entry.key.identity = storage::payload_id(&file)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn bin_root(home: &Path) -> Result<PathBuf> {
    let root = home.join("recycle");
    // 已有的样例也能在升级后恢复。
    let legacy = home.join("recycle-demo");
    Ok(if !root.try_exists()? && legacy.try_exists()? { legacy } else { root })
}

fn read_journal(journal: &Path) -> Result<BufReader<File>> {
    if !journal.try_exists()? || storage::is_reparse_point(journal)? {
        return Err(invalid("回收记录缺失或路径包含链接，已保留所有文件"));
    }
    // 大批量回收的结果可能比移动前的清单大，不能受配置文件 32 MiB 上限影响。
    Ok(BufReader::new(File::open(journal)?))
}

pub(crate) fn recorded_usage(home: &Path) -> Result<(usize, u128)> {
    // 维护页只汇总记录，不访问各盘的回收文件，也不触发中断恢复。
    #[derive(Deserialize)]
    struct Record {
        state: State,
        #[serde(default)]
        bytes: u64,
    }
    let root = bin_root(home)?;
    if !root.try_exists()? {
        return Ok((0, 0));
    }
    if storage::has_reparse_ancestor(&root) {
        return Err(invalid("回收站目录包含链接"));
    }
    let _root = pin(&root)?;
    let records: Vec<Record> = serde_json::from_reader(read_journal(&root.join("records.json"))?)?;
    Ok(records.iter().filter(|r| r.state == State::Stored)
        .fold((0, 0), |(n, bytes), r| (n + 1, bytes + u128::from(r.bytes))))
}

pub(crate) fn run(home: &Path, action: Action) -> Result<Report> {
    if !home.is_absolute() || !storage::local_folder(home) {
        return Err(invalid("回收站仅支持本机目录"));
    }
    let _parents = home
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(pin)
        .collect::<Result<Vec<_>>>()?;
    let root = bin_root(home)?;
    let mut bins = HashMap::new();
    let fresh = !root.try_exists()?;
    if fresh {
        match action {
            Action::List => return Ok(Report::default()),
            Action::Simulate | Action::Move(_) => (),
            _ => return Err(invalid("回收站已移动或不可用")),
        }
        fs::create_dir(&root)?;
    }
    let _root = pin(&root)?;
    let journal = root.join("records.json");
    if fresh {
        let mut file = File::create_new(&journal)?;
        file.write_all(b"[]")?;
        file.sync_all()?;
    }
    let mut entries: Vec<Entry> = serde_json::from_reader(read_journal(&journal)?)?;
    let mut seen = HashSet::new();
    let mut dirty = false;
    for entry in &mut entries {
        let key = &entry.key;
        if !seen.insert((key.batch, key.slot)) {
            return Err(invalid("回收记录异常，已停止操作"));
        }
        if entry.state == State::Skipped {
            continue;
        }
        if entry.sample || entry.original.as_os_str().is_empty() {
            let (name, size) = SAMPLES
                .get(key.slot)
                .ok_or_else(|| invalid("样例记录异常"))?;
            entry.original = root.join(key.batch.to_string()).join(name);
            entry.sample = true;
            entry.bytes = *size as u64;
        } else if !valid_original(&entry.original, &root) {
            return Err(invalid("回收记录中的原路径无效"));
        }
        if matches!(action, Action::Move(_))
            || (!entry.sample
                && entry.state == State::Review
                && key.identity.is_empty()
                && entry.issue.is_some())
        {
            continue;
        }
        if matches!(
            entry.state,
            State::Moving | State::Restoring | State::Deleting | State::Review
        ) {
            entry.issue = None;
            match bin(&root, entry, false, &mut bins).and_then(|dir| entry.reconcile(dir)) {
                Ok(()) => dirty = true,
                Err(e) => entry.issue = Some(e.detail),
            }
        } else if entry.sample
            && matches!(action, Action::List)
            && entry.state == State::Stored
            && let Err(e) = entry.verified(&entry.stored(&root), false)
        {
            entry.state = State::Review;
            entry.issue = Some(e.detail);
            dirty = true;
        }
    }

    let mut report = Report::default();
    let mut pending = Vec::new();
    let moving_files = matches!(action, Action::Move(_));
    match action {
        Action::List => (),
        Action::Simulate | Action::Move(_) => {
            let batch = now();
            if seen.iter().any(|&(id, _)| id == batch) {
                return Err(invalid("批次时间重复，请重试"));
            }
            let added = match action {
                Action::Move(plan) => {
                    // 盘符可能在预览后被复用。每个卷只查一次，其他卷继续处理。
                    let volumes: HashMap<_, _> = plan
                        .volumes
                        .into_iter()
                        .map(|(scope, id)| {
                            let result = crate::service::verify_mount(&scope, &id);
                            (scope, result)
                        })
                        .collect();
                    let mut added = Vec::with_capacity(plan.items.len());
                    for (slot, item) in plan.items.into_iter().enumerate() {
                        let original = PathBuf::from(item.path);
                        let issue = if valid_original(&original, &root) {
                            let scope = original.to_str().unwrap()[..3].to_ascii_uppercase();
                            match volumes.get(&scope) {
                                Some(Ok(())) => None,
                                Some(Err(e)) => Some(e.detail.clone()),
                                None => Some("预览中没有此卷".into()),
                            }
                        } else {
                            Some("路径无效或属于回收站自身".into())
                        };
                        added.push(Entry {
                            key: Key {
                                batch,
                                slot,
                                identity: String::new(),
                            },
                            state: if issue.is_none() {
                                State::Moving
                            } else {
                                State::Skipped
                            },
                            original,
                            bytes: item.bytes.unwrap_or_default(),
                            sample: false,
                            issue,
                        });
                    }
                    added
                }
                _ => simulate(&root, batch)?,
            };
            pending.extend((0..added.len()).filter(|&i| added[i].state == State::Moving));
            report.failed = added.len() - pending.len();
            dirty = true;
            entries.splice(0..0, added);
        }
        Action::Purge(ref keys) | Action::Restore(ref keys) => {
            let selected: HashSet<_> = keys.iter().collect();
            for (i, entry) in entries.iter_mut().enumerate() {
                if entry.state == State::Stored && selected.contains(&entry.key) {
                    entry.state = if matches!(action, Action::Purge(_)) {
                        State::Deleting
                    } else {
                        State::Restoring
                    };
                    pending.push(i);
                }
            }
            report.failed = selected.len() - pending.len();
        }
    }
    if !pending.is_empty() {
        // 先落盘本次明确选中的文件和操作意图，确认清空后新增的记录不能被顺带删除。
        write_atomic(&journal, &serde_json::to_vec(&entries)?)?;
        for i in pending {
            let entry = &mut entries[i];
            let moving = entry.state == State::Moving;
            let dir = bin(&root, entry, moving, &mut bins);
            match dir
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|dir| entry.execute(dir))
            {
                Ok(state) => {
                    entry.state = state;
                    entry.issue = None;
                    report.completed += 1;
                }
                Err(error) => {
                    entry.state = if entry.state == State::Moving {
                        State::Skipped
                    } else if moving {
                        State::Review
                    } else if dir
                        .and_then(|dir| entry.verified(&entry.stored(dir), false))
                        .is_err()
                    {
                        State::Review
                    } else {
                        State::Stored
                    };
                    entry.issue = Some(error.detail);
                    report.failed += 1;
                }
            }
        }
        dirty = true;
    }
    if dirty {
        if moving_files && report.failed > 0 {
            entries[..report.completed + report.failed].sort_by_key(|e| e.issue.is_none());
        }
        write_atomic(&journal, &serde_json::to_vec(&entries)?).map_err(|e| {
            invalid(format!(
                "回收结果未保存，请刷新回收站查看文件去向。{}",
                e.detail
            ))
        })?;
    }
    report.entries = entries;
    Ok(report)
}

#[cfg(test)]
#[path = "test_dir.rs"]
mod test_dir;

#[cfg(test)]
mod tests {
    use super::{test_dir::TestDir, *};
    use crate::settings::write_json;

    #[test]
    fn move_uses_preview_paths_and_keeps_failures_independent() -> Result<()> {
        let home = TestDir::new("recycle-move");
        let source = home.0.join("cache");
        fs::create_dir(&source)?;
        let paths =
            ["同名.tmp", "missing.log", "busy.bin", "empty.bin"].map(|name| source.join(name));
        let items = paths
            .iter()
            .map(|p| preview::Item {
                path: p.to_str().unwrap().to_owned(),
                bytes: Some(100),
            })
            .collect();
        fs::write(&paths[0], b"replacement")?;
        fs::write(&paths[2], b"busy")?;
        fs::write(&paths[3], b"")?;
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&paths[2])?;
        let other = source.join("unselected.bin");
        fs::write(&other, b"keep")?;
        let run = |action| super::run(&home.0, action);
        let scope = home
            .0
            .ancestors()
            .last()
            .unwrap()
            .to_str()
            .unwrap()
            .to_ascii_uppercase();
        let volume = crate::service::volume_id(&scope);
        let plan = |items, id| preview::Report {
            items,
            volumes: [(scope.clone(), id)].into(),
            ..Default::default()
        };
        let wrong = run(Action::Move(plan(
            vec![preview::Item {
                path: other.to_string_lossy().into_owned(),
                bytes: None,
            }],
            "other-volume".into(),
        )))?;
        assert_eq!((wrong.completed, wrong.failed), (0, 1));
        assert!(wrong.entries[0].issue.as_ref().unwrap().contains("卷身份"));
        assert!(other.exists());
        let report = run(Action::Move(plan(items, volume)))?;
        drop(lock);
        assert_eq!(
            (report.completed, report.failed),
            (2, 2),
            "{:?}",
            report.entries.iter().map(|e| &e.issue).collect::<Vec<_>>()
        );
        assert!(!paths[0].exists() && !paths[3].exists());
        assert_eq!(fs::read(&paths[2])?, b"busy");
        assert_eq!(fs::read(&other)?, b"keep");
        let mut entries = run(Action::List)?.entries;
        entries.retain(|e| e.key.batch != wrong.entries[0].key.batch);
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.state == State::Skipped && e.issue.is_some())
                .count(),
            2
        );
        let moved = entries.iter().find(|e| e.original == paths[0]).unwrap();
        assert_eq!(moved.bytes, 11);
        let empty = entries.iter().find(|e| e.original == paths[3]).unwrap();
        fs::write(&paths[0], b"new")?;
        let restore = || run(Action::Restore(vec![moved.key.clone()]));
        assert_eq!(restore()?.failed, 1);
        assert_eq!(fs::read(&paths[0])?, b"new");
        fs::remove_file(&paths[0])?;
        assert_eq!(restore()?.completed, 1);
        assert_eq!(fs::read(&paths[0])?, b"replacement");
        assert_eq!(run(Action::Purge(vec![empty.key.clone()]))?.completed, 1);
        assert!(!empty.stored(&home.0.join("recycle")).exists());
        Ok(())
    }

    #[test]
    fn unrecorded_target_stays_out_of_restore_and_purge() -> Result<()> {
        let home = TestDir::new("recycle-unowned");
        let root = home.0.join("recycle");
        fs::create_dir(&root)?;
        let entry = Entry {
            key: Key {
                batch: now(),
                slot: 0,
                identity: String::new(),
            },
            original: home.0.join("not-moved.bin"),
            sample: false,
            state: State::Moving,
            bytes: 1,
            issue: None,
        };
        let target = entry.stored(&root);
        let key = entry.key.clone();
        fs::write(&target, b"unrelated")?;
        write_json(&root.join("records.json"), &[entry])?;
        for action in [
            Action::List,
            Action::Restore(vec![key.clone()]),
            Action::Purge(vec![key]),
        ] {
            let report = run(&home.0, action)?;
            assert_eq!(report.completed, 0);
            assert_eq!(report.entries[0].state, State::Review);
            assert!(report.entries[0].key.identity.is_empty());
            assert_eq!(fs::read(&target)?, b"unrelated");
        }
        Ok(())
    }

    #[test]
    fn recovery_never_overwrites_or_purges_unselected_files() -> Result<()> {
        let home = TestDir::new("recycle");
        let root = home.0.join("recycle");
        let perform = |action| run(&home.0, action);
        assert!(perform(Action::List)?.entries.is_empty());
        assert!(!root.exists());
        let report = perform(Action::Simulate)?;
        let keys: Vec<_> = report.entries.iter().map(|e| e.key.clone()).collect();
        let entries = &report.entries;
        assert_eq!(report.completed, 3, "{:?}", entries[0].issue);
        for e in entries {
            assert!(!e.original.exists());
            assert_eq!(fs::read(e.stored(&root))?, e.contents());
        }
        fs::write(&entries[1].original, b"new")?;
        let restored = perform(Action::Restore(keys.clone()))?;
        assert_eq!((restored.completed, restored.failed), (2, 1));
        assert_eq!(fs::read(&entries[0].original)?, entries[0].contents());
        assert_eq!(fs::read(&entries[1].original)?, b"new");
        assert!(entries[1].stored(&root).exists());
        let foreign = root.join("unmanaged.txt");
        fs::write(&foreign, b"keep")?;
        let newer = perform(Action::Simulate)?;
        let removed = perform(Action::Purge(keys))?;
        assert_eq!((removed.completed, removed.failed), (1, 2));
        assert!(!entries[1].stored(&root).exists());
        assert!(newer.entries[0].stored(&root).exists());
        assert_eq!(fs::read(foreign)?, b"keep");
        assert!(entries[0].original.exists());
        Ok(())
    }

    #[test]
    fn locked_linked_and_edited_samples_survive_purge_and_can_be_rechecked() -> Result<()> {
        let home = TestDir::new("recycle-guard");
        let root = home.0.join("recycle");
        let entries = run(&home.0, Action::Simulate)?.entries;
        let keys = || entries.iter().map(|e| e.key.clone()).collect();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(entries[0].stored(&root))?;
        let link = root.join("another-name");
        fs::hard_link(entries[1].stored(&root), &link)?;
        let edited = entries[2].stored(&root);
        fs::write(&edited, vec![0; entries[2].bytes as usize])?;
        let report = run(&home.0, Action::Purge(keys()))?;
        assert_eq!((report.completed, report.failed), (0, 3));
        assert!(report.entries.iter().all(|e| e.state == State::Review));
        drop(lock);
        fs::remove_file(link)?;
        fs::remove_dir(entries[0].original.parent().unwrap())?;
        let restored = run(&home.0, Action::Restore(keys()))?;
        assert_eq!((restored.completed, restored.failed), (2, 1));
        assert_eq!(fs::read(edited)?, vec![0; entries[2].bytes as usize]);
        assert!(entries[0].original.exists() && entries[1].original.exists());
        Ok(())
    }

    #[test]
    fn interrupted_moves_and_tampering_are_reconciled_without_replaying_deletes() -> Result<()> {
        let home = TestDir::new("recycle-restart");
        let root = home.0.join("recycle");
        fs::create_dir(&root)?;
        let mut entries = simulate(&root, now())?;
        entries[0].execute(&root)?;
        entries[1].execute(&root)?;
        entries[1].state = State::Deleting;
        let journal = root.join("records.json");
        write_json(&journal, &entries)?;
        let report = run(&home.0, Action::List)?;
        assert_eq!(
            report.entries.iter().map(|e| e.state).collect::<Vec<_>>(),
            [State::Stored, State::Stored, State::Skipped]
        );
        entries[0].state = State::Restoring;
        entries[0].execute(&root)?;
        write_json(&journal, &entries)?;
        let report = run(&home.0, Action::List)?;
        assert_eq!(report.entries[0].state, State::Restored);
        assert!(entries[1].stored(&root).exists());
        let key = entries[1].key.clone();
        let saved = entries[1].stored(&root);
        let moved = saved.with_extension("saved");
        fs::rename(&saved, &moved)?;
        fs::write(&saved, entries[1].contents())?;
        let report = run(&home.0, Action::Purge(vec![key]))?;
        assert_eq!((report.failed, report.completed), (1, 0));
        assert!(saved.exists() && moved.exists());
        Ok(())
    }
}
