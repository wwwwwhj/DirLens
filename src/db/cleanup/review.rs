use super::{Connection, HashSet, Path, Rules, under_link};
use crate::{db, model::*};
use rusqlite::params;

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn dated(name: &str, prefix: &str, suffix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .is_some_and(|s| s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
}

pub(super) fn block(name: &str, _: Option<u64>) -> bool {
    matches!(name, "data_0" | "data_1" | "data_2" | "data_3")
        || name.strip_prefix("f_").is_some_and(|s| hex(s, 6))
}

fn shader(name: &str, age: Option<u64>) -> bool {
    name == "index" || block(name, age)
}

fn qq_stem(stem: &str) -> bool {
    stem.len() == 23 && stem.bytes().all(|b| b.is_ascii_graphic() && b != b'.')
}

// 仅匹配指定目录的直接文件。年龄按快照完成时的整天数计算，未知时间不能通过年龄条件。
type Filter = fn(&str, Option<u64>) -> bool;
const RULES: &[(&str, &str, Filter)] = &[
    (
        r"ProgramData\Intel\GCC",
        "Intel 显卡控制中心服务日志",
        |n, _| dated(n, "gcc_svc_log_", ".txt"),
    ),
    (r"ProgramData\NVIDIA", "NVIDIA 运行日志", |n, _| {
        matches!(n, "displaysessioncontainer2.log" | "nvcdispcoreplugin.log")
            || n.strip_prefix("messagebus_")
                .and_then(|s| s.strip_suffix(".log.0"))
                .and_then(|s| s.split_once("_0x"))
                .is_some_and(|(pid, addr)| {
                    !pid.is_empty()
                        && pid.bytes().all(|b| b.is_ascii_digit())
                        && (1..=16).contains(&addr.len())
                        && addr.bytes().all(|b| b.is_ascii_hexdigit())
                })
    }),
    (
        r"ProgramData\Lenovo\devicecenter\cache",
        "联想设备中心缓存块",
        block,
    ),
    (
        r"ProgramData\Lenovo\LeAppStore\LStoreSoftsCache",
        "联想应用商店软件列表数据",
        |n, _| {
            matches!(
                n,
                "bizp.dat" | "dltd" | "dytiled" | "lsp.dat" | "pac.dat" | "pacd.d" | "soft.txt"
            )
        },
    ),
    (
        r"ProgramData\Microsoft\EdgeUpdate\Log",
        "Edge 更新日志",
        |n, _| matches!(n, "microsoftedgeupdate.log" | "microsoftedgeupdate.log.bak"),
    ),
    (
        r"LocalLowAppData\Intel\ShaderCache",
        "Intel 着色器缓存",
        |n, _| hex(n, 64),
    ),
    (
        r"LocalAppData\Steam\htmlcache\GraphiteDawnCache",
        "Steam 图形缓存",
        shader,
    ),
    (
        r"LocalAppData\Steam\htmlcache\ShaderCache",
        "Steam 着色器缓存",
        shader,
    ),
    (
        r"LocalAppData\Packages\Microsoft.WindowsStore_8wekyb3d8bbwe\LocalState\EBWebView\GrShaderCache",
        "微软商店 WebView 着色器缓存",
        block,
    ),
    (
        r"LocalAppData\Packages\Microsoft.MicrosoftOfficeHub_8wekyb3d8bbwe\LocalState\EBWebView\GrShaderCache",
        "Office WebView 着色器缓存",
        block,
    ),
    (
        r"LocalAppData\Microsoft\Windows\Windows Anytime Upgrade",
        "Windows 升级日志",
        |n, _| matches!(n, "upgrade.log" | "upgrade_dism.log"),
    ),
    (
        r"LocalAppData\Microsoft\CLR_v4.0",
        ".NET 原生映像生成日志",
        |n, _| n == "ngen.log",
    ),
    (
        r"LocalAppData\Microsoft\CLR_v4.0_32",
        ".NET 原生映像生成日志",
        |n, _| n == "ngen.log",
    ),
    (
        r"LocalAppData\WeGame\WeGameMiniLoader(55555)\logs",
        "WeGame 更新日志",
        |n, _| {
            n.strip_prefix("wegameminiloader.exe")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 15
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d_%H%M%S").is_ok()
                })
        },
    ),
    (
        r"RoamingAppData\Netease\UU",
        "网易 UU 运行日志",
        |n, _| matches!(n, "uu.log" | "uu_proxy.log"),
    ),
    (
        r"RoamingAppData\Tencent\Yuanbao\global\logs",
        "腾讯元宝 QUIC 日志",
        |n, _| {
            n.strip_prefix("quic_")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit()))
        },
    ),
    (r"RoamingAppData\Tencent\logs", "QQ 音乐日志", |n, _| {
        matches!(n, "qqmusic.tlg" | "qqmusicagent.tlg")
    }),
    (
        r"RoamingAppData\Tencent\TXSSO\SetupLogs",
        "腾讯登录组件安装日志",
        |n, _| matches!(n, "nsis.log" | "setuplog.log"),
    ),
    (
        r"RoamingAppData\Tencent\QQTempSys",
        "QQ 临时表情文件，至少 7 天，可能含个人内容",
        |n, age| {
            age.is_some_and(|days| days >= 7)
                && n.rsplit_once('.').is_some_and(|(stem, ext)| {
                    (qq_stem(stem) || hex(stem, 32))
                        && (matches!(ext, "jpg" | "gif" | "png" | "bmp" | "xml")
                            || ext.strip_prefix("avif").is_some_and(|s| {
                                (4..=5).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
                            }))
                })
        },
    ),
    (
        r"RoamingAppData\Tencent\Users\{number}\QQ\WinTemp",
        "QQ 账号临时文件，可能含个人内容",
        |n, _| n.strip_suffix(".hc").is_some_and(qq_stem),
    ),
    (
        r"RoamingAppData\QQ_guild\undefined\nt_data\emoji\emoji-resource",
        "QQ 内置表情资源包",
        |n, _| {
            matches!(
                n,
                "emoji_res.zip"
                    | "face_config_json.zip"
                    | "qlottie.zip"
                    | "qsvg.zip"
                    | "sysface_res.zip"
            )
        },
    ),
    (
        r"RoamingAppData\Lenovo\LUDP",
        "联想组件运行日志",
        |n, _| {
            n.strip_suffix(".log")
                .and_then(|s| s.split_once('_'))
                .is_some_and(|(app, key)| {
                    app.len() == 12
                        && app.bytes().all(|b| b.is_ascii_alphanumeric())
                        && hex(key, 32)
                })
        },
    ),
    (
        r"RoamingAppData\Sangfor\aTrust\AppCache\Cache",
        "aTrust 缓存块",
        block,
    ),
    (
        r"RoamingAppData\leidian9\cache",
        "雷电模拟器图片缓存",
        |n, _| {
            n.strip_prefix("httpsimg_ldmnq_commngtimgprod")
                .and_then(|s| s.strip_suffix("_png"))
                .is_some_and(|s| hex(s, 32))
        },
    ),
    (
        r"RoamingAppData\plogs\{number}",
        "带时间戳的 pass 运行日志",
        |n, _| {
            n.strip_prefix("pass")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 14
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d%H%M%S").is_ok()
                })
        },
    ),
    (
        r"RoamingAppData\DongleClient\log",
        "DongleClient 运行日志",
        |n, _| {
            n.strip_prefix("dongleclient-")
                .and_then(|s| s.strip_suffix(".log"))
                .and_then(|s| s.split_once('-'))
                .is_some_and(|(time, pid)| {
                    time.len() == 17
                        && chrono::NaiveDateTime::parse_from_str(time, "%Y%m%d_%H_%M_%S").is_ok()
                        && (1..=10).contains(&pid.len())
                        && pid.bytes().all(|b| b.is_ascii_digit())
                })
        },
    ),
    (
        r"UserProfile\logs",
        "用户目录下的 sp.log 日志",
        |n, _| n == "sp.log",
    ),
    (
        r"RoamingAppData\XMind\workspace-cathy\.metadata",
        "XMind 工作区日志",
        |n, _| n == ".log",
    ),
    (
        r"RoamingAppData\Apple Computer\Logs",
        "Apple 组件运行日志",
        |n, _| {
            n.strip_prefix("asl.")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 13
                        && chrono::NaiveDateTime::parse_from_str(s, "%H%M%S_%d%m%y").is_ok()
                })
        },
    ),
    (
        r"ProgramData\Oray\SunloginClientLite\log",
        "向日葵客户端驱动日志",
        |n, _| {
            n.strip_prefix("driver.")
                .and_then(|s| s.strip_suffix(".log"))
                .is_some_and(|s| {
                    s.len() == 15
                        && chrono::NaiveDateTime::parse_from_str(s, "%Y%m%d-%H%M%S").is_ok()
                })
        },
    ),
    (r"UserProfile\logs\nacos", "Nacos 配置日志", |n, _| {
        n == "config.log"
    }),
    (r"UserProfile\logs\chiner", "CHINER 运行日志", |n, _| {
        dated(n, "runtime-", ".log")
    }),
];

pub(super) fn excluded(at: &Attribution) -> bool {
    at.classification.system_scope == SystemScope::SystemCore
        || at.classification.deletability == Deletability::DoNotDelete
        || !at.conflicts.is_empty()
        || at.evidence.iter().any(|e| e.kind == "custom_rule")
}

pub(super) const CHILD_NAMES: &str =
    "SELECT a.name FROM directory d JOIN directory a ON a.parent_id=d.id
     WHERE d.snapshot=?1 AND a.snapshot=?1 AND d.search=?2
     AND substr(d.search,-16)=substr(?2,-16)";

pub(super) fn scan(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    candidates: &[Directory],
    links: &HashSet<String>,
    special: u32,
    xml: Option<&Path>,
) -> Result<(Vec<FileEntry>, Option<super::XmlReview>)> {
    let mut result = Vec::new();
    if !db::has_files(conn, id)? {
        if xml.is_some() {
            return Err(Error::new(
                "rules",
                "使用 XML 核对文件需要完整文件索引，请重新采集快照。",
            ));
        }
        return Ok((result, None));
    }
    let finished = db::snapshot(conn, id)?.finished;
    let covered: HashSet<_> = candidates.iter().map(|d| d.path.to_lowercase()).collect();
    let mut filters = std::collections::BTreeMap::new();
    for &(pattern, label, accepts) in RULES {
        let (root, relative) = pattern.split_once('\\').unwrap();
        let Some(base) = rules.scan_root(root) else {
            continue;
        };
        let target = base.join(relative).to_string_lossy().to_lowercase();
        if let Some((users, rest)) = target.split_once(r"\{number}") {
            // 只展开快照内的数字账号，不能将任意同名 WinTemp 当作 QQ 数据。
            let mut accounts = conn.prepare_cached(CHILD_NAMES)?;
            let mut rows = accounts.query(params![id, users])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                if (5..=12).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_digit()) {
                    filters.insert(format!(r"{users}\{name}{rest}"), (label, accepts));
                }
            }
        } else {
            filters.insert(target, (label, accepts));
        }
    }
    let (count, extra) = match xml {
        Some(file) => super::xml::load(conn, id, rules, file)?,
        None => Default::default(),
    };
    let mut external = xml.map(|_| super::XmlReview {
        paths: count,
        files: Vec::new(),
    });
    // 同一目录已有内置条件时，外部规则不能放宽文件名或年龄限制。
    let paths: Vec<_> = filters
        .keys()
        .chain(extra.keys().filter(|p| !filters.contains_key(*p)))
        .filter(|p| !under_link(p, links) && !under_link(p, &covered))
        .cloned()
        .collect();
    let dirs = db::find_directories_by_searches(conn, id, &paths)?;
    let mut stmt = conn.prepare(
        "SELECT name,bytes,modified,attrs FROM file
         WHERE snapshot=?1 AND parent_id=?2 AND bytes>0 AND (attrs & ?3)=0",
    )?;
    for dir in dirs {
        let key = dir.path.to_lowercase();
        let builtin = filters.get(&key);
        let imported = extra.get(&key);
        let parent = Path::new(&dir.path);
        if excluded(&dir.attribution) || excluded(&rules.explain(parent, dir.attributes)) {
            continue;
        }
        let mut rows = stmt.query(params![id, dir.id, special])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let modified: Option<i64> = row.get(2)?;
            let days = modified
                .filter(|&t| t > 0)
                .and_then(|t| finished?.checked_sub(t as u64))
                .map(|ms| ms / 86_400_000);
            if name.contains(['\\', '/', ':']) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let (label, output) = if let Some(&(label, accepts)) = builtin {
                if !accepts(&lower, days) {
                    continue;
                }
                (label, &mut result)
            } else if let (Some(entries), Some(report)) = (imported, &mut external) {
                let Some(label) = entries.iter().find_map(|(kind, _)| kind.matches(&lower)) else {
                    continue;
                };
                if report.files.len() >= 20_000 {
                    return Err(Error::new(
                        "limits",
                        "XML 匹配的文件超过 2 万个，请缩小规则范围。",
                    ));
                }
                (label, &mut report.files)
            } else {
                continue;
            };
            let path = parent.join(&name);
            let attributes = row.get(3)?;
            let mut attribution = rules.explain_file(&path, attributes);
            if excluded(&attribution) {
                continue;
            }
            let c = &mut attribution.classification;
            c.summary = label.into();
            c.deletability = Deletability::Unknown;
            c.impact = "可能影响应用运行、问题排查或个人数据。请保留原文件。".into();
            c.precondition = Some("仅按文件名和快照元数据匹配，不计入候选目录。".into());
            output.push(FileEntry {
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
    Ok((result, external))
}
