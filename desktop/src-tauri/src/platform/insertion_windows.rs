//! Windows: remembers where each dictation started and pastes its words there.
//!
//! The clipboard carries the words. What the user had copied is saved first and
//! put back shortly after the paste, unless they copied something newer. A
//! clipboard that can't be saved never blocks a paste; the result says so. The
//! words are marked so that they stay out of the clipboard history.
use crate::platform::clipboard_shared::{restore_if_owned, ClipboardAdapter};
use crate::platform::focus_windows::{character_before_cursor, nowhere_to_type};
use crate::platform::insertion_shared::{
    apart_from, code, validate_text, Backup, DestinationAdapter, InsertionResult, Targets,
};
use std::{
    mem::size_of,
    ptr,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};
use tauri::{Manager, State, WebviewWindow};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct GuiThreadInfo {
    size: u32,
    flags: u32,
    active: isize,
    focus: isize,
    capture: isize,
    menu_owner: isize,
    move_size: isize,
    caret: isize,
    caret_rect: Rect,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeybdInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
union InputData {
    keyboard: KeybdInput,
    storage: [u64; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Input {
    kind: u32,
    data: InputData,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    fn GetGUIThreadInfo(thread_id: u32, info: *mut GuiThreadInfo) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SendInput(count: u32, input: *const Input, size: i32) -> u32;
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn EnumClipboardFormats(format: u32) -> u32;
    fn GetClipboardData(format: u32) -> isize;
    fn SetClipboardData(format: u32, data: isize) -> isize;
    fn GetClipboardSequenceNumber() -> u32;
    fn GetOpenClipboardWindow() -> isize;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(handle: isize) -> *mut u8;
    fn GlobalUnlock(handle: isize) -> i32;
    fn GlobalFree(handle: isize) -> isize;
    fn GlobalSize(handle: isize) -> usize;
}

const CF_UNICODETEXT: u32 = 13;
/// Next to our words, this keeps them out of the clipboard history (Win+V) and
/// from being synced to the user's other devices.
const NOT_FOR_HISTORY: &str = "ExcludeClipboardContentFromMonitorProcessing";
/// CF_DIB and CF_DIBV5. Windows makes each from the other, so one is enough.
const IMAGE_FORMATS: [u32; 2] = [8, 17];
const GMEM_MOVEABLE: u32 = 2;
/// Room for a large screenshot or photo. Anything bigger is not put back.
const MAX_CLIPBOARD_BYTES: usize = 256 * 1024 * 1024;
const MAX_FORMATS: usize = 256;
/// Some apps only prepare a format when it's asked for; don't wait on many.
const READ_PATIENCE: Duration = Duration::from_millis(750);
/// After every change, Windows itself and clipboard managers open the clipboard
/// again and again for some 40 ms. An app that pastes at such a moment can't,
/// and many then do nothing, without a word. So the others go first.
const OTHERS_FIRST: Duration = Duration::from_millis(45);
/// They are done when nobody had the clipboard open for this long.
const QUIET: Duration = Duration::from_millis(8);
/// The app needs a moment to read the clipboard before it's put back.
const PASTE_SETTLE: Duration = Duration::from_millis(250);
/// How long another app may hold the clipboard before it isn't put back.
const RESTORE_PATIENCE: Duration = Duration::from_secs(3);
/// Longer than the wait for an earlier paste to put its clipboard back.
const TURN_PATIENCE: Duration = Duration::from_secs(5);
const KEYS_PATIENCE: Duration = Duration::from_secs(4);

/// Clipboard formats and their bytes, in the order the source app offered them.
#[derive(Clone, Default)]
struct ClipboardSnapshot(Vec<(u32, Vec<u8>)>);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Target {
    window: isize,
    focus: isize,
    caret: Option<Rect>,
}

impl Target {
    fn same_field(&self, other: &Target) -> bool {
        self.window == other.window && self.focus == other.focus
    }
}

#[derive(Default)]
struct InsertionData {
    targets: Targets<Target>,
    /// Where nothing seemed to take text. Asking again there pastes anyway.
    refused: Option<Target>,
    /// Windows where the user did that. They aren't questioned again.
    trusted: Vec<isize>,
}

#[derive(Default)]
pub struct InsertionState {
    data: Mutex<InsertionData>,
    /// Held from writing the words until the user's clipboard is back, so a
    /// second dictation never saves the first one's words as the user's.
    clipboard: Arc<tokio::sync::Mutex<()>>,
}

impl InsertionState {
    fn data(&self) -> Result<MutexGuard<'_, InsertionData>, String> {
        self.data.lock().map_err(|_| code::STATE_UNAVAILABLE.into())
    }
}

struct NativeDestination;
impl DestinationAdapter for NativeDestination {
    type Target = Target;
    fn capture() -> Result<Target, String> {
        target()
    }
    fn verify(original: &Target) -> Result<(), String> {
        same_target(*original, target()?)
    }
    fn dispatch_paste() -> Result<(), String> {
        paste()
    }
}

fn target() -> Result<Target, String> {
    unsafe {
        let window = GetForegroundWindow();
        if window == 0 {
            return Err(code::NOWHERE.into());
        }
        let mut process = 0;
        let thread_id = GetWindowThreadProcessId(window, &mut process);
        if process == std::process::id() {
            return Err(code::SELF_FOCUSED.into());
        }
        let mut info = GuiThreadInfo {
            size: size_of::<GuiThreadInfo>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(thread_id, &mut info) == 0 || info.focus == 0 {
            return Err(code::NOWHERE.into());
        }
        Ok(Target {
            window,
            focus: info.focus,
            caret: (info.caret != 0).then_some(info.caret_rect),
        })
    }
}

/// The paste waits until no modifier is down: Ctrl+V with Alt or Shift held is
/// a different command in the target app.
fn wait_for_modifiers() -> Result<(), String> {
    let deadline = Instant::now() + KEYS_PATIENCE;
    loop {
        let held = [0x10, 0x11, 0x12, 0x5b, 0x5c]
            .iter()
            .any(|key| unsafe { GetAsyncKeyState(*key) } < 0);
        if !held {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(code::MODIFIERS_HELD.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

struct OpenClipboardGuard;
impl OpenClipboardGuard {
    fn new(owner: isize) -> Result<Self, String> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(code::CLIPBOARD_BUSY.into())
    }
}
impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// Waits until the others are done with the clipboard that was just changed.
fn let_others_look(owner: isize) -> Result<(), String> {
    let changed = Instant::now();
    let mut quiet_since = changed;
    while changed.elapsed() < OTHERS_FIRST || quiet_since.elapsed() < QUIET {
        if changed.elapsed() > OTHERS_FIRST * 5 {
            break;
        }
        thread::sleep(Duration::from_millis(1));
        if unsafe { GetOpenClipboardWindow() } != 0 {
            quiet_since = Instant::now();
        }
    }
    OpenClipboardGuard::new(owner).map(drop)
}

/// GDI handles, owner-drawn and private formats aren't bytes that can be saved.
/// Windows makes the common ones again from what is saved, such as a bitmap
/// from its DIB.
fn handle_format(format: u32) -> bool {
    matches!(
        format,
        2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8e | 0x200..=0x3ff
    )
}

enum Skipped {
    Unreadable,
    TooLarge,
}

fn read_format(format: u32, room: usize) -> Result<Vec<u8>, Skipped> {
    unsafe {
        let handle = GetClipboardData(format);
        if handle == 0 {
            return Err(Skipped::Unreadable);
        }
        let bytes = GlobalSize(handle);
        if bytes == 0 {
            return Err(Skipped::Unreadable);
        }
        if bytes > room {
            return Err(Skipped::TooLarge);
        }
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            return Err(Skipped::Unreadable);
        }
        let content = std::slice::from_raw_parts(pointer, bytes).to_vec();
        GlobalUnlock(handle);
        Ok(content)
    }
}

fn read_clipboard(limit: usize) -> Backup<ClipboardSnapshot> {
    let started = Instant::now();
    let mut saved: Vec<(u32, Vec<u8>)> = Vec::new();
    let (mut total, mut format) = (0usize, 0u32);
    let (mut something, mut too_large) = (false, false);
    loop {
        // An error ends the list like its end does: keep what was read so far.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 || saved.len() >= MAX_FORMATS || started.elapsed() > READ_PATIENCE {
            break;
        }
        something = true;
        let image = IMAGE_FORMATS.contains(&format);
        if handle_format(format)
            || (image && saved.iter().any(|(kept, _)| IMAGE_FORMATS.contains(kept)))
        {
            continue;
        }
        match read_format(format, limit - total) {
            Ok(content) => {
                total += content.len();
                saved.push((format, content));
            }
            Err(Skipped::TooLarge) => too_large = true,
            Err(Skipped::Unreadable) => {}
        }
    }
    Backup {
        lost: too_large || (something && saved.is_empty()),
        contents: ClipboardSnapshot(saved),
    }
}

struct NativeClipboard;
impl ClipboardAdapter for NativeClipboard {
    type Snapshot = ClipboardSnapshot;
    type Revision = u32;
    fn back_up() -> Backup<Self::Snapshot> {
        read_clipboard(MAX_CLIPBOARD_BYTES)
    }
    fn revision() -> Self::Revision {
        unsafe { GetClipboardSequenceNumber() }
    }
    fn contains_text(expected: &str) -> bool {
        clipboard_contains_text(expected)
    }
    fn restore(snapshot: &Self::Snapshot, revision: Self::Revision) -> Result<(), String> {
        if Self::revision() != revision {
            return Err(code::CLIPBOARD_CHANGED.into());
        }
        write_clipboard(&snapshot.0)
    }
}

fn clipboard_contains_text(expected: &str) -> bool {
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle == 0 {
            return false;
        }
        let bytes = GlobalSize(handle);
        let pointer = GlobalLock(handle) as *const u16;
        if pointer.is_null() {
            return false;
        }
        let units = std::slice::from_raw_parts(pointer, bytes / 2);
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units.len());
        let text = String::from_utf16(&units[..end]).ok();
        GlobalUnlock(handle);
        text.as_deref() == Some(expected)
    }
}

/// Replaces the clipboard. Everything is copied into system memory first, so a
/// failure there leaves the clipboard as it was.
fn write_clipboard(formats: &[(u32, Vec<u8>)]) -> Result<(), String> {
    struct Handles(Vec<(u32, isize)>);
    impl Drop for Handles {
        fn drop(&mut self) {
            for (_, handle) in &self.0 {
                unsafe {
                    GlobalFree(*handle);
                }
            }
        }
    }
    let failed = || code::CLIPBOARD_WRITE_FAILED.to_string();
    unsafe {
        let mut handles = Handles(Vec::with_capacity(formats.len()));
        for (format, content) in formats {
            let handle = GlobalAlloc(GMEM_MOVEABLE, content.len());
            if handle == 0 {
                return Err(failed());
            }
            handles.0.push((*format, handle));
            let pointer = GlobalLock(handle);
            if pointer.is_null() {
                return Err(failed());
            }
            ptr::copy_nonoverlapping(content.as_ptr(), pointer, content.len());
            GlobalUnlock(handle);
        }
        if EmptyClipboard() == 0 {
            return Err(failed());
        }
        // Keep the source app's order: apps paste the first format they know.
        handles.0.reverse();
        while let Some((format, handle)) = handles.0.pop() {
            if SetClipboardData(format, handle) == 0 {
                handles.0.push((format, handle));
                return Err(failed());
            }
            // Windows owns a successfully transferred handle.
        }
        Ok(())
    }
}

fn text_format(text: &str) -> (u32, Vec<u8>) {
    let units = text.encode_utf16().chain(Some(0));
    (CF_UNICODETEXT, units.flat_map(u16::to_le_bytes).collect())
}

/// Our words, only there to be pasted.
fn write_words(text: &str) -> Result<(), String> {
    let name: Vec<u16> = NOT_FOR_HISTORY.encode_utf16().chain(Some(0)).collect();
    let mut formats = vec![text_format(text)];
    match unsafe { RegisterClipboardFormatW(name.as_ptr()) } {
        0 => {}
        mark => formats.push((mark, vec![0; 4])),
    }
    write_clipboard(&formats)
}

fn key(vk: u16, up: bool) -> Input {
    Input {
        kind: 1,
        data: InputData {
            keyboard: KeybdInput {
                vk,
                flags: if up { 2 } else { 0 },
                ..Default::default()
            },
        },
    }
}

fn paste() -> Result<(), String> {
    let input = [
        key(0x11, false),
        key(0x56, false),
        key(0x56, true),
        key(0x11, true),
    ];
    if unsafe {
        SendInput(
            input.len() as u32,
            input.as_ptr(),
            size_of::<Input>() as i32,
        )
    } != input.len() as u32
    {
        // A partial submission may have left Ctrl or V held down.
        let release = [key(0x56, true), key(0x11, true)];
        unsafe {
            SendInput(
                release.len() as u32,
                release.as_ptr(),
                size_of::<Input>() as i32,
            );
        }
        return Err(code::PASTE_UNCERTAIN.into());
    }
    Ok(())
}

// The mouse pointer is deliberately not compared: moving it does not change
// where Ctrl+V lands. A click that moves focus or the caret is caught below.
fn same_target(original: Target, current: Target) -> Result<(), String> {
    if !current.same_field(&original) {
        return Err(code::FOCUS_CHANGED.into());
    }
    if current.caret != original.caret {
        return Err(code::CARET_MOVED.into());
    }
    Ok(())
}

/// The user's clipboard, waiting to replace the words we put there.
struct Restore {
    previous: ClipboardSnapshot,
    sequence: u32,
    text: String,
}

impl Restore {
    /// Tries again while another app holds the clipboard, and stops at once if
    /// the user copied something newer.
    fn put_back(&self, owner: isize) {
        let deadline = Instant::now() + RESTORE_PATIENCE;
        while NativeClipboard::revision() == self.sequence {
            let done = OpenClipboardGuard::new(owner).is_ok_and(|_clipboard| {
                restore_if_owned::<NativeClipboard>(&self.previous, self.sequence, &self.text)
                    .is_ok()
            });
            if done || Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Pastes the words where the dictation started. Returns as soon as the keys
/// are sent; the caller finishes the returned `Restore` afterwards.
fn paste_words(
    owner: isize,
    state: &InsertionState,
    session_id: &str,
    text: &str,
) -> Result<(InsertionResult, Target, Restore), String> {
    validate_text(text)?;
    let original = state.data()?.targets.pending(session_id)?;
    wait_for_modifiers()?;
    NativeDestination::verify(&original)?;
    let text = apart_from(character_before_cursor(), text);
    let clipboard = OpenClipboardGuard::new(owner)?;
    let Backup { contents, lost } = NativeClipboard::back_up();
    if let Err(error) = write_words(&text) {
        let _ = write_clipboard(&contents.0);
        return Err(error);
    }
    drop(clipboard);
    let restore = Restore {
        previous: contents,
        sequence: NativeClipboard::revision(),
        text,
    };
    // Recheck after saving the clipboard, immediately before the paste.
    let ready = let_others_look(owner)
        .and_then(|()| NativeDestination::verify(&original))
        .and_then(|()| state.data()?.targets.claim(session_id));
    if let Err(error) = ready {
        restore.put_back(owner);
        return Err(error);
    }
    let result = InsertionResult::attempted(NativeDestination::dispatch_paste(), lost);
    Ok((result, original, restore))
}

/// Our paste moved the caret. A dictation started in the same spot meanwhile
/// belongs right after it.
fn follow_paste(state: &InsertionState, original: Target) {
    let Ok(now) = target() else { return };
    if !now.same_field(&original) {
        return;
    }
    if let Ok(mut data) = state.data() {
        data.targets.follow(|waiting| {
            if *waiting == original {
                *waiting = now;
            }
        });
    }
}

/// Remembers where this dictation's words go. `again` means the user asked to
/// paste at the current place after being told there was nowhere to.
///
/// Runs off the main thread: asking the app in front about its focus can wait.
#[tauri::command(async)]
pub fn capture_dictation_target(
    session_id: String,
    again: bool,
    state: State<'_, InsertionState>,
) -> Result<(), String> {
    state.data()?.targets.forget(&session_id);
    let found = NativeDestination::capture()?;
    let trusted = {
        let mut data = state.data()?;
        let insisted = again && data.refused.is_some_and(|last| last.same_field(&found));
        if insisted && !data.trusted.contains(&found.window) {
            data.trusted.push(found.window);
        }
        data.trusted.contains(&found.window)
    };
    if !trusted && nowhere_to_type(found.window, found.focus) {
        state.data()?.refused = Some(found);
        return Err(code::NOWHERE.into());
    }
    state.data()?.targets.remember(session_id, found);
    Ok(())
}

#[tauri::command]
pub fn discard_dictation_target(
    session_id: String,
    state: State<'_, InsertionState>,
) -> Result<(), String> {
    state.data()?.targets.forget(&session_id);
    Ok(())
}

/// Answers right after the paste, so the overlay can say it's done, and puts
/// the clipboard back afterwards. Runs off the main thread: it waits for keys,
/// and blocking the window thread would stall other apps taking clipboard
/// ownership from us.
#[tauri::command]
pub async fn insert_dictation_text(
    session_id: String,
    text: String,
    window: WebviewWindow,
) -> InsertionResult {
    let result = async {
        let owner = window.hwnd().map_err(|_| code::APP_UNAVAILABLE)?.0 as isize;
        let app = window.app_handle().clone();
        let turn = app.state::<InsertionState>().clipboard.clone().lock_owned();
        let turn = tokio::time::timeout(TURN_PATIENCE, turn)
            .await
            .map_err(|_| code::CLIPBOARD_BUSY)?;
        let (send, receive) = tokio::sync::oneshot::channel();
        tauri::async_runtime::spawn_blocking(move || {
            let _turn = turn;
            let state = app.state::<InsertionState>();
            match paste_words(owner, &state, &session_id, &text) {
                Ok((result, original, restore)) => {
                    let _ = send.send(Ok(result));
                    thread::sleep(PASTE_SETTLE);
                    follow_paste(&state, original);
                    restore.put_back(owner);
                }
                Err(error) => {
                    let _ = send.send(Err(error));
                }
            }
        });
        receive
            .await
            .unwrap_or_else(|_| Err(code::STATE_UNAVAILABLE.into()))
    }
    .await;
    result.unwrap_or_else(InsertionResult::refused)
}

/// A plain copy the user asked for. It replaces the clipboard for good.
#[tauri::command(async)]
pub fn copy_text(text: String, window: WebviewWindow) -> Result<(), String> {
    validate_text(&text)?;
    let owner = window.hwnd().map_err(|_| code::APP_UNAVAILABLE)?.0 as isize;
    let _clipboard = OpenClipboardGuard::new(owner)?;
    write_clipboard(&[text_format(&text)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_target() -> Target {
        Target {
            window: 1,
            focus: 2,
            caret: Some(Rect {
                left: 10,
                top: 20,
                right: 11,
                bottom: 30,
            }),
        }
    }

    #[test]
    fn changed_destinations_refuse_insertion() {
        let original = fixture_target();
        assert!(same_target(original, original).is_ok());
        for (changed, expected) in [
            (
                Target {
                    window: 3,
                    ..original
                },
                code::FOCUS_CHANGED,
            ),
            (
                Target {
                    focus: 4,
                    ..original
                },
                code::FOCUS_CHANGED,
            ),
            (
                Target {
                    caret: None,
                    ..original
                },
                code::CARET_MOVED,
            ),
            (
                Target {
                    caret: Some(Rect {
                        left: 12,
                        ..original.caret.unwrap()
                    }),
                    ..original
                },
                code::CARET_MOVED,
            ),
        ] {
            assert_eq!(same_target(original, changed).unwrap_err(), expected);
        }
    }

    #[test]
    fn formats_that_are_not_bytes_are_skipped_and_ordinary_ones_kept() {
        for format in [
            2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8e, 0x200, 0x2ff, 0x300, 0x3ff,
        ] {
            assert!(handle_format(format), "{format:#x}");
        }
        // Text, DIB, file list, locale, DIBV5 and registered formats (HTML, PNG).
        for format in [1, 7, 8, 13, 15, 16, 17, 0xc001, 0xffff] {
            assert!(!handle_format(format), "{format:#x}");
        }
    }

    /// Uses the real clipboard, and puts back what was on it. Run it alone:
    /// `cargo test --lib device_clipboard -- --ignored`.
    #[test]
    #[ignore = "uses the real clipboard; run on a desktop"]
    fn device_clipboard_image_survives_a_paste() {
        const CF_DIB: u32 = 8;
        const CF_BITMAP: u32 = 2;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsClipboardFormatAvailable(format: u32) -> i32;
        }
        // A 2×2 24-bit image: BITMAPINFOHEADER, then two padded rows.
        let mut image = Vec::new();
        for value in [40i32, 2, 2] {
            image.extend(value.to_le_bytes());
        }
        image.extend(1u16.to_le_bytes());
        image.extend(24u16.to_le_bytes());
        image.extend([0u8; 24]);
        image.extend([
            10u8, 20, 30, 40, 50, 60, 0, 0, 70, 80, 90, 100, 110, 120, 0, 0,
        ]);

        // Puts the user's clipboard back however this test ends.
        struct Users(ClipboardSnapshot);
        impl Drop for Users {
            fn drop(&mut self) {
                if let Ok(_clipboard) = OpenClipboardGuard::new(0) {
                    let _ = write_clipboard(&self.0 .0);
                }
            }
        }
        let open = || OpenClipboardGuard::new(0).expect("clipboard is free");
        let first = open();
        let _users = Users(NativeClipboard::back_up().contents);
        write_clipboard(&[(CF_DIB, image.clone())]).unwrap();
        drop(first);

        // Once closed, Windows also offers the bitmap handle that used to
        // block pasting.
        let _clipboard = open();
        assert!(unsafe { IsClipboardFormatAvailable(CF_BITMAP) } != 0);
        let backup = NativeClipboard::back_up();
        assert!(!backup.lost, "a copied image must be saved");
        let images = backup.contents.0.iter();
        let images = images.filter(|(format, _)| IMAGE_FORMATS.contains(format));
        assert_eq!(images.count(), 1);
        write_words("our words").unwrap();
        assert!(clipboard_contains_text("our words"));
        write_clipboard(&backup.contents.0).unwrap();
        let restored = read_format(CF_DIB, 1024).ok();
        assert_eq!(restored.map(|bytes| bytes[..56].to_vec()), Some(image));
        // Too large to keep: the paste still goes ahead, and says so.
        let oversize = read_clipboard(16);
        assert!(oversize.lost && oversize.contents.0.is_empty());
    }
}
