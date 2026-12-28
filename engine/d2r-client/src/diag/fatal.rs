//! Tells the player why the game stopped. The game itself can no longer draw or answer, so a second start of the
//! program shows the message after the first one is gone.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The argument of the start that only shows a message.
const SHOW: &str = "--stopped-because";
/// Longer causes make a window that does not fit the screen.
const CAUSE: usize = 600;

/// Someone sits in front of this program.
static ATTENDED: AtomicBool = AtomicBool::new(false);

/// A window will open and somebody looks at it. Scripts and tests do not get a message they cannot close.
pub fn attended() {
    ATTENDED.store(true, Ordering::Release);
}

fn message(cause: &str, report: Option<&Path>) -> String {
    let mut short: String = cause.chars().take(CAUSE).collect();
    if short.len() < cause.len() {
        short.push_str(" ...");
    }
    let report = report.map_or_else(
        || "No report could be written.".to_owned(),
        |path| format!("A report for whoever helps you is in\n{}\nIt stays on this computer.", path.display()),
    );
    format!("The game had to stop.\n\n{short}\n\n{report}")
}

/// Shows the cause once. Later errors are only the wake of the first.
pub fn tell(cause: &str, report: Option<&Path>) {
    if ATTENDED.swap(false, Ordering::AcqRel)
        && let Ok(program) = std::env::current_exe()
    {
        let _ = std::process::Command::new(program).arg(SHOW).arg(message(cause, report)).spawn();
    }
}

/// True when this start was only there to show a message.
pub fn shown(args: &[String]) -> bool {
    let [verb, text] = args else { return false };
    if verb != SHOW {
        return false;
    }
    show(text);
    true
}

#[cfg(windows)]
fn show(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (text, title) = (wide(text), wide("The game stopped"));
    // SAFETY: both strings are terminated and live through this synchronous call.
    unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

#[cfg(not(windows))]
fn show(text: &str) {
    eprintln!("{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_names_the_cause_and_the_report() {
        let text = message("The file items.txt is missing.", Some(Path::new("logs/crash-1.log")));
        assert!(text.contains("The file items.txt is missing.") && text.contains("crash-1.log"));
        assert!(message("x", None).contains("No report"));
        assert!(message(&"y".repeat(5000), None).len() < 800);
    }

    #[test]
    fn only_the_start_made_for_it_shows_a_message() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
        assert!(!shown(&args(&["realm", "--d2r"])));
        assert!(!shown(&args(&[SHOW])));
        // Nobody watches a test, so this starts no program.
        tell("a test", None);
    }
}
