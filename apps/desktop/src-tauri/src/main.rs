//! Inkline for the desktop: a Tauri host around `inkline-ops` (docs/01 ADR-01).
//!
//! The host manages a window, answers the IPC commands of docs/03 §4.1 and serves the `inkline`
//! protocol. It holds no logic of its own: whatever is done with a book is done by
//! `inkline-ops`, and nothing here touches SQL or a ZIP container.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod error;
mod launch;
mod protocol;
mod state;

#[cfg(test)]
mod tests;

use tauri::Manager;

fn main() {
    let context = tauri::generate_context!();
    let framed_by = state::app_origin(dev_url(&context));
    let launch_files = launch::epub_paths_from_args(std::env::args_os().skip(1));
    let host = match state::AppState::new(framed_by, launch_files) {
        Ok(host) => host,
        Err(error) => exit_with(format!("Inkline cannot open its library.\n\n{error}")),
    };
    if let Err(error) = run(host, context) {
        exit_with(format!("Inkline cannot start.\n\n{error}"));
    }
}

/// While developing, the window lives on the development server; that is the origin a
/// chapter's `frame-ancestors` has to name.
#[cfg(dev)]
fn dev_url(context: &tauri::Context<tauri::Wry>) -> Option<&str> {
    context
        .config()
        .build
        .dev_url
        .as_ref()
        .map(|url| url.as_str())
}

/// In a release the window lives on the app's own origin, which needs no lookup.
#[cfg(not(dev))]
fn dev_url(_context: &tauri::Context<tauri::Wry>) -> Option<&str> {
    None
}

fn run(host: state::AppState, context: tauri::Context<tauri::Wry>) -> tauri::Result<()> {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let paths = launch::epub_paths_from_args(
                args.iter()
                    .skip(1)
                    .map(|arg| launch::resolve_with_cwd(arg, &cwd)),
            );
            if let Some(window) = app.get_webview_window(state::MAIN_WINDOW) {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            if !paths.is_empty() {
                use tauri::Emitter;
                let _ = app.emit(state::OPEN_FILES_EVENT, &paths);
            }
        }))
        .manage(host)
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::cmd_open_book,
            commands::cmd_open_book_by_id,
            commands::cmd_list_library,
            commands::cmd_remove_book,
            commands::cmd_ensure_indexed,
            commands::cmd_search_book,
            commands::cmd_save_progress,
            commands::cmd_list_bookmarks,
            commands::cmd_add_bookmark,
            commands::cmd_delete_bookmark,
            commands::cmd_list_annotations,
            commands::cmd_add_annotation,
            commands::cmd_update_annotation,
            commands::cmd_delete_annotation,
            commands::cmd_export_annotations_markdown,
            commands::cmd_get_settings,
            commands::cmd_save_settings,
            commands::cmd_get_workspace_tabs,
            commands::cmd_save_workspace_tabs,
            commands::cmd_protocol_origin,
            commands::cmd_export_annotations_markdown_to,
            commands::cmd_take_launch_files,
        ])
        .register_asynchronous_uri_scheme_protocol(
            protocol::SCHEME,
            |context, request, responder| {
                // Chapters are read and sanitized off the window's thread: it stays responsive
                // while a large one is prepared.
                let app = context.app_handle().clone();
                let webview = context.webview_label().to_owned();
                let uri = request.uri().to_string();
                tauri::async_runtime::spawn_blocking(move || {
                    let host = app.state::<state::AppState>();
                    responder.respond(protocol::respond(&host, &webview, &uri));
                });
            },
        )
        .run(context)
}

/// Says what went wrong in a dialog of its own and ends: with no library there is no window
/// to show it in.
fn exit_with(message: String) -> ! {
    let said = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            let handle = app.handle().clone();
            app.dialog()
                .message(message)
                .title("Inkline")
                .kind(MessageDialogKind::Error)
                .show(move |_| handle.exit(1));
            Ok(())
        })
        .build(tauri::generate_context!())
        .map(|app| app.run(|_, _| {}));
    // The dialog ends the app once it has been read; whatever else happens, this is the end.
    let _ = said;
    std::process::exit(1)
}
