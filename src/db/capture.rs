//! 首批已在正式库可读。剩余页直接写最终快照，发布只更改管理库里的指向。
//! 文件名先登记，进程异常退出后仍能按登记清理，不需要枚举或按路径发现快照文件。
use super::{
    Connection, Error, MAX_ROWS, NEW_PAGE_BYTES, Path, Prepared, PreparedEvidence, Result,
    RollupSizes, Snapshot, StoredFile, append_rows, configure_writer, files, finish_transaction,
    params, snapshot,
};
use rusqlite::{OpenFlags, TransactionBehavior};
use std::collections::HashMap;

const COLUMNS: &str = "id,snapshot,native,parent,name,search,bytes,attrs,purpose,owner_level,attribution,parent_id,size_state,has_children,system_scope,junk_class,deletability,modified";
pub(super) const TYPES: [&str; 4] = ["purpose", "system_scope", "junk_class", "deletability"];

#[derive(Default)]
pub(super) struct Counts([HashMap<String, u32>; 4]);

impl Counts {
    fn increment(&mut self, i: usize, value: &str) {
        if let Some(n) = self.0[i].get_mut(value) {
            *n += 1
        } else {
            self.0[i].insert(value.to_owned(), 1);
        }
    }
    pub(super) fn add(&mut self, e: &PreparedEvidence) {
        self.increment(0, &e.purpose);
        self.increment(1, &e.system_scope);
        self.increment(2, &e.junk_class);
        self.increment(3, &e.deletability);
    }
    pub(super) fn read(conn: &Connection, schema: &str) -> Result<Self> {
        let mut result = Self::default();
        let mut stmt = conn.prepare(&format!(
            "SELECT purpose,system_scope,junk_class,deletability FROM {schema}.directory NOT INDEXED"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            for i in 0..4 {
                result.increment(
                    i,
                    row.get_ref(i)?
                        .as_str()
                        .map_err(|_| Error::new("database", "分类记录格式错误"))?,
                );
            }
        }
        Ok(result)
    }
    pub(super) fn save(&self, conn: &Connection, schema: &str) -> Result<()> {
        conn.execute(&format!("DELETE FROM {schema}.totals"), [])?;
        let mut put = conn.prepare(&format!("INSERT INTO {schema}.totals VALUES (?1,?2,?3)"))?;
        for (kind, map) in TYPES.iter().zip(&self.0) {
            for (key, n) in map {
                put.execute(params![kind, key, n])?;
            }
        }
        Ok(())
    }
}

pub(crate) struct Capture {
    conn: Connection,
    catalog: Connection,
    id: i64,
    name: String,
    file: std::fs::File,
    preview: u32,
    added: u32,
    missing: u32,
    file_count: u32,
    files_complete: bool,
    inline_rollup_missing: Option<i64>,
    counts: Counts,
    pending_indexes: &'static [&'static str],
}

pub(super) const PARENT_NAME: &str =
    "CREATE INDEX IF NOT EXISTS directory_parent_name ON directory(parent_id,name COLLATE NOCASE,id)";

const DIRECTORY_INDEXES: &[&str] = &[
    PARENT_NAME,
    "CREATE INDEX directory_parent_size ON directory(parent_id,bytes DESC,name COLLATE NOCASE,id)",
    // 反向遍历时仍按名称和 ID 正序，避免最小目录页重排全部零字节目录。
    "CREATE INDEX directory_size ON directory(bytes DESC,name COLLATE NOCASE DESC,id DESC)",
    "CREATE INDEX directory_junk_size ON directory(bytes DESC,name COLLATE NOCASE,id)
        WHERE junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')",
    "CREATE INDEX directory_junk_class_size ON directory(junk_class,bytes DESC,name COLLATE NOCASE,id)
        WHERE junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')",
    "CREATE INDEX directory_purpose_size ON directory(purpose,bytes DESC,name COLLATE NOCASE,id)",
    "CREATE INDEX directory_attribution ON directory(attribution)",
    // 精确查询和子树核对共用路径索引，写入目录时无需按清理规则筛选。
    "CREATE INDEX directory_full_path ON directory(search)",
    "CREATE INDEX directory_name ON directory(name COLLATE NOCASE)",
    "CREATE INDEX directory_modified ON directory(modified)",
    "CREATE INDEX directory_missing ON directory(bytes DESC,name COLLATE NOCASE,id)
        WHERE bytes IS NULL OR size_state='partial'",
    "CREATE INDEX directory_policy ON directory(
        CASE deletability WHEN 'deletable' THEN 0 WHEN 'conditional_delete' THEN 1
        WHEN 'official_tool_only' THEN 2 WHEN 'do_not_delete' THEN 4 ELSE 3 END,bytes DESC,id)",
];

impl Capture {
    pub(crate) fn open(home: &Path, id: i64, preview: u32) -> Result<Self> {
        let file = home.join("inventory.sqlite3");
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut catalog = Connection::open_with_flags(&file, flags)?;
        catalog.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000; PRAGMA synchronous=FULL; PRAGMA cache_size=-2048;")?;
        configure_writer(&catalog)?;
        let tx = catalog.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let info = snapshot(&tx, id)?;
        if info.state != "collecting" || info.count != preview || preview == 0 {
            return Err(Error::new("snapshot_stale", "首批目录已经变化"));
        }
        // 只复制首批。预览中选中的节点 ID 在发布后不变，旧库及后续快照也不能重用这些 ID。
        if tx.execute(
            "UPDATE sqlite_sequence SET seq=seq+?1 WHERE name='directory' AND seq<9007199254740991-?1",
            [MAX_ROWS],
        )? != 1 {
            return Err(Error::new("limits", "目录编号已达上限"));
        }
        let (name, path, file_handle) = super::files::reserve(tx, id)?;
        let conn = Connection::open_with_flags(&path, flags)?;
        conn.pragma_update(None, "page_size", NEW_PAGE_BYTES)?;
        conn.execute_batch(
            "PRAGMA journal_mode=OFF; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            PRAGMA temp_store=FILE; PRAGMA cache_size=-8192; PRAGMA user_version=11;",
        )?;
        configure_writer(&conn)?;
        conn.execute(
            "ATTACH DATABASE ?1 AS catalog",
            [file
                .to_str()
                .ok_or_else(|| Error::new("storage_path", "数据库路径无效"))?],
        )?;
        // 临时排序仍允许溢写磁盘。长事务不持有正式库的读写锁。
        // 文件按路径分批写入，同时维护索引，避免发布时再扫描三遍完整文件表。
        // 同一父目录的计数和求和只需索引中的三列，避免为核对快照逐个读取文件记录。
        conn.execute_batch("PRAGMA catalog.cache_size=-2048;
            BEGIN;
            CREATE TABLE payload(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
            CREATE TABLE totals(kind TEXT,tag TEXT,n INTEGER NOT NULL,PRIMARY KEY(kind,tag)) WITHOUT ROWID;
            CREATE TABLE explanation(id INTEGER PRIMARY KEY,snapshot INTEGER NOT NULL,value TEXT NOT NULL,UNIQUE(snapshot,value));
            CREATE TABLE evidence_candidate(snapshot INTEGER NOT NULL,evidence INTEGER NOT NULL REFERENCES explanation(id) ON DELETE CASCADE,
                software TEXT NOT NULL,name TEXT NOT NULL,PRIMARY KEY(evidence,software)) WITHOUT ROWID;
            CREATE INDEX evidence_software ON evidence_candidate(snapshot,software,name);
            CREATE TABLE directory(id INTEGER PRIMARY KEY,snapshot INTEGER NOT NULL REFERENCES payload(id),
                native BLOB NOT NULL UNIQUE,parent BLOB NOT NULL,name TEXT NOT NULL,search TEXT NOT NULL,bytes INTEGER,attrs INTEGER,
                purpose TEXT NOT NULL,owner_level TEXT NOT NULL,attribution INTEGER NOT NULL,
                parent_id INTEGER,size_state TEXT NOT NULL,has_children INTEGER NOT NULL DEFAULT 0,
                system_scope TEXT NOT NULL,junk_class TEXT NOT NULL,deletability TEXT NOT NULL,modified INTEGER);
            CREATE INDEX directory_unlinked ON directory(parent) WHERE parent_id IS NULL AND parent<>X'';
            CREATE TABLE file(snapshot INTEGER NOT NULL REFERENCES payload(id),
                parent_id INTEGER, name TEXT NOT NULL, bytes INTEGER, modified INTEGER, attrs INTEGER);
            CREATE INDEX file_parent_size ON file(parent_id,bytes DESC,snapshot);
            CREATE INDEX file_large ON file(bytes DESC,name COLLATE NOCASE) WHERE bytes>=1048576;
            CREATE INDEX file_aged ON file(snapshot,bytes DESC,modified)
                WHERE bytes>=1048576 AND modified>=1;")?;
        conn.execute("INSERT INTO payload VALUES(?1,?2)", params![id, name])?;
        // 候选只随唯一证据展开一次，避免为同一软件的每个目录写入相同的名称和两个索引。
        conn.execute("INSERT INTO explanation SELECT id,snapshot,value FROM catalog.explanation WHERE snapshot=?1",[id])?;
        conn.execute("INSERT INTO evidence_candidate SELECT snapshot,evidence,software,name FROM catalog.evidence_candidate WHERE snapshot=?1",[id])?;
        let seeded = conn.execute(
            &format!("INSERT INTO directory({COLUMNS}) SELECT {COLUMNS} FROM catalog.directory WHERE snapshot=?1"),
            [id],
        )?;
        if seeded != preview as usize {
            return Err(Error::new("snapshot_stale", "首批目录已经变化"));
        }
        conn.execute_batch("COMMIT; DETACH DATABASE catalog; BEGIN IMMEDIATE;")?;
        // 故障注入只用于合成测试。第二页现在写入独立库，管理库上的触发器无法再覆盖它。
        #[cfg(test)]
        if catalog
            .prepare("SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='fail_second'")?
            .exists([])?
        {
            conn.execute_batch(
                "CREATE TEMP TRIGGER fail_second BEFORE INSERT ON directory
                WHEN NEW.name='合成测试目录 002050' BEGIN SELECT RAISE(ABORT,'page two'); END;",
            )?;
        }
        let counts = Counts::read(&conn, "main")?;
        Ok(Self {
            conn,
            catalog,
            id,
            name,
            file: file_handle,
            preview,
            added: 0,
            missing: 0,
            file_count: 0,
            files_complete: false,
            inline_rollup_missing: None,
            counts,
            pending_indexes: DIRECTORY_INDEXES,
        })
    }

    pub(crate) fn rollup_targets(&self) -> Result<RollupSizes> {
        let capacity = (self.preview + self.added).min(MAX_ROWS) as usize;
        super::read_rollup_targets(&self.conn, self.id, capacity)
    }

    pub(crate) fn append_files(&mut self, rows: &[StoredFile]) -> Result<u32> {
        let added = super::append_files(&self.conn, self.id, rows)?;
        self.file_count = self.file_count.saturating_add(added);
        Ok(added)
    }

    pub(crate) fn prepare_directories(&mut self) -> Result<()> {
        if let Some((sql, rest)) = self.pending_indexes.split_first() {
            self.conn.execute_batch(sql)?;
            self.pending_indexes = rest;
        }
        Ok(())
    }

    pub(crate) fn mark_files_complete(&mut self, complete: bool) {
        self.files_complete = complete;
    }

    pub(crate) fn apply_inline_rollup(&mut self, sizes: RollupSizes) -> Result<()> {
        let missing = super::write_rollup_sizes(&self.conn, self.id, sizes)?;
        self.inline_rollup_missing = missing;
        Ok(())
    }

    pub(crate) fn append(&mut self, rows: Vec<Prepared>) -> Result<u32> {
        let start = std::time::Instant::now();
        let (added, missing) = append_rows(&self.conn, self.id, rows, Some(&mut self.counts))?;
        super::elapsed("append_us", start);
        self.added += added;
        self.missing += missing;
        Ok(added)
    }

    pub(crate) fn publish(
        mut self,
        state: &'static str,
        retain: u8,
        before_commit: impl FnOnce(&Snapshot) -> Result<()>,
    ) -> Result<Snapshot> {
        let id = self.id;
        // 未提供目录大小时，等文件汇总回填后再建大小索引，避免逐行重排。
        // 已有大小的批次也可以等到发布，采集中可见的预览仍在管理库。
        while !self.pending_indexes.is_empty() {
            self.prepare_directories()?;
        }
        let conn = &self.conn;
        if state == "complete" {
            // 父级汇总只依赖目录，必须等目录大小确定后执行。
            super::rollup_parents(conn, id, false)?;
            // 完整快照在数据定型后建立查询索引。实际保护核对和清理报告在发布后独立执行。
            super::cleanup::index_cleanup(conn)?;
        }
        // 软件汇总要排序原始路径，等文件映射释放后再做，控制峰值内存。
        super::save_summaries(conn, id)?;
        self.counts.save(conn, "main")?;
        let count = self.preview + self.added;
        if conn.query_row("SELECT count(*) FROM directory", [], |r| r.get::<_, u32>(0))? != count {
            return Err(Error::new("inventory_incomplete", "发布目录计数不一致"));
        }
        // 先持久化独立文件，再用管理库的短事务切换。中断时旧快照仍是唯一可见的当前代次。
        super::phase("file_commit");
        conn.execute_batch("COMMIT")?;
        drop(self.conn);
        self.file.sync_all()?;
        super::phase("catalog_publish");
        let tx = self
            .catalog
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = snapshot(&tx, id)?;
        if current.state != "collecting" || current.count != self.preview {
            return Err(Error::new("snapshot_stale", "采集代次已经变化"));
        }
        files::activate(&tx, id, &self.name)?;
        tx.execute("DELETE FROM directory WHERE snapshot=?1", [id])?;
        tx.execute("DELETE FROM explanation WHERE snapshot=?1", [id])?;
        if let Some(missing) = self.inline_rollup_missing {
            tx.execute(
                "UPDATE snapshot SET count=?2,missing_size_count=?3,file_count=?4,files_complete=?5,
                 size_indexed=1,size_source=CASE WHEN size_source='none' THEN 'everything_file_rollup' ELSE size_source END
                 WHERE id=?1",
                params![id, count, missing, self.file_count, self.files_complete],
            )?;
        } else {
            tx.execute(
                "UPDATE snapshot SET count=?2,missing_size_count=missing_size_count+?3,file_count=?4,files_complete=?5 WHERE id=?1",
                params![id, count, self.missing, self.file_count, self.files_complete],
            )?;
        }
        // 只在正式库上提交一次。读取旧快照、校验预览和切换 current 都由同一个 WAL 事务保护。
        let (info, _) = finish_transaction(&tx, id, state, retain)?;
        before_commit(&info)?;
        tx.commit()?;
        drop(self.file);
        super::phase("published");
        let _ = files::reap(&self.catalog);
        Ok(info)
    }
}
