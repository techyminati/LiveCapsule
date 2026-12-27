// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Asks the person something with the system's own dialogs: a yes or no, or one
//! line of text. Canceling, Escape, closing the window, and a dialog that cannot
//! be shown all mean no. Also tells them when something did not work.

use std::sync::atomic::{AtomicBool, Ordering};

/// The most characters an answer keeps.
const LONGEST: usize = 60;

/// A question with one way forward.
pub struct Question {
    pub title: String,
    pub detail: String,
    /// What the button does, such as "Remove".
    pub button: String,
    pub destructive: bool,
}

/// One line of text to fill in.
pub struct Field {
    pub title: String,
    pub detail: String,
    pub button: String,
    /// Selected, so that typing replaces it.
    pub text: String,
}

/// There is one dialog at a time.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Asks, and calls `done` with whether the person agreed. Returns at once.
pub fn confirm(question: Question, done: impl FnOnce(bool) + Send + 'static) {
    let Some(turn) = Turn::take(&OPEN, done) else {
        return;
    };
    let question = Question {
        title: line(&question.title),
        detail: lines(&question.detail),
        button: line(&question.button),
        ..question
    };
    system::confirm(question, turn);
}

/// Asks for one line of text. None when it was canceled. Returns at once.
pub fn text(field: Field, done: impl FnOnce(Option<String>) + Send + 'static) {
    let Some(turn) = Turn::take(&OPEN, done) else {
        return;
    };
    let field = Field {
        title: line(&field.title),
        detail: lines(&field.detail),
        button: line(&field.button),
        text: line(&field.text),
    };
    system::text(field, turn);
}

/// Shows a message with one button to close it. Returns at once, and drops the
/// message while another dialog is open.
pub fn tell(title: &str, detail: &str) {
    let Some(turn) = Turn::take(&OPEN, |()| {}) else {
        return;
    };
    system::tell(line(title), lines(detail), turn);
}

/// Brings the app to the front, so that a permission dialog of the system is
/// seen. Only macOS needs it, and only the main thread can do it.
pub fn come_forward() {
    #[cfg(target_os = "macos")]
    system::come_forward();
}

/// The right to show a dialog, and the answer that is owed for it. Dropping it
/// unanswered answers no, so that `done` runs exactly once whatever fails.
struct Turn<T: Default> {
    open: &'static AtomicBool,
    done: Option<Box<dyn FnOnce(T) + Send>>,
}

impl<T: Default> Turn<T> {
    /// None, after answering no, while another dialog is open.
    fn take(open: &'static AtomicBool, done: impl FnOnce(T) + Send + 'static) -> Option<Self> {
        if open.swap(true, Ordering::SeqCst) {
            log::info!("a dialog is open already");
            done(T::default());
            return None;
        }
        Some(Self {
            open,
            done: Some(Box::new(done)),
        })
    }

    fn answer(mut self, value: T) {
        self.finish(value);
    }

    fn finish(&mut self, value: T) {
        if let Some(done) = self.done.take() {
            // First, so that `done` may ask the next thing.
            self.open.store(false, Ordering::SeqCst);
            done(value);
        }
    }
}

impl<T: Default> Drop for Turn<T> {
    fn drop(&mut self) {
        if self.done.is_some() {
            log::warn!("could not show a dialog");
            self.finish(T::default());
        }
    }
}

/// Without control characters.
fn line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The same, but keeping the line breaks.
fn lines(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

/// What was typed, as it is kept. None for nothing.
fn answer(typed: &str) -> Option<String> {
    let clean = line(typed);
    let cut: String = clean.trim().chars().take(LONGEST).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// NSAlert, on the main thread.
#[cfg(target_os = "macos")]
mod system {
    use super::{answer, Field, Question, Turn};
    use block2::RcBlock;
    use objc2::rc::autoreleasepool;
    use objc2::{sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSButton, NSTextField, NSView,
    };
    use objc2_core_foundation::{kCFRunLoopCommonModes, CFRunLoop};
    use objc2_foundation::{ns_string, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
    use std::cell::Cell;

    /// Queues `f` for the main thread's run loop. Not the main dispatch queue,
    /// which would stay blocked for as long as `f` runs a dialog.
    fn on_main(f: impl FnOnce() + 'static + Send) {
        let f = Cell::new(Some(f));
        let block = RcBlock::new(move || {
            if let Some(f) = f.take() {
                f();
            }
        });
        let Some(main) = CFRunLoop::main() else {
            return;
        };
        // SAFETY: a system constant.
        let modes = unsafe { kCFRunLoopCommonModes };
        let Some(modes) = modes else {
            return;
        };
        // SAFETY: the mode is a string, and the block only holds `f`, which is
        // Send, and runs it once.
        unsafe { main.perform_block(Some(modes), Some(&block)) };
        main.wake_up();
    }

    pub(super) fn confirm(question: Question, turn: Turn<bool>) {
        on_main(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let agreed = autoreleasepool(|_| {
                let alert = alert(mtm, &question.title, &question.detail);
                let go = alert.addButtonWithTitle(&NSString::from_str(&question.button));
                let cancel = alert.addButtonWithTitle(ns_string!("Cancel"));
                if question.destructive {
                    // macOS 11 and later.
                    if go.respondsToSelector(sel!(setHasDestructiveAction:)) {
                        go.setHasDestructiveAction(true);
                    }
                    // Return cancels. That takes Escape from the Cancel button,
                    // so a button without a size has it instead.
                    go.setKeyEquivalent(ns_string!(""));
                    cancel.setKeyEquivalent(ns_string!("\r"));
                    alert.setAccessoryView(Some(&escape(mtm)));
                }
                run(mtm, &alert)
            });
            turn.answer(agreed);
        });
    }

    pub(super) fn text(field: Field, turn: Turn<Option<String>>) {
        on_main(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let typed = autoreleasepool(|_| {
                let alert = alert(mtm, &field.title, &field.detail);
                alert.addButtonWithTitle(&NSString::from_str(&field.button));
                alert.addButtonWithTitle(ns_string!("Cancel"));
                let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0));
                let input = NSTextField::initWithFrame(NSTextField::alloc(mtm), frame);
                input.setStringValue(&NSString::from_str(&field.text));
                alert.setAccessoryView(Some(&input));
                alert.layout();
                // Taking the focus selects the text.
                alert.window().setInitialFirstResponder(Some(&input));
                run(mtm, &alert).then(|| input.stringValue().to_string())
            });
            turn.answer(typed.as_deref().and_then(answer));
        });
    }

    pub(super) fn tell(title: String, detail: String, turn: Turn<()>) {
        on_main(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            autoreleasepool(|_| {
                let alert = alert(mtm, &title, &detail);
                alert.addButtonWithTitle(ns_string!("OK"));
                run(mtm, &alert);
            });
            turn.answer(());
        });
    }

    pub(super) fn come_forward() {
        if let Some(mtm) = MainThreadMarker::new() {
            activate(mtm);
        }
    }

    /// An accessory app is not active on its own.
    fn activate(mtm: MainThreadMarker) {
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }

    fn alert(mtm: MainThreadMarker, title: &str, detail: &str) -> objc2::rc::Retained<NSAlert> {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(detail));
        alert
    }

    /// Ends the dialog, as a no, when Escape is pressed.
    fn escape(mtm: MainThreadMarker) -> objc2::rc::Retained<NSView> {
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: the application outlives the button, and `stopModal` takes no
        // argument, which an action may do.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!(""),
                Some(&app),
                Some(sel!(stopModal)),
                mtm,
            )
        };
        button.setKeyEquivalent(ns_string!("\u{1b}"));
        button.setBordered(false);
        button.setRefusesFirstResponder(true);
        button.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)));
        let holder = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
        );
        holder.addSubview(&button);
        holder
    }

    /// Whether the first button was chosen.
    fn run(mtm: MainThreadMarker, alert: &NSAlert) -> bool {
        // Or the dialog would get no keys.
        activate(mtm);
        alert.runModal() == NSAlertFirstButtonReturn
    }
}

/// Dialog templates as `DialogBoxIndirectParamW` reads them, built by hand:
/// there is no line-of-text dialog to be had otherwise, and the message box
/// cannot name its buttons.
#[cfg(any(windows, test))]
mod template {
    pub const EDIT: u16 = 100;
    pub const OK: u16 = 1;
    pub const CANCEL: u16 = 2;

    /// What stands under the detail, and what Return does.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Kind {
        /// One line to type in.
        Line,
        /// Only the buttons.
        Question { destructive: bool },
    }
    const BUTTON: u16 = 0x0080;
    const EDIT_CLASS: u16 = 0x0081;
    const STATIC: u16 = 0x0082;

    // Window and dialog styles, as `winuser.h` has them.
    const CHILD: u32 = 0x5000_0000; // WS_CHILD | WS_VISIBLE
    const TABSTOP: u32 = 0x0001_0000;
    const BORDER: u32 = 0x0080_0000;
    const AUTOHSCROLL: u32 = 0x0080;
    const NOPREFIX: u32 = 0x0080;
    const DEFAULT_BUTTON: u32 = 0x0001;
    /// WS_POPUP, WS_CAPTION, WS_SYSMENU, DS_MODALFRAME, DS_SETFONT, DS_CENTER,
    /// DS_SETFOREGROUND.
    const DIALOG: u32 = 0x80C8_0AC0;

    // Sizes in dialog units, which grow with the font.
    const WIDTH: i16 = 230;
    const MARGIN: i16 = 7;
    const INNER: i16 = WIDTH - 2 * MARGIN;
    const HEIGHT: i16 = 14;
    const ROW: i16 = 8;
    /// Fewer than fit in a line, so that no text is cut off.
    const PER_LINE: usize = 44;

    fn rows(text: &str) -> i16 {
        let rows: usize = text
            .split('\n')
            .map(|line| line.chars().count().div_ceil(PER_LINE).max(1))
            .sum();
        rows.min(20) as i16
    }

    fn string(words: &mut Vec<u16>, text: &str) {
        words.extend(
            text.encode_utf16()
                .filter(|&unit| unit != 0 && unit != 0xffff),
        );
        words.push(0);
    }

    fn long(words: &mut Vec<u16>, value: u32) {
        words.extend([value as u16, (value >> 16) as u16]);
    }

    fn item(words: &mut Vec<u16>, style: u32, place: [i16; 4], id: u16, class: u16, text: &str) {
        // Every item starts on a DWORD.
        if words.len() % 2 == 1 {
            words.push(0);
        }
        long(words, CHILD | style);
        long(words, 0);
        words.extend(place.map(|v| v as u16));
        words.extend([id, 0xffff, class]);
        string(words, text);
        // No creation data.
        words.push(0);
    }

    /// The title, the detail, the line to type in if there is one, then
    /// `button` and Cancel. Returned in DWORDs for their alignment.
    pub fn build(title: &str, detail: &str, button: &str, kind: Kind) -> Vec<u32> {
        let typing = kind == Kind::Line;
        let cancels = kind == Kind::Question { destructive: true };
        let default = |is: bool| if is { DEFAULT_BUTTON } else { 0 };
        let text = rows(detail) * ROW;
        let edit = MARGIN + text + 4;
        let buttons = if typing {
            edit + HEIGHT + MARGIN
        } else {
            edit + MARGIN
        };
        let go = (button.chars().count().min(30) as i16 * 4 + 12).max(50);
        let cancel_x = WIDTH - MARGIN - 50;

        let mut words = Vec::new();
        long(&mut words, DIALOG);
        long(&mut words, 0);
        words.push(if typing { 4 } else { 3 });
        words.extend([0, 0, WIDTH, buttons + HEIGHT + MARGIN].map(|v: i16| v as u16));
        // No menu, the usual class.
        words.extend([0, 0]);
        string(&mut words, title);
        words.push(8);
        string(&mut words, "MS Shell Dlg 2");

        item(
            &mut words,
            NOPREFIX,
            [MARGIN, MARGIN, INNER, text],
            0xffff,
            STATIC,
            detail,
        );
        if typing {
            item(
                &mut words,
                BORDER | TABSTOP | AUTOHSCROLL,
                [MARGIN, edit, INNER, HEIGHT],
                EDIT,
                EDIT_CLASS,
                "",
            );
        }
        item(
            &mut words,
            TABSTOP | default(!cancels),
            [cancel_x - 4 - go, buttons, go, HEIGHT],
            OK,
            BUTTON,
            // A single "&" would underline the next letter.
            &button.replace('&', "&&"),
        );
        item(
            &mut words,
            TABSTOP | default(cancels),
            [cancel_x, buttons, 50, HEIGHT],
            CANCEL,
            BUTTON,
            "Cancel",
        );

        words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect()
    }
}

#[cfg(windows)]
mod system {
    use super::template::{self, Kind};
    use super::{answer, Field, Question, Turn, LONGEST};
    use std::cell::RefCell;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        DialogBoxIndirectParamW, EndDialog, GetDlgItem, GetDlgItemTextW, MessageBoxW,
        SendDlgItemMessageW, SetDlgItemTextW, SetForegroundWindow, DLGTEMPLATE, IDCANCEL, IDOK,
        MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, WM_COMMAND, WM_INITDIALOG,
    };

    const EM_SETSEL: u32 = 0x00B1;
    const EM_SETLIMITTEXT: u32 = 0x00C5;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// A thread of its own, as a dialog runs its own message loop.
    fn apart(run: impl FnOnce() + Send + 'static) {
        if let Err(error) = std::thread::Builder::new().name("prompt".into()).spawn(run) {
            log::warn!("no thread for a dialog: {error}");
        }
    }

    pub(super) fn tell(title: String, detail: String, turn: Turn<()>) {
        apart(move || {
            let (title, detail) = (wide(&title), wide(&detail));
            // SAFETY: both strings end in a zero and outlive the call.
            let chosen = unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(detail.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
                )
            };
            // Zero: it was not shown, and dropping the turn says so.
            if chosen.0 != 0 {
                turn.answer(());
            }
        });
    }

    /// What the dialog's procedure is told, and what it brings back.
    #[derive(Default)]
    struct Line {
        start: Vec<u16>,
        /// The control that has the keys at first.
        focus: u16,
        typed: Option<String>,
    }

    thread_local! {
        /// Of the dialog on this thread.
        static LINE: RefCell<Line> = RefCell::default();
    }

    unsafe extern "system" fn procedure(
        dialog: HWND,
        message: u32,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> isize {
        let edit = i32::from(template::EDIT);
        match message {
            WM_INITDIALOG => {
                let (start, focus) = LINE.with_borrow(|line| (line.start.clone(), line.focus));
                // SAFETY: the dialog exists, and `start` ends in a zero. A
                // question has no edit control, and these then do nothing.
                unsafe {
                    if focus == template::EDIT {
                        let _ = SetDlgItemTextW(dialog, edit, PCWSTR(start.as_ptr()));
                    }
                    SendDlgItemMessageW(dialog, edit, EM_SETLIMITTEXT, WPARAM(LONGEST), LPARAM(0));
                    SendDlgItemMessageW(dialog, edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
                    let _ = SetForegroundWindow(dialog);
                    if let Ok(control) = GetDlgItem(Some(dialog), i32::from(focus)) {
                        let _ = SetFocus(Some(control));
                    }
                }
                // False: the focus is set already.
                0
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xffff) as i32;
                if id == IDOK.0 {
                    // Twice the longest, for characters that take two units.
                    let mut buffer = [0u16; 2 * LONGEST + 1];
                    // SAFETY: the dialog exists, and the length is the buffer's.
                    let length = unsafe { GetDlgItemTextW(dialog, edit, &mut buffer) };
                    let typed = buffer.get(..length as usize).unwrap_or_default();
                    let typed = String::from_utf16_lossy(typed);
                    LINE.with_borrow_mut(|line| line.typed = Some(typed));
                } else if id != IDCANCEL.0 {
                    return 0;
                }
                // SAFETY: the dialog exists and is modal.
                let _ = unsafe { EndDialog(dialog, id as isize) };
                1
            }
            _ => 0,
        }
    }

    /// Shows a template until it is closed: true for the button, false for
    /// Cancel, None when it was not shown.
    fn show(template: &[u32], line: Line) -> Option<bool> {
        LINE.set(line);
        // SAFETY: the template is DWORD aligned, holds what it announces, and
        // outlives the call, as does the procedure.
        let ended = unsafe {
            DialogBoxIndirectParamW(
                None,
                template.as_ptr().cast::<DLGTEMPLATE>(),
                None,
                Some(procedure),
                LPARAM(0),
            )
        };
        let agreed = ended == IDOK.0 as isize;
        (agreed || ended == IDCANCEL.0 as isize).then_some(agreed)
    }

    pub(super) fn confirm(question: Question, turn: Turn<bool>) {
        apart(move || {
            let kind = Kind::Question {
                destructive: question.destructive,
            };
            let template =
                template::build(&question.title, &question.detail, &question.button, kind);
            let line = Line {
                focus: if question.destructive {
                    template::CANCEL
                } else {
                    template::OK
                },
                ..Line::default()
            };
            // None: dropping the turn says that it was not shown.
            if let Some(agreed) = show(&template, line) {
                turn.answer(agreed);
            }
        });
    }

    pub(super) fn text(field: Field, turn: Turn<Option<String>>) {
        apart(move || {
            let template = template::build(&field.title, &field.detail, &field.button, Kind::Line);
            let line = Line {
                start: wide(&field.text),
                focus: template::EDIT,
                typed: None,
            };
            if show(&template, line).is_some() {
                // Only there when the button was chosen.
                let typed = LINE.take().typed;
                turn.answer(typed.as_deref().and_then(answer));
            }
        });
    }
}

/// The command lines for `zenity` and `kdialog`, and running them. Values are
/// joined to their option, so that one starting with "-" stays a value.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
mod command {
    use super::{Field, Question};
    pub type Line = (&'static str, Vec<String>);

    /// kdialog reads "\n" and "\\" in its texts.
    fn kde(text: &str) -> String {
        text.replace('\\', "\\\\")
    }

    pub fn confirm(question: &Question) -> [Line; 2] {
        let mut zenity = vec![
            "--question".to_owned(),
            // The text is not markup, and is taken as it is.
            "--no-markup".to_owned(),
            format!("--title={}", question.title),
            format!("--text={}", question.detail),
            format!("--ok-label={}", question.button),
            "--cancel-label=Cancel".to_owned(),
        ];
        if question.destructive {
            zenity.push("--default-cancel".to_owned());
        }
        let kind = if question.destructive {
            "--warningyesno"
        } else {
            "--yesno"
        };
        let kdialog = vec![
            format!("--title={}", question.title),
            format!("--yes-label={}", question.button),
            "--no-label=Cancel".to_owned(),
            format!("{kind}={}", kde(&question.detail)),
        ];
        [("zenity", zenity), ("kdialog", kdialog)]
    }

    pub fn text(field: &Field) -> [Line; 2] {
        // zenity shows this label without markup, but reads backslash escapes
        // and takes "_" to mark a shortcut.
        let label = field.detail.replace('\\', "\\\\").replace('_', "__");
        let zenity = vec![
            "--entry".to_owned(),
            format!("--title={}", field.title),
            format!("--text={label}"),
            format!("--entry-text={}", field.text),
            format!("--ok-label={}", field.button),
            "--cancel-label=Cancel".to_owned(),
        ];
        let kdialog = vec![
            format!("--title={}", field.title),
            format!("--ok-label={}", field.button),
            "--cancel-label=Cancel".to_owned(),
            format!("--inputbox={}", kde(&field.detail)),
            // What follows is the text to start with, whatever it looks like.
            "--".to_owned(),
            field.text.clone(),
        ];
        [("zenity", zenity), ("kdialog", kdialog)]
    }

    pub fn tell(title: &str, detail: &str) -> [Line; 2] {
        let zenity = vec![
            "--info".to_owned(),
            "--no-markup".to_owned(),
            format!("--title={title}"),
            format!("--text={detail}"),
        ];
        let kdialog = vec![
            format!("--title={title}"),
            format!("--msgbox={}", kde(detail)),
        ];
        [("zenity", zenity), ("kdialog", kdialog)]
    }

    /// Runs the first of these that is installed. What it printed if the person
    /// agreed. Any other end is a no: asking again would be a second dialog.
    #[cfg(unix)]
    pub fn run(lines: &[Line]) -> Option<String> {
        use std::io::ErrorKind;
        use std::process::{Command, Stdio};

        for (program, arguments) in lines {
            let ran = Command::new(program)
                .args(arguments)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output();
            return match ran {
                Ok(output) if output.status.success() => {
                    Some(String::from_utf8_lossy(&output.stdout).into_owned())
                }
                Ok(output) => {
                    // One means the person said no.
                    if output.status.code() != Some(1) {
                        log::warn!("{program} failed: {}", output.status);
                    }
                    None
                }
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => {
                    log::warn!("cannot run {program}: {error}");
                    None
                }
            };
        }
        log::warn!("cannot ask: neither zenity nor kdialog is installed");
        None
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use super::{answer, command, Field, Question, Turn};

    /// A thread of its own, which waits for the dialog's program.
    fn apart(run: impl FnOnce() + Send + 'static) {
        if let Err(error) = std::thread::Builder::new().name("prompt".into()).spawn(run) {
            log::warn!("no thread for a dialog: {error}");
        }
    }

    pub(super) fn tell(title: String, detail: String, turn: Turn<()>) {
        apart(move || {
            command::run(&command::tell(&title, &detail));
            turn.answer(());
        });
    }

    pub(super) fn confirm(question: Question, turn: Turn<bool>) {
        apart(move || turn.answer(command::run(&command::confirm(&question)).is_some()));
    }

    pub(super) fn text(field: Field, turn: Turn<Option<String>>) {
        apart(move || {
            let typed = command::run(&command::text(&field));
            turn.answer(typed.as_deref().and_then(answer));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::template::Kind;
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn answers_are_trimmed_cleaned_and_capped() {
        assert_eq!(answer("  Alex \n").as_deref(), Some("Alex"));
        assert_eq!(answer("A\u{7}l\tex\u{9f}").as_deref(), Some("Alex"));
        for nothing in ["", "   ", "\n\t", "\u{1b}"] {
            assert_eq!(answer(nothing), None, "{nothing:?}");
        }
        assert_eq!(answer(&"\u{e9}".repeat(80)).unwrap().chars().count(), 60);
        // The cut must not leave a space at the end.
        let cut = format!("{} b", "a".repeat(59));
        assert_eq!(answer(&cut).unwrap(), "a".repeat(59));
    }

    #[test]
    fn one_dialog_at_a_time_and_every_one_is_answered() {
        static OPEN: AtomicBool = AtomicBool::new(false);
        let (answers, seen) = mpsc::channel();
        let ask = |name| {
            let answers = answers.clone();
            Turn::take(&OPEN, move |agreed: bool| {
                answers.send((name, agreed)).unwrap();
            })
        };
        let first = ask("first").unwrap();
        assert!(ask("second").is_none());
        first.answer(true);
        // Never answered, as when it cannot be shown.
        drop(ask("third").unwrap());
        assert!(ask("fourth").is_some());
        let seen: Vec<_> = seen.try_iter().collect();
        assert_eq!(
            seen,
            [
                ("second", false),
                ("first", true),
                ("third", false),
                ("fourth", false)
            ]
        );
    }

    fn words(template: &[u32]) -> Vec<u16> {
        template
            .iter()
            .flat_map(|&v| [v as u16, (v >> 16) as u16])
            .collect()
    }

    /// Reads a string that ends in a zero, and moves past it.
    fn read(words: &[u16], at: &mut usize) -> String {
        let length = words[*at..].iter().position(|&w| w == 0).unwrap();
        let text = String::from_utf16(&words[*at..*at + length]).unwrap();
        *at += length + 1;
        text
    }

    /// The title of a template, and its items as style, id, class, and text.
    /// Checks on the way that it holds what it announces.
    fn parse(template: &[u32]) -> (String, Vec<(u32, u16, u16, String)>) {
        let words = words(template);
        let (width, height) = (words[7] as i16, words[8] as i16);
        let mut at = 11;
        let title = read(&words, &mut at);
        assert_eq!(words[at], 8);
        at += 1;
        assert_eq!(read(&words, &mut at), "MS Shell Dlg 2");
        let mut items = Vec::new();
        for _ in 0..words[4] {
            at += at % 2;
            let style = u32::from(words[at]) | u32::from(words[at + 1]) << 16;
            let place: Vec<i16> = words[at + 4..at + 8].iter().map(|&v| v as i16).collect();
            assert!(place[0] + place[2] <= width && place[1] + place[3] <= height);
            let (id, class) = (words[at + 8], words[at + 10]);
            assert_eq!(words[at + 9], 0xffff);
            at += 11;
            items.push((style, id, class, read(&words, &mut at)));
            assert_eq!(words[at], 0, "creation data");
            at += 1;
        }
        assert!(words.len() - at <= 1);
        (title, items)
    }

    fn names(items: &[(u32, u16, u16, String)]) -> Vec<(u16, u16, &str)> {
        items.iter().map(|i| (i.1, i.2, i.3.as_str())).collect()
    }

    #[test]
    fn the_template_holds_what_it_announces() {
        // Title lengths of both parities move everything after them.
        for title in ["Name", "Names"] {
            let built = template::build(title, "Who is this?", "Save & close", Kind::Line);
            let (read, items) = parse(&built);
            assert_eq!(read, title);
            assert_eq!(
                names(&items),
                [
                    (0xffff, 0x82, "Who is this?"),
                    (template::EDIT, 0x81, ""),
                    (template::OK, 0x80, "Save && close"),
                    (template::CANCEL, 0x80, "Cancel"),
                ]
            );
        }
    }

    #[test]
    fn a_question_has_no_line_and_cancels_by_default_when_destructive() {
        for destructive in [false, true] {
            let kind = Kind::Question { destructive };
            let (_, items) = parse(&template::build("Faces", "Remove Alex?", "Remove", kind));
            assert_eq!(
                names(&items),
                [
                    (0xffff, 0x82, "Remove Alex?"),
                    (template::OK, 0x80, "Remove"),
                    (template::CANCEL, 0x80, "Cancel"),
                ]
            );
            // BS_DEFPUSHBUTTON.
            let defaults = [items[1].0 & 1, items[2].0 & 1];
            assert_eq!(defaults, [u32::from(!destructive), u32::from(destructive)]);
        }
    }

    #[test]
    fn a_longer_detail_makes_a_taller_dialog() {
        let height = |detail: &str| words(&template::build("t", detail, "OK", Kind::Line))[8];
        assert!(height(&"a".repeat(100)) > height("a"));
        assert!(height("a\nb") > height("a"));
    }

    fn question(destructive: bool) -> Question {
        Question {
            title: "-title".into(),
            detail: "--help <b> & a\\n_b".into(),
            button: "-Remove".into(),
            destructive,
        }
    }

    #[test]
    fn a_question_stays_text_for_both_programs() {
        let [(zenity, z), (kdialog, k)] = command::confirm(&question(true));
        assert_eq!((zenity, kdialog), ("zenity", "kdialog"));
        assert_eq!(
            z,
            [
                "--question",
                "--no-markup",
                "--title=-title",
                "--text=--help <b> & a\\n_b",
                "--ok-label=-Remove",
                "--cancel-label=Cancel",
                "--default-cancel",
            ]
        );
        assert_eq!(
            k,
            [
                "--title=-title",
                "--yes-label=-Remove",
                "--no-label=Cancel",
                "--warningyesno=--help <b> & a\\\\n_b",
            ]
        );
        let [(_, z), (_, k)] = command::confirm(&question(false));
        assert!(!z.contains(&"--default-cancel".to_owned()));
        assert!(k[3].starts_with("--yesno="));
    }

    #[test]
    fn a_field_stays_text_for_both_programs() {
        let field = Field {
            title: "Name".into(),
            detail: "a_b \\t & c".into(),
            button: "Save".into(),
            text: "--version".into(),
        };
        let [(_, z), (_, k)] = command::text(&field);
        assert_eq!(z[0], "--entry");
        assert_eq!(z[2], "--text=a__b \\\\t & c");
        assert_eq!(z[3], "--entry-text=--version");
        assert_eq!(k[3], "--inputbox=a_b \\\\t & c");
        assert_eq!(k[4..], ["--", "--version"]);
    }

    #[test]
    fn a_message_stays_text_for_both_programs() {
        let [(_, z), (_, k)] = command::tell("-title", "<b> \\n");
        assert_eq!(
            z,
            ["--info", "--no-markup", "--title=-title", "--text=<b> \\n"]
        );
        assert_eq!(k, ["--title=-title", "--msgbox=<b> \\\\n"]);
    }

    /// With harmless programs in the place of the dialogs.
    #[cfg(unix)]
    #[test]
    fn only_a_missing_program_leads_to_the_next() {
        let missing = ("capsule-no-such-program", Vec::new());
        let yes = ("echo", vec!["typed".to_owned()]);
        let no = ("false", Vec::new());
        assert_eq!(
            command::run(&[missing.clone(), yes.clone()]).as_deref(),
            Some("typed\n")
        );
        assert_eq!(command::run(&[no, yes]), None);
        assert_eq!(command::run(&[missing]), None);
    }
}
