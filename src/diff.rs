use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use tokio::{sync::Semaphore, task::JoinSet};

use crate::{
    backend::{EntryKind, FileEntry, Manifest, SyncBackend},
    parallelism::worker_count,
    progress::PhaseProgress,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyncOperation {
    CreateDir { path: PathBuf },
    CreateFile { path: PathBuf },
    OverwriteFile { path: PathBuf },
    DeleteFile { path: PathBuf },
    DeleteDir { path: PathBuf },
}

impl SyncOperation {
    pub fn path(&self) -> &Path {
        match self {
            Self::CreateDir { path }
            | Self::CreateFile { path }
            | Self::OverwriteFile { path }
            | Self::DeleteFile { path }
            | Self::DeleteDir { path } => path,
        }
    }

    pub fn action_label(&self) -> String {
        match self {
            Self::CreateDir { .. } => colorize_label("[mkdir]", AnsiColor::Blue),
            Self::CreateFile { .. } => colorize_label("[create]", AnsiColor::Green),
            Self::OverwriteFile { .. } => colorize_label("[overwrite]", AnsiColor::Green),
            Self::DeleteFile { .. } => colorize_label("[rm]", AnsiColor::Red),
            Self::DeleteDir { .. } => colorize_label("[rmdir]", AnsiColor::Red),
        }
    }
}

enum AnsiColor {
    Blue,
    Green,
    Red,
}

impl AnsiColor {
    fn code(&self) -> &'static str {
        match self {
            Self::Blue => "34",
            Self::Green => "32",
            Self::Red => "31",
        }
    }
}

fn colorize_label(label: &str, color: AnsiColor) -> String {
    format!("\x1b[{}m{}\x1b[0m", color.code(), label)
}

#[derive(Default)]
pub struct PlanSummary {
    pub create_dirs: usize,
    pub create_files: usize,
    pub overwrite_files: usize,
    pub delete_files: usize,
    pub delete_dirs: usize,
    pub identical_files: usize,
}

#[derive(Default)]
pub struct SyncPlan {
    pub operations: Vec<SyncOperation>,
    pub identical_files: usize,
}

impl SyncPlan {
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }
}

pub async fn build_sync_plan(
    source_backend: Arc<dyn SyncBackend>,
    destination_backend: Arc<dyn SyncBackend>,
    source_manifest: &Manifest,
    destination_manifest: &Manifest,
    progress: Option<Arc<PhaseProgress>>,
) -> Result<SyncPlan> {
    let all_paths: Vec<PathBuf> = source_manifest
        .keys()
        .chain(destination_manifest.keys())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut operations = Vec::new();
    let mut deleted_directories = Vec::new();
    let semaphore = Arc::new(Semaphore::new(worker_count()));
    let mut comparisons = JoinSet::new();

    for (path_index, path) in all_paths.into_iter().enumerate() {
        if let Some(progress) = progress.as_ref() {
            progress.set_current("diff", &path);
        }

        if has_deleted_ancestor(&path, &deleted_directories) {
            if let Some(progress) = progress.as_ref() {
                progress.advance();
            }
            continue;
        }

        match (source_manifest.get(&path), destination_manifest.get(&path)) {
            (Some(source), None) => match source.kind {
                EntryKind::Directory => {
                    operations.push((path_index, 0, SyncOperation::CreateDir { path }))
                }
                EntryKind::File => {
                    operations.push((path_index, 0, SyncOperation::CreateFile { path }))
                }
            },
            (None, Some(destination)) => match destination.kind {
                EntryKind::Directory => {
                    deleted_directories.push(path.clone());
                    operations.push((path_index, 0, SyncOperation::DeleteDir { path }));
                }
                EntryKind::File => {
                    operations.push((path_index, 0, SyncOperation::DeleteFile { path }))
                }
            },
            (Some(source), Some(destination)) => {
                if source.kind != destination.kind {
                    match destination.kind {
                        EntryKind::Directory => {
                            deleted_directories.push(path.clone());
                            operations.push((
                                path_index,
                                0,
                                SyncOperation::DeleteDir { path: path.clone() },
                            ));
                        }
                        EntryKind::File => operations.push((
                            path_index,
                            0,
                            SyncOperation::DeleteFile { path: path.clone() },
                        )),
                    }

                    match source.kind {
                        EntryKind::Directory => {
                            operations.push((path_index, 1, SyncOperation::CreateDir { path }))
                        }
                        EntryKind::File => {
                            operations.push((path_index, 1, SyncOperation::CreateFile { path }))
                        }
                    }
                } else if source.kind == EntryKind::File {
                    let compare_progress = progress.clone();
                    let source_backend = source_backend.clone();
                    let destination_backend = destination_backend.clone();
                    let source = source.clone();
                    let destination = destination.clone();
                    let compare_path = path.clone();
                    let permit = semaphore
                        .clone()
                        .acquire_owned()
                        .await
                        .context("Failed to acquire diff worker")?;

                    comparisons.spawn(async move {
                        let _permit = permit;

                        if let Some(progress) = compare_progress.as_ref() {
                            progress.set_current("diff", &compare_path);
                        }

                        let differs = file_contents_differ(
                            source_backend.as_ref(),
                            destination_backend.as_ref(),
                            &source,
                            &destination,
                        )
                        .await;

                        (path_index, compare_path, differs)
                    });

                    continue;
                }
            }
            (None, None) => {}
        }

        if let Some(progress) = progress.as_ref() {
            progress.advance();
        }
    }

    let mut identical_files = 0;

    while let Some(result) = comparisons.join_next().await {
        let (path_index, path, differs) = result.context("Diff worker task failed")?;

        if differs? {
            operations.push((path_index, 0, SyncOperation::OverwriteFile { path }));
        } else {
            identical_files += 1;
        }

        if let Some(progress) = progress.as_ref() {
            progress.advance();
        }
    }

    operations
        .sort_unstable_by_key(|(path_index, operation_index, _)| (*path_index, *operation_index));

    Ok(SyncPlan {
        operations: operations
            .into_iter()
            .map(|(_, _, operation)| operation)
            .collect(),
        identical_files,
    })
}

pub fn summarize_plan(plan: &SyncPlan) -> PlanSummary {
    let mut summary = PlanSummary::default();

    summary.identical_files = plan.identical_files;

    for operation in &plan.operations {
        match operation {
            SyncOperation::CreateDir { .. } => summary.create_dirs += 1,
            SyncOperation::CreateFile { .. } => summary.create_files += 1,
            SyncOperation::OverwriteFile { .. } => summary.overwrite_files += 1,
            SyncOperation::DeleteFile { .. } => summary.delete_files += 1,
            SyncOperation::DeleteDir { .. } => summary.delete_dirs += 1,
        }
    }

    summary
}

pub fn render_plan(plan: &SyncPlan) -> String {
    let summary = summarize_plan(plan);
    let mut lines = vec![format!(
        "Planned changes: {} directories to create, {} files to create, {} files to overwrite, {} files to delete, {} directories to delete, {} identical files to skip",
        summary.create_dirs,
        summary.create_files,
        summary.overwrite_files,
        summary.delete_files,
        summary.delete_dirs,
        summary.identical_files
    )];

    for operation in &plan.operations {
        lines.push(format!(
            "{} {}",
            operation.action_label(),
            operation.path().display()
        ));
    }

    lines.join("\n")
}

async fn file_contents_differ(
    source_backend: &dyn SyncBackend,
    destination_backend: &dyn SyncBackend,
    source: &FileEntry,
    destination: &FileEntry,
) -> Result<bool> {
    if source.size != destination.size {
        return Ok(true);
    }

    if let (Some(source_modified), Some(destination_modified)) =
        (source.modified, destination.modified)
    {
        if source_modified == destination_modified {
            return Ok(false);
        }
    }

    let source_contents = source_backend.read_file(&source.relative_path).await?;
    let destination_contents = destination_backend
        .read_file(&destination.relative_path)
        .await?;

    Ok(Sha256::digest(source_contents) != Sha256::digest(destination_contents))
}

fn has_deleted_ancestor(path: &Path, deleted_directories: &[PathBuf]) -> bool {
    deleted_directories
        .iter()
        .any(|ancestor| path != ancestor && path.starts_with(ancestor))
}
