use super::*;
use cpui::{Context, Key, Offscreen};
use dir_lens::db::Sort;
use space::Mode as SpaceMode;
use tree::Quick;

#[path = "../src/test_dir.rs"]
mod test_dir;
pub(super) use test_dir::TestDir;

fn workspace_point(x: f32, y: f32) -> (f32, f32) {
    (view::NAV_WIDTH + x, browse::DRIVE_HEADER + y)
}

fn click_at(ctx: &mut Context, surface: &mut Offscreen, app: &mut Lens, pos: (f32, f32)) {
    // 表单变化会改变按钮的可用状态，先让命中测试使用最新布局。
    ctx.input.pointer = Some(pos);
    ctx.frame(surface, app);
    ctx.input.pointer = Some(pos);
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(surface, app);
    ctx.input.pointer = Some(pos);
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(surface, app);
    ctx.frame(surface, app);
}

fn driver() -> impl FnMut(&mut Lens, Option<Key>, &str) {
    let mut ctx = Context::new(style(Theme::light()));
    ctx.set_themes(style(Theme::light()), style(Theme::dark()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    move |app: &mut Lens, key: Option<Key>, capture: &str| {
        if let Some(k) = key {
            ctx.input.push_key(k);
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            ctx.frame(&mut surface, app);
            assert!(!app.failed, "{}", app.notice);
            if !app.pending
                && !app.analysis.cleanup.as_ref().is_some_and(crate::cleanup::Report::loading_files)
                && app.expanding.is_empty()
                && app.job.is_none()
                && (!app.picked || app.tree.entry().is_none() || app.inspection.is_some())
            {
                break;
            }
            assert!(Instant::now() < deadline, "{}", app.notice);
            std::thread::sleep(Duration::from_millis(12));
        }
        ctx.frame(&mut surface, app);
        if !capture.is_empty() {
            save_frame(&surface, capture);
        }
    }
}

#[test]
fn deep_tree_keeps_children_indented_and_siblings_aligned() {
    struct Guides([f32; 5]);
    impl App for Guides {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let p = theme::Palette::of(&ui.theme());
            // 两种列宽分别覆盖层号和辅助线，web 的子项都应继续右移。
            let depths = [9, 10, 11, 11, 32];
            let step = theme::tree_step(ui.window_size().0, depths.into_iter().max().unwrap());
            ui.column().fill().gap(0).children(|ui| {
                for (x, depth) in self.0.iter_mut().zip(depths) {
                    ui.row().w_fill().h(24).gap(0).children(|ui| {
                        theme::tree_guides(ui, depth, step, &p);
                        let (_, marker) = ui.row().size(16, 16).children_with_response(|_| {});
                        *x = marker.rect().x;
                    });
                }
            });
        }
    }
    for width in [200., 320.] {
        let mut ctx = Context::new(style(Theme::light()));
        let mut surface = Offscreen::new(width, 120., 1.).unwrap();
        let mut app = Guides([0.; 5]);
        ctx.frame(&mut surface, &mut app);
        ctx.frame(&mut surface, &mut app);
        let [web, child, first, second, last] = app.0;
        assert!(web < child && child < first && first == second && second < last);
        assert!(last <= width / 2.);
    }
}

#[test]
fn window_preferences_survive_restart_and_preserve_manual_size() {
    let home = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("window-{}-{}", std::process::id(), now()));
    std::fs::create_dir(&home).unwrap();
    let screen = (1920, 1040);
    let mut app = Lens::new(home.clone(), true);
    let initial = app.window_options(screen);
    assert!(initial.centered);
    assert_eq!(initial.size, (1400., 880.));
    assert_eq!(initial.min_size, Some((760., 580.)));
    // 保留通道但不启动后台服务，单独验证窗口生命周期。
    let _channels = app.start.take();
    app.preferences_loaded = true;
    app.open_settings(Section::General);
    app.admin.window.width = 1200;
    app.admin.window.height = 800;
    app.admin.window.centered = false;
    assert!(app.settings_dirty());
    app.save_preferences();
    assert!(!app.settings_dirty());
    assert_eq!(WindowSettings::load(&home).unwrap(), app.window);
    app.admin.window.remember_size = true;
    app.save_preferences();
    dpi(&mut app, 960, 640, 1.5, "window-settings");
    let mut ctx = Context::new(style(Theme::light()));
    ctx.set_window_maximized(true);
    ctx.frame(&mut Offscreen::new(1600., 900., 1.).unwrap(), &mut app);
    drop(app);

    let mut app = Lens::new(home.clone(), true);
    let restored = app.window_options(screen);
    assert!(!restored.centered);
    assert_eq!(restored.size, (960., 640.));
    assert_eq!(app.window_options((900, 560)).size, (900., 580.));
    app.open_settings(Section::General);
    app.admin.window.remember_size = false;
    app.save_preferences();
    assert_eq!(app.window_options(screen).size, (1200., 800.));
    std::fs::remove_file(home.join("window.json")).unwrap();
    std::fs::remove_dir(home).unwrap();
}

fn add_sample_drives(app: &mut Lens) {
    for (letter, label, free) in [
        ("D", "设计素材", 738_u64),
        ("E", "开发环境", 132),
        ("F", "备份", 49),
        ("G", "移动硬盘与长期归档数据", 638),
        ("H", "外接设备", 320),
    ] {
        app.drives.push(DriveInfo {
            letter: letter.into(),
            scope: format!("{letter}:\\"),
            label: label.into(),
            volume_id: format!("fixture-{letter}"),
            drive_type: "fixed",
            total_bytes: Some((931_u64 << 30).to_string()),
            free_bytes: Some((free << 30).to_string()),
            used_bytes: Some(((931 - free) << 30).to_string()),
        });
    }
}

#[test]
fn drive_cards_scroll_without_changing_the_workspace() {
    let temp = TestDir::new("drive-cards");
    let mut app = Lens::new(temp.0.clone(), true);
    let mut step = driver();
    step(&mut app, None, "");
    let generation = app.tree_gen;
    let mut theme = style(Theme::light());
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut surface = Offscreen::new(760., 580., 1.).unwrap();
    add_sample_drives(&mut app);
    dpi(&mut app, 760, 580, 1., "drive-scroll");
    dpi_dark(&mut app, 1400, 880, 1., "drives-dark");
    click_at(&mut ctx, &mut surface, &mut app, (168., 36.));
    assert_eq!(app.tree_gen, generation);
    ctx.input.pointer = Some((270., 36.));
    ctx.input.scroll = 2000.;
    ctx.frame(&mut surface, &mut app);
    ctx.frame(&mut surface, &mut app);
    assert_eq!(app.tree_gen, generation);
    click_at(&mut ctx, &mut surface, &mut app, (650., 36.));
    step(&mut app, None, "");
    assert_eq!(app.scope, r"H:\");
    assert!(app.tab == Tab::Tree && app.tree_gen == generation + 1);

    // 重新创建工作区时末尾的当前盘应可见，再横向滚回首盘用键盘切换。
    add_sample_drives(&mut app);
    let mut ctx = Context::new(theme);
    ctx.frame(&mut surface, &mut app);
    ctx.frame(&mut surface, &mut app);
    click_at(&mut ctx, &mut surface, &mut app, (650., 36.));
    assert_eq!(app.tree_gen, generation + 1);
    ctx.input.pointer = Some((270., 36.));
    ctx.input.scroll_x = -2000.;
    ctx.frame(&mut surface, &mut app);
    ctx.frame(&mut surface, &mut app);
    click_at(&mut ctx, &mut surface, &mut app, (168., 36.));
    step(&mut app, None, "");
    assert_eq!(app.scope, r"C:\");
    add_sample_drives(&mut app);
    click_at(&mut ctx, &mut surface, &mut app, (168., 36.));
    ctx.input.push_key(Key::Tab);
    ctx.frame(&mut surface, &mut app);
    ctx.input.push_key(Key::Enter);
    ctx.frame(&mut surface, &mut app);
    assert_eq!(app.scope, r"D:\");
}

#[test]
fn recycle_without_snapshot_confirms_before_permanent_deletion() {
    use dir_lens::recycle::State;
    let temp = TestDir::new("recycle-ui");
    let mut app = Lens::new(temp.0.clone(), true);
    let mut step = driver();
    step(&mut app, None, "");
    app.navigate(Tab::Recycle);
    step(&mut app, None, "");
    assert!(app.snap.is_none() && app.recycle.entries.is_empty());
    let mut ctx = Context::new(style(Theme::light()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    click_at(&mut ctx, &mut surface, &mut app, (1340., 28.));
    step(&mut app, None, "");
    assert_eq!(app.recycle.entries.len(), 3, "{}", app.notice);
    assert!(app.recycle.entries.iter().all(|e| e.state == State::Stored));
    dpi(&mut app, 1400, 880, 1., "recycle");
    dpi_dark(&mut app, 760, 580, 1., "recycle-small");
    click_at(&mut ctx, &mut surface, &mut app, (1335., 87.));
    assert!(matches!(&app.admin.confirm, Some(admin::Confirm::Purge(keys)) if keys.len() == 3));
    ctx.input.push_key(Key::Escape);
    ctx.frame(&mut surface, &mut app);
    assert!(app.admin.confirm.is_none());
    // 恢复整批仍能取回全部文件，取消清空后没有后台删除。
    let mut ctx = Context::new(style(Theme::light()));
    click_at(&mut ctx, &mut surface, &mut app, (1320., 219.));
    step(&mut app, None, "");
    assert!(app.recycle.entries.iter().all(|e| e.state == State::Restored && e.original.is_file()));
}

#[test]
fn virtual_memory_guidance_refreshes_without_snapshot() {
    use dir_lens::diagnostics::{PageFile, Policy, Pressure, SystemDrive};

    let temp = TestDir::new("memory");
    let mut app = Lens::new(temp.0.clone(), true);
    let mut step = driver();
    step(&mut app, None, "");
    app.provider = None;
    assert!(app.snap.is_none());
    let generation = app.tree_gen;
    app.navigate(Tab::Diagnostics);
    step(&mut app, None, "");
    let report = app.memory.as_ref().unwrap().as_ref().unwrap();
    assert!(report.physical > 0 && report.commit_limit > 0);
    for file in &report.files {
        assert!(!file.path.is_empty() && file.used <= file.allocated && file.used <= file.peak);
    }
    dpi(&mut app, 1400, 880, 1., "memory");
    // 用合成读数验证告急时的处理步骤，不改本机分页配置。
    let report = app.memory.as_mut().unwrap().as_mut().unwrap();
    let free = Some(35 << 20);
    let allocated = 13 << 30;
    report.files = vec![PageFile {
        path: r"C:\pagefile.sys".into(),
        allocated,
        used: 3 << 30,
        peak: 11 << 30,
        drive_free: free,
    }];
    report.system = Some(SystemDrive {
        root: r"C:\".into(),
        free,
        allocated,
        policy: Policy::Automatic,
        alternative: Some((r"E:\".into(), 170 << 30)),
    });
    report.physical = 32 << 30;
    report.committed = 35 << 30;
    report.commit_peak = 39 << 30;
    report.commit_limit = 45 << 30;
    assert_eq!(report.system.as_ref().unwrap().pressure(), Pressure::Critical);
    dpi(&mut app, 1200, 880, 1., "memory-critical");
    app.prefs.unit = dir_lens::settings::Unit::B;
    dpi_dark(&mut app, 760, 580, 1., "memory-small");
    app.navigate(Tab::Diagnostics);
    assert!(app.pending && app.memory.is_none());
    step(&mut app, None, "");
    assert!(matches!(app.memory, Some(Ok(_))));
    assert!(app.tab == Tab::Diagnostics && app.tree_gen == generation);
}

#[test]
fn cleanup_refresh_runs_once_per_volume_and_stops_on_cancel() {
    let temp = TestDir::new("cleanup-refresh");
    let mut app = Lens::new(temp.0.clone(), true);
    let (_, requests, _) = app.start.take().unwrap();
    app.tab = Tab::Cleanup;
    app.cleanup_mode = dir_lens::db::CleanupMode::Wechat;
    add_sample_drives(&mut app);
    let mut c = app.drives[0].clone();
    c.scope = r"C:\".into();
    c.volume_id = "system".into();
    app.drives.insert(0, c);
    app.drives[3].volume_id = app.drives[1].volume_id.clone();
    app.drives[4].volume_id.clear();
    let drives = app.drives[..5].to_vec();
    for cancel in [false, true] {
        app.pending = false;
        app.cleanup_refresh = Some(Default::default());
        app.receive(Event::Drives(drives.clone()));
        for (scope, state) in [(r"D:\", "failed"), (r"E:\", if cancel { "cancelled" } else { "complete" }), (r"C:\", "complete")] {
            assert!(matches!(requests.try_recv(), Ok(Work::Start(Task::CleanupInventory, s)) if s == scope));
            let mut job = Job {
                id: 1, kind: "inventory", state: "running", scope: Some(scope.into()),
                started: 0, finished: None, snapshot_id: None, downloaded: 0,
                listed_total: None, first_batch_ms: None, error: None,
            };
            app.receive(Event::Progress(job.clone()));
            job.finished = Some(1);
            job.state = state;
            app.receive(Event::Progress(job));
            if state == "cancelled" { break; }
        }
        assert!(app.cleanup_refresh.is_none());
        if !cancel {
            assert!(matches!(requests.try_recv(), Ok(Work::FinishCleanup(dir_lens::db::CleanupMode::Wechat))));
        }
        assert!(requests.try_recv().is_err());
    }
}

#[test]
fn mixed_pages_annotation_and_cancel() {
    use dir_lens::db;
    let temp = TestDir::new("desktop-fixture");
    let snapshots = |folder: &str| {
        let conn = db::open_readonly(&temp.0.join(folder)).unwrap();
        db::all_snapshots(&conn).unwrap()
    };
    let home = temp.0.clone();
    let mut app = Lens::new(home, true);
    let mut step = driver();
    step(&mut app, None, "");
    app.tree.filter.sort = Sort::Name;
    app.navigate(Tab::Cleanup);
    assert!(app.pending && app.pending_label == "正在匹配清理规则…");
    step(&mut app, None, "");
    assert!(app.analysis.cleanup.is_none() && app.notice.is_empty());
    assert!(!temp.0.join("cleanup-cache/inventory.sqlite3").exists());
    dpi(&mut app, 1400, 880, 1., "cleanup-first-run");
    let mut ctx = Context::new(style(Theme::light()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    click_at(&mut ctx, &mut surface, &mut app, (784., 526.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Cleanup && app.analysis.cleanup.is_some(), "{}", app.notice);
    app.receive(Event::Cleanup(Err(Error::new("read_error", "无法读取快照"))));
    assert!(app.analysis.cleanup.is_some() && app.analysis.cleanup_error.is_none());
    app.navigate(Tab::Tree);
    assert!(app.snap.is_none() && app.history.snapshots.is_empty());
    assert!(snapshots("analysis").is_empty());
    assert_eq!(snapshots("cleanup-cache").len(), 1);
    let cache = temp.0.join("cleanup-cache");
    assert!(!cache.read_dir().unwrap().flatten().any(|f| f.file_name().to_string_lossy().starts_with("snapshot-")));
    assert_eq!(snapshots("cleanup-cache")[0].source, "cleanup-hits-v1");
    app.task(Task::Inventory);
    step(&mut app, None, "");
    assert_eq!(
        app.snap.as_ref().map(|s| s.count),
        Some(100_000),
        "{}",
        app.notice
    );
    let id = app.snap.as_ref().unwrap().id;
    let find = |app: &Lens, name: &str| {
        app.tree
            .rows
            .iter()
            .position(|r| r.entry().is_some_and(|e| e.name == name))
            .expect("缺少测试行")
    };
    assert!(app.tree.filter.files);
    assert!(app.tree.rows[find(&app, "b.bin")].entry().unwrap().id.is_none());
    let initial_files = app.tree.stats().files;
    assert_eq!(app.tree.stats().deepest, 0);
    ctx.frame(&mut surface, &mut app);
    ctx.input.pointer = Some(workspace_point(110., 99.));
    assert_eq!(
        ctx.frame(&mut surface, &mut app).cursor,
        cpui::CursorIcon::Pointer
    );
    let first_id = app.tree.rows[0].entry().unwrap().id.unwrap();
    step(&mut app, Some(Key::Home), "");
    step(&mut app, Some(Key::Right), "");
    assert!(app.tree.open(0));
    assert_eq!(app.tree.stats().deepest, 1);
    assert!(app.tree.stats().files > initial_files);
    assert!(app.tree.cache.contains_key(&first_id));
    assert!(app.tree.rows.iter().any(|r| {
        r.entry().is_some_and(|e| e.parent == Some(first_id) && e.name == "b.bin")
    }));
    step(&mut app, Some(Key::Left), "");
    assert!(!app.tree.open(0));
    assert_eq!(app.tree.stats().files, initial_files);
    // 命中本地子节点缓存时同步秒开，不挂起 expanding 或全局 pending。
    app.activate();
    assert!(app.expanding.is_empty() && !app.pending && app.tree.open(0));
    assert_eq!(app.tree.stats().deepest, 1);
    step(&mut app, None, "mixed");
    app.tree.selected = 101;
    step(&mut app, Some(Key::Enter), "");
    app.tree.selected = find(&app, "子目录 128");
    app.selected(true);
    step(&mut app, None, "directory");
    let node = app.tree.entry().unwrap().id.unwrap();
    let d = app
        .inspection
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap()
        .detail
        .as_ref()
        .unwrap();
    let rev = d.annotation.as_ref().map_or(0, |a| a.revision);
    app.send(Work::Save(
        node,
        rev,
        Annotation {
            note: "第二页 · 复核".into(),
            owner: "测试".into(),
            purpose: Some(Purpose::Cache),
            ignored: false,
        },
    ));
    step(&mut app, None, "");
    assert_eq!(app.tree.entry().unwrap().id, Some(node));
    assert_eq!(
        app.inspection
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .detail
            .as_ref()
            .unwrap()
            .annotation
            .as_ref()
            .unwrap()
            .annotation
            .note,
        "第二页 · 复核"
    );
    step(&mut app, Some(Key::Left), "");
    step(&mut app, Some(Key::Left), "");
    app.tree.selected = app
        .tree
        .rows
        .iter()
        .position(|r| matches!(r.item, Item::More(Load::Directories(_), _)))
        .unwrap();
    step(&mut app, Some(Key::Enter), "");
    assert_eq!(app.tree.entry().unwrap().name, "合成测试目录 000100");
    // 开启本地直属文件开关后，应直接从本地 SQLite 快照加载文件及翻页（0 实时 Everything IPC）。
    app.load(Load::Root);
    step(&mut app, None, "");
    assert!(app.tree.rows.iter().any(|r| r.entry().is_some_and(|e| e.id.is_none() && e.name == "b.bin")));
    app.tree.selected = find(&app, "合成测试目录 000002");
    step(&mut app, Some(Key::Right), "");
    let file = app.tree.selected + 1;
    assert!(app.tree.rows[file].entry().unwrap().id.is_none());
    ctx.input.pointer = Some(workspace_point(110., 99. + file as f32 * app.browse.height()));
    assert_ne!(
        ctx.frame(&mut surface, &mut app).cursor,
        cpui::CursorIcon::Pointer
    );
    app.tree.selected = app
        .tree
        .rows
        .iter()
        .position(|r| matches!(r.item, Item::More(Load::Files(_, 100), _)))
        .unwrap();
    step(&mut app, Some(Key::Enter), "");
    assert_eq!(
        app.tree.rows[find(&app, "历史记录 104.log")]
            .entry()
            .unwrap()
            .bytes
            .as_deref(),
        Some("107520")
    );
    // 截止时刻包含第 3 个目录。两个 a.txt 和子目录内第一份日志也应跨层命中。
    app.tree.filter.age = Some((180, 1_735_689_720_000));
    app.load(Load::Root);
    step(&mut app, None, "aged");
    let entries: Vec<_> = app.tree.rows.iter().filter_map(|r| r.entry()).collect();
    assert_eq!(entries.iter().filter(|e| e.id.is_some()).count(), 3);
    assert_eq!(entries.iter().filter(|e| e.id.is_none()).count(), 3);
    assert!(entries.iter().all(|e| e.modified.is_some_and(|t| t <= 1_735_689_720_000)));
    app.tree.filter.age = Some((365, 1_735_689_600_000 + 100 * 3_600_000));
    app.tree.filter.sort = Sort::Oldest;
    app.tree.filter.query = "历史记录".into();
    app.load(Load::Root);
    step(&mut app, None, "");
    assert!(matches!(app.tree.rows.last().unwrap().item, Item::More(Load::Files(None, 100), _)));
    app.tree.selected = 100;
    app.activate();
    step(&mut app, None, "");
    assert_eq!(app.tree.rows.len(), 101);
    assert_eq!(app.tree.rows[100].entry().unwrap().name, "历史记录 100.log");
    app.reset();
    app.tree.filter.sort = app.prefs.default_sort.clone();
    app.tree.filter.files = false;
    app.load(Load::Root);
    step(&mut app, None, "");
    assert!(app.tree.rows.iter().filter_map(|r| r.entry()).all(|e| e.id.is_some()));
    app.task(Task::Inventory);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.job.is_none() {
        app.receive(
            app.rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
        );
    }
    app.open_settings(Section::General);
    app.tx
        .send(Work::Cancel(app.job.as_ref().unwrap().id))
        .unwrap();
    step(&mut app, None, "");
    assert_eq!(app.snap.as_ref().unwrap().id, id);
    assert!(app.notice.contains("已取消"), "{}", app.notice);
    assert!(app.admin.section == Some(Section::General));
    let generation = app.tree_gen;
    dpi(&mut app, 1400, 880, 1., "settings");
    dpi(&mut app, 760, 580, 1., "settings_compact");
    dpi_dark(&mut app, 1400, 880, 1., "dark_settings");
    assert!(app.admin.section.is_some());
    app.admin.form.default_sort = Sort::Name;
    app.admin.form.cleanup_icon_size = dir_lens::settings::CleanupIconSize::Small;
    app.admin.form.snapshots_per_drive = 2;
    assert!(app.settings_dirty());
    app.save_preferences();
    step(&mut app, None, "");
    assert!(!app.settings_dirty());
    assert_eq!(app.tree_gen, generation, "保存偏好不应重新加载驱动器");
    assert_eq!(app.prefs.cleanup_icon_size, dir_lens::settings::CleanupIconSize::Small);
    app.admin.form.show_files = false;
    app.save_preferences();
    step(&mut app, None, "");
    assert!(!app.tree.filter.files);
    assert!(app.tree.rows.iter().filter_map(|r| r.entry()).all(|e| e.id.is_some()));
    app.send(Work::Preferences(None));
    step(&mut app, None, "");
    assert!(!app.prefs.show_files);
    assert_eq!(app.prefs.snapshots_per_drive, 2);
    app.admin.section = None;
    app.task(Task::Rollup);
    step(&mut app, None, "");
    assert!(!app.tree.filter.files);
    let before = app.snap.clone().unwrap();
    app.tree.selected = find(&app, "合成测试目录 000000");
    app.activate();
    step(&mut app, None, "");
    app.task(Task::DirectoryUpdate(first_id));
    step(&mut app, None, "updated_branch");
    let updated = app.snap.as_ref().unwrap();
    assert_eq!(updated.revision, before.revision + 1, "{}", app.notice);
    assert_eq!(
        (updated.id, updated.started, updated.finished),
        (id, before.started, before.finished)
    );
    assert_eq!(app.tree.entry().unwrap().id, Some(first_id));
    assert!(app.tree.open(app.tree.selected));
    assert_eq!(app.history.list.update_count(id), 1);
    assert!(app.history.updated_at(id, r"C:\合成测试目录 000000\子目录 000").is_some());
    assert!(app.history.updated_at(id, r"C:\合成测试目录 0000001").is_none());
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    dpi(&mut app, 760, 580, 1.25, "space-dense");
    assert!(
        app.tab == Tab::Space && app.space.map.as_ref().is_some_and(|p| !p.rows.is_empty()),
        "{}",
        app.notice
    );
    // 分布图不列 0 B 目录，仍可直接切回本层完整列表。
    click_at(&mut ctx, &mut surface, &mut app, workspace_point(272., 75.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree && app.tree.filter.root.is_none());
    assert!(app.tree.rows.iter().filter_map(|r| r.entry()).any(|e| e.bytes.as_deref() == Some("0")));
    app.navigate(Tab::Space);
    assert!(!app.pending);
    for mode in [SpaceMode::Large, SpaceMode::Locations] {
        app.space.mode = mode;
        app.space_request(false);
        step(&mut app, None, "");
        assert!(app.notice.is_empty(), "{}", app.notice);
    }
    assert_eq!(app.space.large.as_ref().map(Vec::len), Some(111));
    assert!(app.space.insights.is_some() && app.analysis.software.is_none());
    app.space.mode = SpaceMode::Duplicates;
    app.space_request(false);
    assert!(!app.pending && app.space.duplicates.report.is_none());
    app.space_request(true);
    step(&mut app, None, "");
    assert!(app.notice.contains("合成快照不读取本机文件"));
    assert!(app.space.duplicates.progress.is_none());
    app.notice.clear();
    app.receive(Event::Duplicates(Some(Default::default())));
    dpi(&mut app, 1400, 880, 1., "duplicates-empty");
    assert!(app.space.duplicates.report.as_ref().unwrap().groups.is_empty());
    app.receive(Event::Duplicates(Some(dir_lens::db::duplicates::Report {
        groups: vec![dir_lens::db::duplicates::Group {
            bytes: 12345678,
            paths: vec![r"C:\资料\设计素材\产品宣传册.pdf".into(), r"C:\旧版备份\宣传册副本.pdf".into()],
        }],
        skipped: 2, checked: 6, extra_bytes: 12345678, cache_hits: 4,
        bytes_read: 2 * 12345678, cache_failed: false,
    })));
    dpi(&mut app, 1400, 880, 1., "duplicates");
    dpi(&mut app, 760, 580, 1., "duplicates-small");
    let report = app.space.duplicates.report.as_mut().unwrap();
    report.groups.push(dir_lens::db::duplicates::Group {
        bytes: 2097152,
        paths: vec![r"C:\素材\照片.png".into(), r"C:\旧版备份\照片.png".into()],
    });
    report.extra_bytes += 2097152;
    dpi_dark(&mut app, 760, 580, 1., "duplicates-multiple");
    app.space.mode = SpaceMode::Large;
    dpi(&mut app, 1400, 880, 1., "large");
    dpi_dark(&mut app, 760, 580, 1., "large-small");
    dpi(&mut app, 760, 580, 1., "large-compact");
    // 缓存之前有 111 个行号，替换数据后只应展示新行，窄窗口仍需保留定位操作。
    app.receive(Event::Large(vec![LargeFileItem {
        path: r"C:\很长的项目名称\素材归档\二〇二四年第一季度多媒体素材和设计源文件打包备份.zip".into(),
        bytes: "123456789000".into(),
        attributes: Some(dir_lens::inspect::ATTR_RECALL_ON_OPEN | dir_lens::inspect::ATTR_REPARSE_POINT),
        modified: Some(1_700_000_000_000),
    }]));
    dpi(&mut app, 760, 580, 1., "large-long");
    app.navigate(Tab::Software);
    step(&mut app, None, "");
    assert!(app.analysis.software.is_some());
    app.navigate(Tab::Cleanup);
    step(&mut app, None, "");
    let before = app.analysis.cleanup.as_ref().unwrap().volumes[0].id;
    let tree = (app.tree_gen, app.snap.clone(), app.history.snapshots.clone());
    let history = snapshots("analysis");
    click_at(&mut ctx, &mut surface, &mut app, (1350., 38.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Cleanup);
    assert_ne!(app.analysis.cleanup.as_ref().unwrap().volumes[0].id, before);
    assert_eq!((app.tree_gen, app.snap.clone(), app.history.snapshots.clone()), tree);
    assert_eq!(snapshots("analysis"), history);
    assert_eq!(snapshots("cleanup-cache"), app.analysis.cleanup.as_ref().unwrap().volumes);
    app.navigate(Tab::Tree);
    app.task(Task::Inventory);
    step(&mut app, None, "");
    app.task(Task::Rollup);
    step(&mut app, None, "");
    app.navigate(Tab::History);
    step(&mut app, None, "");
    assert!(
        app.tab == Tab::History && app.history.result.is_some(),
        "{}",
        app.notice
    );
    assert_eq!(app.history.snapshots.len(), 2);
    app.history.manage = true;
    app.history.list.expanded_updates = Some(id);
    step(&mut app, None, "snapshots");
    app.history.manage = false;
    let r = app.history.result.as_ref().unwrap();
    assert!(r.directory_growth.is_empty() && r.directory_decline.is_empty());
    app.open_settings(Section::General);
    app.admin.form = AppSettings::default();
    assert!(app.settings_dirty());
    app.save_preferences();
    step(&mut app, None, "");
}

#[test]
#[ignore = "需要运行中的 Everything、已索引的 Windows 目录和独立空目录"]
fn real_inventory_and_analysis() {
    use dir_lens::db;
    let home = PathBuf::from(std::env::var_os("DIR_LENS_REAL_DIR").unwrap());
    assert!(home.is_absolute() && home.read_dir().unwrap().next().is_none());
    let config = home.join("default");
    let target = home.join("迁移验收");
    std::fs::create_dir(&target).unwrap();
    let mut app = Lens::new(config.clone(), false);
    let mut step = driver();
    step(&mut app, None, "");
    assert!(app.ready());
    app.task(Task::Inventory);
    step(&mut app, None, "");
    assert!(app.current(), "{}", app.notice);
    app.tree.selected = app
        .tree
        .rows
        .iter()
        .position(|r| {
            r.entry()
                .is_some_and(|e| e.path.eq_ignore_ascii_case(r"C:\Windows"))
        })
        .expect("未在首屏目录页找到 Windows");
    step(&mut app, Some(Key::Right), "");
    let dir = app.inspection.as_ref().unwrap().as_ref().unwrap();
    assert!(dir.detail.is_some() && dir.runtime.is_none());
    let parent = app.tree.entry().unwrap().id;
    let child_idx = app
        .tree
        .rows
        .iter()
        .enumerate()
        .find(|(_, r)| {
            r.depth == 1
                && r.entry()
                    .is_some_and(|e| e.parent == parent && e.id.is_some())
        })
        .expect("缺少子目录")
        .0;
    app.tree.selected = child_idx;
    app.selected(true);
    step(&mut app, None, "");
    let child = app.inspection.as_ref().unwrap().as_ref().unwrap();
    assert!(child.detail.is_some() && child.runtime.is_none());
    app.inspect_selection(true);
    step(&mut app, None, "");
    let child = app.inspection.as_ref().unwrap().as_ref().unwrap();
    assert!(
        child
            .runtime
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .attributes
            .raw
            .is_some()
    );
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    assert!(app.space.map.as_ref().is_some_and(|p| !p.rows.is_empty()));
    for mode in [SpaceMode::Large, SpaceMode::Locations] {
        app.space.mode = mode;
        app.space_request(false);
        step(&mut app, None, "");
        assert!(app.notice.is_empty(), "分析分区 {mode:?} 读取失败");
    }
    assert!(app.space.large.is_some());
    assert_eq!(
        app.space.insights.as_ref().unwrap().snapshot_id,
        app.snap.as_ref().unwrap().id
    );
    app.task(Task::Inventory);
    step(&mut app, None, "");
    app.navigate(Tab::History);
    step(&mut app, None, "");
    assert_eq!(app.history.snapshots.len(), 2);
    app.history.manage = true;
    step(&mut app, None, "snapshots");
    app.history.manage = false;
    assert!(app.history.result.is_some(), "真实快照对比失败");
    app.navigate(Tab::Tree);
    step(&mut app, None, "");
    app.send(Work::Purposes);
    step(&mut app, None, "");
    assert!(app.analysis.purposes.is_some() && !app.tree.rows.is_empty());
    app.open_development(String::new());
    step(&mut app, None, "");
    assert!(app.tree.filter.mode == dir_lens::db::Mode::Development);
    app.space.mode = SpaceMode::Projects;
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    assert!(app.space.projects.is_some());
    app.navigate(Tab::Software);
    step(&mut app, None, "");
    assert!(app.analysis.software.as_ref().is_some_and(|c| !c.summary.group_bytes.is_empty()));
    app.analysis.software_mode = catalog::Mode::Changes;
    app.load_changes();
    step(&mut app, None, "");
    assert!(app.analysis.report.is_some(), "登记变化查询失败");
    let id = app.snap.as_ref().unwrap().id;
    app.locate(r"C:\Windows".into());
    step(&mut app, None, "");
    let node = app.tree.entry().unwrap().id.unwrap();
    app.editor = Some(Editor::Note(
        node,
        0,
        Annotation {
            note: "中文迁移验收".into(),
            owner: String::new(),
            purpose: None,
            ignored: false,
        },
    ));
    app.keep_draft();
    app.task(Task::Inventory);
    assert!(app.job.is_none() && app.admin.section == Some(Section::Maintenance));
    app.admin.section = None;
    app.locate(r"C:\Windows".into());
    step(&mut app, None, "");
    let Some(Editor::Note(_, rev, note)) = app.editor.take() else {
        panic!("未恢复标注草稿")
    };
    app.send(Work::Save(node, rev, note));
    step(&mut app, None, "");
    assert!(
        app.drafts.is_empty() && app.notice.contains("保存"),
        "{}",
        app.notice
    );
    drop(app);
    let open = || worker::prepare(config.clone(), false, std::sync::Arc::new(|_| {})).unwrap();
    let svc = open();
    let rule = svc.preferences.save_rule(sample_rule()).unwrap();
    svc.preferences
        .save_settings(AppSettings {
            snapshots_per_drive: 5,
            ..Default::default()
        })
        .unwrap();
    let to = svc.propose_data_dir(target.clone()).unwrap().target_path;
    assert!(
        svc.schedule_data_dir_migration(Some(config.to_string_lossy().into_owned()), true)
            .is_err()
    );
    admin::handle(&svc, admin::Request::Schedule(Some(to.clone()))).unwrap();
    admin::handle(&svc, admin::Request::Cancel).unwrap();
    assert!(svc.data_status().pending_data_dir.is_none());
    let to = svc.propose_data_dir(target).unwrap().target_path;
    admin::handle(&svc, admin::Request::Schedule(Some(to.clone()))).unwrap();
    drop(svc);
    for restored in [false, true] {
        let svc = open();
        let d = svc.data_status();
        assert!(
            d.migration_error.is_none() && d.pending_data_dir.is_none(),
            "数据迁移未完成"
        );
        assert_eq!(d.is_default_data_dir, restored);
        if !restored {
            assert!(d.path.eq_ignore_ascii_case(&to));
        }
        assert_eq!(svc.preferences.settings().unwrap().snapshots_per_drive, 5);
        assert_eq!(svc.preferences.custom_rules().unwrap()[0].id, rule.id);
        let snapshots = svc.snapshots(r"C:\".into()).unwrap();
        assert_eq!(snapshots.len(), 2);
        assert!(snapshots.iter().any(|s| s.current && s.id == id));
        svc.db
            .read(move |c| dir_lens::db::find_directory(c, id, r"C:\Windows"))
            .unwrap();
        let note = svc
            .db
            .read(move |c| Ok(db::node(c, id, node)?.saved))
            .unwrap()
            .unwrap();
        assert_eq!(note.annotation.note, "中文迁移验收");
        assert_eq!(
            svc.db
                .read(|c| Ok(c.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))?))
                .unwrap(),
            "ok"
        );
        if !restored {
            let dest = home.join("导入副本");
            assert!(dir_lens::storage::import_original(&config, &dest).is_err());
            drop(svc);
            dir_lens::storage::import_original(&config, &dest).unwrap();
            assert!(dir_lens::storage::import_original(&config, &dest).is_err());
            let imported =
                worker::prepare(dest.clone(), false, std::sync::Arc::new(|_| {})).unwrap();
            assert!(imported.data_status().is_default_data_dir);
            assert_eq!(imported.snapshots("C:\\".into()).unwrap().len(), 2);
            assert_eq!(imported.preferences.custom_rules().unwrap()[0].id, rule.id);
            assert_eq!(
                imported
                    .db
                    .read(move |c| Ok(db::node(c, id, node)?.saved))
                    .unwrap()
                    .unwrap()
                    .annotation
                    .note,
                "中文迁移验收"
            );
            let svc = open();
            admin::handle(&svc, admin::Request::DefaultFolder).unwrap();
            admin::handle(&svc, admin::Request::Schedule(None)).unwrap();
            continue;
        }
        if restored {
            let current = snapshots.iter().find(|s| s.current).unwrap();
            let old = snapshots.iter().find(|s| !s.current).unwrap();
            assert!(
                admin::handle(&svc, admin::Request::Remove(current.id, current.revision)).is_err()
            );
            assert!(admin::handle(&svc, admin::Request::Remove(old.id, old.revision + 1)).is_err());
            admin::handle(&svc, admin::Request::Remove(old.id, old.revision)).unwrap();
            assert_eq!(svc.snapshots("C:\\".into()).unwrap().len(), 1);
            admin::handle(&svc, admin::Request::Clear).unwrap();
            assert!(svc.snapshots("C:\\".into()).unwrap().is_empty());
            assert_eq!(svc.preferences.custom_rules().unwrap()[0].id, rule.id);
            assert_eq!(
                svc.db
                    .read(|c| Ok(c
                        .query_row("SELECT count(*) FROM annotation", [], |row| row
                            .get::<_, u32>(0))?))
                    .unwrap(),
                1
            );
        }
    }
}

#[test]
fn maintenance_manages_offline_volumes_without_switching_workspace() {
    use dir_lens::db;
    let temp = TestDir::new("maintenance");
    let svc = worker::prepare(temp.0.clone(), true, std::sync::Arc::new(|_| {})).unwrap();
    let mut drive = svc.drives().remove(0);
    let volume = drive.volume_id.clone();
    svc.cleanup_db().unwrap().write_task(move |conn| {
        for (scope, id) in [(r"C:\", volume.as_str()), (r"D:\", "11223344:data"), (r"Z:\", "12345678:offline")] {
            conn.execute(
                "INSERT INTO snapshot(scope,started,finished,source,state,current,volume_id,files_complete,size_indexed,attributes_indexed)
                 VALUES(?1,unixepoch()*1000,unixepoch()*1000,'cleanup-hits-v1','complete',1,?2,1,1,1)",
                rusqlite::params![scope, id],
            )?;
        }
        Ok(())
    }).unwrap();
    svc.recycle(dir_lens::recycle::Action::Simulate).unwrap();
    assert_eq!(svc.recycle_usage().unwrap(), (3, 74752));
    let old = svc
        .db
        .call(move |conn| {
            let mut capture = |scope, drive: &DriveInfo| {
                let id = db::begin(conn, scope, "fixture", true, false, Some(drive))?;
                db::finish(conn, id, "complete")
            };
            capture(r"C:\", &drive)?;
            drive.volume_id = "12345678:offline".into();
            let old = capture(r"Z:\", &drive)?;
            capture(r"Z:\", &drive)?;
            drive.volume_id = "87654321:replacement".into();
            capture(r"Z:\", &drive)?;
            Ok(old)
        })
        .unwrap();
    drop(svc);

    let mut app = Lens::new(temp.0.clone(), true);
    let mut step = driver();
    step(&mut app, None, "");
    let generation = app.tree_gen;
    app.open_settings(Section::Maintenance);
    let offline = (old.scope.clone(), old.volume_id.clone());
    step(&mut app, None, "maintenance");
    let volumes = &app.admin.overview.as_ref().unwrap().volumes;
    assert_eq!(volumes.len(), 3);
    let rows = &volumes[&offline].all;
    assert!(rows.len() == 2 && rows[0].current && rows[1].id == old.id);
    let data = app.admin.overview.as_mut().unwrap();
    let list = data.volumes.get_mut(&offline).unwrap();
    list.all[0].count = 123_456;
    list.updates.push(db::DirectoryUpdate {
        snapshot: list.all[0].id,
        path: r"Z:\项目".into(),
        updated: list.all[0].started as i64,
        before: Some(1024),
        after: Some(2048),
    });
    let mut ctx = Context::new(style(Theme::light()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut surface, &mut app);
    }
    let buttons = |ctx: &Context, label: &str| {
        ctx.accessibility().nodes.iter()
            .filter(|(_, node)| node.label() == Some(label))
            .filter_map(|(_, node)| node.bounds())
            .map(|b| (((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
            .collect::<Vec<_>>()
    };
    let (_, y) = buttons(&ctx, "收起分析快照")[0];
    click_at(&mut ctx, &mut surface, &mut app, (700., y));
    assert_eq!(buttons(&ctx, "展开分析快照").len(), 1);
    click_at(&mut ctx, &mut surface, &mut app, (700., y));
    assert_eq!(buttons(&ctx, "移除").len(), 1);
    let (_, y) = buttons(&ctx, r"展开Z:\ · 12345678 · 未挂载")[0];
    click_at(&mut ctx, &mut surface, &mut app, (700., y));
    assert_eq!(buttons(&ctx, r"展开Z:\ · 87654321 · 未挂载").len(), 1);
    assert_eq!(buttons(&ctx, "局部更新 1 次").len(), 1);
    let remove = buttons(&ctx, "移除");
    assert_eq!(remove.len(), 3, "展开离线卷应保留 C 盘的快照");
    let clear = buttons(&ctx, "清除所有清理清单")[0];
    dpi(&mut app, 1400, 880, 1., "maintenance-open");
    dpi_dark(&mut app, 760, 580, 1., "maintenance-small");
    click_at(&mut ctx, &mut surface, &mut app, remove[1]);
    assert!(app.admin.confirm.is_none(), "当前快照不可移除");
    click_at(&mut ctx, &mut surface, &mut app, remove[2]);
    let Some(admin::Confirm::Remove(id, revision, drive)) = app.admin.confirm.take() else {
        panic!("历史快照应弹出移除确认框");
    };
    assert_eq!((id, revision), (old.id, old.revision));
    assert!(drive.contains("Z:") && drive.contains("12345678"));
    click_at(&mut ctx, &mut surface, &mut app, clear);
    assert!(matches!(app.admin.confirm.take(), Some(admin::Confirm::ClearCleanup)));
    app.send(Work::Admin(admin::Request::ClearCleanup));
    step(&mut app, None, "");
    let data = app.admin.overview.as_ref().unwrap();
    assert!(data.cleanup.as_ref().unwrap().is_empty());
    assert_eq!(data.volumes[&offline].all.len(), 2);
    app.send(Work::Admin(admin::Request::Remove(id, revision)));
    step(&mut app, None, "");
    assert!(app.admin.section == Some(Section::Maintenance));
    ctx.frame(&mut surface, &mut app);
    assert_eq!(buttons(&ctx, r"收起Z:\ · 12345678 · 未挂载").len(), 1);
    let volumes = &app.admin.overview.as_ref().unwrap().volumes;
    assert_eq!(volumes.len(), 3);
    assert!(
        volumes
            .values()
            .all(|list| list.all.len() == 1 && list.all[0].current)
    );
    assert_eq!(app.scope, r"C:\");
    assert_eq!(app.tree_gen, generation);
    assert_eq!(app.history.snapshots.len(), 1);
    app.send(Work::Admin(admin::Request::Clear));
    step(&mut app, None, "");
    let volumes = &app.admin.overview.as_ref().unwrap().volumes;
    assert_eq!(volumes.len(), 1);
    assert!(volumes.values().next().unwrap().all.is_empty());
}

#[test]
fn changes_count_parents_once_and_separate_unmatched_paths() {
    use dir_lens::{db, rules::Rules, software::Catalog};
    let temp = TestDir::new("desktop-changes");
    let home = temp.0.clone();
    let svc = worker::prepare(home.clone(), true, std::sync::Arc::new(|_| {})).unwrap();
    let rules =
        Rules::with_custom(std::sync::Arc::new(Catalog::default()), Vec::new(), true).unwrap();
    let gib = 1_i64 << 30;
    // 源文件增长包含在父目录内，新建素材只出现一次，两者都不应重复计入净增长。
    let entries = [
        ("设计素材", [56, 68]),
        (r"设计素材\源文件", [40, 50]),
        ("Windows.old", [43, 47]),
        ("项目代码", [18, 24]),
        ("离线视频", [44, 27]),
        ("虚拟机", [19, 22]),
        ("构建缓存", [11, 16]),
        ("应用数据", [14, 15]),
        ("下载", [12, 13]),
        ("文档", [9, 11]),
        ("日志", [6, 4]),
        ("归档", [3, 4]),
        ("新建素材", [0, 2]),
    ];
    for n in 0..2 {
        let mut drive = svc.drives().remove(0);
        drive.used_bytes = Some(([235, 253][n] * gib).to_string());
        let rows = entries
            .iter()
            .filter(|(_, size)| size[n] > 0)
            .map(|(path, size)| NativeRow {
                path: PathBuf::from(r"C:\").join(path),
                bytes: Some(size[n] * gib),
                attributes: None,
                modified: None,
            })
            .collect();
        let batch = db::prepare(r"C:\", rows, &rules, &[]).unwrap();
        svc.db
            .call(move |conn| {
                let id = db::begin(conn, r"C:\", "fixture", true, false, Some(&drive))?;
                db::insert(conn, id, batch)?;
                let mut files = Vec::new();
                for (dir, name, sizes) in [
                    ("设计素材", "素材包.zip", [12, 15]),
                    ("设计素材", "预览.bin", [4, 0]),
                    ("设计素材", "预览视频.mp4", [0, 3]),
                    ("源文件", "工程.psd", [40, 50]),
                    ("项目代码", "工程.psd", [18, 24]),
                ] {
                    if sizes[n] > 0 {
                        let parent = conn.query_row(
                            "SELECT id FROM directory WHERE snapshot=?1 AND name=?2",
                            rusqlite::params![id, dir],
                            |row| row.get(0),
                        )?;
                        files.push(db::StoredFile {
                            parent_id: Some(parent),
                            name: name.into(),
                            bytes: Some(sizes[n] * gib),
                            modified: None,
                            attrs: None,
                        });
                    }
                }
                if n == 0 {
                    files.push(db::StoredFile {
                        parent_id: None,
                        name: "pagefile.sys".into(),
                        bytes: Some(12 * gib),
                        modified: None,
                        attrs: None,
                    });
                }
                db::insert_files(conn, id, &files, true)?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
    }
    drop(svc);
    let mut app = Lens::new(home, true);
    let mut step = driver();
    step(&mut app, None, "");
    assert!(app.current(), "初始快照读取失败，{}", app.notice);
    app.tree.filter.sort = Sort::Largest;
    app.tree.filter.files = true;
    app.load(Load::Root);
    step(&mut app, None, "");
    let mut ctx = Context::new(style(Theme::light()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    // 两次都点击文件夹图标，不能误命中一旁的箭头或名称。
    for (pos, name) in [
        (workspace_point(53., 99.), "设计素材"),
        (workspace_point(77., 135.), "源文件"),
    ] {
        click_at(&mut ctx, &mut surface, &mut app, pos);
        step(&mut app, None, "");
        assert_eq!(app.tree.entry().unwrap().name, name);
        assert!(app.tree.open(app.tree.selected));
    }
    assert_eq!(app.tree.stats().deepest, 2);
    assert_eq!(app.tree.stats().files, 3);
    app.tree.selected = 0;
    app.selected(true);
    step(&mut app, None, "");
    add_sample_drives(&mut app);
    app.drives.truncate(4);
    dpi(&mut app, 1400, 880, 1., "tree-expanded");
    dpi_dark(&mut app, 1400, 880, 1., "tree-dark");
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "space");
    dpi_dark(&mut app, 1400, 880, 1., "dark_space");
    dpi(&mut app, 760, 580, 1., "space-small");
    assert_eq!(app.space.map.as_ref().map(|p| p.rows.len()), Some(12), "{}", app.notice);
    // 先从排行定位叶子目录，再从图中选回父目录，确保操作使用当前选中路径。
    click_at(&mut ctx, &mut surface, &mut app, (1042., browse::DRIVE_HEADER + 206.));
    click_at(&mut ctx, &mut surface, &mut app, (1325., 798.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree);
    assert_eq!(app.tree.entry().unwrap().path, r"C:\Windows.old");
    app.navigate(Tab::Space);
    assert!(!app.pending);
    click_at(&mut ctx, &mut surface, &mut app, (200., 250.));
    click_at(&mut ctx, &mut surface, &mut app, (1046., 798.));
    step(&mut app, None, "");
    let points = &app.space.trend.as_ref().unwrap().1;
    assert_eq!(points.last().unwrap().1, Some((68 * gib).to_string()));
    assert_eq!(points[points.len() - 2].1, Some((56 * gib).to_string()));
    click_at(&mut ctx, &mut surface, &mut app, (1131., 798.));
    step(&mut app, None, "");
    assert!(app.space.trend.is_none());
    assert_eq!(app.space.map.as_ref().unwrap().rows[0].path, r"C:\设计素材\源文件");
    click_at(&mut ctx, &mut surface, &mut app, workspace_point(56., 75.));
    step(&mut app, None, "");
    assert_eq!(app.space.map.as_ref().unwrap().rows.len(), 12);
    app.space.mode = SpaceMode::Locations;
    app.space_request(false);
    step(&mut app, None, "");
    let report = app.space.insights.as_ref().unwrap();
    let backup = &report.regret_tiers[1].items[0];
    assert_eq!(backup.path, r"C:\Windows.old");
    assert!(report.hotspots.iter().all(|card| card.node_id != backup.node_id));
    app.navigate(Tab::History);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "history");
    dpi_dark(&mut app, 1400, 880, 1., "dark_history");
    app.history.map = true;
    app.history.trend = true;
    step(&mut app, None, "changes");
    let result = app.history.result.as_ref().unwrap();
    assert_eq!(result.directory_net_bytes, Some((16 * gib).to_string()));
    assert_eq!(result.visible_once.len(), 1);
    assert_eq!(result.directory_decline.len(), 2);
    assert_eq!(
        result.directory_growth[0].delta_bytes,
        Some((12 * gib).to_string())
    );
    let roots = result.directory_growth.len();
    app.history.map = false;
    app.history.trend = false;
    ctx.frame(&mut surface, &mut app);
    click_at(&mut ctx, &mut surface, &mut app, workspace_point(52., 340.));
    step(&mut app, None, "history-detail");
    let rows = &app.history.rows;
    assert_eq!(rows.len(), roots + 4);
    assert_eq!(rows[0].change.name, r"C:\设计素材");
    assert_eq!(rows[1].change.name, "源文件");
    assert_eq!(rows[1].change.delta_bytes, Some((10 * gib).to_string()));
    assert_eq!(rows[2].change.state, "only_before");
    assert_eq!(rows[2].change.delta_bytes, None);
    assert!(rows.iter().any(|r| r.change.state == "only_after"));
    assert!(rows.iter().any(|r| {
        r.change.name == "素材包.zip" && r.change.delta_bytes == Some((3 * gib).to_string())
    }));

    click_at(&mut ctx, &mut surface, &mut app, workspace_point(125., 382.));
    step(&mut app, None, "");
    assert!(app.history.open(1));
    app.toggle_history(6);
    step(&mut app, None, "history-files");
    let rows = &app.history.rows;
    assert_eq!(rows[2].depth, 2);
    assert_eq!(rows[2].change.name, "工程.psd");
    assert_eq!(rows[2].change.delta_bytes, Some((10 * gib).to_string()));
    assert!(!rows[2].change.is_directory());
    assert_eq!(rows[7].change.name, rows[2].change.name);
    assert_ne!(rows[7].change.key, rows[2].change.key);

    app.toggle_history(0);
    assert_eq!(app.history.rows.len(), roots + 1);
    assert!(!app.history.open(0) && app.history.open(1));
    assert_eq!(app.history.rows[2].change.delta_bytes, Some((6 * gib).to_string()));

    // 汇总时分别核算，展示时文件和目录按变化量一起排序。
    let result = app.history.result.as_ref().unwrap();
    assert_eq!(result.volume_delta_bytes, Some((18 * gib).to_string()));
    assert_eq!(result.root_file_net_bytes, Some((-12 * gib).to_string()));
    assert_eq!(result.unexplained_bytes, Some((14 * gib).to_string()));
    click_at(&mut ctx, &mut surface, &mut app, workspace_point(135., 245.));
    assert_eq!(app.history.rows.len(), 3);
    assert_eq!(app.history.rows[1].change.name, r"C:\pagefile.sys");
    click_at(&mut ctx, &mut surface, &mut app, workspace_point(120., 382.));
    assert!(app.tab == Tab::Diagnostics);
    step(&mut app, None, "");
}

fn sample_rule() -> dir_lens::settings::CustomRule {
    let mut r = admin::blank();
    r.software_name = "示例开发工作区".into();
    r.pattern = r"C:\合成工程".into();
    r.software_category = SoftwareCategory::Development;
    r.purpose = Purpose::BuildOutput;
    r.junk_class = JunkClass::RebuildableCache;
    r.deletability = Deletability::ConditionalDelete;
    r.summary = "由本地构建工具生成的中间文件。".into();
    r.impact = "移除后需要重新构建。".into();
    r
}

#[test]
fn categories_rules_and_dpi() {
    use dir_lens::{db, rules::Rules, software::Catalog};
    let temp = TestDir::new("desktop-categories");
    let home = temp.0.clone();
    let svc = worker::prepare(home.clone(), true, std::sync::Arc::new(|_| {})).unwrap();
    let store = &svc.preferences;
    let saved = store.save_rule(sample_rule()).unwrap();
    let path = r"C:\合成工程\桌面客户端\构建产物";
    let info = svc.test_path_explanation(path, false).unwrap();
    assert_eq!(info.purpose, Purpose::BuildOutput);
    let json = store.export_rules().unwrap();
    admin::handle(&svc, admin::Request::Delete(saved.id.clone())).unwrap();
    admin::handle(&svc, admin::Request::Import(json, true)).unwrap();
    assert!(store.import_rules("[{}]", true).is_err());
    assert!(
        store
            .custom_rules()
            .unwrap()
            .iter()
            .any(|r| r.id == saved.id)
    );
    let apps = [
        "Visual Studio Code", "微信", "Google Chrome", "Microsoft Edge", "Docker Desktop", "Git",
        "视频工作室", "Ollama", "Codex", "Blender", "PowerShell", "中文输入法",
    ];
    let mut custom = store.custom_rules().unwrap();
    let data = [
        ("应用程序", Purpose::Program, 9_200_000_000_i64),
        ("本地文档", Purpose::UserData, 5_600_000_000),
        ("个人配置", Purpose::Configuration, 402_000_000),
    ];
    for (folder, purpose, _) in data {
        let mut rule = admin::blank();
        rule.id = format!("data-{}", custom.len());
        rule.pattern = format!(r"C:\工作区数据\{folder}");
        rule.software_name = saved.software_name.clone();
        rule.purpose = purpose;
        rule.summary = format!("工作区的{folder}。");
        rule.impact = "请先确认资料已备份。".into();
        custom.push(rule);
    }
    for (i, name) in apps.iter().enumerate() {
        let mut rule = admin::blank();
        rule.id = format!("fixture-{i}");
        rule.software_name = name.to_string();
        rule.pattern = format!(r"C:\示例应用\{name}");
        rule.purpose = Purpose::Cache;
        rule.software_category = SoftwareCategory::Utility;
        rule.summary = "应用在本地保存的预览和缩略图，用于加快下次加载。".into();
        rule.impact = "下次使用时可能需要重新生成预览。".into();
        rule.junk_class = JunkClass::RebuildableCache;
        rule.deletability = Deletability::Deletable;
        rule.risk_level = RiskLevel::Low;
        custom.push(rule);
    }
    let rules = Rules::with_custom(
        std::sync::Arc::new(Catalog::default()),
        custom,
        true,
    )
    .unwrap();
    let drive = svc.drives().remove(0);
    let entries = [
        "桌面客户端",
        "桌面客户端-旧版",
        "调试工具",
        "页面编辑器",
        "内容管理",
        "设计系统",
        "日志中心",
        "应用网关",
        "项目文档",
        "资源打包",
        "缓存服务",
        "多语言模块",
        "图形组件",
        "桌面更新",
        "离线索引",
        "采集工具",
        "数据看板",
        "渲染引擎",
    ];
    let rows: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, name)| NativeRow {
            path: PathBuf::from(r"C:\合成工程").join(name).join("构建产物"),
            bytes: Some((19 - i as i64) * 210_000_000),
            attributes: None,
            modified: Some(1_735_689_600_000 + i as i64 * 86400000),
        })
        .chain(apps.iter().enumerate().map(|(i, name)| NativeRow {
            path: PathBuf::from(format!(r"C:\示例应用\{name}")),
            bytes: Some((12 - i as i64).pow(2) * 190_000_000),
            attributes: None,
            modified: None,
        }))
        .chain(data.map(|(name, _, bytes)| NativeRow {
            path: PathBuf::from(format!(r"C:\工作区数据\{name}")),
            bytes: Some(bytes),
            attributes: None,
            modified: None,
        }))
        .collect();
    // 旧快照有安装登记，新快照只剩同名解释和目录，合成环境的当前清单为空。
    let mut catalog = Catalog::default();
    catalog.records.push(dir_lens::software::SoftwareRecord {
        id: "uninstall:dir-lens-fixture".into(),
        name: saved.software_name.clone(),
        publisher: None,
        version: None,
        sources: vec!["uninstall".into()],
        installation: None,
        location: Some(saved.pattern.clone().into()),
    });
    let old = Rules::with_custom(std::sync::Arc::new(catalog), vec![], true).unwrap();
    let mut directory_fixture = db::CleanupScan::default();
    assert!(svc.cleanup_page(db::CleanupMode::System).unwrap().is_empty());
    let cleanup_db = svc.cleanup_db().unwrap();
    for (database, classifier) in [(&svc.db, &old), (&svc.db, &rules), (&cleanup_db, &rules)] {
        let prepared = db::prepare(r"C:\", rows.clone(), classifier, &[]).unwrap();
        let indexed: Vec<_> = rows.iter().filter(|r| !r.path.starts_with(r"C:\工作区数据"))
            .map(|r| (r.path.clone(), r.bytes.unwrap())).collect();
        let drive = drive.clone();
        directory_fixture = database
            .call(move |c| {
                let id = db::begin(c, r"C:\", "fixture", true, false, Some(&drive))?;
                db::insert(c, id, prepared)?;
                db::finish(c, id, "complete")?;
                let mut fixture = db::CleanupScan::default();
                for (dir, bytes) in indexed {
                    let row = db::find_directory(c, id, &dir.to_string_lossy())?;
                    let parent = row.id;
                    let n = if dir.ends_with("Visual Studio Code") { 160 } else { 8 };
                    let files: Vec<_> = (1..=n).map(|i| db::StoredFile {
                        parent_id: Some(parent),
                        name: format!("cache-{i:03}.bin"),
                        bytes: Some(bytes / n),
                        modified: None,
                        attrs: Some(32),
                    }).collect();
                    db::insert_files(c, id, &files, true)?;
                    fixture.candidates.push(row);
                    fixture.candidate_files.insert(parent, db::RollupSize {
                        node_id: parent, known_sum: bytes, known_files: n as u64, unknown_files: 0,
                    });
                }
                Ok(fixture)
            })
            .unwrap();
    }
    drop(cleanup_db);
    drop(svc);
    let mut app = Lens::new(home, true);
    let mut step = driver();
    step(&mut app, None, "");
    app.selected(true);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "tree-icons");
    dpi(&mut app, 940, 640, 1., "tree-medium");
    app.tree.filter.quick = Quick::Purpose(Purpose::BuildOutput);
    app.load(Load::Root);
    step(&mut app, None, "");
    assert_eq!(app.tree.rows.len(), entries.len());
    app.tree.selected = 2;
    app.selected(true);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "purpose");
    // 切换工作区后应保留用途筛选、选中项和已加载的明细，不重新发起查询。
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    assert_eq!(app.tree.rows.len(), entries.len());
    app.navigate(Tab::Tree);
    assert!(!app.pending && app.tree.rows.len() == entries.len() && app.picked);
    assert_eq!(app.tree.selected, 2);
    dpi_dark(&mut app, 1400, 880, 1., "dark_purpose");
    let mut ctx = Context::new(style(Theme::light()));
    let mut surface = Offscreen::new(1400., 880., 1.).unwrap();
    ctx.frame(&mut surface, &mut app);
    let mut click = |app: &mut Lens, pos| click_at(&mut ctx, &mut surface, app, pos);
    let generation = app.tree_gen;
    app.search = "未提交的搜索".into();
    click(&mut app, (31., 31.));
    assert!(app.nav_collapsed);
    dpi(&mut app, 1400, 880, 1., "nav-compact");
    click(&mut app, (26., 144.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Space);
    click(&mut app, (26., 113.));
    assert!(app.tab == Tab::Tree);
    click(&mut app, (31., 31.));
    assert!(!app.nav_collapsed && app.picked && app.tree.selected == 2);
    click(&mut app, (84., 784.));
    assert!(app.admin.section == Some(Section::General));
    app.admin.form.unit = dir_lens::settings::Unit::MB;
    app.admin.window.centered = !app.window.centered;
    click(&mut app, (44., 27.));
    assert!(app.settings_dirty(), "未保存设置时不能离开");
    click(&mut app, (1018., 89.));
    assert!(!app.settings_dirty() && app.admin.form == app.prefs && app.admin.window == app.window);
    click(&mut app, (612., 25.));
    assert!(app.admin.section == Some(Section::About) && !app.settings_dirty());
    step(&mut app, None, "about");
    dpi_dark(&mut app, 760, 580, 1., "about-dark");
    click(&mut app, (44., 27.));
    assert!(app.admin.section.is_none() && app.tab == Tab::Tree);
    assert!(app.picked && app.tree.selected == 2 && !app.pending);
    assert_eq!(app.search, "未提交的搜索");
    assert_eq!(app.tree_gen, generation);
    // 重试连接不能刷新盘符列表，也不能重建当前树。
    let drives = std::mem::take(&mut app.drives);
    app.client_status(ProviderStatus::new("disconnected"));
    click(&mut app, (216., 864.));
    step(&mut app, None, "");
    assert!(app.ready() && app.drives.is_empty());
    assert_eq!(app.search, "未提交的搜索");
    app.drives = drives;
    app.search.clear();
    // 实际点击左上角，确保侧栏不会只在程序调用时可用。
    click(&mut app, (view::NAV_WIDTH + 31., 31.));
    for _ in 0..18 {
        std::thread::sleep(Duration::from_millis(16));
        ctx.frame(&mut surface, &mut app);
    }
    save_frame(&surface, "sidebar");
    assert!(app.analysis.purposes.as_ref().unwrap().contains(&(Purpose::Cache, apps.len() as u32)));
    app.drives.clear();
    app.client_status(ProviderStatus::new("disconnected"));
    click_at(&mut ctx, &mut surface, &mut app, (294., 76.));
    step(&mut app, None, "");
    assert!(!app.ready() && !app.drives.is_empty());
    assert!(app.picked && app.tree.selected == 2 && app.tree_gen == generation);
    app.client_status(ProviderStatus::new("fixture"));
    dpi(&mut app, 760, 580, 1.25, "compact125");
    continuous_dpi(&mut app);
    app.navigate(Tab::Software);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "software");
    dpi_dark(&mut app, 760, 580, 1., "software-small");
    dpi_dark(&mut app, 1400, 880, 1., "software-dark");
    dpi(&mut app, 760, 580, 1.25, "software-compact");
    let mut ctx = Context::new(style(Theme::light()));
    let mut click = |app: &mut Lens, pos| click_at(&mut ctx, &mut surface, app, pos);
    click(&mut app, workspace_point(120., 219.));
    dpi(&mut app, 1400, 880, 1., "software-single");
    click(&mut app, workspace_point(128., 35.));
    assert!(app.analysis.software_mode == catalog::Mode::Installed);
    dpi(&mut app, 760, 580, 1., "installed");
    click(&mut app, workspace_point(56., 35.));
    assert!(app.analysis.software_mode == catalog::Mode::Ranking);
    click(&mut app, workspace_point(120., 171.));
    let software = app.analysis.software.as_ref().unwrap();
    assert_eq!(software.summary.group_bytes.len(), apps.len() + 1);
    let group = &software.summary.group_bytes[0];
    assert_eq!(software.summary.software_purposes[&group.0].len(), 4);
    let key = group.0.clone();
    click(&mut app, (1100., browse::DRIVE_HEADER + 348.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree && app.tree.filter.quick == Quick::Purpose(Purpose::BuildOutput));
    assert_eq!(app.tree.filter.software.as_ref(), Some(&key));
    assert_eq!(app.tree.rows.len(), entries.len());
    app.go_history(false);
    step(&mut app, None, "");
    assert!(app.tree.filter.software.is_none() && app.tree.filter.quick == Quick::Purpose(Purpose::BuildOutput));
    app.go_history(true);
    step(&mut app, None, "");
    assert_eq!(app.tree.filter.software.as_ref(), Some(&key));
    app.locate(path.into());
    step(&mut app, None, "");
    assert_eq!(app.tree.entry().unwrap().path, path);
    step(&mut app, Some(Key::Enter), "");
    assert!(app.tree.filter.root.is_some());
    app.go_history(false);
    step(&mut app, None, "");
    assert_eq!(app.tree.entry().unwrap().path, path);
    app.go_history(false);
    step(&mut app, None, "");
    assert_eq!(app.tree.rows.len(), entries.len());
    app.go_history(true);
    step(&mut app, None, "");
    assert_eq!(app.tree.entry().unwrap().path, path);
    app.editor = Some(Editor::Note(
        app.tree.entry().unwrap().id.unwrap(),
        0,
        Annotation {
            owner: "示例".into(),
            purpose: None,
            note: "待核对构建缓存".into(),
            ignored: false,
        },
    ));
    app.keep_draft();
    app.task(Task::Inventory);
    step(&mut app, None, "drafts");
    assert!(app.admin.section == Some(Section::Maintenance) && app.drafts.len() == 1);
    app.admin.section = None;
    app.drafts.clear();
    app.reset();
    app.tree.filter.quick = Quick::Purpose(Purpose::Log);
    app.load(Load::Root);
    step(&mut app, None, "");
    assert!(app.notice.is_empty() && app.tree.rows.is_empty() && app.tree_loaded,
        "日志筛选后应为空，实际 {} 行，{}", app.tree.rows.len(), app.notice);
    app.space.mode = SpaceMode::Projects;
    app.navigate(Tab::Space);
    step(&mut app, None, "");
    assert!(app.space.projects.is_some());
    // 空结果也是已加载的目录树，切换工作区不应重查。
    app.navigate(Tab::Tree);
    assert!(!app.pending && app.tree_loaded && app.tree.rows.is_empty());
    app.navigate(Tab::Space);
    assert!(!app.pending);
    dpi(&mut app, 1400, 880, 1., "projects");
    dpi_dark(&mut app, 760, 580, 1., "projects-small");
    let projects = app.space.projects.as_ref().unwrap();
    assert_eq!(projects.len(), entries.len());
    assert_eq!(projects[0].bytes.as_deref(), Some("3990000000"));
    click(&mut app, (1314., browse::DRIVE_HEADER + 196.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree && app.tree.filter.mode == db::Mode::Development);
    assert_eq!(app.tree.rows.len(), 1);
    assert_eq!(app.tree.entry().unwrap().path, path);
    assert!(app.picked && app.inspection.as_ref().is_some_and(|result| result.is_ok()));
    dpi(&mut app, 1400, 880, 1., "project-tree");
    app.go_history(false);
    step(&mut app, None, "");
    assert!(app.tree.rows.is_empty() && app.tree.filter.quick == Quick::Purpose(Purpose::Log));
    app.panel = false;
    app.go_history(true);
    step(&mut app, None, "");
    assert_eq!(app.tree.entry().unwrap().path, path);
    assert!(!app.panel && !app.picked && app.inspection.is_none());
    app.panel = true;
    app.navigate(Tab::Space);
    click(&mut app, (1314., browse::DRIVE_HEADER + 98.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree && app.tree.filter.mode == db::Mode::Development);
    assert!(app.tree.filter.query.is_empty());
    assert_eq!(app.tree.rows.len(), entries.len());
    assert!(!app.picked);
    app.tree.filter.quick = Quick::Purpose(Purpose::BuildOutput);
    app.load(Load::Root);
    step(&mut app, None, "");
    assert_eq!(app.tree.rows.len(), entries.len());
    click(&mut app, workspace_point(244., 21.));
    step(&mut app, None, "");
    assert!(app.tree.filter.mode == db::Mode::Branch);
    assert!(app.tree.filter.quick == Quick::Purpose(Purpose::BuildOutput));
    app.navigate(Tab::Space);
    app.space.mode = SpaceMode::Locations;
    app.space_request(false);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "locations");
    dpi_dark(&mut app, 760, 580, 1., "locations-small");
    let report = app.space.insights.as_ref().unwrap();
    assert!(report.hotspots.iter().all(|item| item.node_id.is_some()));
    assert_eq!(report.regret_tiers.len(), 2);
    assert_eq!(report.regret_tiers[0].id, "tier3_old_downloads_installers");
    assert_eq!(report.regret_tiers[0].item_count, 3);
    assert!(report.regret_tiers[0].items[0].name.ends_with(".iso"));
    assert_eq!(report.regret_tiers[1].id, "tier4_silent_hogs");
    click(&mut app, workspace_point(139., 188.));
    dpi_dark(&mut app, 760, 580, 1., "locations-other");
    // D 盘没有快照，清理仍应使用 C 盘，且查看目录详情后能回到原来的浏览盘。
    app.change_drive(r"D:\".into(), Tab::Space, None);
    step(&mut app, None, "");
    assert!(app.tab == Tab::Space && app.snap.is_none());
    click(&mut app, (80., 314.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Cleanup);
    assert_eq!(app.scope, r"D:\");
    // 合成应用只有目录分类，C 盘原规则不应将它们列入清理。旧目录交互单独使用测试数据。
    let scan = app.analysis.cleanup.as_ref().unwrap();
    assert_eq!((scan.count, scan.bytes, scan.missing), (0, 0, 0));
    let volume = scan.volumes[0].clone();
    app.analysis.cleanup = Some(crate::cleanup::Report::new(vec![(volume, directory_fixture)]));
    let scan = app.analysis.cleanup.as_ref().unwrap();
    assert_eq!(scan.count, apps.len() + entries.len());
    assert_eq!(scan.bytes, 163_190_000_000);
    assert_eq!(scan.missing, 0);
    let recovery = dir_lens::model::Directory {
        id: 1,
        name: "Customizations".into(),
        path: r"C:\Recovery\Customizations".into(),
        bytes: Some("3385111270".into()),
        size_state: "indexed",
        attribution: rules.explain(std::path::Path::new(r"C:\Recovery\Customizations"), None),
        path_evidence: false,
        parent_id: None,
        parent_bytes: None,
        attributes: None,
        modified: None,
        has_children: false,
    };
    let file = std::path::Path::new(r"C:\Shared\Intel\GCC\gcc_svc_log_2024-02-29.txt");
    let volume = scan.volumes[0].clone();
    let mut review = dir_lens::db::CleanupScan {
        explorer_history: true,
        candidates: Vec::new(),
        candidate_files: Default::default(),
        retained_files: [(r"C:\Local\meitu\xiuxiu\Installer".into(), vec![("Installer.exe".into(), 3385111270)])].into(),
        retained: vec![dir_lens::model::Directory {
            id: 3,
            name: "Installer".into(),
            path: r"C:\Local\meitu\xiuxiu\Installer".into(),
            ..recovery.clone()
        }],
        references: vec![dir_lens::model::Directory {
            id: 2,
            name: "Cache".into(),
            path: r"C:\Roaming\Tencent\WeMail\Cache".into(),
            attribution: rules.explain(std::path::Path::new(r"C:\Roaming\Tencent\WeMail\Cache"), None),
            ..recovery.clone()
        }],
        protected: vec![recovery],
        files: vec![dir_lens::model::FileEntry {
            name: "gcc_svc_log_2024-02-29.txt".into(),
            path: file.to_string_lossy().into_owned(),
            bytes: Some("4096".into()),
            size_state: "indexed",
            attributes: Some(32),
            modified: None,
            attribution: rules.explain_file(file, Some(32)),
        }],
    };
    let review_only = crate::cleanup::Report::new(vec![(volume.clone(), review.clone())]);
    assert_eq!((review_only.count, review_only.bytes, review_only.missing), (1, 4096, 0));
    let original = app.analysis.cleanup.replace(review_only);
    dpi_dark(&mut app, 760, 580, 1., "cleanup-review-small");
    review.explorer_history = false;
    for (id, name) in [(4, "微信"), (5, "Google Chrome"), (6, "微信")] {
        let root = PathBuf::from(r"C:\示例应用").join(name);
        let mut attribution = rules.explain(&root, None);
        attribution.purpose = Purpose::Log;
        review.candidates.push(dir_lens::model::Directory {
            id,
            path: root.join(format!("Logs-{id}")).to_string_lossy().into_owned(),
            name: format!("Logs-{id}"),
            attribution,
            bytes: Some("10485760".into()),
            ..review.protected[0].clone()
        });
        review.candidate_files.insert(id, db::RollupSize {
            node_id: id, known_files: 1, known_sum: 10485760, unknown_files: 0,
        });
    }
    app.analysis.cleanup = Some(crate::cleanup::Report::new(vec![(volume, review)]));
    add_sample_drives(&mut app);
    app.drives.truncate(3);
    dpi(&mut app, 1400, 880, 1., "cleanup-logs");
    // 同一应用的两处日志共用一张卡片，勾选不应波及另一个应用。
    click_at(&mut ctx, &mut surface, &mut app, (288., 313.));
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (2, 20_971_520));
    click_at(&mut ctx, &mut surface, &mut app, (1288., 130.));
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (4, 31_461_376));
    let selected = app.analysis.cleanup.as_ref().unwrap().selections().unwrap();
    assert_eq!(selected[0].files.len(), 1);
    assert_eq!(selected[0].files[0].path, file.to_string_lossy());
    assert_eq!(selected[0].directories.len(), 3);
    // C 盘清理页只展示其他盘的容量，不能切换预览的来源盘。
    click_at(&mut ctx, &mut surface, &mut app, (820., 38.));
    assert_eq!(app.scope, r"D:\");
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().volumes[0].scope, r"C:\");
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (4, 31_461_376));
    // 专项扫描范围包含所有已有快照，不能沿用 C 盘清理的勾选或目录树选中的 D 盘。
    click_at(&mut ctx, &mut surface, &mut app, (296., 29.));
    step(&mut app, None, "");
    assert_eq!(app.cleanup_mode, db::CleanupMode::Wechat);
    assert!(app.analysis.cleanup.as_ref().unwrap().selections().unwrap().is_empty());
    assert_eq!(app.scope, r"D:\");
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().volumes[0].scope, r"C:\");
    dpi_dark(&mut app, 760, 580, 1., "cleanup-all-small");
    click_at(&mut ctx, &mut surface, &mut app, (218., 29.));
    step(&mut app, None, "");
    assert_eq!(app.cleanup_mode, db::CleanupMode::System);
    assert_eq!(app.scope, r"D:\");
    app.analysis.cleanup = original;
    dpi(&mut app, 1400, 880, 1., "cleanup");
    app.prefs.cleanup_icon_size = dir_lens::settings::CleanupIconSize::Small;
    dpi_dark(&mut app, 760, 580, 1., "cleanup-small");
    app.prefs.cleanup_icon_size = dir_lens::settings::CleanupIconSize::Medium;
    {
        let mut theme = Theme::light();
        theme.motion = 0.;
        let mut ctx = Context::new(style(theme));
        for _ in 0..3 {
            ctx.input.pointer = Some((268., 302.));
            ctx.frame(&mut surface, &mut app);
        }
        save_frame(&surface, "cleanup-hover");
        click_at(&mut ctx, &mut surface, &mut app, (1220., 130.));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().collapsed_count(), 2);
        save_frame(&surface, "cleanup-all-collapsed");
        click_at(&mut ctx, &mut surface, &mut app, (1130., 130.));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().collapsed_count(), 0);
        // 收起应用缓存后，下方的开发工具卡片仍应打开自己的目录。
        click_at(&mut ctx, &mut surface, &mut app, (650., 225.));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().collapsed_count(), 1);
        save_frame(&surface, "cleanup-collapsed");
        click_at(&mut ctx, &mut surface, &mut app, (268., 375.));
        step(&mut app, None, "");
        assert!(app.analysis.cleanup.as_ref().unwrap().visible_files().is_empty());
        dpi(&mut app, 1400, 880, 1., "cleanup-details");
        click_at(&mut ctx, &mut surface, &mut app, (1162., 202.));
        step(&mut app, None, "");
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().visible_files().len(), 8);
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut app);
        ctx.frame(&mut surface, &mut app);
        click_at(&mut ctx, &mut surface, &mut app, (296., 248.));
        // 图标角标单独切换整组，不打开详情，也不依赖已读出的文件行。
        click_at(&mut ctx, &mut surface, &mut app, (288., 313.));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (160, 27_360_000_000));
        click_at(&mut ctx, &mut surface, &mut app, (288., 313.));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (0, 0));
        // 从应用图标进入，收起再展开首行，确认目录定位仍指向当前应用。
        click_at(&mut ctx, &mut surface, &mut app, (268., 302.));
        step(&mut app, None, "");
        assert!(app.analysis.cleanup.as_ref().unwrap().visible_files().is_empty());
        dpi_dark(&mut app, 760, 580, 1., "cleanup-app-small");
        dpi(&mut app, 1400, 880, 1., "cleanup-app");
        click_at(&mut ctx, &mut surface, &mut app, (1162., 202.));
        step(&mut app, None, "");
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().visible_files().len(), 128);
        click_at(&mut ctx, &mut surface, &mut app, (1162., 202.));
        assert!(app.analysis.cleanup.as_ref().unwrap().visible_files().is_empty());
        click_at(&mut ctx, &mut surface, &mut app, (1162., 202.));
        step(&mut app, None, "");
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().visible_files().len(), 128);
        click_at(&mut ctx, &mut surface, &mut app, (225., 200.));
        click_at(&mut ctx, &mut surface, &mut app, (225., 366.));
        dpi_dark(&mut app, 760, 580, 1., "cleanup-picked-small");
        ctx.input.pointer = Some((450., 376.));
        // 按整行滚动，避免后面的「查看」点击落在两行按钮的间隙。
        ctx.input.scroll = 112. * 36.;
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        step(&mut app, None, "");
        let files = app.analysis.cleanup.as_ref().unwrap().visible_files();
        assert_eq!(files.len(), 160);
        assert_eq!(files[128].0, r"C:\示例应用\Visual Studio Code\cache-129.bin");
        assert_eq!(files[128].1.as_deref(), Some("171000000"));
        assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (159, 27_189_000_000));
        ctx.frame(&mut surface, &mut app);
        save_frame(&surface, "cleanup-scrolled");
        click_at(&mut ctx, &mut surface, &mut app, (1160., 438.));
    }
    step(&mut app, None, "");
    assert!(app.tab == Tab::Tree);
    assert_eq!(app.tree.entry().unwrap().path, r"C:\示例应用\Visual Studio Code");
    assert_eq!(app.scope, r"C:\");
    let mut click = |app: &mut Lens, pos| click_at(&mut ctx, &mut surface, app, pos);
    click(&mut app, (view::NAV_WIDTH + 68., 27.));
    step(&mut app, None, "");
    assert!(app.tab == Tab::Cleanup && app.analysis.cleanup.is_some());
    assert_eq!(app.scope, r"D:\");
    assert_eq!(app.analysis.cleanup.as_ref().unwrap().picked_files(), (159, 27_189_000_000));
    dpi(&mut app, 1400, 880, 1., "cleanup-picked");
    click(&mut app, (680., 130.));
    step(&mut app, None, "");
    let preview = app.analysis.cleanup.as_ref().unwrap().preview.as_ref()
        .unwrap_or_else(|| panic!("{}", app.notice));
    assert_eq!((preview.items.len(), preview.bytes, preview.missing), (159, 27_189_000_000, 0));
    assert!(preview.items.iter().all(|item| !item.path.ends_with("cache-001.bin")));
    assert!(preview.items.iter().any(|item| item.path.ends_with("cache-160.bin")));
    assert!(preview.items.iter().all(|item| item.bytes == Some(171_000_000)));
    dpi(&mut app, 1400, 880, 1., "cleanup-preview");
    dpi_dark(&mut app, 760, 580, 1., "cleanup-preview-small");
    step(&mut app, Some(Key::Escape), "");
    let scan = app.analysis.cleanup.as_ref().unwrap();
    assert!(scan.preview.is_none());
    assert_eq!(scan.picked_files(), (159, 27_189_000_000));
    // 截获确认操作，合成快照中的路径不能交给本机文件系统。
    click(&mut app, (680., 130.));
    step(&mut app, None, "");
    let (tx, rx) = mpsc::channel();
    let worker = std::mem::replace(&mut app.tx, tx);
    click(&mut app, (1145., 760.));
    app.tx = worker;
    let Work::Recycle(dir_lens::recycle::Action::Move(plan)) = rx.try_recv().unwrap() else {
        panic!("确认清理没有提交预览清单");
    };
    let items = plan.items;
    assert_eq!(items.len(), 159);
    assert!(items.iter().all(|item| !item.path.ends_with("cache-001.bin")));
    assert!(rx.try_recv().is_err());
    app.receive(Event::Recycle(Ok(dir_lens::recycle::Report {
        completed: items.len(),
        ..Default::default()
    }), true));
    let scan = app.analysis.cleanup.as_ref().unwrap();
    assert!(scan.preview.is_none());
    assert_eq!(scan.picked_files(), (0, 0));
    app.change_drive(r"C:\".into(), Tab::Tree, None);
    step(&mut app, None, "");
    app.navigate(Tab::Software);
    // 加载登记时分段按钮禁用，等后台响应后再切换。
    step(&mut app, None, "");
    click(&mut app, workspace_point(199., 35.));
    assert!(app.analysis.software_mode == catalog::Mode::Changes);
    step(&mut app, None, "");
    dpi(&mut app, 1400, 880, 1., "residue");
    let matches = &app.analysis.report.as_ref().unwrap().rows;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].1, saved.software_name);
    // 合成环境不访问真实进程，不能把跳过的核对显示成没有同名进程。
    let original_note = matches[0].4.clone();
    let prior = app.history.snapshots.iter().find(|s| !s.current).unwrap().id;
    app.send(Work::Residue(prior, true));
    step(&mut app, None, "");
    assert_eq!(app.analysis.report.as_ref().unwrap().rows[0].4, original_note);
    // 切走再切回「登记变化」应直接复用缓存报告，不触发全局 pending。
    app.navigate(Tab::Tree);
    step(&mut app, None, "");
    app.navigate(Tab::Software);
    assert!(!app.pending && app.analysis.report.as_ref().unwrap().rows.len() == 1);
    app.task(Task::Catalog);
    step(&mut app, None, "");
    assert!(app.tab == Tab::Software && app.analysis.software_mode == catalog::Mode::Changes);
    assert_eq!(app.analysis.report.as_ref().unwrap().rows.len(), 1);
    app.send(Work::Residue(app.snap.as_ref().unwrap().id, false));
    step(&mut app, None, "");
    assert!(app.analysis.report.as_ref().unwrap().rows.is_empty());
    app.open_settings(Section::Rules);
    app.send(Work::Admin(admin::Request::List));
    step(&mut app, None, "");
    app.admin.path = path.into();
    app.send(Work::Admin(admin::Request::Test(path.into(), false)));
    step(&mut app, None, "rules");
    assert!(app.admin.rules.is_some());
    dpi(&mut app, 1040, 700, 1.5, "rules150");
    app.open_settings(Section::Storage);
    app.admin_reply(admin::Reply::Status(Box::new(dir_lens::service::AppData {
        settings_backup: None,
        config_path: r"C:\合成数据\目录镜".into(),
        path: r"C:\合成数据\目录镜".into(),
        is_default_data_dir: true,
        is_fallback: false,
        pending_data_dir: None,
        migration_notice: None,
        migration_error: None,
        cache_bytes: "208000000".into(),
        log_bytes: "53100".into(),
    })));
    dpi(&mut app, 920, 640, 2., "storage200");
    app.open_settings(Section::Rules);
    app.send(Work::Admin(admin::Request::Delete(saved.id)));
    step(&mut app, None, "");
}

fn dpi(app: &mut Lens, w: u32, h: u32, scale: f32, name: &str) {
    capture_page(app, w, h, scale, name, Theme::light());
}

fn dpi_dark(app: &mut Lens, w: u32, h: u32, scale: f32, name: &str) {
    capture_page(app, w, h, scale, name, Theme::dark());
}

fn capture_page(app: &mut Lens, w: u32, h: u32, scale: f32, name: &str, mut theme: Theme) {
    // 导出静态图时禁用动效，避免把半透明过渡帧和上一步的浮层当成最终布局。
    theme.motion = 0.;
    let mut ctx = Context::new(style(theme));
    let mut surface = Offscreen::new(w as f32, h as f32, scale).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut surface, app);
    }
    let snap = surface.snapshot();
    assert_eq!(snap.width as u32, (w as f32 * scale) as u32);
    assert_eq!(snap.height as u32, (h as f32 * scale) as u32);
    save_frame(&surface, name);
}

pub(super) fn save_frame(surface: &Offscreen, name: &str) {
    if let Some(out) = std::env::var_os("DIR_LENS_CAPTURE_DIR") {
        let pixels: Vec<_> = surface.snapshot().pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        std::fs::write(PathBuf::from(out).join(format!("{name}.bgrx")), pixels).unwrap();
    }
}

fn continuous_dpi(app: &mut Lens) {
    // 同一窗口上下文与同一份选中状态，逐次更换不同物理像素密度的绘制目标。
    let mut ctx = Context::new(style(Theme::light()));
    let original = app.tree.entry().unwrap().path.clone();
    for turn in 0..4 {
        for (w, h, scale) in [
            (1400., 880., 1.),
            (904., 640., 1.5),
            (760., 580., 2.),
            (1120., 704., 1.25),
            (1400., 880., 1.),
        ] {
            let mut surface = Offscreen::new(w, h, scale).unwrap();
            for _ in 0..3 {
                ctx.frame(&mut surface, app);
            }
            let snap = surface.snapshot();
            assert_eq!(
                (snap.width as u32, snap.height as u32),
                ((w * scale) as u32, (h * scale) as u32)
            );
            assert!(snap.pixels.iter().filter(|&&p| (p & 255) < 140).count() > 500);
            assert!(
                app.tab == Tab::Tree && app.picked && app.tree.entry().unwrap().path == original
            );
            ctx.input.push_key(Key::Down);
            ctx.frame(&mut surface, app);
            assert_eq!(app.tree.selected, 3);
            ctx.input.push_key(Key::Up);
            ctx.frame(&mut surface, app);
            assert_eq!(app.tree.selected, 2);
        }
        assert_eq!(app.tree.entry().unwrap().path, original, "DPI 轮次 {turn}");
    }
}

#[test]
fn stale_half_year_boundaries() {
    let day = 86_400_000_i64;
    let now = 1_800_000_000_000_i64;
    assert_eq!(zh::stale_half_year(None, now), None);
    assert_eq!(zh::stale_half_year(Some(0), now), None);
    assert_eq!(zh::stale_half_year(Some(now + day), now), None);
    assert_eq!(zh::stale_half_year(Some(now - 179 * day), now), None);
    assert_eq!(zh::stale_badge(Some(now - 180 * day), now).as_deref(), Some("半年未更"));
    assert_eq!(
        zh::stale_half_year(Some(now - 180 * day), now).as_deref(),
        Some("超过半年未更新")
    );
    assert_eq!(zh::stale_badge(Some(now - 364 * day), now).as_deref(), Some("半年未更"));
    assert_eq!(zh::stale_badge(Some(now - 365 * day), now).as_deref(), Some("1年未更"));
    assert_eq!(
        zh::stale_half_year(Some(now - 365 * day), now).as_deref(),
        Some("超过 1 年未更新")
    );
    assert_eq!(zh::stale_badge(Some(now - 548 * day), now).as_deref(), Some("1.5年未更"));
    assert_eq!(
        zh::stale_half_year(Some(now - 548 * day), now).as_deref(),
        Some("超过 1.5 年未更新")
    );
    assert_eq!(zh::stale_badge(Some(now - 730 * day), now).as_deref(), Some("2年未更"));
    assert_eq!(
        zh::stale_half_year(Some(now - 730 * day), now).as_deref(),
        Some("超过 2 年未更新")
    );
    assert_eq!(zh::stale_badge(Some(now - 913 * day), now).as_deref(), Some("2.5年未更"));
}

#[test]
fn everything_setup_and_reconnect() {
    let home = std::env::current_exe()
        .unwrap()
        .with_file_name("dir-lens-setup");
    let mut app = Lens::new(home, true);
    let mut step = driver();
    step(&mut app, None, "");
    let status = |state| {
        let mut p = ProviderStatus::new(state);
        p.sdk_loaded = true;
        p
    };
    let exe = std::env::current_exe().unwrap();
    assert_eq!(dir_lens::storage::default_home().unwrap(), exe.with_file_name("data"));
    assert_eq!(client::default_dir().unwrap(), exe.with_file_name("tools").join("Everything"));
    app.client_status(status("disconnected"));
    app.drives.clear();
    step(&mut app, None, "everything-first-run");
    app.show_install();
    step(&mut app, None, "");
    if std::env::var_os("DIR_LENS_CAPTURE_DIR").is_some() {
        // 等待原生弹窗淡入完成，避免截图透出底层文字。
        for _ in 0..12 {
            step(&mut app, None, "");
        }
        step(&mut app, None, "everything-install");
    }
    step(&mut app, Some(Key::Escape), "");
    app.open_settings(Section::Connection);
    step(&mut app, None, "");
    app.client.path = Some(PathBuf::from(r"C:\Tools\Everything\Everything.exe"));
    step(&mut app, None, "everything-options");
    app.receive(Event::Client(Ok(client::Reply::Opened)));
    app.receive(Event::Probe(status("loading")));
    assert!(!app.pending && !app.ready());
    app.receive(Event::Probe(status("ready")));
    assert!(app.ready());
    assert_eq!(app.notice, "Everything 已连接");
    assert!(app.admin.section.is_some());
}

#[test]
fn dialog_cancel_and_dismiss_do_not_reopen() {
    let home = std::env::current_exe()
        .unwrap()
        .with_file_name("dir-lens-dialog-cancel");
    let mut app = Lens::new(home, true);
    let mut step = driver();
    step(&mut app, None, "");
    app.open_settings(Section::General);
    step(&mut app, None, "");
    app.admin.confirm = Some(admin::Confirm::Clear);
    step(&mut app, None, "");
    // 固定设置响应到达的时机，避免依赖启动线程和首帧绘制的先后顺序。
    app.receive(Event::Preferences(AppSettings::default()));
    assert!(app.admin.section.is_some() && app.admin.confirm.is_some());
    step(&mut app, Some(Key::Escape), "");
    assert!(app.admin.confirm.is_none(), "Escape 应关闭确认弹窗并清理状态");
    step(&mut app, None, "");
    assert!(app.admin.confirm.is_none(), "关闭后下一帧不应重新弹出");
}
