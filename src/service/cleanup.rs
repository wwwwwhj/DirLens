use super::*;
use db::stream;

impl Service {
    pub fn start_cleanup_snapshot(&self, scope: &str) -> Result<u32> {
        let scope = checked_scope(scope)?;
        let svc = self.for_cleanup()?;
        let (id, cancel) = svc.reserve("inventory", Some(scope.clone()))?;
        self.spawn_job(id, "cleanup", move || {
            let result = svc.refresh_cleanup_volume(id, &scope, &cancel);
            svc.complete(id, result);
        })?;
        Ok(id)
    }

    fn refresh_cleanup_volume(&self, id: u32, scope: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
        let status = self.provider();
        if !matches!(status.state, "ready" | "fixture") {
            return Err(status
                .error
                .unwrap_or_else(|| Error::new("provider_not_ready", status.state)));
        }
        if !self.fixture && (status.file_size != Some(true) || status.attributes != Some(true)) {
            return Err(Error::new(
                "file_index",
                "请在 Everything 中开启文件大小和属性索引，已保留上次清单。",
            ));
        }
        let volume = if self.fixture {
            fixture_drive(scope)
        } else {
            drive_info(scope)
        };
        if volume.volume_id.is_empty() {
            return Err(Error::new(
                "volume_unknown",
                "无法核验卷身份，请确认驱动器已连接并可访问",
            ));
        }
        let custom = self.preferences.custom_rules()?;
        let signature = db::hits::signature(&custom)?;
        let rules = Rules::for_cleanup(self.catalog()?, custom)?;
        // 只分配清单编号，旧结果保持可读，直到各卷一起发布。
        let mut info = self.db.write_task(move |conn| {
            conn.execute(
                "DELETE FROM snapshot WHERE scope=?1 AND state='collecting' AND source=?2",
                rusqlite::params![volume.scope, db::hits::SOURCE],
            )?;
            let key = db::begin(
                conn,
                &volume.scope,
                db::hits::SOURCE,
                false,
                true,
                Some(&volume),
            )?;
            db::snapshot(conn, key)
        })?;
        let key = info.id;
        let result = (|| {
            let mut dirs = stream::Directories::default();
            let modified = status.date_modified == Some(true);
            let clock = Instant::now();
            let progress = |done: u32, total: u32| {
                self.update(id, |job| {
                    job.downloaded = done.min(total);
                    job.listed_total = Some(total);
                    job.first_batch_ms
                        .get_or_insert(clock.elapsed().as_millis() as u64);
                })
            };
            let mut base = 0;
            pages(
                cancel,
                INVENTORY_OVERLAP,
                |offset| {
                    if self.fixture {
                        Ok(fixture(scope, offset))
                    } else {
                        self.sdk.cleanup_directories(scope, offset, cancel.clone())
                    }
                },
                |rows, done, total| {
                    if total > db::MAX_ROWS {
                        return Err(Error::new(
                            "cleanup_limit",
                            "目录数超出本次刷新上限，已保留上次清单。",
                        ));
                    }
                    dirs.reserve(total);
                    dirs.add(&info, rows, &[&self.config_dir, &self.data_dir]);
                    base = total;
                    progress(done, total);
                    Ok(())
                },
            )?;
            dirs.prepare(&mut info);
            if !self.fixture {
                verify_volume(&info)?;
            }
            // 规则要求当前卷和固定的时间基准。数据库里的记录仍是 collecting。
            info.state = "complete".into();
            info.current = true;
            info.revision += 1;
            info.finished = Some(now());
            let children = |dir: &Path, visit: &mut dyn FnMut(NativeRow) -> bool| {
                let mut offset = 0;
                loop {
                    check_cancel(cancel)?;
                    let batch = self
                        .sdk
                        .cleanup_children(dir, offset, modified, cancel.clone())?;
                    for row in batch.rows {
                        if row
                            .path
                            .parent()
                            .is_some_and(|p| software::path_matches(p, dir, false))
                            && visit(row)
                        {
                            return Ok(());
                        }
                    }
                    offset = offset.saturating_add(batch.received);
                    if offset >= batch.total {
                        return Ok(());
                    }
                    if batch.received == 0 {
                        return Err(Error::new("file_index", "关联文件索引不完整"));
                    }
                }
            };
            let mut matcher = stream::Matcher::new(
                &dirs,
                &info,
                &rules,
                signature,
                (!self.fixture).then_some(&children as &stream::Children<'_>),
            )?;
            let search = crate::everything::cleanup_search(
                scope,
                &matcher.small_file_roots(),
                stream::SIZE_MIN,
            );
            pages(
                cancel,
                ROLLUP_OVERLAP,
                |offset| {
                    if self.fixture {
                        Ok(fixture_rollup(scope))
                    } else {
                        self.sdk
                            .cleanup_files(&search, offset, modified, cancel.clone())
                    }
                },
                |rows, done, total| {
                    matcher.files(rows)?;
                    progress(base.saturating_add(done), base.saturating_add(total));
                    Ok(())
                },
            )?;
            let report = matcher.finish()?;
            if !self.fixture {
                verify_volume(&info)?;
            }
            if !self.begin_publish(id, cancel) {
                return Err(Error::new("cancelled_between_batches", "已取消清理刷新"));
            }
            let mut pending = lock_or_recover(&self.pending_cleanup);
            pending.retain(|old| old.info.scope != info.scope);
            pending.push(report);
            Ok(())
        })();
        if result.is_err() {
            self.db.write_task(move |conn| {
                conn.execute(
                    "DELETE FROM snapshot WHERE id=?1 AND state='collecting'",
                    [key],
                )?;
                Ok(())
            })?;
        }
        result
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(Error::new("cancelled_between_batches", "已取消清理刷新"));
    }
    Ok(())
}

fn pages(
    cancel: &AtomicBool,
    overlap: u32,
    fetch: impl Fn(u32) -> Result<Batch> + Send,
    mut consume: impl FnMut(Vec<NativeRow>, u32, u32) -> Result<()>,
) -> Result<()> {
    // 零容量通道只允许预取下一页。匹配或取消失败后必须等 SDK 结束，不能继续发布。
    std::thread::scope(|threads| {
        let (send, receive) = std::sync::mpsc::sync_channel(0);
        let reader = threads.spawn(move || read_pages(cancel, overlap, fetch, send));
        for (rows, done, total) in receive {
            check_cancel(cancel)?;
            consume(rows, done, total)?;
        }
        reader
            .join()
            .map_err(|_| Error::new("job_failed", "清理索引读取线程异常退出"))?
    })
}

fn read_pages(
    cancel: &AtomicBool,
    overlap: u32,
    fetch: impl Fn(u32) -> Result<Batch>,
    send: std::sync::mpsc::SyncSender<(Vec<NativeRow>, u32, u32)>,
) -> Result<()> {
    let mut end = 0u32;
    let mut previous = None;
    for _ in 0..ROLLUP_MAX_PAGES {
        check_cancel(cancel)?;
        let offset = end.saturating_sub(overlap);
        let batch = fetch(offset)?;
        let next = inventory_next(previous, end, offset, &batch)?;
        previous = Some(batch.total);
        if send
            .send((
                batch.rows,
                offset.saturating_add(batch.received),
                batch.total,
            ))
            .is_err()
        {
            return Ok(());
        }
        let Some(n) = next else {
            return check_cancel(cancel);
        };
        end = n;
    }
    Err(Error::new(
        "file_index",
        "索引分页超出上限，已保留上次清单。",
    ))
}

#[test]
fn cleanup_never_stages_inventory_and_rolls_back_failed_publish() -> Result<()> {
    let home = TestDir::new("cleanup-stream");
    let app = Service::new(home.0.clone(), Default::default(), true)?;
    assert!(app.cleanup_records()?.is_empty());
    assert!(!app.data_dir.join(crate::storage::CLEANUP_CACHE).exists());
    let store = app.for_cleanup()?;
    store.db.write_task(|conn| {
        // 仅检查完成后的表会漏掉先写完整索引再清空的回归。
        for table in ["directory", "file", "snapshot_file"] {
            conn.execute_batch(&format!(
                "CREATE TRIGGER deny_{table} BEFORE INSERT ON {table}
                BEGIN SELECT RAISE(ABORT,'unexpected inventory write'); END;"
            ))?;
        }
        Ok(())
    })?;
    let cancel = Arc::new(AtomicBool::new(false));
    store.refresh_cleanup_volume(0, r"C:\", &cancel)?;
    app.finish_cleanup_refresh()?;
    let old = store.db.read(db::all_snapshots)?;
    assert_eq!(old.len(), 1);
    store.db.write_task(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER deny_result BEFORE INSERT ON snapshot_result
            BEGIN SELECT RAISE(ABORT,'publish failed'); END;",
        )?;
        Ok(())
    })?;
    store.refresh_cleanup_volume(0, r"C:\", &cancel)?;
    assert!(
        app.finish_cleanup_refresh()
            .unwrap_err()
            .detail
            .contains("publish failed")
    );
    assert_eq!(store.db.read(db::all_snapshots)?, old);
    assert_eq!(app.cleanup_page(db::CleanupMode::System)?[0].0, old[0]);
    assert!(app.db.read(db::all_snapshots)?.is_empty());
    app.clear()?;
    assert_eq!(app.cleanup_records()?, old);
    app.clear_cleanup()?;
    assert!(app.cleanup_records()?.is_empty());
    Ok(())
}
