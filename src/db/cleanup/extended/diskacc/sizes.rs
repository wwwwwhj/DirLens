use super::*;

#[derive(Deserialize)]
struct Sizes {
    suffixes: Vec<Suffix>,
    folders: Vec<(String, String)>,
    patterns: String,
    protected: HashSet<String>,
}

#[derive(Deserialize)]
struct Suffix {
    id: String,
    label: String,
    drive: u8,
    minimum: i64,
    include: HashSet<String>,
    exclude: HashSet<String>,
}

pub(super) struct Matcher {
    table: Sizes,
    folders: Vec<String>,
    patterns: Regex,
    duplicate: bool,
    drive: u8,
}

impl Matcher {
    pub(super) fn new(info: &Snapshot, rules: &Rules, mode: CleanupMode) -> Result<Self> {
        let [large, duplicates]: [Sizes; 2] =
            serde_json::from_str(include_str!("../../../../../rules/cleanup/sizes.json"))
                .map_err(|e| Error::new("rules", e.to_string()))?;
        let duplicate = mode == CleanupMode::Duplicates;
        let mut table = if duplicate { duplicates } else { large };
        let system = rules
            .scan_root("Windows")
            .map(|p| in_scope(&info.scope, p))
            .unwrap_or_else(|| info.scope.eq_ignore_ascii_case(r"C:\"));
        let drive = if system { 1 } else { 2 };
        let mut folders = Vec::new();
        for (base, relative) in table.folders.drain(..) {
            let root = match base.as_str() {
                "SystemDrive" if system => Some(Path::new(&info.scope)),
                _ => rules.scan_root(&base),
            };
            if let Some(root) = root.filter(|p| in_scope(&info.scope, p)) {
                folders.push(root.join(relative).to_string_lossy().to_lowercase());
            }
        }
        let patterns = masks(&table.patterns)?;
        Ok(Self {
            table,
            folders,
            patterns,
            duplicate,
            drive,
        })
    }

    pub(super) fn classify(
        &self,
        rules: &Rules,
        scope: &str,
        links: &HashSet<String>,
        path: &Path,
        bytes: i64,
        attributes: Option<u32>,
    ) -> Option<Attribution> {
        let name = path.file_name()?.to_str()?;
        let ext = path.extension()?.to_str()?.to_lowercase();
        if ext.is_empty() || self.table.protected.contains(&ext) || !valid_path_segment(name) {
            return None;
        }
        let rule = self.table.suffixes.iter().find(|r| {
            (r.drive == 0 || r.drive == self.drive)
                && bytes >= r.minimum
                && (r.include.contains(&ext) || r.include.contains("*"))
                && !r.exclude.contains(&ext)
        })?;
        let key = path.to_string_lossy().to_lowercase();
        // 非系统卷也保留目录和后缀保护，避免把程序、云盘或聊天资料当作普通大文件。
        if !in_scope(scope, path)
            || !valid_absolute_path(&key)
            || under_link(&key, links)
            || self.patterns.is_match(&key)
            || key.contains(r"\xwechat_files\")
            || key.contains(r"\$recycle.bin\")
            || self.folders.iter().any(|p| key.starts_with(p))
            || custom_file(rules, path, attributes)
        {
            return None;
        }
        let mut attribution = Attribution::default();
        attribution.classification.summary = rule.label.clone();
        if !self.duplicate {
            attribution.owner_level = Level::Supported;
            attribution.candidates.push(Candidate {
                id: format!("diskacc:large/{}", rule.id),
                name: rule.label.clone(),
                level: Level::Supported,
            });
            attribution.classification.deletability = Deletability::ConditionalDelete;
            attribution.classification.risk_level = RiskLevel::Medium;
            attribution.classification.precondition =
                Some("可能是个人文件，请核对用途和备份。".into());
        }
        Some(attribution)
    }
}

pub(super) fn scan(
    conn: &Connection,
    info: &Snapshot,
    rules: &Rules,
    mode: CleanupMode,
    mask: u32,
) -> Result<CleanupScan> {
    let matcher = Matcher::new(info, rules, mode)?;
    let links = special_paths(conn, info.id, mask)?;
    let mut report = CleanupScan::default();
    // 两张表的扫描起点都是 2 MiB，显式保留部分索引谓词。
    let mut stmt = conn.prepare(
        "SELECT d.native,f.name,f.bytes,f.modified,f.attrs FROM file f
         LEFT JOIN directory d ON d.snapshot=f.snapshot AND d.id=f.parent_id
         WHERE f.snapshot=?1 AND f.bytes>=1048576 AND f.bytes>=2097152
         AND (f.attrs & ?2)=0 AND (f.parent_id IS NULL OR d.native IS NOT NULL)",
    )?;
    let mut rows = stmt.query(params![info.id, mask])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let bytes: i64 = row.get(2)?;
        if !valid_path_segment(&name) {
            continue;
        }
        let native: Option<Vec<u8>> = row.get(0)?;
        let path = db::joined_file_path(&info.scope, native.as_deref(), &name);
        let attributes = row.get(4)?;
        let Some(attribution) =
            matcher.classify(rules, &info.scope, &links, &path, bytes, attributes)
        else {
            continue;
        };
        report.files.push(FileEntry {
            path: path.to_string_lossy().into_owned(),
            name,
            bytes: Some(bytes.to_string()),
            attributes,
            modified: row.get(3)?,
            size_state: "indexed",
            attribution,
        });
    }
    // 单卷只有一份的文件也可能在其他卷出现，合并所有快照后再分组。
    Ok(report)
}
