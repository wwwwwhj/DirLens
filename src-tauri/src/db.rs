use crate::{
    model::*,
    rules::Rules,
    software::{decode, encode},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender},
};

const RETAIN_COMPLETE: u32 = 3;
pub const MAX_ROWS: u32 = 1_000_000;
const MAX_PAGE: u32 = 200;
const PAGE_BYTES: usize = 512 * 1024;
pub const SOURCE: &str = "Everything SDK2";
pub const COVERAGE: &str = "仅本次采集时默认实例索引可见的目录。排除项、未索引卷和采集期间的变化可能造成缺项。大小为索引递归逻辑大小，可能受硬链接等影响。";
const SNAPSHOT: &str = "id,scope,started,finished,source,state,count,revision,size_indexed,attributes_indexed,current,volume_total_bytes,volume_used_bytes,size_source";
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
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Box::new(move |conn| {
                let _ = tx.send(work(conn));
            }))
            .map_err(|_| Error::new("database_busy", "缓存队列已满，请稍后重试"))?;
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
        CREATE UNIQUE INDEX IF NOT EXISTS current_scope ON snapshot(scope) WHERE current=1;
        CREATE TABLE IF NOT EXISTS explanation(id INTEGER PRIMARY KEY, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            value TEXT NOT NULL, UNIQUE(snapshot,value));
        CREATE TABLE IF NOT EXISTS directory(id INTEGER PRIMARY KEY AUTOINCREMENT, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            native BLOB NOT NULL, parent BLOB NOT NULL, name TEXT NOT NULL, display TEXT NOT NULL, search TEXT NOT NULL,
            bytes INTEGER, attrs INTEGER, purpose TEXT NOT NULL, owner_level TEXT NOT NULL, attribution INTEGER NOT NULL,
            UNIQUE(snapshot,native));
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
    Ok(conn)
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
        "SELECT {SNAPSHOT} FROM snapshot WHERE scope=?1 ORDER BY id DESC LIMIT 8"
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
    conn.execute("INSERT INTO snapshot(scope,source,started,state,size_indexed,attributes_indexed,volume_total_bytes,volume_used_bytes,size_source)
        VALUES (?1,?2,?3,'collecting',?4,?5,?6,?7,CASE WHEN ?4 THEN 'everything_folder_index' ELSE 'none' END)",
        params![scope, source, now(), size, attrs, volume.and_then(|v| v.total_bytes.as_deref()), volume.and_then(|v| v.used_bytes.as_deref())])?;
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
    rules: &Rules<'_>,
    own_folder: &Path,
) -> Result<Vec<Prepared>> {
    rows.into_iter()
        .filter(|r| {
            in_scope(scope, &r.path)
                && r.path.file_name().is_some()
                && r.path.parent().is_some()
                && !crate::software::path_matches(&r.path, own_folder, true)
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
    let mut first = None;
    {
        let mut dir = tx.prepare_cached("INSERT INTO directory(snapshot,native,parent,name,search,bytes,attrs,purpose,owner_level,attribution,size_state,parent_id,system_scope,junk_class,deletability)
            SELECT ?1,?2,CASE WHEN p.id IS NULL THEN ?3 ELSE X'' END,?4,?5,?6,?7,?8,?9,?10,
                CASE WHEN ?6 IS NULL THEN 'not_indexed' ELSE 'indexed' END,p.id,?11,?12,?13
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
            ])? == 0
            {
                continue;
            }
            let node = tx.last_insert_rowid();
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
        "UPDATE snapshot SET count=count+?2,revision=revision+1 WHERE id=?1 AND state='collecting'",
        params![id, added],
    )?;
    if updated != 1 {
        return Err(Error::new("snapshot_stale", "采集代次已切换"));
    }
    tx.commit()?;
    Ok(added)
}
pub fn finish(conn: &mut Connection, id: i64, state: &'static str) -> Result<Snapshot> {
    let tx = conn.transaction()?;
    let info = snapshot(&tx, id)?;
    let complete = state == "complete";
    if complete {
        tx.execute(
            "UPDATE snapshot SET current=0 WHERE scope=?1 AND current=1",
            [&info.scope],
        )?;
    }
    tx.execute("UPDATE snapshot SET state=?2,finished=?3,revision=revision+1,current=?4 WHERE id=?1 AND state='collecting'", params![id,state,now(),complete])?;
    let removed = tx.execute(
        "DELETE FROM snapshot WHERE id!=?1 AND state!='collecting' AND (id NOT IN (
        SELECT id FROM snapshot WHERE state='complete' ORDER BY current DESC, id DESC LIMIT ?2))",
        params![id, RETAIN_COMPLETE],
    )?;
    let info = snapshot(&tx, id)?;
    tx.commit()?;
    if removed > 0 {
        let _ = reclaim_free_pages(conn);
    }
    // The snapshot is already committed. A checkpoint can be retried without republishing it.
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    Ok(info)
}

pub type RollupSizes = HashMap<PathBuf, (i64, Option<i64>)>;

pub fn rollup_targets(conn: &Connection, id: i64) -> Result<RollupSizes> {
    let mut stmt = conn.prepare("SELECT native,id FROM directory WHERE snapshot=?1")?;
    Ok(stmt
        .query_map([id], |row| {
            let native: Vec<u8> = row.get(0)?;
            Ok((decode(&native), (row.get(1)?, Some(0))))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn publish_rollup(
    conn: &mut Connection,
    id: i64,
    revision: u32,
    sizes: RollupSizes,
) -> Result<()> {
    let mut sizes: Vec<_> = sizes.into_values().collect();
    // Row ID order keeps writes local on the directory b-tree.
    sizes.sort_unstable_by_key(|&(node, _)| node);
    let tx = conn.transaction()?;
    if tx.execute("UPDATE snapshot SET size_indexed=1,size_source='everything_file_rollup',revision=revision+1
        WHERE id=?1 AND revision=?2 AND state='complete' AND size_source<>'everything_folder_index'",
        params![id, revision])? != 1
    {
        return Err(Error::new("snapshot_stale", "快照在汇总期间已变化"));
    }
    {
        let mut update = tx.prepare_cached("UPDATE directory SET bytes=?2,size_state=CASE WHEN ?2 IS NULL THEN 'not_indexed' ELSE 'rolled_up' END
            WHERE id=?1 AND snapshot=?3 AND (bytes IS NOT ?2 OR size_state='indexed')")?;
        for (node, bytes) in sizes {
            update.execute(params![node, bytes, id])?;
        }
    }
    tx.commit()?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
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
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Branch,
    All,
    Unexplained,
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
pub fn directory_path(conn: &Connection, id: i64, node: Option<i64>) -> Result<PathBuf> {
    let scope = checked_scope(&snapshot(conn, id)?.scope)?;
    let path = match node {
        Some(node) => decode(&native(conn, id, node)?),
        None => PathBuf::from(&scope),
    };
    if !in_scope(&scope, &path) {
        return Err(Error::new("scope", "目录路径超出快照范围"));
    }
    Ok(path)
}
fn display_limit(text: String) -> String {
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
        _ => "not_indexed",
    };
    let mut attribution: Attribution = parse(row.get(5)?)?;
    if attribution.classification.summary.is_empty() {
        attribution.classification.summary =
            "此快照尚无结构化分类，请重新采集以应用当前规则。".into();
        attribution.classification.impact = "删除影响待评估。".into();
        attribution.classification.risk_level = RiskLevel::Medium;
    }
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
        id: row.get(0)?,
        parent_id: row.get(7)?,
        parent_bytes: row.get::<_, Option<i64>>(9)?.map(|value| value.to_string()),
        name: display(row.get(1)?),
        path: display(decode(&native).to_string_lossy().into_owned()),
        bytes,
        size_state,
        attributes: row.get(4)?,
        attribution,
        has_children: row.get(6)?,
    })
}
const FIELDS: &str = "d.id,d.name,d.native,d.bytes,d.attrs,(SELECT value FROM explanation e WHERE e.id=d.attribution AND e.snapshot=d.snapshot),d.has_children,d.parent_id,d.size_state,
    (SELECT p.bytes FROM directory p WHERE p.id=d.parent_id AND p.snapshot=d.snapshot)";
pub fn page(
    conn: &Connection,
    id: i64,
    revision: u32,
    view: View,
    cursor: Option<Cursor>,
    limit: u32,
) -> Result<Page> {
    if limit == 0
        || limit > MAX_PAGE
        || view.search.encode_utf16().count() > 256
        || view.software.as_ref().is_some_and(|s| s.len() > 1024)
    {
        return Err(Error::new(
            "limits",
            "分页最多 200 条，搜索最多 256 个 UTF-16 单元",
        ));
    }
    let info = snapshot(conn, id)?;
    if info.revision != revision
        || cursor.as_ref().is_some_and(|c| {
            c.snapshot_id != id || c.revision != revision || c.view != view || c.offset > MAX_ROWS
        })
    {
        return Err(Error::new(
            "snapshot_stale",
            "快照代次、筛选或排序已变化，请从第一页读取",
        ));
    }
    let offset = cursor.map_or(0, |c| c.offset);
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
    let index = if view.parent.is_some() || view.mode == Mode::Branch {
        match view.sort {
            Sort::Name => " INDEXED BY directory_parent_name",
            Sort::Largest => " INDEXED BY directory_parent_size",
        }
    } else {
        ""
    };
    let mut sql = format!("SELECT {FIELDS} FROM directory d{index} WHERE d.snapshot=:id");
    let mut args: Vec<(&str, &dyn rusqlite::ToSql)> = vec![(":id", &id)];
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
        args.push((":parent", parent));
    } else if view.mode == Mode::Branch {
        sql.push_str(" AND d.parent_id IS NULL AND d.parent=X''");
    }
    if !search.is_empty() {
        sql.push_str(" AND instr(d.search,:search)>0");
        args.push((":search", &search));
    }
    if let Some(purpose) = &purpose {
        sql.push_str(" AND d.purpose=:purpose");
        args.push((":purpose", purpose));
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
            args.push((parameter, value));
        }
    }
    if let Some(software) = &view.software {
        sql.push_str(
            " AND d.id IN (SELECT node FROM candidate WHERE snapshot=:id AND software=:software)",
        );
        args.push((":software", software));
    }
    if view.mode == Mode::Unexplained {
        sql.push_str(" AND (d.owner_level='conflicting' OR (d.purpose='unknown' AND d.owner_level='unknown' AND d.system_scope='unknown' AND d.junk_class='unknown')) AND NOT EXISTS(SELECT 1 FROM annotation a WHERE a.scope=:scope AND a.snapshot=d.snapshot AND a.native=d.native AND json_extract(a.value,'$.ignored')=1)");
        args.push((":scope", &info.scope));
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
        sql.push_str(" AND d.bytes IS NULL");
    }
    sql.push_str(match view.sort {
        Sort::Name => " ORDER BY d.name COLLATE NOCASE,d.id",
        Sort::Largest => " ORDER BY d.bytes DESC,d.id",
    });
    sql.push_str(" LIMIT :limit OFFSET :offset");
    let lookahead = limit + 1;
    args.extend([
        (":limit", &lookahead as &dyn rusqlite::ToSql),
        (":offset", &offset),
    ]);
    let mut stmt = conn.prepare(&sql)?;
    let mut result = stmt.query(&*args)?;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    while let Some(row) = result.next()? {
        let dir = read_dir(row, false)?;
        bytes += wire(&dir)?.len();
        if items.len() >= limit as usize || bytes > PAGE_BYTES {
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

pub struct Node {
    pub info: Snapshot,
    pub directory: Directory,
    pub native: Vec<u8>,
    pub saved: Option<(SavedAnnotation, Option<Vec<u8>>)>,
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
    let saved = conn.query_row("SELECT snapshot,revision,observed,value,identity FROM annotation WHERE scope=?1 AND native=?2", params![info.scope,native], |row| {
        Ok((row.get::<_,i64>(0)?, row.get::<_,u32>(1)?, row.get::<_,u64>(2)?, row.get::<_,String>(3)?, row.get::<_,Option<Vec<u8>>>(4)?))
    }).optional()?;
    let saved = saved
        .map(
            |(snapshot, revision, observed, text, identity)| -> Result<_> {
                Ok((
                    SavedAnnotation {
                        annotation: parse(text)?,
                        revision,
                        observed,
                        needs_confirmation: snapshot != id,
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
pub fn save_annotation(
    conn: &mut Connection,
    id: i64,
    node_id: i64,
    expected: u32,
    annotation: Annotation,
    identity: Option<Vec<u8>>,
) -> Result<SavedAnnotation> {
    let node = node(conn, id, node_id)?;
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
    let tx = conn.transaction()?;
    tx.execute("INSERT INTO annotation(scope,native,snapshot,revision,observed,value,identity) VALUES (?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT(scope,native) DO UPDATE SET snapshot=excluded.snapshot,revision=excluded.revision,observed=excluded.observed,value=excluded.value,identity=excluded.identity",
        params![node.info.scope,node.native,id,revision,observed,wire(&annotation)?,identity])?;
    tx.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])?;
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
pub struct Summary {
    pub snapshot: Snapshot,
    pub groups: Vec<(String, String, u32)>,
    pub coverage: &'static str,
}
pub fn summary(conn: &Connection, id: i64, software: bool) -> Result<Summary> {
    let info = snapshot(conn, id)?;
    let sql = if software {
        "SELECT software,MIN(name),COUNT(*) FROM candidate WHERE snapshot=?1 GROUP BY software ORDER BY COUNT(*) DESC,MIN(name),software LIMIT 500"
    } else {
        "SELECT purpose,purpose,COUNT(*) FROM directory WHERE snapshot=?1 GROUP BY purpose ORDER BY COUNT(*) DESC,purpose"
    };
    let mut stmt = conn.prepare(sql)?;
    let groups = stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Summary {
        snapshot: info,
        groups,
        coverage: COVERAGE,
    })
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
        "SELECT native,bytes FROM directory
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
    let (access, identity) = file_identity(&decode(&node.native));
    let annotation = node.saved.take().map(|(mut saved, previous)| {
        if let Some(previous) = previous {
            saved.needs_confirmation = identity.as_ref() != Some(&previous);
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
        cleanup_policy: None,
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
            })
            .collect();
        insert(&mut conn, id, prepare(root, rows, &rules, &temp.0).unwrap()).unwrap();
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
            UPDATE explanation SET value=json_remove(value,'$.systemScope','$.junkClass','$.deletability',
                '$.riskLevel','$.softwareCategory','$.summary','$.impact','$.precondition');
            PRAGMA user_version=2;").unwrap();
        drop(conn);
        let mut conn = initialize(&path).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            3
        );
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
        }];
        insert(
            &mut conn,
            fresh,
            prepare(root, rows, &rules, &temp.0).unwrap(),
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
                })
                .collect();
            insert(
                &mut conn,
                id,
                prepare("C:\\", rows, &rules, Path::new("E:\\test")).unwrap(),
            )
            .unwrap();
        };
        insert_batch(&[("C:\\root\\Zebra", Some(10)), ("C:\\missing\\orphan", None)]);
        insert_batch(&[("C:\\root", Some(20)), ("C:\\root\\alpha", Some(10))]);
        insert_batch(&[("C:\\root\\Beta", None)]);
        let info = finish(&mut conn, id, "complete").unwrap();
        let root = page(&conn, id, info.revision, View::default(), None, 10).unwrap();
        assert_eq!(root.rows.len(), 1);
        assert!(root.rows[0].has_children);
        let parent_id = root.rows[0].id;
        for (sort, names) in [
            (Sort::Name, ["alpha", "Beta", "Zebra"]),
            (Sort::Largest, ["Zebra", "alpha", "Beta"]),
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
            })
            .collect();
        let a = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        insert(&mut conn, a, prepare("C:\\", rows, &rules, &path).unwrap()).unwrap();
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
             DROP INDEX directory_parent_size;
             DROP INDEX directory_parent_name;
             DROP INDEX directory_unlinked;
             ALTER TABLE directory DROP COLUMN parent_id;
             ALTER TABLE directory DROP COLUMN has_children;
             ALTER TABLE directory DROP COLUMN size_state;
             ALTER TABLE snapshot DROP COLUMN volume_total_bytes;
             ALTER TABLE snapshot DROP COLUMN volume_used_bytes;
             ALTER TABLE snapshot DROP COLUMN size_source;
             UPDATE directory SET attribution=(SELECT value FROM explanation WHERE id=directory.attribution);
             DELETE FROM explanation;
             PRAGMA user_version=0;",
        )
        .unwrap();
        drop(conn);
        let mut conn = initialize(&location).unwrap();
        assert!(snapshot(&conn, a).unwrap().current);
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
