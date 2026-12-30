// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Preferences, picker, replacement, settings};
#[cfg(target_os = "macos")]
use crate::platform::macos::{
    hotkey::{self, Chord},
    inject,
};
#[cfg(windows)]
use crate::platform::{
    hotkey::{self, Chord},
    inject,
};
use crate::{
    app::{Event, Ptt},
    config::{self, Config},
    tiny,
};
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::Sender,
};
use std::time::{Duration, Instant};

static KEY: RwLock<Option<Chord>> = RwLock::new(None);

// Arm at the hook, before either event queue. A second tap shares the live
// generation. Escape and dispatch both retire it, so neither a stale queued
// press nor its timer can consume a later shortcut.
static NEXT_QUICK: AtomicU64 = AtomicU64::new(1);
static QUICK: AtomicU64 = AtomicU64::new(0);

pub(crate) fn shortcut_pressed() -> Ptt {
    let next = NEXT_QUICK.fetch_add(1, Ordering::Relaxed);
    let id = QUICK
        .compare_exchange(0, next, Ordering::AcqRel, Ordering::Acquire)
        .map_or_else(|active| active, |_| next);
    Ptt::Offline(id)
}

pub fn discard_shortcut(id: u64) -> bool {
    QUICK
        .compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

pub(crate) fn cancel_pending() -> bool {
    QUICK.swap(0, Ordering::AcqRel) != 0
}

pub fn shortcut() -> Option<Chord> {
    *KEY.read().unwrap_or_else(|e| e.into_inner())
}

fn binding(primary: &str, key: &str) -> Result<Chord, String> {
    let primary = Chord::parse(primary)?;
    if key.split('+').any(|p| p.trim().is_empty()) {
        return Err("Enter a complete shortcut.".into());
    }
    let chord = Chord::parse(key)?;
    #[cfg(windows)]
    let bad = chord.vk == 0xff
        || hotkey::is_mouse(chord.vk)
        || !(chord.ctrl
            || chord.shift
            || chord.win
            || chord.alt
            || (0x70..=0x87).contains(&chord.vk));
    #[cfg(target_os = "macos")]
    let bad = hotkey::is_mouse(chord.code)
        || !(chord.ctrl
            || chord.opt
            || chord.shift
            || chord.function
            || chord.cmd
            || matches!(
                chord.code,
                122 | 120
                    | 99
                    | 118
                    | 96
                    | 97
                    | 98
                    | 100
                    | 101
                    | 109
                    | 103
                    | 111
                    | 105
                    | 107
                    | 113
                    | 106
                    | 64
                    | 79
                    | 80
                    | 90
            ));
    if bad || chord.modifier_only || chord.reserves_escape() {
        return Err("Use a keyboard combination or function key. Escape cancels.".into());
    }
    if primary == chord || primary.blocks(chord) || chord.blocks(primary) {
        return Err("Offline Translation conflicts with the dictation shortcut.".into());
    }
    Ok(chord)
}

pub fn validate(cfg: &Config) -> Result<(), String> {
    binding(&cfg.chord, &cfg.offline.shortcut).map(|_| ())
}
pub fn check_primary(cfg: &Config, key: &str) -> Result<(), String> {
    if cfg.offline.enabled {
        binding(key, &cfg.offline.shortcut)?;
    }
    Ok(())
}
fn compatible(cfg: &Config) -> bool {
    !cfg.ai_polish.enabled && !cfg.translation.enabled
}
pub fn available(cfg: &Config) -> bool {
    cfg.offline.enabled && compatible(cfg) && validate(cfg).is_ok()
}

pub fn targets(cfg: &Config, source: &str) -> Vec<(String, String)> {
    let source = tiny::normalize(source);
    let mut rows: Vec<_> = tiny::LANGUAGES
        .iter()
        .filter(|(code, _)| Some(*code) != source)
        .map(|&(code, name)| (code.to_owned(), name.to_owned()))
        .collect();
    rows.sort_by_key(|(code, _)| {
        cfg.offline
            .favorites
            .iter()
            .chain(&cfg.offline.recent)
            .position(|k| k == code)
            .unwrap_or(usize::MAX)
    });
    rows
}

// These are decoder controls in tinytranslate, sharing the base target pack.
const VARIANTS: &[(&str, &str)] = &[
    ("ar-EG", "Arabic · Egyptian"),
    ("ar-GLF", "Arabic · Gulf"),
    ("ar-LEV", "Arabic · Levantine"),
    ("zh-Hant", "Chinese · Traditional"),
    ("zh-HK", "Chinese · Hong Kong"),
    ("en-AU", "English · Australia"),
    ("en-CA", "English · Canada"),
    ("en-GB", "English · UK"),
    ("fr-CA", "French · Canada"),
    ("de-AT", "German · Austria"),
    ("de-CH", "German · Switzerland"),
    ("pt-PT", "Portuguese · Portugal"),
    ("sr-Latn", "Serbian · Latin"),
    ("es-AR", "Spanish · Argentina"),
    ("es-ES", "Spanish · Spain"),
    ("uz-Cyrl", "Uzbek · Cyrillic"),
];

fn picker_rows(cfg: &Config, src: &str) -> Vec<(String, String)> {
    let mut rows = targets(cfg, src);
    rows.extend(
        VARIANTS
            .iter()
            .filter(|(k, _)| tiny::normalize(k).is_some_and(|c| c != src))
            .map(|&(code, name)| (code.to_string(), name.to_string())),
    );
    let p = &cfg.offline;
    rows.sort_by(|(a, name_a), (b, name_b)| {
        let rank = |code: &String| {
            p.favorites
                .iter()
                .chain(&p.recent)
                .position(|k| k == code)
                .unwrap_or(usize::MAX)
        };
        rank(a).cmp(&rank(b)).then(name_a.cmp(name_b))
    });
    for (code, name) in &mut rows {
        if p.favorites.contains(code) {
            name.push_str("  ★");
        } else if p.recent.contains(code) {
            name.push_str("  · recent");
        }
    }
    rows
}

const LIFETIME: Duration = Duration::from_secs(600);
pub struct Insertion {
    source: String,
    text: String,
    space: bool,
    receipt: Option<replacement::Receipt>,
    at: Instant,
}
impl Insertion {
    pub(crate) fn new(
        source: &str,
        text: &str,
        space: bool,
        receipt: Option<replacement::Receipt>,
    ) -> Self {
        Self {
            source: source.into(),
            text: text.into(),
            space,
            receipt,
            at: Instant::now(),
        }
    }
    fn fresh(&self) -> bool {
        self.at.elapsed() < LIFETIME
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Save(bool, String),
    Favorite(String),
    Preferred(String),
    Quick(u64),
    Download(String, String),
    Remove(String),
    Cancel,
    Choose(u64, String),
    Progress(u64, String),
    Finished(u64, Result<String, String>),
    Dismiss(u64),
}

#[derive(Clone)]
pub(super) struct Snapshot {
    pub prefs: Preferences,
    pub status: String,
    pub compatibility: String,
    pub busy: bool,
    pub packs: Vec<(bool, bool)>,
    pub bytes: u64,
}
impl Snapshot {
    pub fn summary(&self) -> String {
        let recents = self.prefs.recent.join(", ");
        format!(
            "{:.1} MiB on disk   ·   Recent: {}",
            self.bytes as f64 / 1048576.,
            if recents.is_empty() { "None" } else { &recents }
        )
    }
    pub fn labels(&self) -> Vec<String> {
        tiny::LANGUAGES
            .iter()
            .zip(&self.packs)
            .map(|(&(code, name), flags)| {
                let star = if self.prefs.favorites.iter().any(|k| k == code) {
                    "★ "
                } else {
                    ""
                };
                let state = match flags {
                    (true, true) => "  · both",
                    (true, false) => "  · source",
                    (false, true) => "  · target",
                    _ => "",
                };
                format!("{star}{name}{state}")
            })
            .collect()
    }
    pub fn pair(&self, a: usize, b: usize) -> String {
        if a == b {
            "Choose two different languages.".into()
        } else if self.packs[a].0 && self.packs[b].1 {
            "Ready offline for this direction.".into()
        } else {
            "Download this direction before going offline.".into()
        }
    }
}

#[derive(Clone)]
enum Work {
    Translate(String),
    Download(String, String),
    Remove(String),
}
struct Task {
    id: u64,
    work: Work,
    stop: Arc<AtomicBool>,
}
#[derive(Default)]
pub struct Controller {
    last: Option<Insertion>,
    serial: u64,
    choosing: Option<u64>,
    pending: Option<u64>,
    task: Option<Task>,
    prefs: Option<(Preferences, bool, bool, String)>,
    view: Option<Snapshot>,
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.invalidate();
        #[cfg(windows)]
        replacement::shutdown();
    }
}
impl Controller {
    pub fn limit_wait(&self, wait: Duration) -> Duration {
        self.last.as_ref().map_or(wait, |item| {
            wait.min(LIFETIME.saturating_sub(item.at.elapsed()))
        })
    }
    pub fn configure(&mut self, cfg: &Config) {
        if self.last.as_ref().is_some_and(|s| !s.fresh()) {
            self.remember(None);
        }
        let compatible = compatible(cfg);
        if self
            .prefs
            .as_ref()
            .is_some_and(|(p, polish, profiles, key)| {
                p == &cfg.offline
                    && *polish == cfg.ai_polish.enabled
                    && *profiles == cfg.translation.enabled
                    && key == &cfg.chord
            })
        {
            return;
        }
        self.prefs = Some((
            cfg.offline.clone(),
            cfg.ai_polish.enabled,
            cfg.translation.enabled,
            cfg.chord.clone(),
        ));
        let key = if cfg.offline.enabled && compatible {
            binding(&cfg.chord, &cfg.offline.shortcut).ok()
        } else {
            None
        };
        let previous = std::mem::replace(&mut *KEY.write().unwrap_or_else(|e| e.into_inner()), key);
        if previous != key {
            self.take_pending();
        }
        #[cfg(windows)]
        if key.is_some() && previous.is_none() {
            replacement::warmup();
        }
        if key.is_none() {
            self.remember(None);
            picker::close();
        }
        self.refresh(cfg, None, false);
    }

    fn take_pending(&mut self) -> bool {
        self.pending.take().is_some_and(discard_shortcut)
    }

    fn invalidate(&mut self) {
        self.take_pending();
        self.serial += 1;
        self.choosing = None;
        picker::close();
        if let Some(task) = self.task.take() {
            task.stop.store(true, Ordering::Release);
        }
    }
    pub fn remember(&mut self, item: Option<Insertion>) {
        self.take_pending();
        if self.choosing.is_some()
            || self
                .task
                .as_ref()
                .is_some_and(|t| matches!(t.work, Work::Translate(_)))
        {
            self.invalidate();
            if let Some(view) = self.view.as_mut() {
                view.busy = false;
                view.status = "Translation cancelled.".into();
                settings::update(view.clone());
            }
        }
        picker::close();
        self.last = item;
    }
    pub fn show(&mut self, id: u64, cfg: &Config, tx: &Sender<Event>) {
        if QUICK.load(Ordering::Acquire) != id {
            return;
        }
        if !available(cfg) || self.task.is_some() || self.choosing.is_some() {
            discard_shortcut(id);
            return;
        }
        let second_tap = self.pending.take() == Some(id);
        if !second_tap && self.quick_target(cfg).is_some() {
            self.pending = Some(id);
            let sender = tx.clone();
            if std::thread::Builder::new()
                .name("walkie-double-tap".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(350));
                    let _ = sender.send(Event::Offline(Action::Quick(id)));
                })
                .is_ok()
            {
                return;
            }
            self.pending = None;
        }
        if discard_shortcut(id) {
            self.open_picker(cfg, tx, None);
        }
    }

    fn quick_target(&self, cfg: &Config) -> Option<String> {
        let source = tiny::normalize(&self.last.as_ref().filter(|s| s.fresh())?.source)?;
        let code = cfg
            .offline
            .favorites
            .first()
            .or(cfg.offline.recent.first())
            .map(String::as_str)
            .unwrap_or("en");
        (tiny::normalize(code)? != source).then(|| code.to_owned())
    }

    fn open_picker(&mut self, cfg: &Config, tx: &Sender<Event>, quick: Option<String>) {
        self.serial += 1;
        let id = self.serial;
        let source = self
            .last
            .as_ref()
            .filter(|s| s.fresh())
            .map(|s| s.source.as_str());
        let rows = source
            .filter(|_| quick.is_none())
            .and_then(tiny::normalize)
            .map(|src| picker_rows(cfg, src))
            .unwrap_or_default();
        let choose = tx.clone();
        let cancel = tx.clone();
        self.choosing = Some(id);
        picker::show(
            rows,
            move |code| {
                let _ = choose.send(Event::Offline(Action::Choose(id, code)));
            },
            move || {
                let _ = cancel.send(Event::Offline(Action::Dismiss(id)));
            },
        );
        if let Some(code) = quick {
            picker::status(
                format!("Preparing translation to {}…", code.to_uppercase()),
                false,
            );
            let _ = tx.send(Event::Offline(Action::Choose(id, code)));
            return;
        }
        if source.and_then(tiny::normalize).is_none() {
            self.choosing = None;
            picker::status(
                if source.is_none() {
                    "Dictate a new sentence first."
                } else {
                    "This speech language has no translation pack."
                }
                .into(),
                true,
            );
        }
    }

    pub fn settings(&mut self, cfg: &Config, tx: &Sender<Event>) {
        let snapshot = self.snapshot(cfg);
        settings::open(snapshot.clone(), tx.clone());
        self.view = Some(snapshot);
    }
    fn snapshot(&self, cfg: &Config) -> Snapshot {
        Snapshot {
            prefs: cfg.offline.clone(),
            status: String::new(),
            compatibility: compatibility(cfg),
            busy: self.task.is_some(),
            packs: tiny::LANGUAGES
                .iter()
                .map(|(code, _)| tiny::installed(code))
                .collect(),
            bytes: tiny::storage(),
        }
    }
    fn refresh(&mut self, cfg: &Config, status: Option<String>, scan: bool) {
        if self.view.is_none() {
            return;
        }
        if scan {
            self.view = Some(self.snapshot(cfg));
        }
        let v = self.view.as_mut().unwrap();
        v.prefs = cfg.offline.clone();
        v.compatibility = compatibility(cfg);
        v.busy = self.task.is_some();
        if let Some(s) = status {
            v.status = s;
        }
        settings::update(v.clone());
    }

    fn start(&mut self, work: Work, tx: &Sender<Event>) -> Result<(), String> {
        if self.task.is_some() {
            return Err("Another translation task is running.".into());
        }
        let id = if let Work::Translate(_) = &work {
            self.choosing.take().ok_or("Picker closed.")?
        } else {
            if self.choosing.is_some() {
                return Err("Close the language picker first.".into());
            }
            self.serial += 1;
            self.serial
        };
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let tx = tx.clone();
        let input = match work.clone() {
            Work::Translate(code) => {
                let item = self
                    .last
                    .as_ref()
                    .filter(|i| i.fresh())
                    .ok_or("Dictate a new sentence first.")?;
                Request::Translate(item.source.clone(), code, item.text.clone())
            }
            Work::Download(a, b) => Request::Download(a, b),
            Work::Remove(k) => Request::Remove(k),
        };
        std::thread::Builder::new()
            .name("walkie-offline".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut progress = |s| {
                    let _ = tx.send(Event::Offline(Action::Progress(id, s)));
                };
                let result = if cancel.load(Ordering::Acquire) {
                    Err("Cancelled".into())
                } else {
                    match input {
                        Request::Translate(src, dst, text) => {
                            let result = tiny::translate(&src, &dst, &text, &cancel, &mut progress);
                            // Releasing the shortcut is not a change to the editor.
                            // Wait off the event thread, keeping Escape responsive.
                            #[cfg(windows)]
                            let held = inject::any_modifier_down;
                            #[cfg(target_os = "macos")]
                            let held = inject::any_modifier_physically_down;
                            if result.is_ok() && held() {
                                progress("Release the shortcut to replace text…".into());
                                let start = Instant::now();
                                while held()
                                    && !cancel.load(Ordering::Acquire)
                                    && start.elapsed() < Duration::from_secs(3)
                                {
                                    std::thread::sleep(Duration::from_millis(15));
                                }
                            }
                            result
                        }
                        Request::Download(src, dst) => {
                            tiny::download(&src, &dst, &cancel, &mut progress)
                                .map(|_| "Ready offline.".into())
                        }
                        Request::Remove(code) => {
                            tiny::remove(&code).map(|_| "Language removed.".into())
                        }
                    }
                };
                let _ = tx.send(Event::Offline(Action::Finished(id, result)));
            })
            .map_err(|e| e.to_string())?;
        self.task = Some(Task { id, work, stop });
        Ok(())
    }

    pub fn handle(
        &mut self,
        action: Action,
        cfg: &mut Config,
        saved: &mut Config,
        tx: &Sender<Event>,
    ) {
        let mut scan = false;
        let status = match action {
            Action::Quick(id) => {
                if self.pending == Some(id) && self.take_pending() && available(cfg) {
                    let code = self.quick_target(cfg);
                    self.open_picker(cfg, tx, code);
                }
                return;
            }
            Action::Preferred(code) => {
                if tiny::normalize(&code).is_none() {
                    return;
                }
                let mut p = cfg.offline.clone();
                p.favorites.retain(|c| c != &code);
                p.favorites.insert(0, code);
                save(cfg, saved, p).map(|_| "Default language saved.".into())
            }
            Action::Save(enabled, key) => {
                self.take_pending();
                let mut p = cfg.offline.clone();
                p.enabled = enabled;
                p.shortcut = key.trim().into();
                let result = if enabled {
                    binding(&cfg.chord, &p.shortcut).map(|_| ())
                } else {
                    Ok(())
                };
                result
                    .and_then(|_| save(cfg, saved, p))
                    .map(|_| "Settings saved.".into())
            }
            Action::Favorite(code) => {
                let mut p = cfg.offline.clone();
                if p.favorites.contains(&code) {
                    p.favorites.retain(|c| c != &code);
                } else if tiny::normalize(&code).is_some() {
                    p.favorites.push(code);
                }
                save(cfg, saved, p).map(|_| "Favorites updated.".into())
            }
            Action::Download(a, b) => self
                .start(Work::Download(a, b), tx)
                .map(|_| "Checking packs…".into()),
            Action::Remove(code) => self
                .start(Work::Remove(code), tx)
                .map(|_| "Removing…".into()),
            Action::Cancel => {
                self.invalidate();
                scan = true;
                Ok("Cancelled.".into())
            }
            Action::Dismiss(id) => {
                if self.choosing == Some(id)
                    || self
                        .task
                        .as_ref()
                        .is_some_and(|t| t.id == id && matches!(t.work, Work::Translate(_)))
                {
                    // Leave the picker's short cancellation notice visible.
                    self.choosing = None;
                    if let Some(task) = self.task.take() {
                        task.stop.store(true, Ordering::Release);
                    }
                    scan = true;
                    Ok("Translation cancelled.".into())
                } else {
                    return;
                }
            }
            Action::Choose(id, code) => {
                if self.choosing != Some(id) || !available(cfg) {
                    return;
                }
                let result = self
                    .start(Work::Translate(code), tx)
                    .map(|_| "Checking packs…".to_string());
                picker::status(result.clone().unwrap_or_else(|e| e), result.is_err());
                result
            }
            Action::Progress(id, s) => {
                let Some(t) = self.task.as_ref().filter(|t| t.id == id) else {
                    return;
                };
                if matches!(t.work, Work::Translate(_)) {
                    picker::status(s.clone(), false);
                }
                Ok(s)
            }
            Action::Finished(id, result) => {
                if self.task.as_ref().is_none_or(|t| t.id != id) {
                    return;
                }
                let task = self.task.take().unwrap();
                scan = true;
                if let Work::Translate(code) = task.work {
                    if !available(cfg) {
                        return;
                    }
                    match result.and_then(|text| self.finish(text, code, cfg, saved)) {
                        Ok((message, copy)) => {
                            if let Some(text) = copy {
                                picker::offer_copy(text);
                            } else {
                                picker::status(message.clone(), true);
                            }
                            Ok(message)
                        }
                        Err(error) => {
                            picker::status(error.clone(), true);
                            Err(error)
                        }
                    }
                } else {
                    result
                }
            }
        };
        self.refresh(cfg, Some(status.unwrap_or_else(|e| e)), scan);
    }

    fn finish(
        &mut self,
        mut text: String,
        code: String,
        cfg: &mut Config,
        saved: &mut Config,
    ) -> Result<(String, Option<String>), String> {
        let item = self
            .last
            .as_mut()
            .filter(|s| s.fresh())
            .ok_or("Dictation expired.")?;
        if text.trim().is_empty() || text.contains('\0') {
            return Err("Translation returned no usable text.".into());
        }
        if item.space {
            text.push(' ');
        }
        let replaced = item
            .receipt
            .as_mut()
            .is_some_and(|r| replacement::replace_and_track(r, &text).is_ok());
        let mut message = if replaced {
            "Translated in place.".to_string()
        } else {
            "Original field unverified. Choose Copy translation to copy.".to_string()
        };
        let mut p = cfg.offline.clone();
        p.recent.retain(|k| k != &code);
        p.recent.insert(0, code);
        p.recent.truncate(6);
        if save(cfg, saved, p).is_err() {
            message.push_str(" Recents not saved.");
        }
        Ok((message, (!replaced).then_some(text)))
    }
}

enum Request {
    Translate(String, String, String),
    Download(String, String),
    Remove(String),
}

fn save(cfg: &mut Config, saved: &mut Config, prefs: Preferences) -> Result<(), String> {
    let next = Config {
        offline: prefs.clone(),
        ..saved.clone()
    };
    config::save(&next)?;
    *saved = next;
    cfg.offline = prefs;
    Ok(())
}
fn compatibility(cfg: &Config) -> String {
    if cfg.ai_polish.enabled && cfg.translation.enabled {
        "Paused. Turn off AI Polish and AI Translation Profiles to use offline translation.".into()
    } else if cfg.ai_polish.enabled {
        "Paused while AI Polish is on. Turn it off in AI & Translate.".into()
    } else if cfg.translation.enabled {
        "Paused while AI Translation Profiles are enabled. Turn them off in AI & Translate.".into()
    } else if !cfg.offline.enabled {
        "Off. Enable to translate your next dictation locally.".into()
    } else if let Err(e) = validate(cfg) {
        e
    } else {
        format!(
            "Press {} to translate. Double-tap the final key to choose a language.",
            cfg.offline.shortcut
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static SHORTCUT_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn press() -> u64 {
        let Ptt::Offline(id) = shortcut_pressed() else {
            unreachable!()
        };
        id
    }

    #[test]
    fn escape_before_core_dispatch_retires_the_queued_shortcut() {
        let _guard = SHORTCUT_TEST.lock().unwrap();
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        cfg.offline.favorites = vec!["fa".into()];
        let mut c = Controller::default();
        c.remember(Some(Insertion::new("en", "Hello", false, None)));
        assert_eq!(c.quick_target(&cfg).as_deref(), Some("fa"));
        let (hook, input) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        hook.send(shortcut_pressed()).unwrap();
        drop(hook);
        crate::translation::relay(input, tx.clone());

        // Hold the core queue until Escape, without relying on scheduler timing.
        assert!(picker::key(if cfg!(windows) { 27 } else { 53 }));
        let Event::Ptt(Ptt::Offline(id)) = rx.try_recv().unwrap() else {
            panic!("missing shortcut")
        };
        c.show(id, &cfg, &tx);
        assert!(c.pending.is_none() && c.choosing.is_none() && c.task.is_none());
        assert!(rx.recv_timeout(Duration::from_millis(450)).is_err());
        // A later press must neither revive a stale event nor be lost to it.
        let fresh = press();
        assert_ne!(fresh, id);
        c.show(id, &cfg, &tx);
        assert!(c.pending.is_none() && c.choosing.is_none());
        assert!(discard_shortcut(fresh));
    }

    #[test]
    fn quick_target_prefers_default_then_recent_then_english() {
        let mut cfg = Config::default();
        let mut c = Controller::default();
        c.remember(Some(Insertion::new("fa", "سلام", true, None)));
        assert_eq!(c.quick_target(&cfg).as_deref(), Some("en"));
        cfg.offline.recent.push("es".into());
        assert_eq!(c.quick_target(&cfg).as_deref(), Some("es"));
        cfg.offline.favorites.push("fr".into());
        assert_eq!(c.quick_target(&cfg).as_deref(), Some("fr"));
        c.remember(Some(Insertion::new("fr", "bonjour", false, None)));
        assert!(c.quick_target(&cfg).is_none());
    }

    #[test]
    fn escape_during_double_tap_window_prevents_quick_translation() {
        let _guard = SHORTCUT_TEST.lock().unwrap();
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        cfg.offline.favorites = vec!["en".into()];
        let mut saved = cfg.clone();
        let mut c = Controller::default();
        c.remember(Some(Insertion::new("fa", "سلام", true, None)));
        let (tx, rx) = std::sync::mpsc::channel();
        c.show(press(), &cfg, &tx);
        assert!(c.pending.is_some());
        assert!(picker::key(if cfg!(windows) { 27 } else { 53 }));
        let Event::Offline(action @ Action::Quick(_)) =
            rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing quick timer")
        };
        c.handle(action, &mut cfg, &mut saved, &tx);
        assert!(c.pending.is_none() && c.choosing.is_none() && c.task.is_none());
        assert!(rx.try_recv().is_err() && saved.offline.recent.is_empty());
    }

    #[test]
    fn new_dictation_invalidates_a_delayed_single_press() {
        let _guard = SHORTCUT_TEST.lock().unwrap();
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        let mut saved = cfg.clone();
        let mut c = Controller::default();
        let id = press();
        c.pending = Some(id);
        c.remember(Some(Insertion::new("fa", "سلام", true, None)));
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(!cancel_pending());
        c.handle(Action::Quick(id), &mut cfg, &mut saved, &tx);
        assert!(c.choosing.is_none() && rx.try_recv().is_err());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "opens the native picker on an interactive desktop"]
    fn double_tap_opens_picker_instead_of_running_quick_translation() {
        let _guard = SHORTCUT_TEST.lock().unwrap();
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        let mut saved = cfg.clone();
        let mut c = Controller::default();
        c.remember(Some(Insertion::new("fa", "سلام", true, None)));
        let (tx, rx) = std::sync::mpsc::channel();
        c.show(press(), &cfg, &tx);
        assert!(c.pending.is_some() && c.choosing.is_none());
        c.show(press(), &cfg, &tx);
        assert!(c.pending.is_none() && c.choosing.is_some());
        let Event::Offline(action @ Action::Quick(_)) =
            rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing single press timer")
        };
        c.handle(action, &mut cfg, &mut saved, &tx);
        assert!(c.task.is_none() && picker::selecting());
        assert!(picker::key(27));
        let Event::Offline(action @ Action::Dismiss(_)) =
            rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing cancellation")
        };
        c.handle(action, &mut cfg, &mut saved, &tx);
        assert!(c.choosing.is_none() && c.task.is_none());
    }
    #[test]
    fn regional_variants_use_real_decoder_controls() {
        for &(code, _) in VARIANTS {
            assert_ne!(tinytranslate::ctrl_mask_for_locale(code), 0);
            let base = tiny::normalize(code).unwrap();
            assert!(
                !picker_rows(&Config::default(), base)
                    .iter()
                    .any(|(lang, _)| lang == code)
            );
        }
    }

    #[test]
    fn stale_picker_and_worker_results_cannot_commit() {
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        let mut saved = cfg.clone();
        let mut c = Controller::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        c.task = Some(Task {
            id: 3,
            stop: stop.clone(),
            work: Work::Translate("fa".into()),
        });
        c.handle(Action::Dismiss(2), &mut cfg, &mut saved, &tx);
        assert!(c.task.is_some());
        c.handle(Action::Dismiss(3), &mut cfg, &mut saved, &tx);
        assert!(stop.load(Ordering::Acquire));
        c.handle(
            Action::Finished(3, Ok("late".into())),
            &mut cfg,
            &mut saved,
            &tx,
        );
        c.handle(Action::Choose(2, "de".into()), &mut cfg, &mut saved, &tx);
        assert!(c.task.is_none() && saved.offline.recent.is_empty() && rx.try_recv().is_err());
    }

    #[test]
    fn enabling_ai_retires_the_receipt_and_cancels_the_worker() {
        let mut cfg = Config::default();
        cfg.offline.enabled = true;
        let mut c = Controller::default();
        c.configure(&cfg);
        assert!(shortcut().is_some());
        c.remember(Some(Insertion::new("en", "a", true, None)));
        assert!(c.limit_wait(Duration::from_secs(3600)) <= LIFETIME);
        let stop = Arc::new(AtomicBool::new(false));
        c.task = Some(Task {
            id: 4,
            stop: stop.clone(),
            work: Work::Translate("fa".into()),
        });
        cfg.ai_polish.enabled = true;
        c.configure(&cfg);
        assert!(stop.load(Ordering::Acquire));
        assert!(shortcut().is_none() && c.last.is_none());
        cfg.ai_polish.enabled = false;
        c.configure(&cfg);
        assert!(shortcut().is_some() && c.last.is_none());
        cfg.offline.enabled = false;
        c.configure(&cfg);
    }
}
