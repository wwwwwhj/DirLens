#![windows_subsystem = "windows"]

mod admin;
mod analysis;
mod browse;
mod catalog;
mod charts;
mod cleanup;
mod client;
mod diagnostics;
mod history;
mod http;
mod icons;
mod inspector;
mod maintenance;
mod preferences;
mod recycle;
mod space;
mod theme;
mod update;
use admin::Section;
use dir_lens::settings::{AppSettings, WindowSettings};
use theme::style;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Tree,
    Space,
    Cleanup,
    Recycle,
    Software,
    History,
    Diagnostics,
}

mod tree;
mod view;
mod worker;
mod zh;

use cpui::{App, Appearance, Locale, Theme, Tone, Ui};
use dir_lens::{model::*, service::Job};
use inspector::Editor;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use tree::{Item, Load, Tree};
use worker::{Event, Inspection, Task, Work};

struct Lens {
    start: Option<(bool, Receiver<Work>, Sender<Event>)>,
    home: PathBuf,
    window: WindowSettings,
    normal_size: Option<(u32, u32)>,
    tx: Sender<Work>,
    rx: Receiver<Event>,
    scope: String,
    drives: Vec<DriveInfo>,
    provider: Option<ProviderStatus>,
    client: client::Client,
    updates: update::Updates,
    snap: Option<Snapshot>,
    job: Option<Job>,
    tree: Tree,
    tree_loaded: bool,
    pending: bool,
    pending_label: &'static str,
    tree_gen: u64,
    expanding: HashSet<i64>,
    refresh_after_read: Option<&'static str>,
    restore_selection: Option<String>,
    restore_open: HashSet<i64>,
    failed: bool,
    notice: String,
    search: String,
    focus: Option<String>,
    tab: Tab,
    nav_collapsed: bool,
    cleanup_return: Option<String>,
    cleanup_mode: dir_lens::db::CleanupMode,
    cleanup_refresh: Option<cleanup::Refresh>,
    scroll: view::WorkspaceScroll,
    browse: browse::Browse,
    drafts: Vec<maintenance::Draft>,
    admin: admin::Admin,
    analysis: analysis::Analysis,
    recycle: recycle::Page,
    space: space::Space,
    history: history::History,
    memory: Option<windows::core::Result<dir_lens::diagnostics::VirtualMemory>>,
    prefs: AppSettings,
    preferences_loaded: bool,
    appearance: Option<Appearance>,
    reveal: bool,
    panel: bool,
    panel_width: f32,
    tab_at: Instant,
    toasts: Vec<(String, Tone)>,
    picked: bool,
    token: u64,
    inspect_at: Option<Instant>,
    inspection: Option<Result<Box<Inspection>>>,
    editor: Option<Editor>,
}

impl Lens {
    fn new(home: PathBuf, fixture: bool) -> Self {
        let (tx, incoming) = mpsc::channel();
        let (out, rx) = mpsc::channel();
        let mut toasts = Vec::new();
        let window = WindowSettings::load(&home).unwrap_or_else(|e| {
            toasts.push((format!("窗口设置读取失败，已使用默认值。{e}"), Tone::Warning));
            WindowSettings::default()
        });
        Self {
            client: Default::default(),
            updates: update::Updates::new(&home),
            start: Some((fixture, incoming, out)),
            window,
            home,
            normal_size: None,
            tx,
            rx,
            scope: "C:\\".into(),
            drives: vec![],
            provider: None,
            snap: None,
            job: None,
            tree: Tree::default(),
            tree_loaded: false,
            pending: false,
            pending_label: "",
            tree_gen: 0,
            expanding: HashSet::new(),
            refresh_after_read: None,
            restore_selection: None,
            restore_open: HashSet::new(),
            failed: false,
            notice: String::new(),
            search: String::new(),
            focus: None,
            tab: Tab::Tree,
            nav_collapsed: false,
            cleanup_return: None,
            cleanup_mode: Default::default(),
            cleanup_refresh: None,
            scroll: Default::default(),
            browse: Default::default(),
            drafts: vec![],
            admin: Default::default(),
            analysis: Default::default(),
            recycle: Default::default(),
            space: Default::default(),
            history: Default::default(),
            memory: None,
            prefs: Default::default(),
            preferences_loaded: false,
            appearance: None,
            reveal: false,
            panel: true,
            panel_width: 360.0,
            tab_at: Instant::now() - Duration::from_secs(1),
            toasts,
            picked: false,
            token: 0,
            inspect_at: None,
            inspection: None,
            editor: None,
        }
    }

    fn busy(&self) -> bool {
        self.pending
            || self.job.is_some()
            || self.editor.is_some()
            || self.admin.confirm.is_some()
            || self.failed
            || self.settings_dirty()
    }
    fn ready(&self) -> bool {
        self.provider
            .as_ref()
            .is_some_and(|p| matches!(p.state, "ready" | "fixture"))
    }
    fn current(&self) -> bool {
        self.snap
            .as_ref()
            .is_some_and(|s| s.require_current().is_ok())
    }

    pub fn toast(&mut self, msg: impl Into<String>, tone: Tone) {
        let msg = msg.into();
        if !msg.is_empty() {
            self.toasts.push((msg, tone));
        }
    }

    pub fn notify(&mut self, msg: impl Into<String>, tone: Tone) {
        let msg = msg.into();
        self.notice = msg.clone();
        if !msg.is_empty() {
            self.toasts.push((msg, tone));
        }
    }

    fn send(&mut self, work: Work) {
        // 清理页也能发起采集和连接检测，进度提示必须跟随请求。
        self.pending_label = match &work {
            Work::Cleanup(..) => "正在匹配清理规则…",
            Work::FinishCleanup(..) => "正在跨盘查重并保存清理清单…",
            Work::PreviewCleanup(..) => "正在根据快照生成清理预览…",
            Work::Recycle(dir_lens::recycle::Action::Move(_)) => "正在将所选文件移入回收站…",
            Work::Recycle(_) => "正在处理回收站…",
            Work::Start(Task::CleanupInventory, _) => "正在准备更新清理快照…",
            Work::Drives if self.cleanup_refresh.is_some() => "正在检查可用磁盘…",
            Work::Diagnose => "正在检测 Everything 连接…",
            _ => "正在加载…",
        };
        self.pending = true;
        if self.tx.send(work).is_err() {
            self.failed = true;
            self.pending = false;
            self.notice = "后台服务已退出，请重启。".into();
        }
    }

    fn selected(&mut self, picked: bool) {
        self.token += 1;
        self.picked = picked && !self.tree.rows.is_empty();
        self.inspection = None;
        // 连续按键时只检测停留的条目，迟到的旧响应由 token 丢弃。
        self.inspect_at = (self.picked && self.panel && self.tree.entry().is_some())
            .then(|| Instant::now() + Duration::from_millis(110));
        self.reveal = true;
    }

    fn inspect_selection(&mut self, check_processes: bool) {
        self.inspect_at = None;
        if let Some(entry) = self.tree.entry() {
            self.token += 1;
            self.inspection = None;
            let _ = self.tx.send(Work::Inspect(
                self.token,
                Box::new(entry.clone()),
                check_processes,
            ));
        }
    }

    fn reset(&mut self) {
        self.browse.address = false;
        self.tree.filter.quick = Default::default();
        self.tree.filter.age = None;
        self.tree.filter.exact = None;
        self.tree.filter.mode = Default::default();
        self.tree.filter.software = None;
        self.tree.filter.query.clear();
        self.tree.filter.root = None;
        self.focus = None;
        self.search.clear();
    }

    fn refresh(&mut self, preview: Option<i64>) {
        self.refresh_root(preview, None);
    }

    fn change_drive(&mut self, scope: String, tab: Tab, path: Option<String>) {
        self.notice.clear();
        self.scope = scope;
        // 浏览盘变化不影响已扫描的清理结果。
        let cleanup = self.analysis.cleanup.take();
        self.refresh_root(None, path);
        self.tab = tab;
        self.analysis.cleanup = cleanup;
    }

    fn refresh_root(&mut self, preview: Option<i64>, path: Option<String>) {
        // 后台刷新只重置分析视图，不能切走设置页，否则确认框的 Esc 和取消按钮会失效。
        self.scroll = Default::default();
        self.restore_open.clear();
        self.restore_selection = None;
        if self.refresh_after_read.take() == Some("directory_update") {
            self.restore_selection = self
                .tree
                .entry()
                .filter(|_| self.picked)
                .map(|e| e.path.clone());
            for (i, row) in self.tree.rows.iter().enumerate() {
                if self.tree.open(i)
                    && let Some(id) = row.entry().and_then(|e| e.id)
                {
                    self.restore_open.insert(id);
                }
            }
        } else {
            self.tab = Tab::Tree;
            self.tree.filter.sort = self.prefs.default_sort.clone();
            self.tree.filter.files = self.prefs.show_files;
            self.reset();
            self.focus = path.clone();
            self.tree.filter.exact = path;
        }
        self.space = Default::default();
        self.analysis = Default::default();
        self.history = Default::default();
        self.browse.clear_trail();
        self.selected(false);
        self.snap = None;
        self.tree_gen += 1;
        self.tree_loaded = false;
        self.expanding.clear();
        self.tree.clear_rows();
        self.send(Work::Refresh(
            self.tree_gen,
            self.scope.clone(),
            preview,
            self.tree.filter.clone(),
        ));
    }

    fn load(&mut self, load: Load) {
        let filter = self.tree.filter.clone();
        match load {
            Load::Root => {
                self.notice.clear();
                self.tree_gen += 1;
                self.tree_loaded = false;
                self.expanding.clear();
                self.selected(false);
                self.tree.clear_rows();
                self.send(Work::Page(self.tree_gen, load, filter));
            }
            Load::Children(id) => {
                if !self.expanding.insert(id) {
                    return;
                }
                if self.tx.send(Work::Page(self.tree_gen, load, filter)).is_err() {
                    self.failed = true;
                    self.expanding.clear();
                    self.notice = "后台服务已退出，请重启。".into();
                }
            }
            Load::Directories(_) | Load::Files(..) => {
                self.send(Work::Page(self.tree_gen, load, filter));
            }
        }
    }

    fn activate(&mut self) {
        self.selected(true);
        if let Some(load) = self.tree.activate() {
            self.load(load);
        }
    }

    fn task(&mut self, kind: Task) {
        if self.busy() {
            return;
        }
        if matches!(kind, Task::Inventory | Task::DirectoryUpdate(_))
            && self.drafts.iter().any(|d| d.scope == self.scope)
        {
            self.show_maintenance();
            self.notice = "请先保存或放弃此卷的标注草稿，再采集或更新。".into();
            return;
        }
        self.notice.clear();
        if !matches!(kind, Task::DirectoryUpdate(_) | Task::Catalog) {
            self.tab = Tab::Tree;
        }
        self.send(Work::Start(kind, self.scope.clone()));
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::VirtualMemory(result) => {
                self.pending = false;
                self.memory = Some(result);
            }
            Event::Migration(message) => self.notice = message,
            Event::Admin(reply) => {
                self.pending = false;
                self.admin_reply(reply);
            }
            Event::Purposes(counts) => {
                self.pending = false;
                self.analysis.purposes = Some(counts);
            }
            Event::Projects(rows) => {
                self.pending = false;
                self.space.projects = Some(rows);
            }
            Event::Residue(r) => {
                self.pending = false;
                self.analysis.report = Some(r);
            }
            Event::Preferences(p) => {
                self.pending = false;
                let initial = !self.preferences_loaded;
                if !initial {
                    self.notify("设置已更新", Tone::Success);
                }
                self.appearance = Some(match p.theme {
                    dir_lens::settings::Theme::Light => Appearance::Light,
                    dir_lens::settings::Theme::Dark => Appearance::Dark,
                    dir_lens::settings::Theme::System => Appearance::System,
                });
                if initial || self.prefs.inspector_open != p.inspector_open {
                    self.panel = p.inspector_open;
                    if self.panel && self.picked {
                        self.inspect_selection(false);
                    }
                }
                if !initial && self.prefs.show_files != p.show_files {
                    let changed = self.tree.filter.files != p.show_files;
                    self.tree.filter.files = p.show_files;
                    if changed && self.snap.is_some() && self.tree.filter.can_show_files() {
                        self.tree_loaded = false;
                        if self.tab == Tab::Tree {
                            self.load(Load::Root);
                        }
                    }
                }
                self.prefs = p;
                self.admin.form = self.prefs.clone();
                if initial {
                    self.preferences_loaded = true;
                    self.refresh(None);
                }
            }
            Event::History(all, updates) => {
                self.history.set(all);
                self.history.list.updates = updates;
            }
            Event::PathTrend(path, points) => {
                self.pending = false;
                self.space.trend = Some((path, points));
            }
            Event::Compared(c) => {
                self.pending = false;
                self.history.accept(c);
            }
            Event::Breakdown(detail) => {
                self.pending = false;
                self.history.expand(detail);
            }
            Event::Map(p) => {
                self.pending = false;
                self.space.map = Some(p);
            }
            Event::Insights(r) => {
                self.pending = false;
                self.space.accept_insights(r);
            }
            Event::Recycle(result, moving) => {
                self.pending = false;
                self.accept_recycle(result, moving);
            }
            Event::CleanupPreview(result) => {
                self.pending = false;
                if let Some(report) = &mut self.analysis.cleanup {
                    report.cancel_preview = None;
                    match result {
                        Ok(preview) => report.preview = Some(preview),
                        Err(e) if e.code == "cancelled" => self.notice = e.detail,
                        Err(e) => self.notify(e.detail, Tone::Danger),
                    }
                }
            }
            Event::CleanupFiles(query, result) => {
                if let Some(report) = &mut self.analysis.cleanup {
                    report.accept_files(query, result);
                }
            }
            Event::Cleanup(Ok(report)) => {
                self.pending = false;
                self.analysis.cleanup_error = None;
                self.analysis.cleanup = report;
            }
            Event::Cleanup(Err(e)) => {
                self.pending = false;
                // 重扫失败时保留上次的报告，首次失败则在页面内提供重试入口。
                if self.analysis.cleanup.is_none() {
                    self.analysis.cleanup_error = Some(e.to_string());
                }
                self.notify(e.to_string(), Tone::Danger);
            }
            Event::Large(f) => {
                self.pending = false;
                self.space.accept_large(f);
            }
            Event::Duplicates(report) => {
                self.pending = false;
                self.space.duplicates.progress = None;
                if report.is_none() {
                    self.toast("已取消重复文件查找", Tone::Warning);
                }
                self.space.duplicates.report = report;
            }
            Event::Software(g) => {
                self.pending = false;
                self.analysis.software = Some(g);
                if self.analysis.software_mode == catalog::Mode::Changes {
                    self.load_changes();
                }
            }
            Event::Connection(p, path, drives) => {
                // 随快照加载的连接信息只是中间结果，要等目录行返回才能解除 pending。
                if let Some(drives) = drives {
                    self.drives = drives;
                } else {
                    self.pending = false;
                    if self.admin.section.is_none() && !matches!(p.state, "ready" | "loading" | "fixture") {
                        self.toast("仍未连接，请在「全局设置 → 连接与诊断」中检查 Everything", Tone::Warning);
                    }
                }
                self.client.path = path;
                self.client_status(p);
            }
            Event::Drives(drives) => {
                self.pending = false;
                self.drives = drives;
                if self.cleanup_refresh.is_some() {
                    self.start_cleanup_refresh();
                }
            }
            Event::Probe(p) => self.client_status(p),
            Event::ClientProgress(n) => self.client.progress(n),
            Event::Client(result) => self.client_reply(result),
            Event::Rows(epoch, s, load, rows) => {
                let is_children = if let Load::Children(id) = load {
                    self.expanding.remove(&id);
                    true
                } else {
                    false
                };
                if epoch != self.tree_gen {
                    if !is_children {
                        self.pending = false;
                    }
                    return;
                }
                self.snap = s;
                if !is_children {
                    self.pending = false;
                }
                let more = matches!(load, Load::Files(..) | Load::Directories(_));
                let root = matches!(load, Load::Root);
                if !root {
                    self.notice.clear();
                }
                let reopen: Vec<_> = rows
                    .iter()
                    .filter_map(|item| match item {
                        Item::Entry(e) if self.tree.expandable(e) => {
                            e.id.filter(|id| self.restore_open.remove(id))
                        }
                        _ => None,
                    })
                    .collect();
                self.tree.apply(load, rows);
                for node in reopen {
                    self.load(Load::Children(node));
                }
                if let Some(path) = &self.restore_selection
                    && let Some(i) = self
                        .tree
                        .rows
                        .iter()
                        .position(|r| r.entry().is_some_and(|e| &e.path == path))
                {
                    self.restore_selection = None;
                    self.tree.selected = i;
                    self.selected(true);
                }
                if self.expanding.is_empty() {
                    self.restore_open.clear();
                    self.restore_selection = None;
                }
                if root {
                    self.tree_loaded = true;
                    if self.admin.section == Some(Section::Maintenance) && self.job.is_none() {
                        self.load_volumes();
                    } else if self.tab != Tab::Tree {
                        self.navigate(self.tab);
                    }
                }
                if root
                    && self.tree.filter.exact.is_some()
                    && self.tree.rows.first().and_then(|r| r.entry()).is_some()
                {
                    self.panel = true;
                    self.selected(true);
                    self.restore_draft();
                }
                // 从项目或软件进入唯一匹配项时直接显示快照详情，尊重已收起的详情栏。
                let single_match = root && self.panel && self.tree.rows.len() == 1
                    && (self.tree.filter.mode == dir_lens::db::Mode::Development
                        || self.tree.filter.software.is_some());
                if more || single_match {
                    self.selected(true);
                }
                if !is_children {
                    self.reveal = true;
                }
            }
            Event::Progress(job) if job.finished.is_some() && job.kind == "inventory" && self.cleanup_refresh.is_some() => {
                self.finish_cleanup_drive(job);
            }
            Event::Progress(job) => {
                if job.finished.is_some() {
                    let (msg, tone) = if job.state == "cancelled" {
                        ("已取消，保留上一份完整快照".into(), Tone::Warning)
                    } else if let Some(e) = job.error {
                        (e.to_string(), Tone::Danger)
                    } else {
                        (
                            format!(
                                "任务完成 · {:.2} 秒",
                                (job.finished.unwrap_or(job.started) - job.started) as f64 / 1000.
                            ),
                            Tone::Success,
                        )
                    };
                    self.notify(msg, tone);
                    self.job = None;
                    // 发布可能与正在读取的子页并发。先消费旧响应，避免用旧行号更新新的根列表。
                    if job.kind == "software" {
                        if job.state == "complete" {
                            // 刷新登记不改变快照，保留当前页面、筛选与目录树。
                            self.analysis.report = None;
                            self.send(Work::Software);
                        }
                    } else if job.kind != "directory_update" || job.state == "complete" {
                        self.refresh_after_read = Some(job.kind);
                    }
                } else {
                    if self.job.is_none() {
                        self.pending = false;
                    }
                    if self.snap.is_none()
                        && self.tab != Tab::Cleanup
                        && !self.pending
                        && job.kind == "inventory"
                        && job.first_batch_ms.is_some()
                        && job.snapshot_id.is_some()
                    {
                        self.refresh(job.snapshot_id);
                    }
                    self.job = Some(job);
                }
            }
            Event::Inspection(token, r) => {
                if token == self.token {
                    self.inspection = Some(r);
                }
            }
            Event::Saved(s, d) => {
                self.pending = false;
                self.editor = None;
                self.drafts
                    .retain(|draft| draft.snap != s.id || draft.node != d.directory.id);
                self.tree.cache.clear();
                // 标注更新快照代次，但名称、父子关系及本页排序不变。
                for row in &mut self.tree.rows {
                    if let Item::More(Load::Directories(c), _) = &mut row.item {
                        c.revision = s.revision;
                    }
                    if let Item::Entry(e) = &mut row.item
                        && e.id == Some(d.directory.id)
                    {
                        e.info = d.directory.attribution.clone();
                    }
                }
                self.space = Default::default();
                self.analysis = Default::default();
                self.history.revise(&s);
                self.snap = Some(s);
                self.selected(true);
                self.notify("本地标注已保存", Tone::Success);
            }
            Event::RuleSaved => {
                self.editor = None;
                self.pending = false;
                if self.admin.section.is_some() {
                    self.reload_rules();
                } else {
                    self.admin.rules = None;
                    self.selected(true);
                }
                self.notify("解释已保存，可点「重新识别」更新快照", Tone::Success);
            }
            Event::Opened => {
                self.pending = false;
                self.notice.clear();
            }
            Event::Error(e) => {
                if self.job.is_none() {
                    self.cleanup_refresh = None;
                }
                self.space.duplicates.progress = None;
                self.restore_open.clear();
                self.restore_selection = None;
                self.pending = false;
                self.history.loading = None;
                self.expanding.clear();
                self.notify(e.to_string(), Tone::Danger);
            }
            Event::Fatal(e) => {
                self.pending = false;
                self.expanding.clear();
                self.failed = true;
                self.notify(e.to_string(), Tone::Danger);
            }
        }
        if self.refresh_after_read.is_some()
            && !self.pending
            && self.expanding.is_empty()
            && !self.failed
        {
            let cleanup = self.tab == Tab::Cleanup;
            self.refresh(None);
            if cleanup {
                self.tab = Tab::Cleanup;
            }
        }
    }
}

fn set_taskbar_icon(ui: &Ui<'_>) {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{ICON_BIG, ICON_SMALL, SendMessageW, WM_GETICON, WM_SETICON},
    };

    let Ok(RawWindowHandle::Win32(window)) = ui.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let hwnd = HWND(window.hwnd.get() as _);
    // CPUI 只设置了标题栏图标。复用由窗口持有的 256 像素图标，供任务栏与 Alt+Tab 使用。
    unsafe {
        let icon = SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_SMALL as usize)), None);
        if icon.0 != 0 {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(icon.0)),
            );
        }
    }
}

impl App for Lens {
    fn close_requested(&mut self, _: cpui::Window) -> bool {
        if !self.failed && !self.drafts.is_empty() && !self.busy() {
            self.show_maintenance();
            self.notice = "仍有未保存的标注草稿。请先保存或放弃，再关闭窗口。".into();
            return false;
        }
        if !self.failed
            && (self.editor.is_some()
                || self.job.is_some()
                || self.pending
                || !self.expanding.is_empty()
                || self.settings_dirty())
        {
            self.notice = "请先完成或取消当前任务和编辑，再关闭窗口。".into();
            false
        } else {
            true
        }
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if !ui.window_maximized() {
            let (w, h) = ui.window_size();
            self.normal_size = Some((w.round() as u32, h.round() as u32));
        }
        if let Some((fixture, rx, tx)) = self.start.take() {
            set_taskbar_icon(ui);
            let home = self.home.clone();
            let wake = ui.waker();
            std::thread::spawn(move || worker::run(home, fixture, rx, tx, wake));
            self.send(Work::Preferences(None));
        }
        loop {
            match self.rx.try_recv() {
                Ok(event) => self.receive(event),
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.failed {
                        self.receive(Event::Fatal(Error::new("worker", "后台服务已退出，请重启")));
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if let Some(a) = self.appearance.take() {
            ui.set_appearance(a);
        }
        self.poll_client(ui);
        self.poll_updates(ui);
        self.draw(ui);
        if let Some(t) = self.inspect_at {
            if t > Instant::now() {
                ui.request_repaint_after(t.saturating_duration_since(Instant::now()));
            } else {
                self.inspect_selection(false);
            }
        }
    }
}

static APP_ICON: std::sync::LazyLock<cpui::Bitmap> = std::sync::LazyLock::new(|| {
    cpui::Bitmap::from_png(include_bytes!("../assets/icon.png")).expect("内置图标无效")
});

static RESTART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn main() {
    if let Err(error) = run() {
        eprintln!("启动目录镜失败：{error}");
        if std::env::var_os("DIR_LENS_ACCEPTANCE_DIR").is_none() {
            rfd::MessageDialog::new()
                .set_title("DirLens 目录镜 · 启动失败")
                .set_description(error.to_string())
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1);
    }
}

fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
    dir_lens::update::ensure_idle()?;
    let mut args = std::env::args_os().skip(1);
    let mut source = None;
    let mut custom = None;
    if let Some(option) = args.next() {
        let path = PathBuf::from(args.next().ok_or("请指定数据指引目录的绝对路径")?);
        if !path.is_absolute() || !path.is_dir() || args.next().is_some() {
            return Err("请指定一个已存在的绝对目录路径".into());
        }
        if option == "--import-from" {
            source = Some(path);
        } else if option == "--data-dir" {
            custom = Some(path);
        } else {
            return Err("支持的参数为 --data-dir 或 --import-from".into());
        }
    }
    // 便携版仍只使用程序旁的独立目录，额外数据源必须显式指定。
    let home = match std::env::var_os("DIR_LENS_ACCEPTANCE_DIR") {
        Some(p) if PathBuf::from(&p).is_absolute() && PathBuf::from(&p).is_dir() => {
            PathBuf::from(p)
        }
        Some(_) => return Err("验收目录必须是已存在的绝对路径".into()),
        None => match &custom {
            Some(p) => p.clone(),
            None => dir_lens::storage::default_home()?,
        },
    };
    if let Some(source) = source {
        dir_lens::storage::import_original(&source, &home)?;
    }
    let app = Lens::new(home, false);
    let options = app
        .window_options(preferences::work_area())
        .icon(APP_ICON.clone())
        .locale(Locale::zh_cn())
        .themes(style(Theme::light()), style(Theme::dark()))
        .appearance(Appearance::Light);
    cpui::run(options, app)?;
    if RESTART.load(std::sync::atomic::Ordering::Relaxed) {
        let mut restart = std::process::Command::new(std::env::current_exe()?);
        if let Some(path) = custom {
            restart.arg("--data-dir").arg(path);
        }
        restart.spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
