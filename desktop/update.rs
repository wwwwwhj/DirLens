use crate::{Lens, http, zh::date};
use cpui::{Tone, Ui};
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
    time::Duration,
};

#[derive(Deserialize)]
struct Entry {
    tag_name: String,
    prerelease: bool,
    draft: bool,
}

fn latest(entries: Vec<Entry>, preview: bool) -> Option<String> {
    let current = version(VERSION)?;
    entries
        .into_iter()
        .filter(|e| !e.draft && (preview || !e.prerelease))
        .filter_map(|e| version(e.tag_name.strip_prefix('v')?))
        .filter(|v| v > &current && (preview || v.pre.is_empty()))
        .max()
        .map(|v| v.to_string())
}

struct Offer {
    release: Release,
    json: Vec<u8>,
    sig: Vec<u8>,
}

fn check(preview: bool, mode: Distribution) -> Result<Option<Offer>> {
    let bytes = http::download(
        "https://api.github.com/repos/wwwwwhj/DirLens/releases?per_page=100",
        8 << 20,
        |_| {},
    )?;
    let Some(tag) = latest(serde_json::from_slice(&bytes)?, preview) else {
        return Ok(None);
    };
    let url = format!("{RELEASES}/download/v{tag}/update.json");
    let json = http::download(&url, MANIFEST_LIMIT, |_| {})?;
    let sig = http::download(&format!("{url}.sig"), 64, |_| {})?;
    let release = Release::verify(&json, &sig, mode)?;
    if release.version != tag {
        return Err(error("发布标签与更新清单不匹配。"));
    }
    Ok(Some(Offer { release, json, sig }))
}

enum Event {
    Checked(Result<Option<Offer>>, bool),
    Progress(u8),
    Downloaded(Result<Vec<u8>>),
}

#[derive(Default)]
pub struct Updates {
    home: PathBuf,
    prefs: Preferences,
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

    fn check(&mut self, manual: bool) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.offer = None;
        self.bytes = None;
        self.message.clear();
        let preview = self.prefs.preview;
        std::thread::spawn(move || {
            let result = (|| check(preview, Distribution::detect(&root()?)?))();
            let _ = tx.send(Event::Checked(result, manual));
        });
    }

    fn download(&mut self) {
        let Some(offer) = &self.offer else { return };
        let r = &offer.release;
        let url = format!("{RELEASES}/download/v{}/{}", r.version, r.package.file);
        let size = r.package.size;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.progress = Some(0);
        self.message.clear();
        std::thread::spawn(move || {
            let result = http::download(&url, size, |n| {
                let _ = tx.send(Event::Progress(n));
            });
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
            match Preferences::load(&u.home) {
                Ok(p) => u.prefs = p,
                Err(e) => {
                    u.prefs.automatic = false;
                    u.message = e.detail;
                }
            }
            if let Ok(app) = root() {
                let work = app.join(WORK);
                if work.join("finished").is_file() {
                    let _ = cleanup(&work);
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
                Ok(Event::Progress(n)) => u.progress = Some(n),
                Ok(Event::Downloaded(result)) => {
                    u.rx = None;
                    u.progress = None;
                    if let Some(offer) = &u.offer {
                        match result.and_then(|b| {
                            offer.release.check(&b)?;
                            Ok(b)
                        }) {
                            Ok(b) => u.bytes = Some(b),
                            Err(e) => u.message = e.detail,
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
                                    u.offer = Some(offer);
                                }
                            } else if manual {
                                u.message = "已是最新版本".into();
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
    }

    pub fn update_settings(&mut self, ui: &mut Ui<'_>) {
        let u = &mut self.updates;
        let label = root()
            .and_then(|p| Distribution::detect(&p))
            .map_or("发行标记异常", Distribution::label);
        ui.row().w_fill().gap(10).children(|ui| {
            ui.text("关于与更新").font_semibold();
            ui.text(format!("DirLens {VERSION} · {label} · x64"))
                .text_sm()
                .muted();
            ui.spacer();
            if ui.button("发布记录").link().clicked() && !crate::preferences::open_url(RELEASES)
            {
                u.message = format!("请在浏览器中打开 {RELEASES}");
            }
            if ui.button("检查更新").disabled(u.rx.is_some()).clicked() {
                u.check(true);
            }
        });
        ui.separator();
        ui.column()
            .w_fill()
            .gap(10)
            .disabled(u.rx.is_some())
            .children(|ui| {
                let previous = (u.prefs.automatic, u.prefs.preview);
                ui.switch(&mut u.prefs.automatic, "启动时自动检查更新（每天最多一次）");
                ui.switch(&mut u.prefs.preview, "接收预览版更新");
                if previous.1 != u.prefs.preview {
                    u.offer = None;
                    u.bytes = None;
                    u.message.clear();
                    u.prefs.checked = 0;
                    u.prefs.skipped = None;
                }
                if previous != (u.prefs.automatic, u.prefs.preview) {
                    u.save();
                }
            });
        ui.text("更新选项即时保存。仅向 GitHub 请求发布信息，不上传快照或目录内容。")
            .text_sm()
            .muted();
        if u.prefs.checked > 0 {
            ui.text(format!("上次检查　{}", date(Some(u.prefs.checked as i64))))
                .text_sm()
                .muted();
        }
        if let Some(o) = &u.offer {
            if ui
                .button(format!("查看更新　{}", o.release.version))
                .primary()
                .clicked()
            {
                ui.open_dialog(DIALOG);
            }
        } else if u.rx.is_some() {
            ui.text("正在检查更新…").muted();
        }
        if !u.message.is_empty() {
            ui.text(&u.message).text_sm().selectable();
        }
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
            ui.scroll().max_h(280).w(480).children(|ui| {
                ui.text(&r.notes).selectable();
            });
            ui.separator();
            ui.text("重启后更新程序，保留快照、设置、自定义规则和 Everything。")
                .text_sm()
                .muted();
            if let Some(n) = u.progress {
                ui.progress(Some(n as f64 / 100.)).w_fill();
                ui.text(format!("正在下载　{n}%"));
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
                    } else {
                        "下载更新"
                    })
                    .primary()
                    .disabled(u.rx.is_some() || (u.bytes.is_some() && locked))
                    .clicked();
            });
        });
        if skip {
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
fn update_channels_use_numeric_preview_order_and_skip_drafts() {
    let entries = || {
        serde_json::from_str(
            r#"[
        {"tag_name":"v99.0.0-preview.10","prerelease":true,"draft":false},
        {"tag_name":"v99.0.0-preview.2","prerelease":true,"draft":false},
        {"tag_name":"v98.1.0","prerelease":false,"draft":false},
        {"tag_name":"v100.0.0","prerelease":false,"draft":true},
        {"tag_name":"v99.1.0-beta.2","prerelease":false,"draft":false}
    ]"#,
        )
        .unwrap()
    };
    assert_eq!(
        latest(entries(), true).as_deref(),
        Some("99.0.0-preview.10")
    );
    assert_eq!(latest(entries(), false).as_deref(), Some("98.1.0"));
}
