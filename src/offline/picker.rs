// SPDX-License-Identifier: GPL-3.0-or-later
//! Nonactivating popover. The original app remains foreground throughout.
//! Only the visible list receives search keys. Once chosen, only Escape is routed.
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

#[cfg(windows)]
#[path = "picker/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "picker/macos.rs"]
mod native;

const COUNT: usize = 6;
static NEXT: AtomicU64 = AtomicU64::new(1);
static ACTIVE: AtomicU64 = AtomicU64::new(0);
static LIST: AtomicU64 = AtomicU64::new(0);
static CHANNEL: Mutex<Option<mpsc::Sender<Action>>> = Mutex::new(None);

enum Action {
    Type(char),
    Erase,
    Up,
    Down,
    Previous,
    Next,
    Enter,
    Click(usize),
    Cancel,
    Stop,
    Status(String, bool),
}

pub(crate) fn selecting() -> bool {
    let id = LIST.load(Ordering::Acquire);
    id != 0 && ACTIVE.load(Ordering::Acquire) == id
}

pub(crate) fn mouse_down(x: i32, y: i32) {
    if ACTIVE.load(Ordering::Acquire) != 0 && native::inside(x, y) {
        return;
    }
    super::replacement::interrupted();
    if selecting()
        && let Ok(channel) = CHANNEL.try_lock()
        && let Some(tx) = channel.as_ref()
    {
        let _ = tx.send(Action::Cancel);
    }
}

pub(crate) fn key(code: u16) -> bool {
    let id = ACTIVE.load(Ordering::Acquire);
    if id == 0 || !native::receives_keys() {
        return false;
    }
    let Some(action) = native::key(code) else {
        return false;
    };
    if !matches!(action, Action::Cancel) && !selecting() {
        return false;
    }
    let Ok(ch) = CHANNEL.try_lock() else {
        return false;
    };
    id == ACTIVE.load(Ordering::Acquire) && ch.as_ref().is_some_and(|tx| tx.send(action).is_ok())
}

fn send(action: Action) {
    if let Some(tx) = CHANNEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(action);
    }
}

pub fn close() {
    let mut slot = CHANNEL.lock().unwrap_or_else(|e| e.into_inner());
    ACTIVE.store(0, Ordering::Release);
    LIST.store(0, Ordering::Release);
    if let Some(tx) = slot.take() {
        let _ = tx.send(Action::Stop);
    }
}

pub fn status(message: String, finished: bool) {
    send(Action::Status(message, finished));
}

struct List {
    rows: Vec<(String, String)>,
    query: String,
    matches: Vec<usize>,
    selected: usize,
}

impl List {
    fn new(rows: Vec<(String, String)>) -> Self {
        Self {
            matches: (0..rows.len()).collect(),
            rows,
            query: String::new(),
            selected: 0,
        }
    }

    fn filter(&mut self) {
        self.selected = 0;
        self.matches = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, (code, title))| {
                (code.to_lowercase().contains(&self.query)
                    || title.to_lowercase().contains(&self.query))
                .then_some(i)
            })
            .collect();
    }

    fn offset(&self) -> usize {
        self.selected / COUNT * COUNT
    }

    fn input(&mut self, action: Action) -> Option<String> {
        match action {
            Action::Type(c) if self.query.len() < 48 => {
                self.query.push(c);
                self.filter();
            }
            Action::Erase => {
                self.query.pop();
                self.filter();
            }
            Action::Up => {
                self.selected = self
                    .selected
                    .checked_sub(1)
                    .unwrap_or_else(|| self.matches.len().saturating_sub(1))
            }
            Action::Down => self.selected = (self.selected + 1) % self.matches.len().max(1),
            Action::Previous => {
                self.selected = self
                    .offset()
                    .checked_sub(COUNT)
                    .unwrap_or_else(|| self.matches.len().saturating_sub(1) / COUNT * COUNT)
            }
            Action::Next => {
                self.selected = if self.offset() + COUNT >= self.matches.len() {
                    0
                } else {
                    self.offset() + COUNT
                }
            }
            Action::Enter | Action::Click(_) => {
                let idx = if let Action::Click(row) = action {
                    self.offset() + row
                } else {
                    self.selected
                };
                return Some(self.rows[*self.matches.get(idx)?].0.clone());
            }
            _ => {}
        }
        None
    }

    fn view(&self) -> View {
        let rows = self
            .matches
            .iter()
            .skip(self.offset())
            .take(COUNT)
            .map(|&i| self.rows[i].1.clone())
            .collect();
        View {
            heading: if self.query.is_empty() {
                "Search languages…".into()
            } else {
                self.query.clone()
            },
            rows,
            selected: self.selected - self.offset(),
            status: false,
            finished: false,
        }
    }
}

struct View {
    heading: String,
    rows: Vec<String>,
    selected: usize,
    status: bool,
    finished: bool,
}

impl View {
    fn footer(&self) -> &'static str {
        if self.finished {
            "Dismiss"
        } else if self.status {
            "Cancel   ·   Esc"
        } else if self.rows.is_empty() {
            "No matches   ·   Esc to close"
        } else {
            "↑ ↓   Navigate      Enter   Translate      Esc   Close"
        }
    }
}

pub fn show(
    rows: Vec<(String, String)>,
    choose: impl FnOnce(String) + Send + 'static,
    cancel: impl FnOnce() + Send + 'static,
) {
    close();
    let (tx, rx) = mpsc::channel();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    *CHANNEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    ACTIVE.store(id, Ordering::Release);
    std::thread::spawn(move || {
        let mut list = List::new(rows);
        let mut choose = Some(choose);
        let mut cancel = Some(cancel);
        let mut expiry = None;
        let mut last_status = None;
        let mut view = list.view();
        let Some(mut window) = native::Window::new(id) else {
            if ACTIVE
                .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                cancel.take().unwrap()();
            }
            return;
        };
        window.draw(view);
        if id != ACTIVE.load(Ordering::Acquire) {
            return;
        }
        if !list.rows.is_empty() {
            LIST.store(id, Ordering::Release);
        }
        while id == ACTIVE.load(Ordering::Acquire) {
            let action = match rx.recv_timeout(Duration::from_millis(native::Window::TICK_MS)) {
                Ok(action) => action,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if expiry.is_some_and(|end| Instant::now() >= end) {
                        break;
                    }
                    if !window.focused() && choose.is_some() {
                        Action::Cancel
                    } else {
                        window.pump();
                        continue;
                    }
                }
                Err(_) => break,
            };
            if id != ACTIVE.load(Ordering::Acquire) {
                break;
            }
            match action {
                Action::Stop => break,
                Action::Cancel => {
                    if expiry.is_some() {
                        break;
                    }
                    LIST.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
                        .ok();
                    if let Some(callback) = cancel.take() {
                        callback();
                    }
                    view = View {
                        heading: "Translation cancelled".into(),
                        rows: vec![],
                        selected: 0,
                        status: true,
                        finished: true,
                    };
                    expiry = Some(Instant::now() + Duration::from_millis(900));
                    choose = None;
                }
                Action::Status(message, finished) => {
                    if expiry.is_some() {
                        continue;
                    }
                    // Coalesce download callbacks while keeping Cancel responsive.
                    let now = Instant::now();
                    if !finished
                        && message.ends_with('%')
                        && last_status.is_some_and(|last| {
                            now.duration_since(last) < Duration::from_millis(50)
                        })
                    {
                        continue;
                    }
                    last_status = message.ends_with('%').then_some(now);
                    LIST.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
                        .ok();
                    view = View {
                        heading: message,
                        rows: vec![],
                        selected: 0,
                        status: true,
                        finished,
                    };
                    if finished {
                        expiry = Some(Instant::now() + Duration::from_secs(5));
                    }
                    choose = None;
                }
                action if choose.is_some() => {
                    if let Some(code) = list.input(action) {
                        LIST.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
                            .ok();
                        view = View {
                            heading: "Preparing translation…".into(),
                            rows: vec![],
                            selected: 0,
                            status: true,
                            finished: false,
                        };
                        choose.take().unwrap()(code);
                    } else {
                        view = list.view();
                    }
                }
                _ => continue,
            }
            window.draw(view);
            window.pump();
        }
        LIST.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
            .ok();
        ACTIVE
            .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed)
            .ok();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointer_paging_wraps_and_ignores_empty_rows() {
        let mut list = List::new((0..8).map(|i| (i.to_string(), i.to_string())).collect());
        list.input(Action::Next);
        assert_eq!(list.input(Action::Click(1)).as_deref(), Some("7"));
        assert_eq!(list.input(Action::Click(2)), None);
        list.input(Action::Next);
        assert_eq!(list.input(Action::Click(0)).as_deref(), Some("0"));
        list.input(Action::Previous);
        assert_eq!(list.input(Action::Enter).as_deref(), Some("6"));
    }

    #[test]
    fn search_keeps_rank_and_selects_only_visible_matches() {
        let mut list = List::new(vec![
            ("fa".into(), "★ Persian".into()),
            ("fr".into(), "French".into()),
        ]);
        assert_eq!(list.input(Action::Enter).as_deref(), Some("fa"));
        list.input(Action::Type('f'));
        list.input(Action::Up);
        assert_eq!(list.input(Action::Enter).as_deref(), Some("fr"));
        list.input(Action::Type('x'));
        assert!(list.input(Action::Enter).is_none());
        list.input(Action::Erase);
        assert_eq!(list.input(Action::Click(1)).as_deref(), Some("fr"));
    }
}

#[cfg(windows)]
#[test]
#[ignore = "opens a short-lived nonactivating picker on the interactive desktop"]
fn nonactivating_picker_routes_keys_and_cancels_after_selection() {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let original = unsafe { GetForegroundWindow() };
    let (selected, result) = mpsc::channel();
    let (cancel, stopped) = mpsc::channel();
    show(
        vec![
            ("fr".into(), "French".into()),
            ("fa".into(), "Persian".into()),
        ],
        move |code| {
            let _ = selected.send(code);
        },
        move || {
            let _ = cancel.send(());
        },
    );
    let start = Instant::now();
    while !selecting() {
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(unsafe { GetForegroundWindow() }, original);
    assert!(key(b'P' as u16));
    assert!(key(13));
    assert_eq!(result.recv_timeout(Duration::from_secs(2)).unwrap(), "fa");
    status("Translating...".into(), false);
    assert!(!key(b'P' as u16));
    assert!(key(27));
    stopped.recv_timeout(Duration::from_secs(2)).unwrap();
    close();
    assert!(!key(27));
    assert_eq!(unsafe { GetForegroundWindow() }, original);
}
