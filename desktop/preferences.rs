use crate::{
    Lens, Work,
    theme::{self, Palette},
    view::SORTS,
    zh::*,
};
use cpui::{IconName as Icon, Tone, Ui};
use dir_lens::settings::{PercentBasis, Theme, Unit};
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{HSTRING, w},
};

const EVERYTHING_URL: &str = "https://www.voidtools.com/";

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
        let p = Palette::of(&t);
        let pad = ((w - 920.) / 2.).max(22.);
        ui.scroll()
            .fill()
            .bg(p.canvas)
            .px(pad)
            .py(22)
            .gap(14)
            .children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.heading("应用设置");
                    ui.spacer();
                    if self.dirty {
                        theme::pill(ui, "更改尚未保存", p.suspect);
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
                let prefs = &mut self.prefs;
                let changed = &mut self.dirty;
                ui.column()
                    .w_fill()
                    .disabled(self.pending)
                    .p(20)
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .bg(p.card)
                    .gap(14)
                    .children(|ui| {
                        ui.row().w_fill().gap(10).children(|ui| {
                            ui.text("外观与目录树").font_semibold().w_fill();
                            ui.switch(&mut self.browse.compact, "本次会话使用紧凑行高");
                        });
                        ui.separator();
                        ui.row().w_fill().children(|ui| {
                            ui.text("主题模式").w_fill();
                            *changed |= ui.segmented(&mut prefs.theme).children(|g| {
                                g.item(Theme::System, "跟随系统");
                                g.item(Theme::Light, "浅色");
                                g.item(Theme::Dark, "深色");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("容量单位").w_fill();
                            *changed |= ui.segmented(&mut prefs.unit).children(|g| {
                                g.item(Unit::Auto, "自动");
                                g.item(Unit::GB, "GB");
                                g.item(Unit::MB, "MB");
                                g.item(Unit::KB, "KB");
                                g.item(Unit::B, "B");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("目录树占比").w_fill();
                            *changed |= ui.segmented(&mut prefs.percent_basis).children(|g| {
                                g.item(PercentBasis::Parent, "占父目录");
                                g.item(PercentBasis::Volume, "占磁盘已用");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("默认排序").w_fill();
                            *changed |= ui.select(&mut prefs.default_sort, SORTS).w(180).changed();
                        });
                        ui.separator();
                        ui.row().w_fill().gap(32).children(|ui| {
                            *changed |= ui
                                .switch(&mut prefs.inspector_open, "展开详情面板")
                                .changed();
                        });
                    });
                ui.column()
                    .w_fill()
                    .disabled(self.pending)
                    .p(20)
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .bg(p.card)
                    .gap(12)
                    .children(|ui| {
                        ui.text("采集与分析").font_semibold();
                        ui.separator();
                        ui.row().w_fill().children(|ui| {
                            ui.text("每个驱动器保留的完整快照").w_fill();
                            *changed |=
                                ui.segmented(&mut prefs.snapshots_per_drive).children(|g| {
                                    for n in 2..=8 {
                                        g.item(n, n);
                                    }
                                });
                        });
                        ui.text("下次成功采集该盘时会移除超出上限的旧快照。")
                            .text_sm()
                            .muted();
                        *changed |= ui
                            .switch(&mut prefs.path_software_inference, "根据路径推断软件归属")
                            .changed();
                        ui.text("更改后可在目录树中点「重新识别」更新当前快照。")
                            .text_sm()
                            .muted();
                    });
                ui.column()
                    .w_fill()
                    .p(20)
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .bg(p.card)
                    .gap(12)
                    .children(|ui| {
                        ui.row().w_fill().children(|ui| {
                            ui.text("Everything 连接诊断").font_semibold();
                            ui.spacer();
                            if ui
                                .button("重新检测")
                                .icon(Icon::Refresh)
                                .small()
                                .disabled(self.busy())
                                .clicked()
                            {
                                self.send(Work::Diagnose);
                            }
                        });
                        ui.separator();
                        if let Some(s) = &self.provider {
                            let ready = self.ready();
                            ui.row().gap(8).children(|ui| {
                                theme::pill(
                                    ui,
                                    provider(s.state),
                                    if ready { p.safe } else { p.danger },
                                );
                                ui.text(format!(
                                    "{} · {}",
                                    s.version.as_deref().unwrap_or("--"),
                                    s.instance
                                ))
                                .text_sm()
                                .muted();
                            });
                            ui.flow().gap(8).children(|ui| {
                                for (label, v) in [
                                    ("目录大小", s.folder_size),
                                    ("文件大小", s.file_size),
                                    ("属性", s.attributes),
                                    ("修改时间", s.date_modified),
                                ] {
                                    let (txt, col) = match v {
                                        Some(true) => ("已索引", p.safe),
                                        Some(false) => ("未索引", p.suspect),
                                        None => ("未知", p.neutral),
                                    };
                                    theme::pill(ui, format!("{label} · {txt}"), col);
                                }
                            });
                            if let Some(e) = &s.error {
                                ui.alert(&e.detail).danger();
                            }
                        }
                        self.client_actions(ui);
                        ui.separator();
                        ui.text("感谢 voidtools 提供 Everything SDK，让目录镜能直接读取已有索引。")
                            .text_sm()
                            .muted();
                        if ui
                            .button(format!("Everything 官网  {EVERYTHING_URL}"))
                            .link()
                            .small()
                            .icon(Icon::ExternalLink)
                            .tooltip("在默认浏览器中打开 Everything 官网")
                            .clicked()
                        {
                            let result = unsafe {
                                ShellExecuteW(
                                    None,
                                    w!("open"),
                                    &HSTRING::from(EVERYTHING_URL),
                                    None,
                                    None,
                                    SW_SHOWNORMAL,
                                )
                            };
                            if result.0 as isize <= 32 {
                                self.notify(
                                    "无法打开 Everything 官网，请检查默认浏览器设置。",
                                    Tone::Danger,
                                );
                            }
                        }
                    });
            });
    }
}
