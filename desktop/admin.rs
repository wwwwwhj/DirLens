use crate::{Editor, Lens, Task, Work, inspector, zh::*};
use cpui::Ui;
use dir_lens::{
    model::*,
    rules,
    service::{AppData, Service},
    settings::{CustomMatchType, CustomRule},
    storage::DataDirProposal,
};
use rfd::FileDialog;
use std::{
    fs::File,
    io::{Read, Write},
};

pub enum Request {
    Remove(i64, u32),
    Clear,
    List,
    Delete(String),
    PickImport,
    Import(String, bool),
    Export,
    Test(String, bool),
    Status,
    PickFolder,
    DefaultFolder,
    Schedule(Option<String>),
    Cancel,
}
pub enum Reply {
    Refresh,
    Rules(RuleBook),
    Message(String),
    Changed(String),
    Import(String, usize),
    Test(Box<Attribution>),
    Status(Box<AppData>),
    Proposal(DataDirProposal),
}
pub struct RuleBook {
    version: String,
    builtin: Vec<serde_json::Value>,
    custom: Vec<CustomRule>,
}
pub enum Confirm {
    Remove(i64, u32),
    Clear,
    Discard(usize),
    Delete(String, String),
    Import(String, usize, bool),
    Migrate(DataDirProposal),
}
#[derive(Default)]
pub struct Admin {
    pub snapshots: Vec<Snapshot>,
    full: Option<serde_json::Value>,
    pub section: u8,
    pub confirm: Option<Confirm>,
    pub rules: Option<RuleBook>,
    builtin: bool,
    filter: String,
    pub(super) path: String,
    file: bool,
    outcome: Option<Box<Attribution>>,
    data: Option<Box<AppData>>,
}
pub fn handle(svc: &Service, action: Request) -> Result<Reply> {
    let store = &svc.preferences;
    let dialog = || FileDialog::new().add_filter("JSON", &["json"]);
    let cancelled = || Ok(Reply::Message("已取消".into()));
    Ok(match action {
        Request::Remove(id, revision) => {
            svc.remove_snapshot(id, revision)?;
            Reply::Refresh
        }
        Request::Clear => {
            svc.clear()?;
            Reply::Refresh
        }
        Request::List => {
            let all = svc.explanation_rules()?;
            Reply::Rules(RuleBook {
                version: all.rule_version,
                custom: all.custom,
                builtin: all
                    .builtin
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<std::result::Result<_, _>>()?,
            })
        }
        Request::Delete(id) => {
            store.delete_rule(&id)?;
            Reply::Changed("规则已删除".into())
        }
        Request::PickImport => {
            let Some(path) = dialog().pick_file() else {
                return cancelled();
            };
            let mut input = String::new();
            let max = 32 * 1024 * 1024;
            File::open(path)?.take(max + 1).read_to_string(&mut input)?;
            if input.len() > max as usize {
                return Err(Error::new("limits", "规则文件超过 32 MiB"));
            }
            let text = input.trim_start_matches('\u{feff}');
            let v: serde_json::Value = serde_json::from_str(text)?;
            let n = v
                .as_array()
                .or_else(|| v["rules"].as_array())
                .map_or(0, Vec::len);
            if !(1..=2000).contains(&n) {
                return Err(Error::new(
                    "limits",
                    "请选择包含 1 至 2000 条规则的 JSON 文件",
                ));
            }
            // 确认后只使用预览时读取的内容，后端仍会执行完整校验。
            Reply::Import(text.to_owned(), n)
        }
        Request::Import(text, replace) => {
            let result = store.import_rules(&text, replace)?;
            Reply::Changed(format!(
                "已导入 {} 条，共 {} 条自定义规则",
                result.imported, result.total
            ))
        }
        Request::Export => {
            let Some(path) = dialog().set_file_name("dir-lens-rules.json").save_file() else {
                return cancelled();
            };
            let json = store.export_rules()?;
            let mut out = File::create_new(path).map_err(|e| {
                Error::new("export", format!("无法新建文件，请选择未使用的文件名。{e}"))
            })?;
            out.write_all(json.as_bytes())?;
            out.sync_all()?;
            Reply::Message("已导出自定义规则".into())
        }
        Request::Test(path, file) => Reply::Test(Box::new(svc.test_path_explanation(&path, file)?)),
        Request::Status => Reply::Status(Box::new(svc.data_status())),
        Request::PickFolder => {
            let Some(p) = FileDialog::new()
                .set_title("选择用于存放 目录镜 数据的文件夹")
                .pick_folder()
            else {
                return cancelled();
            };
            Reply::Proposal(svc.propose_data_dir(p)?)
        }
        Request::DefaultFolder => {
            Reply::Proposal(svc.propose_data_dir(svc.data_status().config_path.into())?)
        }
        Request::Schedule(target) => {
            Reply::Status(Box::new(svc.schedule_data_dir_migration(target, true)?))
        }
        Request::Cancel => Reply::Status(Box::new(svc.cancel_data_dir_migration()?)),
    })
}
pub fn blank() -> CustomRule {
    CustomRule {
        id: String::new(),
        enabled: true,
        software_name: String::new(),
        software_category: SoftwareCategory::Unknown,
        match_type: CustomMatchType::PathPrefix,
        root: None,
        pattern: String::new(),
        apply_to_children: true,
        purpose: Purpose::Unknown,
        system_scope: SystemScope::ThirdParty,
        junk_class: JunkClass::Unknown,
        deletability: Deletability::Unknown,
        risk_level: RiskLevel::Medium,
        summary: String::new(),
        impact: String::new(),
        precondition: None,
        updated_at: 0,
    }
}
fn editor(rule: CustomRule) -> Editor {
    let note = rule.precondition.clone().unwrap_or_default();
    Editor::Rule(Box::new(rule), note)
}

impl Lens {
    pub fn admin_reply(&mut self, r: Reply) {
        match r {
            Reply::Refresh => {
                self.notice = "快照已更新".into();
                self.refresh(None);
            }
            Reply::Status(data) => {
                self.admin.data = Some(data);
            }
            Reply::Proposal(p) => self.admin.confirm = Some(Confirm::Migrate(p)),
            Reply::Rules(book) => {
                self.admin.rules = Some(book);
                self.admin.outcome = None;
            }
            Reply::Changed(msg) => {
                self.notice = format!("{msg} · 可重新识别当前快照");
                self.admin.rules = None;
                self.send(Work::Admin(Request::List));
            }
            Reply::Message(msg) => self.notice = msg,
            Reply::Test(a) => self.admin.outcome = Some(a),
            Reply::Import(json, n) => self.admin.confirm = Some(Confirm::Import(json, n, false)),
        }
    }
    pub fn admin_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let locked = self.busy();
        ui.row()
            .w_fill()
            .h(52)
            .px(20)
            .gap(12)
            .bg(t.muted)
            .children(|ui| {
                ui.row().disabled(locked).children(|ui| {
                    if ui.segmented(&mut self.admin.section).children(|g| {
                        g.item(0, "常规设置");
                        g.item(1, "软件解释");
                        g.item(2, "数据目录");
                        g.item(3, "快照与草稿");
                    }) {
                        self.notice.clear();
                        self.admin.full = None;
                        match self.admin.section {
                            1 => self.send(Work::Admin(Request::List)),
                            2 => self.send(Work::Admin(Request::Status)),
                            _ => {}
                        }
                    }
                });
                ui.spacer();
                if self.admin.section == 1
                    && self.current()
                    && ui
                        .button("重新识别当前快照")
                        .small()
                        .disabled(locked)
                        .clicked()
                {
                    self.task(Task::Reclassify);
                }
            });
        let mut request = None;
        if let Some(c) = &mut self.admin.confirm {
            let mut cancel = false;
            let mut confirm = false;
            ui.scroll().fill().px(((w - 720.) / 2.).max(24.)).py(32).gap(16).children(|ui| {
                match c {
                    Confirm::Remove(id,_)=>{ui.heading(format!("移除历史快照 #{id}？"));ui.text("只移除此份分析记录，操作无法撤销。");}
                    Confirm::Clear=>{ui.heading("清除 目录镜 所有卷的分析缓存？");ui.text("所有当前及历史快照将永久移除，需要重新采集。不会删除磁盘上的源文件、规则或标注。").text_color(t.danger);}
                    Confirm::Discard(i)=>{ui.heading("放弃未保存的草稿？");ui.text(&self.drafts[*i].path);ui.text("放弃后无法找回。").text_color(t.danger);}
                    Confirm::Delete(_, title) => {
                        ui.heading("删除自定义规则");
                        ui.text(&*title);
                        ui.text("删除后无法撤销。请先确认已导出需要的备份。").text_color(t.danger);
                    }
                    Confirm::Import(_, n, replace) => {
                        ui.heading(format!("导入 {n} 条自定义规则"));
                        ui.text("默认按 ID 合并，相同 ID 会更新原有规则。");
                        ui.checkbox(replace, "替换全部自定义规则");
                        if *replace {
                            ui.text("现有自定义规则将被替换。建议先取消并导出备份。").text_color(t.danger);
                        }
                    }
                    Confirm::Migrate(p) => {
                        ui.heading("确认迁移 目录镜 数据");
                        for (label, path) in [("当前位置", &p.current_path), ("目标位置", &p.target_path)] {
                            ui.text(label).muted();
                            ui.text(path).selectable();
                        }
                        ui.text(format!(
                            "需要 {}   ·   目标可用 {}",
                            bytes(Some(&p.required_bytes)),
                            bytes(Some(&p.free_bytes))
                        ));
                        ui.text("下次启动时迁移快照、标注、规则、配置和日志。完成校验并切换后会清理原位置的受管文件。重启前可以取消。");
                    }
                }
                ui.row().gap(12).children(|ui| {
                    cancel = ui.button("取消").clicked();
                    confirm = ui
                        .button(match c {
                            Confirm::Migrate(_) => "安排下次启动迁移",
                            Confirm::Import(..) => "确认导入",
                            Confirm::Remove(..)=>"确认移除",Confirm::Clear=>"确认清除所有快照",Confirm::Discard(_)=>"确认放弃",
                            Confirm::Delete(..) => "确认删除",
                        })
                        .primary()
                        .clicked();
                });
            });
            if cancel {
                self.admin.confirm = None;
            }
            if confirm && let Some(c) = self.admin.confirm.take() {
                request = Some(match c {
                    Confirm::Discard(i) => {
                        self.drafts.remove(i);
                        return;
                    }
                    Confirm::Remove(id, revision) => Request::Remove(id, revision),
                    Confirm::Clear => Request::Clear,
                    Confirm::Delete(id, _) => Request::Delete(id),
                    Confirm::Import(json, _, replace) => Request::Import(json, replace),
                    Confirm::Migrate(p) => {
                        Request::Schedule((!p.is_default).then_some(p.target_path))
                    }
                });
            }
        } else if let Some(form) = &mut self.editor {
            let mut action = None;
            let mut cancel = false;
            ui.scroll()
                .fill()
                .px(((w - 740.) / 2.).max(24.))
                .py(18)
                .gap(10)
                .children(|ui| {
                    ui.column()
                        .w_fill()
                        .gap(10)
                        .disabled(self.pending)
                        .children(|ui| {
                            if let Editor::Rule(r, _) = form {
                                ui.text("匹配方式").font_semibold();
                                ui.row().w_fill().gap(12).children(|ui| {
                                    if ui
                                        .select(
                                            &mut r.match_type,
                                            &[
                                                (CustomMatchType::PathPrefix, "绝对路径前缀"),
                                                (CustomMatchType::PathSegment, "路径片段"),
                                                (CustomMatchType::RootPath, "已知目录相对路径"),
                                            ],
                                        )
                                        .w(190)
                                        .changed()
                                    {
                                        r.root = (r.match_type == CustomMatchType::RootPath)
                                            .then(|| "LocalAppData".into());
                                    }
                                    if r.match_type == CustomMatchType::RootPath {
                                        let options: Vec<_> = rules::ROOTS
                                            .iter()
                                            .map(|&s| (Some(s.to_string()), s))
                                            .collect();
                                        ui.select(&mut r.root, &options).w(164);
                                    }
                                    ui.text_input(&mut r.pattern)
                                        .placeholder("匹配路径")
                                        .max_length(1024)
                                        .w_fill();
                                });
                            }
                            action = inspector::edit(ui, form);
                            cancel = ui.button("取消编辑").clicked();
                        });
                });
            if let Some(work) = action {
                self.send(work);
            }
            if cancel {
                self.editor = None;
            }
        } else {
            match self.admin.section {
                0 => self.settings_view(ui, w),
                1 => self.rule_view(ui, &mut request, w),
                2 => self.storage_view(ui, &mut request, w),
                _ => self.maintenance_view(ui, w),
            }
        }
        if let Some(r) = request {
            self.notice.clear();
            self.send(Work::Admin(r));
        }
    }
    fn storage_view(&mut self, ui: &mut Ui<'_>, request: &mut Option<Request>, w: f32) {
        let t = ui.theme();
        ui.scroll()
            .fill()
            .px(((w - 960.) / 2.).max(22.))
            .py(24)
            .bg(t.muted)
            .gap(14)
            .children(|ui| {
                ui.heading("数据目录");
                let Some(d) = &self.admin.data else {
                    if !self.pending && ui.button("重新读取").clicked() {
                        *request = Some(Request::Status);
                    }
                    return;
                };
                ui.column().w_fill().p(20).rounded_md().gap(12).bg(t.background).children(|ui| {
                    ui.text("正在使用").muted();
                    ui.text(&d.path).selectable().font_semibold();
                    ui.text(format!("分析缓存 {}     日志 {}", bytes(Some(&d.cache_bytes)), bytes(Some(&d.log_bytes))));
                    if !d.is_default_data_dir {
                        ui.text("默认位置").muted();
                        ui.text(&d.config_path).selectable();
                    }
                    if let Some(note) = &d.migration_notice {
                        ui.text(note);
                    }
                    if let Some(e) = &d.migration_error {
                        ui.text(e).text_color(t.danger);
                    }
                    if let Some(path) = &d.settings_backup {
                        ui.text(format!("设置备份  {path}")).selectable();
                    }
                    if let Some(target) = &d.pending_data_dir {
                        ui.text("已计划迁移。请正常关闭窗口，再重新打开 目录镜。").text_color(t.accent);
                        ui.text(target).selectable();
                        if ui.button("重启并迁移").primary().disabled(self.pending||!self.drafts.is_empty()).tooltip("请先处理标注草稿").clicked(){
                            crate::RESTART.store(true,std::sync::atomic::Ordering::Relaxed);
                            ui.quit();
                        }
                        if ui.button("取消迁移计划").disabled(self.pending).clicked() {
                            *request = Some(Request::Cancel);
                        }
                    } else {
                        ui.text("请选用本机 NTFS 或 ReFS 上的独立文件夹。程序会展示最终路径和可用空间，确认后才安排迁移。")
                            .muted();
                        ui.row().gap(12).disabled(self.pending || d.is_fallback).children(|ui| {
                            if ui.button("选择文件夹").primary().clicked() {
                                *request = Some(Request::PickFolder);
                            }
                            if !d.is_default_data_dir && ui.button("恢复默认位置").clicked() {
                                *request = Some(Request::DefaultFolder);
                            }
                        });
                    }
                });
            });
    }
    fn rule_view(&mut self, ui: &mut Ui<'_>, request: &mut Option<Request>, w: f32) {
        let t = ui.theme();
        let mut toggle = None;
        let a = &mut self.admin;
        if let Some(v) = &a.full {
            let mut back = false;
            ui.scroll().fill().p(24).gap(12).children(|ui| {
                back = ui.button("返回内置规则").clicked();
                ui.heading(v["owner"].as_str().unwrap_or("内置规则"));
                for (k, label) in [
                    ("id", "规则 ID"),
                    ("summary", "用途"),
                    ("impact", "影响"),
                    ("precondition", "前提"),
                    ("source", "来源"),
                ] {
                    if let Some(value) = v[k].as_str() {
                        ui.text(label).muted();
                        ui.text(value).selectable();
                    }
                }
            });
            if back {
                a.full = None;
            }
            return;
        }
        ui.column()
            .fill()
            .bg(t.muted)
            .px(20)
            .py(12)
            .gap(12)
            .disabled(self.pending)
            .children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.segmented(&mut a.builtin).children(|g| {
                        g.item(false, "自定义");
                        g.item(true, "内置");
                    });
                    ui.text_input(&mut a.filter)
                        .w_fill()
                        .placeholder("筛选名称、路径或说明")
                        .max_length(120);
                    if ui.button("新建规则").primary().clicked() {
                        self.editor = Some(editor(blank()));
                        a.builtin = false;
                        a.filter.clear();
                    }
                    if ui.button("导入").clicked() {
                        *request = Some(Request::PickImport);
                    }
                    if ui
                        .button("导出")
                        .tooltip("仅导出自定义规则，请使用新文件名")
                        .clicked()
                    {
                        *request = Some(Request::Export);
                    }
                });
                ui.column()
                    .w_fill()
                    .p(14)
                    .bg(t.background)
                    .rounded_md()
                    .gap(8)
                    .children(|ui| {
                        ui.row().w_fill().gap(10).children(|ui| {
                            if ui
                                .text_input(&mut a.path)
                                .w_fill()
                                .placeholder("测试已保存规则，输入 Windows 绝对路径")
                                .max_length(32767)
                                .changed()
                            {
                                a.outcome = None;
                            }
                            if ui.checkbox(&mut a.file, "文件").changed() {
                                a.outcome = None;
                            }
                            if ui
                                .button("测试路径")
                                .disabled(a.path.trim().is_empty())
                                .clicked()
                            {
                                a.outcome = None;
                                *request = Some(Request::Test(a.path.clone(), a.file));
                            }
                        });
                        if let Some(v) = &a.outcome {
                            ui.text(format!(
                                "{}  ·  {}  ·  {}  ·  风险{}",
                                v.candidates
                                    .first()
                                    .map_or("归属未确认", |v| v.name.as_str()),
                                label(PURPOSE, v.purpose),
                                label(DELETABILITY, v.classification.deletability),
                                label(RISK_LEVEL, v.classification.risk_level)
                            ))
                            .font_semibold();
                            ui.text(&v.classification.summary)
                                .w_fill()
                                .truncate()
                                .tooltip(&v.classification.summary);
                        }
                    });
                let Some(book) = &a.rules else {
                    if !self.pending && ui.button("重新读取").clicked() {
                        *request = Some(Request::List);
                    }
                    return;
                };
                let q = a.filter.trim().to_lowercase();
                if a.builtin {
                    let rows: Vec<_> = book
                        .builtin
                        .iter()
                        .filter(|r| q.is_empty() || r.to_string().to_lowercase().contains(&q))
                        .collect();
                    ui.text(format!(
                        "内置规则  ·  {} 项    版本 {}    只读",
                        rows.len(),
                        book.version
                    ))
                    .muted();
                    ui.list(rows.len())
                        .fill()
                        .row_height(96.)
                        .row_key(|i| rows[i]["id"].as_str().unwrap_or(""))
                        .show(|ui, i| {
                            let v = &rows[i];
                            let field = |k: &str| v[k].as_str().unwrap_or("");
                            let parts = v["parts"]
                                .as_array()
                                .map(|p| {
                                    p.iter()
                                        .filter_map(|s| s.as_str())
                                        .collect::<Vec<_>>()
                                        .join("/")
                                })
                                .unwrap_or_default();
                            ui.column()
                                .fill()
                                .px(14)
                                .py(10)
                                .gap(6)
                                .bg(t.background)
                                .children(|ui| {
                                    let text = format!(
                                        "{}    ·    {}/{}    ·    {}",
                                        field("owner"),
                                        field("root"),
                                        parts,
                                        field("id")
                                    );
                                    ui.row().w_fill().gap(8).children(|ui| {
                                        ui.text(&text)
                                            .w_fill()
                                            .font_semibold()
                                            .truncate()
                                            .tooltip(&text);
                                        if ui.button("全文").small().clicked() {
                                            a.full = Some((*v).clone());
                                        }
                                    });
                                    for k in ["summary", "impact"] {
                                        ui.text(field(k))
                                            .w_fill()
                                            .truncate()
                                            .tooltip(field(k))
                                            .muted();
                                    }
                                });
                        });
                } else {
                    let rows: Vec<_> = book
                        .custom
                        .iter()
                        .filter(|r| {
                            q.is_empty()
                                || [&r.pattern, &r.software_name, &r.summary]
                                    .iter()
                                    .any(|v| v.to_lowercase().contains(&q))
                        })
                        .collect();
                    ui.text(format!(
                        "自定义规则  ·  {} 项     保存后可重新识别当前快照",
                        rows.len()
                    ))
                    .muted();
                    if rows.is_empty() {
                        ui.text("没有匹配的规则，可新建或从 JSON 导入。");
                    }
                    ui.list(rows.len())
                        .fill()
                        .row_height(78.)
                        .row_key(|i| &rows[i].id)
                        .show(|ui, i| {
                            let rule = rows[i];
                            ui.row()
                                .fill()
                                .px(14)
                                .gap(10)
                                .bg(t.background)
                                .children(|ui| {
                                    ui.column().w_fill().gap(6).children(|ui| {
                                        ui.text(&rule.software_name)
                                            .font_semibold()
                                            .w_fill()
                                            .truncate();
                                        ui.text(&rule.pattern)
                                            .muted()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&rule.pattern);
                                    });
                                    if w > 940. {
                                        ui.text(label(PURPOSE, rule.purpose)).muted().w(86);
                                    }
                                    if ui
                                        .button(if rule.enabled { "停用" } else { "启用" })
                                        .small()
                                        .clicked()
                                    {
                                        let mut r = rule.clone();
                                        r.enabled = !r.enabled;
                                        toggle = Some(r);
                                    }
                                    if ui.button("编辑").small().clicked() {
                                        self.editor = Some(editor(rule.clone()));
                                    }
                                    if ui.button("删除").small().clicked() {
                                        a.confirm = Some(Confirm::Delete(
                                            rule.id.clone(),
                                            rule.software_name.clone(),
                                        ));
                                    }
                                });
                        });
                }
            });
        if let Some(rule) = toggle {
            self.send(Work::Rule(Box::new(rule)));
        }
    }
}
