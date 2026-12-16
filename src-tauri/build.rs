fn main() {
    // This manifest applies to the featureless helper build (scripts/prepare-worker.mjs and the
    // tests). The packaged helper is rebuilt with the `desktop` feature, where the Tauri resource
    // file already carries Tauri's default manifest and a second one would be a duplicate-resource
    // link error; so the `--shell-menu` host mode sets its DPI mode at runtime instead.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var_os("CARGO_FEATURE_DESKTOP").is_none()
    {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("read-worker.manifest");
        println!("cargo:rerun-if-changed=read-worker.manifest");
        println!("cargo:rustc-link-arg-bin=projectpane-read-worker=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=projectpane-read-worker=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
    #[cfg(feature = "desktop")]
    if tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "update_status",
            "check_update",
            "download_update",
            "cancel_update_download",
            "install_update",
            "open_update_page",
            "list_archive_tools",
            "launch_archive_tool",
            "startup_config",
            "poll_watch",
            "start_listing",
            "read_listing",
            "cancel_listing",
            "set_listing_view",
            "sync_listing",
            "locate_entry",
            "find_entry",
            "activate_entry",
            "release_info",
            "log_location",
            "open_log_folder",
            "record_client_event",
            "set_window_project",
            "set_window_theme",
            "show_window_menu",
            "start_name_search",
            "read_name_search",
            "cancel_name_search",
            "export_to_explorer",
            "import_from_explorer",
            "mark_cut_clipboard",
            "clipboard_sequence",
            "clipboard_state",
            "list_static_verbs",
            "run_static_verb",
            "show_folder_menu",
            "open_folder_in",
            "warm_shell_menu",
            "prepare_shell_menu",
            "file_icons",
            "list_projects",
            "classify_project_roots",
            "reorder_projects",
            "list_favorites",
            "save_favorites",
            "create_project",
            "load_project",
            "rename_project",
            "edit_project",
            "duplicate_project",
            "remove_project",
            "save_project_preset",
            "delete_project_preset",
            "set_project_color",
            "save_project_session",
            "project_close_ready",
            "begin_copy_capture",
            "append_copy_capture",
            "seal_copy_capture",
            "discard_copy_capture",
            "capture_copy_clipboard",
            "publish_copy_capture",
            "export_copy_capture",
            "begin_copy_job",
            "get_copy_job",
            "list_copy_jobs",
            "cancel_copy_job",
            "read_copy_job_outcomes",
            "begin_delete_job",
            "describe_copy_capture",
            "get_operation_state",
            "prepare_operation",
            "capture_transfer",
            "prepare_transfer",
            "execute_operation",
            "cancel_operation",
            "discard_operation",
            "get_operation_report",
            "forget_operation",
            "operation_close_choice",
        ]),
    ))
    .is_err()
    {
        eprintln!("desktop_build_failed");
        std::process::exit(1);
    }
}
