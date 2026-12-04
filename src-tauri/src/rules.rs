use crate::{
    model::*,
    software::{Catalog, SoftwareRecord, path_matches},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleFile {
    schema_version: u32,
    rule_version: String,
    platform: String,
    rules: Vec<Rule>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rule {
    id: String,
    root: String,
    parts: Vec<String>,
    mode: Mode,
    owner: Option<String>,
    purpose: Purpose,
    strategy: Strategy,
    source: String,
    why: String,
}
#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Exact,
}
const BUILTIN: &str = include_str!("../../rules/builtin.json");
pub const REVIEW_DATE: &str = "2026-12-04";

pub struct Rules<'a> {
    version: String,
    catalog: &'a Catalog,
    exact: HashMap<String, Vec<(PathBuf, Rule)>>,
    locations: HashMap<String, Vec<&'a SoftwareRecord>>,
    names: HashMap<String, Vec<&'a SoftwareRecord>>,
}
fn lookup_key(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect::<Vec<_>>()
        .join("/")
}
impl<'a> Rules<'a> {
    pub fn load(catalog: &'a Catalog) -> Result<Self> {
        let file: RuleFile =
            serde_json::from_str(BUILTIN).map_err(|e| Error::new("rules", e.to_string()))?;
        if file.schema_version != 1 || file.platform != "windows" {
            return Err(Error::new("rules", "不支持的规则版本或平台"));
        }
        let mut exact = HashMap::new();
        let mut ids = std::collections::HashSet::new();
        for rule in file.rules {
            if !ids.insert(rule.id.clone())
                || !rule.source.starts_with("https://")
                || rule.parts.iter().any(|part| {
                    part.is_empty()
                        || part == "."
                        || part == ".."
                        || part.contains(['\\', '/', ':', '*', '?', '\0'])
                })
            {
                return Err(Error::new("rules", format!("无效的规则 {}", rule.id)));
            }
            if let Some(root) = catalog.roots.get(&rule.root) {
                let path = rule
                    .parts
                    .iter()
                    .fold(root.clone(), |base, part| base.join(part));
                match rule.mode {
                    Mode::Exact => exact
                        .entry(lookup_key(&path))
                        .or_insert_with(Vec::new)
                        .push((path, rule)),
                }
            }
        }
        let (mut locations, mut names) = (HashMap::new(), HashMap::new());
        for record in &catalog.records {
            if let Some(path) = &record.location {
                locations
                    .entry(lookup_key(path))
                    .or_insert_with(Vec::new)
                    .push(record);
            }
            let name = record.name.to_lowercase();
            if name.chars().count() >= 4 {
                names.entry(name).or_insert_with(Vec::new).push(record);
            }
        }
        Ok(Self {
            version: file.rule_version,
            catalog,
            exact,
            locations,
            names,
        })
    }
    pub fn explain(&self, path: &Path, attributes: Option<u32>) -> Attribution {
        let mut out = Attribution::default();
        let reparse = attributes.is_some_and(|a| a & 0x400 != 0);
        let key = lookup_key(path);
        if let Some(windows) = self.catalog.roots.get("Windows")
            && path_matches(path, windows, true)
        {
            out.strategy = Strategy::Protected;
            out.evidence.push(self.evidence(
                "known_folder",
                "FOLDERID_Windows",
                None,
                "路径位于 Windows 系统目录范围内",
                windows,
            ));
        }
        if let Some(rules) = self.exact.get(&key) {
            for (target, rule) in rules
                .iter()
                .filter(|(target, _)| path_matches(path, target, false))
            {
                if out.purpose_level == Level::Unknown {
                    out.purpose = rule.purpose;
                    out.purpose_level = Level::Supported;
                } else if out.purpose != rule.purpose {
                    out.purpose = Purpose::Unknown;
                    out.purpose_level = Level::Conflicting;
                    out.conflicts.push("多个同等级的精确用途规则不一致".into());
                }
                if out.strategy != Strategy::Protected {
                    out.strategy = rule.strategy;
                }
                if let Some(name) = &rule.owner {
                    add_candidate(
                        &mut out,
                        format!("rule:{}", rule.id),
                        name,
                        Level::Supported,
                    );
                }
                out.evidence.push(self.evidence(
                    "rule",
                    &rule.source,
                    Some(self.version.clone()),
                    &format!("{} · {} · 核对日期 {REVIEW_DATE}", rule.id, rule.why),
                    target,
                ));
            }
        }
        for ancestor in path.ancestors() {
            let Some(records) = self.locations.get(&lookup_key(ancestor)) else {
                continue;
            };
            let level = if path == ancestor && !reparse {
                Level::StrongEvidence
            } else {
                Level::Supported
            };
            for record in records.iter().filter(|r| {
                r.location
                    .as_ref()
                    .is_some_and(|p| path_matches(path, p, true))
            }) {
                if out.candidates.len() >= 12 {
                    break;
                }
                add_candidate(&mut out, record.id.clone(), &record.name, level);
                for source in record.sources.iter().take(4) {
                    out.evidence.push(self.evidence(
                        "software",
                        source,
                        record.version.clone(),
                        if level == Level::StrongEvidence {
                            "安装位置与当前目录精确匹配"
                        } else {
                            "登记位置提供路径线索，子目录用途仍需独立判断"
                        },
                        ancestor,
                    ));
                }
            }
        }
        if out.candidates.is_empty()
            && let Some(name) = path.file_name()
            && let Some(records) = self.names.get(&name.to_string_lossy().to_lowercase())
        {
            for record in records.iter().take(6) {
                add_candidate(&mut out, record.id.clone(), &record.name, Level::Heuristic);
                out.evidence.push(self.evidence(
                    "name_hint",
                    &record.sources[0],
                    record.version.clone(),
                    "目录名与软件登记名相同，可能是同名目录",
                    path,
                ));
            }
        }
        for level in [Level::StrongEvidence, Level::Supported, Level::Heuristic] {
            let mut names = out
                .candidates
                .iter()
                .filter(|c| c.level == level)
                .map(|c| c.name.to_lowercase())
                .collect::<Vec<_>>();
            names.sort();
            names.dedup();
            if names.is_empty() {
                continue;
            }
            out.owner_level = if names.len() > 1 && level != Level::Heuristic {
                out.conflicts
                    .push("多个同等级的软件候选需要人工核对".into());
                Level::Conflicting
            } else {
                level
            };
            break;
        }
        if out.strategy == Strategy::ExplainOnly
            && (reparse
                || out.owner_level == Level::Conflicting
                || out.purpose_level == Level::Conflicting)
        {
            out.strategy = Strategy::ManualReview;
        }
        out
    }
    fn evidence(
        &self,
        kind: &str,
        source: &str,
        version: Option<String>,
        explanation: &str,
        path: &Path,
    ) -> Evidence {
        Evidence {
            kind: kind.into(),
            source: source.into(),
            version,
            observed: self.catalog.observed,
            explanation: explanation.into(),
            scope: path.to_string_lossy().into_owned(),
        }
    }
}
fn add_candidate(out: &mut Attribution, id: String, name: &str, level: Level) {
    if !out.candidates.iter().any(|c| c.id == id) {
        out.candidates.push(Candidate {
            id,
            name: name.into(),
            level,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_and_use_evidence_stay_independent() {
        let mut catalog = Catalog::default();
        catalog.roots.insert("Windows".into(), "C:\\Windows".into());
        catalog
            .roots
            .insert("UserProfile".into(), "C:\\Users\\Test".into());
        catalog.roots.insert(
            "LocalAppData".into(),
            "C:\\Users\\Test\\AppData\\Local".into(),
        );
        for (id, name) in [("a", "App"), ("b", "Other")] {
            catalog.records.push(SoftwareRecord {
                id: id.into(),
                name: name.into(),
                publisher: None,
                version: None,
                sources: vec!["HKCU".into()],
                installation: None,
                location: Some("C:\\App".into()),
            });
        }
        let rules = Rules::load(&catalog).unwrap();
        assert_eq!(
            rules
                .explain(Path::new("C:\\Application"), None)
                .owner_level,
            Level::Unknown
        );
        let conflict = rules.explain(Path::new("C:\\App"), None);
        assert_eq!(conflict.owner_level, Level::Conflicting);
        assert_eq!(conflict.purpose, Purpose::Unknown);
        assert_eq!(
            rules
                .explain(Path::new("C:\\Windows\\WinSxS\\Child"), None)
                .strategy,
            Strategy::Protected
        );
        assert_eq!(
            rules
                .explain(Path::new("C:\\Windows\\WinSxS\\Child"), None)
                .purpose,
            Purpose::Unknown
        );
        assert_eq!(
            rules
                .explain(
                    Path::new("C:\\Users\\Test\\AppData\\Local\\npm-cache"),
                    None
                )
                .purpose,
            Purpose::Cache
        );
        assert_eq!(
            rules
                .explain(Path::new("C:\\Users\\Test\\.m2"), None)
                .purpose,
            Purpose::Mixed
        );
        assert_eq!(
            rules
                .explain(Path::new("C:\\Users\\Test\\.m2\\settings.xml"), None)
                .purpose,
            Purpose::Unknown
        );
    }
}
