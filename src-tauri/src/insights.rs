use crate::{
    db::{self, InsightCandidateMeta},
    everything::Everything,
    inspect::{self, AttributeFlags, MaintenanceCommand},
    model::*,
    software::Catalog,
    storage,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const MSI_OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
// Windows Installer Database Root Storage CLSID {000C1084-0000-0000-C000-000000000046}
const MSI_ROOT_CLSID: [u8; 16] = [
    0x84, 0x10, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const DAY_MS: i64 = 86_400_000;
const INSTALLER_MIN_AGE_DAYS: u32 = 14;
const OLD_DOWNLOAD_MIN_AGE_DAYS: u32 = 90;
const INSTALLER_MAX_CANDIDATES: usize = 128;
const DOWNLOADS_SCAN_MAX: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Complete,
    Partial,
    Skipped,
    Failed,
}

impl CheckStatus {
    fn available(self) -> bool {
        matches!(self, Self::Complete | Self::Partial)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightEntry {
    pub node_id: Option<i64>,
    pub path: String,
    pub name: String,
    pub bytes: Option<String>,
    pub size_state: String,
    pub modified: Option<i64>,
    pub attributes: AttributeFlags,
    pub reason: String,
    pub precondition: Option<String>,
    pub deletability: Deletability,
    pub risk_level: RiskLevel,
    pub commands: Vec<MaintenanceCommand>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegretTier {
    pub id: &'static str,
    pub rank: u8,
    pub title: &'static str,
    pub description: &'static str,
    pub item_count: u32,
    pub known_bytes: Option<String>,
    pub missing_size_count: u32,
    pub items: Vec<InsightEntry>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotspotCard {
    pub id: String,
    pub title: String,
    pub category: &'static str,
    pub path: String,
    pub node_id: Option<i64>,
    pub bytes: Option<String>,
    pub size_state: String,
    pub note: String,
    pub attributes: AttributeFlags,
    pub commands: Vec<MaintenanceCommand>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldInstallerItem {
    pub path: String,
    pub name: String,
    pub bytes: String,
    pub modified: Option<i64>,
    pub age_days: u32,
    pub msi_verified: bool,
    pub attributes: AttributeFlags,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldInstallerReport {
    pub status: CheckStatus,
    pub downloads_path: Option<String>,
    pub min_age_days: u32,
    pub excluded_exe_note: &'static str,
    pub truncated: bool,
    pub total_bytes: String,
    pub items: Vec<OldInstallerItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldDownloadItem {
    pub path: String,
    pub name: String,
    pub bytes: String,
    pub modified: Option<i64>,
    pub age_days: u32,
    pub attributes: AttributeFlags,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldDownloadsReport {
    pub status: CheckStatus,
    pub downloads_path: Option<String>,
    pub min_age_days: u32,
    pub file_count: u32,
    pub known_bytes: String,
    pub local_bytes: Option<String>,
    pub cloud_placeholder_count: u32,
    pub truncated: bool,
    pub items: Vec<OldDownloadItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInsights {
    pub snapshot_id: i64,
    pub scope: String,
    pub generated_at: u64,
    pub size_basis: String,
    pub warnings: Vec<String>,
    pub regret_tiers: Vec<RegretTier>,
    pub hotspots: Vec<HotspotCard>,
    pub old_installers: OldInstallerReport,
    pub old_downloads: OldDownloadsReport,
}

fn age_days_from_ms(arrival_ms: i64, now_ms: i64) -> Option<u32> {
    if now_ms < arrival_ms {
        return Some(0);
    }
    u32::try_from((now_ms - arrival_ms) / DAY_MS).ok()
}

fn is_direct_child(path: &Path, parent: &Path) -> bool {
    path.parent().is_some_and(|p| {
        p.to_string_lossy()
            .eq_ignore_ascii_case(&parent.to_string_lossy())
    })
}

// OLE 仅用于用户指定的单个文件。下载目录汇总只读取 Everything 已索引的字段。
pub fn verify_selected_msi(path: &Path, selected_file: bool) -> Option<bool> {
    if !selected_file || !path.extension()?.eq_ignore_ascii_case("msi") {
        return None;
    }
    Some(has_msi_ole_header(path))
}

fn has_msi_ole_header(path: &Path) -> bool {
    if storage::has_reparse_ancestor(path) {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let len = meta.len();
    if !meta.is_file() || len < 1024 {
        return false;
    }
    use std::os::windows::fs::MetadataExt;
    let attrs = meta.file_attributes();
    let flags = inspect::decode_attributes(Some(attrs));
    if flags.offline || flags.reparse_point || flags.cloud_placeholder || flags.cloud_partial {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 512];
    if file.read_exact(&mut header).is_err() || header[0..8] != MSI_OLE_MAGIC {
        return false;
    }
    let sector_shift = u16::from_le_bytes([header[30], header[31]]);
    let sector_size: u64 = match sector_shift {
        9 => 512,
        12 => 4096,
        _ => return false,
    };
    let first_dir_sector = u32::from_le_bytes([header[48], header[49], header[50], header[51]]);
    let Some(dir_offset) = (u64::from(first_dir_sector) + 1).checked_mul(sector_size) else {
        return false;
    };
    if dir_offset > 64 * 1024 * 1024 || dir_offset + 128 > len {
        return false;
    }
    if file.seek(SeekFrom::Start(dir_offset)).is_err() {
        return false;
    }
    let mut root_entry = [0u8; 128];
    if file.read_exact(&mut root_entry).is_err() {
        return false;
    }
    // Directory Entry ObjectType == 5 (STGTY_ROOT) and CLSID matches MSI Database CLSID.
    root_entry[66] == 5 && root_entry[80..96] == MSI_ROOT_CLSID
}

pub fn analyze_old_installers(
    downloads_dir: &Path,
    rows: &[NativeRow],
    total_reported: u32,
    now_ms: i64,
) -> OldInstallerReport {
    let cutoff_ms = now_ms - i64::from(INSTALLER_MIN_AGE_DAYS) * DAY_MS;
    let mut candidates: Vec<(&NativeRow, u32)> = Vec::new();
    let mut incomplete = false;
    for row in rows {
        let Some(file_name) = row.path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.')
            || file_name.len() <= 4
            || !file_name.to_ascii_lowercase().ends_with(".msi")
            || !is_direct_child(&row.path, downloads_dir)
        {
            continue;
        }
        let flags = inspect::decode_attributes(row.attributes);
        if flags.reparse_point || flags.cloud_placeholder {
            continue;
        }
        let (Some(bytes), Some(arrival_ms)) = (row.bytes, row.modified) else {
            incomplete = true;
            continue;
        };
        if bytes < 512 {
            continue;
        }
        if arrival_ms > cutoff_ms {
            continue;
        }
        let age_days = age_days_from_ms(arrival_ms, now_ms).unwrap_or(INSTALLER_MIN_AGE_DAYS);
        candidates.push((row, age_days));
    }
    candidates.sort_by_key(|(row, _)| std::cmp::Reverse(row.bytes.unwrap_or(0)));
    let truncated =
        total_reported as usize > rows.len() || candidates.len() > INSTALLER_MAX_CANDIDATES;
    let mut items = Vec::new();
    let mut total_bytes: u128 = 0;
    for (row, age_days) in candidates.into_iter().take(INSTALLER_MAX_CANDIDATES) {
        let size = row.bytes.unwrap_or(0) as u128;
        total_bytes += size;
        items.push(OldInstallerItem {
            path: row.path.to_string_lossy().into_owned(),
            name: row
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            bytes: size.to_string(),
            modified: row.modified,
            age_days,
            msi_verified: false,
            attributes: inspect::decode_attributes(row.attributes),
        });
    }
    OldInstallerReport {
        status: if incomplete || truncated {
            CheckStatus::Partial
        } else {
            CheckStatus::Complete
        },
        downloads_path: Some(downloads_dir.to_string_lossy().into_owned()),
        min_age_days: INSTALLER_MIN_AGE_DAYS,
        excluded_exe_note: "已刻意排除 .exe 文件：下载目录常包含绿色便携软件的唯一副本，不能仅凭扩展名判定为可删安装包。",
        truncated,
        total_bytes: total_bytes.to_string(),
        items,
    }
}

fn downloads_dir_prefix(downloads_dir: &Path) -> String {
    let mut prefix = downloads_dir
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    if !prefix.ends_with('\\') {
        prefix.push('\\');
    }
    prefix
}

pub fn analyze_old_downloads(
    downloads_dir: &Path,
    rows: &[NativeRow],
    total_reported: u32,
    now_ms: i64,
) -> OldDownloadsReport {
    analyze_old_downloads_with_paths(downloads_dir, rows, total_reported, now_ms).0
}

fn analyze_old_downloads_with_paths(
    downloads_dir: &Path,
    rows: &[NativeRow],
    total_reported: u32,
    now_ms: i64,
) -> (OldDownloadsReport, HashSet<String>) {
    let dl_prefix = downloads_dir_prefix(downloads_dir);
    let cutoff_ms = now_ms - i64::from(OLD_DOWNLOAD_MIN_AGE_DAYS) * DAY_MS;
    let mut matched: Vec<(&NativeRow, u32, AttributeFlags)> = Vec::new();
    let mut matched_paths = HashSet::new();
    let mut known_bytes: u128 = 0;
    let mut local_bytes = Some(0u128);
    let mut incomplete = false;
    let mut cloud_placeholder_count: u32 = 0;

    for row in rows {
        let row_norm = row.path.to_string_lossy().replace('/', "\\").to_lowercase();
        if !row_norm.starts_with(&dl_prefix) {
            continue;
        }
        let Some(file_name) = row.path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') || file_name.to_ascii_lowercase().ends_with(".exe") {
            continue;
        }
        let flags = inspect::decode_attributes(row.attributes);
        if flags.reparse_point && !flags.cloud_placeholder && !flags.cloud_partial {
            continue;
        }
        let Some(modified) = row.modified else {
            incomplete = true;
            continue;
        };
        if modified > cutoff_ms {
            continue;
        }
        let Some(size) = row.bytes.and_then(|v| u64::try_from(v).ok()) else {
            incomplete = true;
            continue;
        };
        matched_paths.insert(row_norm);
        known_bytes += u128::from(size);
        if flags.cloud_placeholder {
            cloud_placeholder_count += 1;
        } else if flags.raw.is_none()
            || flags.cloud_partial
            || flags.compressed
            || flags.sparse
            || flags.offline
        {
            // 不为统计逐个打开文件补查物理占用。索引不足时整项估算保留未知。
            local_bytes = None;
        } else if let Some(bytes) = &mut local_bytes {
            *bytes += u128::from(size);
        }
        let age_days = age_days_from_ms(modified, now_ms).unwrap_or(OLD_DOWNLOAD_MIN_AGE_DAYS);
        matched.push((row, age_days, flags));
    }
    matched.sort_by_key(|(row, _, _)| std::cmp::Reverse(row.bytes.unwrap_or(0)));
    let file_count = matched.len() as u32;
    let items = matched
        .into_iter()
        .take(30)
        .map(|(row, age_days, flags)| OldDownloadItem {
            path: row.path.to_string_lossy().into_owned(),
            name: row
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            bytes: row.bytes.unwrap_or(0).to_string(),
            modified: row.modified,
            age_days,
            attributes: flags,
        })
        .collect();

    (
        OldDownloadsReport {
            status: if incomplete || total_reported as usize > rows.len() {
                CheckStatus::Partial
            } else {
                CheckStatus::Complete
            },
            downloads_path: Some(downloads_dir.to_string_lossy().into_owned()),
            min_age_days: OLD_DOWNLOAD_MIN_AGE_DAYS,
            file_count,
            known_bytes: known_bytes.to_string(),
            local_bytes: local_bytes.map(|n| n.to_string()),
            cloud_placeholder_count,
            truncated: total_reported as usize > rows.len(),
            items,
        },
        matched_paths,
    )
}

fn build_hotspot_specs(
    scope: &str,
    roots: &BTreeMap<String, PathBuf>,
) -> Vec<(&'static str, &'static str, &'static str, PathBuf)> {
    let mut specs = Vec::new();
    let drive_root = PathBuf::from(scope);
    specs.push((
        "windows-old",
        "Windows.old 旧系统备份",
        "系统升级残留",
        drive_root.join("Windows.old"),
    ));
    let mut push_joined = |id: &'static str,
                           title: &'static str,
                           category: &'static str,
                           root: &str,
                           rel: &[&str]| {
        if let Some(base) = roots.get(root) {
            let mut path = base.clone();
            for part in rel {
                path.push(part);
            }
            if in_scope(scope, &path) {
                specs.push((id, title, category, path));
            }
        }
    };
    push_joined(
        "temp-local",
        "用户临时目录 (Temp)",
        "临时与日志",
        "LocalAppData",
        &["Temp"],
    );
    push_joined(
        "nvidia-dxcache",
        "NVIDIA DirectX 着色器缓存",
        "图形着色器",
        "LocalAppData",
        &["NVIDIA", "DXCache"],
    );
    push_joined(
        "amd-dxcache",
        "AMD DirectX 着色器缓存",
        "图形着色器",
        "LocalAppData",
        &["AMD", "DxCache"],
    );
    push_joined(
        "intel-shadercache",
        "Intel 着色器缓存",
        "图形着色器",
        "LocalAppData",
        &["Intel", "ShaderCache"],
    );
    push_joined(
        "d3d-cache",
        "Windows D3D 着色器缓存",
        "图形着色器",
        "LocalAppData",
        &["D3DSCache"],
    );
    push_joined(
        "npm-cache",
        "npm 包缓存",
        "包管理器",
        "LocalAppData",
        &["npm-cache"],
    );
    push_joined(
        "pnpm-store",
        "pnpm 内容寻址存储",
        "包管理器",
        "LocalAppData",
        &["pnpm", "store"],
    );
    push_joined(
        "pip-cache",
        "pip 下载缓存",
        "包管理器",
        "LocalAppData",
        &["pip", "Cache"],
    );
    push_joined(
        "uv-cache",
        "uv 依赖缓存",
        "包管理器",
        "LocalAppData",
        &["uv", "cache"],
    );
    push_joined(
        "gradle-caches",
        "Gradle 构建与依赖缓存",
        "包管理器",
        "UserProfile",
        &[".gradle", "caches"],
    );
    push_joined(
        "cargo-registry",
        "Cargo 注册表缓存",
        "包管理器",
        "UserProfile",
        &[".cargo", "registry"],
    );
    push_joined(
        "nuget-packages",
        "NuGet 全局包缓存",
        "包管理器",
        "UserProfile",
        &[".nuget", "packages"],
    );
    push_joined(
        "jetbrains-local",
        "JetBrains 本地索引与缓存",
        "开发工具",
        "LocalAppData",
        &["JetBrains"],
    );
    push_joined(
        "docker-wsl",
        "Docker WSL 虚拟磁盘",
        "容器与虚拟化",
        "LocalAppData",
        &["Docker", "wsl"],
    );
    push_joined(
        "podman-containers",
        "Podman 容器存储",
        "容器与虚拟化",
        "UserProfile",
        &[".local", "share", "containers"],
    );
    push_joined(
        "wsl-local",
        "WSL 本地虚拟磁盘",
        "容器与虚拟化",
        "LocalAppData",
        &["wsl"],
    );
    push_joined(
        "ollama-models",
        "Ollama 本地模型库",
        "AI 模型与运行库",
        "UserProfile",
        &[".ollama", "models"],
    );
    push_joined(
        "hf-hub",
        "Hugging Face Hub 模型缓存",
        "AI 模型与运行库",
        "UserProfile",
        &[".cache", "huggingface", "hub"],
    );
    push_joined(
        "modelscope-hub",
        "ModelScope 魔搭模型库",
        "AI 模型与运行库",
        "UserProfile",
        &[".cache", "modelscope", "hub"],
    );
    push_joined(
        "torch-checkpoints",
        "PyTorch 模型权重缓存",
        "AI 模型与运行库",
        "UserProfile",
        &[".cache", "torch", "hub", "checkpoints"],
    );
    push_joined(
        "claude-versions",
        "Claude Code 多版本残留",
        "AI 工具",
        "UserProfile",
        &[".local", "share", "claude", "versions"],
    );
    push_joined(
        "codex-standalone",
        "Codex 独立版本包",
        "AI 工具",
        "UserProfile",
        &[".codex", "packages", "standalone"],
    );
    specs
}

pub struct SnapshotInsightInputs {
    pub snapshot_id: i64,
    pub info: Snapshot,
    pub tier1_meta: Vec<InsightCandidateMeta>,
    pub tier2_meta: Vec<InsightCandidateMeta>,
    pub loaded_dirs: HashMap<i64, Directory>,
    pub hotspot_specs: Vec<(&'static str, &'static str, &'static str, PathBuf)>,
    pub matched_dirs: HashMap<String, Directory>,
}

pub fn load_snapshot_insight_inputs(
    conn: &rusqlite::Connection,
    snapshot_id: i64,
    catalog: &Catalog,
) -> Result<SnapshotInsightInputs> {
    let (info, candidates) = db::insight_candidates_meta(conn, snapshot_id)?;

    let mut tier1_meta: Vec<InsightCandidateMeta> = Vec::new();
    let mut tier2_meta: Vec<InsightCandidateMeta> = Vec::new();
    for item in candidates {
        if item.low_risk_cache {
            tier1_meta.push(item);
        } else {
            tier2_meta.push(item);
        }
    }
    let sort_meta = |list: &mut Vec<InsightCandidateMeta>| {
        // 总数和字节仍覆盖全部候选，只有展示的 25 条需要有序。
        let compare = |a: &InsightCandidateMeta, b: &InsightCandidateMeta| {
            b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path))
        };
        if list.len() > 25 {
            list.select_nth_unstable_by(25, compare);
        }
        let shown = list.len().min(25);
        list[..shown].sort_unstable_by(compare);
    };
    sort_meta(&mut tier1_meta);
    sort_meta(&mut tier2_meta);

    let top_ids: Vec<i64> = tier1_meta
        .iter()
        .take(25)
        .chain(tier2_meta.iter().take(25))
        .map(|m| m.id)
        .collect();
    let loaded_dirs: HashMap<i64, Directory> = db::directories_by_ids(conn, snapshot_id, &top_ids)?
        .into_iter()
        .map(|d| (d.id, d))
        .collect();

    let hotspot_specs = build_hotspot_specs(&info.scope, &catalog.roots);
    let search_keys: Vec<String> = hotspot_specs
        .iter()
        .map(|(_, _, _, p)| p.to_string_lossy().to_lowercase())
        .collect();
    let matched_dirs: HashMap<String, Directory> =
        db::find_directories_by_searches(conn, snapshot_id, &search_keys)?
            .into_iter()
            .map(|d| (d.path.to_lowercase(), d))
            .collect();

    Ok(SnapshotInsightInputs {
        snapshot_id,
        info,
        tier1_meta,
        tier2_meta,
        loaded_dirs,
        hotspot_specs,
        matched_dirs,
    })
}

pub fn build_storage_insights(
    inputs: SnapshotInsightInputs,
    catalog: &Catalog,
    sdk: Option<&Everything>,
    sdk_ready: bool,
    date_modified_indexed: bool,
    attributes_indexed: bool,
    fixture: bool,
) -> StorageInsights {
    let SnapshotInsightInputs {
        snapshot_id,
        info,
        tier1_meta,
        tier2_meta,
        loaded_dirs,
        hotspot_specs,
        matched_dirs,
    } = inputs;
    let now_ms = i64::try_from(now()).unwrap_or(i64::MAX);
    let mut warnings = Vec::new();
    if info.size_source == "none" {
        warnings
            .push("当前快照尚未包含目录大小（可点击「补算目录大小」汇总文件索引）。".to_owned());
    }
    if info.missing_size_count > 0 {
        warnings.push(format!(
            "有 {} 个目录缺少完整大小统计，占用汇总仅为已索引下限。",
            info.missing_size_count
        ));
    }

    let build_tier_stats =
        |list: &[InsightCandidateMeta]| -> (u32, Option<String>, u32, Vec<InsightEntry>) {
            let count = list.len() as u32;
            let mut sum: u128 = 0;
            let mut missing = 0u32;
            for m in list {
                match m.bytes {
                    Some(b) => sum += u128::from(b),
                    None => missing += 1,
                }
            }
            let known_bytes = (count == 0 || missing < count).then(|| sum.to_string());
            let items = list
                .iter()
                .take(25)
                .filter_map(|m| loaded_dirs.get(&m.id))
                .map(|dir| InsightEntry {
                    node_id: Some(dir.id),
                    path: dir.path.clone(),
                    name: dir.name.clone(),
                    bytes: dir.bytes.clone(),
                    size_state: dir.size_state.to_owned(),
                    modified: dir.modified,
                    attributes: inspect::decode_attributes(dir.attributes),
                    reason: dir.attribution.classification.summary.clone(),
                    precondition: dir.attribution.classification.precondition.clone(),
                    deletability: dir.attribution.classification.deletability,
                    risk_level: dir.attribution.classification.risk_level,
                    commands: inspect::maintenance_commands(&dir.attribution, false),
                })
                .collect();
            (count, known_bytes, missing, items)
        };

    let (t1_count, t1_bytes, t1_missing, t1_items) = build_tier_stats(&tier1_meta);
    let (t2_count, t2_bytes, t2_missing, t2_items) = build_tier_stats(&tier2_meta);

    // 2. Downloads-based checks (Old .msi >= 14d & Old Downloads >= 90d)
    let downloads_in_scope = catalog
        .roots
        .get("Downloads")
        .filter(|dir| in_scope(&info.scope, dir))
        .cloned();

    let (old_installers, old_downloads, old_dl_matched_paths) = if fixture {
        let dl = PathBuf::from(format!("{}Users\\Demo\\Downloads", info.scope));
        let msi_rows = vec![NativeRow {
            path: dl.join("example-sdk-setup.msi"),
            bytes: Some(128 * 1024 * 1024),
            attributes: Some(0x20),
            modified: Some(now_ms - 25 * DAY_MS),
        }];
        let dl_rows = vec![
            NativeRow {
                path: dl.join("ubuntu-24.04-desktop.iso"),
                bytes: Some(5 * 1024 * 1024 * 1024),
                attributes: Some(0x20),
                modified: Some(now_ms - 120 * DAY_MS),
            },
            NativeRow {
                path: dl.join("OneDrive-Synced-Archive.zip"),
                bytes: Some(2 * 1024 * 1024 * 1024),
                attributes: Some(inspect::ATTR_RECALL_ON_OPEN),
                modified: Some(now_ms - 140 * DAY_MS),
            },
        ];
        let (dl_rep, matched_set) = analyze_old_downloads_with_paths(&dl, &dl_rows, 2, now_ms);
        (
            analyze_old_installers(&dl, &msi_rows, 1, now_ms),
            dl_rep,
            matched_set,
        )
    } else {
        let (mut installers, mut downloads) = empty_downloads_reports(downloads_in_scope.clone());
        let mut paths = HashSet::new();
        if let Some(dir) = downloads_in_scope {
            if !info.current {
                warnings.push("历史快照不包含实时下载目录检查。".to_owned());
            } else if !date_modified_indexed && sdk_ready {
                warnings.push("Everything 未开启「修改日期」索引，已跳过两项下载检查。".to_owned());
            } else if let Some(sdk) = sdk.filter(|_| sdk_ready) {
                match sdk.query_direct_files_ext(&dir, "msi", 512, true, attributes_indexed) {
                    Ok(batch) => {
                        installers = analyze_old_installers(&dir, &batch.rows, batch.total, now_ms)
                    }
                    Err(err) => {
                        installers.status = CheckStatus::Failed;
                        warnings.push(format!("安装包候选检索失败，{}", err.detail));
                    }
                }
                match sdk.query_subtree_files(
                    &dir,
                    None,
                    DOWNLOADS_SCAN_MAX,
                    true,
                    attributes_indexed,
                ) {
                    Ok(batch) => {
                        (downloads, paths) =
                            analyze_old_downloads_with_paths(&dir, &batch.rows, batch.total, now_ms)
                    }
                    Err(err) => {
                        downloads.status = CheckStatus::Failed;
                        warnings.push(format!("历史下载检索失败，{}", err.detail));
                    }
                }
            } else {
                warnings.push("Everything 未就绪，已跳过下载目录检查。".to_owned());
            }
        } else {
            warnings.push("此卷没有已知的下载目录，已跳过下载检查。".to_owned());
        }
        (installers, downloads, paths)
    };
    if old_downloads.status == CheckStatus::Partial || old_installers.status == CheckStatus::Partial
    {
        warnings.push("下载检查达到索引查询上限或部分条目缺少字段，仅汇总已知项。".to_owned());
    }
    if old_downloads.local_bytes.is_none() && old_downloads.status.available() {
        warnings.push("索引属性不足或包含特殊文件，本地占用无法估算。".to_owned());
    }
    let downloads_available = old_downloads.status.available() || old_installers.status.available();

    // Tier 3: Old Installers + Old Downloads deduplicated union summary
    let mut tier3_items: Vec<InsightEntry> = Vec::new();
    for msi in old_installers.items.iter().take(15) {
        tier3_items.push(InsightEntry {
            node_id: None,
            path: msi.path.clone(),
            name: msi.name.clone(),
            bytes: Some(msi.bytes.clone()),
            size_state: "indexed".to_owned(),
            modified: msi.modified,
            attributes: msi.attributes.clone(),
            reason: format!(
                "Everything 索引中的 .msi 候选，{} 天未修改，未核验文件头。",
                msi.age_days
            ),
            precondition: Some("先确认安装来源、用途和恢复需求。".to_owned()),
            deletability: Deletability::Unknown,
            risk_level: RiskLevel::Medium,
            commands: Vec::new(),
        });
    }
    for dl in old_downloads.items.iter().take(15) {
        if tier3_items
            .iter()
            .any(|existing| existing.path.eq_ignore_ascii_case(&dl.path))
        {
            continue;
        }
        tier3_items.push(InsightEntry {
            node_id: None,
            path: dl.path.clone(),
            name: dl.name.clone(),
            bytes: Some(dl.bytes.clone()),
            size_state: "indexed".to_owned(),
            modified: dl.modified,
            attributes: dl.attributes.clone(),
            precondition: Some("需人工确认文件用途和备份情况。".to_owned()),
            reason: if dl.attributes.cloud_placeholder {
                format!("{} 天未修改的云占位项，本地分配量未核实。", dl.age_days)
            } else {
                format!("{} 天未修改的历史下载文件。", dl.age_days)
            },
            deletability: Deletability::Unknown,
            risk_level: RiskLevel::Medium,
            commands: Vec::new(),
        });
    }
    let mut tier3_item_count = old_downloads.file_count;
    let mut tier3_total_bytes = old_downloads.known_bytes.parse::<u128>().unwrap_or(0);
    for msi in &old_installers.items {
        let norm = msi.path.replace('/', "\\").to_lowercase();
        if !old_dl_matched_paths.contains(&norm) {
            tier3_item_count = tier3_item_count.saturating_add(1);
            tier3_total_bytes += msi.bytes.parse::<u128>().unwrap_or(0);
        }
    }

    // 3. Hotspots & Tier 4 Silent Hogs
    let mut hotspots = Vec::new();
    let mut tier4_items = Vec::new();
    let mut tier4_sum: u128 = 0;
    let mut tier4_missing = 0u32;

    for (id, title, category, path_buf) in hotspot_specs {
        let key = path_buf.to_string_lossy().to_lowercase();
        let Some(dir) = matched_dirs.get(&key) else {
            continue;
        };
        let attrs = inspect::decode_attributes(dir.attributes);
        let cmds = inspect::maintenance_commands(&dir.attribution, false);
        let is_silent_hog = matches!(
            id,
            "windows-old"
                | "docker-wsl"
                | "podman-containers"
                | "wsl-local"
                | "ollama-models"
                | "hf-hub"
                | "modelscope-hub"
                | "torch-checkpoints"
        );
        if is_silent_hog {
            match dir
                .bytes
                .as_deref()
                .filter(|_| dir.size_state != "partial")
                .and_then(|s| s.parse::<u128>().ok())
            {
                Some(b) => tier4_sum += b,
                None => tier4_missing += 1,
            }
            tier4_items.push(InsightEntry {
                node_id: Some(dir.id),
                path: dir.path.clone(),
                name: title.to_owned(),
                bytes: dir.bytes.clone(),
                size_state: dir.size_state.to_owned(),
                modified: dir.modified,
                attributes: attrs.clone(),
                reason: dir.attribution.classification.summary.clone(),
                precondition: dir.attribution.classification.precondition.clone(),
                deletability: dir.attribution.classification.deletability,
                risk_level: dir.attribution.classification.risk_level,
                commands: cmds.clone(),
            });
        }
        hotspots.push(HotspotCard {
            id: id.to_owned(),
            title: title.to_owned(),
            category,
            path: dir.path.clone(),
            node_id: Some(dir.id),
            bytes: dir.bytes.clone(),
            size_state: dir.size_state.to_owned(),
            note: dir.attribution.classification.summary.clone(),
            attributes: attrs,
            commands: cmds,
        });
    }

    // Add Downloads summary hotspot cards when scanned cleanly
    if old_downloads.status.available()
        && let Some(dl_path) = &old_downloads.downloads_path
    {
        hotspots.insert(
            0,
            HotspotCard {
                id: "old-downloads-90d".to_owned(),
                title: "90 天以上未修改下载项".to_owned(),
                category: "历史下载",
                path: dl_path.clone(),
                node_id: None,
                bytes: Some(old_downloads.known_bytes.clone()),
                size_state: if old_downloads.status == CheckStatus::Partial {
                    "partial"
                } else {
                    "indexed"
                }
                .to_owned(),
                note: format!(
                    "{} 项的索引逻辑大小，含 {} 项云占位。",
                    old_downloads.file_count, old_downloads.cloud_placeholder_count
                ),
                attributes: AttributeFlags::default(),
                commands: Vec::new(),
            },
        );
    }
    if old_installers.status.available()
        && let Some(dl_path) = &old_installers.downloads_path
    {
        hotspots.insert(
            0,
            HotspotCard {
                id: "old-msi-14d".to_owned(),
                title: "14 天以上 .msi 候选".to_owned(),
                category: "安装包体检",
                path: dl_path.clone(),
                node_id: None,
                bytes: Some(old_installers.total_bytes.clone()),
                size_state: if old_installers.status == CheckStatus::Partial {
                    "partial"
                } else {
                    "indexed"
                }
                .to_owned(),
                note: format!(
                    "按索引扩展名匹配 {} 项，未读取文件头。",
                    old_installers.items.len()
                ),
                attributes: AttributeFlags::default(),
                commands: Vec::new(),
            },
        );
    }

    let t4_count = tier4_items.len() as u32;
    let regret_tiers = vec![
        RegretTier {
            id: "tier1_offline_rebuildable",
            rank: 1,
            title: "第 1 级 · 低风险本地缓存",
            description: "已明确识别的浏览器代码与 GPU 缓存。退出相关进程后按条目中的条件核对。",
            item_count: t1_count,
            known_bytes: t1_bytes,
            missing_size_count: t1_missing,
            items: t1_items,
        },
        RegretTier {
            id: "tier2_redownload_or_recompile",
            rank: 2,
            title: "第 2 级 · 需核对条件的目录",
            description: "日志和转储删除后无法恢复。缓存、依赖或构建产物可能需要重新下载或编译，请先核对用途和维护条件。",
            item_count: t2_count,
            known_bytes: t2_bytes,
            missing_size_count: t2_missing,
            items: t2_items,
        },
        RegretTier {
            id: "tier3_old_downloads_installers",
            rank: 3,
            title: "第 3 级 · 老旧安装包与历史下载（需人工确认）",
            description: "仅按索引列出至少 14 天未修改的 .msi 候选与至少 90 天未修改的下载项。两者均排除 .exe，须人工确认。",
            item_count: tier3_item_count,
            known_bytes: downloads_available.then(|| tier3_total_bytes.to_string()),
            missing_size_count: 0,
            items: tier3_items,
        },
        RegretTier {
            id: "tier4_silent_hogs",
            rank: 4,
            title: "第 4 级 · 静默大户与虚拟磁盘（专用工具管理）",
            description: "Windows.old、Docker/WSL 虚拟盘、Podman 与本地 AI 模型仓库；切勿直接删目录。",
            item_count: t4_count,
            known_bytes: (t4_count == 0 || tier4_missing < t4_count).then(|| tier4_sum.to_string()),
            missing_size_count: tier4_missing,
            items: tier4_items,
        },
    ];

    StorageInsights {
        snapshot_id,
        scope: info.scope,
        generated_at: now(),
        size_basis: info.size_source,
        warnings,
        regret_tiers,
        hotspots,
        old_installers,
        old_downloads,
    }
}

fn empty_downloads_reports(dl_dir: Option<PathBuf>) -> (OldInstallerReport, OldDownloadsReport) {
    let dl_str = dl_dir.map(|p| p.to_string_lossy().into_owned());
    (
        OldInstallerReport {
            status: CheckStatus::Skipped,
            downloads_path: dl_str.clone(),
            min_age_days: INSTALLER_MIN_AGE_DAYS,
            excluded_exe_note: "已刻意排除 .exe 文件：下载目录常包含绿色便携软件的唯一副本，不能仅凭扩展名判定为可删安装包。",
            truncated: false,
            total_bytes: "0".to_owned(),
            items: Vec::new(),
        },
        OldDownloadsReport {
            status: CheckStatus::Skipped,
            downloads_path: dl_str,
            min_age_days: OLD_DOWNLOAD_MIN_AGE_DAYS,
            file_count: 0,
            known_bytes: "0".to_owned(),
            local_bytes: None,
            cloud_placeholder_count: 0,
            truncated: false,
            items: Vec::new(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ole_cfb(clsid: [u8; 16]) -> Vec<u8> {
        let mut buf = vec![0u8; 1024];
        buf[0..8].copy_from_slice(&MSI_OLE_MAGIC);
        // uSectorShift = 9 (512B), sectDirStart = 0 -> directory starts at (0 + 1) * 512 = 512
        buf[30..32].copy_from_slice(&9u16.to_le_bytes());
        buf[48..52].copy_from_slice(&0u32.to_le_bytes());
        // Root Directory Entry at offset 512: STGTY_ROOT = 5, CLSID at +80..+96
        buf[512 + 66] = 5;
        buf[512 + 80..512 + 96].copy_from_slice(&clsid);
        buf
    }

    #[test]
    fn verifies_msi_ole_header_clsid_and_rejects_exe_and_disguised_ole() {
        let dir = TestDir::new("msi-verify");
        let downloads = dir.0.join("Downloads");
        fs::create_dir(&downloads).unwrap();

        let valid_msi = downloads.join("installer.msi");
        let msi_bytes = make_ole_cfb(MSI_ROOT_CLSID);
        fs::write(&valid_msi, &msi_bytes).unwrap();

        let disguised_doc_msi = downloads.join("word-doc-disguised.msi");
        let doc_clsid = [
            0x06, 0x09, 0x02, 0x00, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
        ];
        fs::write(&disguised_doc_msi, make_ole_cfb(doc_clsid)).unwrap();

        let fake_msi = downloads.join("fake.msi");
        fs::write(&fake_msi, vec![b'X'; 1024]).unwrap();

        let portable_exe = downloads.join("portable.exe");
        fs::write(&portable_exe, &msi_bytes).unwrap();

        let now_ms = i64::try_from(now()).unwrap();
        let old_ts = Some(now_ms - 30 * DAY_MS);
        let young_ts = Some(now_ms - 2 * DAY_MS);

        assert!(has_msi_ole_header(&valid_msi));
        assert!(!has_msi_ole_header(&disguised_doc_msi));
        assert!(!has_msi_ole_header(&fake_msi));

        let rows = vec![
            NativeRow {
                path: valid_msi.clone(),
                bytes: Some(1024),
                attributes: Some(0x20),
                modified: old_ts,
            },
            NativeRow {
                path: downloads.join("young.msi"),
                bytes: Some(1024),
                attributes: Some(0x20),
                modified: young_ts,
            },
            NativeRow {
                path: portable_exe,
                bytes: Some(2048),
                attributes: Some(0x20),
                modified: old_ts,
            },
            NativeRow {
                path: downloads.join("nested").join("deep.msi"),
                bytes: Some(4096),
                attributes: Some(0x20),
                modified: old_ts,
            },
            NativeRow {
                path: downloads.join("cloud.msi"),
                bytes: Some(4096),
                attributes: Some(inspect::ATTR_RECALL_ON_OPEN),
                modified: old_ts,
            },
        ];

        let report = analyze_old_installers(&downloads, &rows, rows.len() as u32, now_ms);
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].name, "installer.msi");
        assert!(!report.items[0].msi_verified);
        assert_eq!(verify_selected_msi(&valid_msi, true), Some(true));
        assert_eq!(
            analyze_old_installers(&downloads, &rows, 600, now_ms).status,
            CheckStatus::Partial
        );
        assert_eq!(report.total_bytes, "1024");
    }

    #[test]
    fn old_downloads_excludes_cloud_placeholders_and_sibling_prefixes() {
        let dl = PathBuf::from(r"C:\Users\Demo\Downloads");
        let now_ms = 2_000_000_000_000_i64;
        let rows = vec![
            NativeRow {
                path: dl.join("local.iso"),
                bytes: Some(1000),
                attributes: Some(0x20),
                modified: Some(now_ms - 100 * DAY_MS),
            },
            NativeRow {
                path: dl.join("portable.EXE"),
                bytes: Some(9999),
                attributes: Some(0x20),
                modified: Some(now_ms - 100 * DAY_MS),
            },
            NativeRow {
                path: dl.join("cloud.zip"),
                bytes: Some(5000),
                attributes: Some(inspect::ATTR_RECALL_ON_OPEN | inspect::ATTR_REPARSE_POINT),
                modified: Some(now_ms - 120 * DAY_MS),
            },
            NativeRow {
                path: dl.join("recent.zip"),
                bytes: Some(9000),
                attributes: Some(0x20),
                modified: Some(now_ms - 10 * DAY_MS),
            },
            NativeRow {
                path: PathBuf::from(r"C:\Users\Demo\Downloads2\sibling.iso"),
                bytes: Some(50_000),
                attributes: Some(0x20),
                modified: Some(now_ms - 150 * DAY_MS),
            },
        ];
        let (report, paths) = analyze_old_downloads_with_paths(&dl, &rows, 4, now_ms);
        assert_eq!(report.file_count, 2);
        assert_eq!(report.known_bytes, "6000");
        assert_eq!(report.local_bytes.as_deref(), Some("1000"));
        assert_eq!(report.status, CheckStatus::Complete);
        for attrs in [
            None,
            Some(inspect::ATTR_COMPRESSED),
            Some(inspect::ATTR_SPARSE),
            Some(inspect::ATTR_RECALL_ON_DATA_ACCESS | inspect::ATTR_REPARSE_POINT),
        ] {
            let item = NativeRow {
                path: dl.join("special.zip"),
                bytes: Some(500),
                attributes: attrs,
                modified: Some(now_ms - 100 * DAY_MS),
            };
            let result = analyze_old_downloads(&dl, &[item], 4097, now_ms);
            assert_eq!(result.local_bytes, None);
            assert_eq!(result.status, CheckStatus::Partial);
        }
        assert_eq!(report.cloud_placeholder_count, 1);
        assert!(!paths.contains(r"c:\users\demo\downloads2\sibling.iso"));
    }

    #[test]
    fn build_storage_insights_warns_when_date_modified_unindexed() {
        let info = Snapshot {
            volume_id: "fixture".into(),
            id: 1,
            scope: "C:\\".into(),
            started: 0,
            finished: Some(1),
            source: "test".into(),
            state: "complete".into(),
            count: 0,
            revision: 1,
            size_indexed: true,
            attributes_indexed: true,
            current: true,
            volume_total_bytes: None,
            volume_used_bytes: None,
            size_source: "everything_folder_index".into(),
            missing_size_count: 0,
        };
        let mut catalog = Catalog::default();
        catalog.roots.insert(
            "Downloads".into(),
            PathBuf::from(r"C:\Users\Demo\Downloads"),
        );
        let inputs = SnapshotInsightInputs {
            snapshot_id: 1,
            info,
            tier1_meta: Vec::new(),
            tier2_meta: Vec::new(),
            loaded_dirs: HashMap::new(),
            hotspot_specs: Vec::new(),
            matched_dirs: HashMap::new(),
        };
        let sdk = Everything::disconnected();
        let report = build_storage_insights(inputs, &catalog, Some(&sdk), true, false, true, false);
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("未开启「修改日期」索引"))
        );
        assert_eq!(report.old_installers.status, CheckStatus::Skipped);
        assert_eq!(report.old_downloads.status, CheckStatus::Skipped);
        assert!(report.regret_tiers[2].known_bytes.is_none());
        assert!(!report.hotspots.iter().any(|h| h.id == "old-downloads-90d"));
    }
}
