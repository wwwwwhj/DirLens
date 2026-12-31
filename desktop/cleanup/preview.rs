use super::*;
use dir_lens::db::preview::{DirectorySelection, Item, Selection};

impl Lens {
    pub(super) fn preview_cleanup(&mut self) {
        let Some(report) = &mut self.analysis.cleanup else {
            return;
        };
        match report.selections() {
            Ok(selected) if !selected.is_empty() => {
                let cancel = Arc::new(AtomicBool::new(false));
                report.cancel_preview = Some(cancel.clone());
                self.notice.clear();
                self.send(Work::PreviewCleanup(selected, cancel));
            }
            Ok(_) => (),
            Err(e) => self.notify(e.detail, cpui::Tone::Warning),
        }
    }
}

impl Report {
    pub(crate) fn selections(&self) -> Result<Vec<Selection>> {
        let mut selected = BTreeMap::new();
        for (title, group) in &self.groups[..self.candidates] {
            for (row, choice) in &group.rows {
                if choice.picked.files == 0 {
                    continue;
                }
                let snapshot = self
                    .volumes
                    .iter()
                    .find(|s| in_scope(&s.scope, Path::new(&row.path)))
                    .ok_or_else(|| {
                        Error::new("snapshot_stale", "路径不属于当前卷，请重新扫描。")
                    })?;
                let volume = selected.entry(snapshot.id).or_insert_with(|| Selection {
                    snapshot: snapshot.clone(),
                    directories: Vec::new(),
                    files: Vec::new(),
                });
                if file_group(title) {
                    volume.files.push(Item {
                        path: row.path.clone(),
                        bytes: row.bytes.as_ref().and_then(|s| s.parse().ok()),
                    });
                } else {
                    volume.directories.push(DirectorySelection {
                        directory: row.path.clone(),
                        all: choice.all,
                        exceptions: choice.exceptions.clone(),
                        count: choice.picked.files,
                    });
                }
            }
        }
        Ok(selected.into_values().collect())
    }

    pub fn clear_preview_selection(&mut self) {
        for (_, group) in &mut self.groups[..self.candidates] {
            group.set(false);
        }
    }

    pub(super) fn preview_dialog(
        &mut self,
        ui: &mut Ui<'_>,
        unit: &Unit,
    ) -> Option<db::preview::Report> {
        const ID: &str = "cleanup_preview";
        let report = self.preview.as_ref()?;
        if !ui.is_dialog_open(ID) {
            ui.open_dialog(ID);
        }
        let p = Palette::of(&ui.theme());
        let (w, h) = ui.window_size();
        let mut close = false;
        let mut confirmed = false;
        let all = report.items.len();
        ui.dialog(ID).title("清理预览").children(|ui| {
            ui.overlay(cpui::Place::Center)
                .w((w - 48.).min(1040.))
                .h((h - 80.).min(720.))
                .bg_surface()
                .bordered()
                .rounded(12)
                .shadow_lg()
                .p(24)
                .gap(14)
                .children(|ui| {
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text("清理预览").text_size(20).font_semibold();
                        theme::pill(ui, "快照清单", p.cache);
                        let title = TABS.iter().find(|(mode, _)| *mode == self.mode).unwrap().1;
                        let drives = report.scopes().map(|s| s.trim_end_matches('\\')).collect::<Vec<_>>().join("、");
                        ui.text(format!("{title} · {drives}")).muted().w_fill().truncate();
                    });
                    ui.row()
                        .w_fill()
                        .p(14)
                        .gap(10)
                        .rounded(8)
                        .bg(p.canvas)
                        .children(|ui| {
                            ui.text(total(report.bytes, report.missing, all, unit))
                                .text_size(22)
                                .font_semibold()
                                .text_color(p.accent_fg);
                            ui.text(format!("已选 {} 个候选文件", count(all as u32)));
                            if report.missing > 0 {
                                ui.text(format!(
                                    "其中 {} 个大小未知",
                                    count(report.missing as u32)
                                ))
                                .muted();
                            }
                        });
                    ui.row().w_fill().pl(10).pr(48).children(|ui| {
                        ui.text("文件路径").muted().text_sm();
                        ui.spacer();
                        ui.text("快照大小").muted().text_sm();
                    });
                    ui.list(all)
                        .fill()
                        .row_height(42.)
                        .scroll_smooth()
                        .show(|ui, i| {
                            let row = &report.items[i];
                            ui.row()
                                .fill()
                                .px(10)
                                .gap(10)
                                .rounded(6)
                                .when(i % 2 == 1, |s| s.bg(p.grid_alt))
                                .children(|ui| {
                                    path_text(ui, &row.path, false);
                                    let size = row.bytes.map_or_else(
                                        || "未知".into(),
                                        |b| amount(Some(&b.to_string()), unit),
                                    );
                                    ui.text(size).tabular_nums(true);
                                    copy_path(ui, &row.path);
                                });
                        });
                    ui.separator();
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text("按路径移动当前文件，同名替换的文件也会移入。")
                            .text_sm()
                            .w_fill()
                            .muted();
                        close = ui.button("返回清理页").clicked();
                        confirmed = ui
                            .button("移入回收站")
                            .primary()
                            .disabled(all == 0)
                            .tooltip("文件可在目录镜回收站恢复，清空后才会释放空间")
                            .clicked();
                    });
                });
        });
        if close || ui.dialog_dismissed(ID) {
            self.preview = None;
            ui.close_dialog(ID);
        } else if confirmed {
            ui.close_dialog(ID);
            return self.preview.take();
        }
        None
    }
}
