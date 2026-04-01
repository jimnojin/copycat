use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use dialoguer::Confirm;
use tokio::{sync::Semaphore, task::JoinSet};

use crate::{
    backend::SyncBackend,
    diff::SyncOperation,
    parallelism::worker_count,
    progress::{SyncProgress, SyncStepProgress},
};

pub fn confirm_plan(skip_confirmation: bool) -> Result<bool> {
    if skip_confirmation {
        return Ok(true);
    }
    println!();

    Confirm::new()
        .with_prompt("Apply these changes?")
        .default(false)
        .interact()
        .map_err(Into::into)
}

pub async fn execute_plan(
    operations: &[SyncOperation],
    source_backend: Arc<dyn SyncBackend>,
    destination_backend: Arc<dyn SyncBackend>,
) -> Result<()> {
    destination_backend.as_ref().ensure_root_dir().await?;

    let steps = build_execution_steps(operations);
    let progress = Arc::new(SyncProgress::new());

    execute_steps_sequential(
        steps
            .iter()
            .filter(|step| matches!(step, ExecutionStep::CreateDir(..))),
        source_backend.as_ref(),
        destination_backend.as_ref(),
        progress.as_ref(),
    )
    .await?;

    execute_steps_parallel(
        steps
            .iter()
            .filter(|step| {
                matches!(
                    step,
                    ExecutionStep::CreateFile(..) | ExecutionStep::OverwriteFile(..)
                )
            })
            .cloned()
            .collect(),
        source_backend.clone(),
        destination_backend.clone(),
        progress.clone(),
    )
    .await?;

    execute_steps_sequential(
        steps
            .iter()
            .filter(|step| matches!(step, ExecutionStep::DeleteFile(..))),
        source_backend.as_ref(),
        destination_backend.as_ref(),
        progress.as_ref(),
    )
    .await?;

    execute_steps_sequential(
        steps
            .iter()
            .filter(|step| matches!(step, ExecutionStep::DeleteDir(..))),
        source_backend.as_ref(),
        destination_backend.as_ref(),
        progress.as_ref(),
    )
    .await?;

    Ok(())
}

#[derive(Clone, Debug)]
enum ExecutionStep {
    CreateDir(PathBuf),
    CreateFile(PathBuf),
    OverwriteFile(PathBuf),
    DeleteFile(PathBuf),
    DeleteDir(PathBuf),
}

impl ExecutionStep {
    fn path(&self) -> &Path {
        match self {
            Self::CreateDir(path)
            | Self::CreateFile(path)
            | Self::OverwriteFile(path)
            | Self::DeleteFile(path)
            | Self::DeleteDir(path) => path,
        }
    }

    fn action_label(&self) -> &'static str {
        match self {
            Self::CreateDir(..) => "mkdir",
            Self::CreateFile(..) => "create",
            Self::OverwriteFile(..) => "overwrite",
            Self::DeleteFile(..) => "rm",
            Self::DeleteDir(..) => "rmdir",
        }
    }

    fn progress_units(&self) -> u64 {
        match self {
            Self::CreateFile(..) | Self::OverwriteFile(..) => 2,
            _ => 1,
        }
    }

    async fn execute(
        &self,
        source_backend: &dyn SyncBackend,
        destination_backend: &dyn SyncBackend,
        progress: &SyncStepProgress,
    ) -> Result<()> {
        match self {
            Self::CreateDir(path) => destination_backend.create_dir_all(path).await,
            Self::CreateFile(path) | Self::OverwriteFile(path) => {
                progress.set_stage("reading");
                let contents = source_backend.read_file(path).await?;
                progress.advance();
                progress.set_stage("writing");
                destination_backend.write_file(path, contents).await?;
                progress.advance();
                Ok(())
            }
            Self::DeleteFile(path) => destination_backend.remove_file(path).await,
            Self::DeleteDir(path) => destination_backend.remove_dir_all(path).await,
        }
    }
}

async fn execute_steps_sequential<'a, I>(
    steps: I,
    source_backend: &dyn SyncBackend,
    destination_backend: &dyn SyncBackend,
    progress: &SyncProgress,
) -> Result<()>
where
    I: IntoIterator<Item = &'a ExecutionStep>,
{
    for step in steps {
        let step_progress =
            progress.start_step(step.action_label(), step.path(), step.progress_units());
        match step
            .execute(source_backend, destination_backend, &step_progress)
            .await
        {
            Ok(()) => step_progress.finish(),
            Err(error) => {
                step_progress.fail();
                return Err(error);
            }
        }
    }

    Ok(())
}

async fn execute_steps_parallel(
    steps: Vec<ExecutionStep>,
    source_backend: Arc<dyn SyncBackend>,
    destination_backend: Arc<dyn SyncBackend>,
    progress: Arc<SyncProgress>,
) -> Result<()> {
    let semaphore = Arc::new(Semaphore::new(worker_count()));
    let mut workers = JoinSet::new();

    for step in steps {
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .context("Failed to acquire copy worker")?;
        let source_backend = source_backend.clone();
        let destination_backend = destination_backend.clone();
        let progress = progress.clone();
        let step_progress =
            progress.start_step(step.action_label(), step.path(), step.progress_units());

        workers.spawn(async move {
            let _permit = permit;
            let result = step
                .execute(
                    source_backend.as_ref(),
                    destination_backend.as_ref(),
                    &step_progress,
                )
                .await;

            if result.is_ok() {
                step_progress.finish();
            } else {
                step_progress.fail();
            }

            result
        });
    }

    while let Some(result) = workers.join_next().await {
        result.context("Copy worker task failed")??;
    }

    Ok(())
}

fn build_execution_steps(operations: &[SyncOperation]) -> Vec<ExecutionStep> {
    let mut create_dirs = operations
        .iter()
        .filter_map(|operation| match operation {
            SyncOperation::CreateDir { path } => Some(path.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    create_dirs.sort_by_key(|path| path.components().count());

    let mut delete_dirs = operations
        .iter()
        .filter_map(|operation| match operation {
            SyncOperation::DeleteDir { path } => Some(path.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    delete_dirs.sort_by_key(|path| std::cmp::Reverse(path.components().count()));

    create_dirs
        .into_iter()
        .map(ExecutionStep::CreateDir)
        .chain(operations.iter().filter_map(|operation| match operation {
            SyncOperation::CreateFile { path } => Some(ExecutionStep::CreateFile(path.clone())),
            SyncOperation::OverwriteFile { path } => {
                Some(ExecutionStep::OverwriteFile(path.clone()))
            }
            _ => None,
        }))
        .chain(operations.iter().filter_map(|operation| match operation {
            SyncOperation::DeleteFile { path } => Some(ExecutionStep::DeleteFile(path.clone())),
            _ => None,
        }))
        .chain(delete_dirs.into_iter().map(ExecutionStep::DeleteDir))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::build_execution_steps;
    use crate::diff::SyncOperation;

    #[test]
    fn orders_execution_steps_by_apply_phase() {
        let operations = vec![
            SyncOperation::DeleteDir {
                path: PathBuf::from("obsolete/deep"),
            },
            SyncOperation::CreateFile {
                path: PathBuf::from("files/second.txt"),
            },
            SyncOperation::CreateDir {
                path: PathBuf::from("alpha/beta"),
            },
            SyncOperation::DeleteFile {
                path: PathBuf::from("remove.txt"),
            },
            SyncOperation::CreateDir {
                path: PathBuf::from("alpha"),
            },
            SyncOperation::OverwriteFile {
                path: PathBuf::from("files/first.txt"),
            },
            SyncOperation::DeleteDir {
                path: PathBuf::from("obsolete"),
            },
        ];

        let rendered_steps = build_execution_steps(&operations)
            .into_iter()
            .map(|step| {
                (
                    step.action_label().to_owned(),
                    step.path().to_string_lossy().into_owned(),
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(
            rendered_steps,
            vec![
                ("mkdir".to_owned(), "alpha".to_owned()),
                ("mkdir".to_owned(), "alpha/beta".to_owned()),
                ("create".to_owned(), "files/second.txt".to_owned()),
                ("overwrite".to_owned(), "files/first.txt".to_owned()),
                ("rm".to_owned(), "remove.txt".to_owned()),
                ("rmdir".to_owned(), "obsolete/deep".to_owned()),
                ("rmdir".to_owned(), "obsolete".to_owned()),
            ]
        );
    }
}
