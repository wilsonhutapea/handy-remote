//! Reads the text field the user is typing in with Windows UI Automation.

use std::time::Duration;

use windows::core::{Result, BOOL};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextPattern2, IUIAutomationTextRange, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Character, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_TextPattern2Id, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
};

/// How long one call may wait for a busy app. Windows waits far longer by default.
const CALL_TIMEOUT: Duration = Duration::from_millis(500);

pub struct Window {
    handle: isize,
    pub title: String,
}

impl Window {
    /// The focused window, unless it is one of Handy's own.
    pub fn focused() -> Option<Self> {
        // SAFETY: plain queries, which fail if the window closes; GetWindowTextW never waits on other processes.
        unsafe {
            let window = GetForegroundWindow();
            let mut process_id = 0;
            GetWindowThreadProcessId(window, Some(&mut process_id));
            if process_id == 0 || process_id == GetCurrentProcessId() {
                return None;
            }
            let mut title = [0; 512];
            let length = GetWindowTextW(window, &mut title) as usize;
            Some(Self {
                handle: window.0 as isize,
                title: String::from_utf16_lossy(&title[..length]),
            })
        }
    }

    fn is_focused(&self) -> bool {
        // SAFETY: takes no arguments and only returns a handle.
        unsafe { GetForegroundWindow().0 as isize == self.handle }
    }
}

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs with the CoInitializeEx in Automation::connect, on the same thread.
        unsafe { CoUninitialize() };
    }
}

/// A connection to UI Automation, for the thread that made it.
pub struct Automation {
    client: IUIAutomation2,
    // Fields drop in order, and COM must outlive the client.
    _com: Com,
}

/// A text field that may be read. Keep it no longer than its [`Automation`].
pub struct Field<'a> {
    element: IUIAutomationElement,
    automation: &'a Automation,
}

impl Automation {
    pub fn connect() -> Result<Self> {
        // SAFETY: COM is initialized before anything uses it.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let com = Com;
            let client: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let timeout = CALL_TIMEOUT.as_millis() as u32;
            client.SetConnectionTimeout(timeout)?;
            client.SetTransactionTimeout(timeout)?;
            client.SetAutoSetFocus(false)?;
            Ok(Self { client, _com: com })
        }
    }

    /// The focused field of `window`. `None` when it must not be read: it holds
    /// a password, runs as administrator, belongs to the browser itself, or the
    /// focus has moved to another window.
    pub fn readable_field(&self, window: &Window) -> Result<Option<Field<'_>>> {
        if crate::utils::foreground_window_is_elevated() {
            return Ok(None);
        }
        // SAFETY: COM stays initialized as long as `self`.
        unsafe {
            let element = self.client.GetFocusedElement()?;
            if !window.is_focused()
                || element.CurrentIsPassword()?.as_bool()
                || self.is_outside_web_page(window, &element)?
            {
                return Ok(None);
            }
            Ok(Some(Field {
                element,
                automation: self,
            }))
        }
    }

    /// Whether `element` belongs to a browser itself, like its address bar, and
    /// not to the page it shows. Pages are documents in every browser, while
    /// the address bar has no name or id that they share.
    unsafe fn is_outside_web_page(
        &self,
        window: &Window,
        element: &IUIAutomationElement,
    ) -> Result<bool> {
        let mut class = [0; 64];
        let length = GetClassNameW(HWND(window.handle as *mut _), &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        if !class.starts_with("Chrome_WidgetWin_") && class != "MozillaWindowClass" {
            return Ok(false);
        }
        let is_document = self.client.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_DocumentControlTypeId.0),
        )?;
        let documents = self.client.CreateTreeWalker(&is_document)?;
        Ok(documents.NormalizeElement(element).is_err())
    }
}

impl Field<'_> {
    /// Whether the user is still in this field of `window`.
    pub fn is_focused(&self, window: &Window) -> Result<bool> {
        if !window.is_focused() {
            return Ok(false);
        }
        let client = &self.automation.client;
        // SAFETY: COM stays initialized as long as `self.automation`.
        unsafe {
            let focused = client.GetFocusedElement()?;
            Ok(client.CompareElements(&focused, &self.element)?.as_bool())
        }
    }

    /// Whether any text in the field is selected.
    pub fn has_selection(&self) -> Result<bool> {
        // SAFETY: COM stays initialized as long as `self.automation`.
        unsafe {
            let cursor = self.cursor_range()?;
            let length = cursor.CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &cursor,
                TextPatternRangeEndpoint_End,
            )?;
            Ok(length != 0)
        }
    }

    /// Up to `before` and `after` characters on each side of the cursor.
    pub fn text_around_cursor(&self, before: usize, after: usize) -> Result<(String, String)> {
        let (before, after) = (before as i32, after as i32);
        // SAFETY: COM stays initialized as long as `self.automation`.
        unsafe {
            let cursor = self.cursor_range()?;
            let left = cursor.Clone()?;
            left.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &cursor,
                TextPatternRangeEndpoint_Start,
            )?;
            left.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -before)?;
            let right = cursor.Clone()?;
            right.MoveEndpointByRange(
                TextPatternRangeEndpoint_Start,
                &cursor,
                TextPatternRangeEndpoint_End,
            )?;
            right.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, after)?;
            Ok((
                left.GetText(2 * before)?.to_string(),
                right.GetText(2 * after)?.to_string(),
            ))
        }
    }

    /// The cursor, or the selection it is part of.
    unsafe fn cursor_range(&self) -> Result<IUIAutomationTextRange> {
        let text: IUIAutomationTextPattern = self.element.GetCurrentPatternAs(UIA_TextPatternId)?;
        if let Ok(selection) = text.GetSelection().and_then(|ranges| ranges.GetElement(0)) {
            return Ok(selection);
        }
        let text: IUIAutomationTextPattern2 =
            self.element.GetCurrentPatternAs(UIA_TextPattern2Id)?;
        text.GetCaretRange(&mut BOOL::default())
    }
}
