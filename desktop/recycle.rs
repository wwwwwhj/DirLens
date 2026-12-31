use crate::{
    Lens, Work,
    admin::Confirm,
    theme::{self, Palette},
    zh::{amount, date},
};
use cpui::{IconName as Icon, Tone, Ui};
use dir_lens::{
    model::Result,
    recycle::{Action, Entry, Key, Report, State},
};
use std::collections::HashSet;

#[derive(Default)]
pub struct Page {
    pub entries: Vec<Entry>,
    selected: HashSet<Key>,
    collapsed: HashSet<u64>,
    error: Option<String>,
}

impl Lens {
    pub fn accept_recycle(&mut self, result: Result<Report>, moving: bool) {
        self.recycle.selected.clear();
        match result {
            Err(e) if moving => self.notify(e.detail, Tone::Danger),
            Err(e) => {
                self.recycle.error = Some(e.detail);
                self.notice.clear();
            }
            Ok(report) => {
                self.recycle.error = None;
                self.recycle.entries = report.entries;
                if moving {
                    if report.completed > 0
                        && let Some(scan) = &mut self.analysis.cleanup
                    {
                        scan.clear_preview_selection();
                    }
                    let message = format!("已移入回收站 {} 个文件", report.completed);
                    if report.failed > 0 {
                        let reason = self
                            .recycle
                            .entries
                            .iter()
                            .find_map(|e| {
                                e.issue
                                    .as_ref()
                                    .map(|issue| format!("{} · {issue}", e.name()))
                            })
                            .unwrap_or_default();
                        self.notify(
                            format!(
                                "{message}，{} 个失败。{reason}。详情见回收站",
                                report.failed
                            ),
                            Tone::Warning,
                        );
                    } else {
                        self.notify(
                            format!("{message}。请在垃圾清理页点击「刷新」查看最新清单。"),
                            Tone::Success,
                        );
                    }
                } else if report.failed > 0 {
                    self.notify(
                        format!(
                            "完成 {} 项，跳过 {} 项，请核对记录",
                            report.completed, report.failed
                        ),
                        Tone::Warning,
                    );
                } else if report.completed > 0 {
                    self.notify(format!("已处理 {} 个文件", report.completed), Tone::Success);
                } else {
                    self.notice.clear();
                }
            }
        }
    }

    pub fn recycle_header(&mut self, ui: &mut Ui<'_>) {
        let locked = self.busy();
        ui.heading("回收站");
        ui.spacer();
        if ui
            .button("刷新")
            .icon(Icon::Refresh)
            .disabled(locked)
            .clicked()
        {
            self.send(Work::Recycle(Action::List));
        }
        if ui
            .button("模拟回收")
            .disabled(locked || self.recycle.error.is_some())
            .tooltip("生成并移入 3 个模拟文件，不读取垃圾清理页的选择")
            .clicked()
        {
            self.send(Work::Recycle(Action::Simulate));
        }
    }

    pub fn recycle_view(&mut self, ui: &mut Ui<'_>) {
        if let Some(error) = &self.recycle.error {
            ui.empty("回收站暂不可用")
                .description(format!("{error}。请刷新后重试。"));
            return;
        }
        if self.recycle.entries.is_empty() {
            ui.empty(if self.pending {
                self.pending_label
            } else {
                "还没有回收记录"
            })
            .icon(Icon::Archive)
            .description("在「垃圾清理」中勾选文件，打开清理预览后点击「移入回收站」。");
            return;
        }
        let locked = self.busy();
        let p = Palette::of(&ui.theme());
        let unit = &self.prefs.unit;
        let page = &mut self.recycle;
        let held = |entry: &&Entry| entry.state == State::Stored;
        let bytes: u128 = page
            .entries
            .iter()
            .filter(held)
            .map(|e| u128::from(e.bytes))
            .sum();
        let count = page.entries.iter().filter(held).count();
        let mut restore = None;
        let mut purge = None;
        ui.column()
            .w_fill()
            .px(20)
            .py(14)
            .gap(8)
            .bg(p.card)
            .children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.text(amount(Some(&bytes.to_string()), unit))
                        .text_size(22)
                        .font_semibold();
                    ui.text(format!("回收站占用 · {count} 个文件")).muted();
                    ui.spacer();
                    if ui
                        .button("清空回收站")
                        .danger()
                        .disabled(locked || count == 0)
                        .clicked()
                    {
                        purge = Some(
                            page.entries
                                .iter()
                                .filter(held)
                                .map(|e| e.key.clone())
                                .collect(),
                        );
                    }
                });
                ui.text("同盘移动不释放空间。恢复时保留原路径的同名文件，永久删除后无法恢复。")
                    .text_sm()
                    .muted();
            });
        ui.separator();
        ui.row().w_fill().px(20).h(52).gap(10).children(|ui| {
            ui.text(format!("已选 {} 项", page.selected.len())).muted();
            let disabled = locked || page.selected.is_empty();
            if ui.button("恢复所选").small().disabled(disabled).clicked() {
                restore = Some(page.selected.iter().cloned().collect());
            }
            if ui
                .button("永久删除所选")
                .small()
                .disabled(disabled)
                .clicked()
            {
                purge = Some(page.selected.iter().cloned().collect());
            }
        });
        enum Row<'a> {
            Batch(&'a [Entry]),
            File(&'a Entry),
        }
        let mut rows = Vec::new();
        for batch in page.entries.chunk_by(|a, b| a.key.batch == b.key.batch) {
            rows.push(Row::Batch(batch));
            if !page.collapsed.contains(&batch[0].key.batch) {
                rows.extend(batch.iter().map(Row::File));
            }
        }
        let area = ui
            .list(rows.len())
            .fill()
            .estimated_row_height(68.)
            .scroll_smooth()
            .row_key(|i| match rows[i] {
                Row::Batch(batch) => (batch[0].key.batch, None),
                Row::File(e) => (e.key.batch, Some(&e.key)),
            })
            .show(|ui, i| {
                ui.column().w_fill().px(20).children(|ui| match rows[i] {
                    Row::Batch(batch) => {
                        let id = batch[0].key.batch;
                        let remaining = batch.iter().filter(held).count();
                        let collapsed = page.collapsed.contains(&id);
                        ui.row()
                            .w_fill()
                            .h(56)
                            .px(16)
                            .gap(10)
                            .bg(p.card)
                            .children(|ui| {
                                let icon = if collapsed {
                                    Icon::ChevronRight
                                } else {
                                    Icon::ChevronDown
                                };
                                if ui
                                    .button(date(Some(id as i64)))
                                    .ghost()
                                    .icon(icon)
                                    .tooltip(format!("回收批次 #{id}"))
                                    .clicked()
                                    && !page.collapsed.remove(&id)
                                {
                                    page.collapsed.insert(id);
                                }
                                if batch[0].sample {
                                    theme::pill(ui, "模拟", p.neutral);
                                }
                                ui.text(format!("可恢复 {remaining} / {}", batch.len()))
                                    .text_sm()
                                    .muted();
                                ui.spacer();
                                if ui
                                    .button("恢复本批次")
                                    .small()
                                    .disabled(locked || remaining == 0)
                                    .clicked()
                                {
                                    restore = Some(
                                        batch.iter().filter(held).map(|e| e.key.clone()).collect(),
                                    );
                                }
                            });
                    }
                    Row::File(e) => {
                        ui.separator();
                        ui.column().w_fill().px(16).py(10).children(|ui| {
                            if file_row(ui, e, &mut page.selected, unit, locked) {
                                restore = Some(vec![e.key.clone()]);
                            }
                        });
                    }
                });
            });
        self.scroll.track(area);
        if let Some(keys) = purge {
            self.admin.confirm = Some(Confirm::Purge(keys));
        } else if let Some(keys) = restore {
            self.send(Work::Recycle(Action::Restore(keys)));
        }
    }
}

fn file_row(
    ui: &mut Ui<'_>,
    e: &Entry,
    selected: &mut HashSet<Key>,
    unit: &dir_lens::settings::Unit,
    locked: bool,
) -> bool {
    let p = Palette::of(&ui.theme());
    let warning = ui.theme().warning;
    let mut restore = false;
    ui.row().w_fill().gap(12).children(|ui| {
        let stored = e.state == State::Stored;
        if stored {
            let mut checked = selected.contains(&e.key);
            if ui
                .checkbox(&mut checked, "")
                .aria_label(format!("选择 {}", e.name()))
                .changed()
            {
                if checked {
                    selected.insert(e.key.clone());
                } else {
                    selected.remove(&e.key);
                }
            }
        }
        ui.column().w_fill().gap(4).children(|ui| {
            ui.text(e.name())
                .w_fill()
                .truncate()
                .tooltip(e.name())
                .font_medium();
            let path = e.original.to_string_lossy();
            ui.text(&path)
                .text_sm()
                .muted()
                .w_fill()
                .truncate()
                .tooltip(&path);
            if let Some(issue) = &e.issue {
                ui.text(issue)
                    .text_sm()
                    .text_color(warning)
                    .w_fill()
                    .truncate()
                    .tooltip(issue);
            }
        });
        ui.text(amount(Some(&e.bytes.to_string()), unit))
            .tabular_nums(true)
            .muted();
        let (label, color) = match e.state {
            State::Stored => ("已回收", p.cache),
            State::Restored => ("已恢复", p.safe),
            State::Deleted => ("已永久删除", p.neutral),
            State::Skipped => ("未移入", p.suspect),
            _ => ("待核对", p.suspect),
        };
        theme::pill(ui, label, color);
        restore = stored && ui.button("恢复").small().disabled(locked).clicked();
    });
    restore
}
