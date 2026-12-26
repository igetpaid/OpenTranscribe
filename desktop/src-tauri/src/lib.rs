mod audio;
mod audio_loopback;
mod autostart;
mod commands;
mod engine;
mod engine_runtime;
mod prompts;
mod ffmpeg;
mod groq;
mod history;
mod hotkeys;
pub mod http_api;
mod input;
pub mod local_api;
pub mod mcp;
mod models;
mod modules;
mod neo;
mod provision;
mod settings;
mod single_instance;
mod state;
pub mod subtitles;
mod url_media;
pub mod vkbot;

use crate::state::AppState;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

pub fn run() {
    single_instance::acquire();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let st = app.state::<Arc<AppState>>();
                    if st.capture_mode.load(std::sync::atomic::Ordering::SeqCst)
                        || st
                            .live_block_hotkeys
                            .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        return;
                    }
                    let (hold, toggle, translate_hold, translate_toggle) = {
                        let s = st.settings.lock().unwrap();
                        (
                            s.hold_key.clone(),
                            s.toggle_key.clone(),
                            s.translate_hold_key.clone(),
                            s.translate_toggle_key.clone(),
                        )
                    };
                    let is_hold = tauri_plugin_global_shortcut::Shortcut::try_from(hold.as_str())
                        .map(|h| &h == shortcut)
                        .unwrap_or(false);
                    let is_toggle =
                        tauri_plugin_global_shortcut::Shortcut::try_from(toggle.as_str())
                            .map(|h| &h == shortcut)
                            .unwrap_or(false);
                    let is_translate_hold =
                        tauri_plugin_global_shortcut::Shortcut::try_from(translate_hold.as_str())
                            .map(|h| &h == shortcut)
                            .unwrap_or(false);
                    let is_translate_toggle =
                        tauri_plugin_global_shortcut::Shortcut::try_from(translate_toggle.as_str())
                            .map(|h| &h == shortcut)
                            .unwrap_or(false);

                    match event.state() {
                        ShortcutState::Pressed => {
                            state::dbg(&format!(
                                "hotkey pressed: {}",
                                tauri_plugin_global_shortcut::Shortcut::try_from(
                                    shortcut.to_string().as_str()
                                )
                                .map(|s| s.to_string())
                                .unwrap_or_else(|_| shortcut.to_string())
                            ));
                            if is_hold {
                                let _ = state::start_recording(app, "hold", "hotkey_transcribe");
                            } else if is_translate_hold {
                                let _ = state::start_recording(app, "hold", "hotkey_translate");
                            } else if is_toggle {
                                if st.is_recording() {
                                    state::stop_recording(app);
                                } else {
                                    let _ =
                                        state::start_recording(app, "toggle", "hotkey_transcribe");
                                }
                            } else if is_translate_toggle {
                                if st.is_recording() {
                                    state::stop_recording(app);
                                } else {
                                    let _ =
                                        state::start_recording(app, "toggle", "hotkey_translate");
                                }
                            }
                        }
                        ShortcutState::Released => {
                            if (is_hold || is_translate_hold) && st.is_recording() {
                                state::stop_recording(app);
                            }
                        }
                    }
                })
                .build(),
        )
        .manage(state::AppState::new())
        .setup(|app| {
            let handle = app.handle();
            let state = app.state::<Arc<AppState>>();
            let settings = state.settings.lock().unwrap().clone();
            // Replaces any older Open Transcribe that is still running.
            single_instance::watch_quit_signal(handle.clone());
            // Unpack the bundled PyInstaller runtime once on a fresh install.
            if let Err(e) = crate::engine_runtime::ensure(handle) {
                crate::state::dbg(&format!("startup: {e}"));
            }
            // Lazy self-provisioning: file transcription needs ffmpeg.exe —
            // download it next to the engine on first run, so a fresh PC works
            // "из коробки" without installing anything.
            {
                let h = handle.clone();
                std::thread::spawn(move || {
                    let _ = crate::ffmpeg::ensure(&h);
                });
            }
            // CUDA addon is NOT auto-downloaded on launch: any download must be an
            // explicit, user-confirmed action (see Settings / model install prompt).
            hotkeys::apply_shortcuts(handle, &settings);
            setup_tray(handle)?;
            state::start_notify_poller(handle);
            // Local API for other applications (VK bot, scripts): a named pipe
            // served by this running instance, so no second engine/model is ever
            // loaded. Always on — no port, no token, nothing to configure.
            local_api::start(handle.clone());
            // Optional loopback HTTP transport. Toggle/port are read from the
            // same settings object as the pipe, and can be changed in the UI.
            http_api::sync(handle, None, &settings);
            // Auto-clear history on startup if configured.
            if settings.auto_clear_on_start {
                state::auto_clear_history(&state, &settings);
            }
            // Autostart: keep the Startup shortcut in sync with the settings
            // (self-heals when the portable exe moved) and clean up the old
            // plugin-based registry entry once.
            let _ = crate::autostart::cleanup_legacy_registry();
            let _ =
                crate::autostart::apply_autostart(settings.auto_start, settings.auto_start_tray);
            // Hide to tray only when launched with --tray (set by the autostart
            // shortcut). Regular launches always show the main window.
            let args: Vec<String> = std::env::args().collect();
            let has_tray_arg = args.iter().any(|a| a == "--tray");
            if has_tray_arg {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            } else if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    if !hotkeys::is_quitting() {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::get_system_info,
            commands::start_recording,
            commands::stop_recording,
            commands::start_live,
            commands::start_live_selected,
            commands::stop_live,
            commands::clear_live_text,
            commands::get_live_state,
            commands::start_neo_live,
            commands::stop_neo_live,
            commands::neo_live_active,
            commands::neo_diarize_file,
            commands::neo_diarize_files,
            commands::neo_diarize_files_whisper,
            commands::translate_text,
            commands::save_text_file,
            commands::start_mic_monitor,
            commands::stop_mic_monitor,
            commands::set_settings,
            commands::set_capture_mode,
            commands::list_models,
            commands::all_models,
            commands::model_dirs,
            commands::pick_model_folder,
            commands::list_microphones,
            commands::retry_transcription,
            commands::delete_history_entry,
            commands::clear_history,
            commands::clear_history_except_session,
            commands::show_main,
            commands::export_config,
            commands::import_config,
            commands::test_groq_service,
            commands::open_link,
            commands::ensure_cuda,
            commands::get_acceleration_prompt,
            commands::set_prompt_flag,
            commands::modules_list,
            commands::modules_download,
            commands::modules_verify,
            commands::modules_remove,
            commands::read_text_file,
            commands::write_text_file,
            commands::open_text_file,
            commands::open_result_file,
            commands::quit,
            commands::pick_audio_files,
            commands::pick_output_folder,
            commands::pick_input_folder,
            commands::pick_input_folder_dir,
            commands::expand_drop_paths,
            commands::download_url_media,
            commands::ask_include_nested,
            commands::preview_output_names,
            commands::claim_output_file,
            commands::cleanup_empty_outputs,
            commands::transcribe_files,
            commands::cancel_transcription,
            commands::cancel_file_transcription,
            commands::cancel_diarization,
            commands::cancel_diarize_file,
            commands::clear_vram,
            commands::get_recording_dir,
            commands::open_in_explorer,
            commands::vkbot_status,
            commands::vkbot_start,
            commands::vkbot_stop,
            commands::vkbot_save_config,
            commands::vkbot_set_autostart,
            commands::vkbot_open_log,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenTranscribe");
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Открыть", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Настройки", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &settings, &quit])?;

    let _tray = TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app, ""),
            "settings" => show_main(app, "settings"),
            "quit" => commands::quit(app.clone()),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle(), "");
            }
        })
        .build(app)?;
    Ok(())
}

fn show_main(app: &AppHandle, view: &str) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_skip_taskbar(false);
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    // An empty view keeps the tab exactly as it was (tray icon click / "Открыть"
    // must never reset the user's page); a non-empty view jumps there on purpose.
    if !view.is_empty() {
        let _ = app.emit("open-view", serde_json::json!({ "view": view }));
    }
}
