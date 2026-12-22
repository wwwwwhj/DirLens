use crate::{
    tree::Entry,
    worker::{Inspection, Work},
    zh::*,
};
use cpui::{IconName as Icon, Ui};
use dir_lens::{
    inspect,
    model::*,
    settings::{CustomMatchType, CustomRule},
};

pub enum Editor {
    Note(i64, u32, Annotation),
    Rule(Box<CustomRule>, String),
}

pub enum Action {
    Send(Work),
    Focus(i64, String),
    Retry,
    Draft,
}

fn rule(e: &Entry) -> CustomRule {
    let c = &e.info.classification;
    CustomRule {
        id: String::new(),
        enabled: true,
        software_name: e
            .info
            .candidates
            .first()
            .map(|s| s.name.clone())
            .unwrap_or_default(),
        software_category: c.software_category,
        match_type: CustomMatchType::PathPrefix,
        root: None,
        pattern: e.path.clone(),
        apply_to_children: e.id.is_some(),
        purpose: e.info.purpose,
        system_scope: c.system_scope,
        junk_class: c.junk_class,
        deletability: c.deletability,
        risk_level: c.risk_level,
        summary: c.summary.clone(),
        impact: c.impact.clone(),
        precondition: c.precondition.clone(),
        updated_at: 0,
    }
}

pub fn edit(ui: &mut Ui<'_>, editor: &mut Editor) -> Option<Work> {
    match editor {
        Editor::Note(id, rev, n) => {
            ui.heading("我的本地标注");
            ui.text("我确认的归属");
            ui.text_input(&mut n.owner).max_length(120).w_fill();
            ui.text("我确认的用途");
            let mut items = vec![(None, "未指定")];
            items.extend(PURPOSE.iter().map(|&(k, v)| (Some(k), v)));
            ui.select(&mut n.purpose, &items).w_fill();
            ui.text("备注");
            ui.textarea(&mut n.note).max_length(1000).w_fill().h(130);
            if ui.button("保存标注").primary().clicked() {
                n.ignored = false;
                return Some(Work::Save(*id, *rev, n.clone()));
            }
        }
        Editor::Rule(r, condition) => {
            ui.heading("维护软件解释");
            ui.text(&r.pattern).selectable();
            ui.checkbox(&mut r.enabled, "启用规则");
            ui.checkbox(&mut r.apply_to_children, "同时应用于子项");
            ui.text("软件名称");
            ui.text_input(&mut r.software_name).w_fill().max_length(120);
            ui.text("软件类别与用途");
            ui.select(&mut r.software_category, SOFTWARE_CATEGORY)
                .w_fill();
            ui.select(&mut r.purpose, PURPOSE).w_fill();
            ui.text("系统归属与分类");
            ui.select(&mut r.system_scope, SYSTEM_SCOPE).w_fill();
            ui.select(&mut r.junk_class, JUNK_CLASS).w_fill();
            ui.text("维护建议与风险");
            ui.select(&mut r.deletability, DELETABILITY).w_fill();
            ui.select(&mut r.risk_level, RISK_LEVEL).w_fill();
            ui.text("作用说明");
            ui.textarea(&mut r.summary).w_fill().h(76).max_length(1000);
            ui.text("删除影响与重建成本");
            ui.textarea(&mut r.impact).w_fill().h(76).max_length(1000);
            ui.text("维护条件（可选）");
            ui.textarea(condition).w_fill().h(68).max_length(1000);
            ui.text("保存后可重新识别当前快照。").muted();
            if ui.button("保存解释").primary().clicked() {
                r.precondition = (!condition.trim().is_empty()).then(|| condition.clone());
                return Some(Work::Rule(r.clone()));
            }
        }
    }
    None
}

fn metric(ui: &mut Ui<'_>, title: &str, value: impl std::fmt::Display) {
    ui.row().w_fill().children(|ui| {
        ui.text(title).muted();
        ui.spacer();
        ui.text(value).tabular_nums(true);
    });
}

fn share(ui: &mut Ui<'_>, title: &str, part: Option<&str>, total: Option<&str>) {
    let number = |s: &str| s.parse::<f64>().ok();
    if let Some((p, t)) = part
        .and_then(number)
        .zip(total.and_then(number))
        .filter(|(_, t)| *t > 0.)
    {
        let ratio = p / t;
        metric(
            ui,
            title,
            if ratio > 0. && ratio < 0.0001 {
                "<0.01%".into()
            } else {
                format!("{:.2}%", ratio * 100.)
            },
        );
        ui.progress(ratio.clamp(0., 1.)).w_fill();
    } else {
        metric(ui, title, "--");
    }
}

pub fn show(
    ui: &mut Ui<'_>,
    e: &Entry,
    snap: &Snapshot,
    data: Option<&Result<Box<Inspection>>>,
    editor: &mut Option<Editor>,
    locked: bool,
    unit: &dir_lens::settings::Unit,
) -> Option<Action> {
    let mut action = None;
    if let Some(form) = editor {
        ui.column().w_fill().gap(9).disabled(locked).children(|ui| {
            if let Some(work) = edit(ui, form) {
                action = Some(Action::Send(work));
            }
        });
        if matches!(form, Editor::Note(..)) && ui.button("暂存草稿").disabled(locked).clicked()
        {
            action = Some(Action::Draft);
        }
        if ui.button("取消编辑").disabled(locked).clicked() {
            *editor = None;
        }
        return action;
    }
    let full = data.and_then(|r| r.as_ref().ok());
    let detail = full.and_then(|x| x.detail.as_ref());
    let check = full.and_then(|x| x.runtime.as_ref());
    let runtime = check.and_then(|x| x.as_ref().ok());
    let info = detail.map_or(&e.info, |d| &d.directory.attribution);
    let c = &info.classification;
    let active = snap.require_current().is_ok();
    let theme = ui.theme();
    ui.row().w_fill().gap(8).children(|ui| {
        ui.icon(if e.id.is_some() {
            Icon::FolderOpen
        } else {
            Icon::FileText
        })
        .text_color(theme.accent)
        .size(22);
        ui.heading(&e.name).w_fill();
    });
    ui.text(&e.path).selectable().muted().text_sm();
    ui.flow().gap(5).children(|ui| {
        if c.system_scope != SystemScope::Unknown {
            ui.badge(label(SYSTEM_SCOPE, c.system_scope));
        }
        if c.junk_class != JunkClass::Unknown {
            ui.badge(label(JUNK_CLASS, c.junk_class));
        }
        ui.badge(label(DELETABILITY, c.deletability));
        ui.badge(format_args!("风险 {}", label(RISK_LEVEL, c.risk_level)));
    });
    let flags = inspect::decode_attributes(runtime.and_then(|r| r.attributes.raw).or(e.attrs));
    let mut tags = Vec::new();
    for (flag, name) in [
        (flags.cloud_placeholder, "云占位"),
        (flags.cloud_partial, "部分本地"),
        (flags.sparse, "稀疏"),
        (flags.compressed, "压缩"),
        (flags.reparse_point, "重解析点"),
        (flags.offline, "脱机"),
        (flags.hidden, "隐藏"),
        (flags.system, "系统"),
        (flags.readonly, "只读"),
    ] {
        if flag {
            tags.push(name);
        }
    }
    if !tags.is_empty() {
        ui.text(tags.join(" · ")).font_medium();
    }
    if let Some(tag) = runtime
        .and_then(|rt| rt.cache_dir_tag.as_ref())
        .filter(|t| t.valid)
    {
        ui.text(format_args!(
            "缓存标记 CACHEDIR.TAG  {}",
            tag.creator.as_deref().unwrap_or("")
        ));
    }
    let partial = e.state == "partial";
    ui.column()
        .w_fill()
        .bg(theme.background)
        .rounded(10)
        .p(12)
        .gap(6)
        .children(|ui| {
            metric(
                ui,
                if partial {
                    "已知占用下限"
                } else {
                    "逻辑占用"
                },
                amount(e.bytes.as_deref(), unit),
            );
            metric(
                ui,
                if partial {
                    "已计入字节"
                } else {
                    "精确字节"
                },
                e.bytes.as_deref().unwrap_or("--"),
            );
            if e.id.is_none() {
                metric(
                    ui,
                    "本地物理占用",
                    runtime
                        .and_then(|rt| rt.allocated_bytes.as_deref())
                        .map_or("未核实".to_string(), |b| amount(Some(b), unit)),
                );
            }
            let volume = snap.volume_used_bytes.as_deref();
            let part = if partial { None } else { e.bytes.as_deref() };
            share(
                ui,
                "占父目录",
                part,
                if e.parent.is_none() {
                    volume
                } else {
                    e.parent_bytes.as_deref()
                },
            );
            share(ui, "占磁盘已用", part, volume);
            metric(ui, "大小来源", size(e.state));
            metric(ui, "修改时间", date(e.modified));
        });
    ui.flow().gap(6).children(|ui| {
        if active
            && ui
                .button(if e.id.is_some() {
                    "打开目录"
                } else {
                    "打开所在目录"
                })
                .small()
                .disabled(locked)
                .clicked()
        {
            action = Some(Action::Send(Work::Open(e.id.or(e.parent))));
        }
        if let Some(id) = e.id
            && ui.button("聚焦此目录").small().disabled(locked).clicked()
        {
            action = Some(Action::Focus(id, e.path.clone()));
        }
        if let Some(x) = full
            && active
            && ui.button("维护软件解释").small().disabled(locked).clicked()
        {
            let r = x.rule.clone().unwrap_or_else(|| rule(e));
            let condition = r.precondition.clone().unwrap_or_default();
            *editor = Some(Editor::Rule(Box::new(r), condition));
        }
    });
    ui.text("作用说明").font_semibold();
    ui.text(&c.summary).selectable();
    ui.text("删除影响与重建成本").font_semibold();
    ui.text(&c.impact).selectable();
    ui.text("维护建议").font_semibold();
    match c.deletability {
        Deletability::DoNotDelete => {
            ui.text("请保留此项，避免手动删除或移动。")
                .text_color(theme.danger);
        }
        Deletability::OfficialToolOnly => {
            ui.text("请通过所属软件或系统提供的工具维护。");
        }
        _ if c.precondition.is_none() => {
            ui.text("请先核对用途和备份情况，无法确认时建议保留。");
        }
        _ => {}
    }
    if let Some(s) = &c.precondition {
        ui.text(s);
    }
    if flags.cloud_placeholder || flags.cloud_partial {
        ui.text("云端文件的逻辑大小不能用于推断本地可释放空间。");
    }
    if flags.reparse_point {
        ui.text("请先确认重解析点的真实目标，避免误操作。");
    }
    if !active {
        ui.text("当前快照只读，实时检查与标注暂不可用。").muted();
    } else if let Some(r) = runtime {
        if let Some(valid) = r.msi_verified {
            ui.text(if valid {
                "已核验 Windows Installer 文件头"
            } else {
                "文件头未核实，请人工确认"
            });
        }
        if r.process_check_incomplete {
            ui.text("进程检查不完整，无法确认程序是否退出。")
                .text_color(theme.danger);
        }
        if !r.active_processes.is_empty() {
            ui.text(format_args!(
                "请先退出活动进程　{}",
                r.active_processes.join("、")
            ))
            .text_color(theme.danger);
        }
        commands(ui, &r.commands);
    } else {
        let error = data
            .and_then(|r| r.as_ref().err())
            .or_else(|| check.and_then(|x| x.as_ref().err()));
        if let Some(err) = error {
            ui.text(format_args!("实时检查未完成 · {err}"))
                .text_color(theme.danger);
        } else if full.is_none() {
            ui.text("正在加载所选项…").muted();
        }
    }
    if active
        && data.is_some()
        && ui
            .button(if check.is_some() {
                "重新检测"
            } else {
                "检查关联进程与维护命令"
            })
            .small()
            .disabled(locked)
            .clicked()
    {
        action = Some(Action::Retry);
    }
    ui.separator();
    ui.text("关联软件与分类").font_semibold();
    ui.text(format_args!(
        "{} · {} · {}",
        label(SOFTWARE_CATEGORY, c.software_category),
        label(PURPOSE, info.purpose),
        label(LEVEL, info.purpose_level)
    ))
    .muted();
    for candidate in &info.candidates {
        let level = if candidate.level == Level::Heuristic
            && (candidate.id.starts_with("path:")
                || info.evidence.iter().any(|v| v.kind == "path_software"))
        {
            "路径识别"
        } else {
            label(LEVEL, candidate.level)
        };
        ui.text(format_args!("{} · {level}", candidate.name));
    }
    for conflict in &info.conflicts {
        ui.text(conflict).text_color(theme.danger);
    }
    ui.collapsible(format_args!("证据与观察  ·  {} 项", info.evidence.len()))
        .children(|ui| {
            if info.evidence.is_empty() {
                ui.text("当前没有可核对的证据。");
            }
            for v in &info.evidence {
                ui.text(evidence(&v.kind)).font_semibold();
                ui.text(&v.explanation).selectable();
                ui.text(format_args!("来源　{}", v.source))
                    .text_sm()
                    .selectable();
                ui.text(format_args!(
                    "版本　{}　{}",
                    v.version.as_deref().unwrap_or("--"),
                    date((v.observed > 0).then_some(v.observed as i64))
                ))
                .text_sm();
                ui.text(format_args!("范围　{}", v.scope))
                    .text_sm()
                    .selectable();
                ui.separator();
            }
        });
    if let Some(d) = detail {
        ui.text("我的本地标注").font_semibold();
        let saved = d.annotation.as_ref();
        if let Some(s) = saved {
            if s.needs_confirmation {
                ui.text("同路径历史标注，核对后请重新保存。");
            }
            let n = &s.annotation;
            ui.text(format_args!(
                "{} · {}",
                n.owner,
                n.purpose.map_or("用途未指定", |p| label(PURPOSE, p))
            ));
            ui.text(&n.note).selectable();
        }
        if active && ui.button("编辑标注").disabled(locked).clicked() {
            let n = saved.map(|s| s.annotation.clone()).unwrap_or(Annotation {
                note: String::new(),
                owner: String::new(),
                purpose: None,
                ignored: false,
            });
            *editor = Some(Editor::Note(
                d.directory.id,
                saved.map_or(0, |s| s.revision),
                n,
            ));
        }
    }
    action
}
pub fn commands(ui: &mut Ui<'_>, list: &[inspect::MaintenanceCommand]) {
    if !list.is_empty() {
        ui.text("官方维护命令 · 仅复制").font_semibold();
    }
    for cmd in list {
        ui.text(&cmd.label).font_medium();
        ui.text(if cmd.readonly {
            "只读检查"
        } else {
            "影响工具当前配置，范围可能超出此目录"
        })
        .muted();
        if cmd.needs_admin {
            ui.badge("需要管理员权限");
        }
        ui.text(&cmd.command).selectable();
        if ui.button("复制命令").small().icon(Icon::Copy).clicked() {
            ui.copy_text(&cmd.command);
        }
        ui.text(&cmd.note).text_sm();
    }
}
