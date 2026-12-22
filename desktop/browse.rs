use crate::{
    Lens, Load, Tab, Task,
    tree::{Filter, Quick},
    view::SORTS,
    zh::*,
};
use cpui::{IconName as Icon, Key, Shortcut, Side, Ui};
use dir_lens::model::Purpose;
use std::path::Path;

#[derive(Default)]
pub struct Browse {
    back: Vec<(Filter, Option<String>)>,
    forward: Vec<(Filter, Option<String>)>,
    pub compact: bool,
    pub address: bool,
    pub path: String,
}
impl Browse {
    pub fn clear_trail(&mut self) {
        self.back.clear();
        self.forward.clear();
        self.address = false;
    }
    pub fn height(&self) -> f32 {
        if self.compact { 30. } else { 36. }
    }
}
impl Lens {
    pub fn remember(&mut self) {
        if self.tree.filter.mode != dir_lens::db::Mode::Branch {
            return;
        }
        if self.browse.back.len() >= 64 {
            self.browse.back.remove(0);
        }
        self.browse
            .back
            .push((self.tree.filter.clone(), self.focus.clone()));
        self.browse.forward.clear();
    }
    pub fn go_history(&mut self, forward: bool) {
        let b = &mut self.browse;
        let (from, to) = if forward {
            (&mut b.forward, &mut b.back)
        } else {
            (&mut b.back, &mut b.forward)
        };
        if let Some((f, label)) = from.pop() {
            to.push((self.tree.filter.clone(), self.focus.clone()));
            self.tree.filter = f;
            self.focus = label;
            self.search = self.tree.filter.query.clone();
            self.load(Load::Root);
        }
    }
    pub fn locate(&mut self, path: String) {
        self.remember();
        self.tab = Tab::Tree;
        self.reset();
        if !path
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(self.scope.trim_end_matches('\\'))
        {
            self.focus = Some(path.clone());
            self.tree.filter.exact = Some(path);
        }
        self.load(Load::Root);
    }
    pub fn open_group(&mut self, key: String, name: String, purpose: Option<Purpose>) {
        self.remember();
        self.tab = Tab::Tree;
        self.reset();
        self.focus = Some(name);
        self.tree.filter.software = Some(key);
        self.tree.filter.purpose = purpose;
        self.load(Load::Root);
    }
    pub fn enter(&mut self, id: i64, path: String) {
        self.remember();
        self.tab = Tab::Tree;
        self.reset();
        self.focus = Some(path);
        self.tree.filter.root = Some(id);
        self.load(Load::Root);
    }
    pub fn browse_keys(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.shortcut_pressed(Shortcut::command('l')) {
            self.browse.address = true;
            self.browse.path = self
                .focus
                .clone()
                .filter(|_| self.tree.filter.software.is_none())
                .unwrap_or_else(|| self.scope.clone());
            ui.request_repaint();
            return true;
        }
        if self.browse.address {
            return true;
        }
        let next = ui.forward_pressed() || ui.shortcut_pressed(Shortcut::new(Key::Right).alt());
        if next || ui.back_pressed() || ui.shortcut_pressed(Shortcut::new(Key::Left).alt()) {
            self.go_history(next);
            return true;
        }
        if ui.key_pressed(Key::Backspace) || ui.shortcut_pressed(Shortcut::new(Key::Up).alt()) {
            if self.tree.filter.software.is_some() || self.focus.is_none() {
                self.go_history(false);
            } else if let Some(parent) = self.focus.as_ref().and_then(|p| Path::new(p).parent()) {
                self.locate(parent.to_string_lossy().into_owned());
            }
            return true;
        }
        false
    }
    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let mut drive = None;
        let mut filter = None;
        let mut settings = false;
        ui.sheet("navigation")
            .side(Side::Left)
            .size(342)
            .title("驱动器与显示选项")
            .children(|ui| {
                ui.scroll()
                    .fill()
                    .gap(14)
                    .disabled(self.pending)
                    .children(|ui| {
                        for d in &self.drives {
                            let active = self.scope == d.scope;
                            let bg = if active {
                                t.background.mix(t.accent, 0.11)
                            } else {
                                t.muted
                            };
                            let (_, r) = ui
                                .column()
                                .w_fill()
                                .rounded_md()
                                .bg(bg)
                                .p(12)
                                .gap(8)
                                .hover(|s| s.bg(bg.mix(t.accent, 0.08)))
                                .children_with_response(|ui| {
                                    ui.row().w_fill().gap(8).children(|ui| {
                                        ui.icon(Icon::HardDrive).size(16).text_color(t.accent);
                                        ui.text(format!("{}   {}", d.scope, d.label))
                                            .w_fill()
                                            .truncate()
                                            .font_semibold();
                                        if active {
                                            ui.badge("当前");
                                        }
                                    });
                                    let number =
                                        |v: &Option<String>| v.as_ref()?.parse::<f64>().ok();
                                    if let Some((used, total)) = number(&d.used_bytes)
                                        .zip(number(&d.total_bytes))
                                        .filter(|v| v.1 > 0.)
                                    {
                                        ui.progress((used / total).clamp(0., 1.)).w_fill();
                                    }
                                    ui.text(format!(
                                        "可用 {}  /  共 {}",
                                        amount(d.free_bytes.as_deref(), &self.prefs.unit),
                                        amount(d.total_bytes.as_deref(), &self.prefs.unit)
                                    ))
                                    .muted();
                                });
                            if r.clicked() {
                                drive = Some(d.scope.clone());
                            }
                        }
                        if let Some(s) = &self.analysis.summary {
                            ui.text("全卷分类").font_semibold();
                            use dir_lens::model::JunkClass;
                            for (class, quick) in [
                                (JunkClass::Junk, Quick::Junk),
                                (JunkClass::SuspectedJunk, Quick::Suspect),
                                (JunkClass::RebuildableCache, Quick::Cache),
                                (JunkClass::LogTemp, Quick::Temp),
                            ] {
                                let n = s
                                    .junk_class
                                    .iter()
                                    .find(|v| v.0 == class)
                                    .map_or(0, |v| v.1);
                                if ui
                                    .button(format!(
                                        "{}   ·   {} 项",
                                        label(JUNK_CLASS, class),
                                        count(n)
                                    ))
                                    .w_fill()
                                    .clicked()
                                {
                                    filter = Some(quick);
                                }
                            }
                            ui.text(format!(
                                "去重候选 {} 项，逻辑大小 {}{}",
                                count(s.top_candidate_count),
                                if s.top_candidates_missing_size > 0 {
                                    "≥ "
                                } else {
                                    ""
                                },
                                amount(s.top_candidate_bytes.as_deref(), &self.prefs.unit)
                            ))
                            .muted();
                        }
                        ui.separator();
                        ui.checkbox(&mut self.browse.compact, "紧凑行高");
                        settings = ui.button("显示设置与连接诊断").w_fill().clicked();
                        if ui.button("收起侧栏").w_fill().ghost().clicked() {
                            ui.close_dialog("navigation");
                        }
                    });
            });
        if drive.is_some() || filter.is_some() || settings {
            ui.close_dialog("navigation");
        }
        if let Some(scope) = drive {
            self.scope = scope;
            self.refresh(None);
        } else if let Some(q) = filter {
            self.remember();
            self.tab = Tab::Tree;
            self.reset();
            self.tree.filter.quick = q;
            self.load(Load::Root);
        } else if settings {
            self.navigate(Tab::Settings);
        }
    }
    pub fn toolbar(&mut self, ui: &mut Ui<'_>, w: f32) {
        let blocked = self.busy() || self.snap.is_none();

        ui.row().w_fill().h(50).px(14).gap(7).children(|ui| {
            if self.browse.address {
                let input = ui
                    .text_input(&mut self.browse.path)
                    .placeholder("输入当前卷的目录路径")
                    .autofocus()
                    .w_fill()
                    .max_length(32767)
                    .response();
                if (ui.button("定位").disabled(blocked).clicked() || input.submitted()) && !blocked
                {
                    self.browse.address = false;
                    self.locate(self.browse.path.trim().to_owned());
                    ui.clear_focus();
                }
                if ui.button("取消").clicked() || ui.key_pressed(Key::Escape) {
                    self.browse.address = false;
                }
                return;
            }
            for (next, icon, name) in [
                (false, Icon::ChevronLeft, "后退"),
                (true, Icon::ChevronRight, "前进"),
            ] {
                let empty = if next {
                    self.browse.forward.is_empty()
                } else {
                    self.browse.back.is_empty()
                };
                if ui
                    .button(name)
                    .icon(icon)
                    .icon_only()
                    .small()
                    .ghost()
                    .tooltip(name)
                    .disabled(blocked || empty)
                    .clicked()
                {
                    self.go_history(next);
                    return;
                }
            }
            if ui
                .button("根目录")
                .icon(Icon::HardDrive)
                .small()
                .ghost()
                .tooltip("回到根目录并清除筛选")
                .disabled(blocked)
                .clicked()
            {
                self.remember();
                self.reset();
                self.load(Load::Root);
                return;
            }
            let path = self.focus.as_deref().unwrap_or(&self.scope);
            if self.focus.is_some()
                && self.tree.filter.software.is_none()
                && w >= 920.
                && ui.button("上级").small().disabled(blocked).clicked()
            {
                self.locate(
                    Path::new(path)
                        .parent()
                        .map_or_else(|| self.scope.clone(), |p| p.to_string_lossy().into_owned()),
                );
                return;
            }
            let caption = if self.focus.is_some() {
                let width = if self.tree.filter.software.is_some() {
                    w - 764.
                } else {
                    w - 695.
                };
                let cap = (width / 14.).clamp(3., 52.) as usize;
                if path.chars().count() > cap {
                    format!(
                        "…{}",
                        path.chars()
                            .skip(path.chars().count() - cap)
                            .collect::<String>()
                    )
                } else {
                    path.to_owned()
                }
            } else if let Some(s) = &self.snap {
                if s.state != "complete" {
                    format!("{}  ·  部分快照", self.scope)
                } else if w >= 1160. {
                    format!("{}  ·  {} 个目录", self.scope, count(s.count))
                } else {
                    self.scope.clone()
                }
            } else {
                self.scope.clone()
            };
            if ui
                .button(&caption)
                .w_fill()
                .ghost()
                .small()
                .tooltip(format!("{path}  ·  点击输入路径"))
                .disabled(blocked)
                .clicked()
            {
                self.browse.address = true;
                self.browse.path = if self.tree.filter.software.is_some() {
                    self.scope.clone()
                } else {
                    path.to_owned()
                };
            }
            if self.tree.filter.software.is_some() {
                let mut options = vec![(None, "全部用途")];
                options.extend(PURPOSE.iter().map(|&(v, n)| (Some(v), n)));
                if ui
                    .select(&mut self.tree.filter.purpose, &options)
                    .small()
                    .w(110)
                    .disabled(blocked)
                    .changed()
                {
                    self.load(Load::Root);
                    return;
                }
            }
            if self.current()
                && self.tree.filter.hierarchical()
                && ui
                    .checkbox(&mut self.tree.filter.files, "文件")
                    .disabled(blocked)
                    .changed()
            {
                self.load(Load::Root);
            }
            let f = &mut self.tree.filter;
            let mut quick = f.quick;
            let options = [
                (Quick::All, "全部分类"),
                (Quick::Safe, "可清理"),
                (Quick::Protected, "不可删除"),
                (Quick::System, "系统文件"),
                (Quick::Unknown, "分类未知"),
                (Quick::Missing, "缺少大小"),
                (Quick::Junk, "垃圾"),
                (Quick::Suspect, "疑似垃圾"),
                (Quick::Cache, "可重建缓存"),
                (Quick::Temp, "日志与临时文件"),
            ];
            if ui
                .select(&mut quick, &options)
                .small()
                .w(128)
                .disabled(blocked)
                .changed()
            {
                self.remember();
                self.tree.filter.quick = quick;
                self.tree.filter.root = None;
                self.tree.filter.exact = None;
                if self.tree.filter.software.is_none() {
                    self.focus = None;
                }
                self.load(Load::Root);
                return;
            }
            if ui
                .select(&mut self.tree.filter.sort, SORTS)
                .w(132)
                .small()
                .disabled(blocked)
                .changed()
            {
                self.load(Load::Root);
            }
            if w >= 980.
                && ui
                    .button(if self.browse.compact {
                        "标准行高"
                    } else {
                        "紧凑行高"
                    })
                    .small()
                    .ghost()
                    .clicked()
            {
                self.browse.compact = !self.browse.compact;
                self.reveal = true;
            }
            if self.current() {
                if self.snap.as_ref().is_some_and(|s| s.can_rollup())
                    && ui
                        .button("补算")
                        .small()
                        .disabled(self.busy() || !self.ready())
                        .tooltip("用 Everything 文件索引补算缺失大小")
                        .clicked()
                {
                    self.task(Task::Rollup);
                }
                if ui
                    .button("重新识别")
                    .small()
                    .disabled(self.busy())
                    .clicked()
                {
                    self.task(Task::Reclassify);
                }
            }
        });
    }
}
