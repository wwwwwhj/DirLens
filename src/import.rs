// 只在显式导入时使用。复用迁移服务的 SQLite 在线备份与副本校验，永不复制存储指引。
pub fn import_original(original: &Path, destination: &Path) -> Result<()> {
    if !original.is_absolute()
        || !destination.is_absolute()
        || destination.try_exists()?
        || has_reparse_ancestor(destination)
        || has_reparse_ancestor(original)
    {
        return Err(Error::new(
            "storage_path",
            "只可导入到尚未创建的独立目录，请勿覆盖现有数据。",
        ));
    }
    let lock = |path: PathBuf| -> Result<File> {
        if has_reparse_ancestor(&path) {
            return Err(Error::new("storage_path", "源目录包含重解析点"));
        }
        OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .map_err(|_| Error::new("app_lock", "请先关闭原版，并确认原版数据目录完整。"))
    };
    let _app = lock(original.join(APP_LOCK_FILE))?;
    if read_pending(original).is_some() {
        return Err(Error::new(
            "storage_path",
            "请先在原版完成或取消待执行的迁移。",
        ));
    }
    let source = resolve_readonly_data_dir(Some(original.to_owned()))?.data_dir;
    let _data = lock(source.join(DATA_LOCK_FILE))?;
    let db = source.join("analysis/inventory.sqlite3");
    if !db.is_file() || has_reparse_ancestor(&db) {
        return Err(Error::new("storage_path", "未找到可安全复制的原版数据库。"));
    }
    // 暂存目录和目标位于同一父目录。中途退出也不会发布一半的数据。
    let stage =
        destination.with_file_name(format!(".dir-lens-import-{}-{}", std::process::id(), now()));
    fs::create_dir(&stage)?;
    let mut copies = PendingFiles::default();
    copies.copy(&source, &stage, &PREFERENCE_FILES)?;
    copies.database(&db, &stage, true)?;
    fs::rename(&stage, destination)?;
    copies.commit();
    Ok(())
}
