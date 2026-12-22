use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Placement, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelControl, PanelEvent},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::layout::RightPage;
use super::local_shells::LocalShells;
use super::title_bar::FixedRem;
use crate::app::{
    CatalogIcon, NewLocalTerminal, NewSavedTerminal, NewTerminalGroup, OpenStatus, STATUS_ICON,
    ToggleCredentialList, ToggleForwardList, ToggleHostList, ToggleTool, ToolKind,
};
use crate::credential::CredentialPanel;
use crate::docker::{Container, DockerObject, DockerPanel, ObjectSummary};
use crate::forward::ForwardPanel;
use crate::gpu::GpuPanel;
use crate::history::HistoryPanel;
use crate::host::{
    HostId, HostOs, HostPanel, HostStore, SavedTerminalId, SnippetCategoryId, SnippetNode,
    import_export_menu_items,
};
use crate::i18n::t;
use crate::kubernetes::{KubernetesCommand, KubernetesPanel};
use crate::monitor::{MonitorDetail, MonitorPanel};
use crate::netstat::NetstatPanel;
use crate::processes::{Process, ProcessDetails, ProcessPanel, ProcessSort};
use crate::project::ProjectPanel;
use crate::services::{Service, ServicePanel};
use crate::settings::CompactMode;
use crate::snippets::SnippetPanel;
use crate::terminal::{ExecTarget, LocalTerminalId, RemoteTerminalId, TerminalView};
use crate::tmux::{TmuxPanel, TmuxTable};

impl ToolKind {
    /// Whether the tool runs commands or SFTP on a channel of its own beside
    /// the terminal, which a terminal a bastion host opened cannot have.
    /// Command snippets only type into the terminal.
    pub fn runs_commands(self) -> bool {
        !matches!(self, ToolKind::Snippets | ToolKind::Projects)
    }

    /// The tools beside a local terminal, in the switch's order: the ones it
    /// shares with remote terminals where they are there by default,
    /// 命令片段 first and 文件 third, so nothing moves between the two; 项目,
    /// its own, between. The order dragged in 侧栏功能 is the remote
    /// terminals' alone: this one stays.
    pub const LOCAL: [ToolKind; 3] = [ToolKind::Snippets, ToolKind::Projects, ToolKind::Files];

    /// Whether the tool goes with local terminals alone, none beside a
    /// remote one.
    pub fn local_only(self) -> bool {
        matches!(self, ToolKind::Projects)
    }

    /// Whether the tool works on a host running `os`. A host not identified
    /// yet gets every tool, and is told if one cannot work there.
    pub fn works_on(self, os: Option<HostOs>) -> bool {
        match self {
            ToolKind::Services
            | ToolKind::Processes
            | ToolKind::Connections
            | ToolKind::Monitor
            | ToolKind::Gpu => os.is_none_or(HostOs::is_linux),
            ToolKind::Snippets | ToolKind::Files | ToolKind::Projects => true,
            // Wherever `sh` runs `docker`, `kubectl` or `tmux`: Linux, and a
            // Mac with Docker Desktop, kubectl or tmux; and bash's history
            // file wherever `sh` reads it.
            ToolKind::Docker | ToolKind::Kubernetes | ToolKind::Tmux | ToolKind::History => {
                os != Some(HostOs::Windows)
            }
        }
    }

    /// The id of the tool's button in the switch.
    fn button_id(self) -> &'static str {
        match self {
            ToolKind::Snippets => "tool-snippets",
            ToolKind::History => "tool-history",
            ToolKind::Files => "tool-files",
            ToolKind::Tmux => "tool-tmux",
            ToolKind::Docker => "tool-docker",
            ToolKind::Kubernetes => "tool-kubernetes",
            ToolKind::Services => "tool-services",
            ToolKind::Processes => "tool-processes",
            ToolKind::Connections => "tool-connections",
            ToolKind::Monitor => "tool-monitor",
            ToolKind::Gpu => "tool-gpu",
            ToolKind::Projects => "tool-projects",
        }
    }
}

/// The SSH terminal the right sidebar works on, and its host as the
/// terminal took it.
#[derive(Clone, PartialEq)]
pub struct ToolTerminal {
    pub id: RemoteTerminalId,
    pub host: HostId,
    pub name: SharedString,
    /// What the terminal's connections found the host runs.
    pub os: Option<HostOs>,
    /// Nothing runs beside the terminal: a link's, a Telnet host's or a
    /// serial host's.
    pub shell_only: bool,
    /// An SSH terminal, a link's too: not Telnet or serial.
    pub ssh: bool,
    /// The history file 历史命令 was told to read on the host, as the host
    /// has it now; `None` for the one the app finds.
    pub history_file: Option<SharedString>,
    /// Runs the tools' commands on the terminal's own connection.
    pub view: WeakEntity<TerminalView>,
}

/// The terminal the right sidebar goes with: an SSH terminal, whose tools
/// work on its host, or a local terminal.
#[derive(Clone, PartialEq)]
pub enum SidebarTarget {
    Remote(ToolTerminal),
    Local(LocalTerminalId),
}

/// What the current-host block under the host list says, as the workspace
/// last gathered it. Every field is read from the terminal in front; one
/// that cannot be read is left out rather than guessed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    pub name: SharedString,
    /// `user@address:port`, as the host rows' details say it.
    pub address: Option<SharedString>,
    /// The system the host was found to run, once probed.
    pub os: Option<SharedString>,
    pub state: SharedString,
    /// The last round trip measured, or that it timed out.
    pub latency_ms: Option<u64>,
    pub latency_timed_out: bool,
    /// How long this terminal has been connected, in hours, minutes and
    /// seconds; `None` while it is not, or since before this run watched.
    pub connected_for: Option<(u64, u64, u64)>,
}

/// The right dock's one panel, always there: the 主机 and 工具 tabs, and
/// the 端口转发 and 凭据 lists the 工具 page's fixed entries reach. The tools work on
/// the terminal in front; with none in front the host list still shows
/// and the tools page says so.
///
/// One panel showing either page, like the left dock's file sidebar,
/// rather than a panel per page swapped in the dock: swapping takes the
/// displaced panel out of the dock and the focus with it, and two panels
/// in one tab group always draw a tab bar.
///
/// Each list and tool is a feature module's entity held here, alive while
/// hidden so it keeps its state, told which terminal is in front and
/// whether it is on screen.
pub struct ToolSidebar {
    page: RightPage,
    hosts: Entity<HostPanel>,
    forwards: Entity<ForwardPanel>,
    credentials: Entity<CredentialPanel>,
    /// The shells 新建本地终端's entry offers, as the title bar's did.
    shells: Entity<LocalShells>,
    session: Option<SessionInfo>,
    tool: ToolKind,
    /// The terminal in front; `None` while another kind of tab is.
    target: Option<SidebarTarget>,
    /// Whether the tools page is showing the tool: a tool reads the host
    /// only while it is on screen.
    shown: bool,
    monitor: Entity<MonitorPanel>,
    snippets: Entity<SnippetPanel>,
    history: Entity<HistoryPanel>,
    tmux: Entity<TmuxPanel>,
    docker: Entity<DockerPanel>,
    /// Created only when Kubernetes is first selected; unused terminals
    /// do not allocate its inputs, subscriptions or query state.
    kubernetes: Option<Entity<KubernetesPanel>>,
    services: Entity<ServicePanel>,
    processes: Entity<ProcessPanel>,
    netstat: Entity<NetstatPanel>,
    dispatch: FocusHandle,
    gpu: Entity<GpuPanel>,
    projects: Entity<ProjectPanel>,
    focus_handle: FocusHandle,
}

impl ToolSidebar {
    /// `dispatch` is the workspace's focus handle, which the tools' buttons
    /// dispatch on.
    // One parameter per page entity the workspace owns, which is the
    // point of this constructor.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Entity<HostStore>,
        hosts: Entity<HostPanel>,
        forwards: Entity<ForwardPanel>,
        credentials: Entity<CredentialPanel>,
        shells: Entity<LocalShells>,
        dispatch: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            page: RightPage::default(),
            hosts,
            forwards,
            credentials,
            shells,
            session: None,
            tool: ToolKind::default(),
            target: None,
            shown: false,
            monitor: cx.new(|_| MonitorPanel::new(dispatch.clone())),
            projects: cx.new(|cx| ProjectPanel::new(store.clone(), dispatch.clone(), cx)),
            snippets: cx.new(|cx| SnippetPanel::new(store, dispatch.clone(), window, cx)),
            history: cx.new(|cx| HistoryPanel::new(dispatch.clone(), window, cx)),
            tmux: cx.new(|_| TmuxPanel::new(dispatch.clone())),
            docker: cx.new(|_| DockerPanel::new(dispatch.clone())),
            kubernetes: None,
            services: cx.new(|cx| ServicePanel::new(dispatch.clone(), window, cx)),
            processes: cx.new(|cx| ProcessPanel::new(dispatch.clone(), window, cx)),
            netstat: cx.new(|cx| NetstatPanel::new(dispatch.clone(), window, cx)),
            gpu: cx.new(|cx| GpuPanel::new(dispatch.clone(), cx)),
            dispatch,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    pub fn page(&self) -> RightPage {
        self.page
    }

    /// Show one of the right sidebar's pages. The page that was showing
    /// leaves the element tree, so a focus inside it moves to the page
    /// coming in (a list, ready to type in) or to the sidebar itself:
    /// left behind, it would take every window-level shortcut's dispatch
    /// path with it.
    pub fn show_page(&mut self, page: RightPage, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        let focus_inside = self.focus_handle.contains_focused(window, cx);
        self.page = page;
        // A tool reads the host only while its page shows it.
        self.shown = page == RightPage::Tools && self.target.is_some();
        self.sync_tools(cx);
        if focus_inside {
            self.focus_page(window, cx);
        }
        cx.notify();
    }

    /// Give the keyboard to the page showing: a list, ready to type in
    /// its search field, or the sidebar itself for the tools.
    pub fn focus_page(&self, window: &mut Window, cx: &mut App) {
        let handle = self.page_focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// The handle `focus_page` focuses, for callers holding this sidebar
    /// through an entity read: they take the handle, drop the read, then
    /// focus with their mutable context.
    pub fn page_focus_handle(&self, cx: &App) -> FocusHandle {
        match self.page {
            RightPage::Hosts => self.hosts.read(cx).focus_handle(cx),
            RightPage::Forwards => self.forwards.read(cx).focus_handle(cx),
            RightPage::Credentials => self.credentials.read(cx).focus_handle(cx),
            RightPage::Tools => self.focus_handle.clone(),
        }
    }

    /// The current-host block's contents, as the workspace gathered them.
    pub fn set_session(&mut self, session: Option<SessionInfo>, cx: &mut Context<Self>) {
        if self.session != session {
            self.session = session;
            cx.notify();
        }
    }

    pub fn disable_kubernetes(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.kubernetes.take() {
            panel.update(cx, |panel, cx| panel.set_target(None, false, cx));
            cx.notify();
        }
    }

    pub fn kubernetes_command(
        &mut self,
        command: &KubernetesCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = &self.kubernetes {
            panel.update(cx, |panel, cx| panel.command(command, window, cx));
        }
    }

    /// Work on the terminal now in front, and say whether the dock is
    /// open: a tool reads the host only while it is on screen.
    pub fn set_target(
        &mut self,
        target: Option<SidebarTarget>,
        shown: bool,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.shown != shown {
            self.target = target;
            self.shown = shown;
            self.sync_tools(cx);
            cx.notify();
        }
    }

    /// The SSH terminal in front, when that is what the sidebar goes with.
    fn remote(&self) -> Option<&ToolTerminal> {
        match &self.target {
            Some(SidebarTarget::Remote(terminal)) => Some(terminal),
            _ => None,
        }
    }

    /// Which of 项目's terminals have their tab open, and which is in
    /// front.
    pub fn set_open_terminals(
        &mut self,
        open: HashSet<SavedTerminalId>,
        front: Option<SavedTerminalId>,
        cx: &mut Context<Self>,
    ) {
        self.projects
            .update(cx, |projects, cx| projects.set_open(open, front, cx));
    }

    /// The title the shell of one of 项目's open terminals gives it now.
    pub fn set_terminal_title(
        &mut self,
        id: SavedTerminalId,
        title: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.projects
            .update(cx, |projects, cx| projects.set_title(id, title, cx));
    }

    pub fn toggle_monitor_detail(&mut self, detail: MonitorDetail, cx: &mut Context<Self>) {
        self.monitor
            .update(cx, |monitor, cx| monitor.toggle(detail, cx));
    }

    /// 网络连接's 刷新.
    pub fn refresh_connections(&mut self, cx: &mut Context<Self>) {
        self.netstat.update(cx, |netstat, cx| netstat.refresh(cx));
    }

    /// Fold a category of 命令片段 away, or unfold it.
    pub fn toggle_snippet_category(&mut self, id: SnippetCategoryId, cx: &mut Context<Self>) {
        self.snippets
            .update(cx, |snippets, cx| snippets.toggle_category(id, cx));
    }

    /// Show a row of 命令片段 where it now is, its categories unfolded.
    pub fn reveal_snippet_node(&mut self, node: SnippetNode, cx: &mut Context<Self>) {
        self.snippets
            .update(cx, |snippets, cx| snippets.reveal(node, cx));
    }

    /// 历史命令's 刷新.
    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history.update(cx, |history, cx| history.refresh(cx));
    }

    /// tmux's 刷新, and after a command.
    pub fn refresh_tmux(&mut self, cx: &mut Context<Self>) {
        self.tmux.update(cx, |tmux, cx| tmux.refresh(cx));
    }

    /// Read tmux again a moment after a command was typed into the
    /// terminal.
    pub fn refresh_tmux_soon(&mut self, cx: &mut Context<Self>) {
        self.tmux.update(cx, |tmux, cx| tmux.refresh_soon(cx));
    }

    /// The tmux sessions of the host in front, as tmux last showed them.
    pub fn tmux_table(&self, cx: &App) -> Option<Rc<TmuxTable>> {
        self.tmux.read(cx).table()
    }

    /// Docker's 刷新, and after a command.
    pub fn refresh_docker(&mut self, cx: &mut Context<Self>) {
        self.docker.update(cx, |docker, cx| docker.refresh(cx));
    }

    /// Fold a compose project away, or unfold it.
    pub fn toggle_docker_project(&mut self, name: &str, cx: &mut Context<Self>) {
        self.docker
            .update(cx, |docker, cx| docker.toggle_project(name, cx));
    }

    /// A container of the host in front, as Docker last showed it.
    pub fn container(&self, id: &str, cx: &App) -> Option<Container> {
        self.docker.read(cx).container(id)
    }

    /// A volume, an image or a network of the host in front, as Docker
    /// last showed it.
    pub fn docker_summary(
        &self,
        object: DockerObject,
        id: &str,
        cx: &App,
    ) -> Option<ObjectSummary> {
        self.docker.read(cx).summary_of(object, id)
    }

    /// 系统服务's 刷新, and after a command.
    pub fn refresh_services(&mut self, cx: &mut Context<Self>) {
        self.services
            .update(cx, |services, cx| services.refresh(cx));
    }

    /// A service of the host in front, as 系统服务 last showed it.
    pub fn service(&self, name: &str, cx: &App) -> Option<Service> {
        self.services.read(cx).service(name)
    }

    /// 进程管理's 刷新.
    pub fn refresh_processes(&mut self, cx: &mut Context<Self>) {
        self.processes
            .update(cx, |processes, cx| processes.refresh(cx));
    }

    /// Read the processes again in a moment, once one was told to end:
    /// those of 进程管理, or of GPU/NPU when it is the one showing.
    pub fn refresh_processes_soon(&mut self, cx: &mut Context<Self>) {
        if self.tool == ToolKind::Gpu {
            self.gpu.update(cx, |gpu, cx| gpu.refresh_soon(cx));
        } else {
            self.processes
                .update(cx, |processes, cx| processes.refresh_soon(cx));
        }
    }

    /// GPU/NPU's 刷新.
    pub fn refresh_gpu(&mut self, cx: &mut Context<Self>) {
        self.gpu.update(cx, |gpu, cx| gpu.refresh(cx));
    }

    /// Unfold a device of GPU/NPU, or fold it away.
    pub fn toggle_gpu_device(&mut self, key: &str, cx: &mut Context<Self>) {
        self.gpu.update(cx, |gpu, cx| gpu.toggle(key, cx));
    }

    /// GPU/NPU's 全部展开 and 全部收起.
    pub fn toggle_all_gpu_devices(&mut self, cx: &mut Context<Self>) {
        self.gpu.update(cx, |gpu, cx| gpu.toggle_all(cx));
    }

    /// 进程管理's sort buttons.
    pub fn sort_processes(&mut self, by: ProcessSort, cx: &mut Context<Self>) {
        self.processes
            .update(cx, |processes, cx| processes.sort(by, cx));
    }

    /// A process of the host in front, as 进程管理 last showed it.
    pub fn process(&self, pid: u32, cx: &App) -> Option<Process> {
        self.processes.read(cx).process(pid)
    }

    /// The name and owner of a process of the host in front, for the
    /// question before ending it: as the tool showing listed it, 进程管理
    /// or GPU/NPU.
    pub fn process_label(&self, pid: u32, cx: &App) -> Option<(String, Option<String>)> {
        if self.tool == ToolKind::Gpu {
            return self.gpu.read(cx).process(pid);
        }
        let process = self.process(pid, cx)?;
        Some((process.name, process.user))
    }

    /// The same with its family, for its details.
    pub fn process_details(&self, pid: u32, cx: &App) -> Option<ProcessDetails> {
        self.processes.read(cx).details(pid)
    }

    /// Point each tool at the SSH terminal, running only the one on screen;
    /// at none beside a local terminal.
    fn sync_tools(&mut self, cx: &mut Context<Self>) {
        let target = self.remote().map(|terminal| ExecTarget {
            terminal: terminal.id,
            view: terminal.view.clone(),
        });
        let showing = |tool| self.shown && self.tool == tool;
        let kubernetes = showing(ToolKind::Kubernetes);
        if let Some(panel) = &self.kubernetes {
            panel.update(cx, |panel, cx| {
                panel.set_target(target.clone(), kubernetes, cx)
            });
        }
        let (monitor, netstat, processes, services, docker, history, gpu, tmux) = (
            showing(ToolKind::Monitor),
            showing(ToolKind::Connections),
            showing(ToolKind::Processes),
            showing(ToolKind::Services),
            showing(ToolKind::Docker),
            showing(ToolKind::History),
            showing(ToolKind::Gpu),
            showing(ToolKind::Tmux),
        );
        let history_file = self
            .remote()
            .and_then(|terminal| terminal.history_file.clone());
        self.history.update(cx, |panel, cx| {
            panel.set_target(target.clone(), history_file, history, cx)
        });
        self.tmux
            .update(cx, |panel, cx| panel.set_target(target.clone(), tmux, cx));
        self.docker
            .update(cx, |panel, cx| panel.set_target(target.clone(), docker, cx));
        self.services.update(cx, |panel, cx| {
            panel.set_target(target.clone(), services, cx)
        });
        self.monitor.update(cx, |panel, cx| {
            panel.set_target(target.clone(), monitor, cx)
        });
        self.processes.update(cx, |panel, cx| {
            panel.set_target(target.clone(), processes, cx)
        });
        self.gpu
            .update(cx, |panel, cx| panel.set_target(target.clone(), gpu, cx));
        self.netstat
            .update(cx, |panel, cx| panel.set_target(target, netstat, cx));
    }

    /// Show another tool. A focus inside the one going away moves to the
    /// sidebar itself: left on an element no longer drawn, it would take
    /// every window-level shortcut's dispatch path with it.
    pub fn show(&mut self, tool: ToolKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool == tool && (tool != ToolKind::Kubernetes || self.kubernetes.is_some()) {
            return;
        }
        if self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
        self.tool = tool;
        if tool == ToolKind::Kubernetes && self.kubernetes.is_none() {
            self.kubernetes =
                Some(cx.new(|cx| KubernetesPanel::new(self.dispatch.clone(), window, cx)));
        }
        self.sync_tools(cx);
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for ToolSidebar {}

impl Focusable for ToolSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for ToolSidebar {
    fn panel_name(&self) -> &'static str {
        "ToolSidebar"
    }

    fn closable(&self, _: &App) -> bool {
        false
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for ToolSidebar {
    /// The page showing: a list's own title, or the tool and the host it
    /// works on (with the center split, more than one SSH terminal may
    /// show).
    fn title(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.page {
            RightPage::Hosts => self
                .hosts
                .update(cx, |panel, cx| panel.title(window, cx).into_any_element()),
            RightPage::Forwards => self.forwards.read(cx).title().into_any_element(),
            RightPage::Credentials => self.credentials.read(cx).title().into_any_element(),
            RightPage::Tools => {
                let host = self.remote().map(|terminal| terminal.name.clone());
                let muted = cx.theme().muted_foreground;
                h_flex()
                    .id("tool-sidebar-title")
                    .test_support()
                    .min_w_0()
                    .gap_1()
                    .child(self.tool.icon().small())
                    .child(div().flex_shrink_0().child(self.tool.label()))
                    .when_some(host, |title, host| {
                        title
                            .aria_label(format!("{} · {host}", self.tool.label()))
                            .child(div().flex_shrink_0().text_color(muted).child("·"))
                            .child(
                                div()
                                    .id("tool-sidebar-host")
                                    .test_support()
                                    .aria_label(host.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_color(muted)
                                    .child(host),
                            )
                    })
                    .into_any_element()
            }
        }
    }

    /// The page's own buttons: a list's 新建, or 项目's, beside the 「…」
    /// menu.
    fn toolbar_buttons(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<Button>> {
        match self.page {
            RightPage::Hosts => self
                .hosts
                .update(cx, |panel, cx| panel.toolbar_buttons(window, cx)),
            RightPage::Forwards => Some(self.forwards.read(cx).toolbar_buttons()),
            RightPage::Credentials => Some(self.credentials.read(cx).toolbar_buttons()),
            RightPage::Tools => {
                if self.tool != ToolKind::Projects || self.target.is_none() {
                    return None;
                }
                let (terminal, group) = (self.dispatch.clone(), self.dispatch.clone());
                Some(vec![
                    Button::new("new-project-terminal")
                        .icon(IconName::Plus)
                        .tooltip(t!("project.menu.new_terminal"))
                        .on_click(move |_, window, cx| {
                            terminal.dispatch_action(&NewSavedTerminal(None), window, cx)
                        }),
                    Button::new("new-terminal-group")
                        .icon(Icon::new(CatalogIcon::FolderPlus))
                        .tooltip(t!("project.menu.new_group"))
                        .on_click(move |_, window, cx| {
                            group.dispatch_action(&NewTerminalGroup, window, cx)
                        }),
                ])
            }
        }
    }

    /// The dock's 「…」 menu: the host list's import and export commands,
    /// which are used too rarely for a toolbar button of their own.
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> PopupMenu {
        match self.page {
            RightPage::Hosts => import_export_menu_items(menu),
            _ => menu,
        }
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        None
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

/// One line of the current-host block: what it is, and its value.
fn session_row(label: SharedString, value: SharedString, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .w(rems(4.))
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().flex_1().min_w_0().truncate().child(value))
}

impl ToolSidebar {
    /// The 工具 page's fixed entries: what the title bar's left side
    /// used to hold, icon and name in a tidy list. 主机 is the tab
    /// beside 工具 already, so it is not repeated here.
    fn fixed_entries(&self, cx: &App) -> impl IntoElement {
        let dispatch = self.dispatch.clone();
        let entry = |id: &'static str, icon: Icon, label: SharedString, action: Box<dyn Action>| {
            let dispatch = dispatch.clone();
            Button::new(id)
                .ghost()
                .w_full()
                .justify_start()
                .icon(icon)
                .label(label.clone())
                .accessibility_label(label)
                .on_click(move |_, window, cx| {
                    dispatch.dispatch_action(action.as_ref(), window, cx)
                })
        };
        let shells = self.shells.clone();
        let shell_target = self.dispatch.clone();
        v_flex()
            .id("tool-fixed-entries")
            .test_support()
            .flex_shrink_0()
            .gap_0p5()
            .p_2()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .child(entry(
                "show-forwards",
                Icon::new(CatalogIcon::ArrowLeftRight),
                t!("workspace.title_bar.forwards"),
                Box::new(ToggleForwardList),
            ))
            .child(entry(
                "show-credentials",
                Icon::new(CatalogIcon::KeyRound),
                t!("workspace.title_bar.credentials"),
                Box::new(ToggleCredentialList),
            ))
            .child(entry(
                "open-status",
                Icon::default().path(STATUS_ICON),
                t!("workspace.title_bar.status"),
                Box::new(OpenStatus),
            ))
            .child(entry(
                "new-local-terminal",
                Icon::new(CatalogIcon::Terminal),
                t!("workspace.title_bar.new_local_terminal"),
                Box::new(NewLocalTerminal),
            ))
            .child(
                Button::new("choose-local-shell")
                    .ghost()
                    .w_full()
                    .justify_start()
                    .icon(IconName::ChevronDown)
                    .label(t!("workspace.title_bar.choose_shell"))
                    .accessibility_label(t!("workspace.title_bar.choose_shell"))
                    .dropdown_menu(move |menu, window, cx| {
                        LocalShells::menu(&shells, shell_target.clone(), menu, window, cx)
                    }),
            )
    }
}

impl Render for ToolSidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Named after the terminal it works on.
        let id: ElementId = match &self.target {
            Some(SidebarTarget::Local(id)) => ("tool-sidebar-local", id.0).into(),
            Some(SidebarTarget::Remote(terminal)) => ("tool-sidebar", terminal.id.0).into(),
            None => ("tool-sidebar", 0_u64).into(),
        };
        // No 主机/工具 tabs: the host list is the right sidebar's fixed
        // page, tools come from the icon switch at the window's edge,
        // and every other page carries a way back to the hosts.
        // Every page but the hosts carries its title and a × back to
        // the host list; the icon switch's 主机 button and clicking
        // the open tool again return too.
        let back = (self.page != RightPage::Hosts).then(|| {
            let dispatch = self.dispatch.clone();
            let title = match self.page {
                RightPage::Tools => self.tool.label(),
                RightPage::Forwards => t!("workspace.title_bar.forwards"),
                RightPage::Credentials => t!("workspace.title_bar.credentials"),
                RightPage::Hosts => t!("workspace.layout.hosts"),
            };
            h_flex()
                .id("right-sidebar-back")
                .test_support()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().sidebar_border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    Button::new("back-to-hosts")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .accessibility_label(t!("workspace.layout.back_to_hosts"))
                        .tooltip(t!("workspace.layout.back_to_hosts"))
                        .on_click(move |_, window, cx| {
                            dispatch.dispatch_action(&ToggleHostList, window, cx)
                        }),
                )
        });
        let content = match self.page {
            RightPage::Hosts => {
                let session = match &self.session {
                    Some(info) => {
                        let latency = if info.latency_timed_out {
                            Some(t!("workspace.layout.latency_timed_out"))
                        } else {
                            info.latency_ms
                                .map(|ms| t!("workspace.layout.latency_ms", ms = ms))
                        };
                        let connected_for = info.connected_for.map(|(hours, minutes, seconds)| {
                            if hours > 0 {
                                t!(
                                    "workspace.layout.duration_hm",
                                    hours = hours,
                                    minutes = minutes
                                )
                            } else if minutes > 0 {
                                t!(
                                    "workspace.layout.duration_ms",
                                    minutes = minutes,
                                    seconds = seconds
                                )
                            } else {
                                t!("workspace.layout.duration_s", seconds = seconds)
                            }
                        });
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t!("workspace.layout.current_host")),
                            )
                            .child(session_row(
                                t!("workspace.layout.host"),
                                info.name.clone(),
                                cx,
                            ))
                            .when_some(info.address.clone(), |block, address| {
                                block.child(session_row(
                                    t!("workspace.layout.address"),
                                    address,
                                    cx,
                                ))
                            })
                            .when_some(info.os.clone(), |block, os| {
                                block.child(session_row(t!("workspace.layout.system"), os, cx))
                            })
                            .child(session_row(
                                t!("workspace.layout.state"),
                                info.state.clone(),
                                cx,
                            ))
                            .when_some(latency, |block, latency| {
                                block.child(session_row(
                                    t!("workspace.layout.latency"),
                                    latency,
                                    cx,
                                ))
                            })
                            .when_some(connected_for, |block, connected_for| {
                                block.child(session_row(
                                    t!("workspace.layout.connected_for"),
                                    connected_for,
                                    cx,
                                ))
                            })
                            .into_any_element()
                    }
                    None => v_flex()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t!("workspace.layout.current_host")),
                        )
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(t!("workspace.layout.no_current_host")),
                        )
                        .into_any_element(),
                };
                v_flex()
                    .size_full()
                    .child(div().flex_1().min_h_0().child(self.hosts.clone()))
                    .child(
                        // As tall as its rows: a fixed height clipped the
                        // last row （延迟） once address, system and latency
                        // were all there. The host list above flexes and
                        // scrolls instead, whatever the quick bar's rows
                        // or the window's height leave it.
                        div()
                            .id("current-host")
                            .test_support()
                            .flex_shrink_0()
                            .p_3()
                            .border_t_1()
                            .border_color(cx.theme().sidebar_border)
                            .text_sm()
                            .child(session),
                    )
                    .into_any_element()
            }
            RightPage::Forwards => self.forwards.clone().into_any_element(),
            RightPage::Credentials => self.credentials.clone().into_any_element(),
            RightPage::Tools => {
                let tool_content = if self.target.is_none() {
                    v_flex()
                        .id("tool-sidebar-empty")
                        .test_support()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .child(
                            div()
                                .text_sm()
                                .text_center()
                                .text_color(cx.theme().muted_foreground)
                                .child(t!("workspace.layout.tools_empty")),
                        )
                        .into_any_element()
                } else {
                    match self.tool {
                        ToolKind::Snippets => self.snippets.clone().into_any_element(),
                        ToolKind::History => self.history.clone().into_any_element(),
                        // The files are the left sidebar's now; the switch
                        // no longer offers this tool.
                        ToolKind::Files => v_flex()
                            .size_full()
                            .items_center()
                            .justify_center()
                            .p_4()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t!("workspace.layout.files_in_left")),
                            )
                            .into_any_element(),
                        ToolKind::Tmux => self.tmux.clone().into_any_element(),
                        ToolKind::Docker => self.docker.clone().into_any_element(),
                        ToolKind::Kubernetes => self.kubernetes.as_ref().map_or_else(
                            || div().into_any_element(),
                            |panel| panel.clone().into_any_element(),
                        ),
                        ToolKind::Services => self.services.clone().into_any_element(),
                        ToolKind::Processes => self.processes.clone().into_any_element(),
                        ToolKind::Connections => self.netstat.clone().into_any_element(),
                        ToolKind::Monitor => self.monitor.clone().into_any_element(),
                        ToolKind::Gpu => self.gpu.clone().into_any_element(),
                        ToolKind::Projects => self.projects.clone().into_any_element(),
                    }
                };
                v_flex()
                    .size_full()
                    .child(self.fixed_entries(cx))
                    .child(div().flex_1().min_h_0().child(tool_content))
                    .into_any_element()
            }
        };
        v_flex()
            .id(id)
            .test_support()
            .aria_label(match self.page {
                RightPage::Hosts => t!("workspace.layout.hosts"),
                RightPage::Tools => self.tool.label(),
                RightPage::Forwards => t!("workspace.title_bar.forwards"),
                RightPage::Credentials => t!("workspace.title_bar.credentials"),
            })
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .children(back)
            .child(div().flex_1().min_h_0().child(content))
    }
}

/// The switch at the window's right edge: a button per tool `offered` for
/// the terminal in front, the one the sidebar is showing marked, none
/// while no terminal is in front (its width stays, so the layout does
/// not jump). Window chrome, as the title bar is: laid out at its rem, so
/// its buttons are the title bar's size at every 界面字号, and smaller with
/// less padding in 紧凑模式 (PR #182).
///
/// The workspace draws it beside the dock area rather than in the right
/// dock. The buttons do not
/// take the focus, so the terminal keeps the keyboard, and dispatch on
/// `target`, the workspace's focus handle, so they work whatever is focused.
pub fn render_tool_switch(
    showing: Option<ToolKind>,
    hosts_showing: bool,
    offered: &[ToolKind],
    target: &FocusHandle,
    cx: &App,
) -> impl IntoElement {
    let compact = CompactMode::get(cx);
    let switch = v_flex()
        .id("tool-switch")
        .test_support()
        .flex_shrink_0()
        .w(rems(4.5))
        .items_stretch()
        .h_full()
        .when(compact, |switch| switch.p_0p5().gap_0p5())
        .when(!compact, |switch| switch.py_1().px_0p5().gap_1())
        .bg(cx.theme().sidebar)
        .border_l_1()
        .border_color(cx.theme().sidebar_border)
        .child({
            // 主机 at the top, a size up from the tools and in the
            // accent, so the way back to the host list is never lost:
            // solid while the hosts show, outlined while a tool does.
            let target = target.clone();
            let (accent, on_accent) = (cx.theme().primary, cx.theme().primary_foreground);
            let (square_bg, icon_color, label_color) = if hosts_showing {
                (accent, on_accent, accent)
            } else {
                (accent.opacity(0.15), accent, cx.theme().foreground)
            };
            Button::new("tool-hosts")
                .ghost()
                .h(rems(3.))
                .w_full()
                .px_0()
                .selected(hosts_showing)
                .toggled(hosts_showing)
                .tooltip(t!("workspace.layout.back_to_hosts"))
                .tooltip_placement(Placement::Left)
                .accessibility_label(t!("workspace.layout.hosts"))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .size(rems(2.))
                                .rounded_lg()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(square_bg)
                                .when(!hosts_showing, |square| {
                                    square.border_1().border_color(accent)
                                })
                                .child(
                                    Icon::new(CatalogIcon::Server)
                                        .large()
                                        .text_color(icon_color),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(label_color)
                                .child(t!("workspace.layout.hosts")),
                        ),
                )
                .on_click(move |_, window, cx| target.dispatch_action(&ToggleHostList, window, cx))
        })
        .child(
            div()
                .mx_2()
                .flex_shrink_0()
                .border_t_1()
                .border_color(cx.theme().sidebar_border),
        )
        .children(offered.iter().map(|&tool| {
            let target = target.clone();
            Button::new(tool.button_id())
                .when(compact, |button| button.small())
                .ghost()
                .w_full()
                .justify_start()
                .icon(tool.icon())
                .label(tool.short_label())
                .selected(showing == Some(tool))
                .toggled(showing == Some(tool))
                .tooltip(tool.label())
                .tooltip_placement(Placement::Left)
                .accessibility_label(tool.label())
                .on_click(move |_, window, cx| {
                    target.dispatch_action(&ToggleTool(tool), window, cx)
                })
        }));
    FixedRem::new(switch)
}
