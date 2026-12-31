use super::*;
use quick_xml::{Reader, XmlVersion, events::Event};
use rusqlite::OptionalExtension;

impl Resolver<'_> {
    pub(super) fn read_settings(
        &self,
        file: &Path,
        s: &Selector,
        component: bool,
    ) -> Result<Vec<PathBuf>> {
        let paths = Vec::new();
        let Some(parent) = file.parent().and_then(Path::to_str) else {
            return Ok(paths);
        };
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            return Ok(paths);
        };
        let search = parent.to_lowercase();
        if !in_scope(&self.snapshot.scope, file)
            || under_link(&search, self.links)
            || !valid_path_segment(name)
        {
            return Ok(paths);
        }
        let row:Option<(u64,u64)>=self.source.stored()?.conn.prepare_cached(
            "SELECT f.bytes,f.modified FROM directory d JOIN file f ON f.parent_id=d.id AND f.snapshot=d.snapshot
             WHERE d.snapshot=?1 AND d.search=?2 AND substr(d.search,-16)=substr(?2,-16)
             AND f.name=?3 COLLATE NOCASE AND f.bytes BETWEEN 1 AND 4194304 AND f.modified>0
             AND f.attrs & ?4=0 AND d.attrs & ?4=0 LIMIT 1")?
             .query_row(params![self.snapshot.id,search,name,self.special], |r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((size, modified)) = row else {
            return Ok(paths);
        };
        Ok(indexed_values(file, size, modified, s, component))
    }
}

pub(super) fn indexed_values(
    file: &Path,
    size: u64,
    modified: u64,
    s: &Selector,
    component: bool,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Some(data) = db::duplicates::read_settings(file, size, modified) else {
        return paths;
    };
    for value in values(&data, s) {
        let value = value.trim().trim_matches('"');
        if component {
            if valid_path_segment(value) {
                paths.push(value.into());
            }
            continue;
        }
        // 配置文件本身仍限本卷。其指向的路径必须再通过目标卷快照核验。
        if !valid_absolute_path(value) {
            continue;
        }
        if let Some(path) = Path::new(value).ancestors().nth(s.up) {
            paths.push(path.to_owned());
        }
    }
    paths
}

fn values(data: &[u8], s: &Selector) -> Vec<String> {
    if matches!(s.kind.as_str(), "db" | "download") {
        return database(data, &s.args).unwrap_or_default();
    }
    let text = if data.starts_with(&[0xff, 0xfe]) {
        String::from_utf16(
            &data[2..]
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .ok()
    } else {
        std::str::from_utf8(data)
            .ok()
            .map(|t| t.trim_start_matches('\u{feff}').to_owned())
    };
    let Some(text) = text else { return vec![] };
    if s.kind == "wechat" {
        return text.lines().take(1).map(str::to_owned).collect();
    }
    if s.kind == "qq" {
        return text
            .lines()
            .find_map(|l| l.strip_prefix("UserDataSavePath="))
            .map(str::to_owned)
            .into_iter()
            .collect();
    }
    let [key, attr] = s.args.as_slice() else {
        return vec![];
    };
    let result = match s.kind.as_str() {
        "ini" => {
            let mut active = false;
            return text
                .lines()
                .map(str::trim)
                .filter_map(|line| {
                    if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    {
                        active = key == "*" || section.eq_ignore_ascii_case(key);
                        return None;
                    }
                    let (k, v) = line.split_once('=')?;
                    (active && k.trim().eq_ignore_ascii_case(attr)).then(|| v.trim().to_owned())
                })
                .take(if key == "*" { 64 } else { 1 })
                .collect();
        }
        "json" => serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|json| {
                key.split('\\')
                    .try_fold(&json, |obj, k| obj.get(k))?
                    .as_str()
                    .map(String::from)
            }),
        "attributes" | "element" | "apk" => {
            return records(&text, key, attr, &s.kind).unwrap_or_default();
        }
        "xml" => xml_value(&text, key, attr),
        _ => None,
    };
    result.into_iter().collect()
}

// 只读取内置任务表指定的字段。目录和文件名必须来自同一条记录。
fn records(text: &str, key: &str, tail: &str, kind: &str) -> Option<Vec<String>> {
    let mut reader = Reader::from_str(text);
    let mut paths = vec![];
    let mut depth = 0u32;
    let mut folder = None;
    loop {
        let event = reader.read_event().ok()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                    if depth > 64 {
                        return None;
                    }
                }
                if kind == "element" {
                    let field = tag.name();
                    if (field.as_ref() == key || field.as_ref() == tail)
                        && matches!(event, Event::Start(_))
                    {
                        let value = reader.read_text(field).ok()?.into_inner();
                        depth -= 1;
                        if value.contains(['<', '&']) {
                            return None;
                        }
                        if tail.is_empty() {
                            paths.push(value.into_owned());
                        } else if field.as_ref() == key {
                            folder = Some((depth, PathBuf::from(value.as_ref())));
                        } else if let Some((level, path)) = folder.take()
                            && level == depth
                            && valid_path_segment(&value)
                        {
                            paths.push(path.join(value.as_ref()).to_string_lossy().into_owned());
                        }
                    }
                } else {
                    let (mut path, mut name) = (None, None);
                    for a in tag.attributes() {
                        let a = a.ok()?;
                        if a.key.as_ref() == key {
                            path = Some(
                                a.normalized_value(XmlVersion::Implicit1_0)
                                    .ok()?
                                    .into_owned(),
                            );
                        } else if !tail.is_empty() && a.key.as_ref() == tail {
                            name = Some(
                                a.normalized_value(XmlVersion::Implicit1_0)
                                    .ok()?
                                    .into_owned(),
                            );
                        }
                    }
                    if let Some(path) = path {
                        if kind == "apk" {
                            let app = path.replace('.', "_");
                            let suffix = name.map(|s| format!("_{s}")).unwrap_or_default();
                            let file = format!("game_{app}{suffix}.apk");
                            if !valid_path_segment(&file) {
                                return None;
                            }
                            paths.push(file);
                        } else if tail.is_empty() {
                            paths.push(path);
                        } else if let Some(name) = name.filter(|v| valid_path_segment(v)) {
                            paths.push(Path::new(&path).join(name).to_string_lossy().into_owned());
                        }
                    }
                }
                if paths.len() == 64 {
                    return (kind != "apk").then_some(paths);
                }
            }
            Event::End(_) => {
                if folder.as_ref().is_some_and(|(level, _)| *level == depth) {
                    folder = None;
                }
                depth = depth.checked_sub(1)?;
            }
            Event::Eof => return (depth == 0).then_some(paths),
            Event::DocType(_) => return None,
            _ => {}
        }
    }
}

fn xml_value(text: &str, key: &str, attr: &str) -> Option<String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let parts = key.split('\\').collect::<Vec<_>>();
    let mut stack = Vec::new();
    let mut content = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                if stack.len() >= 64 || stack == parts {
                    return None;
                }
                stack.push(tag.name().into_inner().to_owned());
                if stack == parts && !attr.is_empty() {
                    for a in tag.attributes() {
                        let a = a.ok()?;
                        if a.key.as_ref() == attr {
                            return Some(
                                a.normalized_value(XmlVersion::Implicit1_0)
                                    .ok()?
                                    .into_owned(),
                            );
                        }
                    }
                }
            }
            Event::End(_) if stack == parts => return (!content.is_empty()).then_some(content),
            Event::End(_) => {
                stack.pop()?;
            }
            Event::Text(t) if stack == parts && attr.is_empty() => {
                content.push_str(&t.into_inner())
            }
            Event::CData(t) if stack == parts && attr.is_empty() => content.push_str(t.as_ref()),
            Event::GeneralRef(_) if stack == parts => return None,
            Event::Eof | Event::DocType(_) => return None,
            _ => {}
        }
    }
}

// 只查快照中登记的小型设置库的内存副本。拒绝视图、虚表和原始 SQL。
fn database(data: &[u8], args: &[String]) -> rusqlite::Result<Vec<String>> {
    let (column, table, key, value, tail) = match args {
        [column, table, key, value] => (column, table, key.as_str(), value.as_str(), ""),
        [column, table] => (column, table, "", "", ""),
        [column, table, tail] => (column, table, "", "", tail.as_str()),
        _ => return Ok(vec![]),
    };
    if !data.starts_with(b"SQLite format 3\0")
        || [column.as_str(), table.as_str(), key, tail]
            .iter()
            .any(|s| !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return Ok(vec![]);
    }
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact(rusqlite::MAIN_DB, data, data.len(), true)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    if !db.prepare("SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1 COLLATE NOCASE AND type='table'")?.exists([table])? {
        return Ok(vec![]);
    }
    let predicate = if key.is_empty() {
        "?1=''".into()
    } else {
        format!("\"{key}\"=?1")
    };
    let select = if tail.is_empty() {
        format!("t.\"{column}\"")
    } else {
        format!("t.\"{column}\", t.\"{tail}\"")
    };
    let mut stmt = db.prepare(&format!(
        "SELECT {select} FROM main.\"{table}\" t WHERE {predicate} LIMIT 64"
    ))?;
    let mut rows = stmt.query([value])?;
    let mut paths = vec![];
    while let Some(row) = rows.next()? {
        let Ok(mut path) = row.get::<_, String>(0) else {
            continue;
        };
        if !tail.is_empty() {
            let Ok(name) = row.get::<_, String>(1) else {
                continue;
            };
            if !valid_path_segment(&name) || (!path.ends_with('\\') && tail != "filename") {
                continue;
            }
            if table == "TaskBase"
                && ["local\\temp", "local setting\\temp"]
                    .iter()
                    .any(|t| path.to_lowercase().contains(t))
            {
                continue;
            }
            if !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(&name);
        }
        paths.push(path);
    }
    Ok(paths)
}

#[test]
fn cleanup_settings_read_only_named_fields() {
    let read = |data: &[u8], kind: &str, key: &str, attr: &str| {
        values(
            data,
            &Selector {
                kind: kind.into(),
                args: vec![key.into(), attr.into()],
                ..Default::default()
            },
        )
    };
    assert_eq!(read(b"[a]\nid=a\n[b]\nid=b", "ini", "*", "id"), ["a", "b"]);
    assert_eq!(read(b"D:\\Chat\r\nother", "wechat", "", ""), [r"D:\Chat"]);
    assert_eq!(
        read(b"Other=x\nUserDataSavePath=E:\\QQ\r\n", "qq", "", ""),
        [r"E:\QQ"]
    );
    assert_eq!(
        read(
            br#"{"paths":{"cache":"C:\\Temp"}}"#,
            "json",
            r"paths\cache",
            ""
        ),
        [r"C:\Temp"]
    );
    assert_eq!(
        read(br#"<a><b path="ok"/></a>"#, "xml", r"a\b", "path"),
        ["ok"]
    );
    assert!(read(b"<a>C:\\one&amp;two</a>", "xml", "a", "").is_empty());
    let list = br#"<tasks><task dir="C:\Downloads" name="a.exe"/><task dir="C:\Other"/><task name="b.exe"/></tasks>"#;
    assert_eq!(
        read(list, "attributes", "dir", "name"),
        [r"C:\Downloads\a.exe"]
    );
    assert_eq!(
        read(br"<a><file>C:\a.exe</file></a>", "element", "file", ""),
        [r"C:\a.exe"]
    );
    let tasks = br"<list><a><dir>C:\Other</dir></a><a><name>a.exe</name></a><a><dir>C:\New</dir><name>b.exe</name></a></list>";
    assert_eq!(read(tasks, "element", "dir", "name"), [r"C:\New\b.exe"]);
    assert_eq!(
        read(
            br#"<pkg name="demo.app" version="5"/>"#,
            "apk",
            "name",
            "version"
        ),
        ["game_demo_app_5.apk"]
    );
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE config(k TEXT,v TEXT); INSERT INTO config VALUES ('a','one'),('b','two'); CREATE VIEW indirect AS SELECT * FROM config;").unwrap();
    conn.execute_batch(
        r"CREATE TABLE task(save_path TEXT,name TEXT);
        INSERT INTO task VALUES ('C:\Downloads\', 'a.ipa'), ('C:\Downloads\', '..\b.ipa');",
    )
    .unwrap();
    let bytes = conn.serialize(rusqlite::MAIN_DB).unwrap();
    assert_eq!(
        database(&bytes, &["save_path", "task", "name"].map(String::from)).unwrap(),
        [r"C:\Downloads\a.ipa"]
    );
    for (name, expected) in [
        ("config", vec!["two"]),
        ("indirect", vec![]),
        ("config; SELECT", vec![]),
    ] {
        let args = ["v", name, "k", "b"].map(String::from);
        assert_eq!(database(&bytes, &args).unwrap(), expected);
    }
}
