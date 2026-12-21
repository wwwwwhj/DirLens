#![deny(clippy::disallowed_methods)]

use dir_lens::{
    db::{self, Mode, Sort, View},
    everything::Everything,
    growth::{self, SnapshotRef},
    insights, inspect,
    model::{
        Attribution, Directory, DriveInfo, Error, Result, Snapshot, checked_scope,
        valid_absolute_path,
    },
    ownership,
    rules::{self, BuiltinRuleView, Rules},
    service,
    settings::{CustomRule, Store},
    software::{self, Catalog},
    storage::{self, ReadonlyStoragePaths},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
};

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    Status,
    Analyze {
        path: Option<String>,
        limit: u32,
    },
    Explain {
        path: String,
        is_file: bool,
    },
    Insights,
    DevProjects {
        limit: usize,
    },
    Growth {
        search: String,
    },
    Residue {
        check_processes: bool,
    },
    Rules {
        search: String,
        category: Option<String>,
        limit: usize,
    },
}

#[derive(Debug)]
struct CliArgs {
    pretty: bool,
    data_dir: Option<PathBuf>,
    drive: Option<String>,
    command: Command,
}

fn print_help() {
    println!(
        "DirLens CLI ({}) — Windows 只读磁盘分析与维护建议命令行\n\
         \n\
         USAGE:\n\
           dir-lens-cli <COMMAND> [OPTIONS]\n\
         \n\
         COMMANDS:\n\
           status                          查看数据目录、本机驱动器与可用快照\n\
           analyze [--path <DIR>]          浏览快照目录占用排行（只读）\n\
           explain <PATH> [--file]         解释指定路径用途、风险、属性、活跃进程与官方维护命令\n\
           insights                        生成按后悔成本分级的清理洞察、热点、旧 .msi 与 90d+ 下载体检\n\
           dev-projects [--limit <N>]      按父项目汇总开发环境依赖与构建产物占用\n\
           growth [--search <TERM>]        对比同卷最近两份完整快照的占用变化\n\
           residue [--no-process-check]    对比软件登记列出疑似卸载残留目录\n\
           rules [--search <TERM>]         查询内置与自定义规则\n\
         \n\
         GLOBAL OPTIONS:\n\
           --drive <C:\\>                   指定驱动器根目录（如 C:\\ 或 D:\\）\n\
           --data-dir <PATH>               指定 DirLens 配置或数据目录\n\
           --json                          输出 JSON（默认行为）\n\
           --pretty                        输出格式化缩进 JSON\n\
           -h, --help                      显示帮助信息\n\
           -V, --version                   显示版本号",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_args<I>(iter: I) -> Result<CliArgs>
where
    I: IntoIterator<Item = String>,
{
    let raw: Vec<String> = iter.into_iter().collect();
    if raw.is_empty() {
        return Ok(CliArgs {
            pretty: false,
            data_dir: None,
            drive: None,
            command: Command::Help,
        });
    }
    let mut pretty = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut drive: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut path_opt: Option<String> = None;
    let mut limit_opt: Option<usize> = None;
    let mut search_opt: Option<String> = None;
    let mut category_opt: Option<String> = None;
    let mut is_file = false;
    let mut check_processes = true;

    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(CliArgs {
                    pretty,
                    data_dir,
                    drive,
                    command: Command::Help,
                });
            }
            "-V" | "--version" => {
                return Ok(CliArgs {
                    pretty,
                    data_dir,
                    drive,
                    command: Command::Version,
                });
            }
            "--json" => {}
            "--pretty" => pretty = true,
            "--file" => is_file = true,
            "--no-process-check" => check_processes = false,
            "--data-dir" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--data-dir 缺少参数"))?;
                data_dir = Some(PathBuf::from(val));
            }
            "--drive" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--drive 缺少参数"))?;
                drive = Some(normalize_drive_arg(val)?);
            }
            "--path" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--path 缺少参数"))?;
                path_opt = Some(val.clone());
            }
            "--limit" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--limit 缺少参数"))?;
                let parsed = val
                    .parse::<usize>()
                    .map_err(|_| Error::new("cli_args", "--limit 必须是正整数"))?;
                if parsed == 0 {
                    return Err(Error::new("cli_args", "--limit 必须大于 0"));
                }
                limit_opt = Some(parsed);
            }
            "--search" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--search 缺少参数"))?;
                search_opt = Some(val.clone());
            }
            "--category" => {
                i += 1;
                let val = raw
                    .get(i)
                    .ok_or_else(|| Error::new("cli_args", "--category 缺少参数"))?;
                category_opt = Some(val.clone());
            }
            other if other.starts_with("--") => {
                return Err(Error::new("cli_args", format!("未知选项: {other}")));
            }
            other => positionals.push(other.to_owned()),
        }
        i += 1;
    }

    let Some(sub) = positionals.first().map(String::as_str) else {
        return Ok(CliArgs {
            pretty,
            data_dir,
            drive,
            command: Command::Help,
        });
    };

    let command = match sub {
        "status" => Command::Status,
        "analyze" | "analyse" => Command::Analyze {
            path: path_opt.or_else(|| positionals.get(1).cloned()),
            limit: limit_opt.unwrap_or(50).min(200) as u32,
        },
        "explain" => {
            let target = path_opt
                .or_else(|| positionals.get(1).cloned())
                .ok_or_else(|| Error::new("cli_args", "explain 命令需要指定路径"))?;
            Command::Explain {
                path: target,
                is_file,
            }
        }
        "insights" => Command::Insights,
        "dev-projects" => Command::DevProjects {
            limit: limit_opt.unwrap_or(50).min(200),
        },
        "growth" => Command::Growth {
            search: search_opt.unwrap_or_default(),
        },
        "residue" => Command::Residue { check_processes },
        "rules" => Command::Rules {
            search: search_opt.unwrap_or_default(),
            category: category_opt,
            limit: limit_opt.unwrap_or(100).min(500),
        },
        other => {
            return Err(Error::new("cli_args", format!("未知子命令: {other}")));
        }
    };

    Ok(CliArgs {
        pretty,
        data_dir,
        drive,
        command,
    })
}

fn normalize_drive_arg(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 1 && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return checked_scope(&format!("{trimmed}:\\"));
    }
    if trimmed.len() == 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        return checked_scope(&format!("{trimmed}\\"));
    }
    checked_scope(trimmed)
}

fn load_custom_rules_readonly(data_dir: &Path) -> Result<Vec<CustomRule>> {
    if !data_dir.join("user-rules.json").is_file() {
        return Ok(Vec::new());
    }
    Store::new(data_dir.to_path_buf()).custom_rules()
}

fn load_path_inference_setting_readonly(data_dir: &Path) -> bool {
    let path = data_dir.join("settings.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return true;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return true;
    };
    val.get("pathSoftwareInference")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

fn pick_snapshot(conn: &rusqlite::Connection, drive: Option<&str>) -> Result<Snapshot> {
    let candidates: Vec<String> = match drive {
        Some(scope) => vec![scope.to_owned()],
        None => {
            let mut scopes = vec!["C:\\".to_owned()];
            for d in service::logical_drives() {
                if !scopes.contains(&d.scope) {
                    scopes.push(d.scope);
                }
            }
            scopes
        }
    };
    for scope in &candidates {
        let mounted = service::volume_id(scope);
        if mounted.is_empty() {
            if drive.is_some() {
                return Err(Error::new(
                    "volume_changed",
                    "无法核验当前卷，请确认驱动器仍然连接",
                ));
            }
            continue;
        }
        let snaps = db::mounted_snapshots(conn, scope, &mounted)?;
        if let Some(current) = snaps
            .into_iter()
            .find(|s| s.current && s.state == "complete" && !s.volume_id.is_empty())
        {
            return Ok(current);
        }
    }
    Err(Error::new(
        "snapshot_missing",
        match drive {
            Some(scope) => format!("驱动器 {scope} 尚无当前完整快照，请先在 DirLens 中采集"),
            None => "尚无任何驱动器的完整快照，请先在 DirLens 中采集".to_owned(),
        },
    ))
}

fn bundled_sdk(dir: &Path) -> Option<PathBuf> {
    // 开发构建也使用随应用打包的资源，不向上级目录寻找其他 DLL。
    let candidate = dir
        .canonicalize()
        .ok()?
        .join("vendor/everything/Everything64.dll");
    (candidate.is_file() && candidate.canonicalize().ok()? == candidate).then_some(candidate)
}

fn resolve_adjacent_everything_dll() -> Option<PathBuf> {
    bundled_sdk(std::env::current_exe().ok()?.parent()?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusOutput {
    version: &'static str,
    readonly: bool,
    config_dir: String,
    data_dir: String,
    is_default_data_dir: bool,
    db_exists: bool,
    drives: Vec<DriveStatusEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DriveStatusEntry {
    drive: DriveInfo,
    snapshots: Vec<Snapshot>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeEntry {
    #[serde(flatten)]
    directory: Directory,
    attribute_flags: inspect::AttributeFlags,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeOutput {
    scan_status: &'static str,
    snapshot: Snapshot,
    parent_path: String,
    entries: Vec<AnalyzeEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExplainOutput {
    path: String,
    is_file: bool,
    exists_on_disk: bool,
    attribution: Attribution,
    runtime: inspect::EntryRuntimeInspect,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResidueCandidate {
    id: String,
    name: String,
    directory_count: u32,
    bytes: Option<String>,
    path_only: bool,
    running_process: bool,
    matching_service: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResidueOutput {
    snapshot_id: i64,
    baseline_snapshot_id: i64,
    catalog_incomplete: bool,
    hints_incomplete: bool,
    candidates: Vec<ResidueCandidate>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RulesOutput<'a> {
    rule_version: String,
    builtin_total: usize,
    custom_total: usize,
    matched_builtin: Vec<&'a BuiltinRuleView>,
    matched_custom: Vec<CustomRule>,
}

fn read_database<T>(
    paths: &ReadonlyStoragePaths,
    query: impl FnOnce(&rusqlite::Connection) -> Result<T>,
) -> Result<T> {
    // 快照选择、版本检查和结果必须来自同一份 WAL 读视图，不在事务中等待 SDK。
    let mut conn = db::open_readonly(&paths.data_dir.join("analysis"))?;
    let tx = conn.transaction()?;
    let value = query(&tx)?;
    tx.commit()?;
    Ok(value)
}

fn run_cli(args: CliArgs) -> Result<Option<String>> {
    match args.command {
        Command::Help => {
            print_help();
            return Ok(None);
        }
        Command::Version => {
            println!("dir-lens-cli {}", env!("CARGO_PKG_VERSION"));
            return Ok(None);
        }
        _ => {}
    }

    let storage_paths = storage::resolve_readonly_data_dir(args.data_dir)?;
    let value: serde_json::Value = match args.command {
        Command::Status => build_status_json(&storage_paths)?,
        Command::Analyze { path, limit } => read_database(&storage_paths, |conn| {
            build_analyze_json(conn, args.drive.as_deref(), path.as_deref(), limit)
        })?,
        Command::Explain { path, is_file } => {
            let catalog = Arc::new(software::collect());
            let custom = load_custom_rules_readonly(&storage_paths.data_dir)?;
            let path_inf = load_path_inference_setting_readonly(&storage_paths.data_dir);
            let rules = Rules::with_custom(catalog, custom, path_inf)?;
            serde_json::to_value(build_explain_output(&rules, &path, is_file, true)?)?
        }
        Command::Insights => {
            let catalog = software::collect();
            let inputs = read_database(&storage_paths, |conn| {
                let snap = pick_snapshot(conn, args.drive.as_deref())?;
                insights::load_snapshot_insight_inputs(conn, snap.id, &catalog)
            })?;
            service::verify_volume(&inputs.info)?;
            let sdk = resolve_adjacent_everything_dll().map(Everything::spawn);
            let status = sdk.as_ref().map(Everything::status);
            let ready = status.as_ref().is_some_and(|s| s.state == "ready");
            let dm = status
                .as_ref()
                .is_some_and(|s| s.date_modified == Some(true));
            let attrs = status.as_ref().is_some_and(|s| s.attributes == Some(true));
            let report = insights::build_storage_insights(
                inputs,
                &catalog,
                sdk.as_ref().filter(|_| ready),
                ready,
                dm,
                attrs,
                false,
            );
            if let Some(sdk_handle) = sdk {
                sdk_handle.shutdown();
            }
            serde_json::to_value(report)?
        }
        Command::DevProjects { limit } => {
            let (snap, mut projects) = read_database(&storage_paths, |conn| {
                let snap = pick_snapshot(conn, args.drive.as_deref())?;
                let projects = db::project_usage(conn, snap.id, snap.revision)?;
                Ok((snap, projects))
            })?;
            projects.truncate(limit);
            serde_json::to_value(serde_json::json!({
                "snapshotId": snap.id,
                "scope": snap.scope,
                "projects": projects,
            }))?
        }
        Command::Growth { search } => read_database(&storage_paths, |conn| {
            build_growth_json(conn, args.drive.as_deref(), &search)
        })?,
        Command::Residue { check_processes } => {
            let conn = db::open_readonly(&storage_paths.data_dir.join("analysis"))?;
            build_residue_json(&conn, args.drive.as_deref(), check_processes)?
        }
        Command::Rules {
            search,
            category,
            limit,
        } => {
            let custom = load_custom_rules_readonly(&storage_paths.data_dir)?;
            let payload = rules::explanation_rules(
                custom,
                storage_paths
                    .data_dir
                    .join("user-rules.json")
                    .to_string_lossy()
                    .into_owned(),
            )?;
            let q = search.trim().to_lowercase();
            let cat_filter = category.as_deref().map(str::to_lowercase);
            let matched_builtin: Vec<&BuiltinRuleView> = payload
                .builtin
                .iter()
                .filter(|r| {
                    if cat_filter.is_none() && q.is_empty() {
                        return true;
                    }
                    let Ok(val) = serde_json::to_value(r) else {
                        return false;
                    };
                    let matches_cat = cat_filter.as_deref().is_none_or(|c| {
                        val.get("softwareCategory")
                            .and_then(|v| v.as_str())
                            .is_some_and(|sc| sc.eq_ignore_ascii_case(c))
                    });
                    if !matches_cat {
                        return false;
                    }
                    q.is_empty() || val.to_string().to_lowercase().contains(&q)
                })
                .take(limit)
                .collect();
            let matched_custom: Vec<CustomRule> = payload
                .custom
                .iter()
                .filter(|r| {
                    q.is_empty()
                        || serde_json::to_string(r).is_ok_and(|s| s.to_lowercase().contains(&q))
                })
                .take(limit)
                .cloned()
                .collect();
            serde_json::to_value(RulesOutput {
                rule_version: payload.rule_version,
                builtin_total: payload.builtin.len(),
                custom_total: payload.custom.len(),
                matched_builtin,
                matched_custom,
            })?
        }
        Command::Help | Command::Version => unreachable!(),
    };

    let text = if args.pretty {
        serde_json::to_string_pretty(&value)?
    } else {
        serde_json::to_string(&value)?
    };
    Ok(Some(text))
}

fn build_status_json(paths: &ReadonlyStoragePaths) -> Result<serde_json::Value> {
    let drives = service::logical_drives();
    let list = |conn: Option<&rusqlite::Connection>| {
        drives
            .into_iter()
            .map(|drive| {
                let snapshots = match conn {
                    Some(c) => db::mounted_snapshots(c, &drive.scope, &drive.volume_id)?,
                    None => Vec::new(),
                };
                Ok(DriveStatusEntry { drive, snapshots })
            })
            .collect::<Result<Vec<_>>>()
    };
    let entries = if paths.db_exists {
        read_database(paths, |conn| list(Some(conn)))?
    } else {
        list(None)?
    };
    Ok(serde_json::to_value(StatusOutput {
        version: env!("CARGO_PKG_VERSION"),
        readonly: true,
        config_dir: paths.config_dir.to_string_lossy().into_owned(),
        data_dir: paths.data_dir.to_string_lossy().into_owned(),
        is_default_data_dir: paths.is_default_data_dir,
        db_exists: paths.db_exists,
        drives: entries,
    })?)
}

fn build_analyze_json(
    conn: &rusqlite::Connection,
    drive: Option<&str>,
    path: Option<&str>,
    limit: u32,
) -> Result<serde_json::Value> {
    let path = path.map(|p| p.trim().replace('/', "\\"));
    let mut target_drive = drive.map(str::to_owned);
    if let Some(p) = &path {
        let Some(Component::Prefix(prefix)) = Path::new(p).components().next() else {
            return Err(Error::new("scope", "请输入驱动器上的绝对路径"));
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return Err(Error::new(
                "scope",
                "目录分析仅支持盘符路径，不支持 UNC 路径",
            ));
        };
        let scope = format!("{}:\\", char::from(letter.to_ascii_uppercase()));
        if !valid_absolute_path(p) || drive.is_some_and(|d| !d.eq_ignore_ascii_case(&scope)) {
            return Err(Error::new("scope", "路径无效或与 --drive 指定的盘符不一致"));
        }
        target_drive = Some(scope);
    }
    let snap = pick_snapshot(conn, target_drive.as_deref())?;
    let (parent_id, parent_path) = if let Some(normalized) = path {
        let trimmed = normalized.trim_end_matches('\\');
        if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
            (None, snap.scope.clone())
        } else {
            let dir = db::find_directory(conn, snap.id, &normalized)?;
            (Some(dir.id), dir.path)
        }
    } else {
        (None, snap.scope.clone())
    };
    let page = db::page(
        conn,
        snap.id,
        snap.revision,
        View {
            parent: parent_id,
            sort: Sort::Largest,
            mode: Mode::Branch,
            ..Default::default()
        },
        None,
        limit,
    )?;
    let entries: Vec<AnalyzeEntry> = page
        .rows
        .into_iter()
        .map(|directory| {
            let attribute_flags = inspect::decode_attributes(directory.attributes);
            AnalyzeEntry {
                directory,
                attribute_flags,
            }
        })
        .collect();
    let scan_status = if page.snapshot.state == "complete"
        && page.snapshot.size_source != "none"
        && page.snapshot.missing_size_count == 0
    {
        "complete"
    } else {
        "partial"
    };
    Ok(serde_json::to_value(AnalyzeOutput {
        scan_status,
        snapshot: page.snapshot,
        parent_path,
        entries,
    })?)
}

fn build_explain_output(
    rules: &Rules,
    raw_path: &str,
    is_file: bool,
    check_processes: bool,
) -> Result<ExplainOutput> {
    let trimmed = raw_path.trim();
    if trimmed.encode_utf16().count() > 32767 || !valid_absolute_path(trimmed) {
        return Err(Error::new("scope", "请输入有效的 Windows 绝对路径"));
    }
    let normalized = trimmed.replace('/', "\\");
    let target = Path::new(&normalized);
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(target).ok();
    let exists_on_disk = meta.is_some();
    let live_attrs = meta.as_ref().map(|m| m.file_attributes());
    let attribution = if is_file {
        rules.explain_file(target, live_attrs)
    } else {
        rules.explain(target, live_attrs)
    };
    let logical_bytes = meta.as_ref().and_then(|m| i64::try_from(m.len()).ok());
    let allocated_bytes = if is_file && exists_on_disk {
        inspect::allocated_file_size(target, logical_bytes, live_attrs).map(|v| v.to_string())
    } else {
        None
    };
    let cache_dir_tag = if !is_file && exists_on_disk {
        inspect::detect_cachedir_tag(target)
    } else {
        None
    };
    let proc_check = if check_processes {
        software::running_processes_for_entry(target, &attribution)
    } else {
        software::ActiveProcessCheck::default()
    };
    let verified = !is_file
        && meta.is_some_and(|m| m.is_dir())
        && !dir_lens::storage::has_reparse_ancestor(target);
    let commands = inspect::maintenance_commands(&attribution, verified && !proc_check.incomplete);
    let msi_verified = insights::verify_selected_msi(target, is_file && exists_on_disk);
    Ok(ExplainOutput {
        path: normalized,
        is_file,
        exists_on_disk,
        attribution,
        runtime: inspect::EntryRuntimeInspect {
            attributes: inspect::decode_attributes(live_attrs),
            allocated_bytes,
            msi_verified,
            cache_dir_tag,
            active_processes: proc_check.processes,
            process_check_incomplete: proc_check.incomplete,
            commands,
        },
    })
}

fn build_growth_json(
    conn: &rusqlite::Connection,
    drive: Option<&str>,
    search: &str,
) -> Result<serde_json::Value> {
    let after = pick_snapshot(conn, drive)?;
    let snaps = db::snapshots(conn, &after.scope)?;
    let before = snaps
        .into_iter()
        .find(|s| {
            s.id < after.id
                && s.state == "complete"
                && !s.volume_id.is_empty()
                && s.volume_id == after.volume_id
        })
        .ok_or_else(|| {
            Error::new(
                "insufficient_snapshots",
                format!(
                    "驱动器 {} 同卷至少需要 2 份完整快照才能进行增长对比",
                    after.scope
                ),
            )
        })?;
    let cmp = if search.trim().is_empty() {
        growth::compare(
            conn,
            SnapshotRef {
                id: before.id,
                revision: before.revision,
            },
            SnapshotRef {
                id: after.id,
                revision: after.revision,
            },
        )?
    } else {
        growth::search_changes(
            conn,
            SnapshotRef {
                id: before.id,
                revision: before.revision,
            },
            SnapshotRef {
                id: after.id,
                revision: after.revision,
            },
            search.trim(),
        )?
    };
    Ok(serde_json::to_value(serde_json::json!({
        "before": before,
        "after": after,
        "comparison": cmp,
    }))?)
}

fn build_residue_json(
    conn: &rusqlite::Connection,
    drive: Option<&str>,
    check_processes: bool,
) -> Result<serde_json::Value> {
    let catalog = software::collect();
    build_residue_with_catalog(conn, drive, &catalog, check_processes)
}

fn build_residue_with_catalog(
    conn: &rusqlite::Connection,
    drive: Option<&str>,
    catalog: &Catalog,
    check_processes: bool,
) -> Result<serde_json::Value> {
    let tx = conn.unchecked_transaction()?;
    let conn = &tx;
    let current = pick_snapshot(conn, drive)?;
    let snaps = db::snapshots(conn, &current.scope)?;
    let baseline = snaps
        .into_iter()
        .find(|s| {
            s.id < current.id
                && s.state == "complete"
                && !s.volume_id.is_empty()
                && s.volume_id == current.volume_id
        })
        .ok_or_else(|| {
            Error::new(
                "insufficient_snapshots",
                format!(
                    "驱动器 {} 需要更早的同卷完整快照作为登记对照基准",
                    current.scope
                ),
            )
        })?;
    let mut cur_summary = db::summary(conn, current.id, true)?;
    let base_summary = db::summary(conn, baseline.id, true)?;
    tx.commit()?;
    cur_summary.catalog_incomplete = catalog.incomplete;
    for record in &catalog.records {
        if let Some((id, _)) = ownership::identity(&record.id, &record.name) {
            let versions = cur_summary.registered.entry(id).or_default();
            if let Some(version) = &record.version
                && !version.is_empty()
                && !versions.contains(version)
            {
                versions.push(version.clone());
            }
        }
    }
    let prior_registered: HashSet<String> = base_summary.snapshot_registered.into_iter().collect();
    let path_only_set: HashSet<String> = cur_summary.path_only.into_iter().collect();
    let raw_candidates: Vec<_> = if cur_summary.catalog_incomplete {
        Vec::new()
    } else {
        cur_summary
            .group_bytes
            .into_iter()
            .filter(|(id, _, _, _)| {
                prior_registered.contains(id) && !cur_summary.registered.contains_key(id)
            })
            .collect()
    };
    let candidate_ids: HashSet<String> = raw_candidates
        .iter()
        .map(|(id, _, _, _)| id.clone())
        .collect();
    let hints = if check_processes && !candidate_ids.is_empty() {
        let val = serde_json::to_value(software::residue_hints(&candidate_ids))?;
        let procs: HashSet<String> = val
            .get("processes")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let svcs: HashSet<String> = val
            .get("services")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let incomplete = val
            .get("incomplete")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        (procs, svcs, incomplete)
    } else {
        (HashSet::new(), HashSet::new(), false)
    };
    let candidates = raw_candidates
        .into_iter()
        .map(|(id, name, directory_count, bytes)| ResidueCandidate {
            running_process: hints.0.contains(&id),
            matching_service: hints.1.contains(&id),
            path_only: path_only_set.contains(&id),
            id,
            name,
            directory_count,
            bytes,
        })
        .collect();
    Ok(serde_json::to_value(ResidueOutput {
        snapshot_id: current.id,
        baseline_snapshot_id: baseline.id,
        catalog_incomplete: cur_summary.catalog_incomplete,
        hints_incomplete: hints.2,
        candidates,
    })?)
}

fn main() {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("{}", serde_json::json!({ "error": err }));
            std::process::exit(2);
        }
    };
    match run_cli(args) {
        Ok(Some(output)) => println!("{output}"),
        Ok(None) => {}
        Err(err) => {
            eprintln!("{}", serde_json::json!({ "error": err }));
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dir_lens::{model::now, software::Catalog};

    struct TempWorkDir(PathBuf);
    impl TempWorkDir {
        fn new(name: &str) -> Self {
            let work = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join(".work");
            std::fs::create_dir_all(&work).unwrap();
            let dir = work.join(format!(
                "dir-lens-cli-test-{name}-{}-{}",
                std::process::id(),
                now()
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempWorkDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_cli_flags_and_subcommands() {
        let parsed = parse_args(
            [
                "analyze",
                "--drive",
                "d",
                "--path",
                r"D:\Projects",
                "--limit",
                "25",
                "--pretty",
            ]
            .into_iter()
            .map(str::to_owned),
        )
        .unwrap();
        assert!(parsed.pretty);
        assert_eq!(parsed.drive.as_deref(), Some("D:\\"));
        assert_eq!(
            parsed.command,
            Command::Analyze {
                path: Some(r"D:\Projects".to_owned()),
                limit: 25
            }
        );

        let explain = parse_args(
            ["explain", r"C:\Users\Demo\.claude", "--file"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(
            explain.command,
            Command::Explain {
                path: r"C:\Users\Demo\.claude".to_owned(),
                is_file: true
            }
        );
    }

    #[test]
    fn cli_rejects_wrong_drives_and_never_searches_parent_sdk_directories() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for path in [r"\\中文\共享", r"D:\", "D:/目录", "relative"] {
            assert_eq!(
                build_analyze_json(&conn, Some("C:\\"), Some(path), 10)
                    .unwrap_err()
                    .code,
                "scope"
            );
        }
        let sandbox = TempWorkDir::new("cli-sdk");
        let nested = sandbox.0.join("one/two");
        let vendor = sandbox.0.join("vendor/everything");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&vendor).unwrap();
        std::fs::write(vendor.join("Everything64.dll"), b"test only").unwrap();
        assert!(bundled_sdk(&nested).is_none());
        assert!(bundled_sdk(&sandbox.0).is_some());
    }

    #[test]
    fn readonly_storage_and_cli_queries_never_write_and_return_valid_json() {
        let sandbox = TempWorkDir::new("cli-readonly");
        let st = storage::initialize(sandbox.0.clone(), &[], true, true).unwrap();
        let svc =
            service::Service::with_storage(st, sandbox.0.join("missing.dll"), true, None).unwrap();
        let job1 = svc.start("C:\\").unwrap();
        while svc.job(job1).unwrap().finished.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let job2 = svc.start("C:\\").unwrap();
        while svc.job(job2).unwrap().finished.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        svc.db
            .write_task(|wconn| {
                assert_eq!(pick_snapshot(wconn, Some("C:\\")).unwrap_err().code, "snapshot_missing");
                let mounted = service::volume_id("C:\\");
                assert!(!mounted.is_empty());
                wconn.execute("UPDATE snapshot SET volume_id=?1", [&mounted])?;
                wconn.execute("INSERT INTO snapshot(scope,source,started,state,size_indexed,attributes_indexed,current,volume_id)
                    VALUES ('C:\\','old',0,'complete',0,0,1,'disconnected-A')", [])?;
                // 两份合成快照都使用实际发布的文件，避免空的旧表让残留测试失去覆盖。
                let home=Path::new(wconn.path().unwrap()).parent().unwrap();
                let mut query=wconn.prepare("SELECT name FROM snapshot_file WHERE ready=1")?;
                let files=query.query_map([],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                assert_eq!(files.len(),2);
                for name in files {
                    let part=rusqlite::Connection::open_with_flags(home.join(name),rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                    part.execute_batch("BEGIN;
                        INSERT INTO explanation(snapshot,value)
                            SELECT d.snapshot,json_set(e.value,'$.summary','Demo Installed App')
                            FROM directory d JOIN explanation e ON e.id=d.attribution ORDER BY d.id LIMIT 1;
                        UPDATE directory SET attribution=last_insert_rowid() WHERE id=(SELECT min(id) FROM directory);
                        INSERT INTO evidence_candidate(snapshot,evidence,software,name)
                            SELECT snapshot,attribution,'uninstall:test-demo','Demo Installed App' FROM directory ORDER BY id LIMIT 1;
                        COMMIT;")?;
                }
                Ok(())
            })
            .unwrap();
        drop(svc);

        let ro = storage::resolve_readonly_data_dir(Some(sandbox.0.clone())).unwrap();
        assert!(ro.db_exists);
        let conn = db::open_readonly(&ro.data_dir.join("analysis")).unwrap();

        let analyze_json = build_analyze_json(&conn, Some("C:\\"), None, 10).unwrap();
        assert!(!analyze_json["entries"].as_array().unwrap().is_empty());
        assert_eq!(
            analyze_json["snapshot"]["volumeId"],
            service::volume_id("C:\\")
        );
        assert_eq!(
            build_analyze_json(&conn, None, Some("c:/"), 10).unwrap()["parentPath"],
            "C:\\"
        );
        read_database(&ro, |reader| {
            let before = pick_snapshot(reader, Some("C:\\"))?;
            let writer =
                rusqlite::Connection::open(ro.data_dir.join("analysis/inventory.sqlite3"))?;
            writer.execute(
                "UPDATE snapshot SET revision=revision+1 WHERE id=?1",
                [before.id],
            )?;
            assert_eq!(db::snapshot(reader, before.id)?.revision, before.revision);
            Ok(())
        })
        .unwrap();

        let growth_json = build_growth_json(&conn, Some("C:\\"), "").unwrap();
        assert!(growth_json["comparison"].is_object());

        let mut catalog = Catalog::default();
        catalog
            .roots
            .insert("UserProfile".into(), PathBuf::from(r"C:\Users\Demo"));
        let rules = Rules::with_custom(Arc::new(catalog), Vec::new(), true).unwrap();
        let explained = build_explain_output(
            &rules,
            r"C:\Users\Demo\.local\share\claude\versions",
            false,
            false,
        )
        .unwrap();
        assert_eq!(explained.attribution.candidates[0].name, "Claude Code");

        // Verify residue filters out currently-registered apps and stops when catalog is incomplete.
        let installed_rec = dir_lens::software::SoftwareRecord {
            id: "uninstall:test-demo".into(),
            name: "Demo Installed App".into(),
            publisher: None,
            version: Some("1.0".into()),
            sources: vec!["uninstall".into()],
            installation: None,
            location: None,
        };

        // With matching record in catalog: no false residue candidate
        let mut present_catalog = Catalog::default();
        present_catalog.records.push(installed_rec);
        let no_residue =
            build_residue_with_catalog(&conn, Some("C:\\"), &present_catalog, false).unwrap();
        assert!(no_residue["candidates"].as_array().unwrap().is_empty());

        // With empty complete catalog: now reported as residue
        let missing_catalog = Catalog::default();
        let has_residue =
            build_residue_with_catalog(&conn, Some("C:\\"), &missing_catalog, false).unwrap();
        assert_eq!(has_residue["candidates"].as_array().unwrap().len(), 1);

        // With incomplete catalog: residue inference suspended
        let incomplete_catalog = Catalog {
            incomplete: true,
            ..Default::default()
        };
        let suspended =
            build_residue_with_catalog(&conn, Some("C:\\"), &incomplete_catalog, false).unwrap();
        assert_eq!(suspended["catalogIncomplete"], true);
        assert!(suspended["candidates"].as_array().unwrap().is_empty());
    }
}
