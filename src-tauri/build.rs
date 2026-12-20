fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[
        "load_all", "save_item", "delete_item", "save_profile", "backup_json", "import_paths", "pick_files", "open_file", "open_files_folder", "open_url", "google_status", "google_set_client", "google_connect", "google_disconnect", "google_sync", "google_primary", "google_auth_url", "notebook_open", "temario_import", "temario_questions", "temario_recall", "plan_create", "jornada_task", "jornada_postpone", "jornada_unfree", "engine_kick", "engine_status", "nlm_check", "tasks_sync", "autostart_set", "nlm_report", "ai_status", "ai_set_key", "ai_analyze", "ai_chat", "ai_reset_chat", "ai_quiz", "mobile_info", "mobile_reset",
    ])))
    .expect("tauri build");
}
