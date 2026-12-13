//! Being the default browser: on macOS through Launch Services, on Linux
//! through `xdg-settings` and the installed desktop entry.

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::CString;

    use objc2::{class, msg_send, runtime::AnyObject};

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn LSCopyDefaultHandlerForURLScheme(scheme: *const AnyObject) -> *mut AnyObject;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: *const std::ffi::c_void);
    }

    const SCHEMES: [&str; 2] = ["http", "https"];

    /// An NSString, which is also a CFString.
    fn string(text: &str) -> *mut AnyObject {
        let Ok(text) = CString::new(text) else {
            return std::ptr::null_mut();
        };
        // SAFETY: a class method with a NUL-terminated string that outlives it.
        unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] }
    }

    fn bundle_id() -> *mut AnyObject {
        // SAFETY: plain getters on the main bundle.
        unsafe {
            let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
            match bundle.as_ref() {
                Some(bundle) => msg_send![bundle, bundleIdentifier],
                None => std::ptr::null_mut(),
            }
        }
    }

    pub fn is_default() -> bool {
        let ours = bundle_id();
        if ours.is_null() {
            return false;
        }
        SCHEMES.iter().all(|scheme| {
            // SAFETY: the strings are valid for the call, and what the Copy
            // function returns is ours to release.
            unsafe {
                let handler = LSCopyDefaultHandlerForURLScheme(string(scheme));
                let Some(handler) = handler.as_ref() else {
                    return false;
                };
                // Bundle ids are not case sensitive.
                let order: i64 = msg_send![handler, caseInsensitiveCompare: ours];
                CFRelease(std::ptr::from_ref(handler).cast());
                order == 0
            }
        })
    }
}

#[cfg(target_os = "macos")]
pub use native::is_default;

/// The desktop entry the Linux install puts in place
/// (`scripts/linux/com.browsewithorbit.app.desktop`), named for the app id
/// the windows carry.
#[cfg(target_os = "linux")]
pub const DESKTOP_ENTRY: &str = "com.browsewithorbit.app.desktop";

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::DESKTOP_ENTRY;

    /// The last answer `xdg-settings` gave.
    static KNOWN: AtomicBool = AtomicBool::new(false);
    /// Set while a thread is asking it.
    static ASKING: AtomicBool = AtomicBool::new(false);
    /// Counts `recheck`s, so an answer asked for before one does not
    /// overwrite what it found.
    static RECHECKS: AtomicUsize = AtomicUsize::new(0);

    /// Whether Orbit was the default browser when last asked. Asking takes
    /// `xdg-settings` a good part of a second, too long for the main thread,
    /// so this answers at once and asks again on a thread of its own; the
    /// next call has what it said. Called once as the app starts, so the
    /// first page to want it has an answer.
    pub fn is_default() -> bool {
        if !ASKING.swap(true, Ordering::AcqRel) {
            let spawned = std::thread::Builder::new()
                .name("default-browser".into())
                .spawn(|| {
                    let before = RECHECKS.load(Ordering::Acquire);
                    let yes = ask();
                    if RECHECKS.load(Ordering::Acquire) == before {
                        KNOWN.store(yes, Ordering::Release);
                    }
                    ASKING.store(false, Ordering::Release);
                });
            if spawned.is_err() {
                ASKING.store(false, Ordering::Release);
            }
        }
        KNOWN.load(Ordering::Acquire)
    }

    /// Asks `xdg-settings` now, on the calling thread, and keeps the answer:
    /// for once it has just been changed.
    pub fn recheck() -> bool {
        RECHECKS.fetch_add(1, Ordering::AcqRel);
        let yes = ask();
        KNOWN.store(yes, Ordering::Release);
        yes
    }

    /// With no `xdg-settings`, or no answer, Orbit is not the default.
    fn ask() -> bool {
        // Without $BROWSER, which xdg-settings would answer with instead of
        // the mimeapps.list that links from other apps go by.
        std::process::Command::new("xdg-settings")
            .env_remove("BROWSER")
            .args(["check", "default-web-browser", DESKTOP_ENTRY])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout.trim_ascii() == b"yes")
    }
}

#[cfg(target_os = "linux")]
pub use linux::{is_default, recheck};

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn is_default() -> bool {
    false
}
