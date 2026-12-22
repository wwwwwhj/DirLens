use super::{Client, Install, Reply, Request, portable};
use crate::{Lens, Work};
use cpui::{Tone, Ui};
use dir_lens::model::{ProviderStatus, Result};
use rfd::FileDialog;
use std::time::{Duration, Instant};

impl Client {
    pub fn progress(&mut self, n: u8) {
        if let Some(form) = &mut self.dialog {
            form.progress = Some(n);
        }
    }
}

impl Lens {
    pub fn client_status(&mut self, p: ProviderStatus) {
        let now = Instant::now();
        let waiting = self.client.starting_until.is_some_and(|end| now < end);
        let retry = p.state == "loading"
            || (waiting && matches!(p.state, "disconnected" | "busy" | "unavailable"));
        self.client.poll_at = retry.then(|| now + Duration::from_secs(2));
        if !retry && self.client.starting_until.take().is_some() {
            if p.state == "ready" {
                self.notify("Everything 已连接", Tone::Success);
            } else {
                self.notify(
                    "尚未连接，请检查 Everything 默认实例和索引设置。",
                    Tone::Warning,
                );
            }
        }
        self.provider = Some(p);
    }

    pub fn poll_client(&mut self, ui: &mut Ui<'_>) {
        if let Some(at) = self.client.poll_at
            && !self.busy()
        {
            let wait = at.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                // 探测不占用页面的 pending 状态，避免索引加载时反复清空首屏。
                self.client.poll_at = None;
                let _ = self.tx.send(Work::Probe);
            } else {
                ui.request_repaint_after(wait);
            }
        }
    }

    pub fn client_reply(&mut self, reply: Result<Reply>) {
        self.pending = false;
        match reply {
            Ok(Reply::Selected(path, start, saved)) => {
                let installed = self.client.dialog.take().is_some();
                self.admin.form.everything_path = saved.clone();
                self.prefs.everything_path = saved;
                self.client.path = Some(path.clone());
                self.notify(
                    if installed {
                        "Everything 便携版已安装"
                    } else {
                        "已记住 Everything 程序位置"
                    },
                    Tone::Success,
                );
                if start {
                    self.send(Work::Client(Request::Open(path)));
                }
            }
            Ok(Reply::Opened) => {
                if !self.ready() {
                    self.client.starting_until = Some(Instant::now() + Duration::from_secs(60));
                    self.notice = "正在等待 Everything 默认实例…".into();
                }
                self.client.poll_at = Some(Instant::now() + Duration::from_millis(500));
            }
            Err(e) => {
                if let Some(form) = &mut self.client.dialog {
                    form.progress = None;
                    form.error = Some(e.detail);
                } else {
                    self.notify(e.detail, Tone::Danger);
                }
            }
        }
    }

    pub fn client_actions(&mut self, ui: &mut Ui<'_>) {
        let Some(status) = self.provider.as_ref() else {
            return;
        };
        if !status.sdk_loaded || status.state == "fixture" {
            return;
        }
        let loading = status.state == "loading";
        let running = matches!(status.state, "ready" | "loading" | "unsupported");
        let settings = self.admin.section.is_some();
        let path = self.client.path.clone();
        let locked = self.busy();
        if settings && let Some(file) = &path {
            ui.text(format!("启动程序　{}", file.display()))
                .text_sm()
                .muted()
                .selectable();
        }
        if loading || self.client.starting_until.is_some() {
            ui.row().gap(8).children(|ui| {
                ui.spinner();
                ui.text(if loading {
                    "索引加载中，就绪后将自动连接"
                } else {
                    "等待连接，请在 Everything 中完成首次设置"
                })
                .text_sm()
                .muted();
            });
            if !settings {
                return;
            }
        }
        ui.flow().gap(8).disabled(locked).children(|ui| {
            if let Some(path) = &path {
                let label = if running {
                    "打开 Everything"
                } else {
                    "启动 Everything"
                };
                if ui
                    .button(label)
                    .primary()
                    .tooltip(path.display().to_string())
                    .disabled(self.client.starting_until.is_some())
                    .clicked()
                {
                    self.send(Work::Client(Request::Open(path.clone())));
                }
            }
            if !loading && self.client.starting_until.is_none() && (settings || !self.ready()) {
                let button = ui.button("安装便携版");
                let button = if path.is_none() {
                    button.primary()
                } else {
                    button
                };
                if button.clicked() {
                    self.show_install();
                }
            }
            if ui.button("选择已有程序").clicked()
                && let Some(file) = FileDialog::new()
                    .set_title("选择 Everything.exe")
                    .add_filter("Everything", &["exe"])
                    .pick_file()
            {
                self.send(Work::Client(Request::Select(file)));
            }
        });
    }

    pub fn show_install(&mut self) {
        let Ok(target) = super::default_dir() else {
            self.notify("无法定位目录镜的程序目录。", Tone::Danger);
            return;
        };
        self.client.dialog = Some(Install {
            target,
            start: !self
                .provider
                .as_ref()
                .is_some_and(|s| matches!(s.state, "unsupported" | "ready" | "loading")),
            progress: None,
            error: None,
        });
    }

    pub fn install_dialog(&mut self, ui: &mut Ui<'_>) {
        const ID: &str = "everything_install";
        let Some(form) = &mut self.client.dialog else {
            if ui.is_dialog_open(ID) {
                ui.close_dialog(ID);
            }
            return;
        };
        if !ui.is_dialog_open(ID) {
            ui.open_dialog(ID);
        }
        let mut cancel = false;
        let mut install = false;
        ui.dialog(ID)
            .title("安装 Everything 便携版")
            .children(|ui| {
                ui.text(format!(
                    "{} · x64 多语言完整版 · 1.82 MiB",
                    portable::VERSION
                ))
                .font_semibold();
                ui.text(portable::download_url())
                    .selectable()
                    .text_sm()
                    .muted();
                ui.text("下载后校验 SHA-256，再解压到新目录。")
                    .text_sm()
                    .muted();
                if self
                    .provider
                    .as_ref()
                    .is_some_and(|s| matches!(s.state, "unsupported" | "ready"))
                {
                    ui.text("检测到正在运行的默认实例，请先退出该实例再启动便携版。")
                        .text_sm();
                } else {
                    ui.text("首次索引可能需要在 Everything 中确认权限。")
                        .text_sm()
                        .muted();
                }
                ui.separator();
                ui.text("安装位置").text_sm().muted();
                ui.text(form.target.display()).text_sm().selectable();
                if let Some(n) = form.progress {
                    ui.progress(Some(n as f64 / 100.)).w_fill();
                    ui.text(if n == 100 {
                        "正在校验并解压…".into()
                    } else {
                        format!("正在下载　{n}%")
                    })
                    .text_sm();
                    return;
                }
                if ui.button("选择父目录…").small().clicked()
                    && let Some(parent) = FileDialog::new()
                        .set_title("选择父目录，将在其中新建 Everything 文件夹")
                        .pick_folder()
                {
                    form.target = parent.join("Everything");
                    form.error = None;
                }
                ui.checkbox(&mut form.start, "安装完成后启动 Everything");
                if let Some(error) = &form.error {
                    ui.alert(error).danger();
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    cancel = ui.button("取消").clicked();
                    install = ui
                        .button(if form.error.is_some() {
                            "重试"
                        } else {
                            "下载并安装"
                        })
                        .primary()
                        .clicked();
                });
            });
        if form.progress.is_some() {
            return;
        }
        if cancel || ui.dialog_dismissed(ID) {
            ui.close_dialog(ID);
            self.client.dialog = None;
        } else if install {
            form.progress = Some(0);
            form.error = None;
            let request = Request::Install {
                target: form.target.clone(),
                start: form.start,
            };
            self.send(Work::Client(request));
        }
    }
}
