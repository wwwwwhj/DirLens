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
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
};

mod capture;
mod cleanup;
pub(crate) mod derived;
pub use cleanup::{CleanupMode, CleanupScan, cleanup_candidates, preview};
pub(crate) use cleanup::{hits, scan_diskacc, stream};
pub(crate) use cleanup::{CleanupInputs, cleanup_inputs, cleanup_with_hints};
pub mod duplicates;
pub(crate) mod files;
mod refresh;
mod search_blocks;
pub(crate) use capture::Capture;
pub use refresh::{DirectoryUpdate, directory_updates};
pub(crate) use refresh::refresh_directory;

pub const MAX_ROWS: u32 = 1_000_000;
const NEW_PAGE_BYTES: u32 = 16 * 1024;
const MAX_DB_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const CHECKPOINT_BYTES: u32 = 32 * 1024 * 1024;
const MAX_PAGE: u32 = 200;
const SEARCH_WINDOW: u32 = 1024;
const PAGE_BYTES: usize = 512 * 1024;
const CLASS_CACHE_KIND: &str = "class_summary";
const CLASS_TOTALS_CACHE_KIND: &str = "class_totals";
const CLASS_CACHE_VER: u32 = 1;
const SOFTWARE_CACHE_KIND: &str = "software_summary";
const SOFTWARE_CACHE_VER: u32 = 1;
const PROJECT_CACHE_KIND: &str = "project_summary";
const PROJECT_CACHE_VER: u32 = 1;
const INSIGHT_CACHE_KIND: &str = "insight_summary";
const INSIGHT_CACHE_VER: u32 = 1;
pub const SOURCE: &str = "Everything SDK2";

// 仅验收时写数字，既不保存用户路径，也不在生产环境累积逐页样本。
pub fn metric(key: &'static str, value: u64) {
    use std::{
        io::Write,
        sync::{Mutex, OnceLock},
    };
    static OUT: OnceLock<Option<Mutex<fs::File>>> = OnceLock::new();
    if let Some(out) = OUT.get_or_init(|| {
        let home = PathBuf::from(std::env::var_os("DIR_LENS_ACCEPTANCE_DIR")?);
        if !home.is_absolute() {
            return None;
        }
        fs::File::create_new(home.join("performance.tsv"))
            .or_else(|_| fs::File::create_new(home.join("performance-restart.tsv")))
            .ok()
            .map(Mutex::new)
    }) && let Ok(mut file) = out.lock()
    {
        let _ = writeln!(file, "{}\t{key}\t{value}", now());
    }
}

pub(crate) fn elapsed(key: &'static str, start: std::time::Instant) {
    metric(key, start.elapsed().as_micros() as u64);
}

// 仅在桌面验收环境记录进程累计量，重叠任务共用计数，不能将各段相加。日志不含路径。
pub(crate) fn phase(stage: &'static str) {
    use std::{
        io::Write,
        sync::{Mutex, OnceLock},
    };
    static OUT: OnceLock<Option<Mutex<fs::File>>> = OnceLock::new();
    let Some(out) = OUT.get_or_init(|| {
        let home = PathBuf::from(std::env::var_os("DIR_LENS_ACCEPTANCE_DIR")?);
        if !home.is_absolute() {
            return None;
        }
        fs::File::create_new(home.join("capture-metrics.tsv"))
            .ok()
            .map(Mutex::new)
    }) else {
        return;
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessIoCounters(process: isize, counters: *mut u64) -> i32;
    }
    let mut values = [0u64; 6];
    // SAFETY: IO_COUNTERS consists of six consecutive ULONGLONG fields, filled synchronously.
    if let Ok(mut f) = out.lock()
        && unsafe { GetProcessIoCounters(GetCurrentProcess(), values.as_mut_ptr()) } != 0
    {
        let _ = writeln!(f, "{}\t{stage}\t{}\t{}", now(), values[3], values[4]);
    }
}
pub const COVERAGE: &str = "仅本次采集时默认实例索引可见的目录。排除项、未索引卷和采集期间的变化可能造成缺项。大小为索引递归逻辑大小，可能受硬链接等影响。";
const SNAPSHOT: &str = "id,scope,started,finished,source,state,count,revision,size_indexed,attributes_indexed,current,volume_total_bytes,volume_used_bytes,size_source,missing_size_count,volume_id";
type Work = Box<dyn FnOnce(&mut Connection) + Send>;
pub(crate) struct Pending<T>(mpsc::Receiver<Result<T>>);

impl<T> Pending<T> {
    pub(crate) fn wait(self) -> Result<T> {
        self.0
            .recv()
            .map_err(|_| Error::new("database", "数据库线程已退出"))?
    }
}

#[derive(Clone)]
pub struct Db {
    tx: SyncSender<Work>,
    search: std::sync::Arc<search_blocks::Worker>,
    interactive: Arc<std::sync::Mutex<Option<search_blocks::Position>>>,
    pub home: PathBuf,
}
impl Db {
    pub fn open(home: PathBuf) -> Result<Self> {
        Self::open_store(home, true)
    }

    pub(crate) fn open_cleanup(home: PathBuf) -> Result<Self> {
        Self::open_store(home, false)
    }

    fn open_store(home: PathBuf, index_search: bool) -> Result<Self> {
        fs::create_dir_all(&home)?;
        let db = home.join("inventory.sqlite3");
        if db.try_exists()? && crate::storage::is_reparse_point(&db)? {
            return Err(Error::new("storage_path", "快照数据库不能是重解析点"));
        }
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
        let search = search_blocks::Worker::start(home.join("inventory.sqlite3"));
        let db = Self {
            tx,
            search,
            home,
            interactive: Default::default(),
        };
        if index_search {
            db.refresh_search();
        }
        Ok(db)
    }
    pub(crate) fn refresh_search(&self) -> mpsc::Receiver<()> {
        self.search.request()
    }
    pub fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.dispatch(work, false)?.wait()
    }

    // 仅文本搜索使用一条临时只读连接，避免被增长、分类等长查询阻塞。
    // 软件筛选仍复用原连接的归属临时表。每次只允许一个额外读者，读完立即归还页缓存。
    pub fn directory_page(
        &self,
        id: i64,
        revision: u32,
        view: View,
        cursor: Option<Cursor>,
        limit: u32,
    ) -> Result<Page> {
        if view.search.trim().is_empty() || view.software.is_some() {
            return self.read(move |c| page(c, id, revision, view, cursor, limit));
        }
        let queued = std::time::Instant::now();
        let mut position = self.interactive.lock().unwrap_or_else(|e| e.into_inner());
        elapsed("search_queue_us", queued);
        let start = std::time::Instant::now();
        let mut conn = Connection::open_with_flags(
            self.home.join("inventory.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        conn.execute_batch("PRAGMA busy_timeout=1000; PRAGMA temp_store=FILE; PRAGMA cache_size=-1024; PRAGMA temp.cache_size=-480")?;
        let tx = conn.transaction()?;
        elapsed("search_open_us", start);
        let result = page_from(&tx, id, revision, view, cursor, limit, &mut position)?;
        tx.commit()?;
        elapsed("search_sql_us", start);
        Ok(result)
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
        self.dispatch(work, true)?.wait()
    }

    pub(crate) fn queue_insert(&self, snapshot: i64, rows: Vec<Prepared>) -> Result<Pending<u32>> {
        self.dispatch(move |conn| insert(conn, snapshot, rows), true)
    }

    fn dispatch<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        wait: bool,
    ) -> Result<Pending<T>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let task: Work = Box::new(move |conn| {
            let result = work(conn);
            // 事务结束后再释放 ATTACH。否则历史读取会长期占用文件和页缓存。
            let cleanup = files::release(conn);
            let _ = tx.send(result.and_then(|value| cleanup.map(|()| value)));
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
        Ok(Pending(rx))
    }
}
pub(crate) fn supported_version(conn: &Connection) -> Result<u32> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 11 {
        return Err(Error::new(
            "database_version",
            format!("数据库版本过新 (v{version})，请使用更新版本的 DirLens"),
        ));
    }
    Ok(version)
}

fn prepare_owner_tables(conn: &Connection) -> Result<()> {
    // 软件归属和路径排序可能涉及整卷。限制临时页缓存，允许大排序溢写，避免峰值随路径总长增长。
    conn.execute_batch("PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-8192;")?;
    // 旧快照继续读逐目录关联。新快照把同一解释的候选只存一次，读取时还原节点。
    conn.execute_batch(
        "CREATE TEMP TABLE class_totals(slot INTEGER PRIMARY KEY, name TEXT NOT NULL, count INTEGER, bytes TEXT, missing INTEGER);
         CREATE TEMP TABLE evidence_nodes(evidence INTEGER,node INTEGER,
            PRIMARY KEY(evidence,node)) WITHOUT ROWID;",
    )?;
    if supported_version(conn)? >= 8 {
        conn.execute_batch(
            "CREATE TEMP VIEW linked_candidate AS
             SELECT snapshot,node,software,name FROM candidate
             UNION ALL
             SELECT c.snapshot,n.node,c.software,c.name FROM evidence_candidate c
             JOIN evidence_nodes n ON n.evidence=c.evidence;",
        )?;
    } else {
        conn.execute_batch("CREATE TEMP VIEW linked_candidate AS SELECT * FROM candidate;")?;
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
            FROM linked_candidate c JOIN owner_map m ON m.source=c.software AND m.label=c.name
            UNION ALL SELECT snapshot,node,source,product,title FROM scoped_owner;",
    )?;
    Ok(())
}

pub fn open_readonly(home: &Path) -> Result<Connection> {
    let db = home.join("inventory.sqlite3");
    if !db.is_file() {
        return Err(Error::new(
            "database_missing",
            format!(
                "未找到快照数据库 {}，请先在 DirLens 中采集至少一个驱动器快照",
                db.display()
            ),
        ));
    }
    let conn = Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch("PRAGMA busy_timeout=3000; PRAGMA cache_size=-16000;")?;
    supported_version(&conn)?;
    prepare_owner_tables(&conn)?;
    Ok(conn)
}

// 老库保留现有页大小。所有写连接都按字节预算换算，避免换页后把上限放大四倍。
pub(crate) fn configure_writer(conn: &Connection) -> rusqlite::Result<()> {
    let page: u32 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    conn.execute_batch(&format!(
        "PRAGMA max_page_count={}; PRAGMA wal_autocheckpoint={};",
        MAX_DB_BYTES / u64::from(page),
        CHECKPOINT_BYTES / page
    ))
}

fn initialize(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    // 旧程序必须在修改日志模式、结构或采集状态之前拒绝新版本库。
    let version = supported_version(&conn)?;
    // v0 也可能是有数据的旧库。仅全新空库可以把中间检查点合并到最后一次。
    let fresh = version == 0
        && conn.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
    if fresh {
        conn.pragma_update(None, "page_size", NEW_PAGE_BYTES)?;
    }
    conn.execute_batch("PRAGMA busy_timeout=5000; PRAGMA auto_vacuum=INCREMENTAL; PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
        PRAGMA temp_store=FILE; PRAGMA cache_size=-4096;
        BEGIN;
        CREATE TABLE IF NOT EXISTS snapshot(id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, started INTEGER NOT NULL, finished INTEGER,
            source TEXT NOT NULL, state TEXT NOT NULL, count INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0,
            size_indexed INTEGER NOT NULL, attributes_indexed INTEGER NOT NULL, current INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS directory_search_index(
            snapshot INTEGER PRIMARY KEY REFERENCES snapshot(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL, blocks INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS directory_search_block(
            snapshot INTEGER NOT NULL REFERENCES directory_search_index(snapshot) ON DELETE CASCADE,
            part INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY(snapshot,part)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS explanation(id INTEGER PRIMARY KEY, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            value TEXT NOT NULL, UNIQUE(snapshot,value));
        CREATE TABLE IF NOT EXISTS directory(id INTEGER PRIMARY KEY AUTOINCREMENT, snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            native BLOB NOT NULL, parent BLOB NOT NULL, name TEXT NOT NULL, display TEXT NOT NULL, search TEXT NOT NULL,
            bytes INTEGER, attrs INTEGER, purpose TEXT NOT NULL, owner_level TEXT NOT NULL, attribution INTEGER NOT NULL,
            UNIQUE(snapshot,native));
        CREATE INDEX IF NOT EXISTS directory_snapshot_id ON directory(snapshot,id);
        CREATE INDEX IF NOT EXISTS directory_size ON directory(snapshot,bytes DESC,id);
        CREATE INDEX IF NOT EXISTS directory_purpose ON directory(snapshot,purpose,id);
        CREATE TABLE IF NOT EXISTS candidate(snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
            node INTEGER NOT NULL REFERENCES directory(id) ON DELETE CASCADE, software TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY(node,software));
        CREATE INDEX IF NOT EXISTS candidate_filter ON candidate(snapshot,software,node);
        CREATE TABLE IF NOT EXISTS annotation(scope TEXT NOT NULL,native BLOB NOT NULL, snapshot INTEGER NOT NULL,
            revision INTEGER NOT NULL, observed INTEGER NOT NULL, value TEXT NOT NULL, identity BLOB, PRIMARY KEY(scope,native));
        UPDATE snapshot SET state='interrupted', finished=strftime('%s','now')*1000, revision=revision+1 WHERE state='collecting';
        COMMIT;")?;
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
        if !fresh {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        }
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
        if !fresh {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        }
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
        if !fresh {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        }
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
    if version < 7 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS directory_search ON directory(snapshot,search);
             PRAGMA user_version=7;",
        )?;
        tx.commit()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    }
    if version < 8 {
        // 名称排序一直使用 NOCASE，旧的二进制名称索引无法提供该顺序。
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS evidence_candidate(
                 snapshot INTEGER NOT NULL, evidence INTEGER NOT NULL REFERENCES explanation(id) ON DELETE CASCADE,
                 software TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY(evidence,software)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS evidence_software ON evidence_candidate(snapshot,software,name);
             DROP INDEX IF EXISTS directory_name;
             PRAGMA user_version=8;",
        )?;
        tx.commit()?;
    }
    if version < 9 {
        conn.execute_batch("BEGIN;
            CREATE TABLE IF NOT EXISTS snapshot_file(id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL,ready INTEGER NOT NULL DEFAULT 0);
            PRAGMA user_version=9; COMMIT;")?;
    }
    if version < 10 {
        let tx = conn.transaction()?;
        files::upgrade(&tx)?;
        tx.execute_batch("PRAGMA user_version=10")?;
        tx.commit()?;
    }
    if version < 11 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS file(
                 snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
                 parent_id INTEGER, name TEXT NOT NULL, bytes INTEGER, modified INTEGER, attrs INTEGER);
             CREATE INDEX IF NOT EXISTS file_parent_size ON file(snapshot,parent_id,bytes DESC);
             CREATE INDEX IF NOT EXISTS file_large ON file(snapshot,bytes DESC,name COLLATE NOCASE) WHERE bytes>=1048576;",
        )?;
        for (col, ddl) in [
            (
                "file_count",
                "ALTER TABLE snapshot ADD COLUMN file_count INTEGER NOT NULL DEFAULT 0;",
            ),
            (
                "files_complete",
                "ALTER TABLE snapshot ADD COLUMN files_complete INTEGER NOT NULL DEFAULT 0;",
            ),
        ] {
            if !tx
                .prepare("SELECT 1 FROM pragma_table_info('snapshot') WHERE name=?1")?
                .exists([col])?
            {
                tx.execute_batch(ddl)?;
            }
        }
        tx.execute_batch("PRAGMA user_version=11;")?;
        tx.commit()?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS main.directory_update(
             snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
             revision INTEGER NOT NULL, native BLOB NOT NULL, updated INTEGER NOT NULL,
             before_bytes INTEGER, after_bytes INTEGER,
             PRIMARY KEY(snapshot, revision)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS main.duplicate_hash(
             volume TEXT NOT NULL, identity TEXT NOT NULL,
             snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
             bytes INTEGER NOT NULL, modified INTEGER NOT NULL, changed INTEGER NOT NULL,
             sample BLOB NOT NULL, sha256 BLOB,
             PRIMARY KEY(volume, identity)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS main.duplicate_hash_snapshot ON duplicate_hash(snapshot);
         CREATE TABLE IF NOT EXISTS main.snapshot_cache(
             snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
             kind TEXT NOT NULL,
             version INTEGER NOT NULL,
             value TEXT NOT NULL,
             PRIMARY KEY(snapshot, kind)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS main.snapshot_result(
             first INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
             last INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
             kind TEXT NOT NULL, inputs BLOB NOT NULL, checksum BLOB NOT NULL, data BLOB NOT NULL,
             PRIMARY KEY(first,last,kind)
         ) WITHOUT ROWID;",
    )?;
    files::reap(&conn)?;
    prepare_owner_tables(&conn)?;
    // 旧库一个完整导入批次约写 6,000 页。让相邻批次复用 WAL，收尾仍显式执行 TRUNCATE。
    configure_writer(&conn)?;
    Ok(conn)
}

// 数据库线程串行处理请求。仅缓存当前快照的映射，旧快照也能使用新别名，无需重写原始证据。
pub(crate) fn prepare_owners(conn: &Connection, info: &Snapshot) -> Result<()> {
    files::bind(conn, info.id)?;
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
        "DELETE FROM owner_snapshot; DELETE FROM owner_map; DELETE FROM scoped_owner;
         DELETE FROM software_owner; DELETE FROM evidence_nodes;",
    )?;
    // 只在用户查看软件归属时为这一份快照建立数字反查索引，避免每个厂商都重读目录表。
    if supported_version(tx)? >= 8 {
        tx.execute(
            "INSERT INTO evidence_nodes SELECT attribution,id FROM directory
             WHERE snapshot=?1 AND EXISTS(SELECT 1 FROM evidence_candidate WHERE snapshot=?1)",
            [info.id],
        )?;
    }
    {
        let mut pairs =
            tx.prepare("SELECT DISTINCT software,name FROM linked_candidate WHERE snapshot=?1")?;
        let mut rows = pairs.query([info.id])?;
        let mut insert = tx.prepare("INSERT INTO owner_map VALUES (?1,?2,?3,?4)")?;
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let label: String = row.get(1)?;
            if let Some(vendor) = crate::ownership::scoped_vendor(&source, &label) {
                let mut paths = tx.prepare(
                    "SELECT d.id,d.search FROM linked_candidate c JOIN directory d ON d.id=c.node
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
pub fn all_snapshots(conn: &Connection) -> Result<Vec<Snapshot>> {
    // 维护页也要能找回已拔出或盘符被复用的卷。
    let mut stmt = conn.prepare(&format!(
        "SELECT {SNAPSHOT} FROM snapshot ORDER BY id DESC"
    ))?;
    Ok(stmt
        .query_map([], read_snapshot)?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn mounted_snapshots(conn: &Connection, scope: &str, mounted: &str) -> Result<Vec<Snapshot>> {
    let mut rows = snapshots(conn, scope)?;
    // 未绑定卷的旧快照仅供历史查阅，不能用作当前卷的分析依据。
    rows.retain(|s| s.volume_id.is_empty() || s.volume_id == mounted);
    Ok(rows)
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
    node_id: Option<i64>,
    native: Vec<u8>,
    parent_len: usize,
    name: String,
    search: String,
    bytes: Option<i64>,
    attrs: Option<u32>,
    modified: Option<i64>,
    evidence: Arc<PreparedEvidence>,
}

impl Prepared {
    fn parent(&self) -> &[u8] {
        &self.native[..self.parent_len]
    }
}

struct PreparedEvidence {
    purpose: String,
    level: String,
    system_scope: String,
    junk_class: String,
    deletability: String,
    explain: Arc<str>,
    candidates: Vec<Candidate>,
}
pub fn prepare(
    scope: &str,
    rows: Vec<NativeRow>,
    rules: &Rules,
    own_folders: &[&Path],
) -> Result<Vec<Prepared>> {
    // 证据包含观测时间和命中规则，必须按完整内容复用。池只存活一页，避免常驻全量索引。
    let mut pool = HashMap::<Arc<str>, Arc<PreparedEvidence>>::new();
    let mut encoded = Vec::new();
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
            // 父目录是同一条原始 UTF-16 路径的前缀，无需再为每行分配和复制父路径。
            use std::os::windows::ffi::OsStrExt;
            let parent_len = if parent_path.file_name().is_none() {
                0
            } else {
                parent_path.as_os_str().encode_wide().count() * 2
            };
            let explain = rules.explain(&row.path, row.attributes);
            encoded.clear();
            serde_json::to_writer(&mut encoded, &explain)
                .map_err(|e| Error::new("encoding", e.to_string()))?;
            let value =
                std::str::from_utf8(&encoded).map_err(|e| Error::new("encoding", e.to_string()))?;
            let evidence = if let Some(found) = pool.get(value) {
                found.clone()
            } else {
                let key: Arc<str> = value.into();
                let shared = Arc::new(PreparedEvidence {
                    purpose: enum_tag(&explain.purpose)?,
                    level: enum_tag(&explain.owner_level)?,
                    system_scope: enum_tag(&explain.classification.system_scope)?,
                    junk_class: enum_tag(&explain.classification.junk_class)?,
                    deletability: enum_tag(&explain.classification.deletability)?,
                    explain: key.clone(),
                    candidates: explain.candidates,
                });
                pool.insert(key, shared.clone());
                shared
            };
            Ok(Prepared {
                node_id: None,
                native,
                parent_len,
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
                evidence,
            })
        })
        .collect()
}
// 新子项可能指向旧父项，先前未关联的子项也可能在本批找到新父项。
// 直接按 parent_id 取本批新父项，避免为每个目录重复查找整个子项范围。
const MARK_PARENTS: &str = "UPDATE directory SET has_children=1 WHERE has_children=0 AND id IN (
    SELECT parent_id FROM directory NOT INDEXED WHERE id>=?2 AND snapshot=?1 AND parent_id<?2
    UNION ALL
    SELECT parent_id FROM directory WHERE snapshot=?1 AND parent_id>=?2)";

pub fn insert(conn: &mut Connection, id: i64, rows: Vec<Prepared>) -> Result<u32> {
    let tx = conn.transaction()?;
    let (added, missing) = append_rows(&tx, id, rows, None)?;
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

fn append_rows(
    tx: &Connection,
    id: i64,
    rows: Vec<Prepared>,
    mut counts: Option<&mut capture::Counts>,
) -> Result<(u32, u32)> {
    let mut added = 0;
    let mut missing = 0;
    let mut first = None;
    {
        let mut dir = tx.prepare_cached("INSERT INTO directory(snapshot,native,parent,name,search,bytes,attrs,purpose,owner_level,attribution,size_state,parent_id,system_scope,junk_class,deletability,modified,has_children,id)
            VALUES (?1,?2,CASE WHEN ?15 IS NULL THEN ?3 ELSE X'' END,?4,?5,?6,?7,?8,?9,?10,
                CASE WHEN ?6 IS NULL THEN 'not_indexed' ELSE 'indexed' END,?15,?11,?12,?13,?14,?16,?17)
            ON CONFLICT DO NOTHING")?;
        let mut lookup_parent =
            tx.prepare_cached("SELECT id FROM directory WHERE snapshot=?1 AND native=?2")?;
        // Everything 按路径排序，大部分父项在同一批。只借用本批路径，跨批仍以同一快照的唯一索引为准。
        let mut nodes = HashMap::<&[u8], i64>::with_capacity(rows.len());
        // 先借用这一批的父路径。零仅表示有子项，不能当作已经解析出的父节点 ID。
        for row in &rows {
            if row.parent_len != 0 {
                nodes.insert(row.parent(), 0);
            }
        }
        let mut mark_old = tx.prepare_cached(
            "UPDATE directory SET has_children=1 WHERE id=?1 AND snapshot=?2 AND has_children=0",
        )?;
        let mut save_evidence = tx.prepare_cached(
            "INSERT INTO explanation(snapshot,value) VALUES (?1,?2) ON CONFLICT(snapshot,value) DO NOTHING",
        )?;
        let mut read_evidence =
            tx.prepare_cached("SELECT id FROM explanation WHERE snapshot=?1 AND value=?2")?;
        let mut candidate = tx.prepare_cached(SAVE_CANDIDATE)?;
        // The same system or software evidence often covers thousands of directories.
        let mut evidence_ids = HashMap::new();
        for row in &rows {
            let evidence = &row.evidence;
            let key = Arc::as_ptr(evidence);
            let evidence_id = if let Some(&existing) = evidence_ids.get(&key) {
                existing
            } else {
                save_evidence.execute(params![id, evidence.explain.as_ref()])?;
                let evidence_id = read_evidence
                    .query_row(params![id, evidence.explain.as_ref()], |item| {
                        item.get::<_, i64>(0)
                    })?;
                for item in &evidence.candidates {
                    candidate.execute(params![id, evidence_id, item.id, item.name])?;
                }
                evidence_ids.insert(key, evidence_id);
                evidence_id
            };
            let parent_id = if row.parent_len == 0 {
                None
            } else if let Some(&node) = nodes.get(row.parent()).filter(|&&node| node != 0) {
                Some(node)
            } else {
                let parent = lookup_parent
                    .query_row(params![id, row.parent()], |r| r.get(0))
                    .optional()?;
                if let Some(node) = parent {
                    mark_old.execute(params![node, id])?;
                    nodes.insert(row.parent(), node);
                }
                parent
            };
            if dir.execute(params![
                id,
                row.native,
                row.parent(),
                row.name,
                row.search,
                row.bytes,
                row.attrs,
                evidence.purpose,
                evidence.level,
                evidence_id,
                evidence.system_scope,
                evidence.junk_class,
                evidence.deletability,
                row.modified,
                parent_id,
                nodes.contains_key(row.native.as_slice()),
                row.node_id,
            ])? == 0
            {
                continue;
            }
            if let Some(totals) = counts.as_deref_mut() {
                totals.add(evidence);
            }
            let node = tx.last_insert_rowid();
            nodes.insert(&row.native, node);
            missing += u32::from(row.bytes.is_none());
            first = Some(first.map_or(node, |n: i64| n.min(node)));
            added += 1;
        }
    }
    if let Some(first) = first {
        // 乱序子项可在后续页才找到父级。正常有序页只需检查很小的部分索引。
        if tx.prepare_cached("SELECT 1 FROM directory INDEXED BY directory_unlinked WHERE snapshot=?1 AND parent_id IS NULL AND parent<>X'' LIMIT 1")?.exists([id])? {
            // 父级乱序时要反查跨页子项。有序的独立快照可以等到文件批次再建此索引。
            if counts.is_some() {
                tx.execute_batch(capture::PARENT_NAME)?;
            }
            link_parents(tx, id, first)?;
        }
    }
    Ok((added, missing))
}

fn link_parents(tx: &Connection, id: i64, first: i64) -> Result<()> {
    // Keep the parent path only for orphans, which can arrive before their parent in another batch.
    tx.execute("WITH links AS MATERIALIZED (
            SELECT child.id AS child_id,p.id AS parent_id FROM directory AS p NOT INDEXED
            CROSS JOIN directory AS child INDEXED BY directory_unlinked
                ON child.snapshot=?1 AND child.parent_id IS NULL AND child.parent<>X'' AND child.parent=p.native
            WHERE p.id>=?2 AND p.snapshot=?1
        ) UPDATE directory AS d SET parent_id=links.parent_id,parent=X'' FROM links
            WHERE d.id=links.child_id", params![id, first])?;
    tx.prepare_cached(MARK_PARENTS)?
        .execute(params![id, first])?;
    Ok(())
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
    let (info, removed) = finish_transaction(&tx, id, state, retain)?;
    tx.commit()?;
    after_publish(conn, removed);
    let _ = files::reap(conn);
    Ok(info)
}

fn finish_transaction(
    tx: &Transaction<'_>,
    id: i64,
    state: &'static str,
    retain: u8,
) -> Result<(Snapshot, usize)> {
    let info = snapshot(tx, id)?;
    let complete = state == "complete";
    if info.state != "collecting" {
        return Err(Error::new("snapshot_stale", "该快照已经结束采集"));
    }
    if complete {
        // 卷仍挂载不代表 Everything 仍在索引它。空结果不能挤掉同卷已有的有效历史。
        if info.count == 0
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM snapshot WHERE scope=?1 AND volume_id=?2
                 AND state='complete' AND count>0)",
                params![info.scope, info.volume_id],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(Error::new(
                "inventory_empty",
                "本次未获取到目录，已保留原快照。请检查 Everything 是否仍在索引该卷。",
            ));
        }
        if files::file(tx, id)?.is_none() {
            rollup_missing_parents(tx, id)?;
        }
        clear_main_cache(tx, id)?;
        // 清理只允许使用当前快照。归档时丢弃两种清理报告，保留仍可查询的历史组合。
        tx.execute(
            "DELETE FROM main.snapshot_result WHERE first=last AND first IN
             (SELECT id FROM main.snapshot WHERE scope=?1 AND volume_id=?2 AND current=1)",
            params![info.scope, info.volume_id],
        )?;
        // Everything 的路径无法证明同名目录未被替换，新快照中的历史标注需要重新确认。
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
            params![info.scope, retain.clamp(1, 8), info.volume_id],
        )?;
    }
    Ok((snapshot(tx, id)?, removed))
}

fn after_publish(conn: &Connection, removed: usize) {
    if removed > 0 {
        let _ = reclaim_free_pages(conn);
    }
    // The snapshot is already committed. A checkpoint can be retried without republishing it.
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
}

pub fn rollup_missing_parents(tx: &Connection, id: i64) -> Result<()> {
    rollup_parents(tx, id, true)
}

fn rollup_parents(tx: &Connection, id: i64, catalog: bool) -> Result<()> {
    let has_sized: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM directory WHERE snapshot=?1 AND bytes IS NOT NULL)",
        [id],
        |row| row.get(0),
    )?;
    if !has_sized {
        return Ok(());
    }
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
    let mut children = tx.prepare_cached(
        "SELECT bytes FROM directory WHERE snapshot=?1 AND parent_id=?2 AND bytes IS NOT NULL",
    )?;
    let mut filled = 0;
    for parent in parents {
        let mut rows = children.query(params![id, parent])?;
        let mut total: u128 = 0;
        let mut count = 0usize;
        while let Some(row) = rows.next()? {
            let value: i64 = row.get(0)?;
            if value >= 0 {
                total = total.saturating_add(value as u128);
            }
            count += 1;
        }
        if count > 0
            && let Ok(bytes) = i64::try_from(total)
        {
            filled += fill.execute(params![id, parent, bytes])?;
        }
    }
    // 子目录之和缺少直属文件，仍需计入待补算数量。
    if filled > 0 && catalog {
        tx.execute(
            "UPDATE snapshot SET revision=revision+1 WHERE id=?1 AND state='complete'",
            [id],
        )?;
    }
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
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
pub struct RollupSizes {
    nodes: Vec<RollupSize>,
    // 只保留原始路径。规范化哈希只用于定位，任何命中仍按路径核验。
    paths: Vec<Box<Path>>,
    db_parents: Vec<i64>,
    parent_indices: Vec<u32>,
    index: HashMap<u64, u32>,
    collisions: HashMap<u32, u32>,
    hash: std::hash::RandomState,
    scratch: String,
}

pub(crate) fn write_path_key(path: &Path, out: &mut String) {
    out.clear();
    if let Some(raw) = path.to_str()
        && !raw.contains('/')
        && !raw.ends_with('\\')
    {
        if raw.is_ascii() {
            out.push_str(raw);
            out.make_ascii_lowercase();
        } else {
            for ch in raw.chars() {
                if ch.is_ascii() {
                    out.push(ch.to_ascii_lowercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
            }
        }
        return;
    }
    out.push_str(&path_key(path));
}

impl RollupSizes {
    #[cfg(test)]
    pub fn insert(&mut self, path: PathBuf, node_id: i64) {
        self.insert_with_parent(path, node_id, None);
    }

    pub fn insert_with_parent(&mut self, path: PathBuf, node_id: i64, parent_id: Option<i64>) {
        use std::hash::BuildHasher;
        write_path_key(&path, &mut self.scratch);
        let key = self.hash.hash_one(&self.scratch);
        let idx = self.nodes.len() as u32;
        self.nodes.push(RollupSize {
            node_id,
            ..Default::default()
        });
        self.paths.push(path.into_boxed_path());
        self.db_parents.push(parent_id.unwrap_or(0));
        self.parent_indices.push(u32::MAX);
        if let Some(prior) = self.index.insert(key, idx) {
            self.collisions.insert(idx, prior);
        }
    }

    pub fn find_exact(&self, path: &Path, scratch: &mut String) -> Option<usize> {
        use std::hash::BuildHasher;
        write_path_key(path, scratch);
        let mut idx = *self.index.get(&self.hash.hash_one(&*scratch))?;
        let mut unique = None;
        let mut other = String::new();
        let mut ambiguous = false;
        loop {
            let stored = self.paths[idx as usize].as_ref();
            if stored == path {
                return Some(idx as usize);
            }
            // 只有唯一匹配时才允许索引返回不同的大小写。
            write_path_key(stored, &mut other);
            if other == *scratch {
                ambiguous |= unique.replace(idx as usize).is_some()
            }
            let Some(&next) = self.collisions.get(&idx) else {
                break;
            };
            idx = next;
        }
        if ambiguous { None } else { unique }
    }

    pub fn find_nearest(&self, path: &Path, scratch: &mut String) -> Option<usize> {
        for ancestor in path.ancestors() {
            if let Some(idx) = self.find_exact(ancestor, scratch) {
                return Some(idx);
            }
        }
        None
    }

    pub fn node_id(&self, idx: usize) -> i64 {
        self.nodes[idx].node_id
    }

    pub fn add_file_at(&mut self, idx: usize, bytes: Option<i64>) -> Result<()> {
        let node = &mut self.nodes[idx];
        if let Some(bytes) = bytes {
            node.known_sum = node
                .known_sum
                .checked_add(bytes)
                .ok_or_else(|| Error::new("size_overflow", "目录汇总大小超出 SQLite 整数范围"))?;
            node.known_files += 1;
        } else {
            node.unknown_files += 1;
        }
        Ok(())
    }

    pub fn build_parent_links(&mut self) {
        // 查询已按节点号排序，二分查找省去整卷 ID 反查表。未收录父目录时沿路径寻找最近祖先。
        let mut scratch = String::new();
        for (idx, parent_id) in std::mem::take(&mut self.db_parents).into_iter().enumerate() {
            if parent_id != 0
                && let Ok(parent) = self
                    .nodes
                    .binary_search_by_key(&parent_id, |node| node.node_id)
            {
                self.parent_indices[idx] = parent as u32;
                continue;
            }
            for ancestor in self.paths[idx].ancestors().skip(1) {
                if let Some(parent_idx) = self.find_exact(ancestor, &mut scratch) {
                    self.parent_indices[idx] = parent_idx as u32;
                    break;
                }
            }
        }
    }

    pub fn propagate_to_ancestors(&mut self) -> Result<()> {
        let mut order: Vec<u32> = (0..self.nodes.len() as u32).collect();
        order
            .sort_unstable_by_key(|&i| std::cmp::Reverse(self.paths[i as usize].as_os_str().len()));
        for idx in order {
            let idx = idx as usize;
            let parent = self.parent_indices[idx];
            if parent == u32::MAX {
                continue;
            }
            let parent = parent as usize;
            let known_sum = self.nodes[idx].known_sum;
            let known_files = self.nodes[idx].known_files;
            let unknown_files = self.nodes[idx].unknown_files;
            if known_files > 0 || unknown_files > 0 {
                let target = &mut self.nodes[parent];
                target.known_sum = target.known_sum.checked_add(known_sum).ok_or_else(|| {
                    Error::new("size_overflow", "目录汇总大小超出 SQLite 整数范围")
                })?;
                target.known_files += known_files;
                target.unknown_files += unknown_files;
            }
        }
        Ok(())
    }

    fn into_nodes(self) -> Vec<RollupSize> {
        self.nodes
    }

    #[cfg(test)]
    pub fn get_mut(&mut self, path: &Path) -> Option<&mut RollupSize> {
        let mut scratch = String::new();
        let idx = self.find_exact(path, &mut scratch)?;
        Some(&mut self.nodes[idx])
    }
}

pub struct StoredFile {
    pub parent_id: Option<i64>,
    pub name: String,
    pub bytes: Option<i64>,
    pub modified: Option<i64>,
    pub attrs: Option<u32>,
}

pub(super) fn read_rollup_targets(
    conn: &Connection,
    id: i64,
    capacity: usize,
) -> Result<RollupSizes> {
    let mut stmt =
        conn.prepare("SELECT native,id,parent_id FROM directory WHERE snapshot=?1 ORDER BY id")?;
    let mut rows = stmt.query([id])?;
    let mut targets = RollupSizes {
        nodes: Vec::with_capacity(capacity),
        paths: Vec::with_capacity(capacity),
        db_parents: Vec::with_capacity(capacity),
        parent_indices: Vec::with_capacity(capacity),
        index: HashMap::with_capacity(capacity),
        ..Default::default()
    };
    while let Some(row) = rows.next()? {
        let native = row
            .get_ref(0)?
            .as_blob()
            .map_err(|_| Error::new("database", "目录路径格式错误"))?;
        targets.insert_with_parent(decode(native), row.get(1)?, row.get(2)?);
    }
    Ok(targets)
}

pub(super) fn write_rollup_sizes(
    conn: &Connection,
    id: i64,
    sizes: RollupSizes,
) -> Result<Option<i64>> {
    let mut sizes = sizes.into_nodes();
    if sizes.is_empty() || sizes.iter().all(|size| size.known_files == 0) {
        return Ok(None);
    }
    sizes.sort_unstable_by_key(|size| size.node_id);
    let mut update = conn.prepare_cached(
        "UPDATE main.directory SET bytes=?2,size_state=CASE WHEN ?4 THEN 'rolled_up' ELSE 'partial' END
         WHERE id=?1 AND snapshot=?3 AND (bytes IS NULL
            OR (size_state='partial' AND (?4 OR bytes<?2))
            OR (?4 AND bytes<?2))",
    )?;
    for size in sizes {
        if let Some(bytes) = size.bytes() {
            update.execute(params![size.node_id, bytes, id, size.unknown_files == 0])?;
        }
    }
    let missing = conn.query_row(
        "SELECT COUNT(*) FROM main.directory WHERE snapshot=?1 AND (bytes IS NULL OR size_state='partial')",
        [id],
        |r| r.get::<_, i64>(0),
    )?;
    Ok(Some(missing))
}

pub fn has_files(conn: &Connection, id: i64) -> Result<bool> {
    if supported_version(conn)? < 11 {
        return Ok(false);
    }
    Ok(conn
        .query_row(
            "SELECT files_complete FROM snapshot WHERE id=?1",
            [id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .is_some_and(|v| v != 0))
}

fn append_files(conn: &Connection, id: i64, rows: &[StoredFile]) -> Result<u32> {
    // 每批只编译一次多行插入，末尾不足一批时只绑定实际行，保持原始 rowid 顺序。
    const BATCH: usize = 64;
    let (full, tail) = rows.split_at(rows.len() / BATCH * BATCH);
    for batch in [full, tail] {
        if batch.is_empty() {
            continue;
        }
        let count = batch.len().min(BATCH);
        let values = ["(?,?,?,?,?,?)"; BATCH][..count].join(",");
        let mut stmt = conn.prepare_cached(&format!(
            "INSERT INTO main.file(snapshot,parent_id,name,bytes,modified,attrs) VALUES {values}"
        ))?;
        for chunk in batch.chunks_exact(count) {
            let params = chunk.iter().flat_map(|row| {
                [
                    &id as &dyn rusqlite::ToSql,
                    &row.parent_id,
                    &row.name,
                    &row.bytes,
                    &row.modified,
                    &row.attrs,
                ]
            });
            stmt.execute(rusqlite::params_from_iter(params))?;
        }
    }
    Ok(rows.len() as u32)
}

pub fn insert_files(
    conn: &mut Connection,
    id: i64,
    rows: &[StoredFile],
    complete: bool,
) -> Result<u32> {
    let tx = conn.transaction()?;
    let added = append_files(&tx, id, rows)?;
    tx.execute(
        "UPDATE snapshot SET file_count=file_count+?2,files_complete=?3 WHERE id=?1",
        params![id, added, complete],
    )?;
    tx.commit()?;
    Ok(added)
}

pub fn apply_main_inline_rollup(conn: &mut Connection, id: i64, sizes: RollupSizes) -> Result<()> {
    let tx = conn.transaction()?;
    if let Some(missing) = write_rollup_sizes(&tx, id, sizes)? {
        clear_main_cache(&tx, id)?;
        tx.execute(
            "UPDATE snapshot SET size_indexed=1,revision=revision+1,
             size_source=CASE WHEN size_source='none' THEN 'everything_file_rollup' ELSE size_source END,
             missing_size_count=?2 WHERE id=?1",
            params![id, missing],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn rollup_from_stored_files(conn: &Connection, id: i64) -> Result<Option<RollupSizes>> {
    if !has_files(conn, id)? {
        return Ok(None);
    }
    files::bind(conn, id)?;
    let mut targets = rollup_targets(conn, id)?;
    targets.build_parent_links();
    let id_to_idx: HashMap<i64, usize> = targets
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.node_id, i))
        .collect();
    let mut stmt = conn.prepare("SELECT parent_id,bytes FROM file WHERE snapshot=?1")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        if let Some(pid) = row.get::<_, Option<i64>>(0)?
            && let Some(&idx) = id_to_idx.get(&pid)
        {
            targets.add_file_at(idx, row.get(1)?)?;
        }
    }
    targets.propagate_to_ancestors()?;
    Ok(Some(targets))
}

fn joined_file_path(scope: &str, dir_native: Option<&[u8]>, name: &str) -> PathBuf {
    match dir_native {
        Some(raw) => decode(raw).join(name),
        None => PathBuf::from(scope).join(name),
    }
}

pub fn large_files(conn: &Connection, id: i64, limit: u32) -> Result<Vec<LargeFileItem>> {
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    if schema != "main" && !has_schema_table(conn, &schema, "file")? {
        return Ok(Vec::new());
    }
    let query = |sql: &str, limit: u32| -> Result<Vec<LargeFileItem>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![id, limit], |row| {
            let native: Option<Vec<u8>> = row.get(0)?;
            let name: String = row.get(1)?;
            let bytes: i64 = row.get(2)?;
            let modified: Option<i64> = row.get(3)?;
            let attrs: Option<i64> = row.get(4)?;
            Ok(LargeFileItem {
                path: joined_file_path(&info.scope, native.as_deref(), &name)
                    .to_string_lossy()
                    .into_owned(),
                bytes: bytes.to_string(),
                modified,
                attributes: attrs.and_then(|v| u32::try_from(v).ok()),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    // 先按索引圈定榜单，再按行号读取明细。同名同大小时保持写入顺序。
    let mut items = query(
        &format!(
            "SELECT d.native,f.name,f.bytes,f.modified,f.attrs
             FROM {schema}.file f LEFT JOIN directory d ON d.id=f.parent_id AND d.snapshot=f.snapshot
             WHERE f.rowid IN (
                 SELECT rowid FROM {schema}.file WHERE snapshot=?1 AND bytes>=1048576
                 ORDER BY bytes DESC,name COLLATE NOCASE,rowid LIMIT ?2)
             ORDER BY f.bytes DESC,f.name COLLATE NOCASE,f.rowid"
        ),
        limit,
    )?;
    if items.len() < limit as usize {
        // file_large 只覆盖至少 1 MiB 的文件。补足余下名额后再关联路径，避免为所有小文件查父目录。
        let scan = if schema == "main" { "" } else { "NOT INDEXED" };
        items.extend(query(
            &format!("SELECT d.native,f.name,f.bytes,f.modified,f.attrs
             FROM (SELECT snapshot,parent_id,name,bytes,modified,attrs,rowid AS fid FROM {schema}.file {scan}
                   WHERE snapshot=?1 AND bytes BETWEEN 1 AND 1048575
                   ORDER BY bytes DESC,name COLLATE NOCASE,rowid LIMIT ?2) f
             LEFT JOIN directory d ON d.id=f.parent_id AND d.snapshot=f.snapshot
             ORDER BY f.bytes DESC,f.name COLLATE NOCASE,f.fid"),
            limit - items.len() as u32,
        )?);
    }
    Ok(items)
}

pub struct AgedFile {
    pub parent: Option<i64>,
    pub parent_bytes: Option<String>,
    pub file: FileEntry,
}

pub(crate) fn aged_files(
    conn: &Connection,
    id: i64,
    view: &View,
    offset: u32,
    limit: u32,
    rules: &Rules,
) -> Result<Vec<AgedFile>> {
    if !has_files(conn, id)? {
        return Ok(Vec::new());
    }
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    let order = match view.sort {
        Sort::Name => "f.name COLLATE NOCASE",
        Sort::NameDesc => "f.name COLLATE NOCASE DESC",
        Sort::Oldest => "f.modified",
        Sort::Newest => "f.modified DESC",
        Sort::Smallest => "(f.bytes IS NULL),f.bytes",
        _ => "f.bytes DESC",
    };
    let search = view.search.trim().to_lowercase();
    let scope = info.scope.to_lowercase();
    // 独立库只含一份清单，整卷筛选走父目录索引反而会逐行随机回表。
    let scan = if schema == "main" { "" } else { "NOT INDEXED" };
    let fields = "f.parent_id,d.native,d.bytes,d.size_state,f.name,f.bytes,f.modified,f.attrs";
    let join =
        format!("LEFT JOIN {schema}.directory d ON d.id=f.parent_id AND d.snapshot=f.snapshot");
    // 只有分隔符能跨过目录和文件名的边界。根目录或缺少父行时仍按原来的 scope 拼接。
    let separate = !search.contains('\\') && scope.ends_with('\\') && !scope.contains(&search);
    // 无搜索词时先取一页文件，再关联父目录，深页跳过的行无需回表读取路径。
    let query = |index: &str| -> Result<Vec<AgedFile>> {
        let matches = "instr(coalesce(d.search || '\\',?4) || lower(f.name),?3)>0";
        let sql = if !index.is_empty() && !search.is_empty() {
            // 先在有序前缀内核对完整路径。未填满一页时仍从完整快照检索。
            // 多读一行确定边界。舍弃可能未读完的同大小组，再按 rowid 排序，避免对整组做预排序。
            format!(
                "WITH head AS MATERIALIZED (
                     SELECT f.rowid AS fid,f.bytes FROM {schema}.file f {index}
                     WHERE f.snapshot=?1 AND f.modified BETWEEN 1 AND ?2 AND f.bytes>=1048576
                     ORDER BY f.bytes DESC LIMIT {SEARCH_WINDOW}+1)
                 SELECT {fields} FROM head CROSS JOIN {schema}.file f ON f.rowid=head.fid {join}
                 WHERE head.bytes > (SELECT CASE WHEN COUNT(*)>{SEARCH_WINDOW} THEN MIN(bytes) ELSE 0 END FROM head)
                   AND {matches} ORDER BY {order},f.rowid LIMIT ?5 OFFSET ?6"
            )
        } else if !search.is_empty() && !separate {
            format!(
                "SELECT {fields} FROM {schema}.file f {scan} {join}
                 WHERE f.snapshot=?1 AND f.modified BETWEEN 1 AND ?2 AND {matches}
                 ORDER BY {order},f.rowid LIMIT ?5 OFFSET ?6"
            )
        } else {
            let (index, filter) = if !search.is_empty() {
                // SQLite 内置 LIKE 与 lower 一样只折叠 ASCII。通配符和超长词仍按字面匹配。
                let name = if search.len() <= 255 && !search.contains(['%', '_', '\0']) {
                    "f.name LIKE '%' || ?3 || '%'"
                } else {
                    "instr(lower(f.name),?3)>0"
                };
                // 同一父路径只匹配一次，文件名已命中时可以省去目录查找。
                (
                    scan,
                    format!(
                        "AND ({name} OR f.parent_id IN (
                            SELECT id FROM {schema}.directory
                            WHERE snapshot=?1 AND instr(search,?3)>0))"
                    ),
                )
            } else if index.is_empty() {
                (scan, String::new())
            } else {
                (index, "AND f.bytes>=1048576".to_owned())
            };
            format!("WITH hit AS MATERIALIZED (
                 SELECT f.rowid AS fid FROM {schema}.file f {index} WHERE f.snapshot=?1 AND f.modified>=1 AND f.modified<=?2 {filter}
                 ORDER BY {order},f.rowid LIMIT ?5 OFFSET ?6)
                 SELECT {fields} FROM hit CROSS JOIN {schema}.file f ON f.rowid=hit.fid {join}
                 ORDER BY {order},f.rowid")
        };
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params![
            id,
            view.modified_through,
            search,
            scope,
            limit,
            offset
        ])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let parent = row.get(0)?;
            let native: Option<Vec<u8>> = row.get(1)?;
            let name: String = row.get(4)?;
            let path = joined_file_path(&info.scope, native.as_deref(), &name);
            let bytes: Option<i64> = row.get(5)?;
            let attributes = row.get(7)?;
            out.push(AgedFile {
                parent,
                parent_bytes: if parent.is_none() {
                    info.volume_used_bytes.clone()
                } else if row.get::<_, Option<String>>(3)?.as_deref() == Some("partial") {
                    None
                } else {
                    row.get::<_, Option<i64>>(2)?.map(|n| n.to_string())
                },
                file: FileEntry {
                    name,
                    path: path.to_string_lossy().into_owned(),
                    bytes: bytes.map(|n| n.to_string()),
                    size_state: if bytes.is_some() {
                        "indexed"
                    } else {
                        "not_indexed"
                    },
                    attributes,
                    modified: row.get(6)?,
                    attribution: rules.explain_file(&path, attributes),
                },
            });
        }
        Ok(out)
    };
    // 只有整页都落在大文件索引内，才能直接沿用原始偏移和同大小文件的 rowid 顺序。
    if view.sort == Sort::Largest
        && (search.is_empty() || offset.saturating_add(limit) <= SEARCH_WINDOW)
    {
        // 旧快照的大小索引没有修改时间，深页逐行随机读取比顺序扫描昂贵。
        let index = if has_schema_index(conn, &schema, "file_aged")? {
            "INDEXED BY file_aged"
        } else if search.is_empty()
            && offset < SEARCH_WINDOW
            && has_schema_index(conn, &schema, "file_large")?
        {
            "INDEXED BY file_large"
        } else {
            return query("");
        };
        let page = query(index)?;
        if page.len() == limit as usize {
            return Ok(page);
        }
    }
    query("")
}

pub fn direct_files(
    conn: &Connection,
    id: i64,
    parent_id: Option<i64>,
    sort: FileSort,
    offset: u32,
    limit: u32,
) -> Result<(String, u32, Vec<NativeRow>)> {
    let schema = files::bind(conn, id)?;
    let (_, dir_path) = directory_path(conn, id, parent_id)?;
    let order = match sort {
        // NULLS LAST 保留未知大小在末尾，同时允许按大小索引从更近的一端读。
        FileSort::SizeDesc => (
            "bytes DESC,name COLLATE NOCASE,rowid",
            Some("bytes ASC,name COLLATE NOCASE DESC,rowid DESC"),
        ),
        FileSort::SizeAsc => (
            "bytes ASC NULLS LAST,name COLLATE NOCASE,rowid",
            Some("bytes DESC NULLS FIRST,name COLLATE NOCASE DESC,rowid DESC"),
        ),
        FileSort::NameAsc => ("name COLLATE NOCASE ASC", None),
        FileSort::NameDesc => ("name COLLATE NOCASE DESC", None),
        FileSort::DateModifiedDesc => {
            ("(modified IS NULL),modified DESC,name COLLATE NOCASE", None)
        }
        FileSort::DateModifiedAsc => ("(modified IS NULL),modified ASC,name COLLATE NOCASE", None),
    };
    let (total, rows) = direct_page(
        conn,
        &schema,
        id,
        &dir_path,
        parent_id,
        order,
        (offset, limit),
    )?;
    Ok((dir_path.to_string_lossy().into_owned(), total, rows))
}

fn file_row(row: &Row<'_>, path: PathBuf) -> rusqlite::Result<NativeRow> {
    let attrs: Option<i64> = row.get(3)?;
    Ok(NativeRow {
        path,
        bytes: row.get(1)?,
        modified: row.get(2)?,
        attributes: attrs.and_then(|v| u32::try_from(v).ok()),
    })
}

fn direct_page(
    conn: &Connection,
    schema: &str,
    id: i64,
    dir: &Path,
    parent: Option<i64>,
    (forward, backward): (&str, Option<&str>),
    (offset, limit): (u32, u32),
) -> Result<(u32, Vec<NativeRow>)> {
    let total: u32 = conn.query_row(
        "SELECT COUNT(*) FROM file WHERE snapshot=?1 AND parent_id IS ?2",
        params![id, parent],
        |r| r.get(0),
    )?;
    let take = limit.min(total.saturating_sub(offset));
    if take == 0 {
        return Ok((total, Vec::new()));
    }
    let tail = total - offset - take;
    let (order, skip) = match backward {
        Some(backward) if tail < offset => (backward, tail),
        _ => (forward, offset),
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT name,bytes,modified,attrs FROM {schema}.file
         WHERE snapshot=?1 AND parent_id IS ?2
         ORDER BY {order} LIMIT ?3 OFFSET ?4"
    ))?;
    let mut rows = stmt
        .query_map(params![id, parent, take, skip], |row| {
            file_row(row, dir.join(row.get::<_, String>(0)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if skip != offset {
        rows.reverse();
    }
    Ok((total, rows))
}

fn is_scope_root(dir: &Path, scope: &str) -> bool {
    dir.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(scope.trim_end_matches(['\\', '/']))
}

pub fn direct_files_ext(
    conn: &Connection,
    id: i64,
    dir: &Path,
    ext: &str,
    max: u32,
) -> Result<(u32, Vec<NativeRow>)> {
    files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    let parent_id = if is_scope_root(dir, &info.scope) {
        None
    } else {
        match locate_directory(conn, id, &dir.to_string_lossy(), true) {
            Ok(found) => Some(found.id),
            Err(e) if matches!(e.code, "node_missing" | "ambiguous_path") => {
                return Ok((0, Vec::new()));
            }
            Err(e) => return Err(e),
        }
    };
    let dot_ext = format!(".{}", ext.to_ascii_lowercase());
    let suffix_len = dot_ext.len() as i64;
    let total = conn.query_row(
        "SELECT COUNT(*) FROM file
         WHERE snapshot=?1 AND parent_id IS ?2 AND lower(substr(name,-?3))=?4",
        params![id, parent_id, suffix_len, dot_ext],
        |r| r.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT name,bytes,modified,attrs FROM file
         WHERE snapshot=?1 AND parent_id IS ?2 AND lower(substr(name,-?3))=?4
         ORDER BY bytes DESC,name COLLATE NOCASE LIMIT ?5",
    )?;
    let rows = stmt
        .query_map(params![id, parent_id, suffix_len, dot_ext, max], |row| {
            file_row(row, dir.join(row.get::<_, String>(0)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((total, rows))
}

pub fn subtree_files(
    conn: &Connection,
    id: i64,
    dir: &Path,
    max: u32,
) -> Result<(u32, Vec<NativeRow>)> {
    subtree_files_page(conn, id, dir, 0, max)
}

const SUBTREE: &str = "WITH RECURSIVE sub(id) AS (
    SELECT id FROM directory WHERE snapshot=?1 AND id=?2
    UNION ALL
    SELECT d.id FROM directory d JOIN sub ON d.parent_id=sub.id WHERE d.snapshot=?1
)";

fn subtree_source(conn: &Connection, schema: &str) -> Result<String> {
    // SQLite 有时只按 snapshot 创建临时索引，导致每个子目录都重读整卷清单。
    if has_schema_index(conn, schema, "file_parent_size")? {
        return Ok(format!(
            "sub CROSS JOIN {schema}.file f INDEXED BY file_parent_size
             WHERE f.parent_id=sub.id AND f.snapshot=?1"
        ));
    }
    // 无父目录索引时只扫一次文件表。更早的快照可能只有 bind 提供的空视图。
    let table = if has_schema_table(conn, schema, "file")? {
        format!("{schema}.file")
    } else {
        "file".to_owned()
    };
    Ok(format!(
        "{table} f WHERE f.snapshot=?1 AND f.parent_id IN (SELECT id FROM sub)"
    ))
}

pub fn subtree_files_page(
    conn: &Connection,
    id: i64,
    dir: &Path,
    offset: u32,
    max: u32,
) -> Result<(u32, Vec<NativeRow>)> {
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    // 以子树驱动两次查询，避免 SQLite 为每个待核对目录遍历整卷文件表。
    let (root, tree, source, total, large) = if is_scope_root(dir, &info.scope) {
        let total: u32 =
            conn.query_row("SELECT COUNT(*) FROM file WHERE snapshot=?1", [id], |r| {
                r.get(0)
            })?;
        let source = format!("{schema}.file f WHERE f.snapshot=?1");
        (None, "", source, total, 0)
    } else {
        let node = match locate_directory(conn, id, &dir.to_string_lossy(), true) {
            Ok(found) => found,
            Err(e) if matches!(e.code, "node_missing" | "ambiguous_path") => {
                return Ok((0, Vec::new()));
            }
            Err(e) => return Err(e),
        };
        // 以真实父子关系确认叶目录，旧快照上的展开标记可能缺失。
        if !conn
            .prepare_cached("SELECT 1 FROM directory WHERE snapshot=?1 AND parent_id=?2")?
            .exists(params![id, node.id])?
        {
            return direct_page(
                conn,
                &schema,
                id,
                Path::new(&node.path),
                Some(node.id),
                (
                    "bytes DESC,name COLLATE NOCASE,name,rowid",
                    Some("bytes ASC,name COLLATE NOCASE DESC,name DESC,rowid DESC"),
                ),
                (offset, max),
            );
        }
        let source = subtree_source(conn, &schema)?;
        // 顺便统计大文件数，整页都在这个范围时只对每个父目录的索引前段排序。
        let (total, large) = conn.query_row(
            &format!(
                "{SUBTREE} SELECT COUNT(*),COUNT(*) FILTER (WHERE f.bytes>=1048576) FROM {source}"
            ),
            params![id, node.id],
            |r| Ok((r.get(0)?, r.get::<_, u32>(1)?)),
        )?;
        (Some(node.id), SUBTREE, source, total, large)
    };
    if offset >= total || max == 0 {
        return Ok((total, Vec::new()));
    }

    // 只给当页文件关联父目录的原始路径，排序时不携带整条路径。
    let needed = max.min(total - offset);
    let query = |source: &str, count: u32| -> Result<Vec<NativeRow>> {
        let order = "f.bytes DESC,f.name COLLATE NOCASE,f.parent_id,f.name,f.rowid";
        // 末页从反方向选取，所有并列键一同反转，外层再按原顺序返回。
        let tail = count - offset - needed;
        let (pick, skip) = if tail < offset {
            (
                "f.bytes ASC,f.name COLLATE NOCASE DESC,f.parent_id DESC,f.name DESC,f.rowid DESC",
                tail,
            )
        } else {
            (order, offset)
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT f.name,f.bytes,f.modified,f.attrs,d.native
             FROM ({tree} SELECT f.rowid AS fid
                   FROM {source} ORDER BY {pick} LIMIT ?3 OFFSET ?4) hit
             CROSS JOIN {schema}.file f ON f.rowid=hit.fid
             LEFT JOIN directory d ON d.id=f.parent_id AND d.snapshot=f.snapshot
             ORDER BY {order}"
        ))?;
        let rows = stmt
            .query_map(params![id, root, needed, skip], |row| {
                let native: Option<Vec<u8>> = row.get(4)?;
                let name: String = row.get(0)?;
                file_row(row, joined_file_path(&info.scope, native.as_deref(), &name))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    };
    if large >= offset + needed
        || (root.is_none()
            && offset <= total - offset - needed
            && has_schema_index(conn, &schema, "file_large")?)
    {
        // 卷根未统计大文件数，只从前端试取，少一条也要按完整范围重新查询。
        let count = if root.is_none() { total } else { large };
        let page = query(&format!("{source} AND f.bytes>=1048576"), count)?;
        if page.len() == needed as usize {
            return Ok((total, page));
        }
    }
    let rows = if root.is_none() && schema != "main" {
        query(
            &format!("{schema}.file f NOT INDEXED WHERE f.snapshot=?1"),
            total,
        )?
    } else {
        query(&source, total)?
    };
    Ok((total, rows))
}

pub fn rollup_targets(conn: &Connection, id: i64) -> Result<RollupSizes> {
    files::bind(conn, id)?;
    let capacity = snapshot(conn, id)?.count.min(MAX_ROWS) as usize;
    read_rollup_targets(conn, id, capacity)
}

pub fn publish_rollup(
    conn: &mut Connection,
    id: i64,
    revision: u32,
    sizes: RollupSizes,
) -> Result<()> {
    // 大向量的生命周期应止于计算阶段，发布时只需 ID 与汇总值。
    let mut sizes = sizes.into_nodes();
    // 空索引和未匹配到任何快照目录的索引都无法证明整卷目录为空。
    if !sizes.is_empty() && sizes.iter().all(|size| size.known_files == 0) {
        return Err(Error::new(
            "rollup_empty",
            "文件索引中没有可用于补算的大小，已保留原结果。请检查 Everything 的索引范围。",
        ));
    }
    // Row ID order keeps writes local on the directory b-tree.
    sizes.sort_unstable_by_key(|size| size.node_id);
    let info = snapshot(conn, id)?;
    if info.revision != revision || !info.can_rollup() {
        return Err(Error::new("snapshot_stale", "快照在汇总期间已变化"));
    }
    let detached = files::file(conn, id)?.is_some();
    files::revise(
        conn,
        &info,
        |tx| {
            let mut update = tx.prepare_cached(
            "UPDATE main.directory SET bytes=?2,size_state=CASE WHEN ?4 THEN 'rolled_up' ELSE 'partial' END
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
            if detached {
                save_summaries(tx, id)?;
            }
            Ok(tx.query_row("SELECT COUNT(*) FROM main.directory WHERE snapshot=?1 AND (bytes IS NULL OR size_state='partial')",[id],|r|r.get::<_,i64>(0))?)
        },
        |tx, missing| {
            clear_main_cache(tx, id)?;
            tx.execute("UPDATE snapshot SET size_indexed=1,revision=revision+1,
            size_source=CASE WHEN size_source='none' THEN 'everything_file_rollup' ELSE size_source END,
            missing_size_count=?2 WHERE id=?1",params![id,missing])?;
            Ok(())
        },
    )
}

const SAVE_CANDIDATE: &str = "INSERT INTO evidence_candidate(snapshot,evidence,software,name)
    VALUES (?1,?2,?3,?4) ON CONFLICT(evidence,software) DO NOTHING";

pub fn reclassify(
    conn: &mut Connection,
    id: i64,
    rules: &Rules,
    mut progress: impl FnMut(u32) -> Result<()>,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let info = snapshot(conn, id)?;
    if !info.current || info.state != "complete" {
        return Err(Error::new(
            "reclassify_snapshot",
            "仅可重新识别当前完整快照",
        ));
    }
    let detached = files::file(conn, id)?.is_some();
    files::revise(
        conn,
        &info,
        |tx| {
            {
                let mut read = tx.prepare(
            "SELECT id,native,attrs FROM main.directory WHERE snapshot=?1 AND id>?2 ORDER BY id LIMIT 2048",
        )?;
                let mut save_evidence = tx.prepare(
            "INSERT INTO main.explanation(snapshot,value) VALUES (?1,?2) ON CONFLICT(snapshot,value) DO NOTHING",
        )?;
                let mut evidence_ids = HashMap::new();
                let mut lookup =
                    tx.prepare("SELECT id FROM main.explanation WHERE snapshot=?1 AND value=?2")?;
                let mut update = tx.prepare(
                    "UPDATE main.directory SET attribution=?3,
                purpose=?4,owner_level=?5,system_scope=?6,junk_class=?7,deletability=?8
             WHERE snapshot=?1 AND id=?2",
                )?;
                let mut candidate = tx.prepare(SAVE_CANDIDATE)?;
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
                            let key: i64 =
                                lookup.query_row(params![id, value], |row| row.get(0))?;
                            for item in &out.candidates {
                                candidate.execute(params![id, key, item.id, item.name])?;
                            }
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
                        last = node;
                        done += 1;
                    }
                }
            }
            tx.execute(
                "DELETE FROM main.explanation WHERE snapshot=?1 AND id NOT IN
             (SELECT attribution FROM main.directory WHERE snapshot=?1)",
                [id],
            )?;
            if detached {
                capture::Counts::read(tx, "main")?.save(tx, "main")?;
                save_summaries(tx, id)?;
            }
            Ok(())
        },
        |tx, ()| {
            clear_main_cache(tx, id)?;
            tx.execute("DELETE FROM candidate WHERE snapshot=?1", [id])?;
            tx.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])?;
            search_blocks::advance(tx, id, info.revision)?;
            publish()
        },
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct View {
    pub parent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_through: Option<i64>,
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

impl View {
    fn development_artifacts(&self) -> bool {
        // 这两种用途本身就满足开发环境筛选，无需再查询软件分类。
        self.mode == Mode::Development
            && matches!(self.purpose, Some(Purpose::BuildOutput | Purpose::DependencyStore))
    }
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

pub(crate) fn native(conn: &Connection, id: i64, node: i64) -> Result<Vec<u8>> {
    files::bind(conn, id)?;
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
fn read_directory_row(row: &Row<'_>, detailed: bool) -> Result<Directory> {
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

type FilterParams = Vec<(&'static str, rusqlite::types::Value)>;
fn directory_filter(
    conn: &Connection,
    info: &Snapshot,
    schema: &str,
    view: &View,
) -> Result<(String, FilterParams)> {
    if view.search.encode_utf16().count() > 256
        || view.software.as_ref().is_some_and(|s| s.len() > 1024)
    {
        return Err(Error::new("limits", "搜索最多 256 个 UTF-16 单元"));
    }
    let id = info.id;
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
    if let Some(cutoff) = view.modified_through {
        sql.push_str(" AND d.modified BETWEEN 1 AND :cutoff");
        args.push((":cutoff", cutoff.into()));
    }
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
        if stored_owners(conn, schema)? {
            sql.push_str(&format!(
                " AND d.id IN (SELECT n.node FROM {schema}.owner_key k
                 JOIN {schema}.owner_node n ON n.owner=k.id WHERE k.product=:software)"
            ));
        } else {
            prepare_owners(conn, info)?;
            sql.push_str(" AND d.id IN (SELECT node FROM software_owner WHERE product=:software)");
        }
        args.push((":software", software.clone().into()));
    }
    if view.mode == Mode::Development && !view.development_artifacts() {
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    pub path: String,
    node: i64,
    pub count: usize,
    pub incomplete: bool,
    pub bytes: Option<String>,
}

// 汇总按 UTF-16LE 路径加分隔符排序。一次留足两个字节，避免每条路径追加时容量翻倍。
fn summary_path(row: &Row<'_>, column: usize) -> Result<Vec<u8>> {
    let native = row
        .get_ref(column)?
        .as_blob()
        .map_err(|_| Error::new("database", "目录路径格式错误"))?;
    let mut path = Vec::with_capacity(native.len() + 2);
    path.extend_from_slice(native);
    Ok(path)
}

fn compute_project_usage(conn: &Connection, id: i64, schema: &str) -> Result<Vec<ProjectUsage>> {
    // 独立快照的用途索引已经包含行号。先取行号再顺序读长路径，避免按大小随机回表。
    let filter = if schema == "main" {
        "purpose IN ('dependency_store','build_output')".to_owned()
    } else {
        format!("id IN (SELECT id FROM {schema}.directory WHERE purpose IN ('dependency_store','build_output'))")
    };
    // 不在 SQLite 中 ORDER BY，拉取后在 Rust 内存中按附加结尾分隔符的 UTF-16LE 路径排序。
    let sql = format!(
        "SELECT id,native,bytes,size_state FROM {schema}.directory
         WHERE snapshot=?1 AND {filter}"
    );
    let mut entries = Vec::<(Vec<u8>, i64, Option<u64>, bool)>::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let node: i64 = row.get(0)?;
            let mut native = summary_path(row, 1)?;
            native.extend_from_slice(&[92, 0]);
            let bytes: Option<u64> = row.get(2)?;
            let partial = bytes.is_none() || row.get::<_, String>(3)? == "partial";
            entries.push((native, node, bytes, partial));
        }
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut projects = HashMap::<PathBuf, (i64, usize, bool, Option<u128>)>::new();
    let mut covered = Vec::new();
    for (path_with_sep, node, bytes, partial) in entries {
        let native = &path_with_sep[..path_with_sep.len() - 2];
        if !covered.is_empty() && native.starts_with(&covered) {
            continue;
        }
        let path = decode(native);
        let Some(parent) = path.parent() else {
            continue;
        };
        let entry = projects
            .entry(parent.to_owned())
            .or_insert((node, 0, false, None));
        entry.1 += 1;
        entry.2 |= partial;
        if let Some(bytes) = bytes {
            *entry.3.get_or_insert(0) += u128::from(bytes);
        }
        covered = path_with_sep;
    }
    // 已按父项目汇总，各组相互独立。限长堆只保存展示所需的前一百名。
    let mut top = std::collections::BinaryHeap::new();
    for (path, (node, count, incomplete, bytes)) in projects {
        top.push((std::cmp::Reverse(bytes), path, node, count, incomplete));
        if top.len() > 100 {
            top.pop();
        }
    }
    Ok(top
        .into_sorted_vec()
        .into_iter()
        .map(
            |(std::cmp::Reverse(bytes), path, node, count, incomplete)| ProjectUsage {
                path: display_limit(path.to_string_lossy().into_owned()),
                node,
                count,
                incomplete,
                bytes: bytes.map(|value| value.to_string()),
            },
        )
        .collect())
}

pub(super) fn save_project_summary(conn: &Connection, id: i64) -> Result<()> {
    let payload = compute_project_usage(conn, id, "main")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS main.project_summary(
             slot INTEGER PRIMARY KEY, version INTEGER NOT NULL, value TEXT NOT NULL);",
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO main.project_summary(slot,version,value) VALUES(1,?1,?2)",
        params![PROJECT_CACHE_VER, wire(&payload)?],
    )?;
    Ok(())
}

pub fn project_usage(conn: &Connection, id: i64, revision: u32) -> Result<Vec<ProjectUsage>> {
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    if info.revision != revision || info.state != "complete" {
        return Err(Error::new("snapshot_stale", "请重新选择完整快照"));
    }
    if schema != "main" && has_schema_table(conn, &schema, "project_summary")? {
        let raw: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT value FROM {schema}.project_summary WHERE slot=1 AND version=?1"
                ),
                [PROJECT_CACHE_VER],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cached) = raw.and_then(|s| serde_json::from_str(&s).ok()) {
            return Ok(cached);
        }
    }
    if let Some(cached) =
        read_main_cache::<Vec<ProjectUsage>>(conn, id, PROJECT_CACHE_KIND, PROJECT_CACHE_VER)?
    {
        return Ok(cached);
    }
    let result = compute_project_usage(conn, id, &schema)?;
    write_main_cache(conn, &info, PROJECT_CACHE_KIND, PROJECT_CACHE_VER, &result);
    Ok(result)
}

pub fn page(
    conn: &Connection,
    id: i64,
    revision: u32,
    view: View,
    cursor: Option<Cursor>,
    limit: u32,
) -> Result<Page> {
    page_from(conn, id, revision, view, cursor, limit, &mut None)
}

fn page_from(
    conn: &Connection,
    id: i64,
    revision: u32,
    view: View,
    cursor: Option<Cursor>,
    limit: u32,
    position: &mut Option<search_blocks::Position>,
) -> Result<Page> {
    let schema = files::bind(conn, id)?;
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
    let mut force_no_ids_first = false;
    let index = if view.parent.is_some() || view.mode == Mode::Branch {
        match view.sort {
            Sort::Name => " INDEXED BY directory_parent_name",
            Sort::Largest => " INDEXED BY directory_parent_size",
            _ => "",
        }
    } else if schema != "main" {
        let unfiltered = view.search.trim().is_empty()
            && view.software.is_none()
            && view.purpose.is_none()
            && view.system_scope.is_none()
            && view.deletability.is_none()
            && !view.system_only
            && !view.missing_size;
        let simple_sort = unfiltered && view.sort == Sort::Largest;
        if view.missing_size && has_schema_index(conn, &schema, "directory_missing")? {
            " INDEXED BY directory_missing"
        } else if unfiltered
            && view.mode == Mode::All
            && view.junk_class.is_none()
            && view.modified_through.is_none()
        {
            // 无额外筛选时只需按索引取一页，再为同值的目录按名称和 ID 排序。
            match view.sort {
                Sort::Largest | Sort::Smallest if info.missing_size_count < info.count
                    && has_schema_index(conn, &schema, "directory_size")? => " INDEXED BY directory_size",
                Sort::Newest | Sort::Oldest if has_schema_index(conn, &schema, "directory_modified")? =>
                    " INDEXED BY directory_modified",
                Sort::Name | Sort::NameDesc if has_schema_index(conn, &schema, "directory_name")? =>
                    " INDEXED BY directory_name",
                _ => "",
            }
        } else if (view.mode == Mode::All || view.development_artifacts())
            && view.purpose.is_some()
            && view.sort == Sort::Largest
            && view.search.trim().is_empty()
            && view.software.is_none()
            && has_schema_index(conn, &schema, "directory_purpose_size")?
        {
            // 按单个用途浏览时，索引已按占用、名称和 ID 排好序。
            force_no_ids_first = true;
            " INDEXED BY directory_purpose_size"
        } else if simple_sort
            && view.mode == Mode::Junk
            && view.junk_class.is_none()
            && has_schema_index(conn, &schema, "directory_junk_size")?
        {
            force_no_ids_first = true;
            " INDEXED BY directory_junk_size"
        } else if simple_sort
            && view.mode == Mode::Junk
            && view.junk_class.is_some()
            && has_schema_index(conn, &schema, "directory_junk_class_size")?
        {
            force_no_ids_first = true;
            " INDEXED BY directory_junk_class_size"
        } else if simple_sort
            && view.mode == Mode::Development
            && has_schema_index(conn, &schema, "directory_purpose_size")?
            && has_schema_index(conn, &schema, "directory_attribution")?
        {
            ""
        } else if view.mode != Mode::All
            || view.purpose.is_some()
            || view.system_scope.is_some()
            || view.junk_class.is_some()
            || view.deletability.is_some()
            || view.system_only
            || view.missing_size
            || view.software.is_some()
        {
            // 罕见分类按大小逐行回表会重复读取大量页。按库内行序过滤后只排序命中的行。
            " NOT INDEXED"
        } else {
            ""
        }
    } else {
        ""
    };
    let (filter, mut args) = directory_filter(conn, &info, &schema, &view)?;
    let search = view.search.trim().to_lowercase();
    let largest_search = !search.is_empty()
        && view.mode == Mode::All
        && view.parent.is_none()
        && view.sort == Sort::Largest
        && view.software.is_none()
        && info.count > SEARCH_WINDOW;
    // The preordered blocks contain every directory. Applying another filter after
    // taking a page would drop matches and advance the cursor by the wrong amount.
    let search_only = view.modified_through.is_none()
        && view.purpose.is_none()
        && !view.missing_size
        && !view.system_only
        && view.system_scope.is_none()
        && view.junk_class.is_none()
        && view.deletability.is_none();
    let hits = if largest_search && info.state == "complete" {
        let started = std::time::Instant::now();
        let ids = if search_only {
            search_blocks::lookup(conn, &info, &search, offset, limit, position)
        } else {
            // 叠加筛选时必须拿到全部文本命中，再过滤和分页。超过 256 KiB 行号预算则回退原查询。
            const MAX_HITS: u32 = 32_768;
            search_blocks::lookup(conn, &info, &search, 0, MAX_HITS, &mut None)
                .filter(|hits| hits.len() <= MAX_HITS as usize)
        };
        elapsed("search_blocks_us", started);
        if let Some(ids) = &ids {
            metric("search_block_hits", ids.len() as u64);
        }
        ids
    } else {
        None
    };
    let matching = if let Some(ids) = &hits {
        args.push((":hits", wire(ids)?.into()));
        " AND d.id IN (SELECT value FROM json_each(:hits))"
    } else if search.is_empty() {
        ""
    } else {
        args.push((":search", search.into()));
        " AND instr(d.search,:search)>0"
    };
    let order = match view.sort {
        Sort::Largest => " ORDER BY d.bytes DESC,d.name COLLATE NOCASE,d.id",
        Sort::Smallest => " ORDER BY d.bytes ASC NULLS LAST,d.name COLLATE NOCASE,d.id",
        Sort::Name => " ORDER BY d.name COLLATE NOCASE ASC,d.id",
        Sort::NameDesc => " ORDER BY d.name COLLATE NOCASE DESC,d.id",
        Sort::Deletability => {
            " ORDER BY CASE d.deletability WHEN 'deletable' THEN 0
            WHEN 'conditional_delete' THEN 1 WHEN 'official_tool_only' THEN 2
            WHEN 'do_not_delete' THEN 4 ELSE 3 END,d.bytes DESC,d.id"
        }
        Sort::Newest => " ORDER BY d.modified DESC,d.name COLLATE NOCASE,d.id",
        Sort::Oldest => " ORDER BY d.modified ASC NULLS LAST,d.name COLLATE NOCASE,d.id",
    };
    let sql_offset = if hits.is_some() && search_only { 0 } else { offset };
    args.extend([
        (":limit", (limit + 1).into()),
        (":offset", sql_offset.into()),
    ]);
    let args: Vec<_> = args
        .iter()
        .map(|(key, value)| (*key, value as &dyn rusqlite::ToSql))
        .collect();
    let query = |index: &str, predicate: &str, ids_first: bool| -> Result<_> {
        let sql = if ids_first {
            // 只给排序器传递 ID 和排序键。外层最多取一页加一行，避免深页重复搬运路径和解释。
            format!("WITH hit AS MATERIALIZED (SELECT d.id FROM {schema}.directory d{index}{filter}{predicate}{order} LIMIT :limit OFFSET :offset)
                 SELECT {FIELDS} FROM hit CROSS JOIN {schema}.directory d ON d.id=hit.id {order}")
        } else {
            format!(
                "SELECT {FIELDS} FROM {schema}.directory d{index}{filter}{predicate}{order} LIMIT :limit OFFSET :offset"
            )
        };
        let mut stmt = conn.prepare(&sql)?;
        let mut result = stmt.query(&*args)?;
        let mut items = Vec::new();
        let mut bytes = 0;
        let mut more = false;
        while let Some(row) = result.next()? {
            let dir = read_directory_row(row, false)?;
            bytes += wire(&dir)?.len();
            if items.len() >= limit as usize || (!items.is_empty() && bytes > PAGE_BYTES) {
                more = true;
                break;
            }
            items.push(dir);
        }
        Ok((items, more))
    };
    let (items, more) = if hits.is_some() {
        query(" NOT INDEXED", matching, !search_only)?
    } else if largest_search
        || (schema != "main"
            && view.sort == Sort::Largest
            && view.parent.is_none()
            && view.software.is_none()
            && !view.missing_size
            && (view.mode == Mode::Development && !view.development_artifacts()
                || view.mode == Mode::All && (view.system_only || view.modified_through.is_some()))
            && has_schema_index(conn, &schema, "directory_size")?)
    {
        // 只看大小索引头部。严格大于边界值，保证同大小的目录不会被切开。
        // 多找到一条才能确认当前页和游标，命中不足时从完整快照重新查询。
        let window = if view.system_only || view.mode == Mode::Development {
            4 * SEARCH_WINDOW
        } else {
            SEARCH_WINDOW
        };
        let leading = if offset < window && info.missing_size_count < info.count {
            Some(query(
                " INDEXED BY directory_size",
                &format!(
                    "{matching} AND d.bytes>coalesce((
                    SELECT bytes FROM {schema}.directory INDEXED BY directory_size
                    WHERE snapshot=:id ORDER BY bytes DESC LIMIT 1 OFFSET {window}),-1)"
                ),
                false,
            )?)
        } else {
            None
        };
        match leading {
            Some((rows, true)) => (rows, true),
            // 浅页稀有词顺序过滤，深页利用已有大小索引并保持同大小的名称和 ID 顺序。
            _ => query(
                if offset >= SEARCH_WINDOW
                    && index.is_empty()
                    && info.missing_size_count < info.count
                {
                    " INDEXED BY directory_size"
                } else {
                    " NOT INDEXED"
                },
                matching,
                true,
            )?,
        }
    } else {
        query(
            index,
            matching,
            !force_no_ids_first
                && (offset >= SEARCH_WINDOW
                    || (schema != "main" && view.mode != Mode::Branch && view.parent.is_none())),
        )?
    };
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

// 按卷隔离标注，避免同盘符的其他磁盘共享备注。
fn annotation_scope(info: &Snapshot) -> String {
    if info.volume_id.is_empty() || info.volume_id == "fixture" {
        info.scope.clone()
    } else {
        format!("{}|{}", info.scope, info.volume_id)
    }
}

pub struct Node {
    pub info: Snapshot,
    pub directory: Directory,
    pub native: Vec<u8>,
    pub saved: Option<SavedAnnotation>,
}
pub fn find_directory(conn: &Connection, id: i64, path: &str) -> Result<Directory> {
    locate_directory(conn, id, path, false)
}

pub fn locate_directory(
    conn: &Connection,
    id: i64,
    path: &str,
    exact_only: bool,
) -> Result<Directory> {
    files::bind(conn, id)?;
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
    } else if exact_only {
        return Err(Error::new("node_missing", "这份快照没有完全相同的路径"));
    } else {
        let mut stmt =
            conn.prepare("SELECT id FROM directory WHERE snapshot=?1 AND search=?2
                          AND substr(search,-16)=substr(?2,-16) LIMIT 2")?;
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
    let directory = read_directory_row(
        conn.prepare(&format!(
            "SELECT {FIELDS} FROM directory d WHERE d.id=?1 AND d.snapshot=?2"
        ))?
        .query(params![node, id])?
        .next()?
        .ok_or_else(|| Error::new("node_missing", "目录不属于这个快照"))?,
        true,
    )?;
    // 兼容旧版已核验的关联。新标注只在保存时所属的快照生效。
    let saved = conn.query_row("SELECT (a.snapshot=?3 OR EXISTS(SELECT 1 FROM annotation_link l
        WHERE l.snapshot=?3 AND l.native=a.native AND l.identity=a.identity)),revision,observed,value
        FROM annotation a WHERE scope=?1 AND native=?2", params![annotation_scope(&info),native,id], |row| {
        Ok((row.get::<_,bool>(0)?, row.get::<_,u32>(1)?, row.get::<_,u64>(2)?, row.get::<_,String>(3)?))
    }).optional()?;
    let saved = saved
        .map(|(confirmed, revision, observed, text)| -> Result<_> {
            Ok(SavedAnnotation {
                annotation: parse(text)?,
                revision,
                observed,
                needs_confirmation: !confirmed,
            })
        })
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
) -> Result<SavedAnnotation> {
    // 在写入事务中再次确认，避免保存时恰好有新快照发布。
    let tx = conn.transaction()?;
    let node = node(&tx, id, node_id)?;
    node.info.require_current()?;
    let revision = node.saved.as_ref().map_or(0, |a| a.revision);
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
    tx.execute("INSERT INTO annotation(scope,native,snapshot,revision,observed,value) VALUES (?1,?2,?3,?4,?5,?6)
        ON CONFLICT(scope,native) DO UPDATE SET snapshot=excluded.snapshot,revision=excluded.revision,observed=excluded.observed,value=excluded.value,identity=NULL",
        params![annotation_scope(&node.info),node.native,id,revision,observed,wire(&annotation)?])?;
    // 同一卷的其他快照也会读取这份标注，需要同步失效旧的筛选、详情和导出。
    {
        // 同卷历史保守失效，不逐个打开历史文件。一个离线快照不能阻止当前卷写入备注。
        let mut changed = tx.prepare(
            "UPDATE snapshot SET revision=revision+1
             WHERE scope=?1 AND volume_id=?2 AND state='complete'
             RETURNING id,revision-1",
        )?;
        let mut rows = changed.query(params![node.info.scope, node.info.volume_id])?;
        while let Some(row) = rows.next()? {
            search_blocks::advance(&tx, row.get(0)?, row.get(1)?)?;
        }
    }
    tx.commit()?;
    Ok(SavedAnnotation {
        annotation,
        revision,
        observed,
        needs_confirmation: false,
    })
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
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
#[derive(Clone, Serialize, Deserialize)]
struct PersistedSoftwareSummary {
    groups: Vec<(String, String, u32)>,
    group_bytes: Vec<GroupBytes>,
    software_purposes: HashMap<String, Vec<PurposeUsage>>,
    snapshot_registered: Vec<String>,
    path_only: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedClassSummary {
    system_scope: Vec<(SystemScope, u32)>,
    junk_class: Vec<(JunkClass, u32)>,
    deletability: Vec<(Deletability, u32)>,
    top_candidate_bytes: Option<String>,
    top_candidate_count: u32,
    top_candidates_missing_size: u32,
}

pub fn summary(conn: &Connection, id: i64, software: bool) -> Result<Summary> {
    if software {
        phase("owners_start");
    }
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    if software
        && let Some(cached) = read_software_summary_cache(conn, id, &schema, &info)?
    {
        phase("owners_end");
        return Ok(Summary {
            snapshot: info,
            groups: cached.groups,
            group_bytes: cached.group_bytes,
            path_only: cached.path_only,
            snapshot_registered: cached.snapshot_registered,
            registered: HashMap::new(),
            catalog_incomplete: false,
            software_purposes: cached.software_purposes,
            coverage: COVERAGE,
        });
    }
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
        let sql = if schema == "main" {
            "SELECT purpose,purpose,COUNT(*) FROM directory WHERE snapshot=?1 GROUP BY purpose ORDER BY COUNT(*) DESC,purpose".to_owned()
        } else {
            format!(
                "SELECT tag,tag,n FROM {schema}.totals WHERE kind='purpose' AND ?1>0 ORDER BY n DESC,tag"
            )
        };
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let snapshot_registered: Vec<String> = if software {
        conn.prepare("SELECT DISTINCT product FROM owner_map WHERE source LIKE 'uninstall:%' OR source LIKE 'package:%'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    let path_only: Vec<String> = if software {
        conn.prepare(
            "SELECT product FROM (SELECT source,product FROM owner_map UNION ALL SELECT source,product FROM scoped_owner) GROUP BY product HAVING MIN(source LIKE 'path:%')=1",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    if software && info.state == "complete" {
        let payload = PersistedSoftwareSummary {
            groups: groups.clone(),
            group_bytes: group_bytes.clone(),
            software_purposes: software_purposes.clone(),
            snapshot_registered: snapshot_registered.clone(),
            path_only: path_only.clone(),
        };
        write_main_cache(conn, &info, SOFTWARE_CACHE_KIND, SOFTWARE_CACHE_VER, &payload);
    }
    if software {
        phase("owners_end");
    }
    Ok(Summary {
        snapshot: info,
        groups,
        group_bytes,
        software_purposes,
        registered: HashMap::new(),
        catalog_incomplete: false,
        snapshot_registered,
        path_only,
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
    purposes: HashMap<u32, (u32, Option<u128>)>,
}

// 按路径而非按产品维护祖先栈，跨产品嵌套时也只分配一次。
struct UsageFrame {
    path: Vec<u8>,
    prod_idx: u32,
    purp_idx: u32,
    remaining: u128,
}

impl UsageFrame {
    fn finish(self, groups: &mut [SoftwareUsage]) {
        let group = &mut groups[self.prod_idx as usize];
        *group.total.get_or_insert(0) += self.remaining;
        let bucket = group
            .purposes
            .get_mut(&self.purp_idx)
            .expect("known purpose");
        *bucket.1.get_or_insert(0) += self.remaining;
    }
}

struct SoftwareSizedRow {
    path: Vec<u8>,
    node: i64,
    prod_idx: u32,
    purp_idx: u32,
    bytes: u64,
}

#[derive(Default)]
struct SoftwareAggregator {
    prod_ids: HashMap<String, u32>,
    products: Vec<String>,
    purp_ids: HashMap<String, u32>,
    purposes: Vec<String>,
    usage: Vec<SoftwareUsage>,
    sized: Vec<SoftwareSizedRow>,
}

impl SoftwareAggregator {
    fn add(
        &mut self,
        product: &str,
        title: &str,
        purpose: &str,
        node: i64,
        bytes: Option<u64>,
        mut native: Vec<u8>,
    ) {
        let prod_idx = if let Some(&idx) = self.prod_ids.get(product) {
            idx
        } else {
            let idx = self.products.len() as u32;
            self.products.push(product.to_owned());
            self.prod_ids.insert(product.to_owned(), idx);
            self.usage.push(SoftwareUsage::default());
            idx
        };
        let purp_idx = if let Some(&idx) = self.purp_ids.get(purpose) {
            idx
        } else {
            let idx = self.purposes.len() as u32;
            self.purposes.push(purpose.to_owned());
            self.purp_ids.insert(purpose.to_owned(), idx);
            idx
        };
        let group = &mut self.usage[prod_idx as usize];
        if group.count == 0 || title < group.title.as_str() {
            group.title.clear();
            group.title.push_str(title);
        }
        group.count += 1;
        group.purposes.entry(purp_idx).or_default().0 += 1;
        if let Some(bytes) = bytes {
            native.extend_from_slice(&[92, 0]);
            self.sized.push(SoftwareSizedRow {
                path: native,
                node,
                prod_idx,
                purp_idx,
                bytes,
            });
        }
    }

    fn finish(mut self) -> (Vec<GroupBytes>, HashMap<String, Vec<PurposeUsage>>) {
        // A trailing separator sorts each known ancestor immediately before its descendants.
        // native 是 UTF-16LE。以原始路径和反斜杠的字节排序，避免 App 与 app 的子树交错。
        self.sized
            .sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.node.cmp(&b.node)));
        let mut ancestors = Vec::<UsageFrame>::new();
        for row in self.sized {
            while ancestors.last().is_some_and(|frame| {
                row.path.len() <= frame.path.len() || !row.path.starts_with(&frame.path)
            }) {
                ancestors.pop().unwrap().finish(&mut self.usage);
            }
            // 递归大小已包含子项。将子目录的份额从最近的已知父项转给子项用途。
            // 快照大小不一致时最多分配父项余额，避免兄弟目录合计超过父目录。
            let mut remaining = u128::from(row.bytes);
            if let Some(parent) = ancestors.last_mut() {
                remaining = remaining.min(parent.remaining);
                parent.remaining -= remaining;
            }
            ancestors.push(UsageFrame {
                path: row.path,
                prod_idx: row.prod_idx,
                purp_idx: row.purp_idx,
                remaining,
            });
        }
        for frame in ancestors {
            frame.finish(&mut self.usage);
        }
        let mut groups = Vec::with_capacity(self.usage.len());
        let mut breakdown = HashMap::with_capacity(self.usage.len());
        for (prod_key, group) in self.products.into_iter().zip(self.usage) {
            groups.push((prod_key.clone(), group.title, group.count, group.total));
            let mut items: Vec<_> = group
                .purposes
                .into_iter()
                .map(|(purp_idx, (count, bytes))| (self.purposes[purp_idx as usize].clone(), count, bytes))
                .collect();
            items.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
            breakdown.insert(
                prod_key,
                items
                    .into_iter()
                    .map(|(purpose, count, bytes)| (purpose, count, bytes.map(|v| v.to_string())))
                    .collect(),
            );
        }
        groups.sort_unstable_by(|a, b| {
            b.3.cmp(&a.3)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        let group_bytes = groups
            .into_iter()
            .map(|(id, name, count, total)| (id, name, count, total.map(|bytes| bytes.to_string())))
            .collect();
        (group_bytes, breakdown)
    }
}

fn software_group_bytes(
    conn: &Connection,
    id: i64,
    breakdown: &mut HashMap<String, Vec<PurposeUsage>>,
) -> Result<Vec<GroupBytes>> {
    // CROSS JOIN 强制以 software_owner 为驱动表按主键点查 directory，避免误走 directory_search 和落盘排序。
    let mut stmt = conn.prepare(
        "SELECT m.product,m.title,CASE WHEN d.size_state<>'partial' THEN d.bytes END,d.native,m.node,d.purpose
         FROM software_owner m CROSS JOIN directory d ON d.id=m.node WHERE d.snapshot=?1",
    )?;
    let mut agg = SoftwareAggregator::default();
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let product: String = row.get(0)?;
        let title: String = row.get(1)?;
        let bytes: Option<u64> = row.get(2)?;
        let native = summary_path(row, 3)?;
        let node: i64 = row.get(4)?;
        let purpose: String = row.get(5)?;
        agg.add(&product, &title, &purpose, node, bytes, native);
    }
    let (groups, map) = agg.finish();
    *breakdown = map;
    Ok(groups)
}

fn resolve_owner_candidates(
    candidates: &[(String, String, String)],
    scores: Option<&HashMap<String, u8>>,
) -> Option<(String, String)> {
    if candidates.is_empty() {
        return None;
    }
    let first_prod = &candidates[0].1;
    if candidates.iter().all(|c| &c.1 == first_prod) {
        let title = candidates
            .iter()
            .map(|c| c.2.as_str())
            .min()
            .unwrap_or_default();
        return Some((first_prod.clone(), title.to_owned()));
    }
    let mut per_product: HashMap<&str, (u8, &str)> = HashMap::new();
    for (source, product, title) in candidates {
        let score = scores
            .and_then(|map| map.get(source.as_str()).copied())
            .unwrap_or(0);
        per_product
            .entry(product.as_str())
            .and_modify(|(best_score, best_title)| {
                if score > *best_score {
                    *best_score = score;
                }
                if title.as_str() < *best_title {
                    *best_title = title.as_str();
                }
            })
            .or_insert((score, title.as_str()));
    }
    let mut best_score = 0_u8;
    let mut best_count = 0_usize;
    let mut best_product = "";
    let mut best_title = "";
    for (product, (score, title)) in per_product {
        if best_count == 0 || score > best_score {
            best_score = score;
            best_count = 1;
            best_product = product;
            best_title = title;
        } else if score == best_score {
            best_count += 1;
        }
    }
    if best_count == 1 {
        Some((best_product.to_owned(), best_title.to_owned()))
    } else {
        Some(("shared:review".to_owned(), "归属待核对".to_owned()))
    }
}

fn parse_candidate_scores(value: &str) -> Result<HashMap<String, u8>> {
    #[derive(Deserialize)]
    struct RawCandidate {
        id: String,
        #[serde(default)]
        level: String,
    }
    #[derive(Deserialize)]
    struct RawExplanation {
        #[serde(default)]
        candidates: Vec<RawCandidate>,
    }
    let parsed: RawExplanation = serde_json::from_str(value)?;
    let mut map = HashMap::with_capacity(parsed.candidates.len());
    for c in parsed.candidates {
        let score = match c.level.as_str() {
            "strong_evidence" => 3,
            "supported" => 2,
            "heuristic" => 1,
            _ => 0,
        };
        map.entry(c.id)
            .and_modify(|s| {
                if score > *s {
                    *s = score;
                }
            })
            .or_insert(score);
    }
    Ok(map)
}

pub(crate) fn stored_owners(conn: &Connection, schema: &str) -> Result<bool> {
    // 局部更新会清除汇总。旧快照、旧算法或失效的映射必须走原有归属计算。
    Ok(schema != "main"
        && has_schema_table(conn, schema, "owner_node")?
        && has_schema_table(conn, schema, "owner_key")?
        && has_schema_table(conn, schema, "software_summary")?
        && conn.prepare(&format!(
            "SELECT 1 FROM {schema}.software_summary WHERE slot=1 AND version=?1"
        ))?.exists([SOFTWARE_CACHE_VER])?)
}

pub(super) fn save_software_summary(conn: &Connection, id: i64) -> Result<()> {
    struct EvidenceEntry {
        statics: Vec<(String, String, String)>,
        scoped: Vec<(String, &'static str)>,
        resolved: Option<(String, String)>,
        scores: Option<HashMap<String, u8>>,
    }
    let mut evidences: HashMap<i64, EvidenceEntry> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT evidence,software,name FROM main.evidence_candidate WHERE snapshot=?1",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let ev_id: i64 = row.get(0)?;
            let source: String = row.get(1)?;
            let label: String = row.get(2)?;
            let entry = evidences.entry(ev_id).or_insert_with(|| EvidenceEntry {
                statics: Vec::new(),
                scoped: Vec::new(),
                resolved: None,
                scores: None,
            });
            if let Some(vendor) = crate::ownership::scoped_vendor(&source, &label) {
                entry.scoped.push((source, vendor));
            } else if let Some((product, title)) = crate::ownership::identity(&source, &label) {
                entry.statics.push((source, product, title));
            }
        }
    }
    let mut need_json = HashSet::new();
    for (&ev_id, entry) in &mut evidences {
        if entry.scoped.is_empty() {
            if entry.statics.is_empty() {
                continue;
            }
            let first = &entry.statics[0].1;
            if entry.statics.iter().all(|c| &c.1 == first) {
                entry.resolved = resolve_owner_candidates(&entry.statics, None);
            } else {
                need_json.insert(ev_id);
            }
        } else {
            need_json.insert(ev_id);
        }
    }
    if !need_json.is_empty() {
        let mut stmt =
            conn.prepare("SELECT id,value FROM main.explanation WHERE snapshot=?1")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let ev_id: i64 = row.get(0)?;
            if !need_json.contains(&ev_id) {
                continue;
            }
            let value: String = row.get(1)?;
            let scores = parse_candidate_scores(&value)?;
            if let Some(entry) = evidences.get_mut(&ev_id) {
                if entry.scoped.is_empty() {
                    entry.resolved = resolve_owner_candidates(&entry.statics, Some(&scores));
                } else {
                    entry.scores = Some(scores);
                }
            }
        }
    }
    let mut agg = SoftwareAggregator::default();
    let mut seen_evidences: HashSet<i64> = HashSet::new();
    let mut registered_set: HashSet<String> = HashSet::new();
    let mut product_path_only: HashMap<String, bool> = HashMap::new();
    let mut combined: Vec<(String, String, String)> = Vec::new();
    {
        // 同一归属常覆盖数万个目录。按产品和标题去重，筛选与历史对比共用汇总的裁决。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS main.owner_key(id INTEGER PRIMARY KEY,product TEXT NOT NULL,title TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS main.owner_node(node INTEGER PRIMARY KEY,owner INTEGER NOT NULL);
             DELETE FROM main.owner_node;
             DELETE FROM main.owner_key;",
        )?;
        let mut keys = HashMap::new();
        let mut key = conn.prepare("INSERT INTO main.owner_key(product,title) VALUES(?1,?2)")?;
        let mut link = conn.prepare("INSERT INTO main.owner_node VALUES(?1,?2)")?;
        let mut stmt = conn.prepare(
            "SELECT id,attribution,CASE WHEN size_state<>'partial' THEN bytes END,native,purpose,search
             FROM main.directory NOT INDEXED WHERE snapshot=?1",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let node: i64 = row.get(0)?;
            let ev_id: i64 = row.get(1)?;
            let Some(entry) = evidences.get(&ev_id) else {
                continue;
            };
            if seen_evidences.insert(ev_id) {
                for (source, product, _) in &entry.statics {
                    if source.starts_with("uninstall:") || source.starts_with("package:") {
                        registered_set.insert(product.clone());
                    }
                    let is_path = source.starts_with("path:");
                    product_path_only
                        .entry(product.clone())
                        .and_modify(|flag| *flag &= is_path)
                        .or_insert(is_path);
                }
            }
            let scoped;
            let owner = if entry.scoped.is_empty() {
                entry.resolved.as_ref()
            } else {
                let search: String = row.get(5)?;
                combined.clear();
                combined.extend(entry.statics.iter().cloned());
                for (source, vendor) in &entry.scoped {
                    if let Some((product, title)) = crate::ownership::scoped_product(vendor, &search)
                    {
                        let is_path = source.starts_with("path:");
                        product_path_only
                            .entry(product.clone())
                            .and_modify(|flag| *flag &= is_path)
                            .or_insert(is_path);
                        combined.push((source.clone(), product, title));
                    }
                }
                scoped = resolve_owner_candidates(&combined, entry.scores.as_ref());
                scoped.as_ref()
            };
            let Some((product, title)) = owner else {
                continue;
            };
            let owner_id = match keys.entry((product.clone(), title.clone())) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    key.execute(params![product, title])?;
                    *e.insert(conn.last_insert_rowid())
                }
            };
            link.execute(params![node, owner_id])?;
            let bytes: Option<u64> = row.get(2)?;
            let native = summary_path(row, 3)?;
            let purpose = row
                .get_ref(4)?
                .as_str()
                .map_err(|_| Error::new("database", "目录用途格式错误"))?;
            agg.add(product, title, purpose, node, bytes, native);
        }
    }
    let (group_bytes, software_purposes) = agg.finish();
    let mut groups: Vec<_> = group_bytes
        .iter()
        .map(|(key, name, n, _)| (key.clone(), name.clone(), *n))
        .collect();
    groups.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
    let mut snapshot_registered: Vec<String> = registered_set.into_iter().collect();
    snapshot_registered.sort();
    let mut path_only: Vec<String> = product_path_only
        .into_iter()
        .filter_map(|(product, only_path)| only_path.then_some(product))
        .collect();
    path_only.sort();
    let payload = PersistedSoftwareSummary {
        groups,
        group_bytes,
        software_purposes,
        snapshot_registered,
        path_only,
    };
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS main.owner_lookup ON owner_node(owner);
         CREATE TABLE IF NOT EXISTS main.software_summary(
             slot INTEGER PRIMARY KEY, version INTEGER NOT NULL, value TEXT NOT NULL);",
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO main.software_summary(slot,version,value) VALUES(1,?1,?2)",
        params![SOFTWARE_CACHE_VER, wire(&payload)?],
    )?;
    Ok(())
}
pub fn snapshot_registered_products(conn: &Connection, id: i64) -> Result<Vec<String>> {
    files::bind(conn, id)?;
    let mut products = HashSet::new();
    let mut collect_from = |sql: &str| -> Result<()> {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let label: String = row.get(1)?;
            if crate::ownership::scoped_vendor(&source, &label).is_none()
                && let Some((product, _)) = crate::ownership::identity(&source, &label)
            {
                products.insert(product);
            }
        }
        Ok(())
    };
    collect_from(
        "SELECT DISTINCT software,name FROM candidate
         WHERE snapshot=?1 AND (software LIKE 'uninstall:%' OR software LIKE 'package:%')",
    )?;
    if supported_version(conn)? >= 8 {
        collect_from(
            "SELECT DISTINCT software,name FROM evidence_candidate
             WHERE snapshot=?1 AND (software LIKE 'uninstall:%' OR software LIKE 'package:%')",
        )?;
    }
    Ok(products.into_iter().collect())
}

#[derive(Clone, Serialize)]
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

    pub(super) fn populate(name: &str, rows: &[(&str, Option<i64>)]) -> (TestDir, Connection, i64) {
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
    fn cleanup_scan_keeps_exact_hints_and_excludes_overlaps_and_links() {
        let (_home, mut conn, id) = populate("cleanup", &[]);
        let mut catalog = crate::software::Catalog::default();
        catalog.roots.insert("Windows".into(), r"C:\Windows".into());
        catalog.roots.insert("LocalAppData".into(), r"C:\Local".into());
        catalog.roots.insert("RoamingAppData".into(), r"C:\Roaming".into());
        catalog.roots.insert("ProgramData".into(), r"C:\Shared".into());
        let rules = Rules::load(&catalog).unwrap();
        let mut paths = vec![
            r"C:\Roaming\Tencent\xwechat\log".to_owned(),
            r"C:\Roaming\Tencent\xwechat\log\log".to_owned(),
            r"C:\Roaming\Tencent\xwechat\radium\web\profiles\a\IndexedDB".to_owned(),
            r"C:\Local\Unknown\Cache".to_owned(),
            r"C:\Local\Blocked\EBWebView\Default\Cache".to_owned(),
            r"C:\Local\Blocked\EBWebView\Default\Cache\.git".to_owned(),
            r"C:\Local\Linked".to_owned(),
            r"C:\Local\Linked\EBWebView\Default\Cache".to_owned(),
            r"C:\Local\NVIDIA\DXCache".to_owned(),
            r"C:\Local\NVIDIA\DXCache\Nested".to_owned(),
            r"C:\Local\NVIDIA\DXCache-old\个人资料".to_owned(),
            r"C:\Shared\Lenovo\devicecenter\logs".to_owned(),
            r"C:\Shared\Lenovo\Other\logs".to_owned(),
            r"C:\Local\JetBrains\IDE\index".to_owned(),
            r"C:\Local\JetBrains\IDE\index\segments".to_owned(),
            r"C:\Local\JetBrains\IDE\log".to_owned(),
            r"C:\Local\JetBrains\IDE\log\.git".to_owned(),
            r"C:\Local\JetBrains\Other\index".to_owned(),
            r"C:\Local\JetBrains\Other\index\cloud".to_owned(),
            r"C:\Recovery\Customizations".to_owned(),
            r"C:\Windows\assembly\NativeImages_v4.0.30319_64".to_owned(),
            r"C:\Shared\Lenovo\LeAppStore\cicada".to_owned(),
            r"C:\Roaming\QQ\tmp\full".to_owned(),
            r"C:\Roaming\webcast_mate\WatchDog".to_owned(),
            r"C:\Local\WeGame\WeGameMiniLoader(55555)\log".to_owned(),
            r"C:\Local\WeGame\WeGameMiniLoader(55555)\tiny_dl\log".to_owned(),
            r"C:\Local\WeGame\WeGameMiniLoader(55555)\tiny_dl\downloads".to_owned(),
            r"C:\Shared\Lenovo\devicecenter\extends\cefcache\Cache".to_owned(),
            r"C:\Shared\Lenovo\devicecenter\extends\cefcache\Network".to_owned(),
            r"C:\Roaming\Tencent\WeMail\Cache".to_owned(),
            r"C:\Local\pnpm\store".to_owned(),
            r"C:\Local\pnpm\store\Cache".to_owned(),
        ];
        paths.extend((0..30).map(|i| format!(r"C:\Local\App{i}\EBWebView\Default\Cache")));
        let rows = paths.into_iter().map(|path| NativeRow {
            attributes: match path.as_str() {
                r"C:\Local\Linked" => Some(crate::inspect::ATTR_REPARSE_POINT),
                r"C:\Local\JetBrains\Other\index\cloud" => Some(crate::inspect::ATTR_OFFLINE),
                _ => None,
            },
            path: path.into(),
            bytes: Some(100),
            modified: None,
        }).collect();
        insert(&mut conn, id, prepare(r"C:\", rows, &rules, &[]).unwrap()).unwrap();
        // 模拟旧快照里有独立分类的嵌套缓存，以及尚未识别用途的日志。
        conn.execute(
            "UPDATE directory SET junk_class='rebuildable_cache',deletability='conditional_delete'
             WHERE name='Nested'", [],
        ).unwrap();
        conn.execute("UPDATE directory SET deletability='do_not_delete' WHERE name='个人资料'", []).unwrap();
        conn.execute(
            "UPDATE directory SET attribution=(SELECT attribution FROM directory WHERE name='Linked')
             WHERE name='logs'", [],
        ).unwrap();
        conn.execute(
            r"UPDATE directory SET junk_class='rebuildable_cache',deletability='conditional_delete'
             WHERE search='c:\local\pnpm\store\cache'", [],
        ).unwrap();
        let scan = cleanup::directory_candidates(&conn, id, &rules).unwrap();
        assert_eq!(scan.protected.len(), 3);
        assert!(scan.protected.iter().any(|d| d.path == r"C:\Local\pnpm\store"
            && d.attribution.classification.deletability == Deletability::OfficialToolOnly));
        assert!(!scan.candidates.iter().any(|d| d.path.contains(r"\pnpm\")));
        cleanup::index_cleanup(&conn).unwrap();
        let indexed = cleanup::directory_candidates(&conn, id, &rules).unwrap();
        let ids = |dirs: &[Directory]| dirs.iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(&indexed.protected), ids(&scan.protected));
        assert_eq!(ids(&indexed.candidates), ids(&scan.candidates));
        // 两种路径索引和无索引全量检查必须给出相同结果，尤其不能遗漏同名前缀下的保护项。
        conn.execute_batch(
            "DROP INDEX directory_protected;
             DROP INDEX directory_cleanup;
             CREATE INDEX directory_full_path ON directory(search);",
        )
        .unwrap();
        let full = cleanup::directory_candidates(&conn, id, &rules).unwrap();
        assert_eq!(ids(&full.protected), ids(&scan.protected));
        assert_eq!(ids(&full.candidates), ids(&scan.candidates));
        let scan = scan.candidates;
        assert_eq!(scan.len(), 39);
        assert_eq!(scan.iter().filter(|d| d.path.contains(r"\WeGame\")).count(), 2);
        assert!(scan.iter().any(|d| d.name == "WatchDog" && d.attribution.purpose == Purpose::Log));
        assert!(scan.iter().any(|d| d.path.ends_with(r"\extends\cefcache\Cache")));
        assert!(!scan.iter().any(|d| d.path.contains(r"\WeMail\") || matches!(d.name.as_str(), "Network" | "downloads")));
        assert!(scan.iter().any(|d| d.path == r"C:\Local\JetBrains\IDE\index"));
        assert!(scan.iter().any(|d| d.name == "full" && d.attribution.purpose == Purpose::Temporary));
        assert!(!scan.iter().any(|d| d.name == "cicada"));
        let old = scan.iter().find(|d| d.name == "logs").unwrap();
        assert_eq!(old.path, r"C:\Shared\Lenovo\devicecenter\logs");
        assert_eq!(old.attribution.purpose, Purpose::Log);
        assert_eq!(scan.iter().filter(|d| d.path.starts_with(r"C:\Local\App")).count(), 30);
        let log = scan.iter().find(|d| d.path == r"C:\Roaming\Tencent\xwechat\log").unwrap();
        assert_eq!(log.attribution.classification.deletability, Deletability::Unknown);
        assert!(scan.iter().any(|d| d.name == "DXCache"));
        // 同名前缀的兄弟目录不阻止命中，重新分类后的受保护子项必须立即排除父项。
        conn.execute("UPDATE directory SET deletability='do_not_delete' WHERE name='Nested'", []).unwrap();
        let updated = cleanup::directory_candidates(&conn, id, &rules).unwrap();
        assert!(!updated.candidates.iter().any(|d| d.name == "DXCache"));
        let installer = find_directory(&conn, id, r"C:\Shared\Lenovo\LeAppStore\cicada").unwrap();
        let file = |name: &str| StoredFile {
            parent_id: Some(installer.id), name: name.into(), bytes: Some(100), modified: None, attrs: Some(32),
        };
        insert_files(&mut conn, id, &[file("0123456789abcdef0123456789abcdef.exe")], true).unwrap();
        // 有完整文件索引后由原始安装包规则接管，目录候选不能重复计入。
        let packages = |conn: &Connection| {
            let report = cleanup_candidates(conn, id, &rules).unwrap();
            assert!(report.candidates.is_empty() && report.protected.is_empty());
            assert!(report.references.is_empty() && report.retained_files.is_empty());
            assert!(report.files.iter().all(|f| CleanupScan::recommendation(f).is_some()));
            report.files.iter().filter(|f| f.path.starts_with(&installer.path)
                && CleanupScan::recommendation(f) == Some(true)).count()
        };
        assert_eq!(packages(&conn), 1);
        insert_files(&mut conn, id, &[file("user.txt")], true).unwrap();
        assert_eq!(packages(&conn), 2);
    }

    #[test]
    fn cleanup_mixed_files_respect_snapshot_age_and_directory_boundaries() {
        let (_home, mut conn, id) = populate("file-review", &[]);
        let mut catalog = crate::software::Catalog::default();
        catalog.roots.insert("ProgramData".into(), r"C:\Shared".into());
        catalog.roots.insert("RoamingAppData".into(), r"C:\Roaming".into());
        let rules = Rules::load(&catalog).unwrap();
        let logs = r"C:\Shared\Intel\GCC";
        let emoji = r"C:\Roaming\Tencent\QQTempSys";
        let other = r"C:\Shared\Intel\GCC\Other";
        let nested = r"C:\Shared\Intel\GCC\Other\Nested";
        let beyond = r"C:\Shared\Intel\GCC\Other\Nested\Outside";
        let dirs = [logs, emoji, other, nested, beyond].into_iter().map(|path| NativeRow {
            path: path.into(), bytes: Some(100), attributes: Some(16), modified: None,
        }).collect();
        insert(&mut conn, id, prepare(r"C:\", dirs, &rules, &[]).unwrap()).unwrap();
        let end = 1_800_000_000_000_i64;
        let cutoff = end - 7 * 86_400_000;
        conn.execute("UPDATE snapshot SET finished=?1 WHERE id=?2", params![end, id]).unwrap();
        let file = |dir, name: &str, modified, attrs| StoredFile {
            parent_id: Some(find_directory(&conn, id, dir).unwrap().id),
            name: name.into(), bytes: Some(10), modified, attrs: Some(attrs),
        };
        let log = "GCC_SVC_LOG_2024-02-29.txt";
        let picture = "abcdefghijklmnopqrstuvw.jpg";
        let files = [
            file(logs, log, None, 32),
            file(logs, "gcc_svc_log_2025-02-29.txt", None, 32),
            file(logs, "gcc_svc_log_2025-01-01.txt", None, 0x400),
            file(logs, "IGCCSvc.db", None, 32),
            file(other, log, None, 32),
            file(nested, log, None, 32),
            file(beyond, log, None, 32),
            file(emoji, picture, Some(cutoff), 32),
            file(emoji, "abcdefghijklmnopqrstuvw.png", Some(cutoff + 1), 32),
            file(emoji, "abcdefghijklmnopqrstuvw.gif", None, 32),
            file(emoji, "abcdefghijklmnopqrstuvw.bmp", Some(end + 1), 32),
            file(emoji, "abcdefghijklmnopqrstuvw.exe", Some(cutoff), 32),
        ];
        let scan = |conn: &Connection| cleanup_candidates(conn, id, &rules).unwrap().files
            .into_iter().map(|f| PathBuf::from(f.path)).collect::<std::collections::BTreeSet<_>>();
        insert_files(&mut conn, id, &files, false).unwrap();
        assert!(scan(&conn).is_empty());
        insert_files(&mut conn, id, &[], true).unwrap();
        // Intel GCC 扩展规则递归两层。同名日志按路径区分，根目录的重复命中只计一次。
        let paths = scan(&conn);
        // QQTempSys 这一行只写了 *.*，不能从组名推断出额外的时间或后缀限制。
        let qq: std::collections::BTreeSet<_> = files[7..].iter()
            .map(|f| Path::new(emoji).join(&f.name)).collect();
        assert_eq!(paths, qq.iter().cloned().chain([
            Path::new(logs).join(log), Path::new(other).join(log),
            Path::new(logs).join("gcc_svc_log_2025-02-29.txt"), Path::new(nested).join(log),
        ]).collect());
        conn.execute("UPDATE directory SET attrs=1024 WHERE search=?1", [logs.to_lowercase()]).unwrap();
        assert_eq!(scan(&conn), qq);
    }

    #[test]
    fn cleanup_templates_respect_exclusions_age_and_reference_only_paths() {
        let (_home, mut conn, id) = populate("templates", &[]);
        let mut catalog = crate::software::Catalog::default();
        catalog.roots.insert("LocalAppData".into(), r"C:\Local".into());
        catalog.roots.insert("RoamingAppData".into(), r"C:\Roaming".into());
        catalog.roots.insert("ProgramData".into(), r"C:\Shared".into());
        let rules = Rules::load(&catalog).unwrap();
        let dumps = r"C:\Local\CrashDumps";
        let temp = r"C:\Shared\Kingsoft\KFC\Temp";
        let mail = r"C:\Roaming\Tencent\WeMail\Cache";
        let rows = [dumps, temp, mail].into_iter().map(|path| NativeRow {
            path: path.into(), bytes: Some(100), attributes: Some(16), modified: None,
        }).collect();
        insert(&mut conn, id, prepare(r"C:\", rows, &rules, &[]).unwrap()).unwrap();
        let end = 1_800_000_000_000_i64;
        let cutoff = end - 86_400_000;
        conn.execute("UPDATE snapshot SET finished=?1 WHERE id=?2", params![end, id]).unwrap();
        let file = |dir, name: &str, modified| StoredFile {
            parent_id: Some(find_directory(&conn, id, dir).unwrap().id),
            name: name.into(), bytes: Some(10), modified, attrs: Some(32),
        };
        let files = [
            file(dumps, "BocBankCore.exe.123.dmp", None), file(dumps, "other.DMP", None),
            file(temp, "old.tmp", Some(cutoff)), file(temp, "fresh.tmp", Some(cutoff + 1)),
            file(temp, "unknown.tmp", None), file(temp, "future.tmp", Some(end + 1)),
            file(mail, "invoice.pdf", None),
        ];
        insert_files(&mut conn, id, &files, false).unwrap();
        let scan = |conn: &Connection| cleanup_candidates(conn, id, &rules).unwrap();
        let partial = scan(&conn);
        assert!(partial.candidates.is_empty() && partial.references.is_empty() && partial.files.is_empty());
        insert_files(&mut conn, id, &[], true).unwrap();
        let report = scan(&conn);
        assert!(report.candidates.is_empty());
        assert!(report.references.is_empty());
        assert_eq!(report.files.len(), 3);
        assert!(report.retained.is_empty());
        assert!(report.files.iter().any(|f| f.name == "other.DMP"
            && f.attribution.classification.summary.contains("转储")));
        assert!(report.files.iter().any(|f| f.name == "invoice.pdf"
            && f.attribution.classification.summary == "企业邮箱缓存"));
        assert!(report.files.iter().any(|f| f.name == "old.tmp"));
        conn.execute("UPDATE file SET name='regular.dmp' WHERE name LIKE 'BocBankCore%'", []).unwrap();
        let report = scan(&conn);
        assert!(!report.candidates.iter().any(|d| d.path == dumps));
        assert_eq!(report.files.len(), 4);
        conn.execute("UPDATE file SET name='invoice.pdf' WHERE name='regular.dmp'", []).unwrap();
        let report = scan(&conn);
        assert!(!report.candidates.iter().any(|d| d.path == dumps));
        assert!(report.files.iter().all(|f| f.path != format!(r"{dumps}\invoice.pdf")));
    }

    #[test]
    fn cleanup_extended_keeps_only_matching_files_without_promoting_directories() {
        let installer = r"C:\Local\meitu\xiuxiu\installer";
        let deeper = r"C:\Local\meitu\xiuxiu\installer\old";
        let music = r"C:\Roaming\kugou8";
        let (_home, mut conn, id) = populate("cleanup-extended", &[
            (installer, Some(80)), (deeper, Some(10)), (music, Some(10)),
        ]);
        let mut catalog = crate::software::Catalog::default();
        catalog.roots.insert("LocalAppData".into(), r"C:\Local".into());
        catalog.roots.insert("RoamingAppData".into(), r"C:\Roaming".into());
        let rules = Rules::load(&catalog).unwrap();
        let file = |dir, name: &str, attrs| StoredFile {
            parent_id: Some(find_directory(&conn, id, dir).unwrap().id),
            name: name.into(), bytes: Some(10), modified: None, attrs: Some(attrs),
        };
        let files = [
            file(installer, "InstallerABC.EXE", 32),
            file(installer, "other.exe", 32),
            file(installer, "Installer中文.exe", 32),
            file(installer, "Installer中文.zip", 32),
            file(installer, "myInstallerABC.exe", 32),
            file(installer, "Installer23.exe", 0x400), file(deeper, "Installer21.exe", 32),
            file(music, "个人资料.txt", 32),
        ];
        insert_files(&mut conn, id, &files, true).unwrap();
        let scan = cleanup_candidates(&conn, id, &rules).unwrap();
        assert!(scan.candidates.is_empty() && scan.retained.is_empty());
        let mut names: Vec<_> = scan.files.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["InstallerABC.EXE", "Installer中文.exe"]);
        assert!(scan.files.iter().all(|f| CleanupScan::recommendation(f) == Some(true)));
    }

    #[test]
    fn updater_scan_requires_known_layout_and_counts_pending_once() {
        let (_home, mut conn, id) = populate("updater-scan", &[]);
        let mut catalog = crate::software::Catalog::default();
        catalog.roots.insert("LocalAppData".into(), r"C:\Local".into());
        let rules = Rules::load(&catalog).unwrap();
        let root = r"C:\Local\openfilm-desktop-updater";
        let pending = r"C:\Local\openfilm-desktop-updater\pending";
        let dirs = [root, pending].into_iter().map(|path| NativeRow {
            path: path.into(), bytes: Some(100), attributes: Some(16), modified: None,
        }).collect();
        insert(&mut conn, id, prepare(r"C:\", dirs, &rules, &[]).unwrap()).unwrap();
        let root_id = find_directory(&conn, id, root).unwrap().id;
        let pending_id = find_directory(&conn, id, pending).unwrap().id;
        let scan = |conn: &Connection| cleanup::directory_candidates(conn, id, &rules).unwrap()
            .candidates.into_iter().map(|d| d.id).collect::<Vec<_>>();
        let file = |parent, name: &str| StoredFile {
            parent_id: Some(parent), name: name.into(), bytes: Some(50), modified: None, attrs: Some(32),
        };
        insert_files(&mut conn, id, &[file(pending_id, "Setup.exe")], true).unwrap();
        assert_eq!(scan(&conn), [pending_id]);
        insert_files(&mut conn, id, &[file(root_id, "installer.exe")], false).unwrap();
        assert_eq!(scan(&conn), [pending_id]);
        assert!(cleanup::directory_candidates(&conn, id, &rules).unwrap().candidate_files.is_empty());
        insert_files(&mut conn, id, &[file(root_id, "current.blockmap")], true).unwrap();
        assert_eq!(scan(&conn), [root_id]);
        let report = cleanup::directory_candidates(&conn, id, &rules).unwrap();
        let files = &report.candidate_files[&root_id];
        assert_eq!((files.known_files, files.unknown_files, files.known_sum), (3, 0, 150));
        insert_files(&mut conn, id, &[file(root_id, "notes.txt")], true).unwrap();
        assert_eq!(scan(&conn), [pending_id]);
    }

    #[test]
    fn insight_tiers_keep_diagnostics_out_of_low_risk_and_ignore_unknown_outputs() {
        let (_home, mut conn, id) = populate(
            "insight-tier",
            &[(r"C:\PerfLogs", Some(1000)), (r"C:\photos\dist", Some(8))],
        );
        let (_, candidates) = insight_candidates_meta(&conn, id).unwrap();
        assert_eq!(candidates[1].count, 1);
        assert_eq!(candidates[1].top[0].path, r"C:\PerfLogs");
        assert_eq!(candidates[0].count, 0);
        let mut catalog = crate::software::Catalog::default();
        catalog
            .roots
            .insert("LocalAppData".into(), PathBuf::from(r"C:\Local"));
        let cache = NativeRow {
            path: PathBuf::from(r"C:\Local\Google\Chrome\User Data\Default\Code Cache"),
            bytes: Some(25),
            attributes: None,
            modified: None,
        };
        let rows = prepare(r"C:\", vec![cache], &Rules::load(&catalog).unwrap(), &[]).unwrap();
        insert(&mut conn, id, rows).unwrap();
        // 模拟与已登记软件合并，替换原始 rule:chrome-code 软件候选。
        let merged = conn.execute(
            "UPDATE explanation SET value=json_set(value,'$.candidates[0].id','registered:chrome')
             WHERE value LIKE '%/Code Cache%'",
            [],
        ).unwrap();
        assert_eq!(merged, 1);
        let inputs = crate::insights::load_snapshot_insight_inputs(&conn, id, &catalog).unwrap();
        let report = crate::insights::build_storage_insights(
            inputs,
            &Default::default(),
            None,
            false,
            false,
            false,
            false,
        );
        assert_eq!(report.regret_tiers[0].item_count, 1);
        assert_eq!(report.regret_tiers[0].items[0].name, "Code Cache");
        assert_eq!(report.regret_tiers[1].item_count, 1);
        let log = &report.regret_tiers[1].items[0];
        assert_eq!(log.risk_level, RiskLevel::Medium);
        assert!(log.precondition.is_some());
        assert!(log.commands.iter().all(|cmd| cmd.readonly));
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
        let filtered = page(&conn, id, info.revision, view.clone(), None, 10).unwrap();
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].name, "target");
        view.search.clear();
        view.purpose = Some(Purpose::DependencyStore);
        let deps = page(&conn, id, info.revision, view, None, 10).unwrap();
        assert_eq!(deps.rows.len(), 2);
        assert_eq!(deps.rows[1].name, ".venv");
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
            // 发布后后台线程即可预热汇总，归属数据必须先就绪。
            conn.execute("INSERT INTO candidate SELECT snapshot,id,name,name FROM directory WHERE snapshot=?1",[id])?;
            finish(conn,id,"complete")?;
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
    fn annotation_requires_confirmation_in_new_snapshots_and_stays_on_its_volume() {
        use crate::growth::{SnapshotRef, compare};
        let path = PathBuf::from(r"C:\indexed-only\item");
        let scope = r"C:\";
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
            insert(conn, id, prepare(scope, rows, &rules, &[]).unwrap()).unwrap();
            conn.execute("UPDATE directory SET purpose='unknown',junk_class='unknown',owner_level='unknown',system_scope='unknown' WHERE snapshot=?1",[id]).unwrap();
            finish(conn, id, "complete").unwrap();
            let node = conn
                .query_row("SELECT id FROM directory WHERE snapshot=?1", [id], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap();
            (id, node)
        };
        let (a, n) = capture(&mut conn, "first");
        search_blocks::build(&mut conn, a).unwrap();
        let note = Annotation {
            note: "test".into(),
            owner: String::new(),
            purpose: None,
            ignored: true,
        };
        save_annotation(&mut conn, a, n, 0, note.clone()).unwrap();
        assert!(
            !detail(node(&conn, a, n).unwrap())
                .annotation
                .unwrap()
                .needs_confirmation
        );
        let (b, m) = capture(&mut conn, "first");
        search_blocks::build(&mut conn, b).unwrap();
        let pending = detail(node(&conn, b, m).unwrap());
        assert!(pending.annotation.unwrap().needs_confirmation);
        assert!(
            !pending
                .directory
                .attribution
                .evidence
                .iter()
                .any(|e| e.kind == "user")
        );
        save_annotation(&mut conn, b, m, 1, note.clone()).unwrap();
        for (id, expected) in [(a, n), (b, m)] {
            let info = snapshot(&conn, id).unwrap();
            assert_eq!(
                search_blocks::lookup(&conn, &info, "item", 0, 1, &mut None),
                Some(vec![expected])
            );
        }
        assert!(
            !detail(node(&conn, b, m).unwrap())
                .annotation
                .unwrap()
                .needs_confirmation
        );
        let (other, k) = capture(&mut conn, "second");
        assert!(node(&conn, other, k).unwrap().saved.is_none());
        assert!(snapshot(&conn, b).unwrap().current);
        let reference = |id| SnapshotRef {
            id,
            revision: snapshot(&conn, id).unwrap().revision,
        };
        assert!(compare(&conn, reference(b), reference(other)).is_err());
        let (c, j) = capture(&mut conn, "first");
        assert!(node(&conn, c, j).unwrap().saved.unwrap().needs_confirmation);
        assert!(snapshot(&conn, other).unwrap().current);
        let error = save_annotation(&mut conn, b, m, 2, note).unwrap_err();
        assert_eq!(error.code, "snapshot_stale");
        let (_, _) = capture(&mut conn, "first");
    }

    #[test]
    fn empty_index_cannot_replace_nonempty_history() {
        let (_home, mut conn, first) = populate("empty-index", &[(r"C:\App", Some(100))]);
        let saved = finish(&mut conn, first, "complete").unwrap();
        for _ in 0..3 {
            let id = begin(&mut conn, &saved.scope, "test", true, false, None).unwrap();
            let err = finish_with_retention(&mut conn, id, "complete", 2).unwrap_err();
            assert_eq!(err.code, "inventory_empty");
            // 与采集任务的发布失败处理一致。
            finish(&mut conn, id, "failed").unwrap();
        }
        assert!(snapshot(&conn, first).unwrap().current);
        let other = begin(&mut conn, &saved.scope, "test", true, false, None).unwrap();
        conn.execute("UPDATE snapshot SET volume_id='other' WHERE id=?1", [other])
            .unwrap();
        assert!(finish(&mut conn, other, "complete").unwrap().current);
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
        let appeared = crate::growth::breakdown(
            &conn,
            snapshot_ref(&before),
            snapshot_ref(&after),
            comparison.visible_once[0].clone(),
        )
        .unwrap();
        assert!(!appeared.files_complete);
        assert_eq!(appeared.rows.len(), 1);
        assert_eq!(appeared.rows[0].name, "Nested");
        assert_eq!(appeared.rows[0].state, "only_after");
        assert_eq!(appeared.rows[0].delta_bytes, None);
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
        search_blocks::build(&mut conn, id).unwrap();
        let old_order =
            search_blocks::lookup(&conn, &complete, "parent", 0, 10, &mut None).unwrap();
        let empty = rollup_targets(&conn, id).unwrap();
        assert_eq!(
            publish_rollup(&mut conn, id, complete.revision, empty)
                .unwrap_err()
                .code,
            "rollup_empty"
        );
        assert_eq!(read(&conn, "Parent"), (Some(40), "partial".into()));
        assert_eq!(snapshot(&conn, id).unwrap().revision, complete.revision);
        let mut sizes = rollup_targets(&conn, id).unwrap();
        for (path, sum, known, unknown) in [
            (r"C:\Parent", 82, 2, 1),
            (r"C:\Parent\Indexed", 11, 1, 0),
            (r"C:\Parent\Intermediate", 20, 1, 0),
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
        assert!(search_blocks::lookup(&conn, &after, "parent", 0, 10, &mut None).is_none());
        search_blocks::build(&mut conn, id).unwrap();
        assert_ne!(
            search_blocks::lookup(&conn, &after, "parent", 0, 10, &mut None).unwrap(),
            old_order
        );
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
        for (path, sum) in [(r"C:\Empty", 3), (r"C:\Parent\Unindexed", 9)] {
            let size = sizes.get_mut(Path::new(path)).unwrap();
            size.known_sum = sum;
            size.known_files = 1;
        }
        publish_rollup(&mut conn, id, partial.revision, sizes).unwrap();
        assert_eq!(read(&conn, "Parent"), (Some(982), "rolled_up".into()));
        assert!(!snapshot(&conn, id).unwrap().can_rollup());
    }

    #[test]
    fn largest_search_matches_full_order_across_ties_missing_sizes_and_pages() {
        // 让相同大小的一组跨过索引前缀边界，少见词还需覆盖边界外与大小未知的行。
        let data = (0..1350)
            .map(|i| {
                let bytes = match i {
                    0..900 => Some(2000 - i),
                    900..1200 => Some(100),
                    1200..1300 => Some(0),
                    _ => None,
                };
                let suffix = if i % 101 == 0 { "少见" } else { "" };
                (format!(r"C:\Windows\item-{:04}{suffix}", 1350 - i), bytes)
            })
            .collect::<Vec<_>>();
        let rows = data
            .iter()
            .map(|(path, size)| (path.as_str(), *size))
            .collect::<Vec<_>>();
        let (home, mut conn, id) = populate("search-order", &rows);
        conn.execute("UPDATE directory SET modified=id WHERE id%3=0", []).unwrap();
        let info = finish(&mut conn, id, "complete").unwrap();
        let view = View {
            mode: Mode::All,
            sort: Sort::Largest,
            search: " wInDoWs ".into(),
            ..View::default()
        };
        let first = |view| wire(&page(&conn, id, info.revision, view, None, 17).unwrap()).unwrap();
        let missing = View {
            missing_size: true,
            ..view.clone()
        };
        let original = first(view.clone());
        let filtered = first(missing.clone());
        let worker = search_blocks::Worker::start(home.0.join("db.sqlite3"));
        worker.request().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(first(view.clone()), original);
        assert_eq!(first(missing), filtered);
        // 全量搜索块不能先截取一页再按日期过滤，否则会漏掉后面的匹配项。
        let aged = View { modified_through: Some(51), ..view.clone() };
        let matches = page(&conn, id, info.revision, aged, None, 17).unwrap();
        assert_eq!(matches.rows.len(), 17);
        assert!(matches.next.is_none());
        assert!(matches.rows.iter().all(|d| d.modified.is_some_and(|t| (1..=51).contains(&t))));
        for term in [" wInDoWs ", "少见", "not-present", "item-03"] {
            let view = View {
                mode: Mode::All,
                sort: Sort::Largest,
                search: term.into(),
                ..View::default()
            };
            let expected = conn
                .prepare(
                    "SELECT id FROM directory WHERE snapshot=?1 AND instr(search,?2)>0
                ORDER BY bytes DESC,name COLLATE NOCASE,id",
                )
                .unwrap()
                .query_map(params![id, term.trim().to_lowercase()], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            let mut actual = Vec::new();
            let mut cursor = None;
            let mut position = None;
            loop {
                let offset = actual.len();
                let ids = search_blocks::lookup(
                    &conn,
                    &info,
                    &term.trim().to_lowercase(),
                    offset as u32,
                    100,
                    &mut None,
                )
                .unwrap();
                assert_eq!(ids, expected[offset..expected.len().min(offset + 101)]);
                let result = page_from(
                    &conn,
                    id,
                    info.revision,
                    view.clone(),
                    cursor,
                    100,
                    &mut position,
                )
                .unwrap();
                actual.extend(result.rows.iter().map(|row| row.id));
                assert!(actual.len() <= expected.len());
                cursor = result.next;
                assert_eq!(position.is_some(), cursor.is_some());
                if cursor.is_none() {
                    break;
                }
                assert!(!result.rows.is_empty());
            }
            assert_eq!(actual, expected, "{term}");
        }
        // A missing first block must fall back to SQL, never skip to later matches.
        assert_eq!(
            conn.execute(
                "DELETE FROM directory_search_block WHERE snapshot=?1 AND part=0",
                [id]
            )
            .unwrap(),
            1
        );
        assert!(search_blocks::lookup(&conn, &info, "windows", 0, 17, &mut None).is_none());
        assert_eq!(first(view), original);
        clear(&mut conn).unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM directory_search_block", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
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
    schema: &str,
) -> Result<Vec<(T, u32)>> {
    let sql = if schema == "main" {
        format!(
            "SELECT {column},COUNT(*) FROM directory WHERE snapshot=?1 GROUP BY {column} ORDER BY {column}"
        )
    } else {
        format!("SELECT tag,n FROM {schema}.totals WHERE kind='{column}' AND ?1>0 ORDER BY tag")
    };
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

pub fn software_group_ids(conn: &Connection, id: i64) -> Result<(Snapshot, HashSet<String>)> {
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    info.require_current()?;
    if let Some(cached) = read_software_summary_cache(conn, id, &schema, &info)? {
        let ids = cached
            .groups
            .into_iter()
            .map(|(product, ..)| product)
            .filter(|p| p != "shared:review")
            .collect();
        return Ok((info, ids));
    }
    prepare_owners(conn, &info)?;
    let mut stmt =
        conn.prepare("SELECT DISTINCT product FROM software_owner WHERE product<>'shared:review'")?;
    let ids = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    Ok((info, ids))
}

fn has_schema_table(conn: &Connection, schema: &str, name: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT 1 FROM {schema}.sqlite_master WHERE type='table' AND name=?1"
        ))?
        .exists([name])?)
}

fn has_main_table(conn: &Connection, name: &str) -> Result<bool> {
    has_schema_table(conn, "main", name)
}

pub(crate) fn read_main_cache<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    id: i64,
    kind: &str,
    version: u32,
) -> Result<Option<T>> {
    if !has_main_table(conn, "snapshot_cache")? {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .prepare_cached(
            "SELECT value FROM main.snapshot_cache WHERE snapshot=?1 AND kind=?2 AND version=?3",
        )?
        .query_row(params![id, kind, version], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

pub(crate) fn write_main_cache<T: Serialize>(
    conn: &Connection,
    info: &Snapshot,
    kind: &str,
    version: u32,
    payload: &T,
) {
    if conn.is_readonly("main").unwrap_or(true) {
        return;
    }
    let Ok(true) = has_main_table(conn, "snapshot_cache") else {
        return;
    };
    let Ok(value) = serde_json::to_string(payload) else {
        return;
    };
    // 预热期间可能已完成补算或重新识别，写入时原子核对快照版本。
    if let Ok(mut stmt) = conn.prepare_cached(
        "INSERT OR REPLACE INTO main.snapshot_cache(snapshot,kind,version,value)
         SELECT id,?2,?3,?4 FROM main.snapshot WHERE id=?1 AND revision=?5 AND state='complete'",
    ) {
        let _ = stmt.execute(params![info.id, kind, version, value, info.revision]);
    }
}

fn clear_main_cache(conn: &Connection, id: i64) -> Result<()> {
    if has_main_table(conn, "snapshot_cache")? {
        conn.prepare_cached("DELETE FROM main.snapshot_cache WHERE snapshot=?1")?
            .execute([id])?;
    }
    Ok(())
}

fn read_software_summary_cache(
    conn: &Connection,
    id: i64,
    schema: &str,
    info: &Snapshot,
) -> Result<Option<PersistedSoftwareSummary>> {
    if schema != "main" && has_schema_table(conn, schema, "software_summary")? {
        let raw: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT value FROM {schema}.software_summary WHERE slot=1 AND version=?1"
                ),
                [SOFTWARE_CACHE_VER],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = raw.and_then(|s| serde_json::from_str(&s).ok()) {
            return Ok(Some(value));
        }
    }
    if info.state == "complete" {
        return read_main_cache(conn, id, SOFTWARE_CACHE_KIND, SOFTWARE_CACHE_VER);
    }
    Ok(None)
}

fn has_schema_index(conn: &Connection, schema: &str, name: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT 1 FROM {schema}.sqlite_master WHERE type='index' AND name=?1"
        ))?
        .exists([name])?)
}

fn save_summaries(conn: &Connection, id: i64) -> Result<()> {
    save_software_summary(conn, id)?;
    save_project_summary(conn, id)?;
    save_insight_summary(conn, id)
}

fn save_insight_summary(conn: &Connection, id: i64) -> Result<()> {
    let (payload, (count, bytes, missing)) = compute_insight_candidates(conn, id, "main")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS main.class_summary(
             slot INTEGER PRIMARY KEY, count INTEGER NOT NULL, bytes TEXT, missing INTEGER NOT NULL);",
    )?;

    conn.execute(
        "INSERT OR REPLACE INTO main.class_summary(slot,count,bytes,missing) VALUES(1,?1,?2,?3)",
        params![count, bytes, missing],
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS main.insight_summary(
             slot INTEGER PRIMARY KEY, version INTEGER NOT NULL, value TEXT NOT NULL);",
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO main.insight_summary(slot,version,value) VALUES(1,?1,?2)",
        params![INSIGHT_CACHE_VER, wire(&payload)?],
    )?;
    Ok(())
}

pub fn purpose_counts(conn: &Connection, id: i64) -> Result<Vec<(Purpose, u32)>> {
    let schema = files::bind(conn, id)?;
    let mut counts = classification_counts(conn, id, "purpose", &schema)?;
    counts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    Ok(counts)
}

pub fn classification_summary(conn: &Connection, id: i64) -> Result<ClassificationSummary> {
    phase("classification_start");
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    if schema == "main" {
        if info.state == "complete"
            && let Some(cached) =
                read_main_cache::<PersistedClassSummary>(conn, id, CLASS_CACHE_KIND, CLASS_CACHE_VER)?
        {
            phase("classification_end");
            return Ok(ClassificationSummary {
                snapshot: info,
                system_scope: cached.system_scope,
                junk_class: cached.junk_class,
                deletability: cached.deletability,
                top_candidate_bytes: cached.top_candidate_bytes,
                top_candidate_count: cached.top_candidate_count,
                top_candidates_missing_size: cached.top_candidates_missing_size,
            });
        }
        let (count, bytes, missing) = class_totals(conn, id, &schema)?;
        let system_scope = classification_counts(conn, id, "system_scope", &schema)?;
        let junk_class = classification_counts(conn, id, "junk_class", &schema)?;
        let deletability = classification_counts(conn, id, "deletability", &schema)?;
        if info.state == "complete" {
            let persisted = PersistedClassSummary {
                system_scope: system_scope.clone(),
                junk_class: junk_class.clone(),
                deletability: deletability.clone(),
                top_candidate_bytes: bytes.clone(),
                top_candidate_count: count,
                top_candidates_missing_size: missing,
            };
            write_main_cache(conn, &info, CLASS_CACHE_KIND, CLASS_CACHE_VER, &persisted);
        }
        phase("classification_end");
        return Ok(ClassificationSummary {
            snapshot: info,
            system_scope,
            junk_class,
            deletability,
            top_candidate_bytes: bytes,
            top_candidate_count: count,
            top_candidates_missing_size: missing,
        });
    }
    // 局部更新保留文件名，复用分类汇总还需核对快照版本。
    let generation = files::file(conn, id)?.map(|name| format!("{name}:{}", info.revision));
    let cached = conn
        .query_row(
            "SELECT count,bytes,missing FROM class_totals WHERE slot=1 AND name=?1",
            [&generation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (count, bytes, missing) = if let Some(totals) = cached {
        totals
    } else {
        let persisted = if has_schema_table(conn, &schema, "class_summary")? {
            conn.query_row(
                &format!("SELECT count,bytes,missing FROM {schema}.class_summary WHERE slot=1"),
                [],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, u32>(2)?,
                    ))
                },
            )
            .optional()?
        } else {
            None
        };
        let persisted = match persisted {
            Some(totals) => Some(totals),
            None if info.state == "complete" => read_main_cache::<(u32, Option<String>, u32)>(
                conn,
                id,
                CLASS_TOTALS_CACHE_KIND,
                CLASS_CACHE_VER,
            )?,
            None => None,
        };
        let totals = match persisted {
            Some(totals) => totals,
            None => {
                let computed = class_totals(conn, id, &schema)?;
                if info.state == "complete" {
                    write_main_cache(
                        conn,
                        &info,
                        CLASS_TOTALS_CACHE_KIND,
                        CLASS_CACHE_VER,
                        &computed,
                    );
                }
                computed
            }
        };
        if let Some(name) = generation {
            conn.execute(
                "INSERT OR REPLACE INTO class_totals VALUES(1,?1,?2,?3,?4)",
                params![name, totals.0, totals.1, totals.2],
            )?;
        }
        totals
    };
    let result = ClassificationSummary {
        snapshot: info,
        system_scope: classification_counts(conn, id, "system_scope", &schema)?,
        junk_class: classification_counts(conn, id, "junk_class", &schema)?,
        deletability: classification_counts(conn, id, "deletability", &schema)?,
        top_candidate_bytes: bytes,
        top_candidate_count: count,
        top_candidates_missing_size: missing,
    };
    phase("classification_end");
    Ok(result)
}

type ClassTotals = (u32, Option<String>, u32);

fn class_totals(conn: &Connection, id: i64, schema: &str) -> Result<ClassTotals> {
    let index_hint = if schema == "main" && has_schema_index(conn, "main", "directory_snapshot_id")?
    {
        "INDEXED BY directory_snapshot_id"
    } else {
        "NOT INDEXED"
    };
    // 不在 SQLite 中 ORDER BY，避免误走 directory_search 索引和落盘临时 B-tree 排序。
    // 拉取后在 Rust 内存中按附加结尾分隔符的 UTF-16LE 路径排序，流式排除含受保护子目录的候选。
    let sql = format!(
        "SELECT native,
                deletability='do_not_delete' AS is_prot,
                CASE WHEN deletability<>'do_not_delete' AND size_state<>'partial' THEN bytes END AS bytes
         FROM {schema}.directory {index_hint}
         WHERE snapshot=?1 AND (deletability='do_not_delete' OR (system_scope<>'system_core'
           AND junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
           AND deletability IN ('deletable','conditional_delete','official_tool_only')))"
    );
    let mut entries = Vec::<(Vec<u8>, bool, Option<u64>)>::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let mut path = summary_path(row, 0)?;
            if !path.ends_with(&[92, 0]) {
                path.extend_from_slice(&[92, 0]);
            }
            let is_prot = row.get::<_, i64>(1)? != 0;
            let bytes: Option<u64> = row.get(2)?;
            entries.push((path, is_prot, bytes));
        }
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    Ok(sorted_class_totals(entries.iter().map(
        |(path, protected, bytes)| (path.as_slice(), *protected, *bytes),
    )))
}

fn sorted_class_totals<'a>(
    entries: impl Iterator<Item = (&'a [u8], bool, Option<u64>)>,
) -> ClassTotals {
    struct Frame<'a> {
        path: &'a [u8],
        bytes: Option<u64>,
        excluded: bool,
        child_count: u32,
        child_sum: u128,
        child_missing: u32,
    }
    let mut stack = Vec::<Frame>::new();
    let mut sum = 0_u128;
    let (mut count, mut missing) = (0_u32, 0_u32);
    let pop_frame = |frame: Frame,
                     stack: &mut Vec<Frame>,
                     count: &mut u32,
                     sum: &mut u128,
                     missing: &mut u32| {
        let (c, s, m) = if !frame.excluded {
            (
                1,
                frame.bytes.map_or(0, u128::from),
                u32::from(frame.bytes.is_none()),
            )
        } else {
            (frame.child_count, frame.child_sum, frame.child_missing)
        };
        if let Some(parent) = stack.last_mut() {
            parent.child_count += c;
            parent.child_sum += s;
            parent.child_missing += m;
        } else {
            *count += c;
            *sum += s;
            *missing += m;
        }
    };
    for (path, is_prot, bytes) in entries {
        while stack
            .last()
            .is_some_and(|frame| path.len() <= frame.path.len() || !path.starts_with(frame.path))
        {
            let frame = stack.pop().unwrap();
            pop_frame(frame, &mut stack, &mut count, &mut sum, &mut missing);
        }
        if is_prot {
            for frame in stack.iter_mut().rev() {
                if frame.excluded {
                    break;
                }
                frame.excluded = true;
            }
        } else {
            stack.push(Frame {
                path,
                bytes,
                excluded: false,
                child_count: 0,
                child_sum: 0,
                child_missing: 0,
            });
        }
    }
    while let Some(frame) = stack.pop() {
        pop_frame(frame, &mut stack, &mut count, &mut sum, &mut missing);
    }
    (
        count,
        (count == 0 || missing < count).then(|| sum.to_string()),
        missing,
    )
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InsightCandidateMeta {
    pub id: i64,
    pub path: String,
    pub bytes: Option<u64>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct InsightTier {
    pub count: u32,
    pub missing: u32,
    pub bytes: u128,
    pub top: Vec<InsightCandidateMeta>,
}
impl InsightTier {
    fn keep(&mut self, item: InsightCandidateMeta) {
        let at = self.top.partition_point(|m| {
            m.bytes > item.bytes || (m.bytes == item.bytes && m.path <= item.path)
        });
        if at < 25 {
            self.top.insert(at, item);
            self.top.truncate(25);
        }
    }
    fn add(&mut self, item: InsightCandidateMeta) {
        self.count += 1;
        self.missing += u32::from(item.bytes.is_none());
        self.bytes += u128::from(item.bytes.unwrap_or_default());
        self.keep(item);
    }
}

fn compute_insight_candidates(
    conn: &Connection,
    id: i64,
    schema: &str,
) -> Result<([InsightTier; 2], ClassTotals)> {
    struct RawEntry {
        path: Vec<u8>,
        is_junk: bool,
        item: InsightCandidateMeta,
        low_risk_cache: bool,
    }
    // 同名软件合并可替换候选 ID，快照里的内置规则作用域仍会保留。
    // 只有明确命中的本地代码与 GPU 缓存进入低风险层。按去重后的解释记录核验，避免逐目录解析 JSON。
    let low_risk_evidences: HashSet<i64> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT e.id FROM {schema}.explanation e
             WHERE e.snapshot=?1 AND e.value->>'riskLevel'='low'
             AND json_array_length(e.value,'$.conflicts')=0
             AND e.value->>'purposeLevel'='supported'
             AND length(trim(e.value->>'precondition'))>0
             AND NOT EXISTS (SELECT 1 FROM json_each(e.value,'$.evidence') j
                 WHERE j.value->>'kind'='custom_rule')
             AND EXISTS (SELECT 1 FROM json_each(e.value,'$.evidence') j
                 WHERE j.value->>'kind'='rule' AND j.value->>'scope' IN (
                     'LocalAppData/Google/Chrome/User Data/*/Code Cache',
                     'LocalAppData/Google/Chrome/User Data/*/GPUCache',
                     'LocalAppData/Microsoft/Edge/User Data/*/Code Cache',
                     'LocalAppData/Microsoft/Edge/User Data/*/GPUCache',
                     'LocalAppData/BraveSoftware/Brave-Browser/User Data/*/Code Cache',
                     'LocalAppData/BraveSoftware/Brave-Browser/User Data/*/GPUCache',
                     'LocalAppData/Opera Software/Opera Stable/GPUCache'))"
        ))?;
        stmt.query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let index_hint = if schema == "main" && has_schema_index(conn, "main", "directory_snapshot_id")?
    {
        "INDEXED BY directory_snapshot_id"
    } else {
        "NOT INDEXED"
    };
    // 单次扫描 + Rust 内存排序，避免 UNION ALL 与落盘临时 B-tree 排序。
    let sql = format!(
        "SELECT id,native,attribution,
                purpose='cache' AND junk_class='rebuildable_cache' AND deletability='deletable',
                CASE WHEN size_state<>'partial' THEN bytes END,
                junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
         FROM {schema}.directory {index_hint}
         WHERE snapshot=?1 AND system_scope<>'system_core'
           AND deletability IN ('deletable','conditional_delete','official_tool_only')
           AND (junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
                OR purpose IN ('dependency_store','build_output'))"
    );
    // 只查候选的受保护子项。用原始 UTF-16LE 范围保留大小写，不能使用清理页折叠过的路径。
    // 一元 + 避免 SQLite 选中仅能按 snapshot 定位的 directory_protected 部分索引。
    let mut protected = conn.prepare(&format!(
        "SELECT 1 FROM {schema}.directory WHERE snapshot=?1 AND native>?2 AND native<?3
         AND +deletability='do_not_delete' LIMIT 1"
    ))?;
    let mut entries = Vec::new();
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let mut path = summary_path(row, 1)?;
        let len = path.len();
        if !path.ends_with(&[92, 0]) {
            path.extend_from_slice(&[92, 0]);
        }
        let mut upper = path.clone();
        *upper.last_mut().unwrap() = 1;
        if protected.exists(params![id, &path, upper])? {
            continue;
        }
        let attribution: i64 = row.get(2)?;
        entries.push(RawEntry {
            item: InsightCandidateMeta {
                id: row.get(0)?,
                path: decode(&path[..len]).to_string_lossy().into_owned(),
                bytes: row
                    .get::<_, Option<i64>>(4)?
                    .and_then(|v| u64::try_from(v).ok()),
            },
            path,
            is_junk: row.get(5)?,
            low_risk_cache: row.get::<_, bool>(3)? && low_risk_evidences.contains(&attribution),
        });
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    // 洞察还包含开发目录，分类统计只复用垃圾候选和受保护路径，不能让开发目录遮蔽子项。
    let totals = sorted_class_totals(
        entries
            .iter()
            .filter(|e| e.is_junk)
            .map(|e| (e.path.as_slice(), false, e.item.bytes)),
    );
    // 含保护项的祖先已逐一排除，余下只需保留每棵子树最外层的候选。
    let mut out: [InsightTier; 2] = Default::default();
    let mut covered = Vec::new();
    for entry in entries {
        if !covered.is_empty()
            && entry.path.len() > covered.len()
            && entry.path.starts_with(&covered)
        {
            continue;
        }
        covered = entry.path;
        out[usize::from(!entry.low_risk_cache)].add(entry.item);
    }
    Ok((out, totals))
}

/// Streams non-overlapping candidate directories (excluding ancestors of do_not_delete items)
/// for regret-tiered Storage Insights without double-counting nested subdirectories.
pub fn insight_candidates_meta(conn: &Connection, id: i64) -> Result<(Snapshot, [InsightTier; 2])> {
    let schema = files::bind(conn, id)?;
    let info = snapshot(conn, id)?;
    if schema != "main" && has_schema_table(conn, &schema, "insight_summary")? {
        let raw: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT value FROM {schema}.insight_summary WHERE slot=1 AND version=?1"
                ),
                [INSIGHT_CACHE_VER],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cached) = raw.and_then(|s| serde_json::from_str(&s).ok()) {
            return Ok((info, cached));
        }
    }
    if info.state == "complete"
        && let Some(cached) =
            read_main_cache::<[InsightTier; 2]>(conn, id, INSIGHT_CACHE_KIND, INSIGHT_CACHE_VER)?
    {
        return Ok((info, cached));
    }
    let (out, _) = compute_insight_candidates(conn, id, &schema)?;
    if info.state == "complete" {
        write_main_cache(conn, &info, INSIGHT_CACHE_KIND, INSIGHT_CACHE_VER, &out);
    }
    Ok((info, out))
}

pub(super) fn warm_missing_caches(conn: &Connection) -> Result<()> {
    let targets = conn
        .prepare(
            "SELECT id,revision FROM snapshot WHERE current=1 AND state='complete' ORDER BY id DESC",
        )?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, rev) in targets {
        let _ = classification_summary(conn, id);
        let _ = summary(conn, id, true);
        let _ = project_usage(conn, id, rev);
        let _ = insight_candidates_meta(conn, id);
        let _ = files::release(conn);
    }
    Ok(())
}

pub fn directories_by_ids(
    conn: &Connection,
    snapshot_id: i64,
    ids: &[i64],
) -> Result<Vec<Directory>> {
    files::bind(conn, snapshot_id)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {FIELDS} FROM directory d WHERE d.snapshot=?1 AND d.id=?2"
    ))?;
    let mut out = Vec::with_capacity(ids.len());
    for &node_id in ids {
        if let Some(row) = stmt.query(params![snapshot_id, node_id])?.next()? {
            out.push(read_directory_row(row, true)?);
        }
    }
    Ok(out)
}

pub fn find_directories_by_searches(
    conn: &Connection,
    snapshot_id: i64,
    searches: &[String],
) -> Result<Vec<Directory>> {
    let schema = files::bind(conn, snapshot_id)?;
    if searches.is_empty() {
        return Ok(Vec::new());
    }
    if schema != "main" {
        // 无路径二级索引时将全部热点合成一次查询，避免每个未命中项读一遍快照。
        // 只索引路径末尾以控制快照体积，命中后仍用完整路径核对同名目录。
        let tail = if has_schema_index(conn, &schema, "directory_search_tail")? {
            "AND substr(search,-16) IN (SELECT substr(value,-16) FROM json_each(?2))"
        } else {
            ""
        };
        let found = conn
            .prepare(&format!(
                "SELECT search,min(id) FROM {schema}.directory
             WHERE snapshot=?1 {tail} AND search IN (SELECT value FROM json_each(?2)) GROUP BY search"
            ))?
            .query_map(params![snapshot_id, wire(&searches)?], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        let ids = searches
            .iter()
            .filter_map(|term| found.get(term).copied())
            .collect::<Vec<_>>();
        return directories_by_ids(conn, snapshot_id, &ids);
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {FIELDS} FROM directory d WHERE d.snapshot=?1 AND d.search=?2 LIMIT 1"
    ))?;
    let mut out = Vec::new();
    for term in searches {
        if let Some(row) = stmt.query(params![snapshot_id, term])?.next()? {
            out.push(read_directory_row(row, true)?);
        }
    }
    Ok(out)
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
    let _ = files::reap(conn);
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
    files::reap(conn)?;
    reclaim_free_pages(conn)?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    Ok(())
}

pub fn detail(mut node: Node) -> Detail {
    if let Some(saved) = &node.saved
        && !saved.needs_confirmation
    {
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
    Detail {
        directory: node.directory,
        annotation: node.saved,
        observed: node.info.finished.unwrap_or(node.info.started),
    }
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
            DROP INDEX directory_search;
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
            11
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
        conn.execute_batch("DELETE FROM snapshot_cache;
            UPDATE directory SET junk_class='rebuildable_cache',deletability='conditional_delete',system_scope='third_party'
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
        // 保护项排除父目录，但它的兄弟仍可单独计入。缺少中间节点时也不能重复计数。
        let (tiers, totals) = compute_insight_candidates(&conn, id, "main").unwrap();
        assert_eq!(totals, class_totals(&conn, id, "main").unwrap());
        assert_eq!(
            (tiers[1].count, tiers[1].bytes, tiers[1].missing),
            (4, 160, 1)
        );
        assert!(tiers[1].top.iter().any(|d| d.path == r"C:\Excluded\Sibling"));
        assert!(!tiers[1].top.iter().any(|d| d.path == r"C:\Excluded"));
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
        save_annotation(&mut conn, fresh, node_id, 0, annotation).unwrap();
        let saved = node(&conn, fresh, node_id).unwrap();
        assert_eq!(
            saved.directory.attribution.classification.deletability,
            Deletability::DoNotDelete
        );
        assert_eq!(saved.directory.attribution.strategy, Strategy::Protected);
    }

    #[test]
    fn mark_parents_uses_bounded_work_for_many_siblings() {
        let mut conn = initialize(Path::new(":memory:")).unwrap();
        let id = begin(&mut conn, "C:\\", SOURCE, false, false, None).unwrap();
        let rules = Rules::load(&Catalog::default()).unwrap();
        let rows = (0..1024)
            .flat_map(|i| {
                [format!(r"C:\p{i}"), format!(r"C:\p{i}\leaf")].map(|path| NativeRow {
                    path: path.into(),
                    bytes: None,
                    attributes: None,
                    modified: None,
                })
            })
            .collect();
        insert(&mut conn, id, prepare("C:\\", rows, &rules, &[]).unwrap()).unwrap();
        conn.execute("UPDATE directory SET has_children=0", [])
            .unwrap();
        let mut mark = conn.prepare(MARK_PARENTS).unwrap();
        assert_eq!(mark.execute(params![id, 1]).unwrap(), 1024);
        // 不依赖机器速度，给执行计划留出余量，同时挡住逐父项重复范围查找的退化。
        let steps = mark.get_status(rusqlite::StatementStatus::VmStep);
        assert!((1..1_000_000).contains(&steps), "{steps} VM steps");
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
        insert_batch(&[("C:\\root\\Beta", None), (r"C:\root\Zebra\child", Some(1))]);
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
                assert_eq!(result.rows[0].has_children, name == "Zebra");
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
        save_annotation(&mut conn, a, node_id, 0, no_annotation.clone()).unwrap();
        assert_eq!(
            save_annotation(&mut conn, a, node_id, 0, no_annotation)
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
             DROP INDEX directory_search;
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

    #[test]
    fn file_revision_pins_old_readers_and_never_unlinks_a_replacement() -> Result<()> {
        let home = TestDir::new("generations");
        let file = home.0.join("inventory.sqlite3");
        let mut writer = initialize(&file)?;
        let rules = Rules::load(&Default::default())?;
        let scope = r"C:\";
        let capture = |c: &mut Connection| -> Result<_> {
            let id = begin(c, scope, SOURCE, true, false, None)?;
            let batch = |path: &str| {
                prepare(
                    scope,
                    vec![NativeRow {
                        path: path.into(),
                        bytes: None,
                        attributes: None,
                        modified: None,
                    }],
                    &rules,
                    &[],
                )
            };
            insert(c, id, batch(r"C:\Parent")?)?;
            let mut stage = Capture::open(&home.0, id, 1)?;
            stage.append(batch(r"C:\Parent\Child")?)?;
            stage.publish("complete", 3, |_| Ok(()))
        };
        let old = capture(&mut writer)?;
        let id = old.id;
        // 原 v9 登记没有文件 ID，升级后仍能读、补算并安全回收。
        writer.execute_batch("ALTER TABLE snapshot_file RENAME TO modern;
            CREATE TABLE snapshot_file(id INTEGER PRIMARY KEY,name TEXT UNIQUE NOT NULL,ready INTEGER NOT NULL DEFAULT 0);
            INSERT INTO snapshot_file SELECT id,name,ready FROM modern;
            DROP TABLE modern; PRAGMA user_version=9;")?;
        drop(writer);
        let mut writer = initialize(&file)?;
        assert!(
            writer
                .prepare("SELECT 1 FROM snapshot_file WHERE id=?1 AND identity IS NOT NULL")?
                .exists([id])?
        );
        let before = files::file(&writer, id)?.unwrap();
        let mut sizes = rollup_targets(&writer, id)?;
        sizes.build_parent_links();
        sizes.add_file_at(
            sizes
                .find_exact(Path::new(r"C:\Parent\Child"), &mut String::new())
                .unwrap(),
            Some(456),
        )?;
        sizes.propagate_to_ancestors()?;
        let mut reader = open_readonly(&home.0)?;
        let tx = reader.transaction()?;
        assert_eq!(snapshot(&tx, id)?.missing_size_count, 2);
        publish_rollup(&mut writer, id, old.revision, sizes)?;
        assert_eq!(
            page(&tx, id, old.revision, View::default(), None, 10)?.rows[0].bytes,
            None
        );
        assert_eq!(
            tx.query_row(&format!("PRAGMA dl{id}.max_page_count"), [], |r| r
                .get::<_, u64>(0))?,
            MAX_DB_BYTES / u64::from(NEW_PAGE_BYTES)
        );
        tx.commit()?;
        drop(reader);
        let latest = snapshot(&writer, id)?;
        assert_eq!(latest.missing_size_count, 0);
        assert_eq!(
            find_directory(&writer, id, r"C:\Parent")?.bytes.as_deref(),
            Some("456")
        );
        let current = files::file(&writer, id)?.unwrap();
        assert_ne!(current, before);
        let cancel = reclassify(
            &mut writer,
            id,
            &rules,
            |_| Ok(()),
            || Err(Error::new("cancelled", "test")),
        );
        assert!(cancel.is_err());
        assert_eq!(files::file(&writer, id)?.unwrap(), current);
        assert_eq!(snapshot(&writer, id)?.revision, latest.revision);
        let second = capture(&mut writer)?;
        let node = find_directory(&writer, second.id, r"C:\Parent")?.id;
        files::release(&writer)?;
        let p = home.0.join(current);
        fs::rename(&p, home.0.join("held.data"))?;
        save_annotation(
            &mut writer,
            second.id,
            node,
            0,
            Annotation {
                note: "test".into(),
                owner: String::new(),
                ignored: false,
                purpose: None,
            },
        )?;
        files::release(&writer)?;
        fs::write(&p, b"external")?;
        let rev = snapshot(&writer, id)?.revision;
        remove_snapshot(&mut writer, id, rev)?;
        drop(writer);
        drop(initialize(&file)?);
        assert_eq!(fs::read(&p)?, b"external");
        assert!(files::registered(&file, false).is_err());
        Ok(())
    }

    #[test]
    fn search_works_while_main_queue_is_occupied_and_another_volume_is_unavailable() -> Result<()> {
        let home = TestDir::new("isolated-reader");
        let db = Db::open(home.0.clone())?;
        let good=db.call(|c|{
            let id=begin(c,r"C:\",SOURCE,true,false,None)?;
            let rows=(0..1350).map(|n|NativeRow{
                path:format!(r"C:\Demo-{n:04}").into(),bytes:(n<1200).then_some(n%9),attributes:None,modified:None
            }).collect();
            insert(c,id,prepare(r"C:\",rows,&Rules::load(&Default::default())?,&[])?)?;
            let good=finish(c,id,"complete")?;
            let bad=begin(c,r"D:\",SOURCE,true,false,None)?;
            c.execute("UPDATE snapshot SET count=2000,state='complete',current=1 WHERE id=?1",[bad])?;
            c.execute("INSERT INTO snapshot_file(id,name,ready) VALUES(?1,'snapshot-00000000000000000000000000000001.sqlite3',1)",[bad])?;
            Ok(good)
        })?;
        let view = View {
            mode: Mode::All,
            sort: Sort::Largest,
            search: "demo".into(),
            ..Default::default()
        };
        let cur = Cursor {
            snapshot_id: good.id,
            revision: good.revision,
            offset: 1100,
            view: view.clone(),
        };
        let (started, ready) = mpsc::channel();
        let (stop, waiting) = mpsc::channel();
        let hold = db.dispatch(
            move |_| {
                let _ = started.send(());
                if waiting
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .is_err()
                {
                    return Err(Error::new("test", "搜索被汇总队列阻塞"));
                }
                Ok(())
            },
            true,
        )?;
        ready.recv().unwrap();
        let fallback =
            db.directory_page(good.id, good.revision, view.clone(), Some(cur.clone()), 100)?;
        let _ = stop.send(());
        hold.wait()?;
        assert!(search_blocks::refresh(&home.0.join("inventory.sqlite3")).is_err());
        let id = good.id;
        assert!(db.read(move |c| {
            Ok(
                c.prepare("SELECT 1 FROM directory_search_index WHERE snapshot=?1 AND blocks>0")?
                    .exists([id])?,
            )
        })?);
        let fast = db.directory_page(good.id, good.revision, view, Some(cur), 100)?;
        assert_eq!(wire(&fallback)?, wire(&fast)?);
        Ok(())
    }

    #[test]
    fn staged_snapshot_stays_isolated_and_reopens_with_shared_evidence() -> Result<()> {
        let home = TestDir::new("staged-publish");
        let file = home.0.join("inventory.sqlite3");
        let mut conn = initialize(&file)?;
        let scope = r"C:\";
        let rules = Rules::load(&Default::default())?;
        let batch = |paths: &[&str]| {
            prepare(
                scope,
                paths
                    .iter()
                    .map(|path| NativeRow {
                        path: PathBuf::from(path),
                        bytes: Some(11),
                        attributes: None,
                        modified: Some(7),
                    })
                    .collect(),
                &rules,
                &[],
            )
        };
        let old = begin(&mut conn, scope, SOURCE, true, false, None)?;
        insert(&mut conn, old, batch(&[r"C:\keep"])?)?;
        finish(&mut conn, old, "complete")?;
        let start = |conn: &mut Connection, expected: i64| -> Result<_> {
            let id = begin(conn, scope, SOURCE, true, false, None)?;
            insert(conn, id, batch(&[r"C:\late\child"])?)?;
            let mut stage = Capture::open(&home.0, id, 1)?;
            let mut rows = batch(&[
                r"C:\late\child",
                r"C:\late",
                r"C:\keep",
                r"C:\keep\a",
                r"C:\keep\b",
            ])?;
            assert!(Arc::ptr_eq(&rows[3].evidence, &rows[4].evidence));
            let mut value: Attribution = serde_json::from_str(&rows[3].evidence.explain)?;
            value.candidates = vec![Candidate {
                id: "rule:demo".into(),
                name: "Demo".into(),
                level: Level::Supported,
            }];
            let shared = Arc::new(PreparedEvidence {
                explain: wire(&value)?.into(),
                candidates: value.candidates,
                purpose: "unknown".into(),
                level: "supported".into(),
                system_scope: "unknown".into(),
                junk_class: "unknown".into(),
                deletability: "unknown".into(),
            });
            rows[3].evidence = shared.clone();
            rows[4].evidence = shared;
            let file_size = if expected == old { 10 } else { 30 };
            rows[2].bytes = Some(22 + file_size);
            assert_eq!(stage.append(rows)?, 4);
            let targets = stage.rollup_targets()?;
            let parent = targets
                .find_exact(Path::new(r"C:\keep"), &mut String::new())
                .unwrap();
            stage.append_files(&[StoredFile {
                parent_id: Some(targets.node_id(parent)),
                name: "cache.bin".into(),
                bytes: Some(file_size),
                modified: None,
                attrs: None,
            }])?;
            stage.prepare_directories()?;
            let root_file = |name: &str, bytes| StoredFile {
                parent_id: None,
                name: name.into(),
                bytes: Some(bytes),
                modified: None,
                attrs: None,
            };
            if expected == old {
                stage.append_files(&[root_file("Pagefile.sys", 120), root_file("old.bin", 8)])?;
            } else {
                stage.append_files(&[root_file("pagefile.sys", 10), root_file("new.bin", 3)])?;
            }
            stage.mark_files_complete(true);
            assert_eq!(stage.append(batch(&[r"C:\keep", r"C:\late"])?)?, 0);
            assert_eq!(snapshot(conn, id)?.count, 1);
            assert!(snapshot(conn, expected)?.current);
            Ok((id, stage))
        };
        let (cancelled, stage) = start(&mut conn, old)?;
        let result = stage.publish("complete", 2, |_| Err(Error::new("cancelled", "test")));
        assert_eq!(result.unwrap_err().code, "cancelled");
        assert_eq!(snapshot(&conn, cancelled)?.count, 1);
        assert!(snapshot(&conn, old)?.current);
        finish(&mut conn, cancelled, "cancelled")?;
        let (id, stage) = start(&mut conn, old)?;
        // 暂存期间允许用户继续标注旧快照。发布不能用一份过期的整库副本覆盖它。
        let key = find_directory(&conn, old, r"C:\keep")?.id;
        save_annotation(
            &mut conn,
            old,
            key,
            0,
            Annotation {
                note: "保留".into(),
                owner: String::new(),
                purpose: None,
                ignored: false,
            },
        )?;
        let current = stage.publish("complete", 2, |_| Ok(()))?;
        assert!(current.current && current.count == 5);
        drop(conn);
        let reader = open_readonly(&home.0)?;
        assert!(!snapshot(&reader, old)?.current);
        let late = find_directory(&reader, id, r"C:\late")?;
        assert!(late.has_children);
        assert_eq!(
            find_directory(&reader, id, r"C:\late\child")?.parent_id,
            Some(late.id)
        );
        let keep = find_directory(&reader, id, r"C:\keep")?;
        let saved = node(&reader, id, keep.id)?.saved.unwrap();
        assert!(saved.needs_confirmation && saved.annotation.note == "保留");
        assert_eq!(
            reader.query_row(
                "SELECT count(*) FROM evidence_candidate WHERE software='rule:demo'",
                [],
                |r| r.get::<_, u32>(0)
            )?,
            1
        );
        assert!(
            summary(&reader, id, true)?
                .groups
                .iter()
                .any(|(k, label, n)| k == "name:demo" && label == "Demo" && *n == 2)
        );
        assert!(!reader.prepare("PRAGMA foreign_key_check")?.exists([])?);
        assert_eq!(
            summary(&reader, id, false)?
                .groups
                .iter()
                .map(|row| row.2)
                .sum::<u32>(),
            5
        );
        assert_eq!(
            classification_summary(&reader, id)?
                .system_scope
                .iter()
                .map(|row| row.1)
                .sum::<u32>(),
            5
        );
        let reference = |s: &Snapshot| crate::growth::SnapshotRef {
            id: s.id,
            revision: s.revision,
        };
        let legacy = crate::growth::compare(
            &reader,
            reference(&snapshot(&reader, old)?),
            reference(&current),
        )?;
        assert!(legacy.root_files.is_none() && legacy.root_file_net_bytes.is_none());
        drop(reader);

        // 文件间比较必须保留两个快照的节点，重新识别和标注仍从管理库校验代次。
        let mut conn = initialize(&file)?;
        let (second, stage) = start(&mut conn, id)?;
        stage.publish("complete", 2, |_| Ok(()))?;
        assert!(snapshot(&conn, old).is_err());
        reclassify(&mut conn, second, &rules, |_| Ok(()), || Ok(()))?;
        let row = find_directory(&conn, second, r"C:\keep")?;
        save_annotation(
            &mut conn,
            second,
            row.id,
            1,
            Annotation {
                note: "新代次".into(),
                owner: String::new(),
                purpose: None,
                ignored: false,
            },
        )?;
        let earlier = snapshot(&conn, id)?;
        let latest = snapshot(&conn, second)?;
        assert!(node(&conn, id, keep.id)?.saved.unwrap().needs_confirmation);
        let comparison = crate::growth::compare(&conn, reference(&earlier), reference(&latest))?;
        let root = comparison.root_files.as_ref().unwrap();
        assert_eq!(root.len(), 3);
        assert_eq!(root[0].name, r"C:\pagefile.sys");
        assert_eq!(root[0].system_file, Some("虚拟内存"));
        assert_eq!(root[0].delta_bytes.as_deref(), Some("-110"));
        assert_eq!(root[1].state, "only_before");
        assert_eq!(root[2].state, "only_after");
        assert_eq!(comparison.root_file_net_bytes.as_deref(), Some("-115"));
        assert!(comparison.unexplained_bytes.is_none());
        let mut history = crate::growth::HistorySearch::new(&home.0);
        for term in ["no match", "", "KEEP", "c:/keep", "C:/PAGEFILE", "虚拟内存"] {
            let cached = history.search(reference(&earlier), reference(&latest), term)?;
            assert_eq!(cached.root_file_net_bytes, comparison.root_file_net_bytes);
            if matches!(term, "C:/PAGEFILE" | "虚拟内存") {
                assert_eq!(cached.root_files.as_ref().unwrap().len(), 1);
            }
            let fresh = crate::growth::search_changes(
                &conn,
                reference(&earlier),
                reference(&latest),
                term,
            )?;
            assert_eq!(wire(&cached)?, wire(&fresh)?);
        }
        let detail = crate::growth::breakdown(
            &conn,
            reference(&earlier),
            reference(&latest),
            comparison.directory_growth[0].clone(),
        )?;
        assert_eq!(detail.rows.len(), 1);
        assert_eq!(detail.rows[0].name, "cache.bin");
        assert_eq!(detail.rows[0].delta_bytes.as_deref(), Some("20"));
        // 配对视图与单卷视图在同一连接上交替使用，不能继承另一份快照的文件。
        files::pair(&conn, id, second)?;
        for (snap, expected) in [(id, 10), (second, 30), (id, 10)] {
            let (n, files) = subtree_files(&conn, snap, Path::new(r"C:\keep"), 2)?;
            assert_eq!((n, files[0].bytes), (1, Some(expected)));
        }
        files::release(&conn)?;
        conn.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [second])?;
        assert!(matches!(
            history.search(reference(&earlier), reference(&latest), ""),
            Err(e) if e.code == "snapshot_stale"
        ));
        let abandoned = begin(&mut conn, scope, SOURCE, true, false, None)?;
        insert(&mut conn, abandoned, batch(&[r"C:\test"])?)?;
        drop(Capture::open(&home.0, abandoned, 1)?);
        let other = home
            .0
            .join("snapshot-11111111111111111111111111111111.sqlite3");
        fs::write(&other, b"unregistered")?;
        drop(conn);
        let mut conn = initialize(&file)?;
        assert_eq!(snapshot(&conn, abandoned)?.state, "interrupted");
        assert_eq!(files::registered(&file, false)?.len(), 2);
        clear(&mut conn)?;
        assert!(files::registered(&file, false)?.is_empty());
        assert_eq!(fs::read(other)?, b"unregistered");
        Ok(())
    }

    #[test]
    fn old_page_budget_and_legacy_owners_survive_upgrade() -> Result<()> {
        let home = TestDir::new("legacy-page-budget");
        let file = home.0.join("inventory.sqlite3");
        Connection::open(&file)?
            .execute_batch("PRAGMA page_size=4096; CREATE TABLE legacy_marker(x);")?;
        let mut conn = initialize(&file)?;
        let id = begin(&mut conn, r"C:\", SOURCE, true, false, None)?;
        let row = NativeRow {
            path: r"C:\Demo".into(),
            bytes: Some(12),
            attributes: None,
            modified: None,
        };
        insert(
            &mut conn,
            id,
            prepare(r"C:\", vec![row], &Rules::load(&Default::default())?, &[])?,
        )?;
        finish(&mut conn, id, "complete")?;
        conn.execute_batch(
            "INSERT INTO candidate SELECT snapshot,id,'rule:legacy','Legacy' FROM directory;
            DROP TABLE evidence_candidate; PRAGMA user_version=7;",
        )?;
        drop(conn);
        let legacy = open_readonly(&home.0)?;
        let expected = summary(&legacy, id, true)?.group_bytes;
        assert_eq!(expected.len(), 1);
        drop(legacy);
        let conn = initialize(&file)?;
        assert_eq!(summary(&conn, id, true)?.group_bytes, expected);
        for (pragma, expected) in [
            ("page_size", 4096),
            ("max_page_count", 2_097_152),
            ("wal_autocheckpoint", 8192),
        ] {
            assert_eq!(
                conn.pragma_query_value(None, pragma, |r| r.get::<_, u32>(0))?,
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn v6_upgrades_with_search_index_and_byte_budget() {
        let temp = TestDir::new("v6-upgrade");
        let path = temp.0.join("upgrade.sqlite3");
        let conn = initialize(&path).unwrap();
        conn.execute_batch(
            "DROP INDEX directory_search;
             PRAGMA user_version=6;",
        )
        .unwrap();
        drop(conn);

        let conn = initialize(&path).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            11
        );
        let has_search_index: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='directory_search')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_search_index);
        let max_pages: u32 = conn
            .pragma_query_value(None, "max_page_count", |row| row.get(0))
            .unwrap();
        assert_eq!(
            u64::from(max_pages) * u64::from(NEW_PAGE_BYTES),
            MAX_DB_BYTES
        );
    }

    #[test]
    fn newer_database_version_is_rejected_without_creating_v7_index() {
        let temp = TestDir::new("future-db");
        let path = temp.0.join("inventory.sqlite3");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE snapshot (id INTEGER PRIMARY KEY, state TEXT, finished INTEGER, revision INTEGER);
             INSERT INTO snapshot VALUES (1, 'collecting', NULL, 14);
             PRAGMA user_version=12;",
        )
        .unwrap();
        drop(conn);

        let before = fs::read(&path).unwrap();
        let err = match initialize(&path) {
            Ok(_) => panic!("expected future database version to fail"),
            Err(err) => err,
        };
        assert_eq!(err.code, "database_version");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(open_readonly(&temp.0).unwrap_err().code, "database_version");

        let check = Connection::open(&path).unwrap();
        let has_search_index: bool = check
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='directory_search')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!has_search_index);
    }

    #[test]
    fn snapshot_registered_products_matches_summary() {
        let home = TestDir::new("registered-products-helper");
        let mut conn = initialize(&home.0.join("db.sqlite3")).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let mut catalog = Catalog::default();
        catalog.records.push(crate::software::SoftwareRecord {
            id: "uninstall:demo-app".into(),
            name: "Demo App".into(),
            publisher: None,
            version: Some("1.0".into()),
            sources: vec!["uninstall".into()],
            installation: None,
            location: Some(PathBuf::from(r"C:\Apps\Demo")),
        });
        let rules = Rules::with_custom(Arc::new(catalog), vec![], true).unwrap();
        let rows = vec![NativeRow {
            path: PathBuf::from(r"C:\Apps\Demo"),
            bytes: Some(4096),
            attributes: None,
            modified: None,
        }];
        let prepared = prepare("C:\\", rows, &rules, &[]).unwrap();
        insert(&mut conn, id, prepared).unwrap();
        finish(&mut conn, id, "complete").unwrap();

        let mut expected = summary(&conn, id, true).unwrap().snapshot_registered;
        let mut actual = snapshot_registered_products(&conn, id).unwrap();
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
        assert!(!actual.is_empty());
    }

    #[test]
    fn stored_file_queries_and_rollup_work_offline() {
        let home = TestDir::new("stored-files");
        let mut conn = initialize(&home.0.join("db.sqlite3")).unwrap();
        let id = begin(&mut conn, "C:\\", "test", false, true, None).unwrap();
        let rules = Rules::with_custom(Arc::new(Catalog::default()), vec![], true).unwrap();
        let dirs = vec![
            NativeRow {
                path: PathBuf::from(r"C:\Downloads"),
                bytes: None,
                attributes: None,
                modified: None,
            },
            NativeRow {
                path: PathBuf::from(r"C:\Downloads\Sub"),
                bytes: None,
                attributes: None,
                modified: None,
            },
        ];
        let prepared = prepare("C:\\", dirs, &rules, &[]).unwrap();
        insert(&mut conn, id, prepared).unwrap();
        finish(&mut conn, id, "complete").unwrap();
        let dl = find_directory(&conn, id, r"C:\Downloads").unwrap().id;
        let sub = find_directory(&conn, id, r"C:\Downloads\Sub").unwrap().id;
        let files = vec![
            StoredFile {
                parent_id: None,
                name: "root.bin".into(),
                bytes: Some(2 * 1024 * 1024),
                modified: Some(1_700_000_000_000),
                attrs: Some(0x20),
            },
            StoredFile {
                parent_id: Some(dl),
                name: "Setup.MSI".into(),
                bytes: Some(3 * 1024 * 1024),
                modified: Some(1_690_000_000_000),
                attrs: Some(0x20),
            },
            StoredFile {
                parent_id: Some(sub),
                name: "tiny.txt".into(),
                bytes: Some(512),
                modified: Some(1_695_000_000_000),
                attrs: Some(0x20),
            },
        ];
        assert_eq!(insert_files(&mut conn, id, &files, true).unwrap(), 3);
        assert!(has_files(&conn, id).unwrap());
        let mut view = View {
            modified_through: Some(1_700_000_000_000),
            sort: Sort::Largest,
            ..Default::default()
        };
        let names = |v: &View, offset, limit| {
            aged_files(&conn, id, v, offset, limit, &rules).unwrap()
                .into_iter().map(|f| f.file.name).collect::<Vec<_>>()
        };
        assert_eq!(names(&view, 0, 2), ["Setup.MSI", "root.bin"]);
        assert_eq!(names(&view, 1, 2), ["root.bin", "tiny.txt"]);
        view.search = "downloads".into();
        assert_eq!(names(&view, 0, 2), ["Setup.MSI", "tiny.txt"]);
        let large = large_files(&conn, id, 10).unwrap();
        assert_eq!(large.len(), 3);
        assert_eq!(large[0].path, r"C:\Downloads\Setup.MSI");
        assert_eq!(large[1].path, r"C:\root.bin");
        assert_eq!(large[2].path, r"C:\Downloads\Sub\tiny.txt");
        assert_eq!(large_files(&conn, id, 1).unwrap()[0].path, large[0].path);
        let (path, total, page) = direct_files(&conn, id, Some(dl), FileSort::SizeDesc, 0, 10).unwrap();
        assert_eq!(path, r"C:\Downloads");
        assert_eq!((total, page.len()), (1, 1));
        assert_eq!(page[0].path, PathBuf::from(r"C:\Downloads\Setup.MSI"));
        let (msi_total, msi) = direct_files_ext(&conn, id, Path::new(r"C:\Downloads"), "msi", 10).unwrap();
        assert_eq!((msi_total, msi.len()), (1, 1));
        let (sub_total, sub_rows) = subtree_files(&conn, id, Path::new(r"C:\Downloads"), 10).unwrap();
        assert_eq!((sub_total, sub_rows.len()), (2, 2));
        let (total, second) = subtree_files_page(&conn, id, Path::new(r"C:\Downloads"), 1, 1).unwrap();
        assert_eq!(total, 2);
        assert_eq!(second[0].path, PathBuf::from(r"C:\Downloads\Sub\tiny.txt"));
        let rolled = rollup_from_stored_files(&conn, id).unwrap().unwrap();
        apply_main_inline_rollup(&mut conn, id, rolled).unwrap();
        let updated = find_directory(&conn, id, r"C:\Downloads").unwrap();
        assert_eq!(updated.bytes.as_deref(), Some((3 * 1024 * 1024 + 512).to_string().as_str()));

        let explain = |sql: &str| -> String {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let large_plan = explain(&format!(
            "SELECT d.native,f.name,f.bytes,f.modified,f.attrs
             FROM main.file f LEFT JOIN directory d ON d.id=f.parent_id AND d.snapshot=f.snapshot
             WHERE f.rowid IN (
                 SELECT rowid FROM main.file WHERE snapshot={id} AND bytes>=1048576
                 ORDER BY bytes DESC,name COLLATE NOCASE,rowid LIMIT 100)
             ORDER BY f.bytes DESC,f.name COLLATE NOCASE,f.rowid"
        ));
        assert!(large_plan.contains("file_large"), "{large_plan}");
        let direct_plan = explain(&format!(
            "SELECT name,bytes,modified,attrs FROM main.file
             WHERE snapshot={id} AND parent_id IS {dl}
             ORDER BY bytes DESC,name COLLATE NOCASE,rowid LIMIT 100"
        ));
        assert!(direct_plan.contains("file_parent_size"), "{direct_plan}");
        assert!(
            !direct_plan.contains("USE TEMP B-TREE FOR ORDER BY"),
            "{direct_plan}"
        );

        // 老库没有父目录索引时，仍按同一子树取数，不能混入卷根的文件。
        conn.execute_batch("DROP INDEX file_parent_size").unwrap();
        let (total, tail) =
            subtree_files_page(&conn, id, Path::new(r"C:\Downloads"), 1, 10).unwrap();
        assert_eq!((total, tail.len()), (2, 1));
        assert_eq!(tail[0].path, second[0].path);
    }

    #[test]
    fn file_pages_keep_ties_and_late_matches_across_batches() -> Result<()> {
        let home = TestDir::new("file-pages");
        let mut conn = initialize(&home.0.join("inventory.sqlite3"))?;
        let scope = r"C:\";
        let id = begin(&mut conn, scope, SOURCE, true, true, None)?;
        let rules = Rules::load(&Catalog::default())?;
        let dir = Path::new(r"C:\日志");
        let row = NativeRow {
            path: dir.into(),
            bytes: Some(1 << 32),
            attributes: Some(16),
            modified: None,
        };
        let preview = insert(&mut conn, id, prepare(scope, vec![row], &rules, &[])?)?;
        let parent = find_directory(&conn, id, dir.to_str().unwrap())?.id;
        let mut cap = Capture::open(&home.0, id, preview)?;
        let mut files: Vec<_> = (0..=SEARCH_WINDOW)
            .map(|n| StoredFile {
                parent_id: Some(parent),
                name: format!("z-{n:04}.log"),
                bytes: Some(1 << 20),
                modified: Some(i64::from(SEARCH_WINDOW + 1 - n)),
                attrs: Some(32),
            })
            .collect();
        // 同名同大小的两行分处两个写入批次，修改时间与写入顺序相反。
        files[63].name = "A.log".into();
        files[64].name = "a.log".into();
        files[64].parent_id = None;
        files.last_mut().unwrap().name = "late.log".into();
        // 未知大小排在末尾。同名时直属文件保持写入顺序，子树还要比较原始大小写。
        for name in ["a.bin", "A.bin"] {
            files.push(StoredFile {
                parent_id: Some(parent),
                name: name.to_owned(),
                bytes: None,
                modified: None,
                attrs: Some(32),
            });
        }
        assert_eq!(cap.append_files(&files)?, SEARCH_WINDOW + 3);
        cap.mark_files_complete(true);
        cap.publish("complete", 3, |_| Ok(()))?;
        let top = large_files(&conn, id, 2)?;
        assert_eq!(top[0].path, r"C:\日志\A.log");
        assert_eq!(top[1].path, r"C:\a.log");
        let (count, leaf) = subtree_files_page(&conn, id, Path::new("C:/日志/"), 0, 1)?;
        assert_eq!(count, SEARCH_WINDOW + 2);
        assert_eq!(leaf[0].path.as_os_str(), dir.join("A.log").as_os_str());
        for sort in [FileSort::SizeDesc, FileSort::SizeAsc] {
            let (_, total, tail) = direct_files(&conn, id, Some(parent), sort, count - 1, 5)?;
            assert_eq!((total, tail.len()), (count, 1));
            assert_eq!(tail[0].path, dir.join("A.bin"));
        }
        let (_, tail) = subtree_files_page(&conn, id, dir, count - 1, 5)?;
        assert_eq!(tail[0].path, dir.join("a.bin"));
        let (count, all) = subtree_files_page(&conn, id, Path::new(scope), 1, 1)?;
        assert_eq!(count, SEARCH_WINDOW + 3);
        assert_eq!(all[0].path, dir.join("A.log"));
        let (_, tail) = subtree_files_page(&conn, id, Path::new(scope), count - 1, 5)?;
        assert_eq!(tail[0].path, dir.join("a.bin"));

        let search = |term: &str, offset| -> Result<Vec<String>> {
            let view = View {
                modified_through: Some(5000),
                sort: Sort::Largest,
                search: term.to_owned(),
                ..Default::default()
            };
            Ok(aged_files(&conn, id, &view, offset, 2, &rules)?
                .into_iter()
                .map(|r| r.file.name)
                .collect())
        };
        assert_eq!(search(".LOG", 63)?, ["A.log", "a.log"]);
        assert_eq!(search(r"日志\z-", 0)?, ["z-0000.log", "z-0001.log"]);
        assert_eq!(search("late", 0)?, ["late.log"]);
        assert!(search("%", 0)?.is_empty());
        assert!(search("z_0000", 0)?.is_empty());
        assert_eq!(search("日志", SEARCH_WINDOW - 1)?, ["late.log"]);
        assert_eq!(
            search(".log", SEARCH_WINDOW - 1)?,
            [
                format!("z-{:04}.log", SEARCH_WINDOW - 1),
                "late.log".to_owned()
            ]
        );
        // 旧版只含排行索引。还要能恢复不完整的临时视图，不能误读管理库。
        let schema = files::bind(&conn, id)?;
        conn.execute_batch(&format!(
            "DROP VIEW temp.file;
             DROP INDEX {schema}.file_aged;
             DROP INDEX {schema}.file_parent_size;
             CREATE INDEX {schema}.file_parent_size ON file(parent_id,bytes DESC);"
        ))?;
        assert_eq!(subtree_files(&conn, id, dir, 1)?.0, SEARCH_WINDOW + 2);
        assert_eq!(search("LaTe", 0)?, ["late.log"]);
        assert_eq!(search(".log", 63)?, ["A.log", "a.log"]);
        Ok(())
    }

    #[test]
    fn detached_snapshot_uses_junk_index_and_persists_class_summary() {
        let home = TestDir::new("detached-class-summary");
        let path = home.0.join("inventory.sqlite3");
        let mut conn = initialize(&path).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let rules = Rules::with_custom(Arc::new(Catalog::default()), vec![], true).unwrap();
        let batch1 = prepare(
            "C:\\",
            vec![NativeRow {
                path: PathBuf::from(r"C:\Temp\a"),
                bytes: Some(4096),
                attributes: None,
                modified: None,
            }],
            &rules,
            &[],
        )
        .unwrap();
        let preview = insert(&mut conn, id, batch1).unwrap();
        let mut cap = Capture::open(&home.0, id, preview).unwrap();
        let batch2 = prepare(
            "C:\\",
            ["cache2", "cache1"].map(|name| NativeRow {
                path: PathBuf::from(r"C:\Users\Demo\AppData\Local\Temp").join(name),
                bytes: Some(8192),
                attributes: None,
                modified: Some(8),
            }).to_vec(),
            &rules,
            &[],
        )
        .unwrap();
        cap.append(batch2).unwrap();
        let files = [
            ("z", Some(8), Some(1_048_576)),
            ("a", Some(1), Some(1_048_576)),
            ("no-date", None, Some(2_000_000)),
            ("small", Some(1), Some(10)),
            ("unknown", Some(2), None),
        ]
        .map(|(name, modified, bytes)| StoredFile {
            parent_id: None,
            name: name.into(),
            modified,
            bytes,
            attrs: None,
        });
        cap.append_files(&files).unwrap();
        cap.mark_files_complete(true);
        // 真实大卷的文件批次足以提前完成全部目录工作，发布不得重复建索引或漏掉汇总。
        for _ in 0..15 {
            cap.prepare_directories().unwrap();
        }
        let published = cap.publish("complete", 3, |_| Ok(())).unwrap();
        files::release(&conn).unwrap();

        let schema = files::bind(&conn, id).unwrap();
        assert_ne!(schema, "main");
        let counts = purpose_counts(&conn, id).unwrap();
        assert_eq!(counts.iter().map(|(_, n)| n).sum::<u32>(), 3);
        let by_purpose = View {
            mode: Mode::All,
            purpose: Some(counts[0].0),
            sort: Sort::Largest,
            modified_through: Some(8),
            ..Default::default()
        };
        let first = page(&conn, id, published.revision, by_purpose.clone(), None, 1).unwrap();
        assert_eq!(first.rows[0].name, "cache1");
        assert!(first.next.is_some());
        let last = page(&conn, id, published.revision, by_purpose, first.next, 1).unwrap();
        assert_eq!(last.rows[0].name, "cache2");
        assert!(last.next.is_none());
        let view = View {
            modified_through: Some(8),
            sort: Sort::Largest,
            ..Default::default()
        };
        let page = |offset| {
            aged_files(&conn, id, &view, offset, 2, &rules)
                .unwrap()
                .into_iter()
                .map(|item| item.file.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(page(0), ["z", "a"]);
        assert_eq!(page(1), ["a", "small"]);
        assert_eq!(page(2), ["small", "unknown"]);
        let hits = find_directories_by_searches(
            &conn,
            id,
            &[
                r"c:\users\demo\appdata\local\temp\cache1".into(),
                r"d:\users\demo\appdata\local\temp\cache1".into(),
            ],
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        let filter = cleanup::cleanup_filter(false).unwrap();
        let plan: String = conn.query_row(
            &format!("EXPLAIN QUERY PLAN SELECT id,search,deletability,attrs FROM {schema}.directory
                       WHERE snapshot=?1 AND {filter}"),
            [id], |row| row.get(3),
        ).unwrap();
        assert!(plan.contains("directory_cleanup"), "{plan}");
        for (index, filter) in [
            ("directory_junk_size", "d.junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')"),
            ("directory_purpose_size", "d.purpose='cache' AND d.modified BETWEEN 1 AND 8"),
        ] {
            let plan = conn
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN SELECT id FROM {schema}.directory d INDEXED BY {index}
                     WHERE d.snapshot={id} AND {filter}
                     ORDER BY d.bytes DESC,d.name COLLATE NOCASE,d.id LIMIT 100"
                ))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(std::result::Result::unwrap)
                .collect::<Vec<_>>()
                .join(" | ");
            assert!(plan.contains(index), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }

        let expected = class_totals(&conn, id, &schema).unwrap();
        let summary = classification_summary(&conn, id).unwrap();
        assert_eq!(summary.top_candidate_count, expected.0);
        assert_eq!(summary.top_candidate_bytes, expected.1);
        assert_eq!(summary.top_candidates_missing_size, expected.2);
    }

    #[test]
    fn detached_snapshot_persists_software_summary_matching_live_owners() {
        let home = TestDir::new("detached-software-summary");
        let path = home.0.join("inventory.sqlite3");
        let mut conn = initialize(&path).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let mut catalog = Catalog::default();
        catalog.records.push(crate::software::SoftwareRecord {
            id: "uninstall:demo-app".into(),
            name: "DemoApp".into(),
            publisher: None,
            version: Some("1.0".into()),
            sources: vec!["uninstall".into()],
            installation: None,
            location: Some(PathBuf::from(r"C:\Apps\DemoApp")),
        });
        let rules = Rules::with_custom(Arc::new(catalog), vec![], true).unwrap();
        let batch1 = prepare(
            "C:\\",
            vec![
                NativeRow {
                    path: PathBuf::from(r"C:\Apps\DemoApp"),
                    bytes: Some(1000),
                    attributes: None,
                    modified: None,
                },
                NativeRow {
                    path: PathBuf::from(r"C:\Apps\DemoApp\Cache"),
                    bytes: Some(300),
                    attributes: None,
                    modified: None,
                },
                NativeRow {
                    path: PathBuf::from(r"C:\Apps\DemoApp\Empty"),
                    bytes: None,
                    attributes: None,
                    modified: None,
                },
            ],
            &rules,
            &[],
        )
        .unwrap();
        let preview = insert(&mut conn, id, batch1).unwrap();
        let mut cap = Capture::open(&home.0, id, preview).unwrap();
        let batch2 = prepare(
            "C:\\",
            vec![
                NativeRow {
                    path: PathBuf::from(r"C:\Users\Demo\AppData\Roaming\JetBrains\PyCharm2024.3\options"),
                    bytes: Some(500),
                    attributes: None,
                    modified: None,
                },
                NativeRow {
                    path: PathBuf::from(r"C:\Users\Demo\AppData\Local\Temp\cache1"),
                    bytes: Some(200),
                    attributes: None,
                    modified: None,
                },
                NativeRow {
                    path: PathBuf::from(r"C:\Projects\CustomTool\Cache"),
                    bytes: Some(400),
                    attributes: None,
                    modified: None,
                },
            ],
            &rules,
            &[],
        )
        .unwrap();
        cap.append(batch2).unwrap();
        let info = cap.publish("complete", 3, |_| Ok(())).unwrap();
        files::release(&conn).unwrap();

        // Compare persisted summary against live prepare_owners + software_group_bytes.
        let cached = summary(&conn, id, true).unwrap();
        let owner_rows: i64 = conn
            .query_row("SELECT count(*) FROM owner_snapshot", [], |r| r.get(0))
            .unwrap();
        assert_eq!(owner_rows, 0, "persisted software_summary should bypass prepare_owners");
        let schema = files::bind(&conn, id).unwrap();
        assert!(stored_owners(&conn, &schema).unwrap());

        prepare_owners(&conn, &info).unwrap();
        let owner_delta = format!(
            "SELECT count(*) FROM (
                SELECT node,product,title FROM software_owner
                EXCEPT SELECT n.node,k.product,k.title FROM {schema}.owner_node n
                       JOIN {schema}.owner_key k ON n.owner=k.id
            )"
        );
        assert_eq!(conn.query_row(&owner_delta, [], |r| r.get::<_, u32>(0)).unwrap(), 0);
        let mut live_purposes = HashMap::new();
        let live_groups = software_group_bytes(&conn, id, &mut live_purposes).unwrap();
        let mut live_counts: Vec<_> = live_groups
            .iter()
            .map(|(k, n, c, _)| (k.clone(), n.clone(), *c))
            .collect();
        live_counts.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
        let live_registered: HashSet<String> = conn
            .prepare("SELECT DISTINCT product FROM owner_map WHERE source LIKE 'uninstall:%' OR source LIKE 'package:%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let live_path_only: HashSet<String> = conn
            .prepare("SELECT product FROM (SELECT source,product FROM owner_map UNION ALL SELECT source,product FROM scoped_owner) GROUP BY product HAVING MIN(source LIKE 'path:%')=1")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();

        assert_eq!(cached.group_bytes, live_groups);
        assert_eq!(cached.groups, live_counts);
        assert_eq!(cached.software_purposes, live_purposes);
        assert_eq!(
            cached.snapshot_registered.into_iter().collect::<HashSet<_>>(),
            live_registered
        );
        assert_eq!(
            cached.path_only.into_iter().collect::<HashSet<_>>(),
            live_path_only
        );

        let (_, cached_ids) = software_group_ids(&conn, id).unwrap();
        let live_ids: HashSet<String> = live_groups
            .into_iter()
            .map(|g| g.0)
            .filter(|p| p != "shared:review")
            .collect();
        assert_eq!(cached_ids, live_ids);

        // Verify rollup refreshes persisted software_summary.
        let mut sizes = rollup_targets(&conn, id).unwrap();
        let empty = sizes.get_mut(Path::new(r"C:\Apps\DemoApp\Empty")).unwrap();
        empty.known_sum = 77;
        empty.known_files = 1;
        publish_rollup(&mut conn, id, info.revision, sizes).unwrap();
        let after_rollup = summary(&conn, id, true).unwrap();
        let demo = after_rollup
            .group_bytes
            .iter()
            .find(|g| g.1 == "DemoApp")
            .unwrap();
        assert_eq!(demo.3.as_deref(), Some("1000"));

        // Verify reclassify refreshes persisted software_summary.
        let custom = crate::settings::CustomRule {
            id: "r1".into(),
            enabled: true,
            software_name: "MyCustomTool".into(),
            software_category: SoftwareCategory::Development,
            match_type: crate::settings::CustomMatchType::PathPrefix,
            root: None,
            pattern: r"C:\Projects\CustomTool".into(),
            apply_to_children: true,
            purpose: Purpose::Cache,
            system_scope: SystemScope::ThirdParty,
            junk_class: JunkClass::RebuildableCache,
            deletability: Deletability::ConditionalDelete,
            risk_level: RiskLevel::Low,
            summary: "test".into(),
            impact: "test".into(),
            precondition: Some("test".into()),
            updated_at: 0,
        };
        let new_rules = Rules::with_custom(Arc::new(Catalog::default()), vec![custom], true).unwrap();
        reclassify(&mut conn, id, &new_rules, |_| Ok(()), || Ok(())).unwrap();
        let after_reclass = summary(&conn, id, true).unwrap();
        assert!(
            after_reclass
                .group_bytes
                .iter()
                .any(|g| g.1 == "MyCustomTool" && g.3.as_deref() == Some("400")),
            "{:?}",
            after_reclass.group_bytes
        );
        // Verify project_summary and insight_summary were persisted in the detached snapshot.
        let schema = files::bind(&conn, id).unwrap();
        assert!(has_schema_table(&conn, &schema, "project_summary").unwrap());
        assert!(has_schema_table(&conn, &schema, "insight_summary").unwrap());
        let rev = snapshot(&conn, id).unwrap().revision;
        let cached_projects = project_usage(&conn, id, rev).unwrap();
        let live_projects = compute_project_usage(&conn, id, &schema).unwrap();
        assert_eq!(
            serde_json::to_value(&cached_projects).unwrap(),
            serde_json::to_value(&live_projects).unwrap()
        );
        let (_, cached_insights) = insight_candidates_meta(&conn, id).unwrap();
        let (live_insights, _) = compute_insight_candidates(&conn, id, &schema).unwrap();
        assert_eq!(
            serde_json::to_value(&cached_insights).unwrap(),
            serde_json::to_value(&live_insights).unwrap()
        );
    }

    #[test]
    fn main_snapshot_caches_classification_and_software_summary_and_invalidates() {
        let home = TestDir::new("main-snapshot-cache");
        let path = home.0.join("inventory.sqlite3");
        let mut conn = initialize(&path).unwrap();
        let id = begin(&mut conn, "C:\\", "test", true, false, None).unwrap();
        let cache_rule = crate::settings::CustomRule {
            id: "cache-test".into(),
            enabled: true,
            software_name: "CacheApp".into(),
            software_category: SoftwareCategory::Utility,
            match_type: crate::settings::CustomMatchType::PathPrefix,
            root: None,
            pattern: r"C:\CacheRoot".into(),
            apply_to_children: true,
            purpose: Purpose::Cache,
            system_scope: SystemScope::ThirdParty,
            junk_class: JunkClass::RebuildableCache,
            deletability: Deletability::ConditionalDelete,
            risk_level: RiskLevel::Low,
            summary: "test".into(),
            impact: "test".into(),
            precondition: None,
            updated_at: 0,
        };
        let rules = Rules::with_custom(Arc::new(Catalog::default()), vec![cache_rule], true).unwrap();
        let batch = prepare(
            "C:\\",
            vec![
                NativeRow {
                    path: PathBuf::from(r"C:\CacheRoot\cache1"),
                    bytes: Some(4096),
                    attributes: None,
                    modified: None,
                },
                NativeRow {
                    path: PathBuf::from(r"C:\CacheRoot\cache2"),
                    bytes: None,
                    attributes: None,
                    modified: None,
                },
            ],
            &rules,
            &[],
        )
        .unwrap();
        insert(&mut conn, id, batch).unwrap();
        let info = finish(&mut conn, id, "complete").unwrap();

        // Background prewarm should populate all 4 summary caches without any user click.
        warm_missing_caches(&conn).unwrap();
        let warmed_count: i64 = conn
            .query_row(
                "SELECT count(*) FROM main.snapshot_cache WHERE snapshot=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(warmed_count, 4);

        let class_1 = classification_summary(&conn, id).unwrap();
        assert_eq!(class_1.top_candidate_count, 2);
        assert_eq!(class_1.top_candidates_missing_size, 1);
        assert_eq!(class_1.top_candidate_bytes.as_deref(), Some("4096"));
        let soft_1 = summary(&conn, id, true).unwrap();
        let cached_count: i64 = conn
            .query_row(
                "SELECT count(*) FROM main.snapshot_cache WHERE snapshot=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cached_count, 4);

        // Fresh connection should hit main.snapshot_cache without running prepare_owners.
        let fresh = initialize(&path).unwrap();
        let soft_2 = summary(&fresh, id, true).unwrap();
        let owner_rows: i64 = fresh
            .query_row("SELECT count(*) FROM owner_snapshot", [], |r| r.get(0))
            .unwrap();
        assert_eq!(owner_rows, 0);
        assert_eq!(soft_2.group_bytes, soft_1.group_bytes);
        let class_2 = classification_summary(&fresh, id).unwrap();
        assert_eq!(class_2.top_candidate_bytes, class_1.top_candidate_bytes);
        assert_eq!(class_2.top_candidate_count, class_1.top_candidate_count);
        drop(fresh);

        // Read-only connection should read cache cleanly without failing on write.
        let ro = open_readonly(&home.0).unwrap();
        let class_ro = classification_summary(&ro, id).unwrap();
        assert_eq!(class_ro.top_candidate_bytes, class_1.top_candidate_bytes);
        let soft_ro = summary(&ro, id, true).unwrap();
        assert_eq!(soft_ro.group_bytes, soft_1.group_bytes);
        drop(ro);

        // Rollup invalidates cache and refreshes values.
        let old_summary = read_software_summary_cache(&conn, id, "main", &info)
            .unwrap()
            .unwrap();
        let mut sizes = rollup_targets(&conn, id).unwrap();
        let c2 = sizes
            .get_mut(Path::new(r"C:\CacheRoot\cache2"))
            .unwrap();
        c2.known_sum = 2048;
        c2.known_files = 1;
        publish_rollup(&mut conn, id, info.revision, sizes).unwrap();
        // 模拟旧版本的预热任务晚于补算提交，不能重新填入已失效的汇总。
        write_main_cache(&conn, &info, SOFTWARE_CACHE_KIND, SOFTWARE_CACHE_VER, &old_summary);
        let after_count: i64 = conn
            .query_row(
                "SELECT count(*) FROM main.snapshot_cache WHERE snapshot=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after_count, 0);
        let class_3 = classification_summary(&conn, id).unwrap();
        assert_eq!(class_3.top_candidates_missing_size, 0);
        assert_eq!(class_3.top_candidate_bytes.as_deref(), Some("6144"));

        // Reclassify invalidates cache.
        reclassify(&mut conn, id, &rules, |_| Ok(()), || Ok(())).unwrap();
        let after_reclass: i64 = conn
            .query_row(
                "SELECT count(*) FROM main.snapshot_cache WHERE snapshot=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after_reclass, 0);
    }
}
