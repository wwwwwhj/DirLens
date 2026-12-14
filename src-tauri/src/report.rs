use crate::{
    db::{self, Db},
    model::*,
};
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
// 旧接口用空数组代表全快照。文件有独立的参数类型，不能回落到这个默认值。
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Selection {
    Directories(Vec<i64>),
    File(FileSelection),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileSelection {
    pub parent_id: Option<i64>,
    pub path: String,
    pub sort: FileSort,
    pub offset: u32,
}

#[derive(Debug, Serialize)]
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
    if selected.iter().any(|&node| node <= 0) {
        return Err(Error::new("node_missing", "无效的目录编号"));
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
    write_report(target, |output| {
        let meta = serde_json::json!({"snapshot": info, "coverage": db::COVERAGE, "reportedAt": now(), "selection": if all { "snapshot" } else { "selected" }});
        let mut count = 0;
        let mut last = 0;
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
            let requested = if all {
                None
            } else {
                Some(
                    selected
                        .iter()
                        .copied()
                        .filter(|&node| node > last)
                        .take(64)
                        .collect::<Vec<_>>(),
                )
            };
            if requested.as_ref().is_some_and(Vec::is_empty) {
                break;
            }
            let rows = db.read(move |conn| {
                db::report_batch(conn, id, revision, last, requested.as_deref())
            })?;
            if rows.is_empty() {
                break;
            }
            for (d, annotation) in rows {
                last = d.id;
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
        let output = match output {
            Writer::Csv(csv) => csv
                .into_inner()
                .map_err(|e| Error::new("io", e.to_string()))?,
            Writer::Json(mut output) => {
                output.write_all(b"]}\n")?;
                output
            }
        };
        Ok((output, count))
    })
}

pub fn export_file(
    service: &crate::service::Service,
    id: i64,
    revision: u32,
    selected: FileSelection,
    format: Format,
    target: &Path,
) -> Result<Export> {
    // 文件来自实时索引。保存对话框打开期间排序位置可能已经变化，必须核对路径。
    let page =
        service.directory_files(id, selected.parent_id, selected.sort, selected.offset, 1)?;
    let file = page
        .rows
        .into_iter()
        .next()
        .filter(|row| row.path == selected.path)
        .ok_or_else(|| Error::new("file_changed", "文件列表已变化，请刷新后重新选择文件"))?;
    let info = service.db.call(move |conn| db::snapshot(conn, id))?;
    if !info.current || info.state != "complete" || info.revision != revision {
        return Err(Error::new("snapshot_stale", "快照已变化，请重新选择文件"));
    }
    write_report(target, |mut output| {
        match format {
            Format::Json => {
                let data = serde_json::json!({
                    "metadata": {"snapshot": info, "selection": "file", "reportedAt": now(),
                        "coverage": "所选文件的实时索引信息，不包含文件内容。"},
                    "files": [file]
                });
                serde_json::to_writer(&mut output, &data)?;
            }
            Format::Csv => {
                let mut csv = csv::Writer::from_writer(&mut output);
                let class = &file.attribution.classification;
                csv.write_record([
                    "文件路径",
                    "索引逻辑大小（字节）",
                    "大小状态",
                    "作用说明",
                    "删除影响",
                    "文件证据 JSON",
                ])?;
                csv.write_record([
                    csv_cell(&file.path),
                    file.bytes.unwrap_or_default(),
                    file.size_state.to_owned(),
                    csv_cell(&class.summary),
                    csv_cell(&class.impact),
                    serde_json::to_string(&file.attribution)?,
                ])?;
                csv.flush()?;
            }
        }
        Ok((output, 1))
    })
}

pub(crate) fn local_folder(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // 映射网络盘也有盘符。仅接受可移动、本机固定卷和 RAM 盘。
    matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
}

fn write_report(
    target: &Path,
    write: impl FnOnce(BufWriter<fs::File>) -> Result<(BufWriter<fs::File>, u32)>,
) -> Result<Export> {
    let parent = target
        .parent()
        .ok_or_else(|| Error::new("export_target", "请选择本机报告目录"))?;
    // 同时核对实际解析后的目录，避免通过联接点写入网络路径。
    if !local_folder(parent) || !local_folder(&fs::canonicalize(parent)?) {
        return Err(Error::new(
            "export_target",
            "报告包含本机路径和标注，请选择本地驱动器，不能保存到网络位置",
        ));
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|e| Error::new("export_target", format!("报告需要新的本地文件名 ({e})")))?;

    let result = (|| {
        let (mut output, count) = write(BufWriter::new(file))?;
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
    fn single_file_export_checks_the_index_and_never_expands_to_all() {
        let temp = TestDir::new("file-report");
        let service =
            crate::service::Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        let info = service
            .db
            .call(|conn| {
                let id = db::begin(conn, "C:\\", db::SOURCE, false, false, None)?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
        let save = |offset, format: Format| {
            let selection = serde_json::from_value(serde_json::json!({
                "parentId": null, "path": "C:\\b.bin", "offset": offset, "sort": "NAME_ASC"
            }))
            .unwrap();
            let Selection::File(file) = selection else {
                panic!("文件不能解释为目录列表")
            };
            let target = temp.0.join(format!("single.{}", format.extension()));
            export_file(&service, info.id, info.revision, file, format, &target).map(|_| target)
        };
        assert_eq!(save(0, Format::Json).unwrap_err().code, "file_changed");
        let output = save(1, Format::Json).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
        assert_eq!(data["metadata"]["selection"], "file");
        assert_eq!(data["files"].as_array().unwrap().len(), 1);
        assert_eq!(data["files"][0]["path"], "C:\\b.bin");
        assert!(data.get("directories").is_none());
        let output = save(1, Format::Csv).unwrap();
        let mut csv = csv::Reader::from_path(output).unwrap();
        let rows = csv
            .records()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(&rows[0][0], "C:\\b.bin");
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
                    modified: None,
                }];
                db::insert(
                    conn,
                    id,
                    db::prepare("C:\\", rows, &rules, &[own.as_path()])?,
                )?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
        let json_path = temp.0.join("report.json");
        let csv_path = temp.0.join("report.csv");
        let id = info.id;
        let node = db
            .call(move |conn| {
                let entry = db::find_directory(conn, id, r"C:\Windows\System32")?;
                db::save_annotation(
                    conn,
                    id,
                    entry.id,
                    0,
                    Annotation {
                        owner: String::new(),
                        purpose: None,
                        ignored: false,
                        note: "已核对".into(),
                    },
                    None,
                )?;
                Ok(entry.id)
            })
            .unwrap();
        let info = db.call(move |conn| db::snapshot(conn, id)).unwrap();
        assert_eq!(
            export(
                &db,
                id,
                info.revision,
                vec![node + 1],
                Format::Json,
                &json_path
            )
            .unwrap_err()
            .code,
            "node_missing"
        );
        assert!(!json_path.exists());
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
            json["directories"][0]["annotation"]["annotation"]["note"],
            "已核对"
        );
        assert_eq!(
            json["directories"][0]["directory"]["attribution"]["systemScope"],
            "system_core"
        );
        assert_eq!(
            json["directories"][0]["directory"]["attribution"]["riskLevel"],
            "critical"
        );
        assert_eq!(
            export(
                &db,
                info.id,
                info.revision,
                vec![node],
                Format::Csv,
                &csv_path
            )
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
