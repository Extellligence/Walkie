# Offline Translation

The feature is off by default. In **Settings → Offline Translation**, record or type a shortcut such as `Ctrl+Shift+F9`, enable it and choose **Save**. Use a keyboard combination or a function key. Escape is reserved. A modifier used by a single-key dictation shortcut cannot also start the translation chord. System and third-party shortcuts can still intercept key events.

Press the shortcut once for the first favorite, otherwise the most recent target, otherwise English. **Set default** promotes a language to the first favorite. If the target matches the source, the picker opens. To pick a different language, hold the modifiers and tap the last key twice within 350 ms. For example, hold Ctrl and Alt and tap T twice. Press Escape during this window to cancel before Walkie starts a download or inference. Holding T down does not count as a second tap. Repeating translation uses the original speech text and verifies the latest translated range.

## What stays on the device

The optional `offline` section of the existing configuration stores `enabled`, `shortcut`, `favorites` and `recent` language codes. It contains no dictation text. The pending insertion is held in memory for up to ten minutes, until a new recording, disabling the feature or enabling either AI switch. History follows the existing retention policy. The recognizer supplies the source language, including when a speech language is selected manually. A speech language without a translation pack produces an error.

Offline translation has no provider settings or API keys. Turning on AI Polish or AI Translation Profiles cancels the workflow, unregisters its shortcut in Walkie’s hook and closes the picker. Turn both off and dictate again. AI profiles keep their original shortcuts, provider and retry behavior.

## Packs

Walkie vendors the [Apache-2.0 engine](../vendor/tinytranslate/LICENSE) at the revision in [the catalog](../src/tiny/catalog.rs). No weights ship with the executable. Model requests to GitHub identify the requested component, which can reveal the language. Each direction needs the shared core, two language embeddings, a source encoder and a target decoder. Reverse translation reuses the core and both embeddings. For a regional target, pre-download the corresponding base language.

- Windows stores compressed weights under `%LOCALAPPDATA%\Walkie\tinytranslate`.
- macOS uses `~/Library/Application Support/Walkie/tinytranslate`.

The selectors mark installed languages as **source**, **target** or **both**. The readiness check uses file sizes. The worker verifies every component against the pinned Git blob ID before decoding. Damaged files require a new download. Download a pair again while online to repair it. To remove a language, select it under **To**, even for a source-only language, and choose **Remove**. This affects every pair using that language.

## Safe replacement

The picker appears near the recording overlay without activating the window. Type an English name or code to filter it. Use the page buttons to browse by mouse. Escape stops a request. A network read or inference step already running may take time to return. Cancelled results are discarded.

Walkie records the focused control, the UTF-16 selection and fingerprints of surrounding text before insertion. It checks the resulting text and caret, then verifies them again before replacing the native selection. It never simulates backspaces. Checks and writes are separate OS operations, so other applications can still race a write. Avoid editing while translation is running.

Automatic replacement is limited to supported Unicode Edit/RichEdit controls and writable UI Automation text ranges on Windows (including compatible Qt and Chromium editors) and writable Accessibility text controls on macOS. macOS requires Accessibility permission. Unreadable fields, controls that normalize the text, fields over 65,534 UTF-16 units, unsupported browser editors and terminals can trigger clipboard fallback. Walkie leaves the clipboard unchanged unless you choose **Copy translation** within 30 seconds. With the original application in front you can also use **Ctrl+Alt+Shift+C** on Windows or **⌘⌥⇧C** on Mac while the offer is visible. Dismiss or wait to discard the result. Clipboard history and syncing follow your OS settings. Protected targets are excluded from tracking.

See [QA](offline-qa.md) for platform checks and [third-party notices](../THIRD_PARTY_NOTICES.md) for the model license.
