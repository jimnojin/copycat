use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Result;
use async_trait::async_trait;
use copycat::{
    backend::{EntryKind, FileEntry, Manifest, SyncBackend},
    diff::{
        CompareMode, CompareOptions, SyncOperation, SyncPlan, build_sync_plan,
        render_comparison_overview, render_plan,
    },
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
        CompareOptions::default(),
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
        CompareOptions::default(),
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
        CompareOptions::default(),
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
        CompareOptions::default(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 1);
    assert!(plan.operations.is_empty());
}

#[tokio::test]
async fn hybrid_mode_skips_large_files_when_unsampled_bytes_differ() {
    let path = PathBuf::from("large.bin");
    let source_contents = sampled_gap_fixture(1_048_576, 200_000, b'a');
    let destination_contents = sampled_gap_fixture(1_048_576, 200_000, b'b');
    let source_manifest =
        manifest_with_entries(vec![file_entry(&path, source_contents.len() as u64)]);
    let destination_manifest =
        manifest_with_entries(vec![file_entry(&path, destination_contents.len() as u64)]);

    let plan = build_sync_plan(
        Arc::new(MockBackend::new(
            "source",
            HashMap::from([(path.clone(), source_contents)]),
        )),
        Arc::new(MockBackend::new(
            "destination",
            HashMap::from([(path.clone(), destination_contents)]),
        )),
        &source_manifest,
        &destination_manifest,
        CompareOptions {
            mode: CompareMode::Hybrid,
            large_file_threshold: 512 * 1024,
        },
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 1);
    assert!(plan.operations.is_empty());
}

#[tokio::test]
async fn hybrid_mode_uses_exact_compare_below_threshold() {
    let path = PathBuf::from("large.bin");
    let source_contents = sampled_gap_fixture(1_048_576, 200_000, b'a');
    let destination_contents = sampled_gap_fixture(1_048_576, 200_000, b'b');
    let source_manifest =
        manifest_with_entries(vec![file_entry(&path, source_contents.len() as u64)]);
    let destination_manifest =
        manifest_with_entries(vec![file_entry(&path, destination_contents.len() as u64)]);

    let plan = build_sync_plan(
        Arc::new(MockBackend::new(
            "source",
            HashMap::from([(path.clone(), source_contents)]),
        )),
        Arc::new(MockBackend::new(
            "destination",
            HashMap::from([(path.clone(), destination_contents)]),
        )),
        &source_manifest,
        &destination_manifest,
        CompareOptions {
            mode: CompareMode::Hybrid,
            large_file_threshold: 2 * 1024 * 1024,
        },
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(plan.operations, vec![SyncOperation::OverwriteFile { path }]);
}

#[tokio::test]
async fn exact_mode_overwrites_large_files_when_unsampled_bytes_differ() {
    let path = PathBuf::from("large.bin");
    let source_contents = sampled_gap_fixture(1_048_576, 200_000, b'a');
    let destination_contents = sampled_gap_fixture(1_048_576, 200_000, b'b');
    let source_manifest =
        manifest_with_entries(vec![file_entry(&path, source_contents.len() as u64)]);
    let destination_manifest =
        manifest_with_entries(vec![file_entry(&path, destination_contents.len() as u64)]);

    let plan = build_sync_plan(
        Arc::new(MockBackend::new(
            "source",
            HashMap::from([(path.clone(), source_contents)]),
        )),
        Arc::new(MockBackend::new(
            "destination",
            HashMap::from([(path.clone(), destination_contents)]),
        )),
        &source_manifest,
        &destination_manifest,
        CompareOptions {
            mode: CompareMode::Exact,
            large_file_threshold: 512 * 1024,
        },
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(plan.operations, vec![SyncOperation::OverwriteFile { path }]);
}

#[tokio::test]
async fn hybrid_mode_overwrites_large_files_when_sampled_bytes_differ() {
    let path = PathBuf::from("large.bin");
    let source_contents = sampled_gap_fixture(1_048_576, 1024, b'a');
    let destination_contents = sampled_gap_fixture(1_048_576, 1024, b'b');
    let source_manifest =
        manifest_with_entries(vec![file_entry(&path, source_contents.len() as u64)]);
    let destination_manifest =
        manifest_with_entries(vec![file_entry(&path, destination_contents.len() as u64)]);

    let plan = build_sync_plan(
        Arc::new(MockBackend::new(
            "source",
            HashMap::from([(path.clone(), source_contents)]),
        )),
        Arc::new(MockBackend::new(
            "destination",
            HashMap::from([(path.clone(), destination_contents)]),
        )),
        &source_manifest,
        &destination_manifest,
        CompareOptions {
            mode: CompareMode::Hybrid,
            large_file_threshold: 512 * 1024,
        },
        None,
    )
    .await
    .unwrap();

    assert_eq!(plan.identical_files, 0);
    assert_eq!(plan.operations, vec![SyncOperation::OverwriteFile { path }]);
}

#[test]
fn renders_comparison_overview_with_file_counts() {
    let plan = SyncPlan {
        operations: vec![
            SyncOperation::CreateDir {
                path: PathBuf::from("nested"),
            },
            SyncOperation::CreateFile {
                path: PathBuf::from("nested/new.txt"),
            },
            SyncOperation::OverwriteFile {
                path: PathBuf::from("nested/existing.txt"),
            },
            SyncOperation::DeleteFile {
                path: PathBuf::from("stale.txt"),
            },
            SyncOperation::DeleteDir {
                path: PathBuf::from("obsolete"),
            },
        ],
        identical_files: 4,
    };

    assert_eq!(
        render_comparison_overview(&plan),
        "Comparison overview:\n\t- 1 files to create\n\t- 1 files to overwrite\n\t- 1 files to delete\n\t- 4 files are already the same"
    );
}

#[test]
fn renders_plan_as_operation_list() {
    let plan = SyncPlan {
        operations: vec![
            SyncOperation::CreateDir {
                path: PathBuf::from("nested"),
            },
            SyncOperation::CreateFile {
                path: PathBuf::from("nested/new.txt"),
            },
        ],
        identical_files: 0,
    };

    let rendered = render_plan(&plan);

    assert!(rendered.starts_with("Planned operations:\n"));
    assert!(rendered.contains("nested"));
    assert!(rendered.contains("nested/new.txt"));
    assert!(rendered.ends_with(
        "\n\nComparison overview:\n\t- 1 files to create\n\t- 0 files to overwrite\n\t- 0 files to delete\n\t- 0 files are already the same"
    ));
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

fn sampled_gap_fixture(size: usize, offset: usize, value: u8) -> Vec<u8> {
    let mut contents = vec![b'x'; size];
    contents[offset] = value;
    contents
}
