//! Asks the app in front two things about what has the keyboard focus.
//!
//! Whether it clearly can't take text, such as the desktop, a file list or a
//! web page with no box selected. Anything uncertain counts as somewhere to
//! paste. And which character is in front of the cursor, so that words pasted
//! after others get a space. Nothing else is read, and never in password boxes.
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::*;

/// How long a slow app may take to describe its focus before it's trusted.
const PATIENCE: Duration = Duration::from_millis(500);
/// The same for the character. Finished words don't wait long for a space.
const SPACE_PATIENCE: Duration = Duration::from_millis(150);
/// Bounds UI Automation's own calls, so a hung app can't keep the thread.
const CALL_TIMEOUT_MS: u32 = 1_000;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetClassNameW(hwnd: isize, name: *mut u16, count: i32) -> i32;
}

fn class_name(window: isize) -> String {
    let mut buffer = [0u16; 128];
    let length = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

/// The desktop and the taskbar, unless a file name is being edited there.
fn shell_surface(window_class: &str, focus_class: &str) -> bool {
    matches!(
        window_class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) && !focus_class.eq_ignore_ascii_case("Edit")
}

fn rejects_text(kind: UIA_CONTROLTYPE_ID, read_only: Option<bool>) -> bool {
    if read_only == Some(false) {
        return false;
    }
    // A web page with nothing selected is a read-only document. Word processors
    // are documents too, and don't report being read-only.
    if kind == UIA_DocumentControlTypeId {
        return read_only == Some(true);
    }
    [
        UIA_ButtonControlTypeId,
        UIA_SplitButtonControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_RadioButtonControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ImageControlTypeId,
        UIA_ListControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_MenuControlTypeId,
        UIA_MenuBarControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_TabControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_SliderControlTypeId,
        UIA_ProgressBarControlTypeId,
        UIA_ScrollBarControlTypeId,
        UIA_ThumbControlTypeId,
        UIA_HeaderControlTypeId,
        UIA_HeaderItemControlTypeId,
        UIA_SeparatorControlTypeId,
        UIA_StatusBarControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_ToolTipControlTypeId,
    ]
    .contains(&kind)
}

/// Asks on a thread of its own, because another app may never answer. None if
/// it doesn't in time.
fn ask<T: Send + 'static>(
    patience: Duration,
    question: impl FnOnce(&IUIAutomationElement) -> Option<T> + Send + 'static,
) -> Option<T> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let answer = move || unsafe {
        // Declared first, so the COM objects below are released before it.
        let _apartment = Apartment(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok());
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = automation.SetConnectionTimeout(CALL_TIMEOUT_MS);
        let _ = automation.SetTransactionTimeout(CALL_TIMEOUT_MS);
        question(&automation.GetFocusedElement().ok()?)
    };
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("yapyap-focus".into())
        .spawn(move || {
            let _ = send.send(answer());
        })
        .ok()?;
    receive.recv_timeout(patience).ok()?
}

/// True only when nothing that takes text has the focus. Blocks for up to
/// `PATIENCE`; call it off the main thread.
pub(crate) fn nowhere_to_type(window: isize, focus: isize) -> bool {
    if shell_surface(&class_name(window), &class_name(focus)) {
        return true;
    }
    ask(PATIENCE, |element| unsafe {
        let kind = element.CurrentControlType().ok()?;
        let read_only = element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|value| value.CurrentIsReadOnly())
            .ok()
            .map(|value| value.as_bool());
        Some(rejects_text(kind, read_only))
    }) == Some(true)
}

/// The character in front of the cursor or the selected text. None at the start,
/// or where the app doesn't say. Blocks for up to `SPACE_PATIENCE`.
pub(crate) fn character_before_cursor() -> Option<char> {
    ask(SPACE_PATIENCE, |element| unsafe {
        if element.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let pattern = element
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        let range = pattern.GetSelection().ok()?.GetElement(0).ok()?;
        let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
        range.MoveEndpointByRange(end, &range, start).ok()?;
        let moved = range.MoveEndpointByUnit(start, TextUnit_Character, -1);
        // Some browsers go on into the page in front of the text box.
        let outside = range.CompareEndpoints(start, &pattern.DocumentRange().ok()?, start);
        if moved.ok()? == 0 || outside.ok()? < 0 {
            return None;
        }
        range.GetText(8).ok()?.to_string().chars().next_back()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clear_non_text_focus_counts_as_nowhere() {
        for kind in [
            UIA_ListItemControlTypeId,
            UIA_ButtonControlTypeId,
            UIA_TreeItemControlTypeId,
            UIA_HyperlinkControlTypeId,
        ] {
            assert!(rejects_text(kind, None));
            assert!(rejects_text(kind, Some(true)));
            // A list item being renamed, or any control that says it takes text.
            assert!(!rejects_text(kind, Some(false)));
        }
        // Web page without a selected box, against a word processor's page.
        assert!(rejects_text(UIA_DocumentControlTypeId, Some(true)));
        assert!(!rejects_text(UIA_DocumentControlTypeId, None));
        // Text boxes, terminals, spreadsheets and unknown controls are trusted.
        for kind in [
            UIA_EditControlTypeId,
            UIA_TextControlTypeId,
            UIA_ComboBoxControlTypeId,
            UIA_DataItemControlTypeId,
            UIA_CustomControlTypeId,
            UIA_PaneControlTypeId,
            UIA_WindowControlTypeId,
            UIA_GroupControlTypeId,
        ] {
            assert!(!rejects_text(kind, None));
            assert!(!rejects_text(kind, Some(true)));
        }
    }

    #[test]
    fn desktop_and_taskbar_take_text_only_while_renaming() {
        assert!(shell_surface("Progman", "SysListView32"));
        assert!(shell_surface("Shell_TrayWnd", "Shell_TrayWnd"));
        assert!(!shell_surface("WorkerW", "Edit"));
        assert!(!shell_surface("Notepad", "RichEditD2DPT"));
    }
}
