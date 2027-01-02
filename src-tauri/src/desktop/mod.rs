mod archive_tools;
mod commands;
mod copy_jobs;
mod diagnostics;
mod explorer;
mod focus;
mod geometry;
mod navigation;
mod operation_close;
mod operation_runtime;
mod operations;
mod places;
mod project_close_gate;
mod project_roots;
mod projects;
mod push;
mod remote;
mod remote_edits;
mod remote_files;
mod runtime;
mod startup;
mod update_handoff;
mod update_installation;
#[cfg(test)]
mod update_package_tests;
mod update_policy;
mod updates;
mod watch;
mod window_menu;

use projectpane_core::{
    domain::StartupConfig, persistence::EventKind, platform::language::Language, services::Broker,
};
use runtime::DesktopState;
use startup::{StartupResponse, StartupState, Warning};
use std::{io, time::Duration};
use tauri::{Manager, RunEvent, WindowEvent};

/// Opens a page of Windows or of the browser, as a click on a link would.
/// Gives whether Windows took it.
#[cfg(windows)]
fn shell_open(address: &str) -> bool {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, address) = (wide("open"), wide(address));
    // SAFETY: NUL-terminated texts that outlive the call; the rest may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            address.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Up to 32 are errors.
    result as isize > 32
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = StartupConfig::from_args(std::env::args_os().skip(1));
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus::focus_existing(app)
        }))
        .invoke_handler(tauri::generate_handler![
            updates::update_status,
            updates::check_update,
            updates::download_update,
            updates::cancel_update_download,
            updates::install_update,
            updates::open_update_page,
            archive_tools::list_archive_tools,
            archive_tools::launch_archive_tool,
            commands::startup_config,
            watch::poll_watch,
            commands::start_listing,
            commands::read_listing,
            commands::cancel_listing,
            commands::sync_listing,
            commands::set_listing_view,
            commands::locate_entry,
            commands::find_entry,
            commands::activate_entry,
            commands::release_info,
            diagnostics::log_location,
            diagnostics::open_log_folder,
            diagnostics::record_client_event,
            commands::set_window_project,
            commands::set_window_theme,
            commands::show_window_menu,
            commands::start_name_search,
            commands::read_name_search,
            commands::cancel_name_search,
            commands::read_tree_folder,
            commands::cancel_tree_read,
            commands::close_tree,
            explorer::export_to_explorer,
            explorer::import_from_explorer,
            explorer::mark_cut_clipboard,
            explorer::clipboard_sequence,
            explorer::clipboard_state,
            explorer::list_static_verbs,
            explorer::run_static_verb,
            explorer::show_folder_menu,
            explorer::open_folder_in,
            explorer::open_items_in,
            explorer::installed_menu_programs,
            explorer::list_extension_items,
            explorer::run_extension_item,
            explorer::pick_folder,
            explorer::pick_key_file,
            explorer::warm_shell_menu,
            explorer::prepare_shell_menu,
            explorer::file_icons,
            projects::list_projects,
            project_roots::classify_project_roots,
            places::list_places,
            places::place_details,
            projects::reorder_projects,
            projects::list_favorites,
            projects::save_favorites,
            projects::create_project,
            projects::load_project,
            projects::rename_project,
            projects::edit_project,
            projects::duplicate_project,
            projects::remove_project,
            projects::save_project_preset,
            projects::delete_project_preset,
            projects::set_project_color,
            projects::save_project_session,
            projects::project_close_ready,
            copy_jobs::begin_copy_capture,
            copy_jobs::append_copy_capture,
            copy_jobs::seal_copy_capture,
            copy_jobs::discard_copy_capture,
            copy_jobs::capture_copy_clipboard,
            copy_jobs::publish_copy_capture,
            copy_jobs::export_copy_capture,
            copy_jobs::begin_copy_job,
            copy_jobs::get_copy_job,
            copy_jobs::list_copy_jobs,
            copy_jobs::cancel_copy_job,
            copy_jobs::read_copy_job_outcomes,
            copy_jobs::begin_delete_job,
            copy_jobs::describe_copy_capture,
            operations::get_operation_state,
            operations::prepare_operation,
            operations::capture_transfer,
            operations::prepare_transfer,
            operations::execute_operation,
            operations::cancel_operation,
            operations::discard_operation,
            operations::get_operation_report,
            operations::forget_operation,
            operation_close::operation_close_choice,
            remote::list_servers,
            remote::save_server,
            remote::remove_server,
            remote::connect_server,
            remote::disconnect_server,
            remote::server_start_folder,
            remote::open_server_terminal,
            remote::save_server_favorite,
            remote::remove_server_favorite,
            remote::set_server_tabs,
            remote::forget_server_login,
            remote::try_server,
            remote::end_server_trial,
            remote::login_prompts,
            remote::answer_login_prompt,
            remote::outdated_ssh_version,
            remote::open_optional_features,
            remote_files::plan_transfer,
            remote_files::start_transfer,
            remote_files::cancel_transfer,
            remote_files::list_transfers,
            remote_files::read_transfer_outcomes,
            remote_files::remote_create,
            remote_files::remote_rename,
            remote_files::remote_move,
            remote_files::remote_delete,
            remote_files::remote_set_mode,
            remote_edits::begin_edit,
            remote_edits::cancel_edit_opening,
            remote_edits::list_edits,
            remote_edits::reopen_edit,
            remote_edits::resolve_edit,
            remote_edits::compare_edit,
            remote_edits::upload_edit,
            remote_edits::finish_edit,
            remote_edits::discard_edit
        ])
        .setup(move |app| {
            app.manage(updates::DesktopUpdates::initialize(app.handle()));
            let executable =
                std::env::current_exe().map_err(|_| io::Error::other("executable_unavailable"))?;
            let directory = executable
                .parent()
                .ok_or_else(|| io::Error::other("executable_unavailable"))?;
            let worker = directory.join(if cfg!(windows) {
                "projectpane-read-worker.exe"
            } else {
                "projectpane-read-worker"
            });
            #[cfg(windows)]
            app.manage(projectpane_core::services::watch::WatchHub::new(
                worker.clone(),
            ));
            #[cfg(windows)]
            app.manage(push::WatchOwner::default());
            app.manage(remote::DesktopRemote::new(worker.clone()));
            app.manage(Broker::new(worker.clone(), Duration::from_secs(8)));
            app.manage(projectpane_core::services::NameSearch::new(
                worker.clone(),
                Duration::from_secs(8),
            ));
            app.manage(projectpane_core::services::FolderTrees::new(
                worker.clone(),
                Duration::from_secs(8),
            ));
            let (sender, receiver) = tokio::sync::watch::channel(None);
            app.manage(StartupState(receiver));
            let mut warnings = Vec::new();
            let (desktop, saved) = DesktopState::initialize(app.handle(), &mut warnings);
            app.manage(desktop);
            app.manage(projects::DesktopProjects::initialize(app.handle()));
            let window_config = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "main")
                .ok_or_else(|| io::Error::other("main_config_unavailable"))?;
            let window = tauri::WebviewWindowBuilder::from_config(app, window_config)?
                .title(projectpane_core::domain::release::window_title(None))
                .visible(false)
                .on_navigation(|url| navigation::allowed(url, cfg!(debug_assertions)))
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .build()?;
            app.manage(explorer::FolderPicker::new(worker.clone()));
            app.manage(operation_runtime::DesktopOperations::initialize(
                app.handle(),
                &window,
                worker,
            ));
            push::spawn(app.handle());
            let desktop = app.state::<DesktopState>();
            let initial = geometry::normal_bounds(&window).ok().flatten();
            let normal = match saved.or(initial) {
                Some(saved) => match geometry::restore(&window, saved) {
                    Ok(bounds) => Some(bounds),
                    Err(()) => {
                        warnings.push(Warning::WindowRestoreFailed);
                        runtime::record(
                            desktop.logger.as_ref(),
                            EventKind::WindowRestoreFailed,
                            None,
                        );
                        if let Some(initial) = initial {
                            let _ = geometry::restore(&window, initial);
                        }
                        geometry::normal_bounds(&window).ok().flatten().or(initial)
                    }
                },
                None => {
                    warnings.push(Warning::WindowRestoreFailed);
                    runtime::record(
                        desktop.logger.as_ref(),
                        EventKind::WindowRestoreFailed,
                        None,
                    );
                    initial
                }
            };
            desktop.seed(normal);
            let first_language = desktop.first_start.then(Language::of_windows);
            sender.send_replace(Some(StartupResponse::new(config, warnings, first_language)));
            window.show()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                    if let (Some(state), Some(webview)) = (
                        window.try_state::<DesktopState>(),
                        window.get_webview_window("main"),
                    ) {
                        state.capture(&webview);
                    }
                }
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    operation_close::request_close(window.app_handle());
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())?;
    app.run(|app, event| {
        if let RunEvent::ExitRequested { api, .. } = &event
            && !(operation_close::exit_allowed(app) && projects::exit_allowed(app))
        {
            api.prevent_exit();
            operation_close::request_close(app);
            return;
        }
        #[cfg(windows)]
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit)
            && let Some(watch) = app.try_state::<projectpane_core::services::watch::WatchHub>()
        {
            watch.close();
        }
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit)
            && let Some(remote) = app.try_state::<remote::DesktopRemote>()
        {
            remote.close();
        }
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit)
            && let Some(state) = app.try_state::<DesktopState>()
        {
            state.stop(app.get_webview_window("main").as_ref());
        }
    });
    Ok(())
}
