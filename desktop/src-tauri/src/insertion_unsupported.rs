//! Fail-closed shell for platforms whose destination/clipboard adapters are unproven.
use tauri::State;

use crate::platform::insertion_shared::{code, InsertionResult};

#[derive(Default)]
pub struct InsertionState;

#[tauri::command]
pub fn capture_dictation_target(
    session_id: String,
    again: bool,
    state: State<'_, InsertionState>,
) -> Result<(), String> {
    let _ = (session_id, again, state);
    Err(code::UNAVAILABLE.into())
}

#[tauri::command]
pub fn discard_dictation_target(
    session_id: String,
    state: State<'_, InsertionState>,
) -> Result<(), String> {
    // There can be no captured destination here.
    let _ = (session_id, state);
    Ok(())
}

#[tauri::command]
pub fn insert_dictation_text(session_id: String, text: String) -> InsertionResult {
    let _ = (session_id, text);
    InsertionResult::refused(code::UNAVAILABLE)
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    let _ = text;
    Err(code::UNAVAILABLE.into())
}
