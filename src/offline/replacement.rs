// SPDX-License-Identifier: GPL-3.0-or-later
//! Replace only a positively identified native selection. Never synthesize
//! deletion, select by keyboard, or write a whole document.
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[cfg(windows)]
use crate::platform::inject;
#[cfg(target_os = "macos")]
use crate::platform::macos::inject;

#[cfg(windows)]
#[path = "replacement/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "replacement/macos.rs"]
mod native;

static INPUT: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
pub fn warmup() {
    native::warmup();
}
#[cfg(windows)]
pub fn shutdown() {
    native::shutdown();
}
const MAX_UNITS: usize = 65_534;

pub(crate) fn interrupted() {
    INPUT.fetch_add(1, Ordering::Relaxed);
}

struct Field {
    value: Vec<u16>,
    selection: Range<usize>,
}

// Do not retain surrounding private text beyond the individual native read.
pub struct Before {
    target: inject::Target,
    identity: native::Identity,
    epoch: u64,
    hash: RandomState,
    context: (u64, u64),
    start: usize,
}

pub struct Receipt {
    before: Before,
    inserted: Vec<u16>,
}

impl Field {
    fn matches(&self, start: usize, text: &[u16], selected: bool) -> bool {
        let Some(end) = start.checked_add(text.len()) else {
            return false;
        };
        let selection = if selected { start..end } else { end..end };
        // Chromium preserves trailing spaces in contenteditable as NBSP.
        // Accept this representation only at the insertion boundary.
        self.selection == selection
            && self.value.get(start..end).is_some_and(|actual| {
                actual == text
                    || (text.last() == Some(&32)
                        && actual.last() == Some(&160)
                        && actual[..actual.len() - 1] == text[..text.len() - 1])
            })
    }

    fn context(&self, range: Range<usize>, hash: &RandomState) -> Option<(u64, u64)> {
        if range.start > range.end || range.end > self.value.len() || self.value.len() > MAX_UNITS {
            return None;
        }
        Some((
            hash.hash_one(&self.value[..range.start]),
            hash.hash_one(&self.value[range.end..]),
        ))
    }
}

pub fn before(target: &inject::Target) -> Option<Before> {
    let epoch = INPUT.load(Ordering::Relaxed);
    inject::validate_for_send(target, 0).ok()?;
    let identity = native::identity(target)?;
    let field = native::read(&identity)?;
    let hash = RandomState::new();
    Some(Before {
        target: target.clone(),
        identity,
        epoch,
        context: field.context(field.selection.clone(), &hash)?,
        hash,
        start: field.selection.start,
    })
}

impl Receipt {
    fn current(&self) -> bool {
        let b = &self.before;
        b.epoch == INPUT.load(Ordering::Relaxed)
            && inject::validate_target(&b.target, 0).is_ok()
            && native::same(&b.identity, &b.target)
    }

    fn verify(&self, selected: bool, text: &[u16]) -> Option<Field> {
        let b = &self.before;
        let field = native::read(&b.identity)?;
        let range = b.start..b.start.checked_add(text.len())?;
        (field.matches(b.start, text, selected)
            && field.context(range, &b.hash)? == b.context
            && self.current())
        .then_some(field)
    }
}

pub fn capture(target: &inject::Target, inserted: &str, before: Option<Before>) -> Option<Receipt> {
    let receipt = Receipt {
        before: before?,
        inserted: inserted.encode_utf16().collect(),
    };
    if !target.allows_history()
        || inserted.is_empty()
        || inserted.contains('\0')
        || !receipt.current()
    {
        return None;
    }
    // SendInput and CGEventPost enqueue work. Give a responsive editor a few
    // frames to consume the final batch; never infer delivery from a timeout.
    for attempt in 0..7 {
        if receipt.verify(false, &receipt.inserted).is_some() {
            return Some(receipt);
        }
        if attempt == 6 || !receipt.current() {
            break;
        }
        std::thread::sleep(Duration::from_millis(4 + attempt * 5));
    }
    None
}

/// Keep the original speech as the translation source but follow the newly
/// verified editor range when the user requests another language.
pub fn replace_and_track(receipt: &mut Receipt, text: &str) -> Result<(), String> {
    replace(receipt, text)?;
    receipt.inserted = text.encode_utf16().collect();
    Ok(())
}

pub fn replace(receipt: &Receipt, text: &str) -> Result<(), String> {
    const CHANGED: &str = "The original text, caret or focused field changed";
    if text.trim().is_empty() || text.contains('\0') || !receipt.current() {
        return Err(CHANGED.into());
    }
    let b = &receipt.before;
    let original = receipt.verify(false, &receipt.inserted).ok_or(CHANGED)?;
    let replacement: Vec<_> = text.encode_utf16().collect();
    let length = original.value.len() - receipt.inserted.len() + replacement.len();
    if length > MAX_UNITS || !native::writable(&b.identity, length) || !receipt.current() {
        return Err("The original field cannot safely accept the translation".into());
    }
    let end = b.start + receipt.inserted.len();
    native::select(&b.identity, b.start..end).ok_or(CHANGED)?;
    // Check again after selecting. Some controls normalize selection bounds or
    // run app code on selection change. Never replace such a selection.
    if receipt.verify(true, &receipt.inserted).is_none() {
        return Err(CHANGED.into());
    }
    if native::write(&b.identity, text).is_none() {
        if receipt.verify(true, &receipt.inserted).is_some() {
            let _ = native::select(&b.identity, end..end);
        }
        return Err("The editor refused the translation".into());
    }
    for attempt in 0..7 {
        if receipt.verify(false, &replacement).is_some() {
            return Ok(());
        }
        if attempt == 6 || !receipt.current() {
            break;
        }
        std::thread::sleep(Duration::from_millis(4 + attempt * 5));
    }
    Err("Could not confirm the editor's change".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(s: &str, selection: Range<usize>) -> Field {
        Field {
            value: s.encode_utf16().collect(),
            selection,
        }
    }

    #[test]
    fn exact_span_rejects_moved_caret_partial_selection_and_edits() {
        let units: Vec<_> = "hello ".encode_utf16().collect();
        assert!(field("ahello !", 7..7).matches(1, &units, false));
        assert!(field("ahello\u{a0}!", 7..7).matches(1, &units, false));
        assert!(!field("ahell\u{a0} !", 7..7).matches(1, &units, false));
        assert!(field("ahello !", 1..7).matches(1, &units, true));
        assert!(!field("ahello !", 6..6).matches(1, &units, false));
        assert!(!field("ahello !", 1..6).matches(1, &units, true));
        assert!(!field("aHello !", 1..7).matches(1, &units, true));
        assert!(!field("ahello !", 1..7).matches(usize::MAX, &units, true));
    }

    #[test]
    fn context_compares_both_sides_in_utf16() {
        let hash = RandomState::new();
        let initial = field("🙂old!", 2..5).context(2..5, &hash).unwrap();
        assert_eq!(field("🙂سلام!", 6..6).context(2..6, &hash), Some(initial));
        assert_ne!(field("🙂سلام?", 6..6).context(2..6, &hash), Some(initial));
        assert_ne!(field("😎سلام!", 6..6).context(2..6, &hash), Some(initial));
        assert!(field("abc", 0..0).context(2..4, &hash).is_none());
    }
}
