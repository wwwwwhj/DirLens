use crate::{
    Editor, Lens, Tab,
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
        self.tab = Tab::Settings;
        self.tab_at = std::time::Instant::now();
        self.admin.section = 3;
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
            "已暂存至本次会话。可在设置的「快照与草稿」中找回。",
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
                ui.heading("标注草稿");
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
                                .disabled(!available)
                                .tooltip("请先切换到草稿所在的卷")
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
                    ui.heading(format!("{}  快照管理", self.scope));
                    ui.spacer();
                    if ui
                        .button("清除所有卷的分析缓存")
                        .icon(Icon::Trash)
                        .small()
                        .danger()
                        .disabled(!self.drafts.is_empty())
                        .clicked()
                    {
                        self.admin.confirm = Some(Confirm::Clear);
                    }
                });
                ui.text(
                    "只能移除历史记录。清除全部缓存会移除 目录镜 所有卷的快照，保留标注、规则和设置。",
                )
                .text_sm()
                .muted();
                if self.admin.snapshots.is_empty() {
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
                for s in &self.admin.snapshots {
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
                }
            });
        if let Some(i) = discard {
            self.admin.confirm = Some(Confirm::Discard(i));
        }
        if let Some(pr) = locate {
            self.locate(pr);
        }
    }
}
