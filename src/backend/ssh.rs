use std::{
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use ssh2::{ErrorCode, Session, Sftp};
use tokio::task;

use crate::{path_spec::SshPath, progress::PhaseProgress};

use super::{EntryKind, FileEntry, Manifest, SyncBackend, should_ignore_path};

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

pub struct SshBackend {
    remote: SshPath,
    password: String,
}

impl SshBackend {
    pub fn new(remote: SshPath, password: String) -> Self {
        Self { remote, password }
    }
}

#[async_trait]
impl SyncBackend for SshBackend {
    fn label(&self) -> String {
        self.remote.to_string()
    }

    async fn collect_manifest(
        &self,
        allow_missing_root: bool,
        ignored_dirs: &[PathBuf],
        progress: Option<Arc<PhaseProgress>>,
    ) -> Result<Manifest> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let ignored_dirs = ignored_dirs.to_vec();

        task::spawn_blocking(move || {
            collect_manifest_blocking(
                &remote,
                &password,
                allow_missing_root,
                &ignored_dirs,
                progress,
            )
        })
        .await
        .context("SSH manifest task failed")?
    }

    async fn ensure_root_dir(&self) -> Result<()> {
        let remote = self.remote.clone();
        let password = self.password.clone();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            ensure_remote_dir_exists(&sftp, &remote.path)
        })
        .await
        .context("SSH root creation task failed")?
    }

    async fn create_dir_all(&self, relative_path: &Path) -> Result<()> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let relative_path = relative_path.to_path_buf();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            let absolute_path = join_remote_path(&remote.path, &relative_path);
            ensure_remote_dir_exists(&sftp, &absolute_path)
        })
        .await
        .context("SSH directory creation task failed")?
    }

    async fn read_file(&self, relative_path: &Path) -> Result<Vec<u8>> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let relative_path = relative_path.to_path_buf();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            let absolute_path = join_remote_path(&remote.path, &relative_path);
            let mut file = sftp.open(&absolute_path).with_context(|| {
                format!("Failed to open remote file {}", absolute_path.display())
            })?;
            let mut buffer = Vec::new();
            file.read_to_end(&mut buffer).with_context(|| {
                format!("Failed to read remote file {}", absolute_path.display())
            })?;
            Ok(buffer)
        })
        .await
        .context("SSH file read task failed")?
    }

    async fn write_file(&self, relative_path: &Path, contents: Vec<u8>) -> Result<()> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let relative_path = relative_path.to_path_buf();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            let absolute_path = join_remote_path(&remote.path, &relative_path);
            if let Some(parent) = absolute_path.parent() {
                ensure_remote_dir_exists(&sftp, parent)?;
            }
            let mut file = sftp.create(&absolute_path).with_context(|| {
                format!("Failed to create remote file {}", absolute_path.display())
            })?;
            file.write_all(&contents).with_context(|| {
                format!("Failed to write remote file {}", absolute_path.display())
            })?;
            Ok(())
        })
        .await
        .context("SSH file write task failed")?
    }

    async fn remove_file(&self, relative_path: &Path) -> Result<()> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let relative_path = relative_path.to_path_buf();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            let absolute_path = join_remote_path(&remote.path, &relative_path);
            match sftp.unlink(&absolute_path) {
                Ok(()) => Ok(()),
                Err(error) if is_not_found_error(&error) => Ok(()),
                Err(error) => Err(error).with_context(|| {
                    format!("Failed to delete remote file {}", absolute_path.display())
                }),
            }
        })
        .await
        .context("SSH file delete task failed")?
    }

    async fn remove_dir_all(&self, relative_path: &Path) -> Result<()> {
        let remote = self.remote.clone();
        let password = self.password.clone();
        let relative_path = relative_path.to_path_buf();

        task::spawn_blocking(move || {
            let (_session, sftp) = connect_sftp(&remote, &password)?;
            let absolute_path = join_remote_path(&remote.path, &relative_path);
            remove_remote_dir_all(&sftp, &absolute_path)
        })
        .await
        .context("SSH directory delete task failed")?
    }
}

fn collect_manifest_blocking(
    remote: &SshPath,
    password: &str,
    allow_missing_root: bool,
    ignored_dirs: &[PathBuf],
    progress: Option<Arc<PhaseProgress>>,
) -> Result<Manifest> {
    let (_session, sftp) = connect_sftp(remote, password)?;
    match sftp.stat(&remote.path) {
        Ok(stat) => {
            if entry_kind_from_stat(&stat) != Some(EntryKind::Directory) {
                bail!("Remote path {} is not a directory", remote);
            }
        }
        Err(error) if allow_missing_root && is_not_found_error(&error) => {
            return Ok(Manifest::new());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Failed to inspect remote root {}", remote));
        }
    }

    let mut manifest = Manifest::new();
    let mut directories = vec![remote.path.clone()];

    while let Some(directory) = directories.pop() {
        let entries = sftp
            .readdir(&directory)
            .with_context(|| format!("Failed to list remote directory {}", directory.display()))?;
        let entries = entries
            .into_iter()
            .filter(|(absolute_path, _)| match absolute_path.file_name() {
                Some(name) => name != "." && name != "..",
                None => false,
            })
            .collect::<Vec<_>>();

        if let Some(progress) = progress.as_ref() {
            progress.add_total(entries.len());
        }

        for (absolute_path, stat) in entries {
            let relative_path = absolute_path
                .strip_prefix(&remote.path)
                .context("Failed to derive remote relative path")?
                .to_path_buf();
            if relative_path.as_os_str().is_empty() {
                continue;
            }

            if let Some(progress) = progress.as_ref() {
                progress.set_current("scan", &relative_path);
            }

            if should_ignore_path(&relative_path, ignored_dirs) {
                if let Some(progress) = progress.as_ref() {
                    progress.advance();
                }
                continue;
            }

            match entry_kind_from_stat(&stat) {
                Some(EntryKind::Directory) => {
                    manifest.insert(
                        relative_path.clone(),
                        FileEntry {
                            relative_path: relative_path.clone(),
                            kind: EntryKind::Directory,
                            size: 0,
                            modified: stat
                                .mtime
                                .map(|mtime| UNIX_EPOCH + Duration::from_secs(mtime)),
                        },
                    );
                    directories.push(absolute_path);
                }
                Some(EntryKind::File) => {
                    manifest.insert(
                        relative_path.clone(),
                        FileEntry {
                            relative_path,
                            kind: EntryKind::File,
                            size: stat.size.unwrap_or(0),
                            modified: stat
                                .mtime
                                .map(|mtime| UNIX_EPOCH + Duration::from_secs(mtime)),
                        },
                    );
                }
                None => {}
            }

            if let Some(progress) = progress.as_ref() {
                progress.advance();
            }
        }
    }

    Ok(manifest)
}

fn connect_sftp(remote: &SshPath, password: &str) -> Result<(Session, Sftp)> {
    let tcp_stream = TcpStream::connect(format!("{}:22", remote.host))
        .with_context(|| format!("Failed to connect to {}", remote.host))?;
    let mut session = Session::new().context("Failed to create SSH session")?;
    session.set_tcp_stream(tcp_stream);
    session.handshake().context("SSH handshake failed")?;
    session
        .userauth_password(&remote.username, password)
        .with_context(|| {
            format!(
                "Password authentication failed for {}",
                remote.endpoint_key()
            )
        })?;

    if !session.authenticated() {
        bail!("SSH authentication failed for {}", remote.endpoint_key());
    }

    let sftp = session.sftp().context("Failed to create SFTP session")?;
    Ok((session, sftp))
}

fn ensure_remote_dir_exists(sftp: &Sftp, absolute_path: &Path) -> Result<()> {
    let mut current = PathBuf::new();

    for component in absolute_path.components() {
        current.push(component.as_os_str());
        if current.as_os_str().is_empty() || current == Path::new("/") {
            continue;
        }

        match sftp.stat(&current) {
            Ok(stat) => {
                if entry_kind_from_stat(&stat) != Some(EntryKind::Directory) {
                    bail!(
                        "Remote path {} exists but is not a directory",
                        current.display()
                    );
                }
            }
            Err(error) if is_not_found_error(&error) => {
                sftp.mkdir(&current, 0o755).with_context(|| {
                    format!("Failed to create remote directory {}", current.display())
                })?;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Failed to inspect remote directory {}", current.display())
                });
            }
        }
    }

    Ok(())
}

fn remove_remote_dir_all(sftp: &Sftp, absolute_path: &Path) -> Result<()> {
    match sftp.stat(absolute_path) {
        Ok(stat) => match entry_kind_from_stat(&stat) {
            Some(EntryKind::Directory) => {
                for (child_path, _) in sftp.readdir(absolute_path).with_context(|| {
                    format!(
                        "Failed to list remote directory {}",
                        absolute_path.display()
                    )
                })? {
                    let Some(name) = child_path.file_name() else {
                        continue;
                    };
                    if name == "." || name == ".." {
                        continue;
                    }
                    remove_remote_dir_all(sftp, &child_path)?;
                }
                sftp.rmdir(absolute_path).with_context(|| {
                    format!(
                        "Failed to remove remote directory {}",
                        absolute_path.display()
                    )
                })?;
                Ok(())
            }
            Some(EntryKind::File) => {
                sftp.unlink(absolute_path).with_context(|| {
                    format!("Failed to remove remote file {}", absolute_path.display())
                })?;
                Ok(())
            }
            None => Ok(()),
        },
        Err(error) if is_not_found_error(&error) => Ok(()),
        Err(error) => Err(error)
            .with_context(|| format!("Failed to inspect remote path {}", absolute_path.display())),
    }
}

fn entry_kind_from_stat(stat: &ssh2::FileStat) -> Option<EntryKind> {
    let permissions = stat.perm?;
    match permissions & S_IFMT {
        S_IFDIR => Some(EntryKind::Directory),
        S_IFREG => Some(EntryKind::File),
        _ => None,
    }
}

fn join_remote_path(root: &Path, relative_path: &Path) -> PathBuf {
    if relative_path.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative_path)
    }
}

fn is_not_found_error(error: &ssh2::Error) -> bool {
    matches!(error.code(), ErrorCode::SFTP(2))
}
