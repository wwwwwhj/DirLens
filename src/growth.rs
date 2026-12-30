use crate::{
    db,
    model::{Error, Result, Snapshot},
    software::decode,
};
use rusqlite::{Connection, Rows};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

const LIMIT: usize = 50;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotRef {
    pub id: i64,
    pub revision: u32,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    only_before: u32,
    only_after: u32,
    missing_size: u32,
    different_size_basis: u32,
    owner_changed: u32,
    ambiguous_path: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub volume_delta_bytes: Option<String>,
    pub directory_net_bytes: Option<String>,
    pub root_file_net_bytes: Option<String>,
    pub unexplained_bytes: Option<String>,
    pub root_files: Option<Vec<Change>>,
    pub directory_growth: Vec<Change>,
    pub directory_decline: Vec<Change>,
    pub visible_once: Vec<Change>,
    pub software_growth: Vec<Change>,
    pub software_decline: Vec<Change>,
    pub coverage: Coverage,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub key: String,
    pub name: String,
    pub before_bytes: Option<String>,
    pub after_bytes: Option<String>,
    pub delta_bytes: Option<String>,
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_file: Option<&'static str>,
    #[serde(skip)]
    directory: Option<DirectoryPair>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct DirectoryPair {
    before: Option<i64>,
    after: Option<i64>,
}

pub struct Breakdown {
    pub parent: Change,
    pub rows: Vec<Change>,
    pub files_complete: bool,
}

impl Change {
    pub fn is_directory(&self) -> bool {
        self.directory.is_some()
    }

    fn new(
        key: String,
        name: String,
        before: Option<u128>,
        after: Option<u128>,
        state: &'static str,
    ) -> Self {
        Self {
            key,
            name,
            directory: None,
            system_file: None,
            before_bytes: before.map(|n| n.to_string()),
            after_bytes: after.map(|n| n.to_string()),
            delta_bytes: before
                .zip(after)
                .filter(|_| state == "compared")
                .map(|(a, b)| (b as i128 - a as i128).to_string()),
            state,
        }
    }
}

struct Owner {
    product: String,
    title: String,
}

struct Entry {
    id: i64,
    path: String,
    bytes: Option<u64>,
    indexed: bool,
    owner: Option<Owner>,
}

fn next_entry(rows: &mut Rows<'_>) -> Result<Option<Entry>> {
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(Some(Entry {
        id: row.get(0)?,
        path: row.get(1)?,
        bytes: row.get(2)?,
        indexed: row.get::<_, String>(3)? == "indexed",
        owner: match row.get(4)? {
            Some(product) => Some(Owner {
                product,
                title: row.get(5)?,
            }),
            None => None,
        },
    }))
}

fn take_path(
    rows: &mut Rows<'_>,
    next: &mut Option<Entry>,
    path: &str,
    ambiguous: &mut bool,
) -> Result<Option<Entry>> {
    if next.as_ref().is_none_or(|entry| entry.path != path) {
        return Ok(None);
    }
    let first = next.take();
    *next = next_entry(rows)?;
    // A case-sensitive Windows directory can contain two entries with the same normalized path.
    while next.as_ref().is_some_and(|entry| entry.path == path) {
        *ambiguous = true;
        *next = next_entry(rows)?;
    }
    Ok(first)
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Amounts {
    before: u128,
    after: u128,
}

impl Amounts {
    fn delta(self) -> i128 {
        self.after as i128 - self.before as i128
    }

    fn without(self, subtree: Self) -> Option<Self> {
        Some(Self {
            before: self.before.checked_sub(subtree.before)?,
            after: self.after.checked_sub(subtree.after)?,
        })
    }
}

struct Span {
    path: String,
    owner: Option<Owner>,
    total: Option<(Amounts, bool)>,
    remaining: Option<Amounts>,
}

#[derive(Default, Serialize, Deserialize)]
struct SoftwareGrowth {
    #[serde(skip)]
    spans: Vec<Span>,
    totals: BTreeMap<String, (String, Amounts)>,
}

impl SoftwareGrowth {
    fn observe(
        &mut self,
        path: &str,
        stable_owner: Option<Owner>,
        one_sided_owner: Option<&Owner>,
        measured: Option<(Amounts, bool)>,
    ) {
        self.close_before(path);
        if let Some(parent) = self.spans.last() {
            if one_sided_owner.is_some_and(|owner| same_owner(Some(owner), parent.owner.as_ref())) {
                return;
            }
            if same_owner(parent.owner.as_ref(), stable_owner.as_ref())
                && (stable_owner.is_none() || parent.total.is_some() || measured.is_none())
            {
                return;
            }
        } else if stable_owner.is_none() {
            return;
        }
        self.spans.push(Span {
            path: path.into(),
            owner: stable_owner,
            total: measured,
            remaining: measured.map(|(amounts, _)| amounts),
        });
    }

    fn close_before(&mut self, path: &str) {
        while self
            .spans
            .last()
            .is_some_and(|span| !path.starts_with(&span.path))
        {
            let span = self.spans.pop().expect("last span exists");
            if let Some(parent) = self.spans.last_mut() {
                // Subtract the whole child boundary, including descendants attributed elsewhere.
                // Missing, mixed-basis or inconsistent sizes make the parent remainder unusable.
                parent.remaining = parent.remaining.and_then(|remaining| {
                    let (child, indexed) = span.total?;
                    if parent.total?.1 != indexed {
                        return None;
                    }
                    remaining.without(child)
                });
            }
            if let (Some(owner), Some(amounts)) = (span.owner, span.remaining) {
                let (_, total) = self
                    .totals
                    .entry(owner.product)
                    .or_insert((owner.title, Amounts::default()));
                total.before += amounts.before;
                total.after += amounts.after;
            }
        }
    }

    fn finish(&mut self, search: &str) -> (Vec<Change>, Vec<Change>) {
        self.close_before("");
        let (mut growth, mut decline) = (Vec::new(), Vec::new());
        for (product, (name, amounts)) in &self.totals {
            if !search.is_empty() && !name.to_lowercase().contains(search) {
                continue;
            }
            match amounts.delta().cmp(&0) {
                Ordering::Greater => {
                    growth.push((amounts.delta().unsigned_abs(), name, product, amounts))
                }
                Ordering::Less => {
                    decline.push((amounts.delta().unsigned_abs(), name, product, amounts))
                }
                Ordering::Equal => {}
            }
        }
        let rank = |mut rows: Vec<(u128, &String, &String, &Amounts)>| {
            rows.sort_unstable_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.cmp(b.1))
                    .then_with(|| a.2.cmp(b.2))
            });
            rows.into_iter()
                .take(LIMIT)
                .map(|(_, name, product, amounts)| {
                    Change::new(
                        product.clone(),
                        db::display_limit(name.clone()),
                        Some(amounts.before),
                        Some(amounts.after),
                        "compared",
                    )
                })
                .collect()
        };
        (rank(growth), rank(decline))
    }
}

fn same_owner(left: Option<&Owner>, right: Option<&Owner>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a.product == b.product,
        (None, None) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Finding {
    // 两份输入已经按路径归并，序号可以打破同大小的平局，无需复制全部路径。
    order: u32,
    nodes: DirectoryPair,
    before: Option<u64>,
    after: Option<u64>,
    magnitude: Option<u64>,
}

impl Finding {
    fn state(&self) -> &'static str {
        match (self.nodes.before, self.nodes.after) {
            (Some(_), Some(_)) => "compared",
            (Some(_), None) => "only_before",
            _ => "only_after",
        }
    }
}

fn rank_directories(conn: &Connection, mut findings: Vec<Finding>) -> Result<Vec<Change>> {
    let compare = |a: &Finding, b: &Finding| {
        b.magnitude
            .cmp(&a.magnitude)
            .then_with(|| a.order.cmp(&b.order))
    };
    let mut selected = BTreeMap::<&str, BTreeSet<String>>::new();
    let mut result = Vec::new();
    let mut native=conn.prepare_cached("SELECT native,rtrim(replace(search,'/',char(92)),char(92))||char(92) FROM directory WHERE id=?1")?;
    // 父子去重可能消耗整个前 50，按需扩大有序前缀，避免每次搜索都对所有变化全排序。
    let mut rest = findings.as_mut_slice();
    let mut window = LIMIT;
    while !rest.is_empty() && result.len() < LIMIT {
        let n = rest.len().min(window);
        if n < rest.len() {
            rest.select_nth_unstable_by(n, compare);
        }
        let (batch, tail) = rest.split_at_mut(n);
        rest = tail;
        window = window.saturating_mul(2);
        batch.sort_unstable_by(compare);
        for row in batch.iter() {
            use std::ops::Bound::{Included, Unbounded};
            let node = row
                .nodes
                .after
                .or(row.nodes.before)
                .expect("ranked directory");
            let (value, path): (Vec<u8>, String) =
                native.query_row([node], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let selected = selected.entry(row.state()).or_default();
            // Selected subtrees are disjoint. In path order only the adjacent entries can overlap.
            if selected
                .range::<str, _>((Unbounded, Included(path.as_str())))
                .next_back()
                .is_some_and(|parent| path.starts_with(parent))
                || selected
                    .range::<str, _>((Included(path.as_str()), Unbounded))
                    .next()
                    .is_some_and(|child| child.starts_with(&path))
            {
                continue;
            }
            let mut change = Change::new(
                node.to_string(),
                db::display_limit(decode(&value).to_string_lossy().into_owned()),
                row.before.map(u128::from),
                row.after.map(u128::from),
                row.state(),
            );
            change.directory = Some(row.nodes);
            result.push(change);
            selected.insert(path);
            if result.len() == LIMIT {
                break;
            }
        }
    }
    Ok(result)
}

pub fn compare(conn: &Connection, before: SnapshotRef, after: SnapshotRef) -> Result<Comparison> {
    search_changes(conn, before, after, "")
}

fn checked_pair(
    conn: &Connection,
    before: SnapshotRef,
    after: SnapshotRef,
) -> Result<(Snapshot, Snapshot)> {
    let old = db::snapshot(conn, before.id)?;
    let new = db::snapshot(conn, after.id)?;
    if old.revision != before.revision || new.revision != after.revision {
        return Err(Error::new(
            "snapshot_stale",
            "快照已变化，请刷新采集记录后重试",
        ));
    }
    if old.id >= new.id
        || old.scope != new.scope
        || old.volume_id.is_empty()
        || old.volume_id != new.volume_id
        || old.state != "complete"
        || new.state != "complete"
    {
        return Err(Error::new(
            "growth_selection",
            "请选择同一盘中按时间先后的两份完整快照",
        ));
    }
    if old.source != new.source {
        return Err(Error::new(
            "growth_source",
            "两份快照的采集来源不同，无法对比",
        ));
    }
    Ok((old, new))
}

// 缓存只属于当前服务和数据库。每次打开独立读事务，避免历史排序占用交互读写队列。
pub struct HistorySearch {
    home: std::path::PathBuf,
    last: Option<Changes>,
}

#[derive(Serialize, Deserialize)]
struct Changes {
    #[serde(skip)]
    pending: Option<db::derived::Key>,
    revisions: [(i64, u32); 2],
    rows: Vec<(String, Finding)>,
    software: SoftwareGrowth,
    coverage: Coverage,
    net: Option<i128>,
}

impl HistorySearch {
    pub fn new(home: &std::path::Path) -> Self {
        Self {
            home: home.to_owned(),
            last: None,
        }
    }

    pub fn search(
        &mut self,
        before: SnapshotRef,
        after: SnapshotRef,
        search: &str,
    ) -> Result<Comparison> {
        let mut conn = db::open_readonly(&self.home)?;
        let tx = conn.transaction()?;
        let result = search_with_cache(&tx, before, after, search, Some(&mut self.last))?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn persist(&mut self, db: &db::Db) {
        if let Some(changes) = &mut self.last
            && let Some(key) = changes.pending.take()
        {
            key.save(db, changes);
        }
    }
}

pub fn search_changes(
    conn: &Connection,
    before: SnapshotRef,
    after: SnapshotRef,
    search: &str,
) -> Result<Comparison> {
    search_with_cache(conn, before, after, search, None)
}

fn search_with_cache(
    conn: &Connection,
    before: SnapshotRef,
    after: SnapshotRef,
    search: &str,
    mut cache: Option<&mut Option<Changes>>,
) -> Result<Comparison> {
    if search.encode_utf16().count() > 256 {
        return Err(Error::new("limits", "搜索最多 256 个 UTF-16 单元"));
    }
    let trimmed = search.trim().to_lowercase();
    let name_search = trimmed.as_str();
    let search = trimmed.replace('/', "\\");
    let (old, new) = checked_pair(conn, before, after)?;

    let revisions = [(old.id, old.revision), (new.id, new.revision)];
    let mut rankings: [Vec<Finding>; 3] = Default::default();
    let mut select = |path: &str, mut row: Finding| {
        if path.contains(&search) {
            let group = if row.state() != "compared" {
                2
            } else {
                usize::from(row.after < row.before)
            };
            row.order = rankings[group].len() as u32;
            rankings[group].push(row);
        }
    };
    // 持久化全部变化行，筛选和父子去重仍在当前请求执行。只读 CLI 也能复用已保存的结果。
    let mut temporary = None;
    let last = cache.as_deref_mut().unwrap_or(&mut temporary);
    let mut pending = None;
    if last.as_ref().is_none_or(|v| v.revisions != revisions) {
        pending = db::derived::Key::history(conn, &old, &new);
        *last = pending.as_ref().and_then(|k| k.load::<Changes>(conn))
            .filter(|v| v.revisions == revisions && v.rows.iter().all(|(_, row)| {
                row.nodes.before.is_some() || row.nodes.after.is_some()
            }));
    }
    if let Some(hit) = last {
        db::files::pair(conn, old.id, new.id)?;
        for (path, row) in &hit.rows {
            select(path, *row);
        }
        return ranked(
            conn,
            rankings,
            &mut hit.software,
            name_search,
            hit.coverage.clone(),
            hit.net,
            (&old, &new),
        );
    }
    // 只保留发生变化的路径。大规模变更超过预算时仍完成本次筛选，不缓存截断结果。
    let mut saved = Vec::new();
    let mut budget = 24 * 1024 * 1024usize;
    let mut record = |path: String, row: Finding| {
        select(&path, row);
        if cache.is_some() {
            let cost = path.capacity() + 2 * size_of::<(String, Finding)>();
            if let Some(left) = budget.checked_sub(cost) {
                budget = left;
                saved.push((path, row));
            } else {
                cache = None;
                saved = Vec::new();
            }
        }
    };

    struct ClearGrowthOwner<'a>(&'a Connection);
    impl Drop for ClearGrowthOwner<'_> {
        fn drop(&mut self) {
            let _ = self.0.execute("DELETE FROM growth_owner", []);
        }
    }
    conn.execute_batch("CREATE TEMP TABLE IF NOT EXISTS growth_owner(node INTEGER PRIMARY KEY,product TEXT,title TEXT);
        DELETE FROM growth_owner;")?;
    let _clear_growth_owner = ClearGrowthOwner(conn);
    let source = |info: &Snapshot| -> Result<String> {
        let schema = db::files::bind(conn, info.id)?;
        let owners = if db::stored_owners(conn, &schema)? {
            format!("LEFT JOIN {schema}.owner_node n ON n.node=d.id
                     LEFT JOIN {schema}.owner_key o ON o.id=n.owner AND o.product<>'shared:review'")
        } else {
            // prepare_owners 只缓存一份快照，先保存旧归属，再准备新归属。
            db::prepare_owners(conn, info)?;
            conn.execute("INSERT INTO growth_owner SELECT node,product,title FROM software_owner WHERE product<>'shared:review'", [])?;
            "LEFT JOIN growth_owner o ON o.node=d.id".to_owned()
        };
        Ok(format!(
            "SELECT d.id,rtrim(replace(d.search,'/',char(92)),char(92))||char(92) AS path,
                    CASE WHEN d.size_state<>'partial' THEN d.bytes END,d.size_state,o.product,o.title
             FROM {schema}.directory d {owners} WHERE d.snapshot=?1 ORDER BY path,d.id"
        ))
    };
    let (left_sql, right_sql) = (source(&old)?, source(&new)?);
    db::files::pair(conn, old.id, new.id)?;
    let (mut left, mut right) = (conn.prepare(&left_sql)?, conn.prepare(&right_sql)?);
    let (mut left, mut right) = (left.query([old.id])?, right.query([new.id])?);
    let (mut a, mut b) = (next_entry(&mut left)?, next_entry(&mut right)?);
    let mut software = SoftwareGrowth::default();
    let mut coverage = Coverage::default();
    let mut ambiguous_prefix = None::<String>;
    let same_basis = old.size_source == new.size_source;
    let mut net = None::<i128>;
    let mut counted_root = String::new();

    while let Some(path) = match (&a, &b) {
        (Some(a), Some(b)) => Some(a.path.as_str().min(&b.path)),
        (Some(entry), None) | (None, Some(entry)) => Some(entry.path.as_str()),
        (None, None) => None,
    }
    .map(str::to_owned)
    {
        let mut ambiguous = false;
        let prior = take_path(&mut left, &mut a, &path, &mut ambiguous)?;
        let later = take_path(&mut right, &mut b, &path, &mut ambiguous)?;
        if ambiguous_prefix
            .as_ref()
            .is_some_and(|prefix| path.starts_with(prefix))
        {
            coverage.ambiguous_path += 1;
            continue;
        }
        if ambiguous {
            coverage.ambiguous_path += 1;
            software.observe(&path, None, None, None);
            ambiguous_prefix = Some(path);
            continue;
        }
        match (prior, later) {
            (Some(prior), Some(later)) => {
                let stable = same_owner(prior.owner.as_ref(), later.owner.as_ref());
                coverage.owner_changed += u32::from(!stable);
                let measured = match (prior.bytes, later.bytes) {
                    (Some(before), Some(after)) if same_basis && prior.indexed == later.indexed => {
                        Some((
                            Amounts {
                                before: before.into(),
                                after: after.into(),
                            },
                            later.indexed,
                        ))
                    }
                    (Some(_), Some(_)) => {
                        coverage.different_size_basis += 1;
                        None
                    }
                    _ => {
                        coverage.missing_size += 1;
                        None
                    }
                };
                // 两次都没有独立归属的目录沿用父级，与软件占用汇总一致。
                if prior.owner.is_none() && later.owner.is_none() {
                    software.close_before(&path);
                } else {
                    software.observe(&path, later.owner.filter(|_| stable), None, measured);
                }
                if let Some((amounts, _)) = measured {
                    let delta = amounts.delta();
                    // 路径已按带分隔符的前缀排序。净变化只计最外层可比目录，
                    // 包括净变化为零的父级，避免跨增长榜和减少榜重复累计。
                    if counted_root.is_empty() || !path.starts_with(&counted_root) {
                        net = Some(net.unwrap_or_default() + delta);
                        counted_root.clone_from(&path);
                    }
                    // 先计算全卷净值，再过滤排行，匹配的子目录不会被不匹配的父目录遮蔽。
                    if delta != 0 {
                        record(
                            path,
                            Finding {
                                order: 0,
                                nodes: DirectoryPair {
                                    before: Some(prior.id),
                                    after: Some(later.id),
                                },
                                before: prior.bytes,
                                after: later.bytes,
                                magnitude: Some(delta.unsigned_abs() as u64),
                            },
                        );
                    }
                }
            }
            (prior, later) => {
                let is_after = later.is_some();
                let entry = later
                    .or(prior)
                    .expect("path appears in at least one snapshot");
                if is_after {
                    coverage.only_after += 1;
                } else {
                    coverage.only_before += 1;
                }
                if entry.owner.is_some() {
                    software.observe(&path, None, entry.owner.as_ref(), None);
                } else {
                    software.close_before(&path);
                }
                record(
                    path,
                    Finding {
                        order: 0,
                        nodes: DirectoryPair {
                            before: (!is_after).then_some(entry.id),
                            after: is_after.then_some(entry.id),
                        },
                        before: if is_after { None } else { entry.bytes },
                        after: if is_after { entry.bytes } else { None },
                        magnitude: entry.bytes,
                    },
                );
            }
        }
    }
    let result = ranked(
        conn,
        rankings,
        &mut software,
        name_search,
        coverage.clone(),
        net,
        (&old, &new),
    )?;
    if let Some(last) = cache {
        *last = Some(Changes {
            pending,
            revisions,
            rows: saved,
            coverage,
            net,
            software,
        });
    }
    Ok(result)
}

fn ranked(
    conn: &Connection,
    [growth, decline, once]: [Vec<Finding>; 3],
    software: &mut SoftwareGrowth,
    name_search: &str,
    coverage: Coverage,
    net: Option<i128>,
    (old, new): (&Snapshot, &Snapshot),
) -> Result<Comparison> {
    let (software_growth, software_decline) = software.finish(name_search);
    let directory_growth = rank_directories(conn, growth)?;
    let directory_decline = rank_directories(conn, decline)?;
    let visible_once = rank_directories(conn, once)?;
    let used = |s: &Snapshot| s.volume_used_bytes.as_ref()?.parse::<u64>().ok();
    let volume = used(new)
        .zip(used(old))
        .map(|(b, a)| i128::from(b) - i128::from(a));
    let (mut files, complete) = child_changes(conn, old, new, None)?;
    // 先汇总完整清单，再筛选显示。无法确定大小或名称冲突时不推算差额。
    let root_net = complete.then_some(&files).and_then(|rows| {
        rows.iter().try_fold(0i128, |sum, row| {
            Some(sum + row.delta_bytes.as_ref()?.parse::<i128>().ok()?)
        })
    });
    let unexplained = volume.zip(net).zip(root_net).map(|((v, d), f)| v - d - f);
    if !name_search.is_empty() {
        let term = name_search.replace('/', "\\");
        files.retain(|row| {
            row.name.to_lowercase().contains(&term)
                || row.system_file.is_some_and(|label| label.contains(&term))
        });
    }
    Ok(Comparison {
        volume_delta_bytes: volume.map(|bytes| bytes.to_string()),
        directory_net_bytes: net.map(|bytes| bytes.to_string()),
        root_file_net_bytes: root_net.map(|bytes| bytes.to_string()),
        unexplained_bytes: unexplained.map(|bytes| bytes.to_string()),
        root_files: complete.then_some(files),
        directory_growth,
        directory_decline,
        visible_once,
        software_growth,
        software_decline,
        coverage,
    })
}

pub fn breakdown(
    conn: &Connection,
    before: SnapshotRef,
    after: SnapshotRef,
    mut parent: Change,
) -> Result<Breakdown> {
    let (old, new) = checked_pair(conn, before, after)?;
    if !parent.is_directory() {
        return Err(Error::new("node_missing", "请选择可对比的目录"));
    }
    let (rows, files_complete) = child_changes(conn, &old, &new, Some(&mut parent))?;
    Ok(Breakdown {
        parent,
        rows,
        files_complete,
    })
}

fn child_changes(
    conn: &Connection,
    old: &Snapshot,
    new: &Snapshot,
    mut parent: Option<&mut Change>,
) -> Result<(Vec<Change>, bool)> {
    struct Child {
        node: Option<i64>,
        bytes: Option<u64>,
        indexed: bool,
    }
    #[derive(Default)]
    struct Pair {
        name: String,
        sides: [Option<Child>; 2],
        ambiguous: bool,
    }

    let files_complete = db::has_files(conn, old.id)? && db::has_files(conn, new.id)?;
    if parent.is_none() && !files_complete {
        return Ok((Vec::new(), false));
    }
    let nodes = parent.as_ref().and_then(|p| p.directory);
    let parent_id = nodes.and_then(|v| v.after.or(v.before)).unwrap_or_default();
    let mut sql = String::new();
    if nodes.is_some() {
        sql.push_str(
            "SELECT id,name,CASE WHEN size_state<>'partial' THEN bytes END,size_state='indexed'
                   FROM directory WHERE snapshot=?1 AND parent_id=?2",
        );
    }
    if files_complete {
        if nodes.is_some() {
            sql.push_str(" UNION ALL ");
        }
        sql.push_str("SELECT NULL,name,bytes,1 FROM file WHERE snapshot=?1 AND parent_id IS ?2");
    }
    let mut children = BTreeMap::<(bool, String), Pair>::new();
    for (side, snapshot) in [old.id, new.id].into_iter().enumerate() {
        let node = if let (Some(nodes), Some(parent)) = (nodes, parent.as_mut()) {
            let Some(node) = [nodes.before, nodes.after][side] else {
                continue;
            };
            // native 校验节点归属并绑定对应快照，避免拿当前磁盘的文件解释历史变化。
            parent.name = decode(&db::native(conn, snapshot, node)?)
                .to_string_lossy()
                .into_owned();
            Some(node)
        } else {
            // 独立快照的 file 视图必须逐份绑定，pair 只合并 directory。
            db::files::bind(conn, snapshot)?;
            None
        };
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query((snapshot, node))?;
        while let Some(row) = rows.next()? {
            let child = Child {
                node: row.get(0)?,
                bytes: row.get(2)?,
                indexed: row.get(3)?,
            };
            let name: String = row.get(1)?;
            let pair = children
                .entry((child.node.is_some(), name.to_lowercase()))
                .or_default();
            pair.name = name;
            pair.ambiguous |= pair.sides[side].replace(child).is_some();
        }
    }

    let mut changes = Vec::new();
    for ((directory, key), pair) in children {
        let [a, b] = &pair.sides;
        let before = a.as_ref().and_then(|v| v.bytes);
        let after = b.as_ref().and_then(|v| v.bytes);
        let (state, magnitude) = match (a, b, before, after) {
            _ if pair.ambiguous => ("ambiguous", None),
            (None, ..) => ("only_after", after),
            (_, None, ..) => ("only_before", before),
            (Some(a), Some(b), Some(_), Some(_))
                if directory && (old.size_source != new.size_source || a.indexed != b.indexed) =>
            {
                ("different_basis", None)
            }
            (_, _, Some(x), Some(y)) if x == y => continue,
            (_, _, Some(x), Some(y)) => ("compared", Some(x.abs_diff(y))),
            _ => ("missing_size", None),
        };
        let mut change = Change::new(
            format!("{parent_id}:{directory}:{key}"),
            pair.name,
            before.filter(|_| !pair.ambiguous).map(u128::from),
            after.filter(|_| !pair.ambiguous).map(u128::from),
            state,
        );
        if parent.is_none() {
            change.name.insert_str(0, &old.scope);
            change.system_file = match key.as_str() {
                "pagefile.sys" => Some("虚拟内存"),
                "swapfile.sys" => Some("系统交换文件"),
                "hiberfil.sys" => Some("系统休眠文件"),
                _ => None,
            };
            // 单次可见只说明清单差异，不代表磁盘上真的创建或删除了文件。
            match state {
                "only_before" => change.delta_bytes = before.map(|n| (-i128::from(n)).to_string()),
                "only_after" => change.delta_bytes = change.after_bytes.clone(),
                _ => {}
            }
        } else if directory && !pair.ambiguous {
            change.directory = Some(DirectoryPair {
                before: a.as_ref().and_then(|v| v.node),
                after: b.as_ref().and_then(|v| v.node),
            });
        }
        changes.push((magnitude, change));
    }
    changes.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    Ok((
        changes.into_iter().map(|(_, row)| row).collect(),
        files_complete,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_fills_the_limit_after_skipping_a_whole_subtree() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE directory(id INTEGER PRIMARY KEY,native BLOB,search TEXT)")
            .unwrap();
        let rows = (0..=2 * LIMIT)
            .rev()
            .map(|i| {
                let key = match i {
                    0 => r"c:\root\".to_owned(),
                    1..=LIMIT => format!(r"c:\root\{i}\"),
                    _ => format!(r"c:\other{i}\"),
                };
                db.execute(
                    "INSERT INTO directory VALUES(?1,X'6100',?2)",
                    rusqlite::params![i, key],
                )
                .unwrap();
                let bytes = (3 * LIMIT - i) as u64;
                Finding {
                    order: i as u32,
                    nodes: DirectoryPair {
                        before: Some(i as i64),
                        after: Some(i as i64),
                    },
                    before: Some(0),
                    after: Some(bytes),
                    magnitude: Some(bytes),
                }
            })
            .collect();
        let ranked = rank_directories(&db, rows).unwrap();
        assert_eq!(ranked.len(), LIMIT);
        assert_eq!(ranked[0].key, "0");
        for (index, item) in ranked.iter().enumerate().skip(1) {
            assert_eq!(item.key, (LIMIT + index).to_string());
        }
    }

    #[test]
    fn identical_titles_do_not_merge_distinct_products() {
        let mut usage = SoftwareGrowth::default();
        for (product, after) in [("A", 120), ("B", 90)] {
            usage.observe(
                &format!(r"C:\{product}\"),
                Some(Owner {
                    product: product.into(),
                    title: "Editor".into(),
                }),
                None,
                Some((Amounts { before: 100, after }, true)),
            );
        }
        let (growth, decline) = usage.finish("");
        assert_eq!(growth[0].key, "A");
        assert_eq!(growth[0].delta_bytes.as_deref(), Some("20"));
        assert_eq!(decline[0].key, "B");
        assert_eq!(decline[0].delta_bytes.as_deref(), Some("-10"));
    }
}
