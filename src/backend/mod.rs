use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use anyhow::Result;
use async_trait::async_trait;

use crate::progress::PhaseProgress;

pub mod local;
pub mod ssh;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileEntry {
    pub relative_path: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub type Manifest = BTreeMap<PathBuf, FileEntry>;

#[async_trait]
pub trait SyncBackend: Send + Sync {
    fn label(&self) -> String;
    async fn collect_manifest(
        &self,
        allow_missing_root: bool,
        ignored_dirs: &[PathBuf],
        progress: Option<Arc<PhaseProgress>>,
    ) -> Result<Manifest>;
    async fn ensure_root_dir(&self) -> Result<()>;
    async fn create_dir_all(&self, relative_path: &Path) -> Result<()>;
    async fn read_file(&self, relative_path: &Path) -> Result<Vec<u8>>;
    async fn write_file(&self, relative_path: &Path, contents: Vec<u8>) -> Result<()>;
    async fn remove_file(&self, relative_path: &Path) -> Result<()>;
    async fn remove_dir_all(&self, relative_path: &Path) -> Result<()>;
}

pub fn should_ignore_path(relative_path: &Path, ignored_dirs: &[PathBuf]) -> bool {
    ignored_dirs
        .iter()
        .any(|ignored_dir| relative_path == ignored_dir || relative_path.starts_with(ignored_dir))
}
