//! 历史命令: the right sidebar's tool that lists the commands run on the
//! host of the terminal in front, the newest first, each once. First the
//! 本机记录: the last twenty run in ShellRS's own terminals on that host,
//! kept on this computer (see [`local`]), so a host whose shell keeps no
//! history, or loses it with the connection (a router's ash), still has
//! them. Then the history file of the host's login shell (bash, zsh,
//! fish or ash), read over the SSH terminal's own connection, the
//! commands the 本机记录 already holds left out. A click puts one on the
//! terminal's input line; 执行 runs it there.

mod history_panel;
mod local;
mod model;
mod reading;

pub use history_panel::HistoryPanel;
pub use local::LocalHistory;
