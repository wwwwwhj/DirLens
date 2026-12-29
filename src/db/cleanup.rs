use super::{directories_by_ids, files};
mod extended;
pub(crate) use extended::capture_cleanup_evidence;
const SPECIAL: u32 = inspect::ATTR_REPARSE_POINT
    | inspect::ATTR_OFFLINE
    | inspect::ATTR_RECALL_ON_OPEN
    | inspect::ATTR_RECALL_ON_DATA_ACCESS;
mod review;
mod templates;
use crate::{inspect, model::*, rules::Rules};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(PartialEq)]
pub(crate) struct CleanupInputs {
    // 年龄条件以快照的 finished 为基准，不能只比较目录数量或盘符。
    snapshot: Snapshot,
    pub roots: Option<BTreeMap<String, PathBuf>>,
    payload: Option<String>,
    file_count: u64,
    complete: bool,
    evidence: Vec<(i64, u32, String, Vec<u8>)>,
}

pub(crate) fn cleanup_inputs(
    conn: &Connection,
    info: &Snapshot,
    peers: &[Snapshot],
) -> Result<CleanupInputs> {
    let id = info.id;
    info.require_current()?;
    let mut evidence = Vec::new();
    // 采集结束后才会写入状态证据，此时修订号不变。没有证据的其他卷不参与本卷匹配。
    let mut stmt = conn.prepare_cached(
        "SELECT value FROM main.snapshot_cache WHERE snapshot=?1 AND kind=?2 AND version=?3",
    )?;
    for peer in peers {
        if &super::snapshot(conn, peer.id)? != peer {
            return Err(Error::new("snapshot_stale", "快照已更新，请重新扫描。"));
        }
        let value: Option<String> = stmt
            .query_row(
                params![peer.id, extended::cache_key(), peer.revision],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = value {
            let digest = ring::digest::digest(&ring::digest::SHA256, value.as_bytes());
            evidence.push((
                peer.id,
                peer.revision,
                peer.volume_id.clone(),
                digest.as_ref().to_vec(),
            ));
        }
    }
    let (file_count, complete, payload) = conn.query_row(
        "SELECT s.file_count,s.files_complete,f.identity FROM main.snapshot s
         LEFT JOIN main.snapshot_file f ON f.id=s.id AND f.ready=1 WHERE s.id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(CleanupInputs {
        snapshot: info.clone(),
        roots: super::read_main_cache(conn, id, "cleanup_roots", 1)?,
        payload,
        file_count,
        complete,
        evidence,
    })
}

#[derive(Clone)]
pub struct CleanupScan {
    pub candidates: Vec<Directory>,
    pub candidate_files: HashMap<i64, super::RollupSize>,
    pub references: Vec<Directory>,
    pub retained: Vec<Directory>,
    pub retained_files: HashMap<String, Vec<(String, u64)>>,
    pub explorer_history: bool,
    pub protected: Vec<Directory>,
    pub files: Vec<FileEntry>,
}

// 部分精确缓存规则只匹配目录本身，子目录会重新继承更上层的应用保护。
// 只接受已核对的上层规则，独立保护、自定义规则和名称推断均不可穿透。
fn inherited_context(at: &Attribution, parent: &str) -> bool {
    at.purpose == Purpose::Unknown
        && at.classification.system_scope == SystemScope::ThirdParty
        && at.classification.deletability == Deletability::DoNotDelete
        && at.conflicts.is_empty()
        && at
            .evidence
            .first()
            .is_some_and(|e| e.kind == "rule" && e.scope == parent)
        && at
            .evidence
            .iter()
            .skip(1)
            .all(|e| e.kind == "path_software")
}

fn app_context(at: &Attribution) -> Option<&'static str> {
    let rule = at.evidence.first()?;
    if rule.kind != "rule"
        || !at.conflicts.is_empty()
        || at.evidence.iter().any(|e| e.kind == "custom_rule")
    {
        return None;
    }
    match rule.scope.as_str() {
        "LocalAppData/JetBrains/*/index" | "LocalAppData/JetBrains/*/log" => {
            Some("LocalAppData/JetBrains")
        }
        "LocalAppData/Microsoft/Edge/User Data/*/Code Cache" => {
            Some("LocalAppData/Microsoft/Edge/User Data")
        }
        "LocalAppData/Google/Chrome/User Data/*/Code Cache" => {
            Some("LocalAppData/Google/Chrome/User Data")
        }
        "RoamingAppData/Code/Cache" => Some("RoamingAppData/Code"),
        "RoamingAppData/Antigravity/Cache" => Some("RoamingAppData/Antigravity"),
        _ => None,
    }
}

// 这些路径的用途由文件布局推断，索引不完整或混入其他文件时不统计整棵目录。
fn matches_files(
    conn: &Connection,
    id: i64,
    node: i64,
    hint: &Attribution,
    special: u32,
) -> Result<bool> {
    enum Layout {
        Dumps,
        Packages,
        Updater,
        UpdateLogs,
        BaiduLogs,
        Icons,
        MusicUpdate,
        Symbols,
        LenovoDefinitions,
    }
    let layout = match hint.evidence.first().map(|e| e.scope.as_str()) {
        Some("ProgramData/NVIDIA/Streamline/Client-Win64-Shipping") => Layout::Dumps,
        Some("ProgramData/Lenovo/LeAppStore/cicada") => Layout::Packages,
        Some("ProgramData/USOShared/Logs/System" | "ProgramData/USOShared/Logs/User") => {
            Layout::UpdateLogs
        }
        Some("RoamingAppData/BaiduYunKernel/Data") => Layout::BaiduLogs,
        Some(
            "ProgramData/Lenovo/LeAppStore/dytRepo" | "ProgramData/Lenovo/LeAppStore/defDytRepo",
        ) => Layout::Icons,
        Some("RoamingAppData/Tencent/QQMusic/QQMusicUp") => Layout::MusicUpdate,
        Some("ProgramData/Dbg/sym") => Layout::Symbols,
        Some("LocalAppData/Lenovo/devicecenter/oldvirs") => Layout::LenovoDefinitions,
        // 只有显式命中 scanOnly 规则的更新器才会进入这里。
        Some(s) if s.starts_with("LocalAppData/") && s.ends_with("-updater") => Layout::Updater,
        _ => return Ok(true),
    };
    if !super::has_files(conn, id)? {
        return Ok(false);
    }
    let root = super::decode(&super::native(conn, id, node)?);
    let (total, files) = super::subtree_files(conn, id, &root, 4096)?;
    if total == 0 || total as usize != files.len() {
        return Ok(false);
    }
    let mut primary = false;
    let valid = files.iter().all(|f| {
        if f.bytes.is_none() || f.attributes.is_some_and(|a| a & special != 0) {
            return false;
        }
        let Some(name) = f.path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        let Some(parent) = f
            .path
            .parent()
            .and_then(|p| p.strip_prefix(&root).ok())
            .and_then(Path::to_str)
        else {
            return false;
        };
        match layout {
            Layout::Dumps => {
                parent.len() == 10
                    && parent.bytes().all(|c| c.is_ascii_digit())
                    && name
                        .strip_prefix("sl-sha-")
                        .and_then(|s| s.strip_suffix(".dmp"))
                        .is_some_and(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            }
            Layout::Updater if parent.eq_ignore_ascii_case("pending") => {
                matches!(name.as_str(), "current.blockmap" | "update-info.json")
                    || name.ends_with(".exe")
            }
            Layout::Symbols => {
                if parent.is_empty() {
                    return name == "pingme.txt";
                }
                let Some((module, version)) = parent.split_once('\\') else {
                    return false;
                };
                let module = module.to_ascii_lowercase();
                if !(module.ends_with(".pdb") || module.ends_with(".dll"))
                    || !(8..=40).contains(&version.len())
                    || !version.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return false;
                }
                primary |= name == module;
                name == module
                    || name
                        .strip_prefix("download")
                        .and_then(|n| n.strip_suffix(".error"))
                        .is_some_and(|n| n.len() == 32 && n.bytes().all(|c| c.is_ascii_hexdigit()))
            }
            _ if !parent.is_empty() => false,
            Layout::LenovoDefinitions => {
                let Some((base, time)) = name.split_at_checked(name.len().saturating_sub(6)) else {
                    return false;
                };
                primary |= base == "crithash.db";
                matches!(
                    base,
                    "crithash.db"
                        | "prop.db"
                        | "hwl.db"
                        | "pset.db"
                        | "troj.db"
                        | "wlst.db"
                        | "libvxf.vdl"
                        | "libvxf.vds"
                        | "libvxf.tdl"
                        | "libvxf.dat"
                ) && chrono::NaiveTime::parse_from_str(time, "%H%M%S").is_ok()
            }
            Layout::Updater => {
                primary |= name == "installer.exe";
                matches!(name.as_str(), "installer.exe" | "current.blockmap")
            }
            Layout::Packages => name
                .strip_suffix(".exe")
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            Layout::UpdateLogs => name.ends_with(".etl"),
            Layout::BaiduLogs => name.starts_with("baidukernel_") && name.ends_with(".log"),
            Layout::Icons => {
                primary |= name.ends_with(".ico");
                name.ends_with(".ico") || name == "softinfos.txt"
            }
            Layout::MusicUpdate => {
                primary |= name == "qqmusicupforceqmdl.exe";
                matches!(name.as_str(), "qqmusicupforceqmdl.exe" | "qqmusicupconfig")
            }
        }
    });
    // 单独的更新记录、图标清单或下载错误不能证明主体缓存仍存在。
    let needs_primary = matches!(
        layout,
        Layout::Updater
            | Layout::Icons
            | Layout::Symbols
            | Layout::MusicUpdate
            | Layout::LenovoDefinitions
    );
    Ok(valid && (!needs_primary || primary))
}

/// 读取全量候选，不受洞察摘要每组只保留前 25 项的限制。
pub fn cleanup_candidates(conn: &Connection, id: i64, rules: &Rules) -> Result<CleanupScan> {
    cleanup_with_peers(conn, id, rules, &[])
}

// 部分索引和查询共用完整条件。内置名称或保护掩码变化后，SQLite 会自动回退到原表。
pub(super) fn cleanup_filter() -> Result<String> {
    // SQLite 的部分索引不允许参数和子查询。这里只引用编译进程序的名称，不拼接用户路径。
    let mut names = Rules::scan_names()?
        .into_iter()
        .map(|name| format!("'{}'", name.replace('\'', "''")))
        .collect::<Vec<_>>();
    names.sort_unstable();
    let names = names.join(",");
    Ok(format!(
        "(deletability='do_not_delete' OR attrs & {SPECIAL} <> 0
           OR (system_scope<>'system_core' AND (bytes IS NULL OR bytes>0 OR size_state='partial')
             AND ((deletability IN ('deletable','conditional_delete','official_tool_only')
               AND (junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
                    OR purpose IN ('dependency_store','build_output')))
               OR (deletability='unknown' AND lower(name) IN ({names})))))"
    ))
}

pub(super) fn index_cleanup(conn: &Connection) -> Result<()> {
    conn.execute(
        &format!(
            "CREATE INDEX directory_cleanup ON directory(snapshot,id,search,deletability,attrs) WHERE {}",
            cleanup_filter()?
        ),
        [],
    )?;
    Ok(())
}

pub(crate) fn cleanup_with_peers(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    peers: &[Snapshot],
) -> Result<CleanupScan> {
    let special = SPECIAL;
    let schema = files::bind(conn, id)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT id,search,deletability,attrs FROM {schema}.directory
         WHERE snapshot=?1 AND {}",
        cleanup_filter()?
    ))?;
    let mut rows = stmt.query([id])?;
    let mut protected = Vec::new();
    let mut links = HashSet::new();
    let mut candidates = Vec::new();
    let mut hints = HashMap::new();
    let references = rules.protected_scan_paths();
    let mut reference_ids = Vec::new();
    while let Some(row) = rows.next()? {
        let mut path: String = row.get(1)?;
        let policy: String = row.get(2)?;
        let attrs: Option<u32> = row.get(3)?;
        let special_path = attrs.is_some_and(|bits| bits & special != 0);
        let node: i64 = row.get(0)?;
        if special_path {
            links.insert(path.clone());
        } else if policy == "do_not_delete" && references.contains_key(&path) {
            reference_ids.push(node);
        }
        // 路径末尾补分隔符，避免 Cache-old 排在 Cache 与它的子目录之间。
        path.push('\\');
        if special_path || policy == "do_not_delete" {
            protected.push((path, node));
            continue;
        }
        if policy == "unknown" {
            let Some(hint) = rules.scan_hint(Path::new(&path), attrs) else {
                continue;
            };
            hints.insert(node, hint);
        }
        candidates.push((path, node));
    }
    protected.sort_unstable();
    candidates.sort_unstable();
    let mut ids = Vec::new();
    let mut covered = None::<String>;
    for (path, node) in candidates {
        if covered
            .as_ref()
            .is_some_and(|parent| path.starts_with(parent))
        {
            continue;
        }
        // 保护项会排除包含它的父候选。链接和云占位还必须排除入口下的所有路径。
        if under_link(&path, &links) {
            continue;
        }
        let next = protected.partition_point(|(p, _)| p < &path);
        let descendants = &protected[next..];
        if descendants
            .first()
            .is_some_and(|(p, _)| p.starts_with(&path))
        {
            let current = rules.explain(Path::new(&path), None);
            let Some(context) = app_context(&current) else {
                continue;
            };
            let stored = directories_by_ids(conn, id, &[node])?;
            if stored.first().and_then(|d| app_context(&d.attribution)) != Some(context) {
                continue;
            }
            let children: Vec<_> = descendants
                .iter()
                .take_while(|(p, _)| p.starts_with(&path))
                .map(|(_, id)| *id)
                .collect();
            let items = directories_by_ids(conn, id, &children)?;
            if items.len() != children.len()
                || items.iter().any(|d| {
                    d.attributes.is_some_and(|a| a & special != 0)
                        || !inherited_context(&d.attribution, context)
                        || !inherited_context(
                            &rules.explain(Path::new(&d.path), d.attributes),
                            context,
                        )
                })
            {
                continue;
            }
        }
        if let Some(hint) = hints.get(&node)
            && !matches_files(conn, id, node, hint, special)?
        {
            continue;
        }
        covered = Some(path);
        ids.push(node);
    }
    // 旧快照可能还没有新增路径的用途说明，只在本次报告中补充。
    let mut rows = directories_by_ids(conn, id, &ids)?;
    for row in &mut rows {
        if let Some(at) = hints.remove(&row.id) {
            row.attribution = at;
        }
    }
    let mut displayed = directories_by_ids(conn, id, &reference_ids)?;
    displayed.retain_mut(|d| {
        let path = d.path.to_lowercase();
        let Some(label) = references.get(&path) else {
            return false;
        };
        if under_link(&path, &links)
            || d.bytes.as_deref() == Some("0")
            || d.attribution.classification.deletability != Deletability::DoNotDelete
        {
            return false;
        }
        let c = &mut d.attribution.classification;
        c.summary = format!("{label}。{}", c.summary);
        c.precondition = Some("受保护，仅用于核对占用，不计入清理候选。".into());
        true
    });
    let mut report = CleanupScan {
        candidates: rows,
        candidate_files: HashMap::new(),
        protected: displayed,
        references: Vec::new(),
        retained: Vec::new(),
        retained_files: HashMap::new(),
        explorer_history: false,
        files: Vec::new(),
    };
    review::scan(conn, id, rules, &mut report, &links, special, peers)?;
    if report.references.is_empty() {
        return Ok(report);
    }
    // 对照目录不能包含已保护的子项或其他组已经展示的内容。
    let mut occupied = HashSet::new();
    for path in report
        .candidates
        .iter()
        .map(|d| &d.path)
        .chain(report.retained.iter().map(|d| &d.path))
        .chain(report.files.iter().map(|f| &f.path))
    {
        occupied.extend(
            Path::new(path)
                .ancestors()
                .map(|p| p.to_string_lossy().to_lowercase()),
        );
    }
    report
        .references
        .sort_by_cached_key(|d| format!("{}\\", d.path.to_lowercase()));
    let mut parent = String::new();
    report.references.retain(|d| {
        let mut path = d.path.to_lowercase();
        if occupied.contains(&path) || (!parent.is_empty() && path.starts_with(&parent)) {
            return false;
        }
        path.push('\\');
        let next = protected.partition_point(|(p, _)| p < &path);
        if protected
            .get(next)
            .is_some_and(|(p, _)| p.starts_with(&path))
        {
            return false;
        }
        parent = path;
        true
    });
    Ok(report)
}

fn under_link(path: &str, links: &HashSet<String>) -> bool {
    Path::new(path)
        .ancestors()
        .any(|p| links.contains(p.to_string_lossy().as_ref()))
}
