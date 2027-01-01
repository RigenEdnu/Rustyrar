//! Ctrl-C cancels the work, which then removes its temporary files. A second one ends the program at once.

use rustyrar_core::CancelToken;
use std::sync::OnceLock;

/// What a signal cancels.
static CANCEL: OnceLock<CancelToken> = OnceLock::new();

/// Call it once, before the work starts.
pub fn cancel_on_signal(cancel: &CancelToken) {
    if CANCEL.set(cancel.clone()).is_ok() {
        system::listen();
    }
}

/// Cancel the work. Returns false if that was done before. Only reads and sets atomic values, so a
/// signal handler may call it.
fn cancel_first() -> bool {
    CANCEL.get().is_some_and(|cancel| {
        let is_first = !cancel.is_cancelled();
        cancel.cancel();
        is_first
    })
}

#[cfg(unix)]
mod system {
    use super::cancel_first;
    use libc::{SA_RESTART, SIG_DFL, SIG_IGN, SIGHUP, SIGINT, SIGTERM, c_int, sigaction};
    use std::{mem, ptr};

    pub fn listen() {
        for signal in [SIGINT, SIGTERM, SIGHUP] {
            // SAFETY: a zeroed `sigaction` is valid, and `on_signal` only does what a handler may.
            unsafe {
                let mut old: sigaction = mem::zeroed();
                // Whoever started the program can have decided that it ignores this, as `nohup` does.
                if sigaction(signal, ptr::null(), &mut old) != 0 || old.sa_sigaction == SIG_IGN {
                    continue;
                }
                let mut new: sigaction = mem::zeroed();
                new.sa_sigaction = on_signal as extern "C" fn(c_int) as usize;
                new.sa_flags = SA_RESTART;
                libc::sigemptyset(&mut new.sa_mask);
                sigaction(signal, &new, ptr::null_mut());
            }
        }
    }

    extern "C" fn on_signal(signal: c_int) {
        if !cancel_first() {
            // SAFETY: both may be called in a handler. The signal comes when this one returns.
            unsafe {
                libc::signal(signal, SIG_DFL);
                libc::raise(signal);
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use super::cancel_first;
    use std::time::Duration;

    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    pub fn listen() {
        // SAFETY: the handler has the right type and lives as long as the program.
        unsafe { SetConsoleCtrlHandler(Some(on_event), 1) };
    }

    /// Windows calls it on a thread of its own. After 0, the system ends the program.
    unsafe extern "system" fn on_event(event: u32) -> i32 {
        if !cancel_first() {
            return 0;
        }
        if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            // The window is closed or the user logs off: the program ends when this returns, and after
            // five seconds anyway. Normally it is done before that.
            std::thread::sleep(Duration::from_secs(10));
        }
        1
    }
}

#[cfg(not(any(unix, windows)))]
mod system {
    pub fn listen() {}
}
