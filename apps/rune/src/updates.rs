//! Automatic updates: Sparkle (pinned in Config/release.json) driven through the Objective-C
//! runtime, only when the app runs from its own bundle (Matilde Beta.app). Running with cargo run
//! or in tests never loads the framework, so those paths stay untouched.
//!
//! Same configuration as the Mac app's AppUpdater: SPUStandardUpdaterController with Sparkle's
//! standard user driver, started but never installing automatically, no system-profile
//! submission, the feed URL and EdDSA public key from Info.plist, and the macOS major version
//! appended to Sparkle's user agent (the counted feed reads it).
//!
//! Relaunch safety: Sparkle quits the app through NSApp terminate:, which AppKit delivers to
//! Rune's application delegate as applicationShouldTerminate: -> applicationWillTerminate:.
//! Rune (crates/rune-window/src/macos/app.rs) then posts LoopExiting, and the host runs every
//! window's App::on_quit hook (crates/rune-host/src/window/app_events/exit.rs, quit_hosts)
//! before the process ends. main.rs wires that hook to flush_on_exit, which saves the active
//! draft, the stash and the comparison buffer, so pending writing is on disk before relaunch.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

/// The Sparkle framework inside the bundle that contains exe, if there is one.
fn framework_in_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let app = contents.parent()?;
    if app.extension()? != "app" {
        return None;
    }
    let framework = contents.join("Frameworks").join("Sparkle.framework");
    framework.is_dir().then_some(framework)
}

fn sparkle_framework() -> Option<PathBuf> {
    framework_in_bundle(&std::env::current_exe().ok()?)
}

/// Load Sparkle and start the updater when running from the app bundle. Does nothing under
/// cargo run or in tests (the executable is not inside an .app) and is idempotent.
pub fn init() {
    #[cfg(target_os = "macos")]
    {
        if sparkle::is_available() {
            return;
        }
        let Some(framework) = sparkle_framework() else {
            return;
        };
        if sparkle::start(&framework).is_none() {
            eprintln!("Matilde: could not start the updater.");
        }
    }
}

/// True inside the bundled app, before the updater has started. The menu bar is built first, so
/// it asks this rather than `available`.
pub fn bundled() -> bool {
    cfg!(target_os = "macos") && sparkle_framework().is_some()
}

/// True when the updater was started in the bundled app; menu items and palette actions only
/// appear then.
pub fn available() -> bool {
    #[cfg(target_os = "macos")]
    {
        sparkle::is_available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// True while an update is being looked at, fetched or put in place, which may be waiting for the
/// app to end.
pub fn is_busy() -> bool {
    #[cfg(target_os = "macos")]
    {
        sparkle::in_session()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// User-initiated check, for the Check for Updates... menu item and the command palette.
/// Quietly does nothing outside the bundled app or while Sparkle is busy.
pub fn check_now() {
    #[cfg(target_os = "macos")]
    {
        sparkle::check_now();
    }
}

/// Packaging self-check (MATILDE_UPDATE_SELFTEST=1): loads Sparkle in the built bundle, prints
/// what it found and exits before Rune starts, so packaging can verify the updater wiring
/// without showing a window. Does nothing unless the variable is set to 1.
pub fn packaging_self_test() {
    #[cfg(target_os = "macos")]
    {
        if std::env::var_os("MATILDE_UPDATE_SELFTEST").as_deref()
            != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        let Some(framework) = sparkle_framework() else {
            println!("updates-selftest: not-running-from-bundle");
            std::process::exit(1);
        };
        let started = sparkle::start(&framework).is_some();
        let details = if started {
            sparkle::describe()
        } else {
            String::from("no-updater")
        };
        let ok = started && sparkle::is_available();
        println!("updates-selftest: framework=present started={started} {details}");
        std::process::exit(if ok { 0 } else { 1 });
    }
}

#[cfg(target_os = "macos")]
mod sparkle {
    use std::cell::RefCell;
    use std::path::Path;
    use std::ptr;

    use rune_objc::foundation::{NSProcessInfo, NSString};
    use rune_objc::runtime::{AnyObject, BOOL, Class, from_objc_bool};
    use rune_objc::sel::lookup_class;
    use rune_objc::{Retained, class, msg_send};

    thread_local! {
        static CONTROLLER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
        static UPDATER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    }

    /// Loads Sparkle.framework the way a non-linked embed is loaded, so its Objective-C classes
    /// register and know their own bundle.
    fn load_framework(framework: &Path) -> Option<()> {
        let path = NSString::from_str(&framework.to_string_lossy());
        let bundle: *mut AnyObject = unsafe {
            msg_send![class!(NSBundle), bundleWithPath: path.as_objc_ptr()]
        };
        if bundle.is_null() {
            return None;
        }
        let loaded: BOOL = unsafe { msg_send![bundle, load] };
        from_objc_bool(loaded).then_some(())
    }

    /// SPUStandardUpdaterController(startingUpdater: false, updaterDelegate: nil,
    /// userDriverDelegate: nil), then the user agent and startUpdater(), like AppUpdater.swift.
    pub(super) fn start(framework: &Path) -> Option<()> {
        load_framework(framework)?;
        let cls: &'static Class = lookup_class(c"SPUStandardUpdaterController")?;
        let controller = unsafe {
            let alloc: *mut AnyObject = msg_send![cls, alloc];
            let made: *mut AnyObject = msg_send![
                alloc,
                initWithStartingUpdater: false,
                updaterDelegate: ptr::null_mut::<AnyObject>(),
                userDriverDelegate: ptr::null_mut::<AnyObject>()
            ];
            Retained::from_retained(made)?
        };
        let updater = unsafe {
            let raw: *mut AnyObject = msg_send![&controller, updater];
            Retained::retain_raw(raw)?
        };

        // Sparkle's default is "Matilde Beta/<version> Sparkle/<version>"; the feed counts update
        // checks by app version and macOS major version read from this user agent.
        let template: *const AnyObject = unsafe { msg_send![&updater, userAgentString] };
        let template = unsafe { NSString::retain_ptr(template) };
        let major = NSProcessInfo::process_info().operating_system_version().majorVersion;
        let suffix = NSString::from_str(&format!(" macOS/{major}"));
        let agent = match template {
            Some(template) => template.string_by_appending(&suffix),
            None => suffix,
        };
        let _: () = unsafe { msg_send![&updater, setUserAgentString: agent.as_objc_ptr()] };

        // Starts Sparkle's scheduled checks (SUEnableAutomaticChecks in Info.plist). Automatic
        // installation, automatic-update permission and profile submission stay off there.
        let _: () = unsafe { msg_send![&controller, startUpdater] };
        CONTROLLER.with(|slot| *slot.borrow_mut() = Some(controller));
        UPDATER.with(|slot| *slot.borrow_mut() = Some(updater));
        Some(())
    }

    pub(super) fn is_available() -> bool {
        CONTROLLER.with(|slot| slot.borrow().is_some())
    }

    fn can_check_updates(updater: &Retained<AnyObject>) -> bool {
        let can: BOOL = unsafe { msg_send![updater.as_ptr(), canCheckForUpdates] };
        from_objc_bool(can)
    }

    pub(super) fn in_session() -> bool {
        UPDATER.with(|slot| {
            slot.borrow().as_ref().is_some_and(|updater| {
                let busy: BOOL = unsafe { msg_send![updater.as_ptr(), sessionInProgress] };
                from_objc_bool(busy)
            })
        })
    }

    pub(super) fn can_check() -> bool {
        UPDATER.with(|slot| slot.borrow().as_ref().is_some_and(can_check_updates))
    }

    /// The same action the Mac app's AppUpdater calls: controller.checkForUpdates(nil), guarded by
    /// canCheckForUpdates so Sparkle is never asked to start a check it would refuse.
    pub(super) fn check_now() {
        if !can_check() {
            return;
        }
        CONTROLLER.with(|slot| {
            if let Some(controller) = slot.borrow().as_ref() {
                let _: () = unsafe {
                    msg_send![controller.as_ptr(), checkForUpdates: ptr::null_mut::<AnyObject>()]
                };
            }
        });
    }

    fn nsstring(ptr: *const AnyObject) -> String {
        unsafe { NSString::retain_ptr(ptr) }
            .map(|value| value.to_string_utf8())
            .unwrap_or_default()
    }

    /// One line of what Sparkle sees, printed by packaging_self_test.
    pub(super) fn describe() -> String {
        UPDATER.with(|slot| {
            let borrow = slot.borrow();
            let Some(updater) = borrow.as_ref() else {
                return String::from("no-updater");
            };
            let feed: *mut AnyObject = unsafe { msg_send![updater.as_ptr(), feedURL] };
            let feed = if feed.is_null() {
                String::from("none")
            } else {
                let absolute: *const AnyObject = unsafe { msg_send![feed, absoluteString] };
                nsstring(absolute)
            };
            let agent: *const AnyObject = unsafe { msg_send![updater.as_ptr(), userAgentString] };
            format!(
                "feed={feed} userAgent={} canCheck={}",
                nsstring(agent),
                can_check_updates(updater)
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_app_bundle_has_the_updater_framework() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Matilde Beta.app");
        let exe = app.join("Contents/MacOS/Matilde Beta");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();

        // An .app without Sparkle.framework is not a bundled updater.
        assert_eq!(framework_in_bundle(&exe), None);

        let framework = app.join("Contents/Frameworks/Sparkle.framework");
        std::fs::create_dir_all(&framework).unwrap();
        assert_eq!(framework_in_bundle(&exe), Some(framework));

        // A cargo build binary never counts, even beside a Frameworks folder.
        let bare = temp.path().join("target/debug/matilde-rune");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::fs::write(&bare, b"").unwrap();
        std::fs::create_dir_all(
            temp.path()
                .join("target/debug/Frameworks/Sparkle.framework"),
        )
        .unwrap();
        assert_eq!(framework_in_bundle(&bare), None);
    }

    #[test]
    fn cargo_test_runs_without_the_updater() {
        assert!(!available());
        check_now(); // A no-op outside the bundled app.
    }
}
