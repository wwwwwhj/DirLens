use crate::{
    Editor, Lens, Section,
    admin::Confirm,
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Tone, Ui};
use dir_lens::model::Annotation;

pub struct Draft {
    pub scope: String,
    pub snap: i64,
    pub node: i64,
    volume: String,
    pub(super) path: String,
    revision: u32,
    note: Annotation,
}

impl Lens {
    pub fn show_maintenance(&mut self) {
        self.open_settings(Section::Maintenance);
    }

    pub fn keep_draft(&mut self) {
        let (Some(s), Some(row), Some(Editor::Note(node, revision, note))) =
            (&self.snap, self.tree.entry(), self.editor.take())
        else {
            return;
        };
        self.drafts.retain(|d| d.snap != s.id || d.node != node);
        self.drafts.push(Draft {
            scope: s.scope.clone(),
            snap: s.id,
            node,
            volume: s.volume_id.clone(),
            path: row.path.clone(),
            revision,
            note,
        });
        self.notify(
            "已暂存至本次会话。可在设置的「数据维护」中找回。",
            Tone::Success,
        );
    }

    pub fn restore_draft(&mut self) {
        let (Some(s), Some(e)) = (&self.snap, self.tree.entry()) else {
            return;
        };
        if let Some(d) = self.drafts.iter().find(|d| {
            d.volume == s.volume_id && d.snap == s.id && Some(d.node) == e.id && d.path == e.path
        }) {
            self.editor = Some(Editor::Note(d.node, d.revision, d.note.clone()));
        }
    }

    pub fn maintenance_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut locate = None;
        let mut discard = None;
        ui.scroll()
            .fill()
            .bg(p.canvas)
            .px(((w - 940.) / 2.).max(20.))
            .py(20)
            .gap(14)
            .disabled(self.pending)
            .children(|ui| {
                ui.heading("数据维护");
                ui.text("标注草稿 · 所有驱动器").font_semibold();
                if self.drafts.is_empty() {
                    ui.column()
                        .w_fill()
                        .bg(p.card)
                        .bordered()
                        .rounded(10)
                        .p(16)
                        .children(|ui| {
                            ui.text("没有暂存的标注。编辑时可选择暂存，再切换目录。")
                                .text_sm()
                                .muted();
                        });
                }
                for (i, d) in self.drafts.iter().enumerate() {
                    let available = self
                        .snap
                        .as_ref()
                        .is_some_and(|s| s.volume_id == d.volume && s.id == d.snap && s.current);
                    ui.row()
                        .w_fill()
                        .p(14)
                        .gap(10)
                        .bg(p.card)
                        .bordered()
                        .shadow_sm()
                        .rounded(10)
                        .children(|ui| {
                            theme::pill(ui, &d.scope, p.neutral);
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(&d.path)
                                    .font_medium()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&d.path);
                                ui.text(format!("{} · {}", d.note.owner, d.note.note))
                                    .text_sm()
                                    .w_fill()
                                    .truncate()
                                    .muted()
                                    .tooltip(&d.note.note);
                            });
                            if ui
                                .button("继续编辑")
                                .small()
                                .primary()
                                .disabled(!available || self.busy())
                                .tooltip("需返回并切换到草稿所在的驱动器，且快照仍为当前版本")
                                .clicked()
                            {
                                locate = Some(d.path.clone());
                            }
                            if ui.button("放弃草稿").small().danger().clicked() {
                                discard = Some(i);
                            }
                        });
                }
                ui.separator();
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.text("分析缓存 · 所有驱动器").font_semibold();
                    ui.spacer();
                    if ui
                        .button("清除所有卷的分析缓存")
                        .icon(Icon::Trash)
                        .small()
                        .danger()
                        .disabled(self.busy() || !self.drafts.is_empty())
                        .clicked()
                    {
                        self.admin.confirm = Some(Confirm::Clear);
                    }
                });
                ui.text(
                    "清除缓存会移除所有驱动器的快照，保留标注、规则和设置。要移除单份历史快照，请前往「历史对比」。",
                )
                .text_sm()
                .muted();
            });
        if let Some(i) = discard {
            self.admin.confirm = Some(Confirm::Discard(i));
        }
        if let Some(pr) = locate {
            self.admin.section = None;
            self.scroll = Default::default();
            self.locate(pr);
        }
    }

    pub fn snapshot_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let p = Palette::of(&ui.theme());
        let (_, area) = ui
            .scroll()
            .fill()
            .bg(p.canvas)
            .px(((w - 940.) / 2.).max(20.))
            .py(20)
            .gap(14)
            .disabled(self.busy())
            .children_with_response(|ui| {
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.heading(format!("{}  快照管理", self.scope));
                    ui.spacer();
                    if ui.button("返回对比").icon(Icon::ArrowLeft).clicked() {
                        self.history.manage = false;
                        if self.history.result.is_none() {
                            self.compare();
                        }
                    }
                });
                ui.text("只能移除历史记录，保留磁盘上的源文件和标注。磁盘已用空间取自整盘采集时。")
                    .muted()
                    .text_sm();
                if self.history.all.is_empty() {
                    ui.column()
                        .w_fill()
                        .bg(p.card)
                        .bordered()
                        .rounded(10)
                        .p(16)
                        .children(|ui| {
                            ui.text("此卷还没有快照。").text_sm().muted();
                        });
                }
                for s in &self.history.all {
                    let updates = self.history.update_count(s.id);
                    let expanded = self.history.expanded_updates == Some(s.id);
                    let (badge_txt, badge_col) = if s.current {
                        ("当前", (p.selected_bg, p.accent_fg))
                    } else if s.state == "complete" {
                        ("历史", p.neutral)
                    } else {
                        ("未完成", p.suspect)
                    };
                    ui.row()
                        .w_fill()
                        .bg(p.card)
                        .bordered()
                        .shadow_sm()
                        .p(14)
                        .gap(12)
                        .rounded(10)
                        .children(|ui| {
                            ui.text(format!("#{}  {}", s.id, date(Some(s.started as i64))))
                                .w(204)
                                .tabular_nums(true)
                                .font_semibold();
                            theme::pill(ui, badge_txt, badge_col);
                            ui.text(format!("{} 个目录", count(s.count)))
                                .tabular_nums(true)
                                .w_fill();
                            if updates > 0
                                && ui
                                    .button(format!("局部更新 {updates} 次"))
                                    .icon(if expanded {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    })
                                    .small()
                                    .clicked()
                            {
                                self.history.expanded_updates = (!expanded).then_some(s.id);
                            }
                            ui.text(amount(s.volume_used_bytes.as_deref(), &self.prefs.unit))
                                .tabular_nums(true)
                                .w(116)
                                .tooltip("采集时卷已用空间");
                            if ui
                                .button("移除")
                                .small()
                                .disabled(
                                    s.current
                                        || s.state == "collecting"
                                        || self.drafts.iter().any(|d| d.snap == s.id),
                                )
                                .clicked()
                            {
                                self.admin.confirm = Some(Confirm::Remove(s.id, s.revision));
                            }
                        });
                    if expanded {
                        let unit = &self.prefs.unit;
                        for update in self.history.updates.iter().filter(|u| u.snapshot == s.id) {
                            let path = update.path.to_string_lossy();
                            let show =
                                |n: Option<i64>| amount(n.map(|n| n.to_string()).as_deref(), unit);
                            let change = update
                                .before
                                .zip(update.after)
                                .map(|(a, b)| i128::from(b) - i128::from(a));
                            ui.row().w_fill().px(16).gap(12).children(|ui| {
                                ui.text(date(Some(update.updated)))
                                    .tabular_nums(true)
                                    .muted();
                                ui.text(path.as_ref())
                                    .w_fill()
                                    .truncate()
                                    .tooltip(path.as_ref());
                                ui.text(format!(
                                    "{} → {}",
                                    show(update.before),
                                    show(update.after)
                                ))
                                .tabular_nums(true);
                                ui.text(crate::history::delta(change, unit))
                                    .w(96)
                                    .tabular_nums(true);
                            });
                        }
                    }
                }
            });
        self.scroll.track(area);
    }
}
