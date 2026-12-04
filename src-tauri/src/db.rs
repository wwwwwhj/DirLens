use crate::{
    model::*,
    rules::Rules,
    software::{decode, encode},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender},
};

const RETAIN_COMPLETE: u32 = 4;
pub const MAX_ROWS: u32 = 1_000_000;
const MAX_PAGE: u32 = 200;
const PAGE_BYTES: usize = 512 * 1024;
pub const SOURCE: &str = "Everything SDK2";
pub const COVERAGE: &str = "仅本次采集时默认实例索引可见的目录。排除项、未索引卷和采集期间的变化可能造成缺项。大小为索引递归逻辑大小，可能受硬链接等影响。";
const SNAPSHOT: &str =
    "id,scope,started,finished,source,state,count,revision,size_indexed,attributes_indexed,current";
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
    conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE; PRAGMA max_page_count=524288;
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
        CREATE INDEX IF NOT EXISTS directory_branch ON directory(snapshot,parent,name,id);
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
    Ok(conn)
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
) -> Result<i64> {
    conn.execute("INSERT INTO snapshot(scope,source,started,state,size_indexed,attributes_indexed) VALUES (?1,?2,?3,'collecting',?4,?5)", params![scope, source, now(), size, attrs])?;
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
    display: String,
    search: String,
    bytes: Option<i64>,
    attrs: Option<u32>,
    purpose: String,
    level: String,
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
            let display = row.path.to_string_lossy().into_owned();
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
                search: display.to_lowercase(),
                display,
                bytes: row.bytes,
                attrs: row.attributes,
                purpose: enum_tag(&explain.purpose)?,
                level: enum_tag(&explain.owner_level)?,
                explain: wire(&explain)?,
                candidates: explain.candidates,
            })
        })
        .collect()
}
pub fn insert(conn: &mut Connection, id: i64, rows: Vec<Prepared>) -> Result<u32> {
    let tx = conn.transaction()?;
    let mut added = 0;
    {
        let mut dir = tx.prepare_cached("INSERT INTO directory(snapshot,native,parent,name,display,search,bytes,attrs,purpose,owner_level,attribution) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(snapshot,native) DO NOTHING")?;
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
                row.display,
                row.search,
                row.bytes,
                row.attrs,
                row.purpose,
                row.level,
                evidence_id
            ])? == 0
            {
                continue;
            }
            let node = tx.last_insert_rowid();
            for item in row.candidates {
                candidate.execute(params![id, node, item.id, item.name])?;
            }
            added += 1;
        }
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
    tx.execute(
        "DELETE FROM snapshot WHERE id!=?1 AND state!='collecting' AND (id NOT IN (
        SELECT id FROM snapshot WHERE state='complete' ORDER BY current DESC, id DESC LIMIT ?2))",
        params![id, RETAIN_COMPLETE],
    )?;
    let info = snapshot(&tx, id)?;
    tx.commit()?;
    Ok(info)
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
fn display_limit(text: String) -> String {
    let mut chars = text.chars();
    let mut shortened: String = chars.by_ref().take(640).collect();
    if chars.next().is_some() {
        shortened.push('…');
    }
    shortened
}
fn read_dir(row: &Row<'_>, info: &Snapshot, detailed: bool) -> Result<Directory> {
    let bytes = row.get::<_, Option<i64>>(3)?.map(|n| n.to_string());
    let size_state = if bytes.is_some() {
        "indexed"
    } else if info.size_indexed {
        "unavailable"
    } else {
        "not_indexed"
    };
    let mut attribution: Attribution = parse(row.get(5)?)?;
    if !detailed {
        attribution.evidence.clear();
        attribution.candidates.truncate(3);
        for candidate in &mut attribution.candidates {
            candidate.name = display_limit(std::mem::take(&mut candidate.name));
        }
    }
    let display = |text: String| if detailed { text } else { display_limit(text) };
    Ok(Directory {
        id: row.get(0)?,
        name: display(row.get(1)?),
        path: display(row.get(2)?),
        bytes,
        size_state,
        attributes: row.get(4)?,
        attribution,
        has_children: row.get(6)?,
    })
}
const FIELDS: &str = "d.id,d.name,d.display,d.bytes,d.attrs,(SELECT value FROM explanation e WHERE e.id=d.attribution AND e.snapshot=d.snapshot),EXISTS(SELECT 1 FROM directory c WHERE c.snapshot=d.snapshot AND c.parent=d.native)";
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
    let parent = match view.parent {
        Some(node) => Some(native(conn, id, node)?),
        None if view.mode == Mode::Branch => Some(vec![]),
        None => None,
    };
    let search = view.search.trim().to_lowercase();
    let purpose = view.purpose.map(|p| enum_tag(&p)).transpose()?;
    let mut sql = format!("SELECT {FIELDS} FROM directory d WHERE d.snapshot=:id");
    let mut args: Vec<(&str, &dyn rusqlite::ToSql)> = vec![(":id", &id)];
    if let Some(parent) = &parent {
        sql.push_str(" AND d.parent=:parent");
        args.push((":parent", parent));
    }
    if !search.is_empty() {
        sql.push_str(" AND instr(d.search,:search)>0");
        args.push((":search", &search));
    }
    if let Some(purpose) = &purpose {
        sql.push_str(" AND d.purpose=:purpose");
        args.push((":purpose", purpose));
    }
    if let Some(software) = &view.software {
        sql.push_str(
            " AND d.id IN (SELECT node FROM candidate WHERE snapshot=:id AND software=:software)",
        );
        args.push((":software", software));
    }
    if view.mode == Mode::Unexplained {
        sql.push_str(" AND (d.purpose='unknown' OR d.owner_level IN ('unknown','conflicting')) AND NOT EXISTS(SELECT 1 FROM annotation a WHERE a.scope=:scope AND a.snapshot=d.snapshot AND a.native=d.native AND json_extract(a.value,'$.ignored')=1)");
        args.push((":scope", &info.scope));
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
        let dir = read_dir(row, &info, false)?;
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
        &info,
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
pub fn clear(conn: &mut Connection) -> Result<()> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM snapshot WHERE state='collecting')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::new("job_busy", "采集中无法清除缓存"));
    }
    conn.execute("DELETE FROM snapshot", [])?;
    conn.execute_batch("PRAGMA incremental_vacuum")?;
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
    fn published_snapshot_isolation_survives_failed_import_and_restart() {
        let path = std::env::temp_dir().join(format!(
            "directory-cache-test-{}-{}",
            std::process::id(),
            now()
        ));
        fs::create_dir(&path).unwrap();
        let location = path.join("test.sqlite3");
        let mut conn = initialize(&location).unwrap();
        let catalog = Catalog::default();
        let rules = Rules::load(&catalog).unwrap();
        let rows = ["C:\\项目", "C:\\项目\\数据 📁"]
            .into_iter()
            .map(|path| NativeRow {
                path: path.into(),
                bytes: None,
                attributes: None,
            })
            .collect();
        let a = begin(&mut conn, "C:\\", "test", false, false).unwrap();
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
        let node_id = page_a.rows[0].id;
        let b = begin(&mut conn, "D:\\", "test", false, false).unwrap();
        assert_eq!(
            page(&conn, b, 0, View::default(), page_a.next, 1)
                .err()
                .unwrap()
                .code,
            "snapshot_stale"
        );
        assert_eq!(node(&conn, b, node_id).err().unwrap().code, "node_missing");
        let c = begin(&mut conn, "C:\\", "test", false, false).unwrap();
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
            "UPDATE directory SET attribution=(SELECT value FROM explanation WHERE id=directory.attribution);
             DELETE FROM explanation;
             PRAGMA user_version=0;",
        )
        .unwrap();
        drop(conn);
        let mut conn = initialize(&location).unwrap();
        assert!(snapshot(&conn, a).unwrap().current);
        assert_eq!(snapshot(&conn, b).unwrap().state, "interrupted");
        assert_eq!(snapshot(&conn, c).unwrap().state, "cancelled");
        assert!(node(&conn, a, node_id).unwrap().saved.is_some());
        clear(&mut conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM annotation", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
        drop(conn);
        fs::remove_file(location).unwrap();
        fs::remove_dir(path).unwrap();
    }
}
