//! 展开快照中的勾选范围。用户确认后，按预览中列出的路径移动文件。
use crate::{db, model::*, software};
use rusqlite::params;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct Selection {
    pub snapshot: Snapshot,
    pub directories: Vec<DirectorySelection>,
    pub files: Vec<Item>,
}

pub struct DirectorySelection {
    pub directory: String,
    pub all: bool,
    pub exceptions: HashSet<String>,
    pub count: usize,
}

pub struct Item {
    pub path: String,
    pub bytes: Option<u64>,
}

#[derive(Default)]
pub struct Report {
    pub items: Vec<Item>,
    pub bytes: u128,
    pub missing: usize,
    pub(crate) volumes: BTreeMap<String, String>,
}

impl Report {
    pub fn scopes(&self) -> impl Iterator<Item = &str> {
        self.volumes.keys().map(String::as_str)
    }

    fn push(&mut self, item: Item) {
        if let Some(bytes) = item.bytes {
            self.bytes += u128::from(bytes);
        } else {
            self.missing += 1;
        }
        self.items.push(item);
    }
}

fn stale() -> Error {
    Error::new(
        "snapshot_stale",
        "快照、候选范围或勾选明细已变化，请重新扫描后再预览。",
    )
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::new("cancelled", "已取消生成预览，保留原勾选。"));
    }
    Ok(())
}

pub fn run(db: &db::Db, selections: Vec<Selection>, cancel: Arc<AtomicBool>) -> Result<Report> {
    let mut report = Report::default();
    for selection in selections {
        let id = selection.snapshot.id;
        let stop = cancel.clone();
        report = db.read(move |conn| {
            check_cancel(&stop)?;
            let info = db::snapshot(conn, id)?;
            info.require_current()?;
            report
                .volumes
                .insert(info.scope.to_ascii_uppercase(), info.volume_id.clone());
            if selection.snapshot != info {
                return Err(stale());
            }
            if info.source == super::hits::SOURCE {
                // 精简清单没有完整目录索引，只能预览逐个勾选的文件。
                if !selection.directories.is_empty() {
                    return Err(stale());
                }
            } else if !db::has_files(conn, id)? {
                return Err(stale());
            }
            // 文件规则已经在这份快照中逐项匹配，不能再展开其父目录。
            for item in selection.files {
                check_cancel(&stop)?;
                if !in_scope(&info.scope, Path::new(&item.path)) {
                    return Err(stale());
                }
                report.push(item);
            }
            if selection.directories.is_empty() {
                return Ok(report);
            }
            // 与清理明细复用同一子树，不受 UI 分页影响，也不从磁盘补入快照之后的新文件。
            let schema = db::files::bind(conn, id)?;
            let source = db::subtree_source(conn, &schema)?;
            let mut stmt = conn.prepare(&format!(
                "{} SELECT f.name,f.bytes,
                (SELECT d.native FROM directory d WHERE d.snapshot=?1 AND d.id=f.parent_id)
                FROM {source}",
                db::SUBTREE
            ))?;
            for selection in selection.directories {
                check_cancel(&stop)?;
                let dir = Path::new(&selection.directory);
                if !in_scope(&info.scope, dir) {
                    return Err(stale());
                }
                let node = db::locate_directory(conn, id, &selection.directory, true)?.id;
                let start = report.items.len();
                let mut rows = stmt.query(params![id, node])?;
                while let Some(row) = rows.next()? {
                    check_cancel(&stop)?;
                    let name: String = row.get(0)?;
                    let parent: Vec<u8> = row.get(2)?;
                    let path = software::decode(&parent).join(&name);
                    if !valid_path_segment(&name) || !path.starts_with(dir) {
                        return Err(stale());
                    }
                    let path = path.to_string_lossy();
                    if selection.all ^ selection.exceptions.contains(path.as_ref()) {
                        report.push(Item {
                            path: path.into_owned(),
                            bytes: row.get(1)?,
                        });
                    }
                }
                if report.items.len() - start != selection.count {
                    return Err(stale());
                }
            }
            Ok(report)
        })?;
    }
    check_cancel(&cancel)?;
    Ok(report)
}

#[test]
fn preview_keeps_an_explicitly_selected_file_with_unknown_size() -> Result<()> {
    let home = TestDir::new("cleanup-preview");
    let db = db::Db::open(home.0.clone())?;
    let snapshot = db.call(|conn| {
        let id = db::begin(conn, r"C:\", "test", false, false, None)?;
        let rules = crate::rules::Rules::with_custom(Default::default(), vec![], true)?;
        let dirs = [r"C:\Cache", r"C:\Cache\Sub"].map(|path| NativeRow {
            path: path.into(),
            bytes: None,
            attributes: Some(16),
            modified: None,
        });
        db::insert(conn, id, db::prepare(r"C:\", dirs.into(), &rules, &[])?)?;
        let parent_id = Some(db::find_directory(conn, id, r"C:\Cache\Sub")?.id);
        let files = [("a.bin", Some(10)), ("b.bin", None)].map(|(name, bytes)| db::StoredFile {
            parent_id,
            name: name.into(),
            bytes,
            modified: None,
            attrs: None,
        });
        db::insert_files(conn, id, &files, true)?;
        db::finish(conn, id, "complete")?;
        db::snapshot(conn, id)
    })?;
    let path = r"C:\Cache\Sub\b.bin";
    let selected = || {
        vec![Selection {
            snapshot: snapshot.clone(),
            files: Vec::new(),
            directories: vec![DirectorySelection {
                directory: r"C:\Cache".into(),
                all: false,
                exceptions: HashSet::from([path.into()]),
                count: 1,
            }],
        }]
    };
    let preview = run(&db, selected(), Arc::new(AtomicBool::new(false)))?;
    assert_eq!(
        (preview.items.len(), preview.missing, preview.bytes),
        (1, 1, 0)
    );
    assert_eq!(preview.items[0].path, path);
    assert_eq!(preview.items[0].bytes, None);
    let mut exact = selected();
    exact[0].directories.clear();
    exact[0].files.push(Item {
        path: path.into(),
        bytes: None,
    });
    let preview = run(&db, exact, Arc::new(AtomicBool::new(false)))?;
    assert_eq!(
        preview.volumes.get(&snapshot.scope),
        Some(&snapshot.volume_id)
    );
    assert_eq!(preview.items.len(), 1);
    assert_eq!(preview.items[0].path, path);
    let cancelled = run(&db, selected(), Arc::new(AtomicBool::new(true)));
    assert!(matches!(cancelled, Err(e) if e.code == "cancelled"));
    Ok(())
}
