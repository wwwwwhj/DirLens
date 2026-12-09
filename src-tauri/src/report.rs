use crate::{
    db::{self, Db},
    model::*,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Json,
    Csv,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Export {
    pub path: String,
    pub count: u32,
}

pub fn export(
    db: &Db,
    id: i64,
    revision: u32,
    selected: Vec<i64>,
    format: Format,
    target: &Path,
) -> Result<Export> {
    if selected.len() > 200 {
        return Err(Error::new(
            "limits",
            "一次最多指定 200 个目录，也可导出整个完整快照",
        ));
    }
    let mut selected = selected;
    selected.sort_unstable();
    selected.dedup();
    let all = selected.is_empty();
    let info = db.call(move |conn| {
        let info = db::snapshot(conn, id)?;
        if info.revision != revision
            || info.state == "collecting"
            || (all && info.state != "complete")
        {
            return Err(Error::new(
                "snapshot_stale",
                "整份报告需要完整快照，所选代次必须有效",
            ));
        }
        Ok(info)
    })?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|e| Error::new("export_target", format!("报告需要新的本地文件名 ({e})")))?;

    let result = (|| {
        let meta = serde_json::json!({"snapshot": info, "coverage": db::COVERAGE, "reportedAt": now(), "selection": if all { "snapshot" } else { "selected" }});
        let mut count = 0;
        let mut last = 0;
        let output = BufWriter::new(file);
        let mut output = match format {
            Format::Json => {
                let mut output = output;
                write!(output, "{{\"metadata\":{meta},\"directories\":[")?;
                Writer::Json(output)
            }
            Format::Csv => Writer::Csv(Box::new(csv::Writer::from_writer(output))),
        };
        if let Writer::Csv(csv) = &mut output {
            csv.write_record([
                "路径",
                "索引逻辑大小（字节）",
                "大小状态",
                "用途",
                "系统范围",
                "垃圾分类",
                "可删除性",
                "风险",
                "软件分类",
                "作用说明",
                "删除影响",
                "清理前提",
                "目录证据 JSON",
                "标注 JSON",
                "报告元数据 JSON",
            ])?;
            let mut metadata = [""; 15];
            let json = meta.to_string();
            metadata[14] = &json;
            csv.write_record(metadata)?;
        }
        loop {
            let ids = if all {
                db.call(move |conn| {
                    let mut stmt = conn.prepare(
                        "SELECT id FROM directory WHERE snapshot=?1 AND id>?2 ORDER BY id LIMIT 64",
                    )?;
                    Ok(stmt
                        .query_map(params![id, last], |row| row.get::<_, i64>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?)
                })?
            } else {
                selected
                    .iter()
                    .copied()
                    .filter(|&node| node > last)
                    .take(64)
                    .collect()
            };
            if ids.is_empty() {
                break;
            }
            last = *ids.last().expect("non-empty batch");
            let nodes = db.call(move |conn| {
                if db::snapshot(conn, id)?.revision != revision {
                    return Err(Error::new("snapshot_stale", "导出时快照或标注发生变化"));
                }
                ids.into_iter()
                    .map(|node| db::node(conn, id, node))
                    .collect::<Result<Vec<_>>>()
            })?;
            for node in nodes {
                // Report the saved observation without opening every indexed directory during a bulk export.
                let annotation = node.saved.map(|(mut entry, _)| {
                    entry.needs_confirmation = true;
                    entry
                });
                let d = node.directory;
                if let Writer::Csv(csv) = &mut output {
                    let class = &d.attribution.classification;
                    csv.write_record([
                        csv_cell(&d.path),
                        d.bytes.clone().unwrap_or_default(),
                        d.size_state.into(),
                        serde_json::to_string(&d.attribution.purpose)?,
                        serde_json::to_string(&class.system_scope)?,
                        serde_json::to_string(&class.junk_class)?,
                        serde_json::to_string(&class.deletability)?,
                        serde_json::to_string(&class.risk_level)?,
                        serde_json::to_string(&class.software_category)?,
                        csv_cell(&class.summary),
                        csv_cell(&class.impact),
                        csv_cell(class.precondition.as_deref().unwrap_or_default()),
                        serde_json::to_string(&d.attribution)?,
                        serde_json::to_string(&annotation)?,
                        String::new(),
                    ])?;
                } else if let Writer::Json(output) = &mut output {
                    if count > 0 {
                        output.write_all(b",")?;
                    }
                    serde_json::to_writer(
                        output,
                        &serde_json::json!({"directory": d, "annotation": annotation}),
                    )?;
                }
                count += 1;
            }
        }
        db.call(move |conn| {
            if db::snapshot(conn, id)?.revision == revision {
                Ok(())
            } else {
                Err(Error::new("snapshot_stale", "导出时快照或标注发生变化"))
            }
        })?;
        let mut output = match output {
            Writer::Csv(csv) => csv
                .into_inner()
                .map_err(|e| Error::new("io", e.to_string()))?,
            Writer::Json(mut output) => {
                output.write_all(b"]}\n")?;
                output
            }
        };
        output.flush()?;
        output.get_ref().sync_all()?;
        Ok(Export {
            path: target.to_string_lossy().into_owned(),
            count,
        })
    })();

    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}
enum Writer {
    Json(BufWriter<fs::File>),
    Csv(Box<csv::Writer<BufWriter<fs::File>>>),
}
fn csv_cell(value: &str) -> String {
    if value.starts_with(['\t', '\r', '\n'])
        || value
            .trim_start()
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
    {
        format!("'{value}")
    } else {
        value.into()
    }
}
impl From<csv::Error> for Error {
    fn from(err: csv::Error) -> Self {
        Self::new("encoding", err.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::new("encoding", err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rules::Rules, software::Catalog};

    #[test]
    fn spreadsheet_formula_prefixes_are_literal() {
        for cell in ["=1+1", " \t+1", "\nrandom", "＠SUM(1)"] {
            assert!(super::csv_cell(cell).starts_with('\''));
        }
        assert_eq!(super::csv_cell("C:\\目录"), "C:\\目录");
    }

    #[test]
    fn exports_structured_classification_in_both_formats() {
        let temp = TestDir::new("classification-report");
        let db = Db::open(temp.0.join("cache")).unwrap();
        let own = temp.0.clone();
        let info = db
            .call(move |conn| {
                let id = db::begin(conn, "C:\\", db::SOURCE, false, false, None)?;
                let catalog = Catalog::default();
                let rules = Rules::load(&catalog)?;
                let rows = vec![NativeRow {
                    path: r"C:\Windows\System32".into(),
                    bytes: None,
                    attributes: None,
                }];
                db::insert(conn, id, db::prepare("C:\\", rows, &rules, &own)?)?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
        let json_path = temp.0.join("report.json");
        let csv_path = temp.0.join("report.csv");
        assert_eq!(
            export(
                &db,
                info.id,
                info.revision,
                vec![],
                Format::Json,
                &json_path
            )
            .unwrap()
            .count,
            1
        );
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(json_path).unwrap()).unwrap();
        assert_eq!(
            json["directories"][0]["directory"]["attribution"]["systemScope"],
            "system_core"
        );
        assert_eq!(
            json["directories"][0]["directory"]["attribution"]["riskLevel"],
            "critical"
        );
        assert_eq!(
            export(&db, info.id, info.revision, vec![], Format::Csv, &csv_path)
                .unwrap()
                .count,
            1
        );
        let mut csv = csv::Reader::from_path(csv_path).unwrap();
        let headers = csv.headers().unwrap().clone();
        let row = csv.records().nth(1).unwrap().unwrap();
        for field in [
            "系统范围",
            "垃圾分类",
            "可删除性",
            "风险",
            "作用说明",
            "删除影响",
            "清理前提",
        ] {
            assert!(headers.iter().any(|title| title == field));
        }
        assert!(row.iter().any(|value| value.contains("do_not_delete")));
    }
}
