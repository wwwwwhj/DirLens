//! 按卷压缩规则命中项。跨盘查重结束后，五页清单一起替换上次结果。
use super::{CleanupMode, CleanupScan};
use crate::{
    db::{
        self,
        derived::{Key, Packed},
    },
    model::*,
    settings::CustomRule,
};
use rusqlite::{Connection, params};
use std::{collections::HashMap, path::Path};

pub(crate) const SOURCE: &str = "cleanup-hits-v1";
const PAGE: usize = 2048;

pub(crate) fn signature(custom: &[CustomRule]) -> Result<Vec<u8>> {
    use ring::digest::{Context, SHA256};
    let mut h = Context::new(&SHA256);
    h.update(include_bytes!("../../../rules/cleanup/diskacc.json"));
    h.update(include_bytes!("../../../rules/cleanup/sizes.json"));
    h.update(include_bytes!("../../../rules/cleanup/retention.json"));
    h.update(&serde_json::to_vec(custom).map_err(|e| Error::new("rules", e.to_string()))?);
    Ok(h.finish().as_ref().to_vec())
}

fn stale() -> Error {
    Error::new(
        "cleanup_cache",
        "清理规则已变化或命中清单不完整，请连接 Everything 后刷新。",
    )
}

fn key(info: &Snapshot, mode: CleanupMode, page: usize, signature: &[u8]) -> Result<Key> {
    Key::new(
        info,
        info,
        &format!("hits-{mode:?}-{page}"),
        (
            &info.scope,
            &info.volume_id,
            info.id,
            info.started,
            info.revision,
            signature,
        ),
    )
    .ok_or_else(stale)
}

// 同一规则在同一页可能命中数千个文件，只存一份说明和勾选策略。
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Block {
    groups: Vec<Attribution>,
    files: Vec<(String, Option<String>, Option<i64>, Option<u32>, usize)>,
}

#[derive(Default)]
pub(crate) struct Pages {
    block: Block,
    groups: HashMap<(Option<String>, String, Option<String>), usize>,
    count: usize,
    packed: Vec<Packed>,
}

impl Pages {
    pub(crate) fn push(
        &mut self,
        info: &Snapshot,
        mode: CleanupMode,
        file: FileEntry,
        signature: &[u8],
    ) -> Result<()> {
        let at = file.attribution;
        let group = (
            at.candidates.first().map(|c| c.id.clone()),
            at.classification.summary.clone(),
            at.classification.precondition.clone(),
        );
        let index = *self.groups.entry(group).or_insert_with(|| {
            self.block.groups.push(at);
            self.block.groups.len() - 1
        });
        self.block
            .files
            .push((file.path, file.bytes, file.modified, file.attributes, index));
        self.count += 1;
        if self.block.files.len() == PAGE {
            self.flush(info, mode, signature)?;
        }
        Ok(())
    }

    fn flush(&mut self, info: &Snapshot, mode: CleanupMode, signature: &[u8]) -> Result<()> {
        if !self.block.files.is_empty() {
            self.packed.push(
                key(info, mode, self.packed.len() + 1, signature)?
                    .pack(&self.block)
                    .ok_or_else(|| {
                        Error::new("cleanup_cache", "清理清单分块过大，未替换上次结果。")
                    })?,
            );
            self.block.files.clear();
            self.block.groups.clear();
            self.groups.clear();
        }
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        info: &Snapshot,
        mode: CleanupMode,
        signature: &[u8],
    ) -> Result<Vec<Packed>> {
        self.flush(info, mode, signature)?;
        self.packed.push(
            key(info, mode, 0, signature)?
                .pack(&self.count)
                .ok_or_else(stale)?,
        );
        Ok(self.packed)
    }
}

pub(crate) fn pack(
    info: &Snapshot,
    mode: CleanupMode,
    files: Vec<FileEntry>,
    signature: &[u8],
) -> Result<Vec<Packed>> {
    let mut pages = Pages::default();
    for file in files {
        pages.push(info, mode, file, signature)?;
    }
    pages.finish(info, mode, signature)
}

pub(crate) fn load(
    conn: &Connection,
    info: &Snapshot,
    mode: CleanupMode,
    signature: &[u8],
) -> Result<CleanupScan> {
    let count: usize = key(info, mode, 0, signature)?
        .load(conn)
        .ok_or_else(stale)?;
    let mut scan = CleanupScan::default();
    for page in 1..=count.div_ceil(PAGE) {
        let block: Block = key(info, mode, page, signature)?
            .load(conn)
            .ok_or_else(stale)?;
        if block.files.len() != (count - scan.files.len()).min(PAGE) {
            return Err(stale());
        }
        for (path, bytes, modified, attributes, index) in block.files {
            let p = Path::new(&path);
            if !in_scope(&info.scope, p) || !valid_absolute_path(&path) {
                return Err(stale());
            }
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(stale)?
                .to_owned();
            scan.files.push(FileEntry {
                path,
                name,
                bytes,
                modified,
                attributes,
                size_state: "indexed",
                attribution: block.groups.get(index).ok_or_else(stale)?.clone(),
            });
        }
    }
    Ok(scan)
}

pub(crate) fn discard_incomplete(conn: &mut Connection) -> Result<()> {
    // 只有完整快照能用于清理。取消或中断的索引无需像常规历史那样保留。
    let removed = conn.execute(
        "DELETE FROM snapshot WHERE state NOT IN ('complete','collecting')",
        [],
    )?;
    if removed > 0 {
        db::after_publish(conn, removed);
        db::files::reap(conn)?;
    }
    Ok(())
}

pub(crate) fn publish(conn: &mut Connection, reports: Vec<(Snapshot, Vec<Packed>)>) -> Result<()> {
    let tx = conn.transaction()?;
    let mut removed = 0;
    for (info, pages) in reports {
        let id = info.id;
        if info.source == SOURCE {
            if tx.execute(
                "UPDATE snapshot SET count=?1 WHERE id=?2 AND state='collecting'
                AND source=?3 AND scope=?4 AND volume_id=?5 AND started=?6",
                params![
                    info.count,
                    id,
                    SOURCE,
                    info.scope,
                    info.volume_id,
                    info.started
                ],
            )? != 1
            {
                return Err(stale());
            }
            let (published, deleted) = db::finish_transaction(&tx, id, "complete", 1)?;
            if published.revision != info.revision {
                return Err(stale());
            }
            removed += deleted;
            for page in pages {
                page.store(&tx)?;
            }
            continue;
        }
        // 旧版本遗留的完整清理快照可原地收缩。
        removed += 1;
        if db::snapshot(&tx, id)? != info || !db::has_files(&tx, id)? {
            return Err(stale());
        }
        tx.execute(
            "DELETE FROM snapshot_result WHERE first=?1 OR last=?1",
            [id],
        )?;
        for page in pages {
            page.store(&tx)?;
        }
        db::clear_main_cache(&tx, id)?;
        tx.execute("DELETE FROM main.file WHERE snapshot=?1", [id])?;
        tx.execute("DELETE FROM main.directory WHERE snapshot=?1", [id])?;
        tx.execute("DELETE FROM main.explanation WHERE snapshot=?1", [id])?;
        tx.execute("UPDATE snapshot_file SET ready=-1 WHERE id=?1", [id])?;
        tx.execute(
            "UPDATE snapshot SET source=?1,files_complete=0,file_count=0 WHERE id=?2",
            params![SOURCE, id],
        )?;
    }
    tx.commit()?;
    db::after_publish(conn, removed);
    db::files::reap(conn)?;
    Ok(())
}
