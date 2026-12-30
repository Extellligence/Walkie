// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Field, MAX_UNITS, Range, inject};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFRange, CFRetained, CFString, CFType};
use std::ptr::NonNull;

pub(super) type Identity = inject::SendCf;
const SELECTION: &str = "AXSelectedTextRange";
const SELECTED: &str = "AXSelectedText";

fn element(id: &Identity) -> Option<CFRetained<AXUIElement>> {
    id.0.clone().downcast::<AXUIElement>().ok()
}

fn get(el: &AXUIElement, key: &'static str) -> Option<CFRetained<CFType>> {
    let mut out = std::ptr::null();
    // AX Copy returns a retained object. Check its runtime type before use.
    let result = unsafe {
        el.copy_attribute_value(&CFString::from_static_str(key), NonNull::from(&mut out))
    };
    if result != AXError::Success {
        return None;
    }
    Some(unsafe { CFRetained::from_raw(NonNull::new(out.cast_mut())?) })
}

pub(super) fn identity(target: &inject::Target) -> Option<Identity> {
    let id = target.focused.clone()?;
    let el = element(&id)?;
    if unsafe { el.set_messaging_timeout(0.1) } != AXError::Success {
        return None;
    }
    Some(id)
}

// Missing subroles are normal on a plain Cocoa text view. Transport errors,
// missing roles, a secure subrole and unknown control types all fail closed.
fn plain_text(el: &AXUIElement) -> Option<()> {
    let role = get(el, "AXRole")?.downcast::<CFString>().ok()?;
    if !matches!(
        role.to_string().as_str(),
        "AXTextField" | "AXTextArea" | "AXComboBox"
    ) {
        return None;
    }
    let mut out = std::ptr::null();
    let result = unsafe {
        el.copy_attribute_value(
            &CFString::from_static_str("AXSubrole"),
            NonNull::from(&mut out),
        )
    };
    match result {
        AXError::AttributeUnsupported | AXError::NoValue => Some(()),
        AXError::Success => {
            let value = unsafe { CFRetained::from_raw(NonNull::new(out.cast_mut())?) };
            let role = value.downcast::<CFString>().ok()?;
            (!role.to_string().to_ascii_lowercase().contains("secure")).then_some(())
        }
        _ => None,
    }
}

// validate_target already re-reads the focused AX element and compares CFEqual.
pub(super) fn same(_: &Identity, target: &inject::Target) -> bool {
    target.focused.is_some()
}

pub(super) fn read(id: &Identity) -> Option<Field> {
    let el = element(id)?;
    plain_text(&el)?;
    let value = get(&el, "AXValue")?.downcast::<CFString>().ok()?;
    if value.length() as usize > MAX_UNITS {
        return None;
    }
    let attr = get(&el, SELECTION)?.downcast::<AXValue>().ok()?;
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    if !unsafe { attr.value(AXValueType::CFRange, NonNull::from(&mut range).cast()) }
        || range.location < 0
        || range.length < 0
    {
        return None;
    }
    let start = range.location as usize;
    let selection = start..start.checked_add(range.length as usize)?;
    Some(Field {
        value: value.to_string().encode_utf16().collect(),
        selection,
    })
}

pub(super) fn writable(id: &Identity, _: usize) -> bool {
    let Some(el) = element(id) else {
        return false;
    };
    [SELECTION, SELECTED].iter().all(|key| {
        let mut yes = 0;
        unsafe {
            el.is_attribute_settable(&CFString::from_static_str(key), NonNull::from(&mut yes))
                == AXError::Success
                && yes != 0
        }
    })
}

pub(super) fn select(id: &Identity, range: Range<usize>) -> Option<()> {
    let mut r = CFRange {
        location: range.start as isize,
        length: range.len() as isize,
    };
    let value = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut r).cast())? };
    let result =
        unsafe { element(id)?.set_attribute_value(&CFString::from_static_str(SELECTION), &value) };
    (result == AXError::Success).then_some(())
}

pub(super) fn write(id: &Identity, text: &str) -> Option<()> {
    let result = unsafe {
        element(id)?.set_attribute_value(
            &CFString::from_static_str(SELECTED),
            &CFString::from_str(text),
        )
    };
    (result == AXError::Success).then_some(())
}
