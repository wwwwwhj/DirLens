use super::*;

#[derive(Debug)]
pub struct DirectoryUpdate {
    pub snapshot: i64,
    pub path: PathBuf,
    pub updated: i64,
    pub before: Option<i64>,
    pub after: Option<i64>,
}

pub fn directory_updates(
    conn: &Connection,
    scope: &str,
    volume: &str,
) -> Result<Vec<DirectoryUpdate>> {
    let mut stmt = conn.prepare(
        "SELECT u.snapshot,u.native,u.updated,u.before_bytes,u.after_bytes
         FROM directory_update u JOIN snapshot s ON s.id=u.snapshot
         WHERE s.scope=?1 AND s.volume_id=?2 ORDER BY u.snapshot DESC,u.revision DESC",
    )?;
    Ok(stmt
        .query_map(params![scope, volume], |r| {
            Ok(DirectoryUpdate {
                snapshot: r.get(0)?,
                path: decode(&r.get::<_, Vec<u8>>(1)?),
                updated: r.get(2)?,
                before: r.get(3)?,
                after: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn incomplete() -> Error {
    Error::new(
        "inventory_incomplete",
        "无法确认目录及子项的索引完整性，已保留原数据。请检查 Everything 的索引范围。",
    )
}

fn size(tx: &Connection, id: i64, node: i64) -> Result<Option<i64>> {
    Ok(tx.query_row(
        "SELECT CASE WHEN size_state<>'partial' THEN bytes END FROM directory WHERE snapshot=?1 AND id=?2",
        params![id,node], |r| r.get(0),
    )?)
}

pub(crate) fn refresh_directory(
    writer: files::BranchWriter,
    info: &Snapshot,
    root: &Path,
    directories: impl Iterator<Item = Result<Vec<Prepared>>>,
    files: impl Iterator<Item = Result<Vec<NativeRow>>>,
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    info.require_current()?;
    if !in_scope(&info.scope, root) || root.file_name().is_none() {
        return Err(Error::new("scope", "请选择当前卷中的目录"));
    }
    let id = info.id;
    let native = encode(root);
    // 原始路径是 UTF-16LE。以反斜杠为边界，连未关联父节点的旧子项也要覆盖，不能误删同名前缀的兄弟目录。
    let mut lower = native.clone();
    lower.extend([b'\\', 0]);
    let mut upper = native.clone();
    upper.extend([b'\\', 1]);
    let select_branch = "INSERT INTO branch SELECT id,native,attribution FROM directory WHERE snapshot=?1 AND native=?2
        UNION ALL SELECT id,native,attribution FROM directory WHERE snapshot=?1 AND native>=?3 AND native<?4";
    writer.edit(
        info,
        |tx, catalog| {
            let detached = catalog != "main";
            let complete: bool = tx.query_row(
                &format!("SELECT files_complete FROM {catalog}.snapshot WHERE id=?1"),
                [id], |r| r.get(0),
            )?;
            let seq: i64 = tx.query_row(
                &format!("SELECT seq FROM {catalog}.sqlite_sequence WHERE name='directory'"),
                [], |r| r.get(0),
            )?;
            let node: i64 = tx
                .query_row(
                    "SELECT id FROM directory WHERE snapshot=?1 AND native=?2",
                    params![id, native],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(incomplete)?;
            let before = size(tx, id, node)?;
            if !has_main_table(tx, "file")? {
                return Err(Error::new(
                    "snapshot_stale",
                    "此旧版快照没有文件表，请先重新采集整盘",
                ));
            }
            tx.execute_batch(
                "CREATE TEMP TABLE branch(id INTEGER PRIMARY KEY,native BLOB UNIQUE NOT NULL,attribution INTEGER)"
            )?;
            let removed = tx.execute(select_branch, params![id, native, lower, upper])?;
            let old_missing = branch_counts(tx, detached, -1)?;
            let old_files = tx.execute(
                "DELETE FROM file WHERE snapshot=?1 AND parent_id IN (SELECT id FROM branch)",
                [id],
            )?;
            tx.execute(
                "DELETE FROM directory WHERE snapshot=?1 AND id IN (SELECT id FROM branch)",
                [id],
            )?;
            let retained = info
                .count
                .checked_sub(removed as u32)
                .ok_or_else(incomplete)?;
            let (count, last) =
                insert_branch_directories(tx, id, &native, &lower, retained, seq, directories)?;
            if detached && has_schema_index(tx, "main", "directory_attribution")? {
                tx.execute("DELETE FROM explanation WHERE snapshot=?1 AND id IN (SELECT attribution FROM branch)
                    AND NOT EXISTS(SELECT 1 FROM directory WHERE attribution=explanation.id)", [id])?;
            } else {
                tx.execute("DELETE FROM explanation WHERE snapshot=?1 AND id NOT IN
                    (SELECT attribution FROM directory WHERE snapshot=?1)", [id])?;
            }
            tx.execute_batch("DELETE FROM branch")?;
            tx.execute(select_branch, params![id, native, lower, upper])?;
            let mut sizes = RollupSizes::default();
            let mut has_root = false;
            let mut dirs = tx.prepare("SELECT id,native,parent_id FROM directory WHERE id IN (SELECT id FROM branch) ORDER BY id")?;
            let mut rows = dirs.query([])?;
            while let Some(row) = rows.next()? {
                let child = row.get(0)?;
                let parent: Option<i64> = row.get(2)?;
                has_root |= child == node;
                if child != node && parent.is_none() {
                    return Err(incomplete());
                }
                sizes.insert_with_parent(decode(&row.get::<_, Vec<u8>>(1)?), child, parent);
            }
            if !has_root {
                return Err(incomplete());
            }
            let indexed = size(tx, id, node)?;
            let added = insert_branch_files(tx, id, sizes, files)?;
            let was_nonempty = old_files > 0 || before.is_some_and(|n| n > 0);
            if added == 0 && was_nonempty && indexed != Some(0) {
                return Err(incomplete());
            }
            let after = size(tx, id, node)?;
            update_ancestors(
                tx,
                id,
                node,
                before.zip(after).map(|(a, b)| b - a),
                complete,
            )?;
            let missing = i64::from(info.missing_size_count) - old_missing + branch_counts(tx, detached, 1)?;
            tx.execute_batch("DROP TABLE branch")?;
            if detached {
                // 跨目录去重的汇总沿用读取时的缓存缺失路径，避免每次小改动都扫描整卷。
                for table in [
                    "class_summary", "software_summary", "project_summary", "insight_summary",
                    "owner_node", "owner_key",
                ] {
                    if has_main_table(tx, table)? {
                        tx.execute(&format!("DELETE FROM main.{table}"), [])?;
                    }
                }
            }
            let file_delta = added - old_files as i64;
            if detached
                && last != seq
                && tx.execute(
                    "UPDATE catalog.sqlite_sequence SET seq=?1 WHERE name='directory' AND seq=?2",
                    params![last, seq],
                )? != 1
            {
                return Err(Error::new("snapshot_stale", "目录编号已变化，请重试"));
            }
            if tx.execute(
                &format!("UPDATE {catalog}.snapshot SET revision=revision+1,count=?3,missing_size_count=?4,file_count=file_count+?5
                 WHERE id=?1 AND revision=?2 AND current=1 AND state='complete'"),
                params![id, info.revision, count, missing, file_delta],
            )? != 1 {
                return Err(Error::new("snapshot_stale", "快照在更新期间已变化"));
            }
            tx.execute(&format!("DELETE FROM {catalog}.snapshot_cache WHERE snapshot=?1"), [id])?;
            // 搜索块按 revision 校验。旧块自动失效，交给下次后台建索引时替换，避免整卷重写。
            tx.execute(
                &format!("INSERT INTO {catalog}.directory_update(snapshot,revision,native,updated,before_bytes,after_bytes)
                 VALUES(?1,?2,?3,?4,?5,?6)"),
                params![id, info.revision+1, native, now(), before, after],
            )?;
            publish()
        },
    )
}

fn branch_counts(tx: &Connection, detached: bool, sign: i64) -> Result<i64> {
    if detached {
        for column in capture::TYPES {
            tx.execute(
                &format!(
                    "INSERT INTO totals(kind,tag,n)
                 SELECT ?1,{column},count(*)*?2 FROM directory WHERE id IN (SELECT id FROM branch)
                 GROUP BY {column} ON CONFLICT(kind,tag) DO UPDATE SET n=n+excluded.n"
                ),
                params![column, sign],
            )?;
        }
        tx.execute("DELETE FROM totals WHERE n=0", [])?;
    }
    // 祖先可能从大小未知变为可汇总，或反向变化。只比较本次触及的节点。
    Ok(tx.query_row(
        "WITH RECURSIVE affected(id) AS (
            SELECT id FROM branch UNION SELECT d.parent_id FROM affected a JOIN directory d ON d.id=a.id
            WHERE d.parent_id IS NOT NULL
         ) SELECT count(*) FROM directory WHERE id IN affected AND (bytes IS NULL OR size_state='partial')",
        [], |r| r.get(0),
    )?)
}

fn insert_branch_directories(
    tx: &Connection,
    id: i64,
    native: &[u8],
    prefix: &[u8],
    mut count: u32,
    mut last: i64,
    directories: impl Iterator<Item = Result<Vec<Prepared>>>,
) -> Result<(u32, i64)> {
    let mut previous = tx.prepare("SELECT id FROM branch WHERE native=?1")?;
    for batch in directories {
        let mut rows = batch?;
        count = count
            .checked_add(rows.len() as u32)
            .filter(|&n| n <= MAX_ROWS)
            .ok_or_else(|| Error::new("limits", "更新后目录数量超过快照上限"))?;
        for row in &mut rows {
            if row.native != native && !row.native.starts_with(prefix) {
                return Err(incomplete());
            }
            // 保留同路径节点的编号。新节点在管理库全局编号之后分配，避免历史对比串用节点。
            row.node_id = Some(
                match previous.query_row([&row.native], |r| r.get(0)).optional()? {
                    Some(old) => old,
                    None => {
                        last += 1;
                        if last >= 9_007_199_254_740_991 {
                            return Err(Error::new("limits", "目录编号已达上限"));
                        }
                        last
                    }
                },
            );
        }
        let expected = rows.len();
        if append_rows(tx, id, rows, None)?.0 as usize != expected {
            return Err(incomplete());
        }
    }
    Ok((count, last))
}

fn insert_branch_files(
    tx: &Connection,
    id: i64,
    mut sizes: RollupSizes,
    files: impl Iterator<Item = Result<Vec<NativeRow>>>,
) -> Result<i64> {
    sizes.build_parent_links();
    let mut added = 0_i64;
    let mut scratch = String::new();
    let mut put = tx.prepare(
        "INSERT INTO file(snapshot,parent_id,name,bytes,modified,attrs) VALUES (?1,?2,?3,?4,?5,?6)",
    )?;
    for batch in files {
        for row in batch? {
            let parent = row.path.parent().ok_or_else(incomplete)?;
            let idx = sizes
                .find_exact(parent, &mut scratch)
                .ok_or_else(incomplete)?;
            let name = row
                .path
                .file_name()
                .ok_or_else(incomplete)?
                .to_string_lossy();
            put.execute(params![
                id,
                sizes.node_id(idx),
                name,
                row.bytes,
                row.modified,
                row.attributes
            ])?;
            sizes.add_file_at(idx, row.bytes)?;
            added += 1;
        }
    }
    sizes.propagate_to_ancestors()?;
    let mut update = tx.prepare(
        "UPDATE directory SET bytes=?2,size_state=CASE WHEN ?3 THEN 'rolled_up' ELSE 'partial' END
    WHERE id=?1 AND bytes IS NULL",
    )?;
    for total in sizes.into_nodes() {
        if let Some(bytes) = total.bytes() {
            update.execute(params![total.node_id, bytes, total.unknown_files == 0])?;
        }
    }
    Ok(added)
}

fn update_ancestors(
    tx: &Connection,
    id: i64,
    mut child: i64,
    delta: Option<i64>,
    complete: bool,
) -> Result<()> {
    let mut parent = tx.prepare("SELECT parent_id FROM directory WHERE id=?1 AND snapshot=?2")?;
    let mut seen = HashSet::new();
    while let Some(node) = parent.query_row(params![child, id], |r| r.get::<_, Option<i64>>(0))? {
        if !seen.insert(node) {
            return Err(incomplete());
        }
        // 优先应用差额，保留原来未单独列出的直属文件。差额未知时只使用完整清单重新汇总。
        if let Some(bytes) = size(tx, id, node)?
            .zip(delta)
            .and_then(|(n, d)| n.checked_add(d))
            .filter(|&n| n >= 0)
        {
            tx.execute(
                "UPDATE directory SET bytes=?2 WHERE id=?1",
                params![node, bytes],
            )?;
        } else {
            let bytes: Option<i64> = if complete {
                tx.query_row("SELECT CASE WHEN count(*)=count(n) THEN coalesce(sum(n),0) END FROM (
                    SELECT CASE WHEN size_state<>'partial' THEN bytes END n FROM directory WHERE snapshot=?1 AND parent_id=?2
                    UNION ALL SELECT bytes FROM file WHERE snapshot=?1 AND parent_id=?2)",
                    params![id,node],|r| r.get(0))?
            } else {
                None
            };
            tx.execute("UPDATE directory SET bytes=?2,size_state=CASE WHEN ?2 IS NULL THEN 'not_indexed' ELSE 'rolled_up' END WHERE id=?1",params![node,bytes])?;
        }
        child = node;
    }
    Ok(())
}

#[test]
fn directory_update_replaces_only_the_selected_branch_and_publishes_atomically() -> Result<()> {
    for detached in [false, true] {
        let home = TestDir::new("directory-update");
        let mut conn = initialize(&home.0.join("inventory.sqlite3"))?;
        let scope = r"C:\";
        let root = Path::new(r"C:\用户\下载");
        let rules = Rules::load(&Default::default())?;
        let row = |path: &str, bytes| NativeRow {
            path: path.into(),
            bytes,
            modified: Some(7),
            attributes: None,
        };
        let dirs = |rows| prepare(scope, rows, &rules, &[]);
        let id = begin(&mut conn, scope, SOURCE, true, false, None)?;
        insert(&mut conn, id, dirs(vec![row(r"C:\用户", Some(100))])?)?;
        let old = dirs(vec![
            row(r"C:\用户\下载", Some(80)),
            row(r"C:\用户\下载\过期", Some(80)),
            // “作”的 UTF-16LE 低字节也是 0x5c。
            row(r"C:\用户\下载作品", Some(20)),
        ])?;
        let old_file = StoredFile {
            parent_id: Some(3),
            name: "old.bin".into(),
            bytes: Some(80),
            modified: None,
            attrs: None,
        };
        let info = if detached {
            let mut capture = Capture::open(&home.0, id, 1)?;
            capture.append(old)?;
            capture.append_files(&[old_file])?;
            capture.mark_files_complete(true);
            capture.publish("complete", 2, |_| Ok(()))?
        } else {
            insert(&mut conn, id, old)?;
            insert_files(&mut conn, id, &[old_file], true)?;
            finish(&mut conn, id, "complete")?
        };
        search_blocks::build(&mut conn, id)?;
        assert_eq!(stored_owners(&conn, &files::bind(&conn, id)?)?, detached);
        files::release(&conn)?;
        let original = files::file(&conn, id)?;
        let replace = |conn: &mut Connection, cancel: bool| {
            refresh_directory(
                files::branch_writer(conn, id)?,
                &info,
                root,
                std::iter::once(dirs(vec![
                    row(r"C:\用户\下载", None),
                    row(r"C:\用户\下载\新", None),
                ])),
                std::iter::once(Ok(vec![
                    row(r"C:\用户\下载\新\a.bin", Some(10)),
                    row(r"C:\用户\下载\b.bin", Some(2)),
                ])),
                || {
                    // 提交前另一个读事务只能看到旧目录和对应的旧版本。
                    let mut reader = open_readonly(&home.0)?;
                    let read = reader.transaction()?;
                    assert_eq!(snapshot(&read, id)?.revision, info.revision);
                    assert_eq!(
                        find_directory(&read, id, r"C:\用户\下载\过期")?
                            .bytes
                            .as_deref(),
                        Some("80")
                    );
                    if cancel {
                        Err(Error::new("cancelled", "停止"))
                    } else {
                        Ok(())
                    }
                },
            )
        };
        if detached {
            let mut reader = open_readonly(&home.0)?;
            let read = reader.transaction()?;
            assert_eq!(snapshot(&read, id)?.revision, info.revision);
            assert_eq!(replace(&mut conn, false).unwrap_err().code, "database_busy");
            assert_eq!(
                find_directory(&read, id, root.to_str().unwrap())?
                    .bytes
                    .as_deref(),
                Some("80")
            );
        }
        let error = replace(&mut conn, true).unwrap_err();
        assert_eq!(error.code, "cancelled", "{error}");
        assert!(
            refresh_directory(
                files::branch_writer(&mut conn, id)?,
                &info,
                root,
                std::iter::empty(),
                std::iter::empty(),
                || Ok(())
            )
            .is_err()
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\用户\下载\过期")?
                .bytes
                .as_deref(),
            Some("80")
        );
        assert!(directory_updates(&conn, scope, "fixture")?.is_empty());
        assert_eq!(snapshot(&conn, id)?.revision, info.revision);
        replace(&mut conn, false)?;
        assert_eq!(files::file(&conn, id)?, original);
        assert!(!stored_owners(&conn, &files::bind(&conn, id)?)?);
        files::release(&conn)?;
        assert_eq!(
            conn.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?,
            "wal"
        );
        let now = snapshot(&conn, id)?;
        assert_eq!(
            (
                now.started,
                now.finished,
                now.revision,
                now.count,
                now.missing_size_count
            ),
            (info.started, info.finished, info.revision + 1, 4, 0)
        );
        let updates = directory_updates(&conn, scope, "fixture")?;
        assert_eq!(updates.len(), 1);
        assert_eq!(
            (&*updates[0].path, updates[0].before, updates[0].after),
            (root, Some(80), Some(12))
        );
        assert!(
            !conn
                .prepare("SELECT 1 FROM directory_search_index WHERE snapshot=?1 AND revision=?2")?
                .exists(params![id, now.revision])?
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\用户")?.bytes.as_deref(),
            Some("32")
        );
        assert_eq!(
            find_directory(&conn, id, r"C:\用户\下载作品")?
                .bytes
                .as_deref(),
            Some("20")
        );
        assert!(find_directory(&conn, id, r"C:\用户\下载\过期").is_err());
        assert_eq!(find_directory(&conn, id, r"C:\用户\下载")?.id, 2);
        let new = find_directory(&conn, id, r"C:\用户\下载\新")?;
        assert!(new.id > 4);
        assert_eq!(new.parent_id, Some(2));
        assert_eq!(new.bytes.as_deref(), Some("10"));
        let counts: (u32, u32) = conn.query_row(
            "SELECT file_count,(SELECT count(*) FROM file WHERE snapshot=?1) FROM snapshot WHERE id=?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(counts, (2, 2));
        assert!(replace(&mut conn, false).is_err());
        let empty = |conn: &mut Connection, bytes| {
            refresh_directory(
                files::branch_writer(conn, id)?,
                &now,
                root,
                std::iter::once(dirs(vec![row(r"C:\用户\下载", bytes)])),
                std::iter::empty(),
                || Ok(()),
            )
        };
        assert!(empty(&mut conn, None).is_err());
        empty(&mut conn, Some(0))?;
        assert_eq!(
            find_directory(&conn, id, r"C:\用户")?.bytes.as_deref(),
            Some("20")
        );
        assert_eq!(snapshot(&conn, id)?.count, 3);
        assert_eq!(
            summary(&conn, id, false)?
                .groups
                .iter()
                .map(|g| g.2)
                .sum::<u32>(),
            3
        );
        assert_eq!(
            classification_summary(&conn, id)?
                .junk_class
                .iter()
                .map(|g| g.1)
                .sum::<u32>(),
            3
        );
        let updates = directory_updates(&conn, scope, "fixture")?;
        assert_eq!(updates.len(), 2);
        assert_eq!((updates[0].before, updates[0].after), (Some(12), Some(0)));
        files::release(&conn)?;
        clear(&mut conn)?;
        assert!(directory_updates(&conn, scope, "fixture")?.is_empty());
    }
    Ok(())
}
