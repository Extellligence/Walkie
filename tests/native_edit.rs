// SPDX-License-Identifier: GPL-3.0-or-later
//! Interactive opt-in check. All writes address our own child process's EDIT.
#![cfg(windows)]
use std::{
    process::Command,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use walkie::{offline::replacement, platform::inject};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Controls::{EM_REPLACESEL, EM_SETSEL},
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::*,
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[test]
#[ignore = "requires PySide6 and an unlocked interactive Windows desktop"]
fn qt_text_edit_replaces_twice() {
    // Test the same Qt text provider used by Telegram, without opening a chat.
    let mut child = Command::new("python")
        .args([
            "-c",
            r#"
from PySide6.QtWidgets import QApplication,QTextEdit,QWidget,QVBoxLayout
from PySide6.QtCore import QTimer
app=QApplication([])
window=QWidget()
field=QTextEdit(window)
QVBoxLayout(window).addWidget(field)
window.setWindowTitle("Walkie disposable Qt editor")
window.show()
window.activateWindow()
field.setFocus()
QTimer.singleShot(9000,app.quit)
app.exec()
assert field.toPlainText()=="Bonjour ",repr(field.toPlainText())
"#,
        ])
        .spawn()
        .unwrap();
    replacement::warmup();
    let start = Instant::now();
    let target = loop {
        let t = inject::snapshot_target();
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(t.hwnd as HWND, &mut pid);
        }
        if pid == child.id() {
            break t;
        }
        assert!(
            child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5),
            "Could not focus scratch Qt field"
        );
        std::thread::sleep(Duration::from_millis(40));
    };
    std::thread::sleep(Duration::from_millis(250));
    inject::validate_for_send(&target, 0).unwrap();
    let before = replacement::before(&target).expect("Qt pre-insertion read");
    let source = "سلام دنیا ";
    inject::deliver(source, &target, walkie::config::DeliveryMode::DirectType).unwrap();
    let mut receipt =
        replacement::capture(&target, source, Some(before)).expect("Qt captured insertion");
    replacement::replace_and_track(&mut receipt, "Hello world ").expect("Qt first translation");
    replacement::replace_and_track(&mut receipt, "Bonjour ").expect("Qt second translation");
    unsafe {
        PostMessageW(target.hwnd as HWND, WM_CLOSE, 0, 0);
    }
    replacement::shutdown();
    assert!(child.wait().unwrap().success());
}

#[test]
#[ignore = "uses the interactive desktop for a disposable editor"]
fn verified_edit() {
    if std::env::var_os("WALKIE_TEST_CHILD").is_some() {
        unsafe {
            let parent = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("Walkie test editor").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                100,
                100,
                330,
                120,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            let edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("AB").as_ptr(),
                WS_VISIBLE | WS_CHILD,
                10,
                10,
                280,
                30,
                parent,
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!edit.is_null());
            SetForegroundWindow(parent);
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 1, 1);
            let mut msg = MSG::default();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(8) && IsWindow(parent) != 0 {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "verified_edit"])
        .env("WALKIE_TEST_CHILD", "1")
        .spawn()
        .unwrap();
    let start = Instant::now();
    let target = loop {
        let t = inject::snapshot_target();
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(t.focus_hwnd as HWND, &mut pid);
        }
        if pid == child.id() && t.hwnd != t.focus_hwnd {
            break t;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "The test editor could not get focus"
        );
        std::thread::sleep(Duration::from_millis(30));
    };
    let edit = target.focus_hwnd as HWND;
    let insert = |text: &str| {
        let before = replacement::before(&target).expect("native pre-insertion read");
        unsafe {
            SendMessageW(edit, EM_REPLACESEL, 1, wide(text).as_ptr() as isize);
        }
        replacement::capture(&target, text, Some(before)).expect("native post-insertion read")
    };
    let value = || {
        let mut buf = [0; 128];
        let n = unsafe { SendMessageW(edit, WM_GETTEXT, 128, buf.as_mut_ptr() as isize) };
        String::from_utf16_lossy(&buf[..n as usize])
    };
    let mut r = insert("Hello 🙂 ");
    replacement::replace_and_track(&mut r, "Bonjour ").unwrap();
    assert_eq!(value(), "ABonjour B");
    replacement::replace_and_track(&mut r, "سلام ").unwrap();
    assert_eq!(value(), "Aسلام B");
    let r = insert("again");
    unsafe {
        SendMessageW(edit, EM_SETSEL, 0, 0);
    }
    assert!(replacement::replace(&r, "unexpected").is_err());
    assert_eq!(value(), "Aسلام againB");
    let r = insert("word");
    unsafe {
        SendMessageW(edit, EM_SETSEL, 0, 4);
        SendMessageW(edit, EM_REPLACESEL, 1, wide("edit").as_ptr() as isize);
    }
    assert!(replacement::replace(&r, "unexpected").is_err());
    assert_eq!(value(), "editAسلام againB");
    unsafe {
        PostMessageW(target.hwnd as HWND, WM_CLOSE, 0, 0);
    }
    assert!(child.wait().unwrap().success());
}
