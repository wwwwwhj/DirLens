mod download;
mod icon;
mod notes;
mod proxy;
#[cfg(test)]
mod tests;

use crate::{
    Lens, http,
    theme::{self, Palette},
    zh::date,
};
use cpui::{IconName as Icon, Tone, Ui};
use dir_lens::{
    model::{Result, now},
    storage,
    update::*,
};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Entry {
    tag_name: String,
    prerelease: bool,
    draft: bool,
}

fn latest(entries: Vec<Entry>) -> Option<String> {
    let current = semver::Version::parse(VERSION).ok()?;
    entries
        .into_iter()
        .filter(|e| !e.draft && !e.prerelease)
        .filter_map(|e| stable_version(e.tag_name.strip_prefix('v')?))
        .filter(|v| v > &current)
        .max()
        .map(|v| v.to_string())
}

struct Offer {
    release: Release,
    json: Vec<u8>,
    sig: Vec<u8>,
}

impl Offer {
    fn has_cache(&self, home: &Path) -> bool {
        fs::symlink_metadata(download::partial(home, &self.release)).is_ok_and(|meta| {
            meta.is_file() && (1..=self.release.package.size as u64).contains(&meta.len())
        })
    }
}

fn check(mode: Distribution, proxy: http::Proxy, waiting: impl Fn(u64)) -> Result<Option<Offer>> {
    let get =
        |url: &str, limit| http::retry(|| http::download(url, limit, proxy, |_| {}), &waiting);
    let bytes = get(
        "https://api.github.com/repos/wwwwwhj/DirLens/releases?per_page=100",
        8 << 20,
    )?;
    let Some(tag) = latest(serde_json::from_slice(&bytes)?) else {
        return Ok(None);
    };
    let url = format!("{RELEASES}/download/v{tag}/update.json");
    let json = get(&url, MANIFEST_LIMIT)?;
    let sig = get(&format!("{url}.sig"), 64)?;
    let release = Release::verify(&json, &sig, mode)?;
    if release.version != tag {
        return Err(error("发布标签与更新清单不匹配。"));
    }
    Ok(Some(Offer { release, json, sig }))
}

enum Event {
    Checked(Result<Option<Offer>>, bool),
    Progress(u8),
    Retry(u64),
    Downloaded(Result<Vec<u8>>),
}

#[derive(Default)]
pub struct Updates {
    home: PathBuf,
    prefs: Preferences,
    system_port: http::Proxy,
    proxy_input: String,
    retry_at: Option<Instant>,
    resumable: bool,
    initialized: bool,
    rx: Option<mpsc::Receiver<Event>>,
    offer: Option<Offer>,
    progress: Option<u8>,
    bytes: Option<Vec<u8>>,
    message: String,
}

impl Updates {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            ..Self::default()
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.prefs.save(&self.home) {
            self.message = format!("更新偏好保存失败，{e}");
        }
    }

    fn retry_seconds(&self) -> Option<u64> {
        let remaining = self.retry_at?.saturating_duration_since(Instant::now());
        (!remaining.is_zero()).then(|| remaining.as_millis().div_ceil(1000) as u64)
    }

    fn proxy_label(&self) -> String {
        match (self.prefs.proxy_port, self.system_port) {
            (Some(port), _) => format!("手动代理　127.0.0.1:{port}"),
            (None, Some(port)) => format!("跟随 Windows　检测到本地代理 127.0.0.1:{port}"),
            _ => "跟随 Windows　未检测到固定的本地 HTTP 代理".into(),
        }
    }

    fn check(&mut self, manual: bool) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.offer = None;
        self.bytes = None;
        self.message.clear();
        let proxy = self.prefs.proxy_port;
        std::thread::spawn(move || {
            let result = (|| {
                check(Distribution::detect(&root()?)?, proxy, |seconds| {
                    let _ = tx.send(Event::Retry(seconds));
                })
            })();
            let _ = tx.send(Event::Checked(result, manual));
        });
    }

    fn download(&mut self) {
        let Some(offer) = &self.offer else { return };
        let r = offer.release.clone();
        let url = format!("{RELEASES}/download/v{}/{}", r.version, r.package.file);
        let home = self.home.clone();
        let proxy = self.prefs.proxy_port;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.progress = Some(0);
        self.message.clear();
        std::thread::spawn(move || {
            let result = download::package(
                &home,
                &r,
                &url,
                proxy,
                |n| {
                    let _ = tx.send(Event::Progress(n));
                },
                |seconds| {
                    let _ = tx.send(Event::Retry(seconds));
                },
            );
            let _ = tx.send(Event::Downloaded(result));
        });
    }

    fn launch(&self) -> Result<()> {
        if storage::read_pending(&self.home).is_some() {
            return Err(error("请先完成或取消已安排的数据迁移。"));
        }
        let app = root()?;
        let work = app.join(WORK);
        check_path(&work)?;
        let offer = self.offer.as_ref().ok_or_else(|| error("请重新检查更新"))?;
        let bytes = self
            .bytes
            .as_ref()
            .ok_or_else(|| error("请重新下载更新包"))?;
        let mode = Distribution::detect(&app)?;
        Release::verify(&offer.json, &offer.sig, mode)?.check(bytes)?;
        if work.try_exists()? {
            cleanup(&work)?;
        }
        fs::create_dir(&work)?;
        let result = (|| -> Result<()> {
            write(&work.join("update.json"), &offer.json)?;
            write(&work.join("update.json.sig"), &offer.sig)?;
            write(
                &work.join(if mode == Distribution::Setup {
                    "package.exe"
                } else {
                    "package.zip"
                }),
                bytes,
            )?;
            let runner = work.join("runner.exe");
            check_path(&app.join(UPDATER))?;
            write(&runner, &read(&app.join(UPDATER), 64 << 20)?)?;
            let mut cmd = Command::new(runner);
            cmd.arg(std::process::id().to_string());
            if self.home != mode.home(&app)? {
                // 手动重试中断的更新时也要重启到同一个数据指引目录。
                write(&work.join("home.json"), &serde_json::to_vec(&self.home)?)?;
            }
            cmd.current_dir(&app).spawn()?;
            let _ = remove(&download::partial(&self.home, &offer.release));
            Ok(())
        })();
        if result.is_err() {
            let _ = write(&work.join("finished"), VERSION.as_bytes());
            let _ = cleanup(&work);
        }
        result
    }

    pub fn available(&self) -> bool {
        self.offer.is_some()
    }
}

const DIALOG: &str = "dirlens_update";

impl Lens {
    pub fn poll_updates(&mut self, ui: &mut Ui<'_>) {
        if !self.preferences_loaded || self.failed {
            return;
        }
        let u = &mut self.updates;
        if !u.initialized {
            u.initialized = true;
            u.system_port = proxy::system_port();
            match Preferences::load(&u.home) {
                Ok(p) => {
                    if let Some(port) = p.proxy_port {
                        u.proxy_input = format!("127.0.0.1:{port}");
                    }
                    u.prefs = p;
                }
                Err(e) => {
                    u.prefs.automatic = false;
                    u.message = e.detail;
                }
            }
            if let Ok(app) = root() {
                let work = app.join(WORK);
                if work.join("finished").is_file() && cleanup(&work).is_ok() {
                    // 本次升级由旧版更新器执行，新程序首次启动时再通知资源管理器。
                    let exe = app.join("dir-lens.exe");
                    let _ = std::thread::Builder::new().spawn(move || icon::refresh(&exe));
                }
                if u.prefs.automatic
                    && !cfg!(test)
                    && std::env::var_os("DIR_LENS_ACCEPTANCE_DIR").is_none()
                    && app.join(UPDATER).is_file()
                    && (now().saturating_sub(u.prefs.checked) >= 86_400_000
                        || u.prefs.checked > now())
                {
                    u.prefs.checked = now();
                    u.save();
                    u.check(false);
                }
            }
        }
        while let Some(rx) = &u.rx {
            match rx.try_recv() {
                Ok(Event::Retry(seconds)) => {
                    u.retry_at = Some(Instant::now() + Duration::from_secs(seconds))
                }
                Ok(Event::Progress(n)) => {
                    u.retry_at = None;
                    u.progress = Some(n);
                }
                Ok(Event::Downloaded(result)) => {
                    u.rx = None;
                    u.progress = None;
                    match result {
                        Ok(b) => u.bytes = Some(b),
                        Err(e) => {
                            u.resumable = u.offer.as_ref().is_some_and(|o| o.has_cache(&u.home));
                            u.message = e.detail;
                        }
                    }
                }
                Ok(Event::Checked(result, manual)) => {
                    u.rx = None;
                    match result {
                        Ok(offer) => {
                            u.prefs.checked = now();
                            u.save();
                            if let Some(offer) = offer {
                                if manual
                                    || u.prefs.skipped.as_ref() != Some(&offer.release.version)
                                {
                                    if manual {
                                        ui.open_dialog(DIALOG);
                                    } else {
                                        self.toasts.push((
                                            format!("发现新版本 {}", offer.release.version),
                                            Tone::Success,
                                        ));
                                    }
                                    u.resumable = offer.has_cache(&u.home);
                                    u.offer = Some(offer);
                                }
                            } else if manual {
                                self.toasts.push(("已是最新版本".into(), Tone::Success));
                            }
                        }
                        Err(e) => u.message = format!("检查更新失败，{}", e.detail),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(100));
                    break;
                }
                Err(_) => {
                    u.rx = None;
                    u.progress = None;
                    u.message = "更新任务已退出，请重试。".into();
                }
            }
        }
        if u.rx.is_none() {
            u.retry_at = None;
        }
    }

    pub fn about_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let locked = self.pending || !self.preferences_loaded || self.failed;
        let u = &mut self.updates;
        let label = root()
            .and_then(|path| Distribution::detect(&path))
            .map_or("发行标记异常", Distribution::label);
        ui.scroll().fill().bg(p.canvas)
            .px(((w - 920.) / 2.).max(22.)).py(22).gap(16).children(|ui| {
                ui.row().w_fill().children(|ui| {
                    ui.heading("关于与更新");
                    ui.spacer();
                    if ui.button("发布记录").icon(Icon::ExternalLink).link().clicked()
                        && !crate::preferences::open_url(RELEASES)
                    {
                        u.message = format!("请在浏览器中打开 {RELEASES}");
                    }
                });
                ui.column().w_fill().p(22).rounded(12).bordered().shadow_sm()
                    .bg(p.card).gap(18).disabled(locked).children(|ui| {
                    ui.row().w_fill().gap(16).children(|ui| {
                        ui.image(&crate::APP_ICON).size(68, 68);
                        ui.column().gap(5).children(|ui| {
                            ui.row().gap(10).children(|ui| {
                                ui.text("DirLens 目录镜").text_size(21).font_semibold();
                                theme::pill(ui, format!("v{VERSION}"), (p.selected_bg, p.accent_fg));
                            });
                            ui.text(format!("{label}   ·   Windows x64")).muted();
                        });
                        ui.spacer();
                        if let Some(o) = &u.offer {
                            if u.rx.is_none() && ui.button("重新检查").ghost().clicked() {
                                u.check(true);
                            } else if ui.button(format!("查看更新  {}", o.release.version))
                                .icon(Icon::Download).primary().clicked() {
                                ui.open_dialog(DIALOG);
                            }
                        } else if let Some(seconds) = u.retry_seconds() {
                            ui.text(format!("{seconds} 秒后自动重试…")).muted();
                        } else if u.rx.is_some() {
                            ui.spinner();
                            ui.text("正在检查更新…").muted();
                        } else if ui.button("检查更新").icon(Icon::Refresh).primary().clicked() {
                            u.check(true);
                        }
                    });
                    if let Some(n) = u.progress {
                        ui.progress(Some(n as f64 / 100.)).w_fill();
                    }
                    ui.separator();
                    ui.row().w_fill().gap(10).disabled(u.rx.is_some()).children(|ui| {
                        let previous = u.prefs.automatic;
                        ui.switch(&mut u.prefs.automatic, "启动时自动检查更新");
                        if previous != u.prefs.automatic {
                            u.save();
                        }
                        ui.text("每天最多一次").text_sm().muted();
                        ui.spacer();
                        if u.prefs.checked > 0 {
                            ui.icon(Icon::Clock).size(14).text_color(t.muted_foreground);
                            ui.text(format!("上次检查  {}", date(Some(u.prefs.checked as i64)))).text_sm().muted();
                        }
                    });
                });
                ui.column().w_fill().p(22).rounded(12).bordered().shadow_sm()
                    .bg(p.card).gap(14).disabled(locked || u.rx.is_some()).children(|ui| {
                    ui.row().w_fill().gap(9).children(|ui| {
                        ui.icon(Icon::Globe).size(18).text_color(p.accent_fg);
                        ui.text("更新代理").text_size(15).font_semibold();
                        ui.spacer();
                        theme::pill(ui, u.proxy_label(), (p.selected_bg, p.accent_fg));
                    });
                    ui.text("仅用于应用更新。支持本机 HTTP 或混合端口，点击「自动检测」恢复系统设置。")
                        .text_sm().muted();
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text_input(&mut u.proxy_input)
                            .placeholder("输入本机端口或地址，如 7897 或 127.0.0.1:7897")
                            .max_length(40).w_fill();
                        if ui.button("应用代理").disabled(u.proxy_input.trim().is_empty()).clicked() {
                            if let Some(port) = proxy::port(&u.proxy_input) {
                                u.prefs.proxy_port = Some(port);
                                u.proxy_input = format!("127.0.0.1:{port}");
                                u.message.clear();
                                u.save();
                            } else {
                                u.message = "请输入本地 HTTP 代理端口（1–65535）或 127.0.0.1:端口。".into();
                            }
                        }
                        if ui.button("自动检测").icon(Icon::Search).clicked() {
                            u.system_port = proxy::system_port();
                            u.prefs.proxy_port = None;
                            u.proxy_input.clear();
                            u.message.clear();
                            u.save();
                        }
                    });
                });
                if !u.message.is_empty() {
                    ui.text(&u.message).selectable().text_color(p.danger.1);
                }
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.icon(Icon::ShieldCheck).size(16).text_color(p.safe.1);
                    ui.text("安装前会验证更新签名和文件完整性。检查更新不会上传快照或目录内容。").text_sm().muted();
                });
            });
    }

    pub fn update_dialog(&mut self, ui: &mut Ui<'_>) {
        if !ui.is_dialog_open(DIALOG) {
            return;
        }
        let locked = self.busy() || !self.expanding.is_empty() || !self.drafts.is_empty();
        let u = &mut self.updates;
        let Some(o) = &u.offer else {
            ui.close_dialog(DIALOG);
            return;
        };
        let mut skip = false;
        let mut later = false;
        let mut action = false;
        ui.dialog(DIALOG).title("发现新版本").children(|ui| {
            let r = &o.release;
            ui.text(format!(
                "DirLens  {VERSION}  →  {}　·　{:.1} MiB",
                r.version,
                r.package.size as f64 / 1048576.
            ))
            .font_semibold();
            // 小窗口中给下载进度和错误提示留出空间，避免操作按钮被挤出弹窗。
            let reserve = if !u.message.is_empty() || u.progress.is_some() {
                360.
            } else {
                270.
            };
            let height = (ui.window_size().1 - reserve).clamp(160., 360.);
            ui.scroll().max_h(height).w(480).gap(6).children(|ui| {
                notes::show(ui, &r.notes);
            });
            ui.separator();
            ui.text("重启后更新程序，保留快照、设置、自定义规则和 Everything。")
                .text_sm()
                .muted();
            if u.bytes.is_none() {
                ui.text(u.proxy_label()).text_sm().muted();
            }
            if let Some(n) = u.progress {
                ui.progress(Some(n as f64 / 100.)).w_fill();
                if let Some(seconds) = u.retry_seconds() {
                    ui.text(format!("已下载 {n}%　{seconds} 秒后自动重试…"));
                } else {
                    ui.text(format!("正在下载　{n}%"));
                }
            }
            if !u.message.is_empty() {
                ui.alert(&u.message).danger();
            }
            if locked && u.bytes.is_some() {
                ui.text("请先完成后台任务、保存设置或处理标注草稿。")
                    .text_sm();
            }
            ui.row().w_fill().gap(8).children(|ui| {
                skip = ui.button("跳过此版本").disabled(u.rx.is_some()).clicked();
                ui.spacer();
                later = ui.button("稍后提醒").clicked();
                action = ui
                    .button(if u.bytes.is_some() {
                        "重启并更新"
                    } else if u.resumable {
                        "继续下载"
                    } else {
                        "下载更新"
                    })
                    .primary()
                    .disabled(u.rx.is_some() || (u.bytes.is_some() && locked))
                    .clicked();
            });
        });
        if skip {
            let _ = remove(&download::partial(&u.home, &o.release));
            u.prefs.skipped = Some(o.release.version.clone());
            u.offer = None;
            u.bytes = None;
            u.save();
        }
        if skip || later || ui.dialog_dismissed(DIALOG) {
            ui.close_dialog(DIALOG);
        }
        if action {
            if u.bytes.is_none() {
                u.download();
            } else {
                match u.launch() {
                    Ok(()) => ui.quit(),
                    Err(e) => {
                        u.message = format!("无法开始更新，{} 可从发布记录手动下载。", e.detail)
                    }
                }
            }
        }
    }
}

#[test]
fn update_from_preview_keeps_preferences_and_only_offers_stable_releases() {
    let prefs: Preferences =
        serde_json::from_str(r#"{"automatic":false,"preview":true,"checked":123,"skipped":null}"#)
            .unwrap();
    assert!(!prefs.automatic);
    assert_eq!(prefs.checked, 123);
    assert_eq!(prefs.proxy_port, None);
    let entries = serde_json::from_str(
        r#"[
        {"tag_name":"v99.0.0-preview.10","prerelease":false,"draft":false},
        {"tag_name":"v99.0.0","prerelease":true,"draft":false},
        {"tag_name":"v98.10.0","prerelease":false,"draft":false},
        {"tag_name":"v98.2.0","prerelease":false,"draft":false},
        {"tag_name":"v100.0.0","prerelease":false,"draft":true},
        {"tag_name":"v99.1.0-beta.2","prerelease":false,"draft":false}
    ]"#,
    )
    .unwrap();
    assert_eq!(latest(entries).as_deref(), Some("98.10.0"));
}
