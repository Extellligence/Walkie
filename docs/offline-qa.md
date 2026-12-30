# Offline translation QA

Run on Windows x64 and macOS ARM64 (deployment target 13.0). Use a disposable
profile, a scratch document and synthetic speech. Record the commit, OS, CPU,
RAM, input device, editor, delivery mode and model revision for each run.
This checklist describes expected behavior. It does not certify a platform.

## Automated checks

Run from the repository root with the pinned dependencies available. The
integration tests exercise configuration and target selection without a
microphone, API credentials, model downloads or changes to user settings.

```sh
cargo test --lib
cargo test --test offline
cargo clippy --all-targets
cargo build --release --bin Walkie
```

On an unlocked Windows desktop, run the opt-in tests separately. Leave the
temporary test editor in the foreground. Windows can deny foreground focus
when another application is active. The test stops before writing in that case.

```powershell
cargo test --lib -- --ignored --test-threads=1 offline::picker:: offline::settings:: offline::workflow::
cargo test --test native_edit verified_edit -- --ignored
# Requires PySide6 in the Python environment.
cargo test --test native_edit qt_text -- --ignored
```

For a real inference check, set `WALKIE_TINY_MODELS` to a directory containing
the downloaded English → Persian files (`core`, `en`, `en_in`, `fa`, `fa_out`
with extension `.ttpack.gz`). Run
`cargo test --release --lib real_translation_without_network -- --ignored`.
The test fails if the model loader attempts a network request.

The library test command skips the integration suite. On a Mac, set
`MACOSX_DEPLOYMENT_TARGET=13.0` before building and inspect
`otool -l target/release/Walkie` for the minimum OS version. The macOS CI job
requires manual dispatch. Installing Rust's Apple target on Windows alone
doesn't provide the SDK headers for CoreAudio bindings or exercise AppKit,
Accessibility permissions and event taps.

## Dictation and replacement

1. In Notepad or TextEdit, put the caret between two distinct markers.
   Dictate a sentence. Check the original appears immediately, then open
   the picker by double-tapping the last shortcut key, search, navigate with arrows and press Enter. Repeat by mouse.
   Verify only the inserted range changes, once, and focus returns to the editor.
2. Repeat with direct typing and clipboard paste, trailing space on and off,
   automatic and fixed language detection, and hands-free recording. Include
   Persian with a zero-width non-joiner, emoji, combining marks, punctuation,
   mixed RTL/LTR text and a snippet that expands into multiple lines.
   Check for lost adjacent characters, duplicate spaces and clipboard damage.
3. Before opening the picker, then separately during inference, move the caret,
   edit one character, select text, switch fields in one window, switch apps,
   or close the target. Include two identical sentences at different offsets.
   No stale result may overwrite either location. Verify the fallback is clear
   and never pastes into the newly focused application. Copy unrelated text
   during inference. Verify that dismissing or waiting 30 seconds leaves it
   intact. Repeat and choose **Copy translation** to replace it explicitly.
4. Repeat in a browser input, a rich editor and a control without readable
   text ranges. Decline macOS Accessibility permission and try an elevated
   Windows target. Unverifiable ranges must remain untouched. Check password
   fields, failed injections, silence and `--dry-run` never arm a new replacement.
5. Choose a default different from the source. Press the shortcut once and
   immediately press Escape. Wait past 350 ms. Verify no download, inference,
   editor change or clipboard write occurs. Repeat at selection, transfer and inference. Start another dictation
   while work is pending and quit during a transfer. Check for late edits,
   stale progress, hung hooks or discarded newer dictations.

## Shortcuts and preferences

- Upgrade a profile without offline settings. Verify existing dictation, AI
  profiles, history policy and onboarding survive. Restart after changing
  favorites, recent targets, dictation and translation shortcuts.
- Try Escape, a reordered equivalent of the dictation chord, a modifier-only
  prefix and a held shortcut with auto-repeat. Verify rejected bindings never
  swallow ordinary typing. Check one press opens at most one picker.
- Toggle AI Polish and AI translation independently and together, including
  an empty provider model, As Spoken style and no active profile. While either
  switch is on, verify Settings explains the block, the offline key passes
  through and no picker, model load or inference starts. Repeat with an open
  picker and an in-flight job. Recheck profile cycling, direct selection and
  automatic recovery after both switches turn off.
- Try keyboard-only use, light and dark themes, screen edges and moving between
  monitors at different scales. Check focus, readable search matches, empty
  results, RTL labels, progress, errors and cancellation.

## Packs and performance

- Start empty. Check no model downloads at startup or dictation. Request one
  pair, then another sharing its source. Verify shared components are reused,
  usage matches files on disk and removal leaves other installed pairs usable.
- Interrupt a download, deny writes, truncate a cached component and retry
  each case separately. Verify clear errors, no partial pack marked ready,
  no inference on corrupt data and successful recovery after repair.
- Disconnect networking, restart, translate a cached pair and try an uncached
  pair. Expect local success for the first and an actionable missing-pack
  message for the second. Verify the original remains intact on failure.
- Compare release builds before and after the change on the same machine
  with identical audio, ASR pack and settings. Record startup time, idle
  memory, and median and p95 release-to-text latency over 30 dictations each
  with offline disabled and enabled but unused. Compare transcript output.
- Separately time picker opening, first translation with cached files after
  restart and 30 warm translations. Sample peak and idle private memory in
  Task Manager or Activity Monitor while alternating pairs and cancelling.
  Investigate sustained growth, input stalls or model work on ordinary dictation.
