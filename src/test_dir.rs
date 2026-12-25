use super::now;
use std::path::{Path, PathBuf};

pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new(name: &str) -> Self {
        let work = Self::work();
        std::fs::create_dir_all(&work).unwrap();
        let path = work.join(format!(
            "dir-lens-test-{name}-{}-{}",
            std::process::id(),
            now()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn work() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".work")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let work = Self::work();
        let path = self.0.canonicalize().unwrap();
        assert_eq!(path.parent(), Some(work.canonicalize().unwrap().as_path()));
        if std::fs::remove_dir_all(&path).is_err() {
            std::thread::sleep(std::time::Duration::from_millis(100));
            std::fs::remove_dir_all(&path).unwrap();
        }
    }
}
