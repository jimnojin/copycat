use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::fs;

use super::{EntryKind, FileEntry, Manifest, SyncBackend, should_ignore_path};
use crate::progress::PhaseProgress;

pub struct LocalBackend {
    root: PathBuf,
}

impl LocalBackend {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn absolute_path(&self, relative_path: &Path) -> PathBuf {
        if relative_path.as_os_str().is_empty() {
            return self.root.clone();
        }

        self.root.join(relative_path)
    }
}

#[async_trait]
impl SyncBackend for LocalBackend {
    fn label(&self) -> String {
        self.root.display().to_string()
    }

    async fn collect_manifest(
        &self,
        allow_missing_root: bool,
        ignored_dirs: &[PathBuf],
        progress: Option<Arc<PhaseProgress>>,
    ) -> Result<Manifest> {
        let root_metadata = match fs::metadata(&self.root).await {
            Ok(metadata) => metadata,
            Err(error) if allow_missing_root && error.kind() == ErrorKind::NotFound => {
                return Ok(Manifest::new());
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Failed to read local path {}", self.root.display()));
            }
        };

        if !root_metadata.is_dir() {
            bail!("Local path {} is not a directory", self.root.display());
        }

        let mut manifest = Manifest::new();
        let mut directories = vec![self.root.clone()];

        while let Some(directory) = directories.pop() {
            let mut entries = fs::read_dir(&directory)
                .await
                .with_context(|| format!("Failed to list {}", directory.display()))?;
            let mut buffered_entries = Vec::new();

            while let Some(entry) = entries.next_entry().await? {
                buffered_entries.push((entry.path(), entry.metadata().await?));
            }

            if let Some(progress) = progress.as_ref() {
                progress.add_total(buffered_entries.len());
            }

            for (path, metadata) in buffered_entries {
                let relative_path = path
                    .strip_prefix(&self.root)
                    .context("Failed to derive relative path")?
                    .to_path_buf();

                if let Some(progress) = progress.as_ref() {
                    progress.set_current("scan", &relative_path);
                }

                if should_ignore_path(&relative_path, ignored_dirs) {
                    if let Some(progress) = progress.as_ref() {
                        progress.advance();
                    }
                    continue;
                }

                if metadata.is_dir() {
                    manifest.insert(
                        relative_path.clone(),
                        FileEntry {
                            relative_path: relative_path.clone(),
                            kind: EntryKind::Directory,
                            size: 0,
                            modified: metadata.modified().ok(),
                        },
                    );
                    directories.push(path);
                } else if metadata.is_file() {
                    manifest.insert(
                        relative_path.clone(),
                        FileEntry {
                            relative_path,
                            kind: EntryKind::File,
                            size: metadata.len(),
                            modified: metadata.modified().ok(),
                        },
                    );
                }

                if let Some(progress) = progress.as_ref() {
                    progress.advance();
                }
            }
        }

        Ok(manifest)
    }

    async fn ensure_root_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.root)
            .await
            .with_context(|| format!("Failed to create {}", self.root.display()))?;
        Ok(())
    }

    async fn create_dir_all(&self, relative_path: &Path) -> Result<()> {
        let absolute_path = self.absolute_path(relative_path);
        fs::create_dir_all(&absolute_path)
            .await
            .with_context(|| format!("Failed to create {}", absolute_path.display()))?;
        Ok(())
    }

    async fn read_file(&self, relative_path: &Path) -> Result<Vec<u8>> {
        let absolute_path = self.absolute_path(relative_path);
        fs::read(&absolute_path)
            .await
            .with_context(|| format!("Failed to read {}", absolute_path.display()))
    }

    async fn write_file(&self, relative_path: &Path, contents: Vec<u8>) -> Result<()> {
        let absolute_path = self.absolute_path(relative_path);
        if let Some(parent) = absolute_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&absolute_path, contents)
            .await
            .with_context(|| format!("Failed to write {}", absolute_path.display()))?;
        Ok(())
    }

    async fn remove_file(&self, relative_path: &Path) -> Result<()> {
        let absolute_path = self.absolute_path(relative_path);
        match fs::remove_file(&absolute_path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(error).with_context(|| format!("Failed to remove {}", absolute_path.display()))
            }
        }
    }

    async fn remove_dir_all(&self, relative_path: &Path) -> Result<()> {
        let absolute_path = self.absolute_path(relative_path);
        match fs::remove_dir_all(&absolute_path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(error).with_context(|| format!("Failed to remove {}", absolute_path.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use tempfile::tempdir;
    use tokio::fs;

    use super::LocalBackend;
    use crate::backend::SyncBackend;
    use crate::progress::PhaseProgress;

    #[tokio::test]
    async fn skips_ignored_directories_and_their_contents() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("keep")).await.unwrap();
        fs::create_dir_all(temp.path().join("ignore/me"))
            .await
            .unwrap();
        fs::write(temp.path().join("keep/file.txt"), b"keep")
            .await
            .unwrap();
        fs::write(temp.path().join("ignore/me/file.txt"), b"skip")
            .await
            .unwrap();

        let backend = LocalBackend::new(temp.path().to_path_buf());
        let manifest = backend
            .collect_manifest(
                false,
                &[PathBuf::from("ignore")],
                Some(Arc::new(PhaseProgress::new(0))),
            )
            .await
            .unwrap();

        assert!(manifest.contains_key(&PathBuf::from("keep")));
        assert!(manifest.contains_key(&PathBuf::from("keep/file.txt")));
        assert!(!manifest.contains_key(&PathBuf::from("ignore")));
        assert!(!manifest.contains_key(&PathBuf::from("ignore/me")));
        assert!(!manifest.contains_key(&PathBuf::from("ignore/me/file.txt")));
    }
}
