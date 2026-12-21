use crate::{
    model::{Attribution, Deletability, Level, Strategy},
    storage,
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    os::windows::ffi::OsStrExt,
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{GetLastError, NO_ERROR},
        Storage::FileSystem::{GetCompressedFileSizeW, INVALID_FILE_SIZE},
    },
    core::PCWSTR,
};

pub const ATTR_READONLY: u32 = 0x0000_0001;
pub const ATTR_HIDDEN: u32 = 0x0000_0002;
pub const ATTR_SYSTEM: u32 = 0x0000_0004;
pub const ATTR_SPARSE: u32 = 0x0000_0200;
pub const ATTR_REPARSE_POINT: u32 = 0x0000_0400;
pub const ATTR_COMPRESSED: u32 = 0x0000_0800;
pub const ATTR_OFFLINE: u32 = 0x0000_1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

const CACHEDIR_TAG_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AttributeFlags {
    pub raw: Option<u32>,
    pub cloud_placeholder: bool,
    pub cloud_partial: bool,
    pub sparse: bool,
    pub compressed: bool,
    pub reparse_point: bool,
    pub offline: bool,
    pub hidden: bool,
    pub system: bool,
    pub readonly: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CacheDirTagInfo {
    pub valid: bool,
    pub creator: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceCommand {
    pub label: String,
    pub command: String,
    pub note: String,
    pub needs_admin: bool,
    pub readonly: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryRuntimeInspect {
    pub attributes: AttributeFlags,
    pub allocated_bytes: Option<String>,
    pub msi_verified: Option<bool>,
    pub cache_dir_tag: Option<CacheDirTagInfo>,
    pub active_processes: Vec<String>,
    pub process_check_incomplete: bool,
    pub commands: Vec<MaintenanceCommand>,
}

pub fn decode_attributes(attrs: Option<u32>) -> AttributeFlags {
    let Some(bits) = attrs else {
        return AttributeFlags::default();
    };
    let recall_on_open = bits & ATTR_RECALL_ON_OPEN != 0;
    let recall_on_data = bits & ATTR_RECALL_ON_DATA_ACCESS != 0;
    let offline = bits & ATTR_OFFLINE != 0;
    let cloud_placeholder = recall_on_open || (recall_on_data && offline);
    let cloud_partial = !cloud_placeholder && recall_on_data;
    AttributeFlags {
        raw: Some(bits),
        cloud_placeholder,
        cloud_partial,
        sparse: bits & ATTR_SPARSE != 0,
        compressed: bits & ATTR_COMPRESSED != 0,
        reparse_point: bits & ATTR_REPARSE_POINT != 0,
        offline,
        hidden: bits & ATTR_HIDDEN != 0,
        system: bits & ATTR_SYSTEM != 0,
        readonly: bits & ATTR_READONLY != 0,
    }
}

/// Returns the local physical allocation size for a single file without recalling cloud placeholders.
pub fn allocated_file_size(
    path: &Path,
    _logical_bytes: Option<i64>,
    attrs: Option<u32>,
) -> Option<u64> {
    let flags = decode_attributes(attrs);
    // 限于用户明确选中的单个文件。不可核实时保持未知，不把逻辑大小当作物理分配量。
    if flags.cloud_placeholder
        || flags.offline
        || flags.reparse_point
        || flags.cloud_partial
        || !(flags.sparse || flags.compressed)
        || storage::has_reparse_ancestor(path)
    {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high)) };
    if low == INVALID_FILE_SIZE && unsafe { GetLastError() } != NO_ERROR {
        return None;
    }
    Some((u64::from(high) << 32) | u64::from(low))
}

/// Reads live Win32 attributes for a single existing path without following reparse points.
pub fn live_file_attributes(path: &Path) -> Option<u32> {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path)
        .ok()
        .map(|meta| meta.file_attributes())
}

/// Verifies a standard CACHEDIR.TAG inside `dir` without following reparse points or recalling cloud placeholders.
pub fn detect_cachedir_tag(dir: &Path) -> Option<CacheDirTagInfo> {
    use std::os::windows::fs::MetadataExt;
    if storage::has_reparse_ancestor(dir) {
        return None;
    }
    let tag_path = dir.join("CACHEDIR.TAG");
    let meta = fs::symlink_metadata(&tag_path).ok()?;
    let flags = decode_attributes(Some(meta.file_attributes()));
    if !meta.is_file()
        || flags.offline
        || flags.reparse_point
        || flags.cloud_placeholder
        || flags.cloud_partial
    {
        return None;
    }
    let file = File::open(&tag_path).ok()?;
    let mut buf = Vec::with_capacity(256);
    file.take(1024).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    if !text.starts_with(CACHEDIR_TAG_SIGNATURE) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let creator = if lower.contains("created by cargo") {
        Some("Cargo".to_owned())
    } else if lower.contains("swift package manager") {
        Some("Swift Package Manager".to_owned())
    } else {
        text.lines()
            .skip(1)
            .map(str::trim)
            .find(|line| line.starts_with('#') && line.len() > 1)
            .map(|line| {
                let cleaned = line.trim_start_matches('#').trim();
                cleaned.chars().take(120).collect::<String>()
            })
            .filter(|s| !s.is_empty())
    };
    Some(CacheDirTagInfo {
        valid: true,
        creator,
    })
}

pub fn maintenance_commands(
    attribution: &Attribution,
    verified_directory: bool,
) -> Vec<MaintenanceCommand> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |label: &str, command: &str, note: &str, needs_admin: bool, readonly: bool| {
        if seen.insert(command.to_owned()) {
            out.push(MaintenanceCommand {
                label: label.to_owned(),
                command: command.to_owned(),
                note: note.to_owned(),
                needs_admin,
                readonly,
            });
        }
    };

    let rule_scopes: Vec<String> = attribution
        .evidence
        .iter()
        .filter(|e| e.kind == "rule")
        .map(|e| e.scope.to_ascii_lowercase())
        .collect();
    if rule_scopes.is_empty()
        || attribution.evidence.iter().any(|e| e.kind == "custom_rule")
        || attribution
            .candidates
            .iter()
            .any(|c| c.id.starts_with("custom:"))
    {
        return Vec::new();
    }
    let has_rule = |prefix: &str| {
        attribution.candidates.iter().any(|c| {
            c.id.strip_prefix("rule:")
                .is_some_and(|id| id.starts_with(prefix))
        })
    };
    let has_any_rule = |ids: &[&str]| {
        attribution.candidates.iter().any(|c| {
            c.id.strip_prefix("rule:")
                .is_some_and(|id| ids.contains(&id))
        })
    };
    let has_scope_exact = |scopes: &[&str]| {
        rule_scopes
            .iter()
            .any(|s| scopes.iter().any(|expected| s == expected))
    };
    let has_scope_prefix = |prefixes: &[&str]| {
        rule_scopes.iter().any(|s| {
            prefixes.iter().any(|p| {
                let root = p.trim_end_matches('/');
                s == root
                    || s.strip_prefix(root)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
        })
    };
    // 只有用户选中的真实目录和明确规则才能给出修改全局缓存的命令。
    let allow_destructive = verified_directory
        && attribution.conflicts.is_empty()
        // 路径归属推断会把同名软件候选合并为 heuristic。命令依据是上面的内置规则证据和用途，
        // 不能仅凭软件名推断，也不能让候选合并覆盖精确的官方维护规则。
        && (matches!(attribution.owner_level, Level::StrongEvidence | Level::Supported)
            || (attribution.owner_level == Level::Heuristic && attribution.strategy == Strategy::OfficialToolOnly))
        && matches!(
            attribution.purpose_level,
            Level::StrongEvidence | Level::Supported
        )
        && matches!(
            attribution.strategy,
            Strategy::ManualReview | Strategy::OfficialToolOnly
        )
        && matches!(
            attribution.classification.deletability,
            Deletability::Deletable
                | Deletability::OfficialToolOnly
                | Deletability::ConditionalDelete
        )
        && attribution
            .classification
            .precondition
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

    if allow_destructive
        && (has_any_rule(&["npm-dev-0", "npm-dev-1"])
            || has_scope_prefix(&["localappdata/npm-cache"]))
    {
        push(
            "清理 npm 缓存",
            "npm cache clean --force",
            "会清空当前 npm 配置指向的整个缓存。先用 npm config get cache 核对路径，确认能重新下载。",
            false,
            false,
        );
    }
    if allow_destructive
        && (has_any_rule(&["pnpm-dev-0"]) || has_scope_exact(&["localappdata/pnpm/store"]))
    {
        push(
            "修剪未被引用的 pnpm 存储",
            "pnpm store prune",
            "作用于 pnpm 当前的共享存储。先核对 pnpm store path，移除未引用的包后旧项目可能需要重新下载。",
            false,
            false,
        );
    }
    if has_any_rule(&["yarn-dev-0", "yarn-classic-cache-v6"])
        || has_scope_prefix(&["localappdata/yarn/cache"])
    {
        push(
            "查看 Yarn 缓存路径",
            "yarn cache dir",
            "只读核对当前生效的 Yarn 缓存目录。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "清理 Yarn 缓存",
                "yarn cache clean",
                "清空 Yarn Classic 本地包缓存，下次安装将重新下载。",
                false,
                false,
            );
        }
    }
    if allow_destructive
        && (has_any_rule(&["bun-dev-1"]) || has_scope_exact(&["userprofile/.bun/install/cache"]))
    {
        push(
            "清理 Bun 包缓存",
            "bun pm cache rm",
            "清理 Bun 全局包下载缓存前请确认无 bun 进程正在运行。",
            false,
            false,
        );
    }
    if has_any_rule(&["pip-dev-0"]) || has_scope_exact(&["localappdata/pip/cache"]) {
        push(
            "查看 pip 缓存统计",
            "pip cache info",
            "只读查看 pip HTTP 与 wheel 缓存占用。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "清理 pip 缓存",
                "pip cache purge",
                "清空所有已缓存的 wheel 与下载记录。",
                false,
                false,
            );
        }
    }
    if allow_destructive
        && (has_any_rule(&["uv-dev-0"]) || has_scope_exact(&["localappdata/uv/cache"]))
    {
        push(
            "修剪过期 uv 缓存",
            "uv cache prune",
            "作用于当前 uv 缓存，影响共享该缓存的项目，过期项可能需要重新下载或构建。",
            false,
            false,
        );
        push(
            "完全清理 uv 缓存",
            "uv cache clean",
            "清空全部 uv 本地缓存。",
            false,
            false,
        );
    }
    if has_any_rule(&["conda-dev-0", "conda-dev-1"])
        || has_scope_exact(&["localappdata/conda/conda/pkgs", "userprofile/.conda/pkgs"])
    {
        push(
            "预览 Conda 清理计划",
            "conda clean --all --dry-run",
            "只读预览可释放的无用包归档与索引缓存。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "执行 Conda 缓存清理",
                "conda clean --all",
                "删除未使用的包与 tarball 缓存，保留已安装环境。",
                false,
                false,
            );
        }
    }
    if has_any_rule(&[
        "poetry-dev-0",
        "poetry-cache-artifacts",
        "poetry-cache-cache",
    ]) || has_scope_exact(&[
        "localappdata/pypoetry/cache",
        "localappdata/pypoetry/cache/artifacts",
        "localappdata/pypoetry/cache/cache",
    ]) {
        push(
            "核对 Poetry 缓存",
            "poetry cache list",
            "只读列出当前配置下的缓存名称，请核对目标仓库和离线使用需求。",
            false,
            true,
        );
    }
    if allow_destructive
        && (has_any_rule(&["go-dev-1"]) || has_scope_exact(&["localappdata/go-build"]))
    {
        push(
            "清理 Go 编译缓存",
            "go clean -cache",
            "安全清理 Go 编译器缓存，下次构建按需重建。",
            false,
            false,
        );
    }
    if allow_destructive
        && (has_any_rule(&["go-dev-0", "go-mod-download-cache"])
            || has_scope_exact(&["userprofile/go/pkg/mod", "userprofile/go/pkg/mod/cache"]))
    {
        push(
            "清理 Go 模块缓存（含源码）",
            "go clean -modcache",
            "会移除整个 GOMODCACHE，包含只读模块源码。先核对路径和私有模块恢复条件。",
            false,
            false,
        );
    }
    if allow_destructive
        && (has_any_rule(&["gradle-dev-1", "gradle-dev-2", "gradle-dev-3"])
            || has_scope_exact(&[
                "userprofile/.gradle/caches",
                "userprofile/.gradle/wrapper/dists",
                "userprofile/.gradle/daemon",
            ]))
    {
        push(
            "停止 Gradle 守护进程",
            "gradle --stop",
            "清理或维护 Gradle 缓存前务必先停止守护进程，避免破坏锁文件。",
            false,
            false,
        );
    }
    if has_rule("cargo-")
        || has_rule("rustup-")
        || has_scope_prefix(&["userprofile/.cargo", "userprofile/.rustup"])
    {
        push(
            "查看已安装 Rust 工具链",
            "rustup toolchain list",
            "只读列出当前通过 rustup 安装的工具链，核对各项目使用的版本。",
            false,
            true,
        );
    }
    if has_rule("nuget-")
        || has_scope_prefix(&["userprofile/.nuget/packages", "localappdata/nuget/"])
    {
        push(
            "查看 NuGet 本地缓存位置",
            "dotnet nuget locals all --list",
            "只读查看各 NuGet 缓存根目录。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "清理 NuGet HTTP 缓存",
                "dotnet nuget locals http-cache --clear",
                "仅清理 HTTP 元数据下载缓存，不影响已还原项目。",
                false,
                false,
            );
        }
    }
    if allow_destructive
        && (has_any_rule(&["mise-cache-local", "mise-cache-profile"])
            || has_scope_exact(&["localappdata/mise/cache", "userprofile/.cache/mise"]))
    {
        push(
            "清理 mise 缓存",
            "mise cache clear",
            "清理 mise 下载的工具压缩包与元数据缓存。",
            false,
            false,
        );
    }
    if has_rule("docker-") || has_scope_prefix(&["localappdata/docker"]) {
        push(
            "检查 Docker 磁盘占用",
            "docker system df",
            "只读汇总镜像、容器、本地卷与构建缓存占用。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "清理未使用的 Docker 资源",
                "docker system prune",
                "影响当前 Docker 上下文的全部已停止容器、悬空镜像、未使用网络和构建缓存，可能丢失容器内数据。",
                false,
                false,
            );
        }
    }
    if has_rule("podman-") || has_scope_prefix(&["userprofile/.local/share/containers"]) {
        push(
            "检查 Podman 磁盘占用",
            "podman system df",
            "只读汇总 Podman 镜像与容器存储占用。",
            false,
            true,
        );
        if allow_destructive {
            push(
                "清理未使用的 Podman 资源",
                "podman system prune",
                "影响当前 Podman 环境中的停止容器和未使用资源，未备份的容器数据可能丢失。",
                false,
                false,
            );
        }
    }
    if has_rule("ai-ollama-") || has_scope_prefix(&["userprofile/.ollama", "localappdata/ollama"]) {
        push(
            "列出 Ollama 本地模型",
            "ollama list",
            "只读列出已下载的模型及大小，请核对模型依赖和运行状态。",
            false,
            true,
        );
        push(
            "查看运行中的 Ollama 模型",
            "ollama ps",
            "只读确认当前正在加载推理的模型。",
            false,
            true,
        );
    }
    if has_rule("ai-hf-") || has_scope_prefix(&["userprofile/.cache/huggingface"]) {
        push(
            "查看 Hugging Face Hub 缓存",
            "hf cache ls",
            "只读列出 Hub 仓库与磁盘占用，支持 hf cache prune --dry-run 预览。",
            false,
            true,
        );
    }
    if has_rule("ai-playwright-") || has_scope_prefix(&["localappdata/ms-playwright"]) {
        push(
            "列出项目使用的 Playwright 浏览器",
            "playwright install --list",
            "仅适用于已有 Playwright CLI 的环境，不要临时下载安装。",
            false,
            true,
        );
    }
    if has_rule("win-sxs") || has_scope_exact(&["windows/winsxs"]) {
        push(
            "分析 WinSxS 组件存储",
            "dism /online /cleanup-image /analyzecomponentstore",
            "只读评估组件存储实际大小及是否建议清理。",
            true,
            true,
        );
        if allow_destructive {
            push(
                "安全清理过期系统组件",
                "dism /online /cleanup-image /startcomponentcleanup",
                "通过系统官方 DISM 清理被替代的组件版本。",
                true,
                false,
            );
        }
    }
    if allow_destructive
        && (has_rule("win-storage-delivery")
            || has_scope_exact(&[
                "windows/serviceprofiles/networkservice/appdata/local/microsoft/windows/deliveryoptimization",
                "programdata/microsoft/windows/deliveryoptimization",
            ]))
    {
        push(
            "清理传递优化缓存",
            "Delete-DeliveryOptimizationCache -Force",
            "在管理员 PowerShell 中通过系统传递优化 cmdlet 安全清理。",
            true,
            false,
        );
    }
    if allow_destructive
        && (has_rule("win-storage-old")
            || has_rule("win-storage-d3d")
            || has_rule("dx-pipeline")
            || has_scope_exact(&[
                "driveroot/windows.old",
                "localappdata/d3dscache",
                "localappdata/microsoft/directx shader cache",
            ]))
    {
        push(
            "打开 Windows 磁盘清理",
            "cleanmgr",
            "调用系统自带磁盘清理工具处理 Windows.old、着色器缓存或系统更新备份。",
            false,
            false,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::TestDir, rules::Rules, software::Catalog};
    use std::{io::Write, path::PathBuf};

    #[test]
    fn decodes_cloud_sparse_compressed_and_reparse_bits() {
        let placeholder = decode_attributes(Some(ATTR_RECALL_ON_OPEN));
        assert!(placeholder.cloud_placeholder);
        assert!(!placeholder.cloud_partial);
        assert_eq!(
            allocated_file_size(
                Path::new(r"C:\NonExistent\cloud.bin"),
                Some(4096),
                Some(ATTR_RECALL_ON_OPEN)
            ),
            None
        );

        let offline_data = decode_attributes(Some(ATTR_RECALL_ON_DATA_ACCESS | ATTR_OFFLINE));
        assert!(offline_data.cloud_placeholder);
        assert!(!offline_data.cloud_partial);

        let partial = decode_attributes(Some(ATTR_RECALL_ON_DATA_ACCESS));
        assert!(!partial.cloud_placeholder);
        assert!(partial.cloud_partial);

        let sparse_compressed =
            decode_attributes(Some(ATTR_SPARSE | ATTR_COMPRESSED | ATTR_REPARSE_POINT));
        assert!(sparse_compressed.sparse);
        assert!(sparse_compressed.compressed);
        assert!(sparse_compressed.reparse_point);
        // Reparse point files never fall through to GetCompressedFileSizeW.
        assert_eq!(
            allocated_file_size(
                Path::new(r"C:\NonExistent\link.vhdx"),
                Some(8192),
                Some(ATTR_SPARSE | ATTR_REPARSE_POINT)
            ),
            None
        );
    }

    #[test]
    fn detects_valid_and_invalid_cachedir_tag() {
        let dir = TestDir::new("cachedir-tag");
        let valid_dir = dir.0.join("cargo-target");
        fs::create_dir(&valid_dir).unwrap();
        let mut f = File::create(valid_dir.join("CACHEDIR.TAG")).unwrap();
        writeln!(
            f,
            "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo."
        )
        .unwrap();
        let info = detect_cachedir_tag(&valid_dir).unwrap();
        assert!(info.valid);
        assert_eq!(info.creator.as_deref(), Some("Cargo"));

        let fake_dir = dir.0.join("fake");
        fs::create_dir(&fake_dir).unwrap();
        fs::write(fake_dir.join("CACHEDIR.TAG"), "not a tag").unwrap();
        assert!(detect_cachedir_tag(&fake_dir).is_none());
    }

    #[test]
    fn maps_official_maintenance_commands_through_real_rules() {
        let mut catalog = Catalog::default();
        catalog.roots.insert(
            "LocalAppData".into(),
            PathBuf::from(r"C:\Users\Demo\AppData\Local"),
        );
        catalog
            .roots
            .insert("UserProfile".into(), PathBuf::from(r"C:\Users\Demo"));
        let rules = Rules::load(&catalog).unwrap();

        let pnpm_path = Path::new(r"C:\Users\Demo\AppData\Local\pnpm\store");
        let pnpm_attr = rules.explain(pnpm_path, None);
        let pnpm_cmds = maintenance_commands(&pnpm_attr, true);
        assert!(pnpm_cmds.iter().any(|c| c.command == "pnpm store prune"));

        for path in [
            r"C:\npm-cache-budget\photos",
            r"C:\go-build-report",
            r"C:\docker\docs",
            r"C:\Users\Demo\AppData\Local\npm-cache-budget",
        ] {
            let attr = rules.explain(Path::new(path), None);
            assert!(
                maintenance_commands(&attr, true).iter().all(|c| c.readonly),
                "{path}"
            );
        }
        assert!(
            maintenance_commands(&pnpm_attr, false)
                .iter()
                .all(|c| c.readonly)
        );
        let mut conflict = pnpm_attr.clone();
        conflict.conflicts.push("unresolved".into());
        assert!(
            maintenance_commands(&conflict, true)
                .iter()
                .all(|c| c.readonly)
        );
        let d3d_path = Path::new(r"C:\Users\Demo\AppData\Local\D3DSCache");
        let d3d_attr = rules.explain(d3d_path, None);
        let d3d_cmds = maintenance_commands(&d3d_attr, true);
        assert!(d3d_cmds.iter().any(|c| c.command == "cleanmgr"));

        let conda_envs_path = Path::new(r"C:\Users\Demo\.conda\envs");
        let conda_envs_attr = rules.explain(conda_envs_path, None);
        assert_eq!(
            conda_envs_attr.classification.deletability,
            Deletability::DoNotDelete
        );
        let conda_envs_cmds = maintenance_commands(&conda_envs_attr, true);
        assert!(
            !conda_envs_cmds
                .iter()
                .any(|c| c.command == "conda clean --all")
        );

        let ollama_path = Path::new(r"C:\Users\Demo\.ollama\models");
        let ollama_attr = rules.explain(ollama_path, None);
        let ollama_cmds = maintenance_commands(&ollama_attr, true);
        assert!(ollama_cmds.iter().any(|c| c.command == "ollama list"));

        let uv_path = Path::new(r"C:\Users\Demo\AppData\Local\uv\cache");
        let uv_attr = rules.explain(uv_path, None);
        let uv_cmds = maintenance_commands(&uv_attr, true);
        assert!(uv_cmds.iter().any(|c| c.command == "uv cache prune"));
    }
}
