use crate::{Lens, Work, view::SORTS, zh::*};
use cpui::Ui;
use dir_lens::settings::{PercentBasis, Theme, Unit};

impl Lens {
    pub fn save_preferences(&mut self) {
        // 后端设置没有 Clone。保留编辑值，写入失败时仍能重试。
        match serde_json::to_vec(&self.prefs).and_then(|v| serde_json::from_slice(&v)) {
            Ok(p) => self.send(Work::Preferences(Some(p))),
            Err(e) => self.notice = e.to_string(),
        }
    }

    pub fn settings_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let pad = ((w - 1000.) / 2.).max(24.);
        ui.scroll()
            .fill()
            .bg(t.muted)
            .px(pad)
            .py(22)
            .gap(14)
            .children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.heading("应用设置");
                    ui.spacer();
                    if self.dirty {
                        ui.text("更改尚未保存").muted();
                    }
                    if ui
                        .button("放弃更改")
                        .disabled(self.pending || !self.dirty)
                        .clicked()
                    {
                        self.dirty = false;
                        self.send(Work::Preferences(None));
                    }
                    if ui
                        .button("保存并应用")
                        .primary()
                        .disabled(self.pending || !self.dirty)
                        .clicked()
                    {
                        self.save_preferences();
                    }
                });
                let p = &mut self.prefs;
                let changed = &mut self.dirty;
                ui.column()
                    .w_fill()
                    .disabled(self.pending)
                    .p(20)
                    .rounded_md()
                    .bg(t.background)
                    .gap(16)
                    .children(|ui| {
                        ui.row().w_fill().gap(10).children(|ui| {
                            ui.text("外观与目录树").font_semibold().w_fill();
                            ui.checkbox(&mut self.browse.compact, "本次会话使用紧凑行高");
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("主题模式").w_fill();
                            *changed |= ui.segmented(&mut p.theme).children(|g| {
                                g.item(Theme::System, "跟随系统");
                                g.item(Theme::Light, "浅色");
                                g.item(Theme::Dark, "深色");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("容量单位").w_fill();
                            *changed |= ui.segmented(&mut p.unit).children(|g| {
                                g.item(Unit::Auto, "自动");
                                g.item(Unit::GB, "GB");
                                g.item(Unit::MB, "MB");
                                g.item(Unit::KB, "KB");
                                g.item(Unit::B, "B");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("目录树占比").w_fill();
                            *changed |= ui.segmented(&mut p.percent_basis).children(|g| {
                                g.item(PercentBasis::Parent, "占父目录");
                                g.item(PercentBasis::Volume, "占磁盘已用");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("默认排序").w_fill();
                            *changed |= ui.select(&mut p.default_sort, SORTS).w(180).changed();
                        });
                        ui.row().w_fill().gap(32).children(|ui| {
                            *changed |= ui.checkbox(&mut p.show_files, "显示直属文件").changed();
                            *changed |=
                                ui.checkbox(&mut p.inspector_open, "展开详情面板").changed();
                        });
                    });
                ui.column()
                    .w_fill()
                    .disabled(self.pending)
                    .p(20)
                    .rounded_md()
                    .bg(t.background)
                    .gap(12)
                    .children(|ui| {
                        ui.text("采集与分析").font_semibold();
                        ui.row().w_fill().children(|ui| {
                            ui.text("每个驱动器保留的完整快照").w_fill();
                            *changed |= ui.segmented(&mut p.snapshots_per_drive).children(|g| {
                                for n in 2..=8 {
                                    g.item(n, n);
                                }
                            });
                        });
                        ui.text("下次成功采集该盘时会移除超出上限的旧快照。")
                            .muted();
                        *changed |= ui
                            .checkbox(&mut p.path_software_inference, "根据路径推断软件归属")
                            .changed();
                        ui.text("更改后可在目录树中点「重新识别」更新当前快照。")
                            .muted();
                    });
                ui.column()
                    .w_fill()
                    .p(20)
                    .rounded_md()
                    .bg(t.background)
                    .gap(12)
                    .children(|ui| {
                        ui.row().w_fill().children(|ui| {
                            ui.text("Everything 连接诊断").font_semibold();
                            ui.spacer();
                            if ui
                                .button("重新检测")
                                .small()
                                .disabled(self.busy())
                                .clicked()
                            {
                                self.send(Work::Diagnose);
                            }
                        });
                        if let Some(s) = &self.provider {
                            ui.text(format!(
                                "{}  ·  {}  ·  {}",
                                provider(s.state),
                                s.version.as_deref().unwrap_or("--"),
                                s.instance
                            ));
                            ui.flow().gap(16).children(|ui| {
                                for (label, v) in [
                                    ("目录大小", s.folder_size),
                                    ("文件大小", s.file_size),
                                    ("属性", s.attributes),
                                    ("修改时间", s.date_modified),
                                ] {
                                    ui.text(format!(
                                        "{label}  {}",
                                        match v {
                                            Some(true) => "已索引",
                                            Some(false) => "未索引",
                                            None => "未知",
                                        }
                                    ))
                                    .muted();
                                }
                            });
                            if let Some(e) = &s.error {
                                ui.text(&e.detail).text_color(t.danger);
                            }
                        }
                        ui.text("快照、标注与规则随数据目录迁移，迁移计划在下次启动时执行。")
                            .muted();
                    });
            });
    }
}
