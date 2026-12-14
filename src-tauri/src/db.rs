use crate::{
    model::*,
    rules::Rules,
    software::{decode, encode, path_key},
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender},
};

pub const MAX_ROWS: u32 = 1_000_000;
const MAX_PAGE: u32 = 200;
const PAGE_BYTES: usize = 512 * 1024;
pub const SOURCE: &str = "Everything SDK2";
pub const COVERAGE: &str = "仅本次采集时默认实例索引可见的目录。排除项、未索引卷和采集期间的变化可能造成缺项。大小为索引递归逻辑大小，可能受硬链接等影响。";
const SNAPSHOT: &str = "id,scope,started,finished,source,state,count,revision,size_indexed,attributes_indexed,current,volume_total_bytes,volume_used_bytes,size_source,missing_size_count,volume_id";
type Work = Box<dyn FnOnce(&mut Connection) + Send>;
#[derive(Clone)]
pub struct Db {
    tx: SyncSender<Work>,
    pub home: PathBuf,
}
impl Db {
    pub fn open(home: PathBuf) -> Result<Self> {
        fs::create_dir_all(&home)?;
        let db = home.join("inventory.sqlite3");
        let (ready, result) = mpsc::sync_channel(1);
        let (tx, rx) = mpsc::sync_channel::<Work>(8);
        std::thread::Builder::new()
            .name("directory-cache".into())
            .spawn(move || match initialize(&db) {
                Ok(mut conn) => {
                    let _ = ready.send(Ok(()));
                    while let Ok(work) = rx.recv() {
                        work(&mut conn);
                    }
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            })?;
        result
            .recv()
            .map_err(|_| Error::new("database", "数据库线程未启动"))??;
        Ok(Self { tx, home })
    }
    pub fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.dispatch(work, false)
    }

    // 重新识别在另一个 WAL 连接提交。版本检查和后续查询必须共享同一个读快照。
    pub fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let value = work(&tx)?;
            tx.commit()?;
            Ok(value)
        })
    }

    // 后台写入允许等待队列空位。尤其是采集收尾，丢弃任务会让快照一直处于采集中。
    pub fn write_task<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.dispatch(work, true)
    }

    fn dispatch<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        wait: bool,
    ) -> Result<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        let task: Work = Box::new(move |conn| {
            let _ = tx.send(work(conn));
        });
        if wait {
            self.tx
                .send(task)
                .map_err(|_| Error::new("database", "数据库线程已退出"))?;
        } else {
            self.tx
                .try_send(task)
                .map_err(|_| Error::new("database_busy", "缓存队列已满，请稍后重试"))?;
        }
        rx.recv()
            .map_err(|_| Error::new("database", "数据库线程已退出"))?
    }
}
fn initialize(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
        PRAGMA temp_store=MEMORY; PRAGMA cache_size=-32000; PRAGMA max_page_count=524288;
        CREATE TABLE IF NOT EXISTS snapshot(id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, started INTEGER NOT NULL, finished INTEGER,
            source TEXT NOT NULL, state TEXT NOT NULL, count INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0,
            size_indexed INTEGER NOT NULL, attributes_indexed INTEGER NOT NULL, current INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS explanation(id INTEGER PRIMARY KEY, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            value TEXT NOT NULL, UNIQUE(snapshot,value));
        CREATE TABLE IF NOT EXISTS directory(id INTEGER PRIMARY KEY AUTOINCREMENT, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            native BLOB NOT NULL, parent BLOB NOT NULL, name TEXT NOT NULL, display TEXT NOT NULL, search TEXT NOT NULL,
            bytes INTEGER, attrs INTEGER, purpose TEXT NOT NULL, owner_level TEXT NOT NULL, attribution INTEGER NOT NULL,
            UNIQUE(snapshot,native));
        CREATE INDEX IF NOT EXISTS directory_snapshot_id ON directory(snapshot,id);
        CREATE INDEX IF NOT EXISTS directory_name ON directory(snapshot,name,id);
        CREATE INDEX IF NOT EXISTS directory_size ON directory(snapshot,bytes DESC,id);
        CREATE INDEX IF NOT EXISTS directory_purpose ON directory(snapshot,purpose,id);
        CREATE TABLE IF NOT EXISTS candidate(snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            node INTEGER NOT NULL REFERENCES directory(id) ON DELETE CASCADE, software TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY(node,software));
        CREATE INDEX IF NOT EXISTS candidate_filter ON candidate(snapshot,software,node);
        CREATE TABLE IF NOT EXISTS annotation(scope TEXT NOT NULL,native BLOB NOT NULL, snapshot INTEGER NOT NULL,
            revision INTEGER NOT NULL, observed INTEGER NOT NULL, value TEXT NOT NULL, identity BLOB, PRIMARY KEY(scope,native));
        UPDATE snapshot SET state='interrupted', finished=strftime('%s','now')*1000, revision=revision+1 WHERE state='collecting';")?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 0 {
        let tx = conn.transaction()?;
        tx.execute_batch("INSERT INTO explanation(snapshot,value) SELECT DISTINCT snapshot,attribution FROM directory;
            UPDATE directory AS d SET attribution=(SELECT id FROM explanation e WHERE e.snapshot=d.snapshot AND e.value=d.attribution);
            PRAGMA user_version=1;")?;
        tx.commit()?;
    }
    if version < 2 {
        let tx = conn.transaction()?;
        tx.execute_batch("ALTER TABLE snapshot ADD COLUMN volume_total_bytes TEXT;
            ALTER TABLE snapshot ADD COLUMN volume_used_bytes TEXT;
            ALTER TABLE snapshot ADD COLUMN size_source TEXT NOT NULL DEFAULT 'none';
            ALTER TABLE directory ADD COLUMN parent_id INTEGER;
            ALTER TABLE directory ADD COLUMN size_state TEXT NOT NULL DEFAULT 'not_indexed';
            ALTER TABLE directory ADD COLUMN has_children INTEGER NOT NULL DEFAULT 0;
            DROP INDEX IF EXISTS directory_branch;
            ALTER TABLE directory DROP COLUMN display;
            UPDATE snapshot SET size_source='everything_folder_index' WHERE size_indexed=1;
            UPDATE directory AS d SET parent_id=p.id,parent=X'' FROM directory AS p
                WHERE d.parent<>X'' AND p.snapshot=d.snapshot AND p.native=d.parent;
            UPDATE directory SET size_state='indexed' WHERE bytes IS NOT NULL;
            CREATE INDEX directory_parent_size ON directory(snapshot,parent_id,bytes DESC,name,id);
            CREATE INDEX directory_parent_name ON directory(snapshot,parent_id,name COLLATE NOCASE,id);
            CREATE INDEX directory_unlinked ON directory(snapshot,parent) WHERE parent_id IS NULL AND parent<>X'';
            UPDATE directory AS d SET has_children=1 WHERE EXISTS(
                SELECT 1 FROM directory AS c WHERE c.snapshot=d.snapshot AND c.parent_id=d.id);
            PRAGMA user_version=2;")?;
        tx.commit()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    }
    if version < 3 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "ALTER TABLE directory ADD COLUMN system_scope TEXT NOT NULL DEFAULT 'unknown';
            ALTER TABLE directory ADD COLUMN junk_class TEXT NOT NULL DEFAULT 'unknown';
            ALTER TABLE directory ADD COLUMN deletability TEXT NOT NULL DEFAULT 'unknown';
            CREATE INDEX directory_system_scope ON directory(snapshot,system_scope);
            CREATE INDEX directory_junk_class ON directory(snapshot,junk_class);
            CREATE INDEX directory_deletability ON directory(snapshot,deletability);
            PRAGMA user_version=3;",
        )?;
        tx.commit()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    }
    if version < 4 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "ALTER TABLE snapshot ADD COLUMN missing_size_count INTEGER NOT NULL DEFAULT 0;
             UPDATE snapshot SET missing_size_count=(SELECT COUNT(*) FROM directory
                 WHERE directory.snapshot=snapshot.id AND bytes IS NULL);
             DROP INDEX directory_parent_size;
             CREATE INDEX directory_parent_size ON directory(snapshot,parent_id,bytes DESC,name COLLATE NOCASE,id);
             PRAGMA user_version=4;",
        )?;
        tx.commit()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    }
    if version < 5 {
        let tx = conn.transaction()?;
        // 旧库仅有盘符，无法证明当前挂载的卷就是采集时的卷。保留记录供查阅。
        // 旧版 rolled_up 也未区分子目录估算、部分文件与完整文件汇总。
        tx.execute_batch(
            "DROP INDEX IF EXISTS current_scope;
             ALTER TABLE snapshot ADD COLUMN volume_id TEXT NOT NULL DEFAULT '';
             UPDATE snapshot SET current=0;
             CREATE UNIQUE INDEX current_volume ON snapshot(scope,volume_id) WHERE current=1;
             UPDATE directory SET size_state='partial' WHERE size_state='rolled_up';
             UPDATE snapshot SET missing_size_count=(SELECT COUNT(*) FROM directory
                 WHERE directory.snapshot=snapshot.id AND (bytes IS NULL OR size_state='partial'));
             CREATE TABLE annotation_link(snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
                 native BLOB NOT NULL,identity BLOB NOT NULL,PRIMARY KEY(snapshot,native));
             PRAGMA user_version=5;",
        )?;
        tx.commit()?;
    }
    if version < 6 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "ALTER TABLE directory ADD COLUMN modified INTEGER;
             PRAGMA user_version=6;",
        )?;
        tx.commit()?;
    }
    conn.execute_batch(
        "CREATE TEMP TABLE owner_map(
        source TEXT, label TEXT, product TEXT, title TEXT, PRIMARY KEY(source,label)) WITHOUT ROWID;
        CREATE INDEX owner_product ON owner_map(product);
        CREATE TEMP TABLE owner_snapshot(id INTEGER, revision INTEGER);
        CREATE TEMP TABLE scoped_owner(snapshot INTEGER,node INTEGER,source TEXT,product TEXT,title TEXT);
        CREATE INDEX scoped_product ON scoped_owner(product,node);
        CREATE TEMP TABLE software_owner(node INTEGER PRIMARY KEY, product TEXT NOT NULL,title TEXT NOT NULL);
        CREATE INDEX software_product ON software_owner(product,node);
        CREATE TEMP VIEW owner_candidates AS
            SELECT c.snapshot,c.node,m.source,m.product,m.title
            FROM candidate c JOIN owner_map m ON m.source=c.software AND m.label=c.name
            UNION ALL SELECT snapshot,node,source,product,title FROM scoped_owner;",
    )?;
    Ok(conn)
}

// 数据库线程串行处理请求。仅缓存当前快照的映射，旧快照也能使用新别名，无需重写原始证据。
pub(crate) fn prepare_owners(conn: &Connection, info: &Snapshot) -> Result<()> {
    if conn
        .prepare_cached("SELECT 1 FROM owner_snapshot WHERE id=?1 AND revision=?2")?
        .exists(params![info.id, info.revision])?
    {
        return Ok(());
    }
    // 单独调用时也要保证临时表更新原子性，已有读事务时由调用方统一提交。
    let transaction = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let tx = conn;
    tx.execute_batch(
        "DELETE FROM owner_snapshot; DELETE FROM owner_map; DELETE FROM scoped_owner; DELETE FROM software_owner;",
    )?;
    {
        let mut pairs =
            tx.prepare("SELECT DISTINCT software,name FROM candidate WHERE snapshot=?1")?;
        let mut rows = pairs.query([info.id])?;
        let mut insert = tx.prepare("INSERT INTO owner_map VALUES (?1,?2,?3,?4)")?;
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let label: String = row.get(1)?;
            if let Some(vendor) = crate::ownership::scoped_vendor(&source, &label) {
                let mut paths = tx.prepare(
                    "SELECT d.id,d.search FROM candidate c JOIN directory d ON d.id=c.node
                    WHERE c.snapshot=?1 AND c.software=?2 AND c.name=?3",
                )?;
                let mut nodes = paths.query(params![info.id, source, label])?;
                let mut save = tx.prepare("INSERT INTO scoped_owner VALUES (?1,?2,?3,?4,?5)")?;
                while let Some(node) = nodes.next()? {
                    let path: String = node.get(1)?;
                    if let Some((product, title)) = crate::ownership::scoped_product(vendor, &path)
                    {
                        save.execute(params![
                            info.id,
                            node.get::<_, i64>(0)?,
                            source,
                            product,
                            title
                        ])?;
                    }
                }
            } else if let Some((product, title)) = crate::ownership::identity(&source, &label) {
                insert.execute(params![source, label, product, title])?;
            }
        }
    }
    // 快照保留所有原始关联。临时表只负责占用归属，列表和筛选共用这一结果。
    tx.execute(
        "INSERT INTO software_owner(node,product,title)
         SELECT node,product,title FROM owner_candidates WHERE snapshot=?1
         ON CONFLICT(node) DO UPDATE SET
            product=CASE WHEN product=excluded.product THEN product ELSE 'shared:review' END,
            title=CASE WHEN product=excluded.product THEN min(title,excluded.title) ELSE '归属待核对' END",
        [info.id],
    )?;
    // 仅多产品目录需要解析原始证据。相同最高等级没有唯一胜者时保留待核对分组。
    tx.execute(
        "WITH ranked AS (
            SELECT m.node,m.product,min(m.title) AS title,
                MAX(CASE j.value->>'level' WHEN 'strong_evidence' THEN 3
                    WHEN 'supported' THEN 2 WHEN 'heuristic' THEN 1 ELSE 0 END) AS score
            FROM software_owner o JOIN directory d ON d.id=o.node
            JOIN explanation e ON e.id=d.attribution AND e.snapshot=d.snapshot
            JOIN owner_candidates m ON m.node=o.node AND m.snapshot=d.snapshot
            LEFT JOIN json_each(e.value,'$.candidates') j ON j.value->>'id'=m.source
            WHERE o.product='shared:review' AND d.snapshot=?1 GROUP BY m.node,m.product
        ), winners AS (
            SELECT *,rank() OVER (PARTITION BY node ORDER BY score DESC) AS pos FROM ranked
        )
        UPDATE software_owner SET product=w.product,title=w.title FROM
            (SELECT node,min(product) AS product,min(title) AS title FROM winners
             WHERE pos=1 GROUP BY node HAVING count(*)=1) w WHERE software_owner.node=w.node",
        [info.id],
    )?;
    tx.execute(
        "INSERT INTO owner_snapshot VALUES (?1,?2)",
        params![info.id, info.revision],
    )?;
    if let Some(transaction) = transaction {
        transaction.commit()?;
    }
    Ok(())
}
fn reclaim_free_pages(conn: &Connection) -> rusqlite::Result<()> {
    // SQLite yields once for each reclaimed page, so stepping only once leaves the file large.
    let mut stmt = conn.prepare("PRAGMA incremental_vacuum")?;
    let mut pages = stmt.query([])?;
    while pages.next()?.is_some() {}
    Ok(())
}
fn read_snapshot(row: &Row<'_>) -> rusqlite::Result<Snapshot> {
    Ok(Snapshot {
        id: row.get(0)?,
        scope: row.get(1)?,
        volume_id: row.get(15)?,
        started: row.get(2)?,
        finished: row.get(3)?,
        source: row.get(4)?,
        state: row.get(5)?,
        count: row.get(6)?,
        revision: row.get(7)?,
        size_indexed: row.get(8)?,
        attributes_indexed: row.get(9)?,
        current: row.get(10)?,
        volume_total_bytes: row.get(11)?,
        volume_used_bytes: row.get(12)?,
        size_source: row.get(13)?,
        missing_size_count: row.get(14)?,
    })
}
pub fn snapshot(conn: &Connection, id: i64) -> Result<Snapshot> {
    conn.query_row(
        &format!("SELECT {SNAPSHOT} FROM snapshot WHERE id=?1"),
        [id],
        read_snapshot,
    )
    .optional()?
    .ok_or_else(|| Error::new("snapshot_missing", "快照已过期或已清除"))
}
pub fn snapshots(conn: &Connection, scope: &str) -> Result<Vec<Snapshot>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SNAPSHOT} FROM snapshot WHERE scope=?1 ORDER BY id DESC"
    ))?;
    Ok(stmt
        .query_map([scope], read_snapshot)?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn begin(
    conn: &mut Connection,
    scope: &str,
    source: &str,
    size: bool,
    attrs: bool,
    volume: Option<&DriveInfo>,
) -> Result<i64> {
    conn.execute("INSERT INTO snapshot(scope,source,started,state,size_indexed,attributes_indexed,volume_total_bytes,volume_used_bytes,size_source,volume_id)
        VALUES (?1,?2,?3,'collecting',?4,?5,?6,?7,CASE WHEN ?4 THEN 'everything_folder_index' ELSE 'none' END,?8)",
        params![scope, source, now(), size, attrs, volume.and_then(|v| v.total_bytes.as_deref()), volume.and_then(|v| v.used_bytes.as_deref()), volume.map_or("fixture", |v| v.volume_id.as_str())])?;
    Ok(conn.last_insert_rowid())
}
fn wire<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::new("encoding", e.to_string()))
}
fn parse<T: serde::de::DeserializeOwned>(text: String) -> Result<T> {
    serde_json::from_str(&text).map_err(|e| Error::new("encoding", e.to_string()))
}
fn enum_tag<T: Serialize>(value: &T) -> Result<String> {
    Ok(wire(value)?.trim_matches('"').to_owned())
}

pub struct Prepared {
    native: Vec<u8>,
    parent: Vec<u8>,
    name: String,
    search: String,
    bytes: Option<i64>,
    attrs: Option<u32>,
    modified: Option<i64>,
    purpose: String,
    level: String,
    system_scope: String,
    junk_class: String,
    deletability: String,
    explain: String,
    candidates: Vec<Candidate>,
}
pub fn prepare(
    scope: &str,
    rows: Vec<NativeRow>,
    rules: &Rules,
    own_folders: &[&Path],
) -> Result<Vec<Prepared>> {
    rows.into_iter()
        .filter(|r| {
            in_scope(scope, &r.path)
                && r.path.file_name().is_some()
                && r.path.parent().is_some()
                && !own_folders
                    .iter()
                    .any(|folder| crate::software::path_matches(&r.path, folder, true))
        })
        .map(|row| {
            let native = encode(&row.path);
            let parent_path = row.path.parent().expect("filtered parent");
            let parent = if parent_path.file_name().is_none() {
                vec![]
            } else {
                encode(parent_path)
            };
            let explain = rules.explain(&row.path, row.attributes);
            Ok(Prepared {
                native,
                parent,
                name: row
                    .path
                    .file_name()
                    .expect("filtered name")
                    .to_string_lossy()
                    .into_owned(),
                search: row.path.to_string_lossy().to_lowercase(),
                bytes: row.bytes,
                attrs: row.attributes,
                modified: row.modified,
                purpose: enum_tag(&explain.purpose)?,
                level: enum_tag(&explain.owner_level)?,
                system_scope: enum_tag(&explain.classification.system_scope)?,
                junk_class: enum_tag(&explain.classification.junk_class)?,
                deletability: enum_tag(&explain.classification.deletability)?,
                explain: wire(&explain)?,
                candidates: explain.candidates,
            })
        })
        .collect()
}
pub fn insert(conn: &mut Connection, id: i64, rows: Vec<Prepared>) -> Result<u32> {
    let tx = conn.transaction()?;
    let mut added = 0;
    let mut missing = 0;
    let mut first = None;
    {
        let mut dir = tx.prepare_cached("INSERT INTO directory(snapshot,native,parent,name,search,bytes,attrs,purpose,owner_level,attribution,size_state,parent_id,system_scope,junk_class,deletability,modified)
            SELECT ?1,?2,CASE WHEN p.id IS NULL THEN ?3 ELSE X'' END,?4,?5,?6,?7,?8,?9,?10,
                CASE WHEN ?6 IS NULL THEN 'not_indexed' ELSE 'indexed' END,p.id,?11,?12,?13,?14
            FROM (SELECT 1) LEFT JOIN directory AS p ON p.snapshot=?1 AND p.native=?3
            WHERE true ON CONFLICT(snapshot,native) DO NOTHING")?;
        let mut save_evidence = tx.prepare_cached(
            "INSERT INTO explanation(snapshot,value) VALUES (?1,?2) ON CONFLICT(snapshot,value) DO NOTHING",
        )?;
        let mut read_evidence =
            tx.prepare_cached("SELECT id FROM explanation WHERE snapshot=?1 AND value=?2")?;
        let mut candidate = tx.prepare_cached(
            "INSERT INTO candidate(snapshot,node,software,name) VALUES (?1,?2,?3,?4)",
        )?;
        // The same system or software evidence often covers thousands of directories.
        let mut evidence_ids = std::collections::HashMap::new();
        for row in rows {
            let evidence_id = if let Some(&existing) = evidence_ids.get(&row.explain) {
                existing
            } else {
                save_evidence.execute(params![id, &row.explain])?;
                let evidence_id = read_evidence
                    .query_row(params![id, &row.explain], |item| item.get::<_, i64>(0))?;
                evidence_ids.insert(row.explain, evidence_id);
                evidence_id
            };
            if dir.execute(params![
                id,
                row.native,
                row.parent,
                row.name,
                row.search,
                row.bytes,
                row.attrs,
                row.purpose,
                row.level,
                evidence_id,
                row.system_scope,
                row.junk_class,
                row.deletability,
                row.modified,
            ])? == 0
            {
                continue;
            }
            let node = tx.last_insert_rowid();
            missing += u32::from(row.bytes.is_none());
            first.get_or_insert(node);
            for item in row.candidates {
                candidate.execute(params![id, node, item.id, item.name])?;
            }
            added += 1;
        }
    }
    if let Some(first) = first {
        // Keep the parent path only for orphans, which can arrive before their parent in another batch.
        tx.execute("WITH links AS MATERIALIZED (
            SELECT child.id AS child_id,p.id AS parent_id FROM directory AS p NOT INDEXED
            CROSS JOIN directory AS child INDEXED BY directory_unlinked
                ON child.snapshot=?1 AND child.parent_id IS NULL AND child.parent<>X'' AND child.parent=p.native
            WHERE p.id>=?2 AND p.snapshot=?1
        ) UPDATE directory AS d SET parent_id=links.parent_id,parent=X'' FROM links
            WHERE d.id=links.child_id", params![id, first])?;
        tx.execute("UPDATE directory SET has_children=1 WHERE has_children=0 AND id IN (
            SELECT parent_id FROM directory NOT INDEXED WHERE id>=?2 AND snapshot=?1 AND parent_id<?2
            UNION ALL
            SELECT p.id FROM directory AS p NOT INDEXED WHERE p.id>=?2 AND p.snapshot=?1
                AND EXISTS(SELECT 1 FROM directory AS c WHERE c.snapshot=?1 AND c.parent_id=p.id))", params![id, first])?;
    }
    let updated = tx.execute(
        "UPDATE snapshot SET count=count+?2,missing_size_count=missing_size_count+?3,revision=revision+1
         WHERE id=?1 AND state='collecting'",
        params![id, added, missing],
    )?;
    if updated != 1 {
        return Err(Error::new("snapshot_stale", "采集代次已切换"));
    }
    tx.commit()?;
    Ok(added)
}
pub fn finish(conn: &mut Connection, id: i64, state: &'static str) -> Result<Snapshot> {
    finish_with_retention(
        conn,
        id,
        state,
        crate::settings::AppSettings::default().snapshots_per_drive,
    )
}

pub fn finish_with_retention(
    conn: &mut Connection,
    id: i64,
    state: &'static str,
    retain: u8,
) -> Result<Snapshot> {
    let tx = conn.transaction()?;
    let info = snapshot(&tx, id)?;
    let complete = state == "complete";
    if info.state != "collecting" {
        return Err(Error::new("snapshot_stale", "该快照已经结束采集"));
    }
    if complete {
        rollup_missing_parents(&tx, id)?;
        link_annotations(&tx, &info)?;
        tx.execute(
            "UPDATE snapshot SET current=0 WHERE scope=?1 AND volume_id=?2 AND current=1",
            params![info.scope, info.volume_id],
        )?;
    }
    tx.execute("UPDATE snapshot SET state=?2,finished=?3,revision=revision+1,current=?4 WHERE id=?1 AND state='collecting'", params![id,state,now(),complete])?;
    // 失败或取消只替换本盘的临时记录，不能挤掉用于对比的完整快照。
    let mut removed = tx.execute(
        "DELETE FROM snapshot WHERE scope=?1 AND id<>?2 AND volume_id=?3 AND state NOT IN ('collecting','complete')",
        params![info.scope, id, info.volume_id],
    )?;
    if complete {
        removed += tx.execute(
            "DELETE FROM snapshot WHERE id IN (
                SELECT id FROM snapshot WHERE scope=?1 AND volume_id=?3 AND state='complete'
                ORDER BY current DESC, id DESC LIMIT -1 OFFSET ?2)",
            params![info.scope, retain.clamp(2, 8), info.volume_id],
        )?;
    }
    let info = snapshot(&tx, id)?;
    tx.commit()?;
    if removed > 0 {
        let _ = reclaim_free_pages(conn);
    }
    // The snapshot is already committed. A checkpoint can be retried without republishing it.
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    Ok(info)
}

pub fn rollup_missing_parents(tx: &Transaction<'_>, id: i64) -> Result<()> {
    let parents = {
        // A linked child's native path is longer than its parent's even when rows arrived out of order.
        let mut stmt = tx.prepare(
            "SELECT id FROM directory WHERE snapshot=?1 AND bytes IS NULL AND has_children=1
             ORDER BY length(native) DESC",
        )?;
        stmt.query_map([id], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut fill = tx.prepare_cached(
        "UPDATE directory SET bytes=?3,size_state='partial' WHERE snapshot=?1 AND id=?2 AND bytes IS NULL",
    )?;
    let mut sum =
        tx.prepare_cached("SELECT SUM(bytes) FROM directory WHERE snapshot=?1 AND parent_id=?2")?;
    let mut filled = 0;
    for parent in parents {
        if let Some(bytes) =
            sum.query_row(params![id, parent], |row| row.get::<_, Option<i64>>(0))?
        {
            filled += fill.execute(params![id, parent, bytes])?;
        }
    }
    // 子目录之和缺少直属文件，仍需计入待补算数量。
    if filled > 0 {
        tx.execute(
            "UPDATE snapshot SET revision=revision+1 WHERE id=?1 AND state='complete'",
            [id],
        )?;
    }
    Ok(())
}

#[derive(Default)]
pub struct RollupSize {
    pub node_id: i64,
    pub known_sum: i64,
    pub known_files: u64,
    pub unknown_files: u64,
}
impl RollupSize {
    pub fn bytes(&self) -> Option<i64> {
        (self.known_files > 0 || self.unknown_files == 0).then_some(self.known_sum)
    }
}
#[derive(Default)]
pub struct RollupSizes(HashMap<String, Vec<(PathBuf, RollupSize)>>);

impl RollupSizes {
    pub fn insert(&mut self, path: PathBuf, node_id: i64) {
        self.0.entry(path_key(&path)).or_default().push((
            path,
            RollupSize {
                node_id,
                ..Default::default()
            },
        ));
    }

    pub fn get_mut(&mut self, path: &Path) -> Option<&mut RollupSize> {
        let entries = self.0.get_mut(&path_key(path))?;
        // 只有唯一匹配时才允许索引返回不同的大小写。
        if entries.len() == 1 {
            return Some(&mut entries[0].1);
        }
        entries
            .iter_mut()
            .find(|(native, _)| native == path)
            .map(|(_, size)| size)
    }
}

pub fn rollup_targets(conn: &Connection, id: i64) -> Result<RollupSizes> {
    let mut stmt = conn.prepare("SELECT native,id FROM directory WHERE snapshot=?1")?;
    let mut rows = stmt.query([id])?;
    let mut targets = RollupSizes::default();
    while let Some(row) = rows.next()? {
        targets.insert(decode(&row.get::<_, Vec<u8>>(0)?), row.get(1)?);
    }
    Ok(targets)
}

pub fn publish_rollup(
    conn: &mut Connection,
    id: i64,
    revision: u32,
    sizes: RollupSizes,
) -> Result<()> {
    let mut sizes: Vec<_> = sizes
        .0
        .into_values()
        .flatten()
        .map(|(_, size)| size)
        .collect();
    // Row ID order keeps writes local on the directory b-tree.
    sizes.sort_unstable_by_key(|size| size.node_id);
    let tx = conn.transaction()?;
    let info = snapshot(&tx, id)?;
    if info.revision != revision || !info.can_rollup() {
        return Err(Error::new("snapshot_stale", "快照在汇总期间已变化"));
    }
    {
        let mut update = tx.prepare_cached(
            "UPDATE directory SET bytes=?2,size_state=CASE WHEN ?4 THEN 'rolled_up' ELSE 'partial' END
             WHERE id=?1 AND snapshot=?3 AND (bytes IS NULL
                OR (size_state='partial' AND (?4 OR bytes<?2))
                OR (?4 AND bytes<?2))",
        )?;
        for size in sizes {
            if let Some(bytes) = size.bytes() {
                // Partial file sums can fill gaps but cannot establish a replacement for an indexed size.
                update.execute(params![size.node_id, bytes, id, size.unknown_files == 0])?;
            }
        }
    }
    tx.execute(
        "UPDATE snapshot SET size_indexed=1,revision=revision+1,
            size_source=CASE WHEN size_source='none' THEN 'everything_file_rollup' ELSE size_source END,
            missing_size_count=(SELECT COUNT(*) FROM directory WHERE snapshot=?1 AND (bytes IS NULL OR size_state='partial'))
         WHERE id=?1",
        [id],
    )?;
    tx.commit()?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    Ok(())
}

pub fn reclassify(
    conn: &mut Connection,
    id: i64,
    rules: &Rules,
    mut progress: impl FnMut(u32) -> Result<()>,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let tx = conn.transaction()?;
    let info = snapshot(&tx, id)?;
    if !info.current || info.state != "complete" {
        return Err(Error::new(
            "reclassify_snapshot",
            "仅可重新识别当前完整快照",
        ));
    }
    tx.execute("DELETE FROM candidate WHERE snapshot=?1", [id])?;
    {
        let mut read = tx.prepare(
            "SELECT id,native,attrs FROM directory WHERE snapshot=?1 AND id>?2 ORDER BY id LIMIT 2048",
        )?;
        let mut save_evidence = tx.prepare(
            "INSERT INTO explanation(snapshot,value) VALUES (?1,?2) ON CONFLICT(snapshot,value) DO NOTHING",
        )?;
        let mut evidence_ids = HashMap::new();
        let mut lookup = tx.prepare("SELECT id FROM explanation WHERE snapshot=?1 AND value=?2")?;
        let mut update = tx.prepare(
            "UPDATE directory SET attribution=?3,
                purpose=?4,owner_level=?5,system_scope=?6,junk_class=?7,deletability=?8
             WHERE snapshot=?1 AND id=?2",
        )?;
        let mut candidate =
            tx.prepare("INSERT INTO candidate(snapshot,node,software,name) VALUES (?1,?2,?3,?4)")?;
        let (mut last, mut done) = (0, 0);
        loop {
            progress(done)?;
            let rows = read
                .query_map(params![id, last], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.is_empty() {
                break;
            }
            if evidence_ids.len() >= 16_384 {
                evidence_ids.clear();
            }
            for (node, native, attrs) in rows {
                let out = rules.explain(&decode(&native), attrs);
                let value = wire(&out)?;
                let evidence = if let Some(&cached) = evidence_ids.get(&value) {
                    cached
                } else {
                    save_evidence.execute(params![id, value])?;
                    let key: i64 = lookup.query_row(params![id, value], |row| row.get(0))?;
                    evidence_ids.insert(value, key);
                    key
                };
                update.execute(params![
                    id,
                    node,
                    evidence,
                    enum_tag(&out.purpose)?,
                    enum_tag(&out.owner_level)?,
                    enum_tag(&out.classification.system_scope)?,
                    enum_tag(&out.classification.junk_class)?,
                    enum_tag(&out.classification.deletability)?,
                ])?;
                for item in out.candidates {
                    candidate.execute(params![id, node, item.id, item.name])?;
                }
                last = node;
                done += 1;
            }
        }
    }
    tx.execute(
        "DELETE FROM explanation WHERE snapshot=?1 AND id NOT IN
             (SELECT attribution FROM directory WHERE snapshot=?1)",
        [id],
    )?;
    tx.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])?;
    publish()?;
    tx.commit()?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct View {
    pub parent: Option<i64>,
    pub search: String,
    pub sort: Sort,
    pub mode: Mode,
    pub purpose: Option<Purpose>,
    pub software: Option<String>,
    pub missing_size: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_unexplained: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unexplained_software: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_scope: Option<SystemScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub junk_class: Option<JunkClass>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletability: Option<Deletability>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    #[default]
    Name,
    Largest,
    Smallest,
    NameDesc,
    Deletability,
    Newest,
    Oldest,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Branch,
    All,
    Unexplained,
    Development,
    Junk,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub snapshot_id: i64,
    pub revision: u32,
    pub view: View,
    pub offset: u32,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub snapshot: Snapshot,
    pub rows: Vec<Directory>,
    pub next: Option<Cursor>,
}

fn native(conn: &Connection, id: i64, node: i64) -> Result<Vec<u8>> {
    conn.query_row(
        "SELECT native FROM directory WHERE id=?1 AND snapshot=?2",
        params![node, id],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| Error::new("node_missing", "目录不属于这个快照"))
}
pub fn directory_path(
    conn: &Connection,
    id: i64,
    node: Option<i64>,
) -> Result<(Snapshot, PathBuf)> {
    let info = snapshot(conn, id)?;
    // 文件来自实时索引，历史快照没有保存当时的文件列表。
    info.require_current()?;
    let scope = checked_scope(&info.scope)?;
    crate::service::verify_volume(&info)?;
    let path = match node {
        Some(node) => decode(&native(conn, id, node)?),
        None => PathBuf::from(&scope),
    };
    if !in_scope(&scope, &path) {
        return Err(Error::new("scope", "目录路径超出快照范围"));
    }
    Ok((info, path))
}
pub(crate) fn display_limit(text: String) -> String {
    let mut chars = text.chars();
    let mut shortened: String = chars.by_ref().take(640).collect();
    if chars.next().is_some() {
        shortened.push('…');
    }
    shortened
}
fn read_dir(row: &Row<'_>, detailed: bool) -> Result<Directory> {
    let bytes = row.get::<_, Option<i64>>(3)?.map(|n| n.to_string());
    let size_state = match (row.get::<_, String>(8)?.as_str(), &bytes) {
        ("indexed", Some(_)) => "indexed",
        ("rolled_up", Some(_)) => "rolled_up",
        ("partial", Some(_)) => "partial",
        _ => "not_indexed",
    };
    let mut attribution: Attribution = parse(row.get(5)?)?;
    if attribution.classification.summary.is_empty() {
        attribution.classification.summary =
            "此快照尚无结构化分类，请重新采集以应用当前规则。".into();
        attribution.classification.impact = "删除影响待评估。".into();
        attribution.classification.risk_level = RiskLevel::Medium;
    }
    let path_evidence = attribution
        .evidence
        .iter()
        .any(|item| item.kind == "path_software");
    if !detailed {
        attribution.evidence.clear();
        attribution.candidates.truncate(3);
        for candidate in &mut attribution.candidates {
            candidate.name = display_limit(std::mem::take(&mut candidate.name));
        }
    }
    let display = |text: String| if detailed { text } else { display_limit(text) };
    let native: Vec<u8> = row.get(2)?;
    Ok(Directory {
        path_evidence,
        id: row.get(0)?,
        parent_id: row.get(7)?,
        parent_bytes: row.get::<_, Option<i64>>(9)?.map(|value| value.to_string()),
        name: display(row.get(1)?),
        path: display(decode(&native).to_string_lossy().into_owned()),
        bytes,
        size_state,
        attributes: row.get(4)?,
        modified: row.get(10)?,
        attribution,
        has_children: row.get(6)?,
    })
}
const FIELDS: &str = "d.id,d.name,d.native,d.bytes,d.attrs,(SELECT value FROM explanation e WHERE e.id=d.attribution AND e.snapshot=d.snapshot),d.has_children,d.parent_id,d.size_state,
    (SELECT p.bytes FROM directory p WHERE p.id=d.parent_id AND p.snapshot=d.snapshot AND p.size_state<>'partial'),d.modified";
// Resolve the strongest owner from the saved explanation, independently of candidate IDs.
const UNEXPLAINED_OWNER: &str = "CASE e.value->>'ownerLevel'
    WHEN 'conflicting' THEN 'conflicting'
    WHEN 'unknown' THEN 'unknown'
    ELSE COALESCE((SELECT 'software:' || (item.value->>'name')
        FROM json_each(e.value,'$.candidates') item
        WHERE item.value->>'level'=e.value->>'ownerLevel' ORDER BY item.key LIMIT 1), 'unknown') END";

type FilterParams = Vec<(&'static str, rusqlite::types::Value)>;
fn directory_filter(
    conn: &Connection,
    info: &Snapshot,
    view: &View,
) -> Result<(String, FilterParams)> {
    if view.search.encode_utf16().count() > 256
        || view.software.as_ref().is_some_and(|s| s.len() > 1024)
        || view
            .unexplained_software
            .as_ref()
            .is_some_and(|s| s.len() > 1024)
    {
        return Err(Error::new("limits", "搜索最多 256 个 UTF-16 单元"));
    }
    let id = info.id;
    let search = view.search.trim().to_lowercase();
    let purpose = view.purpose.map(|p| enum_tag(&p)).transpose()?;
    let system_scope = view
        .system_scope
        .map(|value| enum_tag(&value))
        .transpose()?;
    let junk_class = view.junk_class.map(|value| enum_tag(&value)).transpose()?;
    let deletability = view
        .deletability
        .map(|value| enum_tag(&value))
        .transpose()?;
    let mut sql = String::from(" WHERE d.snapshot=:id");
    let mut args = vec![(":id", id.into())];
    if let Some(parent) = &view.parent {
        let exists = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM directory WHERE id=?1 AND snapshot=?2)",
            params![parent, id],
            |r| r.get::<_, bool>(0),
        )?;
        if !exists {
            return Err(Error::new("node_missing", "目录不属于这个快照"));
        }
        sql.push_str(" AND d.parent_id=:parent");
        args.push((":parent", (*parent).into()));
    } else if view.mode == Mode::Branch {
        // 索引可能没有收录父路径。未能挂接的目录也需要从树根进入。
        sql.push_str(" AND d.parent_id IS NULL");
    }
    if !search.is_empty() {
        sql.push_str(" AND instr(d.search,:search)>0");
        args.push((":search", search.into()));
    }
    if let Some(purpose) = &purpose {
        sql.push_str(" AND d.purpose=:purpose");
        args.push((":purpose", purpose.clone().into()));
    }
    for (filter, fragment, parameter) in [
        (
            &system_scope,
            " AND d.system_scope=:system_scope",
            ":system_scope",
        ),
        (&junk_class, " AND d.junk_class=:junk_class", ":junk_class"),
        (
            &deletability,
            " AND d.deletability=:deletability",
            ":deletability",
        ),
    ] {
        if let Some(value) = filter {
            sql.push_str(fragment);
            args.push((parameter, value.clone().into()));
        }
    }
    if let Some(software) = &view.software {
        prepare_owners(conn, info)?;
        sql.push_str(" AND d.id IN (SELECT node FROM software_owner WHERE product=:software)");
        args.push((":software", software.clone().into()));
    }
    if view.mode == Mode::Unexplained {
        sql.push_str(
            " AND (d.owner_level='conflicting' OR (d.purpose='unknown' AND d.junk_class='unknown'
                AND (d.owner_level<>'unknown' OR d.system_scope='unknown')))
              AND NOT EXISTS(SELECT 1 FROM annotation a WHERE a.scope=:scope
                AND (a.snapshot=d.snapshot OR EXISTS(SELECT 1 FROM annotation_link l
                    WHERE l.snapshot=d.snapshot AND l.native=d.native AND l.identity=a.identity))
                AND a.native=d.native AND json_extract(a.value,'$.ignored')=1)",
        );
        args.push((":scope", annotation_scope(info).into()));
        if let Some(group) = &view.unexplained_software {
            sql.push_str(&format!(
                " AND d.attribution IN (SELECT e.id FROM explanation e WHERE e.snapshot=:id
                    AND lower({UNEXPLAINED_OWNER})=:unexplained_software)"
            ));
            args.push((":unexplained_software", group.clone().into()));
        }
    }
    if view.mode == Mode::Development {
        // 先筛选快照内去重的解释，避免逐目录解析 JSON。
        sql.push_str(
            " AND (d.purpose IN ('build_output','dependency_store') OR d.attribution IN
             (SELECT e.id FROM explanation e WHERE e.snapshot=:id AND e.value->>'softwareCategory'='development'))",
        );
    }
    if view.mode == Mode::Junk {
        sql.push_str(
            " AND d.junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')",
        );
    }
    if view.system_only {
        sql.push_str(" AND d.system_scope IN ('system_core','system_component')");
    }
    if view.missing_size {
        sql.push_str(" AND (d.bytes IS NULL OR d.size_state='partial')");
    }
    Ok((sql, args))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    path: String,
    node: i64,
    count: usize,
    incomplete: bool,
    bytes: Option<String>,
}

pub fn project_usage(conn: &Connection, id: i64, revision: u32) -> Result<Vec<ProjectUsage>> {
    let info = snapshot(conn, id)?;
    if info.revision != revision || info.state != "complete" {
        return Err(Error::new("snapshot_stale", "请重新选择完整快照"));
    }
    // 只使用快照中的原始路径，不探测项目文件。按前缀排序后跳过已覆盖的子树。
    let mut stmt = conn.prepare(
        "SELECT id,native,bytes,size_state FROM directory
         WHERE snapshot=?1 AND purpose IN ('dependency_store','build_output')
         ORDER BY CAST(native||X'5C00' AS BLOB),id",
    )?;
    let mut rows = stmt.query([id])?;
    let mut projects = HashMap::<PathBuf, (i64, usize, bool, Option<u128>)>::new();
    let mut covered = Vec::new();
    while let Some(row) = rows.next()? {
        let mut native: Vec<u8> = row.get(1)?;
        if !covered.is_empty() && native.starts_with(&covered) {
            continue;
        }
        let path = decode(&native);
        let Some(parent) = path.parent() else {
            continue;
        };
        let entry = projects
            .entry(parent.to_owned())
            .or_insert((row.get(0)?, 0, false, None));
        entry.1 += 1;
        let bytes = row.get::<_, Option<u64>>(2)?;
        entry.2 |= bytes.is_none() || row.get::<_, String>(3)? == "partial";
        if let Some(bytes) = bytes {
            *entry.3.get_or_insert(0) += u128::from(bytes);
        }
        native.extend_from_slice(&[92, 0]);
        covered = native;
    }
    let mut projects = projects.into_iter().collect::<Vec<_>>();
    projects.sort_unstable_by(|(a, left), (b, right)| right.3.cmp(&left.3).then_with(|| a.cmp(b)));
    Ok(projects
        .into_iter()
        .take(100)
        .map(|(path, (node, count, incomplete, bytes))| ProjectUsage {
            path: display_limit(path.to_string_lossy().into_owned()),
            node,
            count,
            incomplete,
            bytes: bytes.map(|value| value.to_string()),
        })
        .collect())
}

pub fn unexplained_software_groups(
    conn: &Connection,
    id: i64,
    revision: u32,
    mut view: View,
) -> Result<Vec<(String, String)>> {
    let info = snapshot(conn, id)?;
    if info.revision != revision {
        return Err(Error::new("snapshot_stale", "快照代次已变化，请重新读取"));
    }
    view.mode = Mode::Unexplained;
    view.unexplained_software = None;
    let (filter, args) = directory_filter(conn, &info, &view)?;
    let mut stmt = conn.prepare(&format!(
        "WITH matching AS (SELECT DISTINCT d.attribution FROM directory d{filter}),
            owners AS (SELECT {UNEXPLAINED_OWNER} AS owner
                FROM matching m JOIN explanation e ON e.id=m.attribution)
         SELECT lower(owner), CASE WHEN lower(owner) IN ('unknown','conflicting') THEN '' ELSE substr(min(owner),10) END FROM owners GROUP BY lower(owner)
         ORDER BY CASE lower(owner) WHEN 'unknown' THEN 0 WHEN 'conflicting' THEN 1 ELSE 2 END,
            lower(owner)"
    ))?;
    let args: Vec<_> = args
        .iter()
        .map(|(key, value)| (*key, value as &dyn rusqlite::ToSql))
        .collect();
    Ok(stmt
        .query_map(&*args, |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn page(
    conn: &Connection,
    id: i64,
    revision: u32,
    view: View,
    cursor: Option<Cursor>,
    limit: u32,
) -> Result<Page> {
    if limit == 0 || limit > MAX_PAGE {
        return Err(Error::new("limits", "分页最多 200 条"));
    }
    let info = snapshot(conn, id)?;
    if info.revision != revision
        || cursor.as_ref().is_some_and(|c| {
            c.snapshot_id != id || c.revision != revision || c.view != view || c.offset > info.count
        })
    {
        return Err(Error::new(
            "snapshot_stale",
            "快照代次、筛选或排序已变化，请从第一页读取",
        ));
    }
    let offset = cursor.map_or(0, |c| c.offset);
    let index = if view.parent.is_some() || view.mode == Mode::Branch {
        match view.sort {
            Sort::Name => " INDEXED BY directory_parent_name",
            Sort::Largest => " INDEXED BY directory_parent_size",
            _ => "",
        }
    } else {
        ""
    };
    let group_unexplained = view.mode == Mode::Unexplained && view.group_unexplained;
    let (filter, mut args) = directory_filter(conn, &info, &view)?;
    let mut sql = if group_unexplained {
        format!(
            "WITH matching AS (
                SELECT d.id,d.bytes,rtrim(replace(d.search,'/',char(92)),char(92)) AS path,
                    CASE d.owner_level WHEN 'unknown' THEN 0 WHEN 'conflicting' THEN 1 ELSE 2 END AS reason
                FROM directory d{index}{filter}"
        )
    } else {
        format!("SELECT {FIELDS} FROM directory d{index}{filter}")
    };
    if group_unexplained {
        // With binary path order, the subtree of P occupies [P\, P]). Use paths instead of
        // parent_id so grouping also works when Everything did not index intermediate directories.
        sql.push_str(&format!(
            "), covered AS (
                SELECT id,path,bytes,
                    MAX(path||char(93)) OVER prior_paths AS any_end,
                    MAX(CASE WHEN bytes IS NOT NULL THEN path||char(93) END) OVER prior_paths AS sized_end
                FROM matching
                WINDOW prior_paths AS (
                    PARTITION BY reason ORDER BY path||char(92)
                    GROUPS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                )
            )
            SELECT {FIELDS} FROM covered c JOIN directory d ON d.id=c.id
            WHERE c.path||char(92) >= COALESCE(
                CASE WHEN c.bytes IS NULL THEN c.any_end ELSE c.sized_end END,''
            )"
        ));
    }
    sql.push_str(match view.sort {
        Sort::Largest => " ORDER BY d.bytes DESC,d.name COLLATE NOCASE,d.id",
        Sort::Smallest => " ORDER BY (d.bytes IS NULL),d.bytes ASC,d.name COLLATE NOCASE,d.id",
        Sort::Name => " ORDER BY d.name COLLATE NOCASE ASC,d.id",
        Sort::NameDesc => " ORDER BY d.name COLLATE NOCASE DESC,d.id",
        Sort::Deletability => {
            " ORDER BY CASE d.deletability WHEN 'deletable' THEN 0
            WHEN 'conditional_delete' THEN 1 WHEN 'official_tool_only' THEN 2
            WHEN 'do_not_delete' THEN 4 ELSE 3 END,d.bytes DESC,d.id"
        }
        Sort::Newest => " ORDER BY (d.modified IS NULL),d.modified DESC,d.name COLLATE NOCASE,d.id",
        Sort::Oldest => " ORDER BY (d.modified IS NULL),d.modified ASC,d.name COLLATE NOCASE,d.id",
    });
    sql.push_str(" LIMIT :limit OFFSET :offset");
    args.extend([(":limit", (limit + 1).into()), (":offset", offset.into())]);
    let args: Vec<_> = args
        .iter()
        .map(|(key, value)| (*key, value as &dyn rusqlite::ToSql))
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let mut result = stmt.query(&*args)?;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    while let Some(row) = result.next()? {
        let dir = read_dir(row, false)?;
        bytes += wire(&dir)?.len();
        if items.len() >= limit as usize || (!items.is_empty() && bytes > PAGE_BYTES) {
            more = true;
            break;
        }
        items.push(dir);
    }
    let next = more.then(|| Cursor {
        snapshot_id: id,
        revision,
        view,
        offset: offset + items.len() as u32,
    });
    Ok(Page {
        snapshot: info,
        rows: items,
        next,
    })
}

// 旧版标注只有盘符。新卷仅在目录身份匹配后继承，避免同盘符的其他磁盘共享备注。
fn annotation_scope(info: &Snapshot) -> String {
    if info.volume_id.is_empty() || info.volume_id == "fixture" {
        info.scope.clone()
    } else {
        format!("{}|{}", info.scope, info.volume_id)
    }
}

fn link_annotations(tx: &Transaction<'_>, info: &Snapshot) -> Result<()> {
    let scope = annotation_scope(info);
    // 仅核验有标注且在本次索引中出现的路径，不遍历文件系统。
    let mut stmt = tx.prepare(
        "SELECT a.scope,a.native,a.identity FROM annotation a
         WHERE a.scope IN (?1,?2) AND a.identity IS NOT NULL
         AND EXISTS(SELECT 1 FROM directory d WHERE d.snapshot=?3 AND d.native=a.native)",
    )?;
    let entries = stmt
        .query_map(params![scope, info.scope, info.id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (origin, native, identity) in entries {
        if file_identity(&decode(&native)).1.as_ref() != Some(&identity) {
            continue;
        }
        if origin != scope {
            tx.execute("INSERT OR IGNORE INTO annotation(scope,native,snapshot,revision,observed,value,identity)
                SELECT ?1,native,snapshot,revision,observed,value,identity FROM annotation WHERE scope=?2 AND native=?3",
                params![scope,origin,native])?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO annotation_link(snapshot,native,identity) VALUES (?1,?2,?3)",
            params![info.id, native, identity],
        )?;
    }
    Ok(())
}

pub struct Node {
    pub info: Snapshot,
    pub directory: Directory,
    pub native: Vec<u8>,
    pub saved: Option<(SavedAnnotation, Option<Vec<u8>>)>,
}
pub fn find_directory(conn: &Connection, id: i64, path: &str) -> Result<Directory> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 32767 {
        return Err(Error::new("scope", "请输入有效的目录路径。"));
    }
    let normalized = trimmed.replace('/', "\\");
    let normalized = normalized.trim_end_matches('\\');
    if normalized.is_empty() {
        return Err(Error::new("scope", "请输入有效的目录路径。"));
    }
    let native = encode(Path::new(normalized));
    let exact = conn
        .query_row(
            "SELECT id FROM directory WHERE snapshot=?1 AND native=?2",
            params![id, native],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    let key = if let Some(key) = exact {
        key
    } else {
        let mut stmt =
            conn.prepare("SELECT id FROM directory WHERE snapshot=?1 AND search=?2 LIMIT 2")?;
        let mut rows = stmt.query(params![id, normalized.to_lowercase()])?;
        let key = rows
            .next()?
            .ok_or_else(|| Error::new("node_missing", "当前快照中找不到该目录。"))?
            .get(0)?;
        if rows.next()?.is_some() {
            return Err(Error::new(
                "ambiguous_path",
                "目录名仅大小写不同，请输入准确路径。",
            ));
        }
        key
    };
    Ok(node(conn, id, key)?.directory)
}

pub fn node(conn: &Connection, id: i64, node: i64) -> Result<Node> {
    let info = snapshot(conn, id)?;
    let native = native(conn, id, node)?;
    let directory = read_dir(
        conn.prepare(&format!(
            "SELECT {FIELDS} FROM directory d WHERE d.id=?1 AND d.snapshot=?2"
        ))?
        .query(params![node, id])?
        .next()?
        .ok_or_else(|| Error::new("node_missing", "目录不属于这个快照"))?,
        true,
    )?;
    let saved = conn.query_row("SELECT (a.snapshot=?3 OR EXISTS(SELECT 1 FROM annotation_link l
        WHERE l.snapshot=?3 AND l.native=a.native AND l.identity=a.identity)),revision,observed,value,identity
        FROM annotation a WHERE scope=?1 AND native=?2", params![annotation_scope(&info),native,id], |row| {
        Ok((row.get::<_,i64>(0)?, row.get::<_,u32>(1)?, row.get::<_,u64>(2)?, row.get::<_,String>(3)?, row.get::<_,Option<Vec<u8>>>(4)?))
    }).optional()?;
    let saved = saved
        .map(
            |(confirmed, revision, observed, text, identity)| -> Result<_> {
                Ok((
                    SavedAnnotation {
                        annotation: parse(text)?,
                        revision,
                        observed,
                        needs_confirmation: confirmed == 0,
                    },
                    identity,
                ))
            },
        )
        .transpose()?;
    Ok(Node {
        info,
        directory,
        native,
        saved,
    })
}
// 导出按主键流式翻页。一次关联读取整批标注，避免为每个目录重复查询快照和原始路径。
// Report the saved observation without opening every indexed directory during a bulk export.
pub fn report_batch(
    conn: &Connection,
    id: i64,
    revision: u32,
    last: i64,
    selected: Option<&[i64]>,
) -> Result<Vec<(Directory, Option<SavedAnnotation>)>> {
    let info = snapshot(conn, id)?;
    if info.revision != revision {
        return Err(Error::new("snapshot_stale", "导出时快照或标注发生变化"));
    }
    let filter = if selected.is_some() {
        "AND d.id IN (SELECT value FROM json_each(?4))"
    } else {
        ""
    };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {FIELDS},a.value,a.revision,a.observed FROM directory d
         LEFT JOIN annotation a ON a.scope=?3 AND a.native=d.native
         WHERE d.snapshot=?1 AND d.id>?2 {filter} ORDER BY d.id LIMIT 64"
    ))?;
    let scope = annotation_scope(&info);
    let mut rows = if let Some(ids) = selected {
        stmt.query(params![id, last, scope, serde_json::to_string(ids)?])?
    } else {
        stmt.query(params![id, last, scope])?
    };
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let annotation = match row.get::<_, Option<String>>(11)? {
            Some(text) => Some(SavedAnnotation {
                annotation: parse(text)?,
                revision: row.get(12)?,
                observed: row.get(13)?,
                needs_confirmation: true,
            }),
            None => None,
        };
        result.push((read_dir(row, true)?, annotation));
    }
    if selected.is_some_and(|ids| ids.len() != result.len()) {
        return Err(Error::new("node_missing", "目录不属于这个快照"));
    }
    Ok(result)
}

pub fn save_annotation(
    conn: &mut Connection,
    id: i64,
    node_id: i64,
    expected: u32,
    annotation: Annotation,
    identity: Option<Vec<u8>>,
) -> Result<SavedAnnotation> {
    // 在写入事务中再次确认，避免读取目录身份后恰好有新快照发布。
    let tx = conn.transaction()?;
    let node = node(&tx, id, node_id)?;
    node.info.require_current()?;
    let revision = node.saved.as_ref().map_or(0, |(a, _)| a.revision);
    if revision != expected {
        return Err(Error::new(
            "annotation_conflict",
            "备注已在其他请求中修改，请重新读取",
        ));
    }
    let observed = now();
    let revision = revision
        .checked_add(1)
        .ok_or_else(|| Error::new("limits", "备注版本已达上限"))?;
    tx.execute("INSERT INTO annotation(scope,native,snapshot,revision,observed,value,identity) VALUES (?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT(scope,native) DO UPDATE SET snapshot=excluded.snapshot,revision=excluded.revision,observed=excluded.observed,value=excluded.value,identity=excluded.identity",
        params![annotation_scope(&node.info),node.native,id,revision,observed,wire(&annotation)?,identity])?;
    if let Some(identity) = identity {
        tx.execute(
            "INSERT OR REPLACE INTO annotation_link(snapshot,native,identity) VALUES (?1,?2,?3)",
            params![id, node.native, identity],
        )?;
    }
    // 同一卷的其他快照也会读取这份标注，需要同步失效旧的筛选、详情和导出。
    tx.execute(
        "UPDATE snapshot SET revision=revision+1
        WHERE scope=?1 AND volume_id=?2 AND EXISTS(
            SELECT 1 FROM directory d WHERE d.snapshot=snapshot.id AND d.native=?3)",
        params![node.info.scope, node.info.volume_id, node.native],
    )?;
    tx.commit()?;
    Ok(SavedAnnotation {
        annotation,
        revision,
        observed,
        needs_confirmation: false,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramEvidence {
    pub version: Option<String>,
    pub signer: Option<String>,
    pub shortcut: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub local_programs: HashMap<String, Vec<ProgramEvidence>>,
    pub snapshot: Snapshot,
    pub groups: Vec<(String, String, u32)>,
    pub group_bytes: Vec<GroupBytes>,
    pub path_only: Vec<String>,
    pub snapshot_registered: Vec<String>,
    pub registered: HashMap<String, Vec<String>>,
    pub catalog_incomplete: bool,
    pub software_purposes: HashMap<String, Vec<PurposeUsage>>,
    pub coverage: &'static str,
}
pub fn summary(conn: &Connection, id: i64, software: bool) -> Result<Summary> {
    let info = snapshot(conn, id)?;
    let mut group_bytes = Vec::new();
    let mut software_purposes = HashMap::new();
    let groups = if software {
        prepare_owners(conn, &info)?;
        group_bytes = software_group_bytes(conn, id, &mut software_purposes)?;
        let mut counts: Vec<_> = group_bytes
            .iter()
            .map(|(key, name, n, _)| (key.clone(), name.clone(), *n))
            .collect();
        counts.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
        counts
    } else {
        let mut stmt = conn.prepare("SELECT purpose,purpose,COUNT(*) FROM directory WHERE snapshot=?1 GROUP BY purpose ORDER BY COUNT(*) DESC,purpose")?;
        stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    Ok(Summary {
        snapshot: info,
        groups,
        group_bytes,
        software_purposes,
        local_programs: HashMap::new(),
        registered: HashMap::new(),
        catalog_incomplete: false,
        snapshot_registered: if software {
            conn.prepare("SELECT DISTINCT product FROM owner_map WHERE source LIKE 'uninstall:%' OR source LIKE 'package:%'")?
                .query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        },
        path_only: if software {
            conn.prepare(
                "SELECT product FROM (SELECT source,product FROM owner_map UNION ALL SELECT source,product FROM scoped_owner) GROUP BY product HAVING MIN(source LIKE 'path:%')=1",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        },
        coverage: COVERAGE,
    })
}

type GroupBytes = (String, String, u32, Option<String>);

type PurposeUsage = (String, u32, Option<String>);

#[derive(Default)]
struct SoftwareUsage {
    title: String,
    count: u32,
    total: Option<u128>,
    purposes: HashMap<String, (u32, Option<u128>)>,
}

// 按路径而非按产品维护祖先栈，跨产品嵌套时也只分配一次。
struct UsageFrame {
    path: Vec<u8>,
    product: String,
    purpose: String,
    remaining: u128,
}

impl UsageFrame {
    fn finish(self, groups: &mut HashMap<String, SoftwareUsage>) {
        let group = groups.get_mut(&self.product).expect("known product");
        *group.total.get_or_insert(0) += self.remaining;
        let bucket = group
            .purposes
            .get_mut(&self.purpose)
            .expect("known purpose");
        *bucket.1.get_or_insert(0) += self.remaining;
    }
}

impl SoftwareUsage {
    fn breakdown(self) -> Vec<PurposeUsage> {
        let mut items: Vec<_> = self.purposes.into_iter().collect();
        items.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(&b.0)));
        items
            .into_iter()
            .map(|(purpose, (count, bytes))| (purpose, count, bytes.map(|v| v.to_string())))
            .collect()
    }
}

fn software_group_bytes(
    conn: &Connection,
    id: i64,
    breakdown: &mut HashMap<String, Vec<PurposeUsage>>,
) -> Result<Vec<GroupBytes>> {
    // A trailing separator sorts each known ancestor immediately before its descendants.
    // native 是 UTF-16LE。以原始路径和反斜杠的字节排序，避免 App 与 app 的子树交错。
    let mut stmt = conn.prepare(
        "SELECT m.product,m.title,CASE WHEN d.size_state<>'partial' THEN d.bytes END,CAST(d.native||X'5C00' AS BLOB) AS path,m.node,d.purpose
         FROM software_owner m JOIN directory d ON d.id=m.node WHERE d.snapshot=?1 ORDER BY path,m.node",
    )?;
    let mut rows = stmt.query([id])?;
    let mut usage = HashMap::<String, SoftwareUsage>::new();
    let mut ancestors = Vec::<UsageFrame>::new();
    while let Some(row) = rows.next()? {
        let product: String = row.get(0)?;
        let title: String = row.get(1)?;
        let purpose: String = row.get(5)?;
        let group = usage.entry(product.clone()).or_default();
        if group.count == 0 || title < group.title {
            group.title = title;
        }
        group.count += 1;
        group.purposes.entry(purpose.clone()).or_default().0 += 1;
        let Some(bytes) = row.get::<_, Option<u64>>(2)? else {
            continue;
        };
        let path: Vec<u8> = row.get(3)?;
        while ancestors
            .last()
            .is_some_and(|frame| path.len() <= frame.path.len() || !path.starts_with(&frame.path))
        {
            ancestors.pop().unwrap().finish(&mut usage);
        }
        // 递归大小已包含子项。将子目录的份额从最近的已知父项转给子项用途。
        // 快照大小不一致时最多分配父项余额，避免兄弟目录合计超过父目录。
        let mut remaining = u128::from(bytes);
        if let Some(parent) = ancestors.last_mut() {
            remaining = remaining.min(parent.remaining);
            parent.remaining -= remaining;
        }
        ancestors.push(UsageFrame {
            path,
            product,
            purpose,
            remaining,
        });
    }
    for frame in ancestors {
        frame.finish(&mut usage);
    }
    let mut groups = Vec::with_capacity(usage.len());
    for (product, mut group) in usage {
        groups.push((
            product.clone(),
            std::mem::take(&mut group.title),
            group.count,
            group.total,
        ));
        breakdown.insert(product, group.breakdown());
    }
    groups.sort_unstable_by(|a, b| {
        b.3.cmp(&a.3)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    Ok(groups
        .into_iter()
        .map(|(id, name, count, total)| (id, name, count, total.map(|bytes| bytes.to_string())))
        .collect())
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassificationSummary {
    pub snapshot: Snapshot,
    pub system_scope: Vec<(SystemScope, u32)>,
    pub junk_class: Vec<(JunkClass, u32)>,
    pub deletability: Vec<(Deletability, u32)>,
    pub top_candidate_bytes: Option<String>,
    pub top_candidate_count: u32,
    pub top_candidates_missing_size: u32,
}

#[cfg(test)]
mod size_tests {
    use super::*;

    fn populate(name: &str, rows: &[(&str, Option<i64>)]) -> (TestDir, Connection, i64) {
        let home = TestDir::new(name);
        let mut conn = initialize(&home.0.join("db.sqlite3")).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let catalog = Default::default();
        let prepared = prepare(
            "C:\\",
            rows.iter()
                .map(|(path, bytes)| NativeRow {
                    path: PathBuf::from(path),
                    bytes: *bytes,
                    attributes: None,
                    modified: None,
                })
                .collect(),
            &Rules::load(&catalog).unwrap(),
            &[home.0.as_path()],
        )
        .unwrap();
        insert(&mut conn, id, prepared).unwrap();
        (home, conn, id)
    }

    #[test]
    fn development_filters_by_saved_purpose_and_path() {
        let (_home, mut conn, id) = populate(
            "development",
            &[
                (r"C:\work\node_modules", Some(60)),
                (r"C:\work\target", Some(40)),
                (r"C:\work\photos", Some(90)),
                (r"C:\other\.venv", Some(30)),
            ],
        );
        let info = finish(&mut conn, id, "complete").unwrap();
        let mut view = View {
            mode: Mode::Development,
            search: "work".into(),
            sort: Sort::Largest,
            ..Default::default()
        };
        let results = page(&conn, id, info.revision, view.clone(), None, 10).unwrap();
        assert_eq!(results.rows.len(), 2);
        assert_eq!(results.rows[0].name, "node_modules");
        view.purpose = Some(Purpose::BuildOutput);
        let filtered = page(&conn, id, info.revision, view, None, 10).unwrap();
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].name, "target");
        let groups = project_usage(&conn, id, info.revision).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].bytes.as_deref(), Some("100"));
        assert_eq!(groups[0].count, 2);
        assert_eq!(groups[1].bytes.as_deref(), Some("30"));
    }

    #[test]
    fn reader_keeps_one_revision_during_wal_publish() {
        let home = TestDir::new("wal-reader");
        let db = Db::open(home.0.clone()).unwrap();
        let id = db.call(|conn| {
            let id = begin(conn, r"C:\", SOURCE, true, false, None)?;
            let catalog = Default::default();
            let rows = [(r"C:\App",100),(r"C:\app",500),(r"C:\App\Data",40)]
                .into_iter().map(|(path,bytes)| NativeRow {
                    path: path.into(), bytes: Some(bytes), attributes: None, modified: None,
                }).collect();
            insert(conn,id,prepare(r"C:\",rows,&Rules::load(&catalog)?,&[Path::new(r"D:\Test")])?)?;
            finish(conn,id,"complete")?;
            conn.execute("INSERT INTO candidate SELECT snapshot,id,name,name FROM directory WHERE snapshot=?1",[id])?;
            Ok(id)
        }).unwrap();
        let file = db.home.join("inventory.sqlite3");
        let revision = db
            .read(move |conn| {
                let before = snapshot(conn, id)?;
                // 两次读取之间在真实的独立连接上发布，避免依赖线程调度时机。
                let mut writer = Connection::open(file)?;
                let catalog = Default::default();
                reclassify(
                    &mut writer,
                    id,
                    &Rules::load(&catalog)?,
                    |_| Ok(()),
                    || Ok(()),
                )?;
                let totals = summary(conn, id, true)?;
                assert_eq!(totals.snapshot.revision, before.revision);
                for (key, expected) in [("App", "60"), ("app", "500"), ("Data", "40")] {
                    let group = totals.group_bytes.iter().find(|row| row.0 == key).unwrap();
                    assert_eq!(group.3.as_deref(), Some(expected));
                }
                Ok(before.revision)
            })
            .unwrap();
        db.read(move |conn| {
            assert_eq!(snapshot(conn, id)?.revision, revision + 1);
            assert!(summary(conn, id, true)?.group_bytes.is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn busy_queue_still_finishes_capture() {
        let home = TestDir::new("queue");
        let db = Db::open(home.0.clone()).unwrap();
        let id = db
            .call(|conn| begin(conn, r"C:\", SOURCE, false, false, None))
            .unwrap();
        let (release, wait) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        db.tx
            .send(Box::new(move |_| {
                ready.send(()).unwrap();
                wait.recv().unwrap();
            }))
            .unwrap();
        started.recv().unwrap();
        while db.tx.try_send(Box::new(|_| {})).is_ok() {}
        assert_eq!(db.call(|_| Ok(())).unwrap_err().code, "database_busy");
        let worker = db.clone();
        let thread = std::thread::spawn(move || {
            worker.write_task(move |conn| finish(conn, id, "cancelled"))
        });
        release.send(()).unwrap();
        assert_eq!(thread.join().unwrap().unwrap().state, "cancelled");
        db.call(clear).unwrap();
    }

    #[test]
    fn ignore_follows_verified_directory_but_not_replacement_or_swapped_volume() {
        use crate::growth::{SnapshotRef, compare};
        let home = TestDir::new("annotation-link");
        let path = home.0.join("item");
        fs::create_dir(&path).unwrap();
        let scope = &path.to_str().unwrap()[..3];
        let mut conn = initialize(Path::new(":memory:")).unwrap();
        let catalog = Default::default();
        let rules = Rules::load(&catalog).unwrap();
        let capture = |conn: &mut Connection, volume: &str| {
            let id = begin(conn, scope, SOURCE, false, false, None).unwrap();
            conn.execute(
                "UPDATE snapshot SET volume_id=?1 WHERE id=?2",
                params![volume, id],
            )
            .unwrap();
            let rows = vec![NativeRow {
                path: path.clone(),
                bytes: None,
                attributes: None,
                modified: None,
            }];
            insert(
                conn,
                id,
                prepare(scope, rows, &rules, &[home.0.join("excluded").as_path()]).unwrap(),
            )
            .unwrap();
            conn.execute("UPDATE directory SET purpose='unknown',junk_class='unknown',owner_level='unknown',system_scope='unknown' WHERE snapshot=?1",[id]).unwrap();
            finish(conn, id, "complete").unwrap();
            let node = conn
                .query_row("SELECT id FROM directory WHERE snapshot=?1", [id], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap();
            (id, node)
        };
        let visible = |conn: &Connection, id| {
            let rev = snapshot(conn, id).unwrap().revision;
            !page(
                conn,
                id,
                rev,
                View {
                    mode: Mode::Unexplained,
                    ..Default::default()
                },
                None,
                5,
            )
            .unwrap()
            .rows
            .is_empty()
        };
        let (a, n) = capture(&mut conn, "first");
        let identity = file_identity(&path).1.unwrap();
        let note = Annotation {
            note: "test".into(),
            owner: String::new(),
            purpose: None,
            ignored: true,
        };
        save_annotation(&mut conn, a, n, 0, note.clone(), Some(identity.clone())).unwrap();
        let (b, m) = capture(&mut conn, "first");
        assert!(!visible(&conn, b));
        save_annotation(&mut conn, b, m, 1, note.clone(), Some(identity)).unwrap();
        assert!(!visible(&conn, a));
        let (other, k) = capture(&mut conn, "second");
        assert!(visible(&conn, other) && node(&conn, other, k).unwrap().saved.is_none());
        assert!(snapshot(&conn, b).unwrap().current);
        let reference = |id| SnapshotRef {
            id,
            revision: snapshot(&conn, id).unwrap().revision,
        };
        assert!(compare(&conn, reference(b), reference(other)).is_err());
        fs::rename(&path, home.0.join("previous")).unwrap();
        fs::create_dir(&path).unwrap();
        let (c, j) = capture(&mut conn, "first");
        assert!(visible(&conn, c));
        assert!(
            node(&conn, c, j)
                .unwrap()
                .saved
                .unwrap()
                .0
                .needs_confirmation
        );
        assert!(snapshot(&conn, other).unwrap().current);
        let replacement = file_identity(&path).1;
        let error = save_annotation(&mut conn, b, m, 2, note, replacement).unwrap_err();
        assert_eq!(error.code, "snapshot_stale");
        let (next, _) = capture(&mut conn, "first");
        assert!(visible(&conn, next));
    }

    #[test]
    fn retention_is_per_drive_and_history_cannot_receive_live_sizes() {
        let home = TestDir::new("drive-retention");
        let mut conn = initialize(&home.0.join("db.sqlite3")).unwrap();
        let capture = |conn: &mut Connection, scope, state, retain| {
            let id = begin(conn, scope, SOURCE, false, false, None).unwrap();
            finish_with_retention(conn, id, state, retain).unwrap()
        };
        let first = capture(&mut conn, "C:\\", "complete", 3);
        let d = capture(&mut conn, "D:\\", "complete", 3);
        let e = capture(&mut conn, "E:\\", "complete", 3);
        let second = capture(&mut conn, "C:\\", "complete", 3);
        assert!(second.can_rollup());
        let old = snapshot(&conn, first.id).unwrap();
        assert!(!old.current && !old.can_rollup());
        assert!(directory_path(&conn, first.id, None).is_err());
        assert!(publish_rollup(&mut conn, first.id, old.revision, RollupSizes::default()).is_err());
        assert_eq!(snapshot(&conn, first.id).unwrap().revision, old.revision);

        capture(&mut conn, "C:\\", "complete", 3);
        capture(&mut conn, "C:\\", "cancelled", 2);
        assert!(snapshot(&conn, first.id).is_ok());
        let newest = capture(&mut conn, "C:\\", "complete", 2);
        let saved = snapshots(&conn, "C:\\").unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].id, newest.id);
        assert!(!saved[1].current);
        assert!(remove_snapshot(&mut conn, newest.id, newest.revision).is_err());
        assert!(remove_snapshot(&mut conn, saved[1].id, saved[1].revision + 1).is_err());
        remove_snapshot(&mut conn, saved[1].id, saved[1].revision).unwrap();
        assert!(snapshot(&conn, saved[1].id).is_err());
        assert!(snapshot(&conn, newest.id).unwrap().current);
        for other in [d, e] {
            assert!(snapshot(&conn, other.id).unwrap().current);
        }
    }

    #[test]
    fn growth_ranks_non_overlapping_changes_and_stable_software() {
        use crate::growth::{SnapshotRef, compare};

        let (home, mut conn, old_id) = populate(
            "growth-history",
            &[
                (r"C:\Suite", Some(1000)),
                (r"C:\Suite\SameOwner", Some(300)),
                (r"C:\Suite\MissingParent\OtherOwner", Some(100)),
                (r"C:\Suite\ChangedOwner", Some(70)),
                (r"C:\Suite-Backup", Some(200)),
                (r"C:\Detached", Some(100)),
                (r"C:\Compensated", Some(1000)),
                (r"C:\Compensated\Growing", Some(100)),
                (r"C:\Gone", Some(250)),
                (r"C:\Unmeasured", None),
                (r"C:\Different", Some(50)),
                (r"C:\CaseFold", Some(100)),
                (r"C:\casefold", Some(200)),
            ],
        );
        let before = finish(&mut conn, old_id, "complete").unwrap();
        let new_id = begin(&mut conn, r"C:\", "test", true, false, None).unwrap();
        let catalog = Default::default();
        let rules = Rules::load(&catalog).unwrap();
        let later = [
            (r"C:\suite", 1700),
            (r"C:\Suite\SameOwner", 500),
            (r"C:\Suite\MissingParent\OtherOwner", 600),
            (r"C:\Suite\ChangedOwner", 170),
            (r"C:\Suite\NewForSameOwner", 50),
            (r"C:\Suite-Backup", 330),
            (r"C:\Detached", 60),
            (r"C:\Compensated", 1100),
            (r"C:\Compensated\Growing", 600),
            (r"C:\Appeared", 400),
            (r"C:\Appeared\Nested", 200),
            (r"C:\Unmeasured", 10),
            (r"C:\Different", 60),
            (r"C:\CaseFold", 300),
        ];
        let rows = prepare(
            r"C:\",
            later
                .into_iter()
                .map(|(path, bytes)| NativeRow {
                    path: path.into(),
                    bytes: Some(bytes),
                    attributes: None,
                    modified: None,
                })
                .collect(),
            &rules,
            &[home.0.as_path()],
        )
        .unwrap();
        insert(&mut conn, new_id, rows).unwrap();
        let after = finish(&mut conn, new_id, "complete").unwrap();
        for (id, lookup, name) in [
            (old_id, "suite", "App A"),
            (new_id, "suite", "app a"),
            (old_id, "sameowner", "App A"),
            (new_id, "sameowner", "App A"),
            (old_id, "otherowner", "App B"),
            (new_id, "otherowner", "App B"),
            (old_id, "changedowner", "App A"),
            (new_id, "changedowner", "App B"),
            // 单侧新增的无归属目录已计入父级大小，不能使父级增长失效。
            (old_id, "detached", "App A"),
            (new_id, "detached", "App A"),
        ] {
            conn.execute(
                "UPDATE directory SET owner_level='supported' WHERE snapshot=?1 AND lower(name)=?2",
                params![id, lookup],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO candidate(snapshot,node,software,name)
                SELECT snapshot,id,'rule:'||id,?3 FROM directory WHERE snapshot=?1 AND lower(name)=?2",
                params![id, lookup, name],
            )
            .unwrap();
        }
        conn.execute(
            "UPDATE directory SET size_state='rolled_up' WHERE snapshot=?1 AND name='Different'",
            [new_id],
        )
        .unwrap();
        let snapshot_ref = |snapshot: &Snapshot| SnapshotRef {
            id: snapshot.id,
            revision: snapshot.revision,
        };
        let get_comparison =
            || compare(&conn, snapshot_ref(&before), snapshot_ref(&after)).unwrap();
        let comparison = get_comparison();
        let searched = crate::growth::search_changes(
            &conn,
            snapshot_ref(&before),
            snapshot_ref(&after),
            "SUITE-backup",
        )
        .unwrap();
        assert_eq!(searched.directory_net_bytes, comparison.directory_net_bytes);
        assert_eq!(searched.directory_growth.len(), 1);
        assert_eq!(
            searched.directory_growth[0].delta_bytes.as_deref(),
            Some("130")
        );
        // Suite +700、Suite-Backup +130、Detached -40、Compensated +100。
        assert_eq!(comparison.directory_net_bytes.as_deref(), Some("890"));
        let pairs = |rows: &[crate::growth::Change]| {
            rows.iter()
                .map(|row| (row.name.to_lowercase(), row.delta_bytes.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            pairs(&comparison.directory_growth),
            [
                (r"c:\suite".into(), Some("700".into())),
                (r"c:\compensated\growing".into(), Some("500".into())),
                (r"c:\suite-backup".into(), Some("130".into())),
            ]
        );
        assert_eq!(
            pairs(&comparison.directory_decline),
            [(r"c:\detached".into(), Some("-40".into()))]
        );
        assert_eq!(
            pairs(&comparison.software_growth),
            [
                ("app b".into(), Some("500".into())),
                ("app a".into(), Some("60".into())),
            ]
        );
        assert_eq!(
            comparison.software_growth[1].before_bytes.as_deref(),
            Some("930")
        );
        assert_eq!(
            comparison.software_growth[1].after_bytes.as_deref(),
            Some("990")
        );
        assert_eq!(
            comparison
                .visible_once
                .iter()
                .map(|r| (r.name.as_str(), r.state))
                .collect::<Vec<_>>(),
            [
                (r"C:\Appeared", "only_after"),
                (r"C:\Gone", "only_before"),
                (r"C:\Suite\NewForSameOwner", "only_after"),
            ]
        );
        assert!(
            comparison
                .visible_once
                .iter()
                .all(|r| r.delta_bytes.is_none())
        );
        let coverage = serde_json::to_value(comparison.coverage).unwrap();
        assert_eq!(
            coverage,
            serde_json::json!({
                "onlyBefore":1,"onlyAfter":3,"missingSize":1,"differentSizeBasis":1,"ownerChanged":1,"ambiguousPath":1,
            })
        );
        conn.execute(
            "UPDATE directory SET size_state='partial' WHERE lower(name)='suite-backup'",
            [],
        )
        .unwrap();
        let partial = get_comparison();
        assert_eq!(partial.directory_growth.len(), 2);
        assert_eq!(
            serde_json::to_value(partial.coverage).unwrap()["missingSize"],
            2
        );
        conn.execute(
            "UPDATE snapshot SET size_source='everything_file_rollup' WHERE id=?1",
            [new_id],
        )
        .unwrap();
        let mixed = get_comparison();
        assert!(mixed.directory_net_bytes.is_none());
        assert!(mixed.directory_growth.is_empty() && mixed.software_growth.is_empty());
        assert!(!mixed.visible_once.is_empty());
    }

    #[test]
    fn net_growth_counts_parent_once_and_inherits_unassigned_children() {
        use crate::growth::{SnapshotRef, compare};
        let (home, mut conn, first) = populate(
            "growth-net",
            &[
                (r"C:\One", Some(100)),
                (r"C:\One\Child", Some(90)),
                (r"C:\Other", Some(100)),
                (r"C:\Other\NoOwner", Some(20)),
            ],
        );
        let before = finish(&mut conn, first, "complete").unwrap();
        let second = begin(&mut conn, r"C:\", "test", true, false, None).unwrap();
        let catalog = Default::default();
        let rows = [
            (r"C:\One", 150),
            (r"C:\One\Child", 10),
            (r"C:\Other", 160),
            (r"C:\Other\NoOwner", 80),
        ]
        .into_iter()
        .map(|(path, bytes)| NativeRow {
            path: path.into(),
            bytes: Some(bytes),
            attributes: None,
            modified: None,
        })
        .collect();
        insert(
            &mut conn,
            second,
            prepare(
                r"C:\",
                rows,
                &Rules::load(&catalog).unwrap(),
                &[home.0.as_path()],
            )
            .unwrap(),
        )
        .unwrap();
        let after = finish(&mut conn, second, "complete").unwrap();
        conn.execute("INSERT INTO candidate SELECT snapshot,id,'rule:other','Product' FROM directory WHERE name='Other'", []).unwrap();
        let reference = |info: Snapshot| SnapshotRef {
            id: info.id,
            revision: info.revision,
        };
        let result = compare(&conn, reference(before), reference(after)).unwrap();
        assert_eq!(result.directory_net_bytes.as_deref(), Some("110"));
        assert_eq!(
            result.directory_decline[0].delta_bytes.as_deref(),
            Some("-80")
        );
        assert_eq!(result.software_growth[0].delta_bytes.as_deref(), Some("60"));
    }

    #[test]
    fn growth_requires_two_complete_versions_of_the_same_volume() {
        use crate::growth::{SnapshotRef, compare};
        let (_home, mut conn, id) = populate("growth-boundary", &[]);
        let before = finish(&mut conn, id, "complete").unwrap();
        let old = || SnapshotRef {
            id,
            revision: before.revision,
        };
        let new_id = begin(&mut conn, r"C:\", "test", true, false, None).unwrap();
        let new = |revision| SnapshotRef {
            id: new_id,
            revision,
        };
        assert_eq!(
            compare(&conn, old(), new(0)).err().unwrap().code,
            "growth_selection"
        );
        let after = finish(&mut conn, new_id, "complete").unwrap();
        assert_eq!(
            compare(&conn, old(), new(0)).err().unwrap().code,
            "snapshot_stale"
        );
        assert_eq!(
            compare(&conn, new(after.revision), old())
                .err()
                .unwrap()
                .code,
            "growth_selection"
        );
        assert_eq!(
            compare(&conn, old(), old()).err().unwrap().code,
            "growth_selection"
        );
        conn.execute(
            "UPDATE snapshot SET scope=?1 WHERE id=?2",
            params![r"D:\", new_id],
        )
        .unwrap();
        assert_eq!(
            compare(&conn, old(), new(after.revision))
                .err()
                .unwrap()
                .code,
            "growth_selection"
        );
    }

    #[test]
    fn completes_missing_parents_bottom_up_and_publishes_file_gaps() {
        let (_home, mut conn, id) = populate(
            "size-rollup",
            &[
                (r"C:\Parent\Intermediate\Known", Some(17)),
                (r"C:\Parent\Intermediate", None),
                (r"C:\Parent\Unindexed", None),
                (r"C:\Parent\Indexed\Known", Some(40)),
                (r"C:\Parent", None),
                (r"C:\Parent\Indexed", Some(23)),
                (r"C:\Empty\Unknown", None),
                (r"C:\Empty", None),
            ],
        );
        let complete = finish(&mut conn, id, "complete").unwrap();
        assert_eq!(complete.missing_size_count, 5);
        let read = |conn: &Connection, name: &str| -> (Option<i64>, String) {
            conn.query_row(
                "SELECT bytes,size_state FROM directory WHERE snapshot=?1 AND name=?2",
                params![id, name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(read(&conn, "Parent"), (Some(40), "partial".into()));
        assert_eq!(read(&conn, "Intermediate"), (Some(17), "partial".into()));
        assert_eq!(read(&conn, "Indexed"), (Some(23), "indexed".into()));
        assert_eq!(read(&conn, "Empty"), (None, "not_indexed".into()));
        let mut sizes = rollup_targets(&conn, id).unwrap();
        for (path, sum, known, unknown) in [
            (r"C:\Parent", 82, 2, 1),
            (r"C:\Parent\Indexed", 11, 1, 0),
            (r"C:\Parent\Intermediate\Known", 20, 1, 0),
            (r"C:\Parent\Unindexed", 9, 1, 1),
            (r"C:\Empty", 0, 0, 1),
            (r"C:\Empty\Unknown", 0, 0, 1),
        ] {
            let size = sizes.get_mut(Path::new(path)).unwrap();
            (size.known_sum, size.known_files, size.unknown_files) = (sum, known, unknown);
        }
        publish_rollup(&mut conn, id, complete.revision, sizes).unwrap();
        let after = snapshot(&conn, id).unwrap();
        assert_eq!(after.missing_size_count, 4);
        assert_eq!(after.revision, complete.revision + 1);
        assert_eq!(after.size_source, "everything_folder_index");
        assert_eq!(read(&conn, "Parent"), (Some(82), "partial".into()));
        assert_eq!(read(&conn, "Unindexed"), (Some(9), "partial".into()));
        assert_eq!(read(&conn, "Indexed"), (Some(23), "indexed".into()));
        assert_eq!(
            conn.query_row(
                "SELECT bytes,size_state FROM directory WHERE native=?1",
                [encode(Path::new(r"C:\Parent\Intermediate\Known"))],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            )
            .unwrap(),
            (20, "rolled_up".into())
        );

        let tx = conn.transaction().unwrap();
        tx.execute(
            "UPDATE directory SET bytes=3,size_state='indexed' WHERE name='Unknown'",
            [],
        )
        .unwrap();
        tx.execute("UPDATE snapshot SET missing_size_count=3 WHERE id=?1", [id])
            .unwrap();
        rollup_missing_parents(&tx, id).unwrap();
        tx.commit().unwrap();
        assert_eq!(read(&conn, "Empty"), (Some(3), "partial".into()));
        let partial = snapshot(&conn, id).unwrap();
        assert_eq!(partial.missing_size_count, 3);
        assert!(partial.can_rollup());
        assert_eq!(partial.revision, after.revision + 1);
        let mut sizes = rollup_targets(&conn, id).unwrap();
        let parent = sizes.get_mut(Path::new(r"C:\Parent")).unwrap();
        parent.known_sum = 982;
        parent.known_files = 3;
        publish_rollup(&mut conn, id, partial.revision, sizes).unwrap();
        assert_eq!(read(&conn, "Parent"), (Some(982), "rolled_up".into()));
        assert!(!snapshot(&conn, id).unwrap().can_rollup());
    }

    #[test]
    fn unexplained_groups_matching_paths_before_paging_and_preserves_distinct_findings() {
        let (_home, mut conn, id) = populate(
            "unexplained-groups",
            &[
                (r"C:\Bulk", Some(900)),
                (r"C:\bulk\MissingIntermediate\Nested", Some(800)),
                (r"C:\Bulk\Conflict", Some(700)),
                (r"C:\Bulk\Conflict\Nested", Some(600)),
                (r"C:\Bulk\KnownOwner", Some(500)),
                (r"C:\Bulk\KnownOwner\Nested", Some(400)),
                (r"C:\Bulk-Other", Some(300)),
                (r"C:\NoSize", None),
                (r"C:\NoSize\MissingIntermediate\Measured", Some(200)),
                (r"C:\Ignored", Some(1000)),
                (r"C:\Ignored\Visible", Some(100)),
                (r"C:\Explained", Some(2000)),
            ],
        );
        finish(&mut conn, id, "complete").unwrap();
        conn.execute_batch(
            r#"UPDATE directory SET owner_level='conflicting' WHERE search LIKE 'c:\bulk\conflict%';
              UPDATE directory SET owner_level='supported',system_scope='third_party' WHERE search LIKE 'c:\bulk\knownowner%';
              UPDATE directory SET owner_level='supported',purpose='user_data' WHERE name='Explained';
              INSERT INTO annotation(scope,native,snapshot,revision,observed,value)
                SELECT 'C:\',native,snapshot,1,0,'{"ignored":true}' FROM directory WHERE name='Ignored';"#,
        )
        .unwrap();
        let info = snapshot(&conn, id).unwrap();
        let view = View {
            mode: Mode::Unexplained,
            sort: Sort::Largest,
            group_unexplained: true,
            ..Default::default()
        };
        let paths = |page: &Page| page.rows.iter().map(|d| d.path.clone()).collect::<Vec<_>>();
        let read = |view, cursor| page(&conn, id, info.revision, view, cursor, 4).unwrap();
        let first = read(view.clone(), None);
        assert_eq!(
            paths(&first),
            [
                r"C:\Bulk",
                r"C:\Bulk\Conflict",
                r"C:\Bulk\KnownOwner",
                r"C:\Bulk-Other",
            ]
        );
        let cursor = first.next.unwrap();
        let second = read(view.clone(), Some(cursor.clone()));
        assert_eq!(
            paths(&second),
            [
                r"C:\NoSize\MissingIntermediate\Measured",
                r"C:\Ignored\Visible",
                r"C:\NoSize",
            ]
        );
        assert!(second.next.is_none());

        let flat = View {
            group_unexplained: false,
            ..view.clone()
        };
        assert!(page(&conn, id, info.revision, flat.clone(), Some(cursor), 4).is_err());
        assert_eq!(
            paths(&read(flat, None))[1],
            r"C:\bulk\MissingIntermediate\Nested"
        );

        let search = View {
            search: "nested".into(),
            ..view
        };
        assert_eq!(
            paths(&read(search, None)),
            [
                r"C:\bulk\MissingIntermediate\Nested",
                r"C:\Bulk\Conflict\Nested",
                r"C:\Bulk\KnownOwner\Nested",
            ]
        );
    }

    #[test]
    fn unexplained_software_groups_use_saved_owners_and_filter_before_folding() {
        let (_home, mut conn, id) = populate(
            "unexplained-software",
            &[
                (r"C:\Apps", Some(1000)),
                (r"C:\Apps\Specific", Some(900)),
                (r"C:\Apps\Specific\Nested", Some(800)),
                (r"C:\Another", Some(700)),
                (r"C:\Conflict", Some(600)),
                (r"C:\Uncertain", Some(500)),
                (r"C:\Ignore", Some(400)),
                (r"C:\Explained", Some(300)),
            ],
        );
        finish(&mut conn, id, "complete").unwrap();
        for (name, label, level, purpose) in [
            ("Apps", "Container", Level::Supported, Purpose::Unknown),
            ("Specific", "Acme", Level::Supported, Purpose::Unknown),
            ("Nested", "ACME", Level::StrongEvidence, Purpose::Unknown),
            ("Another", "ACME", Level::Supported, Purpose::Unknown),
            ("Conflict", "Acme", Level::Conflicting, Purpose::Unknown),
            ("Ignore", "Ignored app", Level::Supported, Purpose::Unknown),
            (
                "Explained",
                "Explained app",
                Level::Supported,
                Purpose::Program,
            ),
        ] {
            let out = Attribution {
                owner_level: level,
                purpose,
                candidates: vec![
                    Candidate {
                        id: "weak".into(),
                        name: "A weaker hint".into(),
                        level: Level::Heuristic,
                    },
                    Candidate {
                        id: name.into(),
                        name: label.into(),
                        level: Level::Supported,
                    },
                    Candidate {
                        id: format!("reg:{name}"),
                        name: label.into(),
                        level: Level::StrongEvidence,
                    },
                ],
                ..Default::default()
            };
            conn.execute(
                "INSERT INTO explanation(snapshot,value) VALUES (?1,?2)",
                params![id, wire(&out).unwrap()],
            )
            .unwrap();
            conn.execute(
                "UPDATE directory SET attribution=?1,owner_level=?2,purpose=?3 WHERE snapshot=?4 AND name=?5",
                params![conn.last_insert_rowid(), enum_tag(&level).unwrap(), enum_tag(&purpose).unwrap(), id, name],
            ).unwrap();
        }
        conn.execute_batch(
            r#"INSERT INTO annotation(scope,native,snapshot,revision,observed,value)
                SELECT 'C:\',native,snapshot,1,0,'{"ignored":true}' FROM directory WHERE name='Ignore';"#,
        ).unwrap();
        let revision = snapshot(&conn, id).unwrap().revision;
        let view = View {
            mode: Mode::Unexplained,
            sort: Sort::Largest,
            group_unexplained: true,
            ..Default::default()
        };
        let groups = |view| unexplained_software_groups(&conn, id, revision, view).unwrap();
        assert_eq!(
            groups(view.clone())
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            [
                "unknown",
                "conflicting",
                "software:acme",
                "software:container"
            ]
        );
        let selected = View {
            unexplained_software: Some("software:acme".into()),
            ..view
        };
        let first = page(&conn, id, revision, selected.clone(), None, 1).unwrap();
        assert_eq!(first.rows[0].path, r"C:\Apps\Specific");
        let last = page(&conn, id, revision, selected.clone(), first.next, 1).unwrap();
        assert_eq!(last.rows[0].path, r"C:\Another");
        assert!(last.next.is_none());
        let search = View {
            search: "nested".into(),
            ..selected
        };
        assert_eq!(
            groups(search.clone()),
            [("software:acme".into(), "ACME".into())]
        );
        let nested = page(&conn, id, revision, search, None, 1).unwrap();
        assert_eq!(nested.rows[0].path, r"C:\Apps\Specific\Nested");
    }

    #[test]
    fn directory_orders_and_software_totals_use_sizes_and_stable_ties() {
        let (_home, mut conn, id) = populate(
            "size-sorts",
            &[
                (r"C:\zeta", Some(30)),
                (r"C:\Beta", Some(20)),
                (r"C:\alpha", Some(20)),
                (r"C:\missing", None),
                (r"C:\delta", Some(10)),
                (r"C:\zeta\child", Some(15)),
                (r"C:\zeta-shadow", Some(10)),
                (r"C:\zeta\child\unknown", None),
            ],
        );
        let complete = finish(&mut conn, id, "complete").unwrap();
        for (name, status) in [
            ("zeta", "do_not_delete"),
            ("Beta", "official_tool_only"),
            ("alpha", "deletable"),
            ("missing", "unknown"),
            ("delta", "conditional_delete"),
            ("zeta-shadow", "unknown"),
        ] {
            conn.execute(
                "UPDATE directory SET deletability=?1 WHERE name=?2",
                params![status, name],
            )
            .unwrap();
        }
        for (sort, expected) in [
            (
                Sort::Largest,
                ["zeta", "alpha", "Beta", "delta", "zeta-shadow", "missing"],
            ),
            (
                Sort::Smallest,
                ["delta", "zeta-shadow", "alpha", "Beta", "zeta", "missing"],
            ),
            (
                Sort::Name,
                ["alpha", "Beta", "delta", "missing", "zeta", "zeta-shadow"],
            ),
            (
                Sort::NameDesc,
                ["zeta-shadow", "zeta", "missing", "delta", "Beta", "alpha"],
            ),
            (
                Sort::Deletability,
                ["alpha", "delta", "Beta", "zeta-shadow", "missing", "zeta"],
            ),
        ] {
            let page = page(
                &conn,
                id,
                complete.revision,
                View {
                    sort,
                    ..Default::default()
                },
                None,
                20,
            )
            .unwrap();
            assert_eq!(
                page.rows
                    .into_iter()
                    .map(|row| row.name)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        for (modified, name) in [
            (Some(2000), "alpha"),
            (Some(4000), "Beta"),
            (Some(1000), "delta"),
            (Some(3000), "zeta"),
        ] {
            conn.execute(
                "UPDATE directory SET modified=?1 WHERE name=?2",
                params![modified, name],
            )
            .unwrap();
        }
        for (sort, expected) in [
            (
                Sort::Newest,
                ["Beta", "zeta", "alpha", "delta", "missing", "zeta-shadow"],
            ),
            (
                Sort::Oldest,
                ["delta", "alpha", "zeta", "Beta", "missing", "zeta-shadow"],
            ),
        ] {
            let page = page(
                &conn,
                id,
                complete.revision,
                View {
                    sort,
                    ..Default::default()
                },
                None,
                20,
            )
            .unwrap();
            assert_eq!(
                page.rows
                    .into_iter()
                    .map(|row| row.name)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        for (software, name) in [
            ("a", "zeta"),
            ("a", "zeta-shadow"),
            ("a", "child"),
            ("b", "Beta"),
            ("c", "missing"),
            ("d", "missing"),
            ("d", "unknown"),
        ] {
            conn.execute(
                "INSERT INTO candidate SELECT snapshot,id,?1,?1 FROM directory WHERE name=?2",
                params![software, name],
            )
            .unwrap();
        }
        let totals = summary(&conn, id, true).unwrap();
        assert_eq!(totals.groups[0], ("a".into(), "a".into(), 3));
        assert_eq!(
            totals.group_bytes,
            [
                ("a".into(), "a".into(), 3, Some("40".into())),
                ("b".into(), "b".into(), 1, Some("20".into())),
                ("d".into(), "d".into(), 1, None),
                ("shared:review".into(), "归属待核对".into(), 1, None),
            ]
        );
    }
    #[test]
    fn nested_products_and_tied_candidates_share_one_byte_budget() {
        let (_home, mut db, id) = populate(
            "nested-ownership",
            &[
                (r"C:\Suite", Some(100)),
                (r"C:\Suite\App", Some(70)),
                (r"C:\Suite\App\Data", Some(20)),
                (r"C:\Suite\App\Shared", Some(10)),
                (r"C:\Suite\AppExtra", Some(5)),
                (r"C:\Users", Some(800)),
            ],
        );
        let info = finish(&mut db, id, "complete").unwrap();
        for (owner, leaf) in [
            ("A", "Suite"),
            ("B", "App"),
            ("A", "Data"),
            ("A", "Shared"),
            ("B", "Shared"),
            ("C", "AppExtra"),
            ("rule:win-users-root", "Users"),
        ] {
            db.execute("INSERT OR IGNORE INTO candidate SELECT snapshot,id,?1,?1 FROM directory WHERE name=?2",params![owner,leaf]).unwrap();
        }
        let summary = summary(&db, id, true).unwrap();
        assert_eq!(summary.group_bytes.len(), 4);
        for (key, expected, count) in [
            ("A", 45, 2),
            ("B", 40, 1),
            ("C", 5, 1),
            ("shared:review", 10, 1),
        ] {
            let group = summary.group_bytes.iter().find(|g| g.0 == key).unwrap();
            assert_eq!(group.3, Some(expected.to_string()));
            assert_eq!(group.2, count);
            let view = View {
                mode: Mode::All,
                software: Some(key.into()),
                ..Default::default()
            };
            assert_eq!(
                page(&db, id, info.revision, view, None, 20)
                    .unwrap()
                    .rows
                    .len(),
                count as usize
            );
        }
    }

    #[test]
    fn vendor_paths_use_product_boundaries_in_both_summary_and_pages() {
        let (_home, mut conn, id) = populate(
            "vendor-paths",
            &[
                (r"C:\Blackmagic Design", Some(500)),
                (r"C:\Blackmagic Design\DaVinci Resolve", Some(100)),
                (r"C:\Blackmagic Design\DaVinci Resolve Welcome", Some(400)),
            ],
        );
        let info = finish(&mut conn, id, "complete").unwrap();
        conn.execute("INSERT INTO candidate SELECT snapshot,id,'path:blackmagicdesign','Blackmagic Design' FROM directory",[]).unwrap();
        let totals = summary(&conn, id, true).unwrap();
        let product = "app:blackmagic.resolve".to_owned();
        assert_eq!(
            totals.group_bytes,
            [(
                product.clone(),
                "DaVinci Resolve".into(),
                1,
                Some("100".into())
            )]
        );
        assert_eq!(totals.path_only, std::slice::from_ref(&product));
        let view = View {
            mode: Mode::All,
            software: Some(product),
            ..Default::default()
        };
        assert_eq!(
            page(&conn, id, info.revision, view, None, 20)
                .unwrap()
                .rows
                .len(),
            1
        );
    }

    #[test]
    fn legacy_owners_share_one_filter_and_do_not_double_count() {
        let (_home, mut conn, id) = populate(
            "owner-alias",
            &[
                (r"C:\Editor", Some(100)),
                (r"C:\Editor\Cache", Some(30)),
                (r"C:\Extensions", Some(25)),
                (r"C:\local", Some(50)),
            ],
        );
        let info = finish(&mut conn, id, "complete").unwrap();
        for (source, label, directory) in [
            ("rule:vscode-data", "Visual Studio Code", "Editor"),
            (
                "uninstall:12",
                "Microsoft Visual Studio Code (User)",
                "Editor",
            ),
            ("rule:vscode-cache", "Visual Studio Code", "Cache"),
            ("custom:vscode", "VSCode", "Extensions"),
            ("path:local", "local", "local"),
        ] {
            conn.execute(
                "INSERT INTO candidate SELECT snapshot,id,?1,?2 FROM directory WHERE name=?3",
                params![source, label, directory],
            )
            .unwrap();
        }
        conn.execute("UPDATE directory SET purpose=CASE name WHEN 'Editor' THEN 'program' WHEN 'Cache' THEN 'cache' ELSE 'unknown' END", []).unwrap();
        let totals = summary(&conn, id, true).unwrap();
        let product = "app:microsoft.vscode".to_owned();
        assert_eq!(
            totals.group_bytes,
            [(
                product.clone(),
                "Visual Studio Code".into(),
                3,
                Some("125".into())
            )]
        );
        assert_eq!(
            totals.software_purposes[&product],
            [
                ("program".into(), 1, Some("70".into())),
                ("cache".into(), 1, Some("30".into())),
                ("unknown".into(), 1, Some("25".into())),
            ]
        );
        let view = View {
            mode: Mode::All,
            software: Some(product),
            ..Default::default()
        };
        assert_eq!(
            page(&conn, id, info.revision, view, None, 20)
                .unwrap()
                .rows
                .len(),
            3
        );
    }

    #[test]
    fn find_directory_validates_normalizes_and_detects_case_ambiguity() {
        let (_home, conn, id) = populate(
            "find-directory",
            &[
                (r"C:\Tools", Some(10)),
                (r"C:\App", Some(20)),
                (r"C:\app", Some(30)),
            ],
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\Tools").unwrap().path,
            r"C:\Tools"
        );
        assert_eq!(
            find_directory(&conn, id, " c:/tools/ ").unwrap().path,
            r"C:\Tools"
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\app").unwrap().path,
            r"C:\app"
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\APP").unwrap_err().code,
            "ambiguous_path"
        );
        for invalid in ["", "   ", r"\\\", &"x".repeat(32768)] {
            assert_eq!(
                find_directory(&conn, id, invalid).unwrap_err().code,
                "scope"
            );
        }
    }
}

fn classification_counts<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    id: i64,
    column: &str,
) -> Result<Vec<(T, u32)>> {
    let sql = format!(
        "SELECT {column},COUNT(*) FROM directory WHERE snapshot=?1 GROUP BY {column} ORDER BY {column}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let groups = stmt.query_map([id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
    })?;
    groups
        .map(|row| {
            let (tag, count) = row?;
            Ok((
                serde_json::from_value(serde_json::Value::String(tag))?,
                count,
            ))
        })
        .collect()
}

pub fn classification_summary(conn: &Connection, id: i64) -> Result<ClassificationSummary> {
    let info = snapshot(conn, id)?;
    let mut stmt = conn.prepare(
        "SELECT native,CASE WHEN size_state<>'partial' THEN bytes END FROM directory
         WHERE snapshot=?1 AND system_scope<>'system_core'
         AND junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
         AND deletability IN ('deletable','conditional_delete','official_tool_only')",
    )?;
    let rows = stmt
        .query_map([id], |row| {
            let native: Vec<u8> = row.get(0)?;
            Ok((decode(&native), row.get::<_, Option<u64>>(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    // Native ancestors still identify overlap when an intermediate directory is missing from the index.
    let mut excluded = HashSet::new();
    if !rows.is_empty() {
        let mut protected = conn.prepare(
            "SELECT native FROM directory WHERE snapshot=?1 AND deletability='do_not_delete'",
        )?;
        for native in protected.query_map([id], |row| row.get::<_, Vec<u8>>(0))? {
            for path in decode(&native?).ancestors().skip(1) {
                if rows.contains_key(path) {
                    excluded.insert(path.to_owned());
                }
            }
        }
    }
    let mut sum = 0_u128;
    let (mut count, mut missing) = (0, 0);
    for (path, bytes) in &rows {
        if excluded.contains(path)
            || path
                .ancestors()
                .skip(1)
                .any(|parent| rows.contains_key(parent) && !excluded.contains(parent))
        {
            continue;
        }
        count += 1;
        if let Some(bytes) = bytes {
            sum += u128::from(*bytes);
        } else {
            missing += 1;
        }
    }
    Ok(ClassificationSummary {
        snapshot: info,
        system_scope: classification_counts(conn, id, "system_scope")?,
        junk_class: classification_counts(conn, id, "junk_class")?,
        deletability: classification_counts(conn, id, "deletability")?,
        top_candidate_bytes: (count == 0 || missing < count).then(|| sum.to_string()),
        top_candidate_count: count,
        top_candidates_missing_size: missing,
    })
}
pub fn remove_snapshot(conn: &mut Connection, id: i64, revision: u32) -> Result<()> {
    // 允许在无法写入下一份快照时释放空间，不依赖采集成功后的自动淘汰。
    // 标注独立于快照保存，只级联移除本次采集的分析数据。
    let removed = conn.execute(
        "DELETE FROM snapshot WHERE id=?1 AND revision=?2 AND current=0 AND state<>'collecting'",
        params![id, revision],
    )?;
    if removed == 0 {
        return Err(Error::new(
            "snapshot_stale",
            "记录已变化或属于当前快照，请刷新后再选择历史记录",
        ));
    }
    // 删除已提交，压缩失败时空闲页仍可用于后续采集。
    let _ = reclaim_free_pages(conn);
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    Ok(())
}

pub fn clear(conn: &mut Connection) -> Result<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM snapshot WHERE state='collecting')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::new("job_busy", "采集中无法清除缓存"));
    }
    conn.execute("DELETE FROM snapshot", [])?;
    reclaim_free_pages(conn)?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    Ok(())
}

pub fn detail(mut node: Node) -> Detail {
    let (access, identity) = if node.info.current
        && node.info.volume_id != "fixture"
        && crate::service::verify_volume(&node.info).is_ok()
    {
        file_identity(&decode(&node.native))
    } else {
        ("unavailable", None)
    };
    let annotation = node.saved.take().map(|(mut saved, previous)| {
        if node.info.current
            && let Some(previous) = previous
        {
            saved.needs_confirmation |= identity.as_ref() != Some(&previous);
        }
        if !saved.needs_confirmation {
            let value = &saved.annotation;
            if !value.owner.is_empty()
                || value.purpose.is_some()
                || !value.note.is_empty()
                || value.ignored
            {
                node.directory.attribution.evidence.push(Evidence {
                    kind: "user".into(),
                    source: "本机标注".into(),
                    version: Some(saved.revision.to_string()),
                    observed: saved.observed,
                    explanation: value.note.clone(),
                    scope: node.directory.path.clone(),
                });
            }
        }
        saved
    });
    Detail {
        directory: node.directory,
        annotation,
        observed: node.info.finished.unwrap_or(node.info.started),
        access,
    }
}
pub fn file_identity(path: &Path) -> (&'static str, Option<Vec<u8>>) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(err) => {
            return (
                match err.kind() {
                    std::io::ErrorKind::PermissionDenied => "denied",
                    std::io::ErrorKind::NotFound => "not_found",
                    _ => "unavailable",
                },
                None,
            );
        }
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let result = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) };
    if result.is_err() || info.nFileIndexHigh == 0 && info.nFileIndexLow == 0 {
        return ("identity_unknown", None);
    }
    let identity = [
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime,
    ];
    (
        "accessible",
        Some(identity.into_iter().flat_map(u32::to_le_bytes).collect()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::software::Catalog;

    #[test]
    fn v2_migration_filters_classes_and_counts_non_overlapping_sizes() {
        let temp = TestDir::new("db-classification");
        let path = temp.0.join("cache.sqlite3");
        let mut conn = initialize(&path).unwrap();
        let catalog = Catalog::default();
        let rules = Rules::load(&catalog).unwrap();
        let root = "C:\\";
        let id = begin(&mut conn, root, SOURCE, true, false, None).unwrap();
        let paths = [
            (r"C:\Candidate", Some(100)),
            (r"C:\Candidate\missing\Nested", Some(40)),
            (r"C:\CandidateLike", Some(35)),
            (r"C:\UnknownSize", None),
            (r"C:\Excluded", Some(1000)),
            (r"C:\Excluded\protected", Some(800)),
            (r"C:\Excluded\Sibling", Some(25)),
            (r"C:\Windows\System32\Cache", Some(5)),
        ];
        let rows = paths
            .into_iter()
            .map(|(p, bytes)| NativeRow {
                path: p.into(),
                bytes,
                attributes: None,
                modified: None,
            })
            .collect();
        insert(
            &mut conn,
            id,
            prepare(root, rows, &rules, &[temp.0.as_path()]).unwrap(),
        )
        .unwrap();
        let info = finish(&mut conn, id, "complete").unwrap();
        let mut primary = page(&conn, id, info.revision, View::default(), None, 1).unwrap();
        let node_id = primary.rows.remove(0).id;
        let cursor = serde_json::to_value(primary.next.unwrap()).unwrap();
        assert!(cursor["view"].get("systemScope").is_none());
        conn.execute_batch("DROP INDEX directory_system_scope;
            DROP INDEX directory_junk_class;
            DROP INDEX directory_deletability;
            ALTER TABLE directory DROP COLUMN system_scope;
            ALTER TABLE directory DROP COLUMN junk_class;
            ALTER TABLE directory DROP COLUMN deletability;
            ALTER TABLE directory DROP COLUMN modified;
            DROP INDEX current_volume;
             DROP TABLE annotation_link;
             ALTER TABLE snapshot DROP COLUMN volume_id;
             ALTER TABLE snapshot DROP COLUMN missing_size_count;
            UPDATE explanation SET value=json_remove(value,'$.systemScope','$.junkClass','$.deletability',
                '$.riskLevel','$.softwareCategory','$.summary','$.impact','$.precondition');
            PRAGMA user_version=2;").unwrap();
        drop(conn);
        let mut conn = initialize(&path).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            6
        );
        assert_eq!(snapshot(&conn, id).unwrap().missing_size_count, 1);
        let migrated = classification_summary(&conn, id).unwrap();
        assert_eq!(migrated.junk_class, [(JunkClass::Unknown, 8)]);
        assert_eq!(
            node(&conn, id, node_id)
                .unwrap()
                .directory
                .attribution
                .classification
                .deletability,
            Deletability::Unknown
        );
        conn.execute_batch("UPDATE directory SET junk_class='rebuildable_cache',deletability='conditional_delete',system_scope='third_party'
            WHERE name NOT IN ('protected','Cache');
            UPDATE directory SET junk_class='core_data',deletability='do_not_delete',system_scope='system_core'
            WHERE name IN ('protected','Cache');").unwrap();
        let filtered = page(
            &conn,
            id,
            info.revision,
            View {
                mode: Mode::All,
                system_scope: Some(SystemScope::ThirdParty),
                junk_class: Some(JunkClass::RebuildableCache),
                deletability: Some(Deletability::ConditionalDelete),
                ..Default::default()
            },
            None,
            6,
        )
        .unwrap();
        assert_eq!(filtered.rows.len(), 6);
        assert!(
            !filtered
                .rows
                .iter()
                .any(|dir| dir.name == "protected" || dir.name == "Cache")
        );
        let summary = classification_summary(&conn, id).unwrap();
        assert_eq!(summary.top_candidate_bytes.as_deref(), Some("160"));
        assert_eq!(summary.top_candidate_count, 4);
        assert_eq!(summary.top_candidates_missing_size, 1);
        let system = page(
            &conn,
            id,
            info.revision,
            View {
                mode: Mode::All,
                system_only: true,
                ..Default::default()
            },
            None,
            10,
        )
        .unwrap();
        assert_eq!(system.rows.len(), 2);
        let junk = page(
            &conn,
            id,
            info.revision,
            View {
                mode: Mode::Junk,
                ..Default::default()
            },
            None,
            10,
        )
        .unwrap();
        assert_eq!(junk.rows.len(), 6);

        let fresh = begin(&mut conn, root, SOURCE, false, false, None).unwrap();
        let rows = vec![NativeRow {
            path: r"C:\Windows\System32".into(),
            bytes: None,
            attributes: None,
            modified: None,
        }];
        insert(
            &mut conn,
            fresh,
            prepare(root, rows, &rules, &[temp.0.as_path()]).unwrap(),
        )
        .unwrap();
        let info = finish(&mut conn, fresh, "complete").unwrap();
        let filtered = page(
            &conn,
            fresh,
            info.revision,
            View {
                mode: Mode::All,
                system_scope: Some(SystemScope::SystemCore),
                ..Default::default()
            },
            None,
            2,
        )
        .unwrap();
        let node_id = filtered.rows[0].id;
        let annotation = Annotation {
            note: "待清理".into(),
            owner: String::new(),
            purpose: Some(Purpose::Temporary),
            ignored: true,
        };
        save_annotation(&mut conn, fresh, node_id, 0, annotation, None).unwrap();
        let saved = node(&conn, fresh, node_id).unwrap();
        assert_eq!(
            saved.directory.attribution.classification.deletability,
            Deletability::DoNotDelete
        );
        assert_eq!(saved.directory.attribution.strategy, Strategy::Protected);
    }

    #[test]
    fn branch_links_late_parents_and_paginates_both_sorts() {
        let mut conn = initialize(Path::new(":memory:")).unwrap();
        let catalog = Catalog::default();
        let rules = Rules::load(&catalog).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let mut insert_batch = |rows: &[(&str, Option<i64>)]| {
            let rows = rows
                .iter()
                .map(|(path, bytes)| NativeRow {
                    path: PathBuf::from(path),
                    bytes: *bytes,
                    attributes: None,
                    modified: None,
                })
                .collect();
            insert(
                &mut conn,
                id,
                prepare("C:\\", rows, &rules, &[Path::new("E:\\test")]).unwrap(),
            )
            .unwrap();
        };
        insert_batch(&[("C:\\root\\Zebra", Some(10)), ("C:\\missing\\orphan", None)]);
        insert_batch(&[("C:\\root", Some(20)), ("C:\\root\\alpha", Some(10))]);
        insert_batch(&[("C:\\root\\Beta", None)]);
        let info = finish(&mut conn, id, "complete").unwrap();
        let root = page(&conn, id, info.revision, View::default(), None, 10).unwrap();
        assert_eq!(root.rows.len(), 2);
        assert_eq!(root.rows[0].path, r"C:\missing\orphan");
        assert!(root.rows[1].has_children);
        let parent_id = root.rows[1].id;
        for (sort, names) in [
            (Sort::Name, ["alpha", "Beta", "Zebra"]),
            (Sort::Largest, ["alpha", "Zebra", "Beta"]),
        ] {
            let view = View {
                parent: Some(parent_id),
                sort,
                ..Default::default()
            };
            let mut cursor = None;
            for name in names {
                let result = page(&conn, id, info.revision, view.clone(), cursor, 1).unwrap();
                assert_eq!(result.rows[0].name, name);
                assert_eq!(result.rows[0].parent_id, Some(parent_id));
                assert_eq!(result.rows[0].parent_bytes.as_deref(), Some("20"));
                cursor = result.next;
            }
            assert!(cursor.is_none());
        }
    }

    #[test]
    fn published_snapshot_isolation_survives_failed_import_and_restart() {
        let temporary = TestDir::new("db");
        let path = temporary.0.clone();
        let location = path.join("test.sqlite3");
        let mut conn = initialize(&location).unwrap();
        let catalog = Catalog::default();
        let rules = Rules::load(&catalog).unwrap();
        let rows = [("C:\\项目", Some(1024)), ("C:\\项目\\数据 📁", None)]
            .into_iter()
            .map(|(path, bytes)| NativeRow {
                path: path.into(),
                bytes,
                attributes: None,
                modified: None,
            })
            .collect();
        let a = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        insert(
            &mut conn,
            a,
            prepare("C:\\", rows, &rules, &[path.as_path()]).unwrap(),
        )
        .unwrap();
        let first = finish(&mut conn, a, "complete").unwrap();
        let page_a = page(
            &conn,
            a,
            first.revision,
            View {
                mode: Mode::All,
                ..Default::default()
            },
            None,
            1,
        )
        .unwrap();
        let node_id = page(&conn, a, first.revision, View::default(), None, 1)
            .unwrap()
            .rows[0]
            .id;
        let b = begin(&mut conn, "D:\\", "test", false, false, None).unwrap();
        assert_eq!(
            page(&conn, b, 0, View::default(), page_a.next, 1)
                .err()
                .unwrap()
                .code,
            "snapshot_stale"
        );
        assert_eq!(node(&conn, b, node_id).err().unwrap().code, "node_missing");
        let c = begin(&mut conn, "C:\\", "test", false, false, None).unwrap();
        finish(&mut conn, c, "cancelled").unwrap();
        let no_annotation = Annotation {
            note: "只读备注".into(),
            owner: String::new(),
            purpose: None,
            ignored: false,
        };
        save_annotation(&mut conn, a, node_id, 0, no_annotation.clone(), None).unwrap();
        assert_eq!(
            save_annotation(&mut conn, a, node_id, 0, no_annotation, None)
                .err()
                .unwrap()
                .code,
            "annotation_conflict"
        );
        conn.execute_batch(
            "ALTER TABLE directory ADD COLUMN display TEXT NOT NULL DEFAULT '';
             UPDATE directory SET parent=(SELECT native FROM directory p WHERE p.id=directory.parent_id) WHERE parent_id IS NOT NULL;
             DROP INDEX directory_system_scope;
             DROP INDEX directory_junk_class;
             DROP INDEX directory_deletability;
             ALTER TABLE directory DROP COLUMN system_scope;
             ALTER TABLE directory DROP COLUMN junk_class;
             ALTER TABLE directory DROP COLUMN deletability;
             ALTER TABLE directory DROP COLUMN modified;
             DROP INDEX directory_parent_size;
             DROP INDEX directory_parent_name;
             DROP INDEX directory_unlinked;
             ALTER TABLE directory DROP COLUMN parent_id;
             ALTER TABLE directory DROP COLUMN has_children;
             ALTER TABLE directory DROP COLUMN size_state;
             ALTER TABLE snapshot DROP COLUMN volume_total_bytes;
             ALTER TABLE snapshot DROP COLUMN volume_used_bytes;
             ALTER TABLE snapshot DROP COLUMN size_source;
             DROP INDEX current_volume;
             DROP TABLE annotation_link;
             ALTER TABLE snapshot DROP COLUMN volume_id;
             ALTER TABLE snapshot DROP COLUMN missing_size_count;
             UPDATE directory SET attribution=(SELECT value FROM explanation WHERE id=directory.attribution);
             DELETE FROM explanation;
             PRAGMA user_version=0;",
        )
        .unwrap();
        drop(conn);
        let mut conn = initialize(&location).unwrap();
        assert!(!snapshot(&conn, a).unwrap().current);
        assert!(snapshot(&conn, a).unwrap().volume_id.is_empty());
        assert_eq!(snapshot(&conn, b).unwrap().state, "interrupted");
        assert_eq!(snapshot(&conn, c).unwrap().state, "cancelled");
        let parent = node(&conn, a, node_id).unwrap();
        assert!(parent.saved.is_some());
        assert!(parent.directory.has_children);
        assert_eq!(parent.info.size_source, "everything_folder_index");
        assert_eq!(parent.directory.size_state, "indexed");
        let branch = page(
            &conn,
            a,
            parent.info.revision,
            View {
                parent: Some(node_id),
                ..Default::default()
            },
            None,
            1,
        )
        .unwrap();
        assert_eq!(branch.rows[0].parent_id, Some(node_id));
        assert_eq!(branch.rows[0].size_state, "not_indexed");
        clear(&mut conn).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "freelist_count", |r| r.get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM annotation", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
    }
}
