//! The menu bar process's other job: showing nit's notifications as nit's own. It runs from nit's
//! app (`desktop/mac.rs`), so macOS shows them with nit's name and icon, asks you once
//! whether nit may, and hands a click back here, which opens the review (or the Launchpad) in
//! your browser. The server says what to show on this process's stdin, one JSON line each, and
//! hears on its stdout whether macOS lets nit notify; the end of stdin is the server's end.
//!
//! This app is also started on its own, with no server to read (`respond`): by macOS, when you
//! click a notification after nit's server stopped; by you, from Spotlight or the Dock; by a page
//! whose server stopped (`nit://start`); by a link to a page of a repository
//! (`nit://github.com/acme/shop/pull/7`); by Open in nit, in another app's Services menu
//! (`desktop/services.rs`). It starts nit's server, opens what was clicked (the Launchpad, when you
//! opened the app; the review, for a link; nothing for the page, which is there already), and
//! ends. Opened while nit runs, this process opens the Launchpad, or the review a link names.

#![expect(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWorkspace};
use objc2_foundation::{
    NSData, NSFileHandle, NSFileHandleNotificationDataItem, NSFileHandleReadCompletionNotification,
    NSNotification, NSNotificationCenter, NSObjectNSDelayedPerforming, NSString, NSURL,
};
use serde_json::{json, Value};

use super::{link, MenuBar};
use crate::app::forge_link::ForgeLink;

// UNUserNotificationCenter and its kin, reached by name: no binding crate is needed for five
// classes, and the framework is linked here.
#[link(name = "UserNotifications", kind = "framework")]
extern "C" {}

/// How long the app, started on its own, waits to hear it was for a notification or a page, in
/// seconds.
const WAITS_FOR_CLICK: f64 = 1.0;

/// What the server said on a line of stdin.
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// Show this.
    Notify {
        key: String,
        title: String,
        body: String,
        to: String,
    },
    /// Ask macOS (and so you) whether nit may notify.
    Ask,
}

/// A line from the server; `None` for one this nit doesn't know (from a newer server).
#[must_use]
pub fn said(line: &str) -> Option<Said> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["ask"] == true {
        return Some(Said::Ask);
    }
    let n = v.get("notify")?;
    let text = |k: &str| n[k].as_str().map(str::to_owned);
    Some(Said::Notify {
        key: text("key")?,
        title: text("title")?,
        body: text("body").unwrap_or_default(),
        to: text("to").unwrap_or_else(|| "/".into()),
    })
}

/// A notification's identifier, which carries where a click goes: macOS hands back only that.
const SEP: char = '\u{1f}';

#[must_use]
pub fn identifier(to: &str, key: &str) -> String {
    format!("nit{SEP}{to}{SEP}{key}")
}

/// Where a click on the notification with this identifier goes; nit's Launchpad for one that
/// isn't nit's.
#[must_use]
pub fn to_of(identifier: &str) -> String {
    identifier
        .split(SEP)
        .nth(1)
        .filter(|to| to.starts_with('/') && !to.starts_with("//"))
        .unwrap_or("/")
        .to_owned()
}

/// What macOS's `UNAuthorizationStatus` means for nit.
#[must_use]
pub fn permission(status: isize) -> &'static str {
    match status {
        // Authorized, provisional, ephemeral.
        2..=4 => "allowed",
        1 => "denied",
        _ => "not-asked",
    }
}

/// Tells the server whether nit may notify: one line on stdout.
fn tell(word: &str) {
    use std::io::Write as _;
    // The server may be gone already, and then this process is on its way out.
    let _ = writeln!(std::io::stdout(), "{}", json!({ "permission": word }));
}

/// macOS's notification centre for this app; none outside an app bundle, where asking for it
/// would stop the process.
fn center() -> Option<Retained<AnyObject>> {
    let exe = std::env::current_exe().ok()?;
    if !crate::desktop::mac::inside_bundle(&exe) {
        return None;
    }
    let class = AnyClass::get(c"UNUserNotificationCenter")?;
    unsafe { msg_send![class, currentNotificationCenter] }
}

/// Tells the server what macOS says now, without asking you.
fn report(center: &AnyObject) {
    let done = RcBlock::new(|settings: *mut AnyObject| {
        let status: isize = if settings.is_null() {
            0
        } else {
            unsafe { msg_send![&*settings, authorizationStatus] }
        };
        tell(permission(status));
    });
    unsafe {
        let _: () = msg_send![center, getNotificationSettingsWithCompletionHandler: &*done];
    }
}

/// Asks macOS whether nit may notify: you are asked the first time, then it answers as you
/// said. `then` runs once the answer is in, allowed or not.
fn ask_then(center: &Retained<AnyObject>, then: impl Fn(bool) + 'static) {
    let after = center.clone();
    let done = RcBlock::new(move |granted: Bool, _error: *mut AnyObject| {
        report(&after);
        then(granted.as_bool());
    });
    // Alert and sound.
    let options: usize = (1 << 2) | (1 << 1);
    unsafe {
        let _: () = msg_send![&**center, requestAuthorizationWithOptions: options, completionHandler: &*done];
    }
}

/// Shows one notification. macOS asks you first, the first time.
fn post(center: &Retained<AnyObject>, key: &str, title: &str, body: &str, to: &str) {
    let (Some(content_class), Some(request_class), Some(sound_class)) = (
        AnyClass::get(c"UNMutableNotificationContent"),
        AnyClass::get(c"UNNotificationRequest"),
        AnyClass::get(c"UNNotificationSound"),
    ) else {
        return;
    };
    let content: Retained<AnyObject> = unsafe { msg_send![content_class, new] };
    let sound: Option<Retained<AnyObject>> = unsafe { msg_send![sound_class, defaultSound] };
    unsafe {
        let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
        let _: () = msg_send![&*content, setSound: sound.as_deref()];
    }
    let id = NSString::from_str(&identifier(to, key));
    let request: Option<Retained<AnyObject>> = unsafe {
        msg_send![request_class, requestWithIdentifier: &*id, content: &*content, trigger: Option::<&AnyObject>::None]
    };
    let Some(request) = request else { return };
    let target = center.clone();
    ask_then(center, move |granted| {
        if granted {
            unsafe {
                let _: () = msg_send![&*target, addNotificationRequest: &*request, withCompletionHandler: Option::<&DynBlock<dyn Fn(*mut AnyObject)>>::None];
            }
        }
    });
}

/// nit's address for `to`, from its server, which is started first when it isn't running. `None`
/// when there is no nit to start, or it didn't come up: that is said in an alert.
fn reach(mtm: MainThreadMarker, to: &str) -> Option<String> {
    if let Some(url) = link(to) {
        return Some(url);
    }
    let exe = std::env::current_exe().ok()?;
    let (nit, _) = crate::desktop::mac::read_launch(&exe)?;
    if !nit.exists() {
        alert(
            mtm,
            "nit isn't installed any more",
            "Move this app to the Bin, or install nit again.",
        );
        return None;
    }
    let started = crate::link::start(&nit, &["daemon"]).is_ok();
    let url = started.then(|| {
        (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            link(to)
        })
    });
    if url.as_ref().is_none_or(Option::is_none) {
        alert(
            mtm,
            "nit didn't start",
            "Run nit logs in a terminal to see why.",
        );
    }
    url.flatten()
}

/// Says what went wrong, in a window of its own: nothing else of this app is on screen.
fn alert(mtm: MainThreadMarker, title: &str, text: &str) {
    let Some(class) = AnyClass::get(c"NSAlert") else {
        return;
    };
    NSApplication::sharedApplication(mtm).activate();
    unsafe {
        let alert: Retained<AnyObject> = msg_send![class, new];
        let _: () = msg_send![&*alert, setMessageText: &*NSString::from_str(title)];
        let _: () = msg_send![&*alert, setInformativeText: &*NSString::from_str(text)];
        let _: isize = msg_send![&*alert, runModal];
    }
}

/// What a pasteboard holds of `kind` (`public.url`, `public.utf8-plain-text`), as text.
fn read(board: &AnyObject, kind: &str) -> Option<String> {
    let text: Option<Retained<NSString>> =
        unsafe { msg_send![board, stringForType: &*NSString::from_str(kind)] };
    text.map(|t| t.to_string())
}

/// Opens `to` in your browser, signed in.
fn open(mtm: MainThreadMarker, to: &str) {
    let Some(url) = reach(mtm, to) else { return };
    // Told not to open the browser, as `nit` itself is: said in the log instead.
    if nit_app::env::no_open() {
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "  Not opened: {url}");
    } else if let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

pub struct State {
    /// This process's stdin, whose end is the server's; none when macOS started it (`respond`).
    server: Option<Retained<NSFileHandle>>,
    /// What came on stdin after the last whole line.
    partial: RefCell<Vec<u8>>,
    center: Option<Retained<AnyObject>>,
    /// The menu bar icon, when it is shown.
    icon: Option<Retained<MenuBar>>,
    /// Started on its own, it has done what it was started for.
    answered: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Notices has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NitNotices"]
    #[ivars = State]
    pub struct Notices;

    impl Notices {
        /// A read from stdin finished: whole lines are handled, and the next read starts. An
        /// empty one is stdin's end: the server is gone, and so is this process.
        #[unsafe(method(serverSaid:))]
        fn server_said(&self, notification: &NSNotification) {
            let data = notification
                .userInfo()
                .and_then(|info| info.objectForKey(unsafe { NSFileHandleNotificationDataItem }))
                .and_then(|d| d.downcast::<NSData>().ok());
            let bytes = data.map_or_else(Vec::new, |d| d.to_vec());
            if bytes.is_empty() {
                self.leave();
                return;
            }
            let lines: Vec<String> = {
                let mut partial = self.ivars().partial.borrow_mut();
                partial.extend_from_slice(&bytes);
                let mut lines = Vec::new();
                while let Some(end) = partial.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = partial.drain(..=end).collect();
                    lines.push(String::from_utf8_lossy(&line).trim().to_owned());
                }
                lines
            };
            for line in lines {
                self.handle(&line);
            }
            if let Some(server) = &self.ivars().server {
                server.readInBackgroundAndNotify();
            }
        }

        /// A click on one of nit's notifications.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _center: &AnyObject, response: &AnyObject, done: &DynBlock<dyn Fn()>) {
            let id: Option<Retained<NSString>> = unsafe {
                let note: Retained<AnyObject> = msg_send![response, notification];
                let request: Retained<AnyObject> = msg_send![&*note, request];
                msg_send![&*request, identifier]
            };
            let action: Option<Retained<NSString>> = unsafe { msg_send![response, actionIdentifier] };
            let opened = action
                .is_some_and(|a| a.to_string() == "com.apple.UNNotificationDefaultActionIdentifier");
            self.ivars().answered.set(true);
            if opened {
                open(self.mtm(), &to_of(&id.map_or_default(|i| i.to_string())));
            }
            done.call(());
            self.end();
        }

        /// A link to a page of a repository (`nit://github.com/acme/shop/pull/7`): its review,
        /// opened in your browser. A page whose server stopped asks for nit (`nit://start`):
        /// started, and nothing opened.
        #[unsafe(method(application:openURLs:))]
        fn asked(&self, _app: &AnyObject, urls: &AnyObject) {
            self.ivars().answered.set(true);
            let count: usize = unsafe { msg_send![urls, count] };
            let links: Vec<ForgeLink> = (0..count)
                .filter_map(|i| {
                    let url: Retained<NSURL> = unsafe { msg_send![urls, objectAtIndex: i] };
                    ForgeLink::parse(&url.absoluteString()?.to_string())
                })
                .collect();
            if links.is_empty() {
                reach(self.mtm(), "/");
            }
            for link in links {
                open(self.mtm(), &link.address());
            }
            self.end();
        }

        /// Open in nit, from another app's Services menu or its shortcut (`desktop/services.rs`):
        /// the link in what you selected, or else the one you copied (an app built on Chromium
        /// sends a link's words, not where it goes). Answered at once, so the app you are in
        /// never waits for nit to start: the review opens after.
        #[unsafe(method(openInNit:userData:error:))]
        fn service(&self, sent: &AnyObject, _data: Option<&NSString>, _error: *mut *mut AnyObject) {
            self.ivars().answered.set(true);
            let copied: Option<Retained<AnyObject>> = AnyClass::get(c"NSPasteboard")
                .and_then(|class| unsafe { msg_send![class, generalPasteboard] });
            let found = [Some(sent), copied.as_deref()]
                .into_iter()
                .flatten()
                .flat_map(|board| [read(board, "public.url"), read(board, "public.utf8-plain-text")])
                .flatten()
                .find_map(|text| ForgeLink::find(&text))
                .map(|link| link.address());
            let to = NSString::from_str(found.as_deref().unwrap_or_default());
            let to: &AnyObject = &to;
            unsafe { self.performSelector_withObject_afterDelay(sel!(openFound:), Some(to), 0.0) };
        }

        /// What Open in nit found: its review, opened in your browser; nothing found is said.
        #[unsafe(method(openFound:))]
        fn open_found(&self, to: &NSString) {
            let to = to.to_string();
            if to.is_empty() {
                alert(
                    self.mtm(),
                    "No link to open in nit",
                    "Select a link to a pull request, or copy it, then choose Open in nit again.",
                );
            } else {
                open(self.mtm(), &to);
            }
            self.end();
        }

        /// Opened again while it runs (from Spotlight or the Dock): the Launchpad.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &AnyObject, _windows: Bool) -> Bool {
            open(self.mtm(), "/");
            Bool::NO
        }

        /// Started on its own for neither a notification nor a page: you opened it.
        #[unsafe(method(openedByHand:))]
        fn opened_by_hand(&self, _sender: Option<&AnyObject>) {
            if self.ivars().answered.replace(true) {
                return;
            }
            open(self.mtm(), "/");
            self.end();
        }

        /// One of nit's notifications arrives while this app is in front (rare: it has no
        /// window of its own): shown all the same.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn arriving(&self, _center: &AnyObject, _note: &AnyObject, done: &DynBlock<dyn Fn(usize)>) {
            // Banner, list and sound.
            done.call(((1 << 4) | (1 << 3) | (1 << 1),));
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }

    unsafe impl NSObjectProtocol for Notices {}
);

impl Notices {
    fn new(
        mtm: MainThreadMarker,
        server: Option<Retained<NSFileHandle>>,
        icon: Option<Retained<MenuBar>>,
    ) -> Retained<Self> {
        let center = center();
        let this = mtm.alloc::<Self>().set_ivars(State {
            server,
            partial: RefCell::new(Vec::new()),
            center,
            icon,
            answered: Cell::new(false),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        match &this.ivars().center {
            Some(center) => {
                unsafe {
                    let _: () = msg_send![&**center, setDelegate: &*this];
                }
                report(center);
            }
            None => tell("unavailable"),
        }
        if let Some(server) = &this.ivars().server {
            unsafe {
                NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &this,
                    sel!(serverSaid:),
                    Some(NSFileHandleReadCompletionNotification),
                    Some(server),
                );
            }
            server.readInBackgroundAndNotify();
        }
        this
    }

    /// Started on its own, it ends once it has answered.
    fn end(&self) {
        if self.ivars().server.is_none() {
            unsafe { self.performSelector_withObject_afterDelay(sel!(quit:), None, 1.0) };
        }
    }

    fn handle(&self, line: &str) {
        let Some(center) = &self.ivars().center else {
            return;
        };
        match said(line) {
            Some(Said::Notify {
                key,
                title,
                body,
                to,
            }) => post(center, &key, &title, &body, &to),
            Some(Said::Ask) => ask_then(center, |_| {}),
            None => {}
        }
    }

    /// The server is gone: the icon leaves the menu bar by name (an icon whose process just
    /// vanished is drawn as a blank for a moment), and this process ends.
    fn leave(&self) {
        if let Some(icon) = &self.ivars().icon {
            icon.leave();
        }
        NSApplication::sharedApplication(self.mtm()).terminate(None);
    }
}

/// The menu bar process: nit's icon when `icon`, and nit's notifications, until the server that
/// started it is gone.
pub fn run(icon: bool) -> ! {
    let Some(mtm) = MainThreadMarker::new() else {
        std::process::exit(1);
    };
    let app = NSApplication::sharedApplication(mtm);
    // In the menu bar only: no Dock icon, no menus of its own.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let icon = icon.then(|| MenuBar::new(mtm));
    let notices = Notices::new(mtm, Some(NSFileHandle::fileHandleWithStandardInput()), icon);
    unsafe {
        let _: () = msg_send![&*app, setDelegate: &*notices];
        let _: () = msg_send![&*app, setServicesProvider: &*notices];
    }
    app.run();
    std::process::exit(0)
}

/// nit's app, started on its own: it takes the click, the page's ask or your opening it, does what
/// that means, and ends (after half a minute at most).
pub fn respond() -> ! {
    let Some(mtm) = MainThreadMarker::new() else {
        std::process::exit(1);
    };
    // The folders and port of the nit this app was made from.
    if let Some((_, env)) = std::env::current_exe()
        .ok()
        .and_then(|exe| crate::desktop::mac::read_launch(&exe))
    {
        for (k, v) in env {
            std::env::set_var(k, v);
        }
    }
    // macOS starts an app with a short PATH, which nit's server would keep.
    std::env::set_var("PATH", crate::link::shell_path());
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let notices = Notices::new(mtm, None, None);
    unsafe {
        let _: () = msg_send![&*app, setDelegate: &*notices];
        // Before it runs: macOS started it for Open in nit, whose request comes in at once.
        let _: () = msg_send![&*app, setServicesProvider: &*notices];
        // A click, a page's ask and Open in nit come in as the app starts.
        notices.performSelector_withObject_afterDelay(sel!(openedByHand:), None, WAITS_FOR_CLICK);
        notices.performSelector_withObject_afterDelay(sel!(quit:), None, 30.0);
    }
    app.run();
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_says_what_to_show_one_json_line_at_a_time() {
        assert_eq!(
            said(
                r#"{"notify":{"key":"job:1","title":"Co-review finished","body":"3 findings","to":"/r/abc/"}}"#
            ),
            Some(Said::Notify {
                key: "job:1".into(),
                title: "Co-review finished".into(),
                body: "3 findings".into(),
                to: "/r/abc/".into()
            })
        );
        assert_eq!(said(r#"{"ask":true}"#), Some(Said::Ask));
        // What this nit doesn't know is left alone.
        assert_eq!(said(r#"{"badge":3}"#), None);
        assert_eq!(said("not json"), None);
    }

    #[test]
    fn a_click_goes_where_the_notification_said_and_never_off_nit() {
        let id = identifier("/r/abc/", "job:1");
        assert_eq!(to_of(&id), "/r/abc/");
        assert_eq!(to_of(&identifier("/", "update:1.7.0")), "/");
        // Another app's identifier, or a place that isn't a path of nit's: the Launchpad.
        assert_eq!(to_of("something-else"), "/");
        assert_eq!(to_of(&identifier("//evil.example", "k")), "/");
        assert_eq!(to_of(&identifier("https://evil.example", "k")), "/");
    }

    #[test]
    fn what_macos_says_about_nits_notifications() {
        assert_eq!(permission(0), "not-asked");
        assert_eq!(permission(1), "denied");
        assert_eq!(permission(2), "allowed");
        assert_eq!(permission(3), "allowed");
    }
}
