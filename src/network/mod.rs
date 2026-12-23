//! 应用 › 网络: how ShellRS's own requests reach the network (issue #204).
//! Sync's WebDAV and S3 go through one [`AppProxy`]. Connections to hosts
//! do not: each host has its own 连接方式.

mod dialog;
mod model;
mod password;
mod proxy;

pub use dialog::{ProxyForm, ProxySaved, ProxyTester, open_proxy_dialog};
pub use model::{NetworkSettings, ProxyMode, ProxyProtocol, ProxyServer, ProxyServerError};
pub use password::{InMemoryProxyPassword, KeychainProxyPassword, ProxyPasswordStore};
pub use proxy::{AppProxy, check_proxy};
