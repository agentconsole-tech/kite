//! Application startup and window management: GPUI counterpart of the view half of
//! `lapce-app/src/app.rs` (`launch`, `AppData::{create_windows, new_window, run_app_command}`).
//!
//! The data is Lapce's own `AppData` (`crate::app`, verbatim): windows, `window_scale`, the app
//! config, `reload_config`. This module creates it like Floem's `launch` did and opens one GPUI
//! window ([`LapceWindow`]) per Lapce `WindowData`.

use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc::sync_channel},
};

use clap::Parser;
use floem::{
    ext_event::{create_ext_action, create_signal_from_channel},
    kurbo::{Point, Size},
    reactive::{
        Scope, SignalGet, SignalUpdate, SignalWith, provide_context, use_context,
    },
    window::WindowId,
};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext, Bounds, Global, WindowBounds, WindowOptions, point, px, size,
};
use lapce_core::{
    directory::Directory,
    meta,
    syntax::{Syntax, highlight::reset_highlight_configs},
};
use lapce_rpc::{core::CoreNotification, file::PathObject};
use notify::Watcher;
use tracing_subscriber::{filter::Targets, reload::Handle};

use crate::{
    app::{AppCommand, AppData},
    config::{LapceConfig, watcher::ConfigWatcher},
    db::LapceDb,
    listener::Listener,
    tracing::*,
    ui::{assets, window::LapceWindow},
    window::{TabsInfo, WindowInfo},
    workspace::{LapceWorkspace, LapceWorkspaceType},
};

/// Lapce's command line (`lapce-app/src/app.rs` `Cli`, verbatim).
#[derive(Parser)]
#[clap(name = "kitecode")]
#[clap(version=meta::VERSION)]
#[derive(Debug)]
pub struct Cli {
    /// Launch new window even if Lapce is already running
    #[clap(short, long, action)]
    pub new: bool,
    /// Don't return instantly when opened in a terminal
    #[clap(short, long, action)]
    pub wait: bool,

    /// Path(s) to plugins to load.
    ///
    /// This is primarily used for plugin development to make it easier to test changes to the
    /// plugin without needing to copy the plugin to the plugins directory.
    /// This will cause any plugin with the same author & name to not run.
    #[clap(long, action)]
    pub plugin_path: Vec<PathBuf>,

    /// Paths to file(s) and/or folder(s) to open.
    /// When path is a file (that exists or not),
    /// it accepts `path:line:column` syntax
    /// to specify line and column at which it should open the file
    #[clap(value_parser = lapce_proxy::cli::parse_file_line_column)]
    #[clap(value_hint = clap::ValueHint::AnyPath)]
    pub paths: Vec<PathObject>,
}

/// The app-wide GPUI global: Lapce's `AppData`.
pub struct AppState {
    pub app: AppData,
    _watcher: Option<Arc<notify::RecommendedWatcher>>,
}

impl Global for AppState {}

impl AppState {
    /// Lapce `launch()` up to `create_windows`: the database (provided as context, Lapce
    /// `provide_context(db)`), the app signals, the config watcher. `reactive::init` must have run.
    pub fn init(plugin_paths: Vec<PathBuf>, cx: &mut App) {
        // Lapce installs the logging subscriber first and keeps its reload handle; tests and
        // callers without logging get a handle to an uninstalled layer (changes are ignored).
        let (_layer, handle) =
            tracing_subscriber::reload::Subscriber::new(Targets::new());
        Self::init_with(plugin_paths, handle, cx);
    }

    pub fn init_with(
        plugin_paths: Vec<PathBuf>,
        tracing_handle: Handle<Targets>,
        cx: &mut App,
    ) {
        let db = match LapceDb::new() {
            Ok(db) => Arc::new(db),
            Err(e) => {
                trace!(TraceLevel::ERROR, "Failed to create LapceDb: {e}");
                std::process::exit(1);
            }
        };
        let scope = Scope::new();
        provide_context(db);

        let window_scale = scope.create_rw_signal(1.0);
        let latest_release = scope.create_rw_signal(Arc::new(None));
        let app_command = Listener::new_empty(scope);
        let plugin_paths = Arc::new(plugin_paths);

        let (tx, rx) = std::sync::mpsc::channel();
        let watcher = match notify::recommended_watcher(ConfigWatcher::new(tx)) {
            Ok(mut watcher) => {
                let paths = [
                    LapceConfig::settings_file(),
                    Directory::themes_directory(),
                    LapceConfig::keymaps_file(),
                    Directory::plugins_directory(),
                ];
                for path in paths.into_iter().flatten() {
                    if let Err(err) =
                        watcher.watch(&path, notify::RecursiveMode::Recursive)
                    {
                        tracing::error!("{:?}", err);
                    }
                }
                Some(Arc::new(watcher))
            }
            Err(err) => {
                tracing::error!("Failed to spawn file watcher: {err:?}");
                None
            }
        };

        let windows = scope.create_rw_signal(im::HashMap::new());
        let config =
            LapceConfig::load(&LapceWorkspace::default(), &[], &plugin_paths);
        // Restore scale from config
        window_scale.set(config.ui.scale());
        let config = scope.create_rw_signal(Arc::new(config));

        // GPUI: Lapce's `AppData::watcher` is an `Arc<RecommendedWatcher>`; a dummy one keeps the
        // struct verbatim when the platform watcher can't start.
        let watcher_arc = watcher.clone().unwrap_or_else(|| {
            Arc::new(
                notify::recommended_watcher(|_| {}).expect("create file watcher"),
            )
        });
        let app_data = AppData {
            windows,
            active_window: scope.create_rw_signal(WindowId::from_raw(0)),
            window_scale,
            app_terminated: scope.create_rw_signal(false),
            watcher: watcher_arc,
            latest_release,
            app_command,
            tracing_handle,
            config,
            plugin_paths,
        };

        {
            let app_data = app_data.clone();
            let notification = create_signal_from_channel(rx);
            floem::reactive::create_effect(move |_| {
                if notification.get().is_some() {
                    tracing::debug!("notification reload_config");
                    app_data.reload_config();
                }
            });
        }

        // `AppCommand`s need the `App` (open/close windows): forward them to a task.
        {
            let (atx, mut arx) = mpsc::unbounded::<AppCommand>();
            app_data.app_command.listen(move |command| {
                let _ = atx.unbounded_send(command);
            });
            cx.spawn(async move |cx| {
                while let Some(cmd) = arx.next().await {
                    cx.update(|cx| run_app_command(cmd, cx));
                }
            })
            .detach();
        }

        cx.set_global(AppState {
            app: app_data,
            _watcher: watcher,
        });
    }

    pub fn app(cx: &App) -> AppData {
        cx.global::<AppState>().app.clone()
    }

    /// Lapce `AppData::window_scale` (`ui.scale`, changed by ZoomIn/ZoomOut).
    pub fn window_scale(cx: &App) -> f64 {
        cx.global::<AppState>().app.window_scale.get_untracked()
    }

    /// What the config file watcher triggers (Lapce `AppData::reload_config`).
    pub fn reload_config(cx: &mut App) {
        Self::app(cx).reload_config();
    }
}

/// Lapce `AppData::run_app_command`. Window creation and closing go through GPUI.
pub fn run_app_command(cmd: AppCommand, cx: &mut App) {
    let app = AppState::app(cx);
    match cmd {
        AppCommand::SaveApp => {
            let db: Arc<LapceDb> = use_context().unwrap();
            if let Err(err) = db.save_app(&app) {
                tracing::error!("{:?}", err);
            }
        }
        AppCommand::WindowClosed(window_id) => {
            if app.app_terminated.get_untracked() {
                return;
            }
            let db: Arc<LapceDb> = use_context().unwrap();
            if app.windows.with_untracked(|w| w.len()) == 1 {
                if let Err(err) = db.insert_app(app.clone()) {
                    tracing::error!("{:?}", err);
                }
            }
            let window_data = app
                .windows
                .try_update(|windows| windows.remove(&window_id))
                .unwrap();
            if let Some(window_data) = window_data {
                window_data.scope.dispose();
            }
            if let Err(err) = db.save_app(&app) {
                tracing::error!("{:?}", err);
            }
        }
        AppCommand::CloseWindow(window_id) => {
            // Floem `close_window`
            for handle in cx.windows() {
                if WindowId::from(handle.window_id()) == window_id {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            }
        }
        AppCommand::NewWindow { folder } => {
            new_window(folder, cx);
        }
        AppCommand::WindowGotFocus(window_id) => {
            app.active_window.set(window_id);
        }
    }
}

/// Lapce `AppData::new_window`: one workspace, sized like the active (or last saved) window.
pub fn new_window(folder: Option<PathBuf>, cx: &mut App) {
    let app = AppState::app(cx);
    let (size, pos) = app
        .active_window()
        .map(|window| {
            (
                window.common.size.get_untracked(),
                window.position.get_untracked() + (50.0, 50.0),
            )
        })
        .or_else(|| {
            let db: Arc<LapceDb> = use_context().unwrap();
            db.get_window().ok().map(|info| (info.size, info.pos))
        })
        .unwrap_or((Size::new(800.0, 600.0), Point::ZERO));
    let workspace = LapceWorkspace {
        path: folder,
        ..Default::default()
    };
    open_window(
        WindowInfo {
            size,
            pos,
            maximised: false,
            tabs: TabsInfo {
                active_tab: 0,
                workspaces: vec![workspace],
            },
        },
        Vec::new(),
        cx,
    );
}

/// Floem `Application::window(.., config)` + Lapce `app_view`: one GPUI window over a new
/// `WindowData`.
pub fn open_window(info: WindowInfo, files: Vec<PathObject>, cx: &mut App) {
    let size_ = if info.size.width < 10.0 || info.size.height < 10.0 {
        Size::new(800.0, 600.0)
    } else {
        info.size
    };
    let bounds = Bounds::new(
        point(px(info.pos.x as f32), px(info.pos.y as f32)),
        size(px(size_.width as f32), px(size_.height as f32)),
    );
    let title = info
        .tabs
        .workspaces
        .first()
        .and_then(|w| w.path.as_ref())
        .and_then(|p| p.file_name())
        .map_or("Kite Code".to_string(), |n| n.to_string_lossy().to_string());
    let custom_titlebar = AppState::app(cx)
        .config
        .get_untracked()
        .core
        .custom_titlebar;
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // Lapce `show_titlebar(false)` on macOS or with `custom_titlebar` (ui::title)
            titlebar: Some(crate::ui::title::window_titlebar(
                title.into(),
                custom_titlebar,
            )),
            window_decorations: crate::ui::title::window_decorations(
                custom_titlebar,
            ),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| LapceWindow::new(info, files, window, cx));
            let focus = view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
            view
        },
    );
    if let Err(err) = result {
        tracing::error!("failed to open window: {err:?}");
    }
}

/// Lapce `AppData::create_windows`: folders from the command line each get a window; with no
/// paths the last session's windows are restored; otherwise one window on the default workspace.
pub fn create_windows(paths: Vec<PathObject>, cx: &mut App) {
    let db: Arc<LapceDb> = use_context().unwrap();
    let mut initial_windows = 0;

    let (dirs, files): (Vec<&PathObject>, Vec<&PathObject>) =
        paths.iter().partition(|p| p.is_dir);
    let files: Vec<PathObject> = files.into_iter().cloned().collect();
    let mut files = if files.is_empty() { None } else { Some(files) };

    if !dirs.is_empty() {
        let (size, mut pos) = db
            .get_window()
            .map(|i| (i.size, i.pos))
            .unwrap_or_else(|_| (Size::new(800.0, 600.0), Point::new(0.0, 0.0)));
        for dir in dirs {
            #[cfg(windows)]
            let workspace_type = if !std::env::var("WSL_DISTRO_NAME")
                .unwrap_or_default()
                .is_empty()
                || !std::env::var("WSL_INTEROP").unwrap_or_default().is_empty()
            {
                LapceWorkspaceType::RemoteWSL(crate::workspace::WslHost {
                    host: String::new(),
                })
            } else {
                LapceWorkspaceType::Local
            };
            #[cfg(not(windows))]
            let workspace_type = LapceWorkspaceType::Local;

            let info = WindowInfo {
                size,
                pos,
                maximised: false,
                tabs: TabsInfo {
                    active_tab: 0,
                    workspaces: vec![LapceWorkspace {
                        kind: workspace_type,
                        path: Some(dir.path.to_owned()),
                        last_open: 0,
                    }],
                },
            };
            pos += (50.0, 50.0);
            open_window(info, files.take().unwrap_or_default(), cx);
            initial_windows += 1;
        }
    } else if files.is_none() {
        match db.get_app() {
            Ok(app_info) => {
                for info in app_info.windows {
                    open_window(info, Vec::new(), cx);
                    initial_windows += 1;
                }
            }
            Err(err) => {
                tracing::error!("{:?}", err);
            }
        }
    }

    if initial_windows == 0 {
        let mut info = db.get_window().unwrap_or_else(|_| WindowInfo {
            size: Size::new(800.0, 600.0),
            pos: Point::ZERO,
            maximised: false,
            tabs: TabsInfo {
                active_tab: 0,
                workspaces: vec![LapceWorkspace::default()],
            },
        });
        info.tabs = TabsInfo {
            active_tab: 0,
            workspaces: vec![LapceWorkspace::default()],
        };
        open_window(info, files.take().unwrap_or_default(), cx);
    }
}

/// Lapce's background services from `launch()`: grammar/query download, the update check and
/// the single-instance socket (`lapce <path>` from another process opens here).
fn start_services(cx: &mut App) {
    let app_data = AppState::app(cx);
    {
        let cx = Scope::new();
        let app_data = app_data.clone();
        let send = create_ext_action(cx, move |updated| {
            if updated {
                trace!(
                    TraceLevel::INFO,
                    "grammar or query got updated, reset highlight configs"
                );
                reset_highlight_configs();
                for (_, window) in app_data.windows.get_untracked() {
                    for (_, tab) in window.window_tabs.get_untracked() {
                        for (_, doc) in tab.main_split.docs.get_untracked() {
                            doc.syntax.update(|syntax| {
                                *syntax = Syntax::from_language(syntax.language);
                            });
                            doc.trigger_syntax_change(None);
                        }
                    }
                }
            }
        });
        std::thread::Builder::new()
            .name("FindGrammar".to_owned())
            .spawn(move || {
                use crate::app::grammars::*;
                let updated = match find_grammar_release() {
                    Ok(release) => {
                        let mut updated = false;
                        match fetch_grammars(&release) {
                            Err(e) => {
                                trace!(
                                    TraceLevel::ERROR,
                                    "failed to fetch grammars: {e}"
                                );
                            }
                            Ok(u) => updated |= u,
                        }
                        match fetch_queries(&release) {
                            Err(e) => {
                                trace!(
                                    TraceLevel::ERROR,
                                    "failed to fetch grammars: {e}"
                                );
                            }
                            Ok(u) => updated |= u,
                        }
                        updated
                    }
                    Err(e) => {
                        trace!(
                            TraceLevel::ERROR,
                            "failed to obtain release info: {e}"
                        );
                        false
                    }
                };
                send(updated);
            })
            .unwrap();
    }

    #[cfg(feature = "updater")]
    {
        let (tx, rx) = sync_channel(1);
        let notification = create_signal_from_channel(rx);
        let latest_release = app_data.latest_release;
        floem::reactive::create_effect(move |_| {
            if let Some(release) = notification.get() {
                latest_release.set(Arc::new(Some(release)));
            }
        });
        std::thread::Builder::new()
            .name("LapceUpdater".to_owned())
            .spawn(move || {
                loop {
                    if let Ok(release) = crate::update::get_latest_release() {
                        if let Err(err) = tx.send(release) {
                            tracing::error!("{:?}", err);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_secs(60 * 60));
                }
            })
            .unwrap();
    }

    listen_local_socket(cx);
}

/// Lapce `launch()`'s single-instance listener: `lapce <paths>` from another process
/// (`try_open_in_existing_process`) opens them in the active window tab and focuses the app.
pub fn listen_local_socket(cx: &mut App) {
    let app_data = AppState::app(cx);
    let (tx, rx) = sync_channel(1);
    let notification = create_signal_from_channel(rx);
    floem::reactive::create_effect(move |_| {
        if let Some(CoreNotification::OpenPaths { paths }) = notification.get() {
            if let Some(window_tab) = app_data.active_window_tab() {
                window_tab.open_paths(&paths);
                // focus window after open doc
                floem::action::focus_window();
            }
        }
    });
    std::thread::Builder::new()
        .name("ListenLocalSocket".to_owned())
        .spawn(move || {
            if let Err(err) = crate::app::listen_local_socket(tx) {
                tracing::error!("{:?}", err);
            }
        })
        .unwrap();
}

/// GPUI platform setup shared by `launch` and the examples.
pub fn init_platform(cx: &mut App) {
    assets::register_fonts(cx);
    // G29: build the layout Shift table on the main thread before any key arrives
    floem::keyboard::ShiftMap::refresh();
    gpui_component::init(cx);
    // reactive model layer (D21) and the editor text shaper on the app's text system (glyph ids
    // belong to one text system: S2 finding F4)
    floem::reactive::init(cx);
    floem::text::shaper::install(cx.text_system().clone());
    crate::ui::menu::init(cx);
}

/// Lapce `launch()`.
///
/// GPUI: Lapce re-spawns itself detached from the terminal unless `--wait`; here the process stays
/// attached (`cargo run` keeps logs visible) until the packaging phase. The single-instance check
/// (`try_open_in_existing_process`) is the same as Lapce's.
pub fn launch() {
    let cli = Cli::parse();

    if !cli.wait {
        crate::app::panic_hook();
    }
    let (reload_handle, _guard) = crate::app::init_logging();
    trace!(TraceLevel::INFO, "Starting up Lapce..");

    {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            trace!(TraceLevel::INFO, "Loading custom environment from shell");
            crate::app::load_shell_env();
        }
    }

    // If the cli is not requesting a new window, and we're not developing a plugin, we try to open
    // in the existing Lapce process
    if !cli.new {
        match crate::app::get_socket() {
            Ok(socket) => {
                if let Err(e) =
                    crate::app::try_open_in_existing_process(socket, &cli.paths)
                {
                    trace!(TraceLevel::ERROR, "failed to open path(s): {e}");
                };
                return;
            }
            Err(err) => {
                tracing::error!("{:?}", err);
            }
        }
    }

    #[cfg(feature = "updater")]
    crate::update::cleanup();

    if let Err(err) = lapce_proxy::register_lapce_path() {
        tracing::error!("{:?}", err);
    }

    let paths = cli.paths;
    let plugin_paths = cli.plugin_path;
    let application = gpui_platform::application();
    // Lapce `AppEvent::Reopen`: no visible windows → new window
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            new_window(None, cx);
        }
    });
    application.run(move |cx: &mut App| {
        init_platform(cx);
        AppState::init_with(plugin_paths, reload_handle, cx);
        start_services(cx);
        // G27/G29: the Shift table follows the keyboard layout (callback runs on the main thread)
        cx.on_keyboard_layout_change(|cx| {
            let map = Rc::new(floem::keyboard::ShiftMap::refresh());
            for (_, window) in AppState::app(cx).windows.get_untracked() {
                for (_, tab) in window.window_tabs.get_untracked() {
                    tab.common.keypress.update(|k| k.shift_map = map.clone());
                }
            }
        })
        .detach();
        create_windows(paths, cx);
        // Floem `AppConfig::exit_on_close` (default: all but macOS): quit with the last window
        if !cfg!(target_os = "macos") {
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        }
        // Lapce `AppEvent::WillTerminate`: save the session
        cx.on_app_quit(|cx| {
            let app = AppState::app(cx);
            app.app_terminated.set(true);
            let db: Arc<LapceDb> = use_context().unwrap();
            if let Err(err) = db.insert_app(app) {
                tracing::error!("{:?}", err);
            }
            async {}
        })
        .detach();
        cx.activate(true);
    });
}
