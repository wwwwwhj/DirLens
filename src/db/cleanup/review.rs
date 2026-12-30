use super::{Connection, HashSet, Path, Rules, under_link};
use crate::{db, model::*};
use rusqlite::params;
use std::hash::{DefaultHasher, Hash, Hasher};

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn dated(name: &str, prefix: &str, suffix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .is_some_and(|s| s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
}

pub(super) fn block(name: &str, _: Option<u64>) -> bool {
    matches!(name, "data_0" | "data_1" | "data_2" | "data_3")
        || name.strip_prefix("f_").is_some_and(|s| hex(s, 6))
}

fn shader(name: &str, age: Option<u64>) -> bool {
    name == "index" || block(name, age)
}

fn qq_stem(stem: &str) -> bool {
    stem.len() == 23 && stem.bytes().all(|b| b.is_ascii_graphic() && b != b'.')
}

// 仅匹配指定目录的直接文件。年龄按快照完成时的整天数计算，未知时间不能通过年龄条件。
type Filter = fn(&str, Option<u64>) -> bool;
const RULES: &[(&str, &str, Filter)] = &[
    (
        r"ProgramData\Intel\GCC",
        "Intel 显卡控制中心服务日志",
        |n, _| dated(n, "gcc_svc_log_", ".txt"),
    ),
    (r"ProgramData\NVIDIA", "NVIDIA 运行日志", |n, _| {
        matches!(n, "displaysessioncontainer2.log" | "nvcdispcoreplugin.log")
            || n.strip_prefix("messagebus_")
                .and_then(|s| s.strip_suffix(".log.0"))
                .and_then(|s| s.split_once("_0x"))
                .is_some_and(|(pid, addr)| {
                    !pid.is_empty()
                        && pid.bytes().all(|b| b.is_ascii_digit())
                        && (1..=16).contains(&addr.len())
                        && addr.bytes().all(|b| b.is_ascii_hexdigit())
                })
    }),
    (
        r"ProgramData\Lenovo\devicecenter\cache",
        "联想设备中心缓存块",
        block,
    ),
    (
        r"ProgramData\Lenovo\LeAppStore\LStoreSoftsCache",
        "联想应用商店软件列表数据",
        |n, _| {
            matches!(
                n,
                "bizp.dat" | "dltd" | "dytiled" | "lsp.dat" | "pac.dat" | "pacd.d" | "soft.txt"
            )
        },
    ),
    (
        r"ProgramData\Microsoft\EdgeUpdate\Log",
        "Edge 更新日志",
        |n, _| matches!(n, "microsoftedgeupdate.log" | "microsoftedgeupdate.log.bak"),
    ),
    (
        r"LocalLowAppData\Intel\ShaderCache",
        "Intel 着色器缓存",
        |n, _| hex(n, 64),
    ),
    (
        r"LocalAppData\Steam\htmlcache\GraphiteDawnCache",
        "Steam 图形缓存",
        shader,
    ),
    (
        r"LocalAppData\Steam\htmlcache\ShaderCache",
        "Steam 着色器缓存",
        shader,
    ),
    (
        r"LocalAppData\Packages\Microsoft.WindowsStore_8wekyb3d8bbwe\LocalState\EBWebView\GrShaderCache",
        "微软商店 WebView 着色器缓存",
        block,
    ),
    (
        r"LocalAppData\Packages\Microsoft.MicrosoftOfficeHub_8wekyb3d8bbwe\LocalState\EBWebView\GrShaderCache",
        "Office WebView 着色器缓存",
        block,
    ),
    (
        r"LocalAppData\Microsoft\Windows\Windows Anytime Upgrade",
        "Windows 升级日志",
        |n, _| matches!(n, "upgrade.log" | "upgrade_dism.log"),
    ),
    (
        r"LocalAppData\Microsoft\CLR_v4.0",
        ".NET 原生映像生成日志",
        |n, _| n == "ngen.log",
    ),
    (
        r"LocalAppData\Microsoft\CLR_v4.0_32",
        ".NET 原生映像生成日志",
        |n, _| n == "ngen.log",
    ),
    (
        r"LocalAppData\WeGame\WeGameMiniLoader(55555)\logs",
        "WeGame 更新日志",
        |n, _| {
            n.strip_prefix("wegameminiloader.exe")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 15
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d_%H%M%S").is_ok()
                })
        },
    ),
    (
        r"RoamingAppData\Netease\UU",
        "网易 UU 运行日志",
        |n, _| matches!(n, "uu.log" | "uu_proxy.log"),
    ),
    (
        r"RoamingAppData\Tencent\Yuanbao\global\logs",
        "腾讯元宝 QUIC 日志",
        |n, _| {
            n.strip_prefix("quic_")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit()))
        },
    ),
    (r"RoamingAppData\Tencent\logs", "QQ 音乐日志", |n, _| {
        matches!(n, "qqmusic.tlg" | "qqmusicagent.tlg")
    }),
    (
        r"RoamingAppData\Tencent\TXSSO\SetupLogs",
        "腾讯登录组件安装日志",
        |n, _| matches!(n, "nsis.log" | "setuplog.log"),
    ),
    (
        r"RoamingAppData\Tencent\QQTempSys",
        "QQ 临时表情文件，至少 7 天，可能含个人内容",
        |n, age| {
            age.is_some_and(|days| days >= 7)
                && n.rsplit_once('.').is_some_and(|(stem, ext)| {
                    (qq_stem(stem) || hex(stem, 32))
                        && (matches!(ext, "jpg" | "gif" | "png" | "bmp" | "xml")
                            || ext.strip_prefix("avif").is_some_and(|s| {
                                (4..=5).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
                            }))
                })
        },
    ),
    (
        r"RoamingAppData\Tencent\Users\{number}\QQ\WinTemp",
        "QQ 账号临时文件，可能含个人内容",
        |n, _| n.strip_suffix(".hc").is_some_and(qq_stem),
    ),
    (
        r"RoamingAppData\QQ_guild\undefined\nt_data\emoji\emoji-resource",
        "QQ 内置表情资源包",
        |n, _| {
            matches!(
                n,
                "emoji_res.zip"
                    | "face_config_json.zip"
                    | "qlottie.zip"
                    | "qsvg.zip"
                    | "sysface_res.zip"
            )
        },
    ),
    (
        r"RoamingAppData\Lenovo\LUDP",
        "联想组件运行日志",
        |n, _| {
            n.strip_suffix(".log")
                .and_then(|s| s.split_once('_'))
                .is_some_and(|(app, key)| {
                    app.len() == 12
                        && app.bytes().all(|b| b.is_ascii_alphanumeric())
                        && hex(key, 32)
                })
        },
    ),
    (
        r"RoamingAppData\Sangfor\aTrust\AppCache\Cache",
        "aTrust 缓存块",
        block,
    ),
    (
        r"RoamingAppData\leidian9\cache",
        "雷电模拟器图片缓存",
        |n, _| {
            n.strip_prefix("httpsimg_ldmnq_commngtimgprod")
                .and_then(|s| s.strip_suffix("_png"))
                .is_some_and(|s| hex(s, 32))
        },
    ),
    (
        r"RoamingAppData\plogs\{number}",
        "带时间戳的 pass 运行日志",
        |n, _| {
            n.strip_prefix("pass")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 14
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M%S").is_ok()
                })
        },
    ),
    (
        r"RoamingAppData\DongleClient\log",
        "DongleClient 运行日志",
        |n, _| {
            n.strip_prefix("dongleclient-")
                .and_then(|s| s.strip_suffix(".log"))
                .and_then(|s| s.split_once('-'))
                .is_some_and(|(time, pid)| {
                    time.len() == 17
                        && chrono::NaiveDateTime::parse_from_str(time, "%Y%m%d_%H_%M_%S").is_ok()
                        && (1..=10).contains(&pid.len())
                        && pid.bytes().all(|b| b.is_ascii_digit())
                })
        },
    ),
    (
        r"UserProfile\logs",
        "用户目录下的 sp.log 日志",
        |n, _| n == "sp.log",
    ),
    (
        r"RoamingAppData\XMind\workspace-cathy\.metadata",
        "XMind 工作区日志",
        |n, _| n == ".log",
    ),
    (
        r"RoamingAppData\Apple Computer\Logs",
        "Apple 组件运行日志",
        |n, _| {
            n.strip_prefix("asl.")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 13
                        && chrono::NaiveDateTime::parse_from_str(s, "%H%M%S_%d%m%y").is_ok()
                })
        },
    ),
    (
        r"ProgramData\Oray\SunloginClientLite\log",
        "向日葵客户端驱动日志",
        |n, _| {
            n.strip_prefix("driver.")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 15
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d-%H%M%S").is_ok()
                })
        },
    ),
    (r"UserProfile\logs\nacos", "Nacos 配置日志", |n, _| {
        n == "config.log"
    }),
    (r"UserProfile\logs\chiner", "CHINER 运行日志", |n, _| {
        dated(n, "runtime-", ".log")
    }),
];

pub(super) fn excluded(at: &Attribution) -> bool {
    at.classification.system_scope == SystemScope::SystemCore
        || at.classification.deletability == Deletability::DoNotDelete
        || !at.conflicts.is_empty()
        || at.evidence.iter().any(|e| e.kind == "custom_rule")
}

// 个人下载目录和桌面只能列出专门的只读线索。保持禁止删除，不开放普通核对或目录候选。
pub(super) fn review_scope(dir: &Directory, rules: &Rules) -> Option<bool> {
    let path = Path::new(&dir.path);
    let current = rules.explain(path, dir.attributes);
    let mut protected = false;
    for at in [&dir.attribution, &current] {
        if excluded(at) {
            if !personal_clue(at, path, rules) {
                return None;
            }
            protected = true;
        }
    }
    Some(protected)
}

fn personal_clue(at: &Attribution, path: &Path, rules: &Rules) -> bool {
    at.classification.system_scope == SystemScope::UserContent
        && at.classification.deletability == Deletability::DoNotDelete
        && at.conflicts.is_empty()
        && !at.evidence.iter().any(|e| e.kind == "custom_rule")
        && (rules
            .scan_root("Downloads")
            .is_some_and(|root| crate::software::path_matches(path, root, true))
            || [
                rules.scan_root("Desktop").map(Path::to_owned),
                rules.scan_root("Public").map(|p| p.join("Desktop")),
            ]
            .into_iter()
            .flatten()
            .any(|root| {
                crate::software::path_matches(path, &root, false)
                    || (path
                        .parent()
                        .is_some_and(|p| crate::software::path_matches(p, &root, false))
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
            }))
}

// 老版独立快照没有路径索引。只在本卷的读事务中建一次紧凑索引，不改写快照。
pub(super) struct ScanPaths<'a> {
    pub conn: &'a Connection,
    pub snapshot: &'a Snapshot,
    legacy: Option<Vec<(u64, i64)>>,
}

fn path_hash(path: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    hash.finish()
}

impl<'a> ScanPaths<'a> {
    pub fn new(conn: &'a Connection, snapshot: &'a Snapshot) -> Result<Self> {
        let schema = db::files::bind(conn, snapshot.id)?;
        let indexed = if schema == "main" {
            db::has_schema_index(conn, &schema, "directory_search")?
        } else {
            db::has_schema_index(conn, &schema, "directory_full_path")?
                || db::has_schema_index(conn, &schema, "directory_search_tail")?
        };
        let legacy = if indexed {
            None
        } else {
            let mut index = Vec::with_capacity(snapshot.count.min(db::MAX_ROWS as u32) as usize);
            let mut stmt = conn.prepare("SELECT search,id FROM directory WHERE snapshot=?1")?;
            let mut rows = stmt.query([snapshot.id])?;
            while let Some(row) = rows.next()? {
                let path = row
                    .get_ref(0)?
                    .as_str()
                    .map_err(|_| Error::new("database", "目录路径格式错误"))?;
                index.push((path_hash(path), row.get(1)?));
            }
            index.sort_unstable();
            Some(index)
        };
        Ok(Self {
            conn,
            snapshot,
            legacy,
        })
    }

    // 哈希只用于缩小范围。完整路径与快照编号仍须相等，重名目录按节点编号升序返回。
    fn ids(&self, search: &str) -> Result<Vec<i64>> {
        let id = self.snapshot.id;
        if let Some(index) = &self.legacy {
            let key = path_hash(search);
            let start = index.partition_point(|&(hash, _)| hash < key);
            let mut found = Vec::new();
            for &(hash, node) in &index[start..] {
                if hash != key {
                    break;
                }
                let mut check = self.conn.prepare_cached(
                    "SELECT 1 FROM directory WHERE id=?1 AND snapshot=?2 AND search=?3",
                )?;
                if check.exists(params![node, id, search])? {
                    found.push(node);
                }
            }
            return Ok(found);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM directory WHERE snapshot=?1 AND search=?2 AND substr(search,-16)=substr(?2,-16)")?;
        Ok(stmt
            .query_map(params![id, search], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn directories(&self, searches: &[String]) -> Result<Vec<Directory>> {
        if self.legacy.is_none() {
            return db::find_directories_by_searches(self.conn, self.snapshot.id, searches);
        }
        let mut ids = Vec::new();
        for search in searches {
            if let Some(&node) = self.ids(search)?.first() {
                ids.push(node);
            }
        }
        db::directories_by_ids(self.conn, self.snapshot.id, &ids)
    }

    pub fn each_child(
        &self,
        parent: &str,
        mut visit: impl FnMut(String) -> Result<()>,
    ) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT name FROM directory WHERE snapshot=?1 AND parent_id=?2")?;
        for node in self.ids(parent)? {
            let mut rows = stmt.query(params![self.snapshot.id, node])?;
            while let Some(row) = rows.next()? {
                visit(row.get(0)?)?;
            }
        }
        Ok(())
    }
}

#[test]
fn cleanup_unindexed_paths_keep_all_parents_and_verify_full_path() {
    let (_home, conn, id) = db::size_tests::populate(
        "cleanup-paths",
        &[
            (r"C:\Other", Some(1)),
            (r"C:\App", Some(1)),
            (r"C:\app", Some(1)),
        ],
    );
    let info = db::snapshot(&conn, id).unwrap();
    let search = r"c:\app";
    let indexed = ScanPaths::new(&conn, &info).unwrap();
    assert!(indexed.legacy.is_none());
    let parents = indexed.ids(search).unwrap();
    assert_eq!(parents.len(), 2);
    let other = indexed.ids(r"c:\other").unwrap()[0];
    conn.execute_batch("DROP INDEX directory_search").unwrap();
    let mut legacy = ScanPaths::new(&conn, &info).unwrap();
    // 强制模拟散列相同的其他路径，不能让它参与子目录展开或抢占首个命中。
    let index = legacy.legacy.as_mut().unwrap();
    index.push((path_hash(search), other));
    index.sort_unstable();
    assert_eq!(legacy.ids(search).unwrap(), parents);
    let dirs = legacy
        .directories(&[r"c:\missing".into(), search.into()])
        .unwrap();
    assert_eq!(dirs.len(), 1);
    assert_eq!(dirs[0].id, parents[0]);
}

pub(super) fn age(finished: Option<u64>, modified: Option<i64>) -> Option<u64> {
    let time = modified.filter(|&t| t > 0)?;
    finished?.checked_sub(time as u64)
}

pub(super) fn subtree_permitted(
    conn: &Connection,
    id: i64,
    dir: &Directory,
    special: u32,
    permits: impl Fn(&Path, &str, Option<i64>) -> bool,
) -> Result<bool> {
    let (count, files) = db::subtree_files(conn, id, Path::new(&dir.path), 4096)?;
    Ok(count > 0
        && count as usize == files.len()
        && files.iter().all(|file| {
            let (Some(parent), Some(name)) = (
                file.path.parent(),
                file.path.file_name().and_then(|n| n.to_str()),
            ) else {
                return false;
            };
            valid_path_segment(name)
                && file.attributes.is_some_and(|a| a & special == 0)
                && permits(parent, &name.to_lowercase(), file.modified)
        }))
}

pub(super) fn scan(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    report: &mut super::CleanupScan,
    links: &HashSet<String>,
    special: u32,
    peers: &[Snapshot],
) -> Result<()> {
    let complete = db::has_files(conn, id)?;
    let snapshot = db::snapshot(conn, id)?;
    let finished = snapshot.finished;
    let lookup = ScanPaths::new(conn, &snapshot)?;
    let roots = super::templates::roots(&lookup, rules)?;
    super::templates::check_candidates(
        conn,
        id,
        &roots,
        &mut report.candidates,
        complete,
        finished,
        special,
    )?;
    if !complete {
        return Ok(());
    }
    // 搜索历史没有可证明的文件路径。注册表线索不伪造目录或占用。
    let (extended, history) = super::extended::targets(&lookup, rules, links, special, peers)?;
    report.explorer_history = history;
    super::extended::check_candidates(conn, &snapshot, &extended, &mut report.candidates, special)?;
    // 目录逻辑大小可能与文件索引不同。全选按与明细相同的子树统计，无须把文件路径全部载入内存。
    let schema = db::files::bind(conn, id)?;
    let source = db::subtree_source(conn, &schema)?;
    let mut totals = conn.prepare(&format!(
        "{} SELECT COUNT(f.bytes), COUNT(*)-COUNT(f.bytes), COALESCE(SUM(f.bytes),0)
         FROM {source}",
        db::SUBTREE
    ))?;
    for dir in &report.candidates {
        let size = totals.query_row(params![id, dir.id], |r| {
            Ok(db::RollupSize {
                node_id: dir.id,
                known_files: r.get(0)?,
                unknown_files: r.get(1)?,
                known_sum: r.get(2)?,
            })
        })?;
        report.candidate_files.insert(dir.id, size);
    }
    let covered: HashSet<_> = report
        .candidates
        .iter()
        .map(|d| d.path.to_lowercase())
        .collect();
    let mut filters = std::collections::BTreeMap::new();
    for &(pattern, label, accepts) in RULES {
        let (root, relative) = pattern.split_once('\\').unwrap();
        let Some(base) = rules
            .scan_root(root)
            .filter(|p| in_scope(&snapshot.scope, p))
        else {
            continue;
        };
        let target = base.join(relative).to_string_lossy().to_lowercase();
        if let Some((users, rest)) = target.split_once(r"\{number}") {
            // 只展开快照内的数字账号，不能将任意同名 WinTemp 当作 QQ 数据。
            lookup.each_child(users, |name| {
                if (5..=12).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_digit()) {
                    filters.insert(format!(r"{users}\{name}{rest}"), (label, accepts));
                }
                Ok(())
            })?;
        } else {
            filters.insert(target, (label, accepts));
        }
    }
    let (templates, references) = super::templates::expand(&lookup, rules, roots, &covered, links)?;
    report.references = references;
    let paths: Vec<_> = filters
        .keys()
        .chain(templates.keys().filter(|p| !filters.contains_key(*p)))
        .chain(
            extended
                .keys()
                .filter(|p| !filters.contains_key(*p) && !templates.contains_key(*p)),
        )
        .filter(|p| !under_link(p, links) && !under_link(p, &covered))
        .cloned()
        .collect();
    let mut dirs = lookup.directories(&paths)?;
    if extended.contains_key(&snapshot.scope.to_lowercase()) {
        dirs.push(super::extended::volume(&snapshot, rules));
    }
    let mut stmt = conn.prepare(
        "SELECT name,bytes,modified,attrs FROM file
         WHERE snapshot=?1 AND parent_id IS ?2 AND bytes>0 AND (attrs & ?3)=0",
    )?;
    for dir in dirs {
        let key = dir.path.to_lowercase();
        let builtin = filters.get(&key);
        let bundled = templates.get(&key);
        let supplemental = extended.get(&key);
        let mut retained = super::extended::Matches::default();
        let parent = Path::new(&dir.path);
        let Some(protected) = review_scope(&dir, rules) else {
            continue;
        };
        let node = parent.parent().map(|_| dir.id);
        if let Some(entries) = supplemental {
            retained.prepare(conn, id, node, special, protected, entries)?;
        } else if protected {
            continue;
        }
        let mut rows = stmt.query(params![id, node, special])?;
        while let Some(row) = rows.next()? {
            let name = row
                .get_ref(0)?
                .as_str()
                .map_err(|_| Error::new("database", "文件名格式错误"))?;
            let modified: Option<i64> = row.get(2)?;
            let age_ms = age(finished, modified);
            if !valid_path_segment(name) {
                continue;
            }
            // 常见的小写 ASCII 文件名可直接借用，其他名称仍做完整的 Unicode 小写转换。
            let lower = if name
                .bytes()
                .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
            {
                std::borrow::Cow::Borrowed(name)
            } else {
                std::borrow::Cow::Owned(name.to_lowercase())
            };
            let attributes = row.get(3)?;
            if bundled.is_some_and(|entries| entries.iter().any(|t| !t.permits(&lower, age_ms))) {
                continue;
            }
            if protected {
                if let Some(entries) = supplemental {
                    retained.add(entries, &lower, name, age_ms, row.get(1)?, || {
                        let path = parent.join(name);
                        personal_clue(&rules.explain_file(&path, attributes), &path, rules)
                    });
                }
                continue;
            }
            let label = if let Some(&(label, accepts)) = builtin {
                if !accepts(&lower, age_ms.map(|ms| ms / 86_400_000)) {
                    continue;
                }
                label.to_owned()
            } else if let Some(label) =
                bundled.and_then(|entries| entries.iter().find_map(|t| t.label(&lower, age_ms)))
            {
                label
            } else {
                if let Some(entries) = supplemental {
                    retained.add(entries, &lower, name, age_ms, row.get(1)?, || {
                        !excluded(&rules.explain_file(&parent.join(name), attributes))
                    });
                }
                continue;
            };
            let path = parent.join(name);
            let mut attribution = rules.explain_file(&path, attributes);
            if excluded(&attribution) {
                continue;
            }
            if report.files.len() >= 20_000 {
                return Err(Error::new(
                    "limits",
                    "单组核对文件超过 2 万个，未生成完整报告。",
                ));
            }
            let c = &mut attribution.classification;
            c.summary = label;
            c.deletability = Deletability::Unknown;
            c.impact = "可能影响应用运行、问题排查或个人数据。请保留原文件。".into();
            c.precondition = Some("仅按文件名和快照元数据匹配，不计入候选目录。".into());
            report.files.push(FileEntry {
                name: name.to_owned(),
                path: path.to_string_lossy().into_owned(),
                bytes: Some(row.get::<_, i64>(1)?.to_string()),
                size_state: "indexed",
                attributes,
                modified,
                attribution,
            });
        }
        retained.finish(dir, report);
    }
    Ok(())
}
