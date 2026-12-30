// SPDX-License-Identifier: GPL-3.0-or-later
//! TextPattern selection for editors hosted inside a shared HWND, including
//! Chromium. All COM pointers live on the core thread, never the hook thread.
use super::{Field, MAX_UNITS, Range, inject};
use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::core::BSTR;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Focus {
    token: u64,
    target: inject::Target,
    element: IUIAutomationElement,
    pattern: IUIAutomationTextPattern,
    hash: RandomState,
    selected: Cell<Option<u64>>,
}
struct Client {
    focus: Option<Focus>,
    api: IUIAutomation2,
    _apartment: Apartment,
}
thread_local! {static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };}
static NEXT: AtomicU64 = AtomicU64::new(1);

impl Client {
    fn new() -> Option<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            let apartment = Apartment;
            let api: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            api.SetConnectionTimeout(150).ok()?;
            api.SetTransactionTimeout(120).ok()?;
            Some(Self {
                api,
                focus: None,
                _apartment: apartment,
            })
        }
    }

    fn focused(&self) -> Option<IUIAutomationElement> {
        unsafe {
            let item = self.api.GetFocusedElement().ok()?;
            if !item.CurrentHasKeyboardFocus().ok()?.as_bool()
                || item.CurrentIsPassword().ok()?.as_bool()
                || !item.CurrentIsEnabled().ok()?.as_bool()
                || ![UIA_EditControlTypeId, UIA_DocumentControlTypeId]
                    .contains(&item.CurrentControlType().ok()?)
            {
                return None;
            }
            Some(item)
        }
    }
}

pub(super) fn warmup() {
    CLIENT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Client::new();
        }
        if let Some(client) = slot.as_mut() {
            // Ask Chromium to activate accessibility before dictation completes.
            let _ = unsafe { client.api.GetFocusedElement() };
        }
    });
}

pub(super) fn shutdown() {
    CLIENT.with(|slot| {
        slot.borrow_mut().take();
    });
}

pub(super) fn identify(target: &inject::Target) -> Option<u64> {
    CLIENT.with(|slot| {
        let mut slot = slot.try_borrow_mut().ok()?;
        if slot.is_none() {
            *slot = Client::new();
        }
        let c = slot.as_mut()?;
        c.focus = None;
        let element = c.focused()?;
        let pattern = unsafe { element.GetCurrentPatternAs(UIA_TextPatternId).ok()? };
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        c.focus = Some(Focus {
            token,
            element,
            pattern,
            hash: RandomState::new(),
            selected: Cell::new(None),
            target: target.clone(),
        });
        Some(token)
    })
}
fn with_focus<T>(token: u64, f: impl FnOnce(&Focus) -> Option<T>) -> Option<T> {
    CLIENT.with(|slot| {
        let slot = slot.try_borrow().ok()?;
        let c = slot.as_ref()?;
        let item = c.focus.as_ref().filter(|v| v.token == token)?;
        if !unsafe {
            c.api
                .CompareElements(&item.element, &c.focused()?)
                .ok()?
                .as_bool()
        } {
            return None;
        }
        inject::validate_for_send(&item.target, 0).ok()?;
        f(item)
    })
}
pub(super) fn current(token: u64) -> bool {
    with_focus(token, |_| Some(())).is_some()
}

fn selection(f: &Focus) -> Option<IUIAutomationTextRange> {
    unsafe {
        let ranges = f.pattern.GetSelection().ok()?;
        if ranges.Length().ok()? != 1 {
            return None;
        }
        let r = ranges.GetElement(0).ok()?;
        // Never send text into a document whose editability is uncertain.
        let writable = r
            .GetAttributeValue(UIA_IsReadOnlyAttributeId)
            .ok()
            .and_then(|v| bool::try_from(&v).ok())
            .map(|ro| !ro)
            .or_else(|| {
                f.element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()?
                    .CurrentIsReadOnly()
                    .ok()
                    .map(|ro| !ro.as_bool())
            })?;
        writable.then_some(r)
    }
}
fn text(range: &IUIAutomationTextRange) -> Option<BSTR> {
    let s = unsafe { range.GetText((MAX_UNITS + 1) as i32).ok()? };
    (s.len() <= MAX_UNITS).then_some(s)
}
pub(super) fn read(token: u64) -> Option<Field> {
    with_focus(token, |f| unsafe {
        let sel = selection(f)?;
        let doc = f.pattern.DocumentRange().ok()?;
        let value = text(&doc)?.as_wide().to_vec();
        doc.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &sel,
            TextPatternRangeEndpoint_Start,
        )
        .ok()?;
        let prefix = text(&doc)?;
        let selected = text(&sel)?;
        let range = prefix.len()..prefix.len() + selected.len();
        if !value.starts_with(prefix.as_wide()) || value.get(range.clone())? != selected.as_wide() {
            return None;
        }
        Some(Field {
            value,
            selection: range,
        })
    })
}

pub(super) fn select(token: u64, range: Range<usize>) -> Option<()> {
    with_focus(token, |f| unsafe {
        let caret = selection(f)?;
        if range.is_empty() {
            caret
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_Start,
                    &caret,
                    TextPatternRangeEndpoint_End,
                )
                .ok()?;
            return caret.Select().ok();
        }
        let doc = f.pattern.DocumentRange().ok()?;
        doc.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &caret,
            TextPatternRangeEndpoint_Start,
        )
        .ok()?;
        let prefix = text(&doc)?;
        if prefix.len() != range.end || !text(&caret)?.is_empty() {
            return None;
        }
        // TextUnit_Character counts vary by provider for combining marks and
        // emoji. Search backwards and require an exact endpoint at the caret.
        let needle = BSTR::from_wide(prefix.as_wide().get(range)?).ok()?;
        let found = doc.FindText(&needle, true, false).ok().or_else(|| {
            // Some Qt providers implement endpoint navigation but no FindText.
            let r = caret.Clone().ok()?;
            let count = String::from_utf16(needle.as_wide()).ok()?.chars().count() as i32;
            r.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -count)
                .ok()?;
            Some(r)
        })?;
        if found
            .CompareEndpoints(
                TextPatternRangeEndpoint_End,
                &caret,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?
            != 0
            || text(&found)? != needle
        {
            return None;
        }
        f.selected.set(Some(f.hash.hash_one(needle.as_wide())));
        found.Select().ok()
    })
}

pub(super) fn write(token: u64, value: &str) -> Option<()> {
    if value.chars().any(char::is_control) {
        return None;
    }
    let inputs: Vec<_> = value
        .encode_utf16()
        .flat_map(|u| [inject::unit(u, false), inject::unit(u, true)])
        .collect();
    with_focus(token, |f| {
        let selected = text(&selection(f)?)?;
        if selected.is_empty() || f.selected.take() != Some(f.hash.hash_one(selected.as_wide())) {
            return None;
        }
        inject::validate_target(&f.target, 0).ok()?;
        // Enqueue one contiguous batch. No simulated delete, paste or Enter.
        let n = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        (n as usize == inputs.len()).then_some(())
    })
}

#[test]
#[ignore = "focus a disposable T3 Code prompt or Qt text editor for this read-only probe"]
fn focused_editor_exposes_writable_text_range() {
    warmup();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let target = inject::snapshot_target();
    let id = identify(&target).expect("focused control must offer UI Automation TextPattern");
    let field = read(id).expect("expected one readable and writable selection");
    assert!(field.selection.end <= field.value.len());
    assert!(current(id));
    shutdown();
}
