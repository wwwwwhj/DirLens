use crate::{
    AppSettings, Editor, Lens, Work, inspector,
    maintenance::{Overview, Panels},
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Side, Ui};
use dir_lens::{
    model::*,
    rules,
    service::{AppData, Service},
    settings::{CustomMatchType, CustomRule, WindowSettings},
    storage::DataDirProposal,
};
use rfd::FileDialog;
use std::{
    fs::File,
    io::{Read, Write},
};

pub enum Request {
    Snapshots,
    Remove(i64, u32),
    Clear,
    ClearCleanup,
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
    Snapshots(Box<Overview>),
    CleanupCleared,
    Refresh(Option<i64>),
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
    Purge(Vec<dir_lens::recycle::Key>),
    Remove(i64, u32, String),
    Clear,
    ClearCleanup,
    Discard(usize),
    Delete(String, String),
    Import(String, usize, bool),
    Migrate(DataDirProposal),
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    General,
    Rules,
    Storage,
    Connection,
    Maintenance,
    About,
}

#[derive(Default)]
pub struct Admin {
    pub form: AppSettings,
    pub window: WindowSettings,
    full: Option<serde_json::Value>,
    pub section: Option<Section>,
    pub confirm: Option<Confirm>,
    pub overview: Option<Box<Overview>>,
    pub panels: Panels,
    pub volume: (String, String),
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
        Request::Snapshots => Reply::Snapshots(Box::new(Overview::load(svc)?)),
        Request::ClearCleanup => {
            svc.clear_cleanup()?;
            Reply::CleanupCleared
        }
        Request::Remove(id, revision) => {
            svc.remove_snapshot(id, revision)?;
            Reply::Refresh(Some(id))
        }
        Request::Clear => {
            svc.clear()?;
            Reply::Refresh(None)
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
    pub fn reload_rules(&mut self) {
        self.admin.rules = None;
        if self.picked && self.panel {
            self.inspect_selection(false);
        }
        self.send(Work::Admin(Request::List));
    }

    pub fn admin_reply(&mut self, r: Reply) {
        match r {
            Reply::Snapshots(data) => {
                if !data.volumes.contains_key(&self.admin.volume)
                    && let Some((key, _)) = data.volumes.first_key_value()
                {
                    self.admin.volume = key.clone();
                }
                self.admin.overview = Some(data);
            }
            Reply::CleanupCleared => {
                self.analysis.cleanup = None;
                self.analysis.cleanup_error = None;
                self.notice = "已清除所有卷的垃圾清理清单".into();
                self.load_volumes();
            }
            Reply::Refresh(removed) => {
                self.notice = "快照已更新".into();
                if removed.is_some_and(|id| !self.history.list.all.iter().any(|s| s.id == id)) {
                    self.load_volumes();
                    return;
                }
                let cleanup = self.analysis.cleanup.take();
                self.refresh(None);
                self.analysis.cleanup = cleanup;
                if self.admin.section.is_none() {
                    self.tab = crate::Tab::History;
                    self.history.manage = true;
                }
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
                self.notice = format!("{msg} · 可在目录树中重新识别当前快照");
                self.reload_rules();
            }
            Reply::Message(msg) => self.notice = msg,
            Reply::Test(a) => self.admin.outcome = Some(a),
            Reply::Import(json, n) => self.admin.confirm = Some(Confirm::Import(json, n, false)),
        }
    }
    pub fn admin_view(&mut self, ui: &mut Ui<'_>, w: f32, section: Section) {
        let p = Palette::of(&ui.theme());
        let locked = self.pending
            || self.editor.is_some()
            || self.admin.confirm.is_some()
            || self.admin.full.is_some()
            || ui.is_dialog_open("everything_install")
            || self.settings_dirty();
        let mut next = section;
        ui.row()
            .w_fill()
            .h(50)
            .px(20)
            .gap(12)
            .bg(p.toolbar)
            .children(|ui| {
                if ui
                    .button("返回")
                    .icon(Icon::ArrowLeft)
                    .ghost()
                    .disabled(locked)
                    .clicked()
                    || (!locked
                        && (ui.back_pressed()
                            || ui.shortcut_pressed(cpui::Shortcut::new(cpui::Key::Left).alt())))
                {
                    ui.clear_focus();
                    self.admin.section = None;
                }
                ui.text("全局设置").text_size(15).font_semibold();
                ui.row().disabled(locked).children(|ui| {
                    ui.segmented(&mut next).children(|g| {
                        g.item(Section::General, "常规设置");
                        g.item(Section::Rules, "软件解释");
                        g.item(Section::Storage, "数据目录");
                        g.item(Section::Connection, "连接与诊断");
                        g.item(Section::Maintenance, "数据维护");
                        g.item(Section::About, "关于与更新");
                    });
                });
                ui.spacer();
                if self.job.is_some() {
                    ui.spinner();
                    if w >= 960. {
                        ui.text("后台任务进行中").text_sm().muted();
                    }
                }
            });
        ui.separator();
        let mut request = None;
        if next != section {
            ui.clear_focus();
            self.open_settings(next);
            self.notice.clear();
            request = match next {
                Section::Rules => Some(Request::List),
                Section::Storage => Some(Request::Status),
                _ => None,
            };
        }
        // 始终保留底层页面渲染，将确认框、规则编辑器与规则全文升级为原生带遮罩动效弹窗/抽屉。
        ui.key(next, |ui| match next {
            Section::General => self.settings_view(ui, w),
            Section::Rules => self.rule_view(ui, &mut request, w),
            Section::Storage => self.storage_view(ui, &mut request, w),
            Section::Connection => self.connection_view(ui, w),
            Section::Maintenance => self.maintenance_view(ui, w),
            Section::About => self.about_view(ui, w),
        });
        if let Some(r) = request {
            self.notice.clear();
            self.send(Work::Admin(r));
        }
        self.rule_dialogs(ui);
    }

    pub fn confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        // 1. 确认弹窗（破坏性用 alert_dialog，表单/多行信息用 dialog）
        if self.admin.confirm.is_some() && !ui.is_dialog_open("admin_confirm") {
            ui.open_dialog("admin_confirm");
        } else if self.admin.confirm.is_none() && ui.is_dialog_open("admin_confirm") {
            ui.close_dialog("admin_confirm");
        }
        if let Some(c) = &mut self.admin.confirm {
            let mut confirmed = false;
            let mut cancelled = false;
            match c {
                Confirm::Purge(keys) => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", format!("永久删除回收站中的 {} 个文件？", keys.len()))
                        .description("删除后无法恢复。已恢复的文件和其他文件不受影响。")
                        .cancel("取消")
                        .confirm("确认永久删除")
                        .danger()
                        .confirmed();
                }
                Confirm::Remove(id, _, drive) => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", format!("移除 {drive} 的快照 #{id}？"))
                        .description("只移除此份分析记录，操作无法撤销。")
                        .cancel("取消")
                        .confirm("确认移除")
                        .danger()
                        .confirmed();
                }
                Confirm::Clear => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", "清除所有卷的分析快照？")
                        .description("所有当前及历史分析快照、索引和对比结果将永久移除。保留垃圾清理清单、回收站文件、源文件、规则和标注。")
                        .cancel("取消")
                        .confirm("确认清除所有快照")
                        .danger()
                        .confirmed();
                }
                Confirm::ClearCleanup => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", "清除所有卷的垃圾清理清单？")
                        .description("将移除包括离线卷在内的全部清理清单及旧版清理快照。需要重新连接 Everything 刷新。不会删除源文件、分析快照或回收站文件。")
                        .cancel("取消")
                        .confirm("确认清除清单")
                        .danger()
                        .confirmed();
                }
                Confirm::Discard(i) => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", "放弃未保存的草稿？")
                        .description(format!("{} · 放弃后无法找回。", self.drafts[*i].path))
                        .cancel("取消")
                        .confirm("确认放弃")
                        .danger()
                        .confirmed();
                }
                Confirm::Delete(_, title) => {
                    confirmed = ui
                        .alert_dialog("admin_confirm", "删除自定义规则")
                        .description(format!(
                            "{title} · 删除后无法撤销。请先确认已导出需要的备份。"
                        ))
                        .cancel("取消")
                        .confirm("确认删除")
                        .danger()
                        .confirmed();
                }
                Confirm::Import(_, n, replace) => {
                    ui.dialog("admin_confirm")
                        .title(format!("导入 {n} 条自定义规则"))
                        .children(|ui| {
                            ui.text("默认按 ID 合并，相同 ID 会更新原有规则。");
                            ui.checkbox(replace, "替换全部自定义规则");
                            if *replace {
                                ui.alert("现有自定义规则将被替换。建议先取消并导出备份。")
                                    .danger();
                            }
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.spacer();
                                if ui.button("取消").clicked() {
                                    cancelled = true;
                                }
                                if ui.button("确认导入").primary().clicked() {
                                    confirmed = true;
                                }
                            });
                        });
                }
                Confirm::Migrate(prop) => {
                    ui.dialog("admin_confirm")
                        .title("确认迁移 目录镜 数据")
                        .children(|ui| {
                            for (label, path) in [
                                ("当前位置", &prop.current_path),
                                ("目标位置", &prop.target_path),
                            ] {
                                ui.text(label).text_sm().muted();
                                ui.text(path).mono().text_sm().selectable();
                            }
                            ui.text(format!(
                                "需要 {} · 目标可用 {}",
                                bytes(Some(&prop.required_bytes)),
                                bytes(Some(&prop.free_bytes))
                            ))
                            .tabular_nums(true);
                            ui.text("下次启动时迁移快照、标注、规则、配置和日志。完成校验并切换后会清理原位置的受管文件。重启前可以取消。")
                                .text_sm()
                                .muted();
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.spacer();
                                if ui.button("取消").clicked() {
                                    cancelled = true;
                                }
                                if ui.button("安排下次启动迁移").primary().clicked() {
                                    confirmed = true;
                                }
                            });
                        });
                }
            }
            if cancelled || ui.dialog_dismissed("admin_confirm") {
                ui.close_dialog("admin_confirm");
                self.admin.confirm = None;
            } else if confirmed {
                ui.close_dialog("admin_confirm");
                if let Some(c) = self.admin.confirm.take() {
                    let request = match c {
                        Confirm::Purge(keys) => {
                            self.send(Work::Recycle(dir_lens::recycle::Action::Purge(keys)));
                            return;
                        }
                        Confirm::Discard(i) => {
                            self.drafts.remove(i);
                            return;
                        }
                        Confirm::Remove(id, revision, _) => Request::Remove(id, revision),
                        Confirm::Clear => Request::Clear,
                        Confirm::ClearCleanup => Request::ClearCleanup,
                        Confirm::Delete(id, _) => Request::Delete(id),
                        Confirm::Import(json, _, replace) => Request::Import(json, replace),
                        Confirm::Migrate(prop) => {
                            Request::Schedule((!prop.is_default).then_some(prop.target_path))
                        }
                    };
                    self.notice.clear();
                    self.send(Work::Admin(request));
                }
            }
        }
    }

    fn rule_dialogs(&mut self, ui: &mut Ui<'_>) {
        // 2. 规则编辑器右侧抽屉
        if self.editor.is_some() && !ui.is_dialog_open("rule_editor") {
            ui.open_dialog("rule_editor");
        } else if self.editor.is_none() && ui.is_dialog_open("rule_editor") {
            ui.close_dialog("rule_editor");
        }
        if let Some(form) = &mut self.editor {
            let mut action = None;
            let mut cancel = false;
            ui.sheet("rule_editor")
                .side(Side::Right)
                .size(540)
                .title("维护软件解释")
                .children(|ui| {
                    ui.scroll()
                        .fill()
                        .gap(10)
                        .disabled(self.pending)
                        .children(|ui| {
                            if let Editor::Rule(r, _) = form {
                                ui.text("匹配方式").text_sm().muted();
                                ui.row().w_fill().gap(8).children(|ui| {
                                    if ui
                                        .select(
                                            &mut r.match_type,
                                            &[
                                                (CustomMatchType::PathPrefix, "绝对路径前缀"),
                                                (CustomMatchType::PathSegment, "路径片段"),
                                                (CustomMatchType::RootPath, "已知目录相对路径"),
                                            ],
                                        )
                                        .w(170)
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
                                        ui.select(&mut r.root, &options).w(150);
                                    }
                                    ui.text_input(&mut r.pattern)
                                        .placeholder("匹配路径")
                                        .max_length(1024)
                                        .w_fill();
                                });
                            }
                            action = inspector::edit(ui, form);
                            ui.row().w_fill().gap(8).children(|ui| {
                                cancel = ui.button("取消编辑").clicked();
                            });
                        });
                });
            if let Some(work) = action {
                self.send(work);
            }
            if cancel || ui.dialog_dismissed("rule_editor") {
                ui.close_dialog("rule_editor");
                self.editor = None;
            }
        }

        // 3. 内置规则全文弹窗
        if self.admin.full.is_some() && !ui.is_dialog_open("builtin_rule_detail") {
            ui.open_dialog("builtin_rule_detail");
        } else if self.admin.full.is_none() && ui.is_dialog_open("builtin_rule_detail") {
            ui.close_dialog("builtin_rule_detail");
        }
        if let Some(v) = &self.admin.full {
            let mut close = false;
            ui.dialog("builtin_rule_detail")
                .title(v["owner"].as_str().unwrap_or("内置规则"))
                .children(|ui| {
                    ui.scroll().max_h(440).w(520).gap(10).children(|ui| {
                        for (k, label) in [
                            ("id", "规则 ID"),
                            ("summary", "用途"),
                            ("impact", "影响"),
                            ("precondition", "前提"),
                            ("source", "来源"),
                        ] {
                            if let Some(value) = v[k].as_str() {
                                ui.text(label).text_sm().muted();
                                ui.text(value).selectable();
                            }
                        }
                    });
                    ui.row().w_fill().children(|ui| {
                        ui.spacer();
                        if ui.button("关闭").primary().clicked() {
                            close = true;
                        }
                    });
                });
            if close || ui.dialog_dismissed("builtin_rule_detail") {
                ui.close_dialog("builtin_rule_detail");
                self.admin.full = None;
            }
        }
    }

    fn storage_view(&mut self, ui: &mut Ui<'_>, request: &mut Option<Request>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        ui.scroll()
            .fill()
            .px(((w - 920.) / 2.).max(22.))
            .py(24)
            .bg(p.canvas)
            .gap(14)
            .children(|ui| {
                ui.heading("数据目录");
                ui.text("快照、标注与规则随数据目录迁移，迁移计划在下次启动时执行。")
                    .text_sm()
                    .muted();
                let Some(d) = &self.admin.data else {
                    if !self.pending && ui.button("重新读取").clicked() {
                        *request = Some(Request::Status);
                    }
                    return;
                };
                ui.column()
                    .w_fill()
                    .p(20)
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .gap(12)
                    .bg(p.card)
                    .children(|ui| {
                        ui.text("正在使用").text_sm().muted();
                        ui.text(&d.path).mono().selectable().font_semibold();
                        ui.row().gap(10).children(|ui| {
                            theme::pill(
                                ui,
                                format!("分析与清理缓存 {}", bytes(Some(&d.cache_bytes))),
                                p.neutral,
                            );
                            theme::pill(
                                ui,
                                format!("日志 {}", bytes(Some(&d.log_bytes))),
                                p.neutral,
                            );
                        });
                        if !d.is_default_data_dir {
                            ui.separator();
                            ui.text("默认位置").text_sm().muted();
                            ui.text(&d.config_path).mono().text_sm().selectable();
                        }
                        if let Some(note) = &d.migration_notice {
                            ui.alert(note).primary();
                        }
                        if let Some(e) = &d.migration_error {
                            ui.alert(e).danger();
                        }
                        if let Some(path) = &d.settings_backup {
                            ui.text(format!("设置备份  {path}"))
                                .text_sm()
                                .muted()
                                .selectable();
                        }
                        ui.separator();
                        if let Some(target) = &d.pending_data_dir {
                            ui.alert("已计划迁移。请正常关闭窗口，再重新打开 目录镜。")
                                .primary();
                            ui.text(target).mono().text_sm().selectable();
                            ui.row().gap(10).children(|ui| {
                                if ui
                                    .button("重启并迁移")
                                    .primary()
                                    .disabled(self.busy() || !self.drafts.is_empty())
                                    .tooltip("请先处理标注草稿")
                                    .clicked()
                                {
                                    crate::RESTART
                                        .store(true, std::sync::atomic::Ordering::Relaxed);
                                    ui.quit();
                                }
                                if ui.button("取消迁移计划").disabled(self.busy()).clicked() {
                                    *request = Some(Request::Cancel);
                                }
                            });
                        } else {
                            ui.text("请选用本机 NTFS 或 ReFS 上的独立文件夹。程序会展示最终路径和可用空间，确认后才安排迁移。")
                                .text_sm()
                                .muted();
                            ui.row()
                                .gap(12)
                                .disabled(self.busy() || d.is_fallback)
                                .children(|ui| {
                                    if ui.button("选择文件夹").primary().clicked() {
                                        *request = Some(Request::PickFolder);
                                    }
                                    if !d.is_default_data_dir
                                        && ui.button("恢复默认位置").clicked()
                                    {
                                        *request = Some(Request::DefaultFolder);
                                    }
                                });
                        }
                    });
            });
    }

    fn rule_view(&mut self, ui: &mut Ui<'_>, request: &mut Option<Request>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut toggle = None;
        let read_only = self.job.is_some() || self.failed;
        let a = &mut self.admin;
        ui.column()
            .fill()
            .bg(p.canvas)
            .px(20)
            .py(14)
            .gap(12)
            .disabled(self.pending)
            .children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.segmented(&mut a.builtin).children(|g| {
                        g.item(false, "自定义");
                        g.item(true, "内置");
                    });
                    ui.text_input(&mut a.filter)
                        .icon(Icon::Search)
                        .w_fill()
                        .placeholder("筛选名称、路径或说明")
                        .max_length(120);
                    if ui
                        .button("新建规则")
                        .icon(Icon::Plus)
                        .primary()
                        .disabled(read_only)
                        .clicked()
                    {
                        self.editor = Some(editor(blank()));
                        a.builtin = false;
                        a.filter.clear();
                    }
                    if ui.button("导入").disabled(read_only).clicked() {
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
                    .bg(p.card)
                    .bordered()
                    .shadow_sm()
                    .rounded(10)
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
                            ui.row().gap(6).children(|ui| {
                                ui.text(
                                    v.candidates
                                        .first()
                                        .map_or("归属未确认", |v| v.name.as_str()),
                                )
                                .font_semibold();
                                theme::pill(ui, label(PURPOSE, v.purpose), p.neutral);
                                theme::pill(
                                    ui,
                                    label(DELETABILITY, v.classification.deletability),
                                    p.deletability(v.classification.deletability),
                                );
                                theme::pill(
                                    ui,
                                    format!(
                                        "风险 {}",
                                        label(RISK_LEVEL, v.classification.risk_level)
                                    ),
                                    p.risk(v.classification.risk_level),
                                );
                            });
                            let c = &v.classification;
                            theme::rule_preview(ui, &c.summary, &c.impact);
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
                        "内置规则 · {} 项 · 版本 {} · 只读",
                        rows.len(),
                        book.version
                    ))
                    .text_sm()
                    .muted();
                    ui.column()
                        .fill()
                        .bg(p.card)
                        .bordered()
                        .shadow_sm()
                        .rounded(10)
                        .p(8)
                        .children(|ui| {
                            ui.list(rows.len())
                                .fill()
                                .row_height(92.)
                                .scroll_smooth()
                                .row_key(|i| rows[i]["id"].as_str().unwrap_or(""))
                                .show(|ui, i| {
                                    let v = &rows[i];
                                    let field = |k: &str| v[k].as_str().unwrap_or("");
                                    let parts = v["parts"]
                                        .as_array()
                                        .map(|pr| {
                                            pr.iter()
                                                .filter_map(|s| s.as_str())
                                                .collect::<Vec<_>>()
                                                .join("/")
                                        })
                                        .unwrap_or_default();
                                    let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                    ui.column()
                                        .fill()
                                        .px(14)
                                        .py(10)
                                        .gap(5)
                                        .rounded(7)
                                        .bg(bg)
                                        .hover(|s| s.bg(bg.mix(t.accent, 0.05)))
                                        .children(|ui| {
                                            let text = format!(
                                                "{} · {}/{} · {}",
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
                                            theme::rule_preview(
                                                ui,
                                                field("summary"),
                                                field("impact"),
                                            );
                                        });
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
                        "自定义规则 · {} 项 · 保存后可在目录树中重新识别当前快照",
                        rows.len()
                    ))
                    .text_sm()
                    .muted();
                    ui.column()
                        .fill()
                        .bg(p.card)
                        .bordered()
                        .shadow_sm()
                        .rounded(10)
                        .p(8)
                        .children(|ui| {
                            if rows.is_empty() {
                                ui.empty("暂无自定义规则")
                                    .icon(Icon::Edit)
                                    .description("没有匹配的规则，可新建或从 JSON 导入。");
                                return;
                            }
                            ui.list(rows.len())
                                .fill()
                                .row_height(74.)
                                .scroll_smooth()
                                .row_key(|i| &rows[i].id)
                                .show(|ui, i| {
                                    let rule = rows[i];
                                    let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                    ui.row()
                                        .fill()
                                        .px(14)
                                        .gap(10)
                                        .rounded(7)
                                        .bg(bg)
                                        .hover(|s| s.bg(bg.mix(t.accent, 0.05)))
                                        .children(|ui| {
                                            ui.column().w_fill().gap(4).children(|ui| {
                                                ui.row().gap(6).children(|ui| {
                                                    ui.text(&rule.software_name)
                                                        .font_semibold()
                                                        .truncate();
                                                    theme::pill(
                                                        ui,
                                                        if rule.enabled {
                                                            "已启用"
                                                        } else {
                                                            "已停用"
                                                        },
                                                        if rule.enabled {
                                                            p.safe
                                                        } else {
                                                            p.neutral
                                                        },
                                                    );
                                                });
                                                ui.text(&rule.pattern)
                                                    .text_sm()
                                                    .muted()
                                                    .w_fill()
                                                    .truncate()
                                                    .tooltip(&rule.pattern);
                                            });
                                            if w > 940. {
                                                theme::pill(
                                                    ui,
                                                    label(PURPOSE, rule.purpose),
                                                    p.neutral,
                                                );
                                            }
                                            if ui
                                                .button(if rule.enabled {
                                                    "停用"
                                                } else {
                                                    "启用"
                                                })
                                                .disabled(read_only)
                                                .small()
                                                .clicked()
                                            {
                                                let mut r = rule.clone();
                                                r.enabled = !r.enabled;
                                                toggle = Some(r);
                                            }
                                            if ui
                                                .button("编辑")
                                                .small()
                                                .disabled(read_only)
                                                .clicked()
                                            {
                                                self.editor = Some(editor(rule.clone()));
                                            }
                                            if ui
                                                .button("删除")
                                                .small()
                                                .danger()
                                                .disabled(read_only)
                                                .clicked()
                                            {
                                                a.confirm = Some(Confirm::Delete(
                                                    rule.id.clone(),
                                                    rule.software_name.clone(),
                                                ));
                                            }
                                        });
                                });
                        });
                }
            });
        if let Some(rule) = toggle {
            self.send(Work::Rule(Box::new(rule)));
        }
    }
}
