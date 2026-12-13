//! Reads the text of the focused field through the OS accessibility API, for
//! learning from corrections. Password fields are never read. Used only on the
//! correction-watch thread; nothing read here is stored or sent.
use crate::correction_watch::FieldReader;

#[cfg(windows)]
mod imp {
    use super::FieldReader;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
        IUIAutomationValuePattern, UIA_TextPatternId, UIA_ValuePatternId,
    };

    const MAX_CHARS: i32 = 200_000;

    pub struct Reader {
        automation: Option<IUIAutomation>,
        com: bool,
    }

    impl Reader {
        pub fn new() -> Option<Self> {
            unsafe {
                let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                let automation: Option<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
                let reader = Self { automation, com };
                reader.automation.is_some().then_some(reader)
            }
        }
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            // Release COM objects before leaving the apartment.
            self.automation = None;
            if self.com {
                unsafe { CoUninitialize() };
            }
        }
    }

    impl FieldReader for Reader {
        type Element = IUIAutomationElement;

        fn focused(&self) -> Option<(IUIAutomationElement, String)> {
            unsafe {
                let element = self.automation.as_ref()?.GetFocusedElement().ok()?;
                if element.CurrentIsPassword().ok()?.as_bool() {
                    return None;
                }
                if let Ok(pattern) =
                    element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                {
                    if let Ok(text) = pattern.DocumentRange().and_then(|r| r.GetText(MAX_CHARS)) {
                        return Some((element, text.to_string()));
                    }
                }
                let pattern = element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()?;
                let text = pattern.CurrentValue().ok()?.to_string();
                Some((element, text))
            }
        }

        fn same(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
            let Some(automation) = self.automation.as_ref() else {
                return false;
            };
            unsafe {
                automation
                    .CompareElements(a, b)
                    .is_ok_and(|same| same.as_bool())
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::FieldReader;
    use core_foundation::{
        base::{CFEqual, CFGetTypeID, CFRelease, CFTypeRef, TCFType},
        string::{CFString, CFStringRef},
    };

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> CFTypeRef;
        fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
        fn AXUIElementCopyAttributeValue(
            element: CFTypeRef,
            name: CFStringRef,
            value: *mut CFTypeRef,
        ) -> i32;
        fn AXIsProcessTrusted() -> bool;
    }

    pub struct Owned(CFTypeRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    fn copy(element: CFTypeRef, name: &str) -> Option<Owned> {
        let name = CFString::new(name);
        let mut value: CFTypeRef = std::ptr::null();
        let status = unsafe {
            AXUIElementCopyAttributeValue(element, name.as_concrete_TypeRef(), &mut value)
        };
        (status == 0 && !value.is_null()).then(|| Owned(value))
    }

    fn string(value: &Owned) -> Option<String> {
        unsafe {
            if CFGetTypeID(value.0) != CFString::type_id() {
                return None;
            }
            Some(CFString::wrap_under_get_rule(value.0 as CFStringRef).to_string())
        }
    }

    pub struct Reader {
        system: Owned,
    }

    impl Reader {
        pub fn new() -> Option<Self> {
            unsafe {
                if !AXIsProcessTrusted() {
                    return None;
                }
                let system = AXUIElementCreateSystemWide();
                if system.is_null() {
                    return None;
                }
                AXUIElementSetMessagingTimeout(system, 0.3);
                Some(Self {
                    system: Owned(system),
                })
            }
        }
    }

    impl FieldReader for Reader {
        type Element = Owned;

        fn focused(&self) -> Option<(Owned, String)> {
            let element = copy(self.system.0, "AXFocusedUIElement")?;
            for attribute in ["AXRole", "AXSubrole"] {
                if copy(element.0, attribute)
                    .and_then(|v| string(&v))
                    .is_some_and(|role| role == "AXSecureTextField")
                {
                    return None;
                }
            }
            let text = string(&copy(element.0, "AXValue")?)?;
            Some((element, text))
        }

        fn same(&self, a: &Owned, b: &Owned) -> bool {
            unsafe { CFEqual(a.0, b.0) != 0 }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::FieldReader;

    pub struct Reader;
    impl Reader {
        pub fn new() -> Option<Self> {
            None
        }
    }
    impl FieldReader for Reader {
        type Element = ();
        fn focused(&self) -> Option<((), String)> {
            None
        }
        fn same(&self, _: &(), _: &()) -> bool {
            false
        }
    }
}

pub use imp::Reader;
