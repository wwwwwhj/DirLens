//! C 盘清理和各项专清直接使用原始文件条件。目录分析的用途和风险不决定清理分级。
use super::*;
use db::CleanupMode;
mod sizes;
pub(crate) mod stream;

// Everything 的 0x40000 也可表示扩展属性，单凭这一位会漏掉本地浏览器缓存。
const MASK: u32 = super::super::SPECIAL & !crate::inspect::ATTR_RECALL_ON_OPEN;

fn custom_file(rules: &Rules, path: &Path, attributes: Option<u32>) -> bool {
    rules.has_custom
        && rules
            .explain_file(path, attributes)
            .evidence
            .iter()
            .any(|e| e.kind == "custom_rule")
}

#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    mode: CleanupMode,
    id: String,
    app: String,
    label: String,
    selected: bool,
    level: u8,
    rules: Vec<Rule>,
}

impl Group {
    fn recommended(&self) -> bool {
        self.selected && self.level == 1
    }

    fn attribution(&self, inferred: bool) -> Attribution {
        let recommended = !inferred && self.recommended();
        Attribution {
            owner_level: Level::Supported,
            candidates: vec![Candidate {
                id: format!("diskacc:{}", self.id),
                name: self.app.clone(),
                level: Level::Supported,
            }],
            strategy: Strategy::ManualReview,
            classification: Classification {
                summary: self.label.clone(),
                impact: "移入回收站后，原路径将不再提供此文件。".into(),
                deletability: if recommended {
                    Deletability::Deletable
                } else {
                    Deletability::ConditionalDelete
                },
                risk_level: if recommended {
                    RiskLevel::Low
                } else {
                    RiskLevel::Medium
                },
                precondition: Some(if inferred {
                    "仅按快照目录结构匹配，可能是历史资料或备份，请先核对。".into()
                } else if self.level == 2 && self.selected {
                    "可能包含个人资料，请先核对文件并确认已有备份。".into()
                } else if recommended {
                    "原规则默认选中，可取消勾选。".into()
                } else {
                    "原规则未默认选中或要求确认，请核对文件后再勾选。".into()
                }),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn groups() -> Result<&'static [Group]> {
    static GROUPS: OnceLock<std::result::Result<Vec<Group>, String>> = OnceLock::new();
    GROUPS
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../../../rules/cleanup/diskacc.json"))
                .map_err(|e| e.to_string())
        })
        .as_deref()
        .map_err(|e| Error::new("rules", e))
}

#[derive(Default)]
struct Filters(Vec<(Rc<Filter>, &'static Group, bool)>);

impl Filters {
    fn classify(&self, name: &str, age: Option<u64>) -> Option<Attribution> {
        // 多条规则重合时保留需确认的等级，每个文件只输出一次。
        self.0
            .iter()
            .filter(|(f, ..)| f.matches(name, age))
            .min_by_key(|(_, g, inferred)| !inferred && g.recommended())
            .map(|(_, g, inferred)| g.attribution(*inferred))
    }
}

pub(crate) fn scan(
    conn: &Connection,
    info: &Snapshot,
    rules: &Rules,
    mode: CleanupMode,
    peers: &[Snapshot],
) -> Result<CleanupScan> {
    let mut report = CleanupScan::default();
    if !db::has_files(conn, info.id)? {
        if mode != CleanupMode::System {
            return Err(Error::new(
                "file_index",
                "此快照没有完整的文件索引，请更新快照。",
            ));
        }
        return Ok(report);
    }
    if matches!(mode, CleanupMode::Large | CleanupMode::Duplicates) {
        return sizes::scan(conn, info, rules, mode, MASK);
    }
    let lookup = review::ScanPaths::new(conn, info)?;
    let data = db::read_main_cache(conn, info.id, cache_key(), info.revision)?.unwrap_or_default();
    let links = special_paths(conn, info.id, MASK)?;
    let mut resolver = Resolver::new(&lookup, rules, &links, MASK);
    let targets = targets(&mut resolver, mode, peers, &data)?;
    let mut dirs = lookup.directories(&targets.keys().cloned().collect::<Vec<_>>())?;
    if targets.contains_key(&info.scope.to_lowercase()) {
        dirs.push(volume(info, rules));
    }
    let mut stmt = conn.prepare(
        "SELECT name,bytes,modified,attrs FROM file
         WHERE snapshot=?1 AND parent_id IS ?2 AND bytes>0 AND (attrs & ?3)=0",
    )?;
    for dir in dirs {
        let filters = &targets[&dir.path.to_lowercase()];
        let parent = Path::new(&dir.path);
        let node = parent.parent().map(|_| dir.id);
        let mut rows = stmt.query(params![info.id, node, MASK])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if !valid_path_segment(&name) {
                continue;
            }
            let modified = row.get(2)?;
            let age = review::age(info.finished, modified);
            let Some(attribution) = filters.classify(&name.to_lowercase(), age) else {
                continue;
            };
            let path = parent.join(&name);
            let attributes = row.get(3)?;
            if custom_file(rules, &path, attributes) {
                continue;
            }
            report.files.push(FileEntry {
                name,
                path: path.to_string_lossy().into_owned(),
                bytes: Some(row.get::<_, i64>(1)?.to_string()),
                size_state: "indexed",
                attributes,
                modified,
                attribution,
            });
        }
    }
    Ok(report)
}

fn capture_chat(
    resolver: &Resolver<'_>,
    children: &stream::Children<'_>,
) -> Result<BTreeMap<String, PathBuf>> {
    let mut chat = BTreeMap::new();
    let rules = resolver.rules;
    if let Some(root) = rules.scan_root("RoamingAppData") {
        let registry = software::cleanup::locations(
            rules.scan_catalog(),
            r"HKEY_CURRENT_USER\Software\Tencent\WeChat",
            "FileSavePath",
            None,
            0,
            false,
        );
        for (key, config, folder) in [
            ("@wx", r"Tencent\WeChat\All Users\config", "WeChat Files"),
            ("@wx4", r"Tencent\xwechat\config", "xwechat_files"),
        ] {
            let dir = root.join(config);
            let mut locations = Vec::new();
            if key == "@wx" {
                locations.extend(registry.iter().cloned());
            }
            locations.extend(stream::settings_paths(children, &dir, "wechat")?);
            for path in locations {
                let path = path.join(folder);
                if path.to_str().is_some_and(valid_absolute_path) && indexed(resolver, &path)? {
                    chat.insert(key.into(), path);
                    break;
                }
            }
        }
    }
    if let Some(root) = rules.scan_root("ProgramFiles").and_then(Path::parent) {
        let dir = root.join(r"Users\Public\Documents\Tencent\QQ");
        if let Some(path) = stream::settings_paths(children, &dir, "qq")?
            .into_iter()
            .next()
            && path.parent().is_some()
            && indexed(resolver, &path)?
        {
            chat.insert("@qq".into(), path);
        }
    }
    Ok(chat)
}

fn indexed(resolver: &Resolver<'_>, path: &Path) -> Result<bool> {
    let key = path.to_string_lossy().to_lowercase();
    Ok(in_scope(&resolver.snapshot.scope, path)
        && valid_absolute_path(&key)
        && !under_link(&key, resolver.links)
        && resolver.source.id(&key)?.is_some())
}

fn chat_roots(
    resolver: &mut Resolver<'_>,
    data: &Evidence,
    peers: &[Snapshot],
    mode: CleanupMode,
) -> Result<HashSet<&'static str>> {
    let info = resolver.snapshot;
    let mut chat = data.chat.clone();
    // 只重放采集时已绑定到同一目标卷和修订的位置，防止换盘后误用旧配置。
    if mode != CleanupMode::System {
        for peer in peers.iter().filter(|s| s.id != info.id) {
            if let Some(source) = db::read_main_cache::<Evidence>(
                resolver.source.stored()?.conn,
                peer.id,
                cache_key(),
                peer.revision,
            )? && source.linked.iter().any(|p| {
                p.id == info.id && p.volume_id == info.volume_id && p.revision == info.revision
            }) {
                chat.extend(
                    source
                        .chat
                        .into_iter()
                        .filter(|(_, path)| in_scope(&info.scope, path)),
                );
            }
        }
    }
    let root = |key: &str, name: &str| resolver.rules.scan_root(key).map(|p| p.join(name));
    let mut store = vec![root("RoamingAppData", r"Tencent\WeChatAppStore")];
    if mode != CleanupMode::Qq {
        let parts = [
            "packages",
            "=tencentwechatlimited[.]forwindows.*",
            "localcache",
            "roaming",
            "tencent",
            "wechatappstore",
        ]
        .map(str::to_owned);
        store.extend(
            resolver
                .resolve("LocalAppData", &parts, 0)?
                .into_iter()
                .map(Some),
        );
        for base in store.into_iter().flatten() {
            if indexed(resolver, &base)? {
                chat.insert("@store".into(), base.join("WeChatAppStore Files"));
                break;
            }
        }
    }
    for (key, defaults) in [
        ("@wx", [root("Documents", "WeChat Files"), None]),
        (
            "@wx4",
            [
                root("UserProfile", "xwechat_files"),
                root("Documents", "xwechat_files"),
            ],
        ),
        ("@qq", [root("Documents", "Tencent Files"), None]),
        ("@store", [None, None]),
    ] {
        if (key == "@qq") != (mode == CleanupMode::Qq) {
            continue;
        }
        let configured = chat.remove(key).filter(|path| match key {
            "@wx" => path.ends_with("WeChat Files"),
            "@wx4" => path.ends_with("xwechat_files"),
            "@store" => path.ends_with("WeChatAppStore Files"),
            _ => true,
        });
        for path in configured.into_iter().chain(defaults.into_iter().flatten()) {
            if path.parent().is_some() && indexed(resolver, &path)? {
                resolver.roots.insert((key.into(), false), vec![path]);
                break;
            }
        }
    }
    let mut inferred = HashSet::new();
    if mode == CleanupMode::System {
        return Ok(inferred);
    }
    // 旧快照可能没有位置配置。仅补查原脚本命名的根目录，仍须匹配账号、子路径和文件条件。
    let candidates = match resolver.source {
        Source::Live(dirs) => dirs.chat.clone(),
        Source::Stored(lookup) => lookup
            .conn
            .prepare(
                "SELECT search FROM directory WHERE snapshot=?1 AND name COLLATE NOCASE IN
             ('WeChat Files','xwechat_files','WeChatAppStore Files','Tencent Files')",
            )?
            .query_map([info.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    for search in candidates {
        let path = Path::new(&search);
        let key = match (mode, path.file_name().and_then(|s| s.to_str())) {
            (CleanupMode::Wechat, Some("wechat files")) => "@wx",
            (CleanupMode::Wechat, Some("xwechat_files")) => "@wx4",
            (CleanupMode::Wechat, Some("wechatappstore files"))
                if path.ends_with(r"wechatappstore\wechatappstore files") =>
            {
                "@store"
            }
            (CleanupMode::Qq, Some("tencent files")) => "@qq",
            _ => continue,
        };
        if search.contains(r"\$recycle.bin\") || !indexed(resolver, path)? {
            continue;
        }
        let roots = resolver.roots.entry((key.into(), false)).or_default();
        if roots.is_empty() || inferred.contains(key) {
            roots.push(path.to_owned());
            inferred.insert(key);
        }
    }
    Ok(inferred)
}

fn targets(
    resolver: &mut Resolver<'_>,
    mode: CleanupMode,
    peers: &[Snapshot],
    data: &Evidence,
) -> Result<BTreeMap<String, Filters>> {
    let info = resolver.snapshot;
    let mut targets = BTreeMap::<String, Filters>::new();
    let inferred = chat_roots(resolver, data, peers, mode)?;
    // 只重放本次采集的版本。旧快照缺少证据时不能拿当前安装信息补齐。
    if let Some(path) = &data.edge_core
        && in_scope(&info.scope, &path)
        && path.to_str().is_some_and(valid_absolute_path)
        && let (Some(base), Some(current)) = (path.parent(), path.file_name())
        && base.ends_with("EdgeCore")
    {
        resolver
            .roots
            .insert(("@edgeCore".into(), false), vec![base.to_owned()]);
        resolver
            .roots
            .insert(("@edgeVersion".into(), true), vec![current.into()]);
    }
    let wechat_version = data.wechat_install.clone().and_then(|(base, current)| {
        if !in_scope(&info.scope, &base)
            || !base.to_str().is_some_and(valid_absolute_path)
            || !base.ends_with("WeChat")
        {
            return None;
        }
        let number = version(&current, &Older::default(), false)?;
        resolver
            .roots
            .insert(("@wechatInstall".into(), false), vec![base]);
        Some(number)
    });
    let mut checks = HashMap::new();
    // 多个软件会复用完全相同的文件条件，说明和推荐等级仍按各自分组保留。
    let mut filters = HashMap::new();
    let mut tree = match resolver.source {
        Source::Live(_) => None,
        Source::Stored(lookup) => Some(lookup.conn.prepare(
            "WITH RECURSIVE tree(node,path,level) AS (
         SELECT ?2,?3,0 UNION ALL
         SELECT d.id,d.search,t.level+1 FROM tree t
         JOIN directory d ON d.snapshot=?1 AND d.parent_id IS t.node
         WHERE t.level<?4 AND (d.attrs & ?5)=0)
         SELECT path FROM tree",
        )?),
    };
    for group in groups()?.iter().filter(|g| g.mode == mode) {
        for rule in &group.rules {
            if !applicable(rule, data.os.as_deref(), &info.scope) {
                continue;
            }
            let mut shared = None;
            let mut paths = resolver.resolve(&rule.base, &rule.parts, 0)?;
            if rule.base == "@wechatInstall" {
                // 微信只枚举 [版本]_tmp，当前安装版本不一定也有临时目录。
                let Some(current) = wechat_version else {
                    continue;
                };
                paths.retain(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|s| s.strip_prefix('[')?.strip_suffix("]_tmp"))
                        .and_then(|s| version(s, &Older::default(), false))
                        .is_some_and(|v| v < current)
                });
            }
            if let Some(spec) = &rule.older {
                paths = resolver.older(paths, spec)?;
            }
            if rule.platform_versions {
                // Defender 的 Scan.lua 去掉版本号中的点后按数字比较，保留最大值。
                let number = |p: &PathBuf| {
                    let name = p.file_name()?.to_str()?;
                    name.trim_end_matches("-0")
                        .replace('.', "")
                        .parse::<u64>()
                        .ok()
                };
                let newest = paths.iter().filter_map(number).max();
                paths.retain(|p| number(p).is_some_and(|v| Some(v) < newest));
            }
            for path in paths {
                let key = path.to_string_lossy().to_lowercase();
                if under_link(&key, resolver.links) {
                    continue;
                }
                let node = if path.parent().is_none() {
                    None
                } else if let Some(node) = resolver.source.id(&key)? {
                    Some(node)
                } else {
                    continue;
                };
                let filter = if let Some(filter) = &shared {
                    Rc::clone(filter)
                } else {
                    let condition = (
                        &rule.mask,
                        &rule.exclude,
                        &rule.regular,
                        rule.minutes,
                        rule.within,
                        &rule.check,
                    );
                    let filter = if let Some(filter) = filters.get(&condition) {
                        Rc::clone(filter)
                    } else {
                        let mut f = Filter::new(rule)?;
                        if !rule.check.is_empty() {
                            if !checks.contains_key(&rule.check) {
                                let evidence = match data.checks.get(&rule.check) {
                                    Some(s) => Some(s.clone()),
                                    None => resolver.check(&rule.check)?.map(str::to_owned),
                                };
                                checks.insert(&rule.check, evidence);
                            }
                            f.evidence = checks[&rule.check].clone();
                        }
                        let filter = Rc::new(f);
                        filters.insert(condition, Rc::clone(&filter));
                        filter
                    };
                    shared = Some(Rc::clone(&filter));
                    filter
                };
                let mut add = |search| {
                    targets.entry(search).or_default().0.push((
                        Rc::clone(&filter),
                        group,
                        inferred.contains(rule.base.as_str()),
                    ));
                };
                if let Some(tree) = &mut tree {
                    let mut rows =
                        tree.query(params![info.id, node, key, rule.depth, resolver.special])?;
                    while let Some(row) = rows.next()? {
                        add(row.get(0)?);
                    }
                } else if let Source::Live(dirs) = resolver.source {
                    dirs.walk(&key, rule.depth, add);
                }
            }
        }
    }
    Ok(targets)
}

#[test]
fn wechat_only_matches_script_paths_masks_depth_and_older_tmp_versions() -> Result<()> {
    let root = r"C:\Roaming\Tencent\xwechat";
    let log = format!(r"{root}\log");
    let profiles = format!(r"{root}\radium\web\profiles");
    let app = r"C:\Apps\WeChat";
    let cases = [
        (format!(r"{log}\a\b\c"), "debug.XLOG", "1001"),
        (format!(r"{log}\a\b\c\d"), "too-deep.xlog", ""),
        (log.clone(), "chat.db", ""),
        (format!(r"{profiles}\a\b\c\d\e"), "f_123", "1017"),
        (format!(r"{profiles}\a\b\c\d\e\f"), "data_0", ""),
        (profiles.clone(), "f_", ""),
        (format!(r"{root}\radium\WmpfCache"), "123.cachedata", "1017"),
        (format!(r"{root}\account\cache"), "data_0", ""),
        (
            r"C:\Roaming\Tencent\WeChat\log\wx123".into(),
            "test.xlog",
            "1002",
        ),
        (
            r"C:\Roaming\Tencent\WeChat\patch".into(),
            "patch.bin",
            "1003",
        ),
        (format!(r"{app}\[4.0.1.9]_tmp"), "old.dll", "1018"),
        (format!(r"{app}\[4.0.1.10]_tmp"), "same.dll", ""),
        (format!(r"{app}\[4.0.1.11]_tmp"), "new.dll", ""),
        (format!(r"{app}\4.0.1.9"), "active.dll", ""),
    ];
    let dirs: HashSet<_> = cases
        .iter()
        .flat_map(|(dir, _, _)| Path::new(dir).ancestors())
        .filter(|p| p.parent().is_some())
        .map(|p| p.to_str().unwrap())
        .collect();
    let rows: Vec<_> = dirs.into_iter().map(|dir| (dir, Some(1))).collect();
    let (_home, mut conn, id) = db::size_tests::populate("wechat-only", &rows);
    conn.execute("UPDATE directory SET attrs=16", [])?;
    let mut files = Vec::new();
    for (dir, name, _) in &cases {
        files.push(db::StoredFile {
            parent_id: Some(db::find_directory(&conn, id, dir)?.id),
            name: (*name).into(),
            bytes: Some(1),
            modified: None,
            attrs: Some(32),
        });
    }
    db::insert_files(&mut conn, id, &files, true)?;
    let info = db::finish(&mut conn, id, "complete")?;
    let mut catalog = software::Catalog::default();
    catalog
        .roots
        .insert("RoamingAppData".into(), r"C:\Roaming".into());
    let rules = Rules::load(&catalog)?;
    for registered in [false, true] {
        if registered {
            let evidence = Evidence {
                wechat_install: Some((app.into(), "4.0.1.10".into())),
                ..Default::default()
            };
            db::write_main_cache(&conn, &info, cache_key(), info.revision, &evidence);
        }
        let report = db::cleanup_candidates(&conn, id, &rules)?;
        let expected: BTreeMap<_, _> = cases
            .iter()
            .filter(|(_, _, n)| !n.is_empty() && (registered || *n != "1018"))
            .map(|(dir, name, n)| (Path::new(dir).join(name), format!("diskacc:70005042/{n}")))
            .collect();
        assert_eq!(report.files.len(), expected.len());
        for f in report.files {
            assert_eq!(CleanupScan::recommendation(&f), Some(true));
            assert_eq!(expected[Path::new(&f.path)], f.attribution.candidates[0].id);
        }
    }
    Ok(())
}

#[test]
fn edge_uses_only_version_evidence_from_this_snapshot_revision() -> Result<()> {
    let base = Path::new(r"C:\Apps\Microsoft\EdgeCore");
    let dirs = [
        "157.0.1.9",
        "157.0.1.10",
        "158.0.1.1",
        "157.0.1",
        "Optimized",
    ]
    .map(|name| base.join(name));
    let mut rows = vec![(base.to_str().unwrap(), Some(5))];
    rows.extend(dirs.iter().map(|p| (p.to_str().unwrap(), Some(1))));
    let (_home, mut conn, id) = db::size_tests::populate("edge-core", &rows);
    conn.execute("UPDATE directory SET attrs=16", [])?;
    let files = dirs.each_ref().map(|dir| db::StoredFile {
        parent_id: Some(
            db::find_directory(&conn, id, dir.to_str().unwrap())
                .unwrap()
                .id,
        ),
        name: "msedge.dll".into(),
        bytes: Some(1),
        modified: None,
        attrs: Some(32),
    });
    db::insert_files(&mut conn, id, &files, true)?;
    let info = db::finish(&mut conn, id, "complete")?;
    let rules = Rules::load(&Default::default())?;
    let scan = || db::cleanup_candidates(&conn, id, &rules).map(|s| s.files);
    let save = |path| {
        db::write_main_cache(
            &conn,
            &info,
            cache_key(),
            info.revision,
            &Evidence {
                edge_core: Some(path),
                ..Default::default()
            },
        )
    };
    assert!(scan()?.is_empty());
    save(base.join("157.0.1.11"));
    assert!(scan()?.is_empty());
    save(dirs[1].clone());
    let found = scan()?;
    assert_eq!(found.len(), 1);
    assert_eq!(Path::new(&found[0].path), dirs[0].join("msedge.dll"));
    assert_eq!(found[0].attribution.candidates[0].id, "diskacc:70005478/5");
    assert_eq!(CleanupScan::recommendation(&found[0]), Some(true));
    conn.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])?;
    assert!(scan()?.is_empty());
    Ok(())
}

#[test]
fn only_original_files_from_old_platform_and_tencent_logs() -> Result<()> {
    let platform = r"C:\Shared\Microsoft\Windows Defender\Platform";
    let old = format!(r"{platform}\4.18.26110.5-0");
    let current = format!(r"{platform}\4.18.26110.10-0");
    let tencent = r"C:\Roaming\Tencent";
    let app = r"C:\Roaming\Tencent\Example";
    let excluded = r"C:\Roaming\Tencent\LogsBackup";
    let rows = [platform, &old, &current, tencent, app, excluded].map(|p| (p, Some(1)));
    let (_home, mut conn, id) = db::size_tests::populate("diskacc-only", &rows);
    conn.execute("UPDATE directory SET attrs=16", [])?;
    let files = [
        (&old[..], "old.dll"),
        (&current[..], "new.dll"),
        (app, "app.LOG"),
        (app, "keep.db"),
        (excluded, "backup.log"),
    ]
    .map(|(dir, name)| db::StoredFile {
        parent_id: Some(db::find_directory(&conn, id, dir).unwrap().id),
        name: name.into(),
        bytes: Some(1),
        modified: None,
        attrs: Some(32),
    });
    db::insert_files(&mut conn, id, &files, true)?;
    let mut catalog = software::Catalog::default();
    catalog
        .roots
        .insert("ProgramData".into(), r"C:\Shared".into());
    catalog
        .roots
        .insert("RoamingAppData".into(), r"C:\Roaming".into());
    let report = db::cleanup_candidates(&conn, id, &Rules::load(&catalog)?)?;
    assert!(report.candidates.is_empty());
    assert!(
        report
            .files
            .iter()
            .all(|f| CleanupScan::recommendation(f) == Some(true))
    );
    let names: HashSet<_> = report.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["old.dll", "app.LOG"].into());
    Ok(())
}

#[test]
fn specialist_pages_respect_account_exclusions_file_limits_and_review() -> Result<()> {
    use CleanupMode::*;
    let cases = [
        (r"C:\Home\xwechat_files\wxid_a\cache", "thumb.dat", 1),
        (r"C:\Custom\xwechat_files\wxid_a\temp", "custom.dat", 1),
        (r"C:\Home\xwechat_files\wxid_a\cache", "keep.dll", 1),
        (r"C:\Home\xwechat_files\Backup\cache", "backup.dat", 1),
        (r"C:\Home\xwechat_files\all_users\cache", "settings.dat", 1),
        (r"C:\Home\xwechat_files\WMPF\cache", "wmpf.dat", 1),
        (
            r"C:\Home\xwechat_files\wxid_a\msg\file\2026-12",
            "contract.pdf",
            3,
        ),
        (r"C:\Docs\WeChat Files\abc\Applet\wx12\temp", "cache.tmp", 1),
        (r"C:\Docs\Tencent Files\12345\FileRecv", "letter.docx", 3),
        (r"C:\Docs\Tencent Files\public\FileRecv", "not-qq.docx", 3),
        (
            r"C:\Docs\Tencent Files\12345\nt_qq\nt_data\Pic\2026-12",
            "photo.jpg",
            1,
        ),
        (r"C:\Docs\a", "same.zip", 2),
        (r"C:\Docs\b", "same.zip", 2),
        (r"C:\Docs\c", "same.zip", 3),
        (r"C:\Docs\a", "small.mp4", 9),
        (r"C:\Docs\a", "large.mp4", 10),
        (r"C:\Docs\b", "tiny.zip", 1),
        (r"C:\Program Files\tool", "hidden.zip", 10),
    ];
    let dirs: HashSet<_> = cases
        .iter()
        .flat_map(|(dir, _, _)| Path::new(dir).ancestors())
        .filter(|p| p.parent().is_some())
        .map(|p| p.to_str().unwrap())
        .collect();
    let rows: Vec<_> = dirs.into_iter().map(|dir| (dir, Some(1))).collect();
    let (_home, mut conn, id) = db::size_tests::populate("specialists", &rows);
    conn.execute("UPDATE directory SET attrs=16", [])?;
    let files = cases.map(|(dir, name, mb)| db::StoredFile {
        parent_id: Some(db::find_directory(&conn, id, dir).unwrap().id),
        name: name.into(),
        bytes: Some(mb << 20),
        modified: None,
        attrs: Some(32),
    });
    db::insert_files(&mut conn, id, &files, true)?;
    let info = db::finish(&mut conn, id, "complete")?;
    let mut catalog = software::Catalog::default();
    catalog.roots.insert("Documents".into(), r"C:\Docs".into());
    catalog
        .roots
        .insert("UserProfile".into(), r"C:\Home".into());
    let rules = Rules::load(&catalog)?;
    let mut dirs = stream::Directories::default();
    let mut streamed = info.clone();
    dirs.add(
        &info,
        rows.iter()
            .map(|(path, _)| NativeRow {
                path: path.into(),
                bytes: None,
                attributes: Some(16),
                modified: None,
            })
            .collect(),
        &[],
    );
    dirs.prepare(&mut streamed);
    let mut matcher = stream::Matcher::new(&dirs, &streamed, &rules, vec![], None)?;
    let input = cases.map(|(dir, name, mb)| NativeRow {
        path: Path::new(dir).join(name),
        bytes: Some(mb << 20),
        attributes: Some(32),
        modified: None,
    });
    // 跨页重叠的文件不能重复计入清单或与自己形成重复组。
    matcher.files(input[..14].to_vec())?;
    matcher.files(input[11..].to_vec())?;
    let report = matcher.finish()?;
    assert_eq!(
        report.duplicates.len(),
        scan(&conn, &info, &rules, Duplicates, &[])?.files.len()
    );
    for page in report.pages {
        page.store(&conn)?;
    }
    for (mode, expected) in [
        (
            Wechat,
            vec![
                ("cache.tmp", true),
                ("contract.pdf", false),
                ("thumb.dat", false),
            ],
        ),
        (Qq, vec![("letter.docx", false), ("photo.jpg", false)]),
        (
            Large,
            vec![
                ("large.mp4", false),
                ("same.zip", false),
                ("same.zip", false),
                ("same.zip", false),
            ],
        ),
    ] {
        let report = scan(&conn, &info, &rules, mode, &[])?;
        let mut found: Vec<_> = report
            .files
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    CleanupScan::recommendation(f) == Some(true),
                )
            })
            .collect();
        found.sort();
        assert_eq!(found, expected, "{mode:?}");
        let result = db::hits::load(&conn, &info, mode, &[])?;
        let mut actual: Vec<_> = result
            .files
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    CleanupScan::recommendation(f) == Some(true),
                )
            })
            .collect();
        actual.sort();
        assert_eq!(actual, expected, "stream {mode:?}");
    }
    let legacy = Rules::load(&Default::default())?;
    let found = scan(&conn, &info, &legacy, Wechat, &[])?;
    assert!(
        found
            .files
            .iter()
            .all(|f| CleanupScan::recommendation(f) == Some(false))
    );
    let names: HashSet<_> = found.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["cache.tmp", "custom.dat", "contract.pdf", "thumb.dat"].into()
    );
    assert!(scan(&conn, &info, &legacy, System, &[])?.files.is_empty());
    let evidence = Evidence {
        chat: [("@wx4".into(), r"C:\Custom\xwechat_files".into())].into(),
        ..Default::default()
    };
    db::write_main_cache(&conn, &info, cache_key(), info.revision, &evidence);
    let configured = scan(&conn, &info, &rules, Wechat, &[])?;
    let names: HashSet<_> = configured.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["cache.tmp", "custom.dat"].into());
    Ok(())
}

#[test]
fn diskacc_patterns_compile() {
    let mut patterns = HashSet::new();
    for rule in groups().unwrap().iter().flat_map(|g| &g.rules) {
        for part in rule.parts.iter().chain([&rule.regular]) {
            if part.starts_with(['=', '!']) && patterns.insert(part) {
                directory_pattern(part).unwrap_or_else(|e| panic!("{part} {e:?}"));
            }
        }
    }
}
