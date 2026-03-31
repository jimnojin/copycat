use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use async_trait::async_trait;
use copycat::{
    backend::{EntryKind, FileEntry, Manifest, SyncBackend},
    diff::{SyncOperation, build_sync_plan},
    progress::PhaseProgress,
};

struct MockBackend {
    label: String,
    files: HashMap<PathBuf, Vec<u8>>,
}

impl MockBackend {
    fn new(label: &str, files: HashMap<PathBuf, Vec<u8>>) -> Self {
        Self {
            label: label.to_string(),
            files,
        }
    }
}

#[async_trait]
impl SyncBackend for MockBackend {
    fn label(&self) -> String {
        self.label.clone()
    }

    async fn collect_manifest(
        &self,
        _allow_missing_root: bool,
        _ignored_dirs: &[PathBuf],
        _progress: Option<Arc<PhaseProgress>>,
    ) -> Result<Manifest> {
        unreachable!("collect_manifest is not used in diff unit tests")
    }

    async fn ensure_root_dir(&self) -> Result<()> {
        Ok(())
    }

    async fn create_dir_all(&self, _relative_path: &Path) -> Result<()> {
        Ok(())
    }

    async fn read_file(&self, relative_path: &Path) -> Result<Vec<u8>> {
        Ok(self.files.get(relative_path).cloned().unwrap_or_default())
    }

    async fn write_file(&self, _relative_path: &Path, _contents: Vec<u8>) -> Result<()> {
        Ok(())
    }

    async fn remove_file(&self, _relative_path: &Path) -> Result<()> {
        Ok(())
    }

    async fn remove_dir_all(&self, _relative_path: &Path) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn plans_overwrite_when_same_size_file_content_differs() {
    let path = PathBuf::from("nested/file.txt");
    let source_manifest = manifest_with_entries(vec![file_entry(&path, 3)]);
    let destination_manifest = manifest_with_entries(vec![file_entry(&path, 3)]);
    let source_backend =
        MockBackend::new("source", HashMap::from([(path.clone(), b"abc".to_vec())]));
    let destination_backend = MockBackend::new(
        "destination",
        HashMap::from([(path.clone(), b"xyz".to_vec())]),
    );

    let plan = build_sync_plan(
        Arc::new(source_backend),
        Arc::new(destination_backend),
        &source_manifest,
        &destination_manifest,
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(plan.operations, vec![SyncOperation::OverwriteFile { path }]);
}

#[tokio::test]
async fn plans_single_directory_delete_for_destination_only_tree() {
    let destination_manifest = manifest_with_entries(vec![
        dir_entry("stale"),
        file_entry(&PathBuf::from("stale/old.txt"), 1),
    ]);
    let plan = build_sync_plan(
        Arc::new(MockBackend::new("source", HashMap::new())),
        Arc::new(MockBackend::new("destination", HashMap::new())),
        &Manifest::new(),
        &destination_manifest,
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(
        plan.operations,
        vec![SyncOperation::DeleteDir {
            path: PathBuf::from("stale")
        }]
    );
}

#[tokio::test]
async fn replaces_destination_directory_with_source_file() {
    let source_path = PathBuf::from("config.json");
    let source_manifest = manifest_with_entries(vec![file_entry(&source_path, 2)]);
    let destination_manifest = manifest_with_entries(vec![
        dir_entry("config.json"),
        file_entry(&PathBuf::from("config.json/old.txt"), 4),
    ]);

    let plan = build_sync_plan(
        Arc::new(MockBackend::new(
            "source",
            HashMap::from([(source_path.clone(), b"{}".to_vec())]),
        )),
        Arc::new(MockBackend::new("destination", HashMap::new())),
        &source_manifest,
        &destination_manifest,
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(
        plan.operations,
        vec![
            SyncOperation::DeleteDir {
                path: PathBuf::from("config.json"),
            },
            SyncOperation::CreateFile {
                path: PathBuf::from("config.json"),
            },
        ]
    );
}

#[tokio::test]
async fn counts_identical_files_and_skips_copy_operations() {
    let path = PathBuf::from("nested/file.txt");
    let source_manifest = manifest_with_entries(vec![file_entry(&path, 3)]);
    let destination_manifest = manifest_with_entries(vec![file_entry(&path, 3)]);
    let source_backend =
        MockBackend::new("source", HashMap::from([(path.clone(), b"abc".to_vec())]));
    let destination_backend = MockBackend::new(
        "destination",
        HashMap::from([(path.clone(), b"abc".to_vec())]),
    );

    let plan = build_sync_plan(
        Arc::new(source_backend),
        Arc::new(destination_backend),
        &source_manifest,
        &destination_manifest,
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 1);
    assert!(plan.operations.is_empty());
}

fn manifest_with_entries(entries: Vec<FileEntry>) -> Manifest {
    entries
        .into_iter()
        .map(|entry| (entry.relative_path.clone(), entry))
        .collect()
}

fn file_entry(path: &Path, size: u64) -> FileEntry {
    FileEntry {
        relative_path: path.to_path_buf(),
        kind: EntryKind::File,
        size,
        modified: None,
    }
}

fn dir_entry(path: &str) -> FileEntry {
    FileEntry {
        relative_path: PathBuf::from(path),
        kind: EntryKind::Directory,
        size: 0,
        modified: None,
    }
}
