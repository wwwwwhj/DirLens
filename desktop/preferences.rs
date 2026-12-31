use crate::{
    Lens, Section, Work,
    theme::{self, Palette},
    view::SORTS,
    zh::*,
};
use cpui::{IconName as Icon, Options, Tone, Ui};
use dir_lens::settings::{CleanupIconSize, PercentBasis, Theme, Unit, WindowSettings};
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{HSTRING, w},
};

const EVERYTHING_URL: &str = "https://www.voidtools.com/";

pub fn open_url(url: &str) -> bool {
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

pub fn work_area() -> (u32, u32) {
    use windows::Win32::{
        Foundation::RECT,
        UI::{
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem},
            WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW, WS_OVERLAPPEDWINDOW},
        },
    };

    // CPUI 接收逻辑像素的内容尺寸，工作区还要留出标题栏和边框。
    let mut area = RECT::default();
    let mut frame = RECT::default();
    unsafe {
        let dpi = GetDpiForSystem();
        if dpi == 0
            || SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&raw mut area).cast()),
                Default::default(),
            )
            .is_err()
            || AdjustWindowRectExForDpi(
                &mut frame,
                WS_OVERLAPPEDWINDOW,
                false,
                Default::default(),
                dpi,
            )
            .is_err()
        {
            let defaults = WindowSettings::default();
            return (defaults.width, defaults.height);
        }
        let logical = |pixels: i32| pixels.max(0) as u32 * 96 / dpi;
        (
            logical(area.right - area.left - (frame.right - frame.left)),
            logical(area.bottom - area.top - (frame.bottom - frame.top)),
        )
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        // 主动重启和更新会直接退出，不经过 close_requested。
        if self.preferences_loaded
            && !self.failed
            && self.window.remember_size
            && self.normal_size.is_some()
            && self.normal_size != self.window.last_size
        {
            self.window.last_size = self.normal_size;
            if let Err(e) = self.window.save(&self.home) {
                eprintln!("保存上次窗口尺寸失败，{e}");
            }
        }
    }
}

impl Lens {
    pub fn window_options(&self, (max_w, max_h): (u32, u32)) -> Options {
        let window = self.window;
        let (w, h) = window
            .last_size
            .filter(|_| window.remember_size)
            .unwrap_or((window.width, window.height));
        let mut options = Options::new("DirLens 目录镜")
            .size(
                w.min(max_w).max(WindowSettings::MIN_WIDTH),
                h.min(max_h).max(WindowSettings::MIN_HEIGHT),
            )
            .min_size(WindowSettings::MIN_WIDTH, WindowSettings::MIN_HEIGHT);
        options.centered = window.centered;
        options
    }

    pub fn open_settings(&mut self, section: Section) {
        self.admin.form = self.prefs.clone();
        self.admin.window = self.window;
        self.admin.section = Some(section);
        if section == Section::Maintenance {
            let volume = self
                .snap
                .as_ref()
                .map(|s| s.volume_id.clone())
                .unwrap_or_default();
            self.admin.volume = (self.scope.clone(), volume);
            self.load_volumes();
        } else {
            self.admin.overview = None;
        }
    }

    pub fn settings_dirty(&self) -> bool {
        self.admin.section == Some(Section::General)
            && (self.admin.form != self.prefs || self.admin.window != self.window)
    }

    pub fn save_preferences(&mut self) {
        // 保留编辑值，写入失败时仍能重试。
        if self.admin.window != self.window {
            if let Err(e) = self.admin.window.save(&self.home) {
                self.notify(format!("窗口设置保存失败，{e}"), Tone::Danger);
                return;
            }
            self.window = self.admin.window;
        }
        if self.admin.form != self.prefs {
            self.send(Work::Preferences(Some(self.admin.form.clone())));
        } else {
            self.notify("窗口设置将在下次启动时生效", Tone::Success);
        }
    }

    pub fn settings_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let dirty = self.settings_dirty();
        let locked = self.pending || !self.preferences_loaded || self.failed;
        let pad = ((w - 920.) / 2.).max(22.);
        ui.scroll()
            .fill()
            .bg(p.canvas)
            .px(pad)
            .py(22)
            .gap(14)
            .children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.heading("常规设置");
                    ui.spacer();
                    if dirty {
                        theme::pill(ui, "更改尚未保存", p.suspect);
                    }
                    if ui.button("放弃更改").disabled(locked || !dirty).clicked() {
                        self.open_settings(Section::General);
                    }
                    if ui
                        .button("保存并应用")
                        .primary()
                        .disabled(locked || !dirty)
                        .clicked()
                    {
                        self.save_preferences();
                    }
                });
                let prefs = &mut self.admin.form;
                let window = &mut self.admin.window;
                ui.column()
                    .w_fill()
                    .disabled(locked)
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
                            ui.segmented(&mut prefs.theme).children(|g| {
                                g.item(Theme::System, "跟随系统");
                                g.item(Theme::Light, "浅色");
                                g.item(Theme::Dark, "深色");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("容量单位").w_fill();
                            ui.segmented(&mut prefs.unit).children(|g| {
                                g.item(Unit::Auto, "自动");
                                g.item(Unit::GB, "GB");
                                g.item(Unit::MB, "MB");
                                g.item(Unit::KB, "KB");
                                g.item(Unit::B, "B");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("垃圾清理图标大小").w_fill();
                            ui.segmented(&mut prefs.cleanup_icon_size).children(|g| {
                                g.item(CleanupIconSize::Small, "小");
                                g.item(CleanupIconSize::Medium, "中");
                                g.item(CleanupIconSize::Large, "大");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("目录树占比").w_fill();
                            ui.segmented(&mut prefs.percent_basis).children(|g| {
                                g.item(PercentBasis::Parent, "占父目录");
                                g.item(PercentBasis::Volume, "占磁盘已用");
                            });
                        });
                        ui.row().w_fill().children(|ui| {
                            ui.text("默认排序（下次加载驱动器时生效）").w_fill();
                            ui.select(&mut prefs.default_sort, SORTS).w(180);
                        });
                        ui.separator();
                        ui.row().w_fill().gap(32).children(|ui| {
                            ui.switch(&mut prefs.inspector_open, "展开详情面板");
                            ui.switch(&mut prefs.show_files, "目录树默认显示文件");
                        });
                        ui.separator();
                        ui.row().w_fill().gap(10).children(|ui| {
                            ui.text("启动窗口").font_semibold();
                            ui.text("下次启动时生效").text_sm().muted();
                            ui.spacer();
                            if ui.button("恢复默认尺寸").small().clicked() {
                                *window = WindowSettings {
                                    centered: window.centered,
                                    ..Default::default()
                                };
                            }
                        });
                        ui.row().w_fill().gap(32).children(|ui| {
                            ui.switch(&mut window.centered, "启动时居中");
                            ui.switch(&mut window.remember_size, "记住上次窗口尺寸");
                        });
                        ui.row()
                            .gap(12)
                            .disabled(window.remember_size)
                            .children(|ui| {
                                ui.text("宽度");
                                ui.number_input(
                                    &mut window.width,
                                    WindowSettings::MIN_WIDTH..=WindowSettings::MAX_SIDE,
                                )
                                .aria_label("窗口宽度")
                                .w(80);
                                ui.text("高度");
                                ui.number_input(
                                    &mut window.height,
                                    WindowSettings::MIN_HEIGHT..=WindowSettings::MAX_SIDE,
                                )
                                .aria_label("窗口高度")
                                .w(80);
                                ui.text("逻辑像素").muted();
                            });
                        if window.remember_size {
                            ui.text(
                                "使用关闭前未最大化的窗口尺寸。关闭此选项后，恢复手动设置的宽高。",
                            )
                            .text_sm()
                            .muted();
                        }
                    });
                ui.column()
                    .w_fill()
                    .disabled(locked || self.job.is_some())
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
                            ui.segmented(&mut prefs.snapshots_per_drive).children(|g| {
                                for n in 2..=8 {
                                    g.item(n, n);
                                }
                            });
                        });
                        ui.text("下次成功采集该盘时会移除超出上限的旧快照。")
                            .text_sm()
                            .muted();
                        ui.switch(&mut prefs.path_software_inference, "根据路径推断软件归属");
                        ui.text("更改后可在目录树中点「重新识别」更新当前快照。")
                            .text_sm()
                            .muted();
                    });
            });
    }

    pub fn connection_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let p = Palette::of(&ui.theme());
        ui.scroll()
            .fill()
            .px(((w - 920.) / 2.).max(22.))
            .py(22)
            .gap(14)
            .children(|ui| {
                ui.heading("连接与诊断");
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
                            && !open_url(EVERYTHING_URL)
                        {
                            self.notify(
                                "无法打开 Everything 官网，请检查默认浏览器设置。",
                                Tone::Danger,
                            );
                        }
                    });
            });
    }
}
