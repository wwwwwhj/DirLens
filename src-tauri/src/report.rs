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
                "目录证据 JSON",
                "标注 JSON",
                "报告元数据 JSON",
            ])?;
            csv.write_record(["", "", "", "", "", "", &meta.to_string()])?;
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
                    csv.write_record([
                        csv_cell(&d.path),
                        d.bytes.clone().unwrap_or_default(),
                        d.size_state.into(),
                        serde_json::to_string(&d.attribution.purpose)?,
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
    #[test]
    fn spreadsheet_formula_prefixes_are_literal() {
        for cell in ["=1+1", " \t+1", "\nrandom", "＠SUM(1)"] {
            assert!(super::csv_cell(cell).starts_with('\''));
        }
        assert_eq!(super::csv_cell("C:\\目录"), "C:\\目录");
    }
}
