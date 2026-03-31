use std::{fmt, path::PathBuf, str::FromStr};

use anyhow::{Result, anyhow, bail};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SshPath {
    pub username: String,
    pub host: String,
    pub path: PathBuf,
}

impl SshPath {
    pub fn endpoint_key(&self) -> String {
        format!("{}@{}", self.username, self.host)
    }
}

impl fmt::Display for SshPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}:{}", self.username, self.host, self.path.display())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathSpec {
    Local(PathBuf),
    Ssh(SshPath),
}

impl PathSpec {
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Ssh(_))
    }

    pub fn remote(&self) -> Option<&SshPath> {
        match self {
            Self::Ssh(remote) => Some(remote),
            Self::Local(_) => None,
        }
    }
}

impl FromStr for PathSpec {
    type Err = anyhow::Error;

    fn from_str(input: &str) -> Result<Self> {
        if let Some(spec) = parse_remote_path(input)? {
            return Ok(Self::Ssh(spec));
        }

        Ok(Self::Local(PathBuf::from(input)))
    }
}

fn parse_remote_path(input: &str) -> Result<Option<SshPath>> {
    let Some(colon_index) = input.find(':') else {
        return Ok(None);
    };
    let Some(at_index) = input.find('@') else {
        return Ok(None);
    };

    if at_index > colon_index {
        return Ok(None);
    }

    let username = &input[..at_index];
    let host = &input[at_index + 1..colon_index];
    let path = &input[colon_index + 1..];

    if username.is_empty() || host.is_empty() || path.is_empty() {
        bail!("SSH paths must use the format <username>@<host>:/path/to/folder");
    }

    if !path.starts_with('/') {
        return Err(anyhow!(
            "Remote SSH paths must start with '/' and use <username>@<host>:/path/to/folder"
        ));
    }

    Ok(Some(SshPath {
        username: username.to_string(),
        host: host.to_string(),
        path: PathBuf::from(path),
    }))
}

#[cfg(test)]
mod tests {
    use super::{PathSpec, SshPath};
    use std::path::PathBuf;

    #[test]
    fn parses_local_path() {
        let spec: PathSpec = "./example".parse().unwrap();
        assert_eq!(spec, PathSpec::Local(PathBuf::from("./example")));
    }

    #[test]
    fn parses_remote_path() {
        let spec: PathSpec = "john@example.com:/srv/data".parse().unwrap();
        assert_eq!(
            spec,
            PathSpec::Ssh(SshPath {
                username: "john".into(),
                host: "example.com".into(),
                path: PathBuf::from("/srv/data"),
            })
        );
    }

    #[test]
    fn rejects_remote_path_without_absolute_directory() {
        let error = "john@example.com:relative/path"
            .parse::<PathSpec>()
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Remote SSH paths must start with '/'")
        );
    }
}
