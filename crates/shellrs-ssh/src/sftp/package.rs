//! Installing an OpenWrt package (`.ipk` by `opkg`, `.apk` by `apk`) on
//! the server, from the file panes' right-click menu: a package already
//! there is installed where it is; a local one is uploaded to `/tmp`
//! first and removed afterwards. The install runs over an exec channel
//! on the file connection, in SFTP and SCP mode alike, and what it
//! printed is given back whole for the user to read.

use super::{RemotePath, client::RemoteClient, client::RemoteFs as _};
use anyhow::Result;
use std::{path::PathBuf, time::Duration};

/// Where the package to install is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageSource {
    /// Already on the server; installed in place and left there.
    Remote(RemotePath),
    /// On this computer; uploaded to the server's `/tmp` for the install
    /// and removed from there afterwards.
    Local(PathBuf),
}

/// How an install went, with everything the installer printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageOutcome {
    pub status: PackageStatus,
    /// The installer's own words, standard error included; empty when
    /// there was no installer to run.
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageStatus {
    Installed,
    /// The installer ran and refused, or the upload to `/tmp` failed.
    Failed,
    /// The server has no such installer (`opkg` or `apk`).
    NoTool(&'static str),
}

/// The installer a package name calls for: `opkg` for `.ipk`, `apk` for
/// `.apk`, whatever case the extension is in. `None` for anything else,
/// which the menu does not offer to install.
pub fn package_tool(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    if extension.eq_ignore_ascii_case("ipk") {
        Some("opkg")
    } else if extension.eq_ignore_ascii_case("apk") {
        Some("apk")
    } else {
        None
    }
}

/// The command that installs `path` with `tool`.
fn install_command(tool: &str, word: &str) -> String {
    match tool {
        "apk" => format!("apk add --allow-untrusted {word}"),
        _ => format!("opkg install {word}"),
    }
}

/// Install `source` on `client`'s server.
pub async fn install(client: &RemoteClient, source: &PackageSource) -> Result<PackageOutcome> {
    let name = match source {
        PackageSource::Remote(path) => path.file_name().to_string(),
        PackageSource::Local(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let Some(tool) = package_tool(&name) else {
        return Ok(PackageOutcome {
            status: PackageStatus::Failed,
            output: format!("{name} is not an .ipk or .apk package"),
        });
    };
    // Asked first, so a server without the tool says so plainly instead
    // of an upload to /tmp going nowhere.
    let (code, _) = client
        .exec(&format!("command -v {tool}"), Duration::from_secs(30))
        .await?;
    if code != 0 {
        return Ok(PackageOutcome {
            status: PackageStatus::NoTool(tool),
            output: String::new(),
        });
    }
    let (path, temporary) = match source {
        PackageSource::Remote(path) => (path.clone(), false),
        PackageSource::Local(local) => {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|at| at.as_nanos())
                .unwrap_or_default();
            let path = RemotePath::new(format!("/tmp/shellrs-{stamp}-{name}"))?;
            match upload(client, local, &path).await {
                Ok(()) => (path, true),
                Err(error) => {
                    return Ok(PackageOutcome {
                        status: PackageStatus::Failed,
                        output: format!("{error:#}"),
                    });
                }
            }
        }
    };
    let outcome = async {
        let command = install_command(tool, &client.word(path.as_str())?);
        let (code, output) = client.exec(&command, Duration::from_secs(600)).await?;
        Ok::<_, anyhow::Error>(PackageOutcome {
            status: if code == 0 {
                PackageStatus::Installed
            } else {
                PackageStatus::Failed
            },
            output: decode(client, &output),
        })
    }
    .await;
    if temporary {
        // The copy in /tmp was ours; the package it came from is not
        // touched, and a remote package is never removed.
        let _ = client.remove(&path).await;
    }
    outcome
}

/// Copy the local file at `local` to `path` on the server, whole.
async fn upload(client: &RemoteClient, local: &PathBuf, path: &RemotePath) -> Result<()> {
    let bytes = tokio::fs::read(local).await?;
    let handle = client.open_replace(path).await?;
    let written = async {
        let mut offset = 0u64;
        for chunk in bytes.chunks(256 * 1024) {
            client.write(&handle, offset, chunk.to_vec()).await?;
            offset += chunk.len() as u64;
        }
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let closed = client.close(&handle).await;
    written.and(closed)
}

/// Installer output as text in the host's encoding.
fn decode(client: &RemoteClient, bytes: &[u8]) -> String {
    match client.charset().encoding() {
        None => String::from_utf8_lossy(bytes).into_owned(),
        Some(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packages_have_a_tool() {
        assert_eq!(package_tool("luci-app.ipk"), Some("opkg"));
        assert_eq!(package_tool("luci-app.IPK"), Some("opkg"));
        assert_eq!(package_tool("luci-app.apk"), Some("apk"));
        assert_eq!(package_tool("luci-app.Apk"), Some("apk"));
        assert_eq!(package_tool("notes.txt"), None);
        assert_eq!(package_tool("ipk"), None);
        assert_eq!(package_tool("archive.tar.gz"), None);
    }

    #[test]
    fn the_install_commands() {
        assert_eq!(
            install_command("opkg", "'/tmp/a b.ipk'"),
            "opkg install '/tmp/a b.ipk'"
        );
        assert_eq!(
            install_command("apk", "'/tmp/a.apk'"),
            "apk add --allow-untrusted '/tmp/a.apk'"
        );
    }
}
