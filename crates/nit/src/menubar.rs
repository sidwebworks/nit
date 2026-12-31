//! nit in the menu bar, on a Mac: `nit menubar`, a process the server starts beside itself
//! (`daemon/menubar.rs`) and that ends when the server does. Its icon opens a panel under it:
//! a page the server serves (`/menubar`, `web/modules/launchpad/ui/MenuBar.tsx`) in a web view, so it is
//! drawn with the components and the theme of the rest of nit.
//!
//! A process of its own, because the Mac's windows want the main thread, which in the server is
//! tokio's, and so that nothing they do (no screen to draw on, in an SSH session) can stop the
//! server.
//!
//! The page is loaded when the icon starts and kept, so a click has nothing to wait for but the
//! page's word. The icon tells the page each time the panel opens and closes (`window.nitPanel`):
//! opening, the page reads the server again and then says how tall it is, and the panel shows at
//! that height with what is true now; while it is open the page keeps reading.
//!
//! The page talks back in two ways. A link it follows opens in your browser, signed in. A
//! message says how tall the page is, or asks for the panel to close or the server to stop.

// AppKit and WebKit are Objective-C: every call into them is one the compiler can't check.
#![expect(unsafe_code)]

pub mod notices;

pub use notices::{respond, run};

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSBackingStoreType, NSImage, NSPanel, NSPopUpMenuWindowLevel, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility, NSWorkspace,
};
use objc2_foundation::{
    ns_string, NSData, NSError, NSNotification, NSNumber, NSObjectNSDelayedPerforming, NSPoint,
    NSRect, NSSize, NSString, NSURLRequest, NSUserDefaults, NSURL,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKScriptMessage, WKScriptMessageHandler, WKUserContentController, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};

/// nit's mark for the menu bar, 18 points at two pixels a point: `docs/public/logo/menubar.svg`. A
/// template image, which the system draws in the menu bar's own colour.
const ICON: &[u8] = include_bytes!("menubar.png");
const WIDTH: f64 = 360.0;
/// The panel's height before the page has said its own, and the most it is given.
const HEIGHT: f64 = 420.0;
const TALLEST: f64 = 720.0;
/// The space between the panel and the menu bar above it, and the edges of its screen.
const GAP: f64 = 6.0;
/// How often the icon's place is looked at, in seconds.
const LOOKS: f64 = 5.0;
/// Where macOS keeps the icon's place: how far from the right of the menu bar, 0 the furthest
/// right an app's icon can be. With none kept it puts the icon left of every other, where a Mac
/// with a notch and enough icons hides it.
const PLACE: &str = "NSStatusItem Preferred Position Item-0";
/// The name the page posts its messages to: `webkit.messageHandlers.nit`.
const MESSAGES: &str = "nit";

/// A link that signs a browser (or the panel's web view) in, then lands on `to`.
fn link(to: &str) -> Option<String> {
    let to = to.to_owned();
    crate::link::ask_blocking::<crate::link::Linked>(&crate::link::Request::Link { to })
        .ok()
        .map(|l| l.url)
}

/// The icon's kept place, yours if you dragged it.
fn kept() -> Option<f64> {
    NSUserDefaults::standardUserDefaults()
        .objectForKey(&NSString::from_str(PLACE))?
        .downcast::<NSNumber>()
        .ok()
        .map(|n| n.as_f64())
}

fn keep(place: f64) {
    NSUserDefaults::standardUserDefaults().setDouble_forKey(place, &NSString::from_str(PLACE));
}

/// Whether the icon at `icon` is hidden: on this screen, but left of where `shown` starts, the
/// menu bar's part right of the notch. Off the screen altogether is where an app that tidies the
/// menu bar puts an icon you told it to hide.
fn hidden(icon: NSRect, screen: NSRect, shown: NSRect) -> bool {
    shown.size.width > 0.0 && icon.origin.x >= screen.origin.x && icon.origin.x < shown.origin.x
}

/// Where something the page navigates to goes.
#[derive(Debug, PartialEq, Eq)]
enum Goes {
    /// The panel's own page, and the sign-in that leads to it: loaded in the panel.
    Panel,
    /// A page of nit's, by its path: opened in your browser, signed in.
    Nit(String),
    /// Another site (a pull request on GitHub): opened in your browser.
    Elsewhere,
    /// Anything that isn't a web page: not followed.
    Nowhere,
}

/// `origin` is nit's address as the server says it (`this_nit::address`).
fn goes(origin: &str, url: &str) -> Goes {
    match url.strip_prefix(origin) {
        Some(path) if path == "/menubar" || path.starts_with("/auth/") => Goes::Panel,
        Some(path) if path.starts_with('/') => Goes::Nit(path.to_owned()),
        _ if url.starts_with("https://") || url.starts_with("http://") => Goes::Elsewhere,
        _ => Goes::Nowhere,
    }
}

struct State {
    /// Made again when it is moved (`stay_in_sight`).
    item: RefCell<Option<Retained<NSStatusItem>>>,
    panel: Retained<NSPanel>,
    /// The page: loaded with the icon, and again if it is ever lost.
    page: RefCell<Option<Retained<WKWebView>>>,
    /// nit's address, from the link the page was loaded with.
    origin: RefCell<String>,
    /// The page has said its height once: it is there to be told things.
    drawn: Cell<bool>,
    /// A click asked for the panel, which shows when the page next says its height.
    wanted: Cell<bool>,
    /// When the panel last closed. A click on the icon while the panel is open closes it by
    /// taking the keyboard from it, and must not then open it again.
    closed: Cell<Option<Instant>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and MenuBar has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NitMenuBar"]
    #[ivars = State]
    struct MenuBar;

    impl MenuBar {
        /// The icon was clicked.
        #[unsafe(method(clicked:))]
        fn clicked(&self, _sender: Option<&AnyObject>) {
            let s = self.ivars();
            if s.panel.isVisible() {
                self.close();
            } else if s.closed.get().is_none_or(|at| at.elapsed() > Duration::from_millis(200)) {
                self.open();
            }
        }

        #[unsafe(method(look:))]
        fn look(&self, _sender: Option<&AnyObject>) {
            self.stay_in_sight();
            self.look_later();
        }
    }

    unsafe impl NSObjectProtocol for MenuBar {}

    unsafe impl NSWindowDelegate for MenuBar {
        /// A click anywhere else, or another app coming forward.
        #[unsafe(method(windowDidResignKey:))]
        fn resigned_key(&self, _notification: &NSNotification) {
            self.close();
        }
    }

    unsafe impl WKNavigationDelegate for MenuBar {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _page: &WKWebView,
            action: &WKNavigationAction,
            decision: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request().URL() }
                .and_then(|u| u.absoluteString())
                .map_or_default(|u| u.to_string());
            let goes = goes(&self.ivars().origin.borrow(), &url);
            decision.call((if goes == Goes::Panel {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
            let open = match goes {
                Goes::Nit(path) => link(&path),
                Goes::Elsewhere => Some(url),
                Goes::Panel | Goes::Nowhere => return,
            };
            if let Some(url) = open.and_then(|u| NSURL::URLWithString(&NSString::from_str(&u))) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
            self.close();
        }

        /// The server didn't answer: the next click asks again.
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, _page: &WKWebView, _navigation: Option<&WKNavigation>, _error: &NSError) {
            self.unload();
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn page_died(&self, _page: &WKWebView) {
            self.close();
            self.unload();
            self.load();
        }
    }

    unsafe impl WKScriptMessageHandler for MenuBar {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn message(&self, _from: &WKUserContentController, message: &WKScriptMessage) {
            let body = unsafe { message.body() };
            if let Some(height) = body.downcast_ref::<NSNumber>() {
                self.drawn(height.as_f64());
            } else if let Some(word) = body.downcast_ref::<NSString>() {
                match word.to_string().as_str() {
                    "close" => self.close(),
                    // The server stops, and this process with it (`watch_server`).
                    "stop" => {
                        self.close();
                        let _ = crate::link::ask_blocking::<serde::de::IgnoredAny>(
                            &crate::link::Request::Stop,
                        );
                    }
                    _ => {}
                }
            }
        }
    }
);

impl MenuBar {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // A titled panel with its title bar hidden: the system's own corners and shadow, and it
        // can take the keyboard without bringing nit forward as an app.
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::FullSizeContentView
            | NSWindowStyleMask::NonactivatingPanel;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, HEIGHT));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            frame,
            style,
            NSBackingStoreType::Buffered,
            true,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setTitlebarAppearsTransparent(true);
        panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        panel.setMovable(false);
        panel.setHidesOnDeactivate(false);
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Transient,
        );

        let this = mtm.alloc::<Self>().set_ivars(State {
            item: RefCell::new(None),
            panel,
            page: RefCell::new(None),
            origin: RefCell::new(String::new()),
            drawn: Cell::new(false),
            wanted: Cell::new(false),
            closed: Cell::new(None),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };

        let s = this.ivars();
        s.panel.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        this.show_icon();
        this.look_later();
        this.load();
        this
    }

    /// Puts the icon in the menu bar, in its kept place.
    fn show_icon(&self) {
        if kept().is_none() {
            keep(0.0);
        }
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(self.mtm()) {
            let icon = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON));
            if let Some(icon) = &icon {
                icon.setSize(NSSize::new(18.0, 18.0));
                icon.setTemplate(true);
                icon.setAccessibilityDescription(Some(ns_string!("nit")));
            }
            button.setImage(icon.as_deref());
            unsafe {
                button.setTarget(Some(self));
                button.setAction(Some(sel!(clicked:)));
            }
        }
        *self.ivars().item.borrow_mut() = Some(item);
    }

    /// Takes the icon out. macOS forgets its place with it, so that is kept again.
    fn hide_icon(&self) {
        if let Some(item) = self.ivars().item.take() {
            let place = kept();
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
            if let Some(place) = place {
                keep(place);
            }
        }
    }

    fn look_later(&self) {
        unsafe { self.performSelector_withObject_afterDelay(sel!(look:), None, LOOKS) };
    }

    /// Other icons can push nit's under the notch: it is put furthest right then.
    fn stay_in_sight(&self) {
        let s = self.ivars();
        if s.panel.isVisible() || kept().is_none_or(|place| place <= 0.0) {
            return;
        }
        let Some(window) = self.button_window() else {
            return;
        };
        let Some(screen) = window.screen() else {
            return;
        };
        // macOS 12's; before it, no Mac had a notch.
        if !screen.respondsToSelector(sel!(auxiliaryTopRightArea)) {
            return;
        }
        if hidden(
            window.frame(),
            screen.frame(),
            screen.auxiliaryTopRightArea(),
        ) {
            self.hide_icon();
            keep(0.0);
            self.show_icon();
        }
    }

    fn button_window(&self) -> Option<Retained<NSWindow>> {
        let item = self.ivars().item.borrow();
        item.as_ref()?.button(self.mtm())?.window()
    }

    /// Takes the icon out of the menu bar, by name: an icon whose process just vanished is drawn
    /// as a blank for a moment.
    fn leave(&self) {
        self.ivars().panel.orderOut(None);
        self.hide_icon();
    }

    /// Asks for the panel. The page is told, reads the server again and says its height, and
    /// the panel shows then (`drawn`): never with what was true the last time it was open. A page
    /// that was lost is loaded again first, and one still loading says its height when it has.
    fn open(&self) {
        let s = self.ivars();
        s.wanted.set(true);
        if s.page.borrow().is_none() {
            self.load();
        } else if s.drawn.get() {
            self.say(true);
        }
    }

    /// Tells the page its panel is open, or closed: `window.nitPanel` in `MenuBar.tsx`.
    fn say(&self, open: bool) {
        if let Some(page) = self.ivars().page.borrow().as_deref() {
            let call = NSString::from_str(&format!("window.nitPanel?.({open})"));
            unsafe { page.evaluateJavaScript_completionHandler(&call, None) };
        }
    }

    fn show(&self) {
        let s = self.ivars();
        s.wanted.set(false);
        self.place();
        s.panel.makeKeyAndOrderFront(None);
        // The keys are the page's from the start: the arrows walk its rows, Esc closes it.
        if let Some(page) = s.page.borrow().as_deref() {
            s.panel.makeFirstResponder(Some(page));
        }
    }

    fn close(&self) {
        let s = self.ivars();
        s.wanted.set(false);
        if !s.panel.isVisible() {
            return;
        }
        s.panel.orderOut(None);
        s.closed.set(Some(Instant::now()));
        self.say(false);
    }

    /// The icon's place in the menu bar, and the part of its screen under the menu bar. With two
    /// displays the icon is in both menu bars, and the one that wasn't clicked can say it has no
    /// screen.
    fn icon(&self) -> Option<(NSRect, Option<NSRect>)> {
        let icon = self.button_window()?;
        Some((icon.frame(), icon.screen().map(|s| s.visibleFrame())))
    }

    /// Under the icon, centred on it, and kept on its screen.
    fn place(&self) {
        let s = self.ivars();
        let Some((icon, screen)) = self.icon() else {
            return;
        };
        let size = s.panel.frame().size;
        let mut x = icon.origin.x + (icon.size.width - size.width) / 2.0;
        if let Some(screen) = screen {
            let right = screen.origin.x + screen.size.width - GAP;
            x = x.min(right - size.width).max(screen.origin.x + GAP);
        }
        s.panel
            .setFrameOrigin(NSPoint::new(x.round(), icon.origin.y - size.height - GAP));
    }

    /// The page says it is `height` points tall: the panel takes that height (the page scrolls
    /// in a panel its screen can't fit), and shows if a click is waiting for it.
    fn drawn(&self, height: f64) {
        let s = self.ivars();
        let fits = match self.icon() {
            Some((_, Some(screen))) => TALLEST.min(screen.size.height - 4.0 * GAP),
            _ => TALLEST,
        };
        s.panel.setContentSize(NSSize::new(
            WIDTH,
            height.ceil().clamp(80.0, fits.max(80.0)),
        ));
        s.drawn.set(true);
        if s.wanted.get() {
            self.show();
        } else if s.panel.isVisible() {
            self.place();
        }
    }

    /// Loads the page, signed in by a link from the server. Nothing it keeps (the sign-in's
    /// cookie) is written to disk.
    fn load(&self) {
        let s = self.ivars();
        let mtm = self.mtm();
        let Some(link) = link("/menubar") else {
            return;
        };
        let Some(url) = NSURL::URLWithString(&NSString::from_str(&link)) else {
            return;
        };
        if let Some((origin, _)) = link.split_once("/auth/") {
            origin.clone_into(&mut s.origin.borrow_mut());
        }
        let page = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            config.userContentController().addScriptMessageHandler_name(
                ProtocolObject::from_ref(self),
                &NSString::from_str(MESSAGES),
            );
            let page =
                WKWebView::initWithFrame_configuration(mtm.alloc(), s.panel.frame(), &config);
            page.setNavigationDelegate(Some(ProtocolObject::from_ref(self)));
            page.loadRequest(&NSURLRequest::requestWithURL(&url));
            page
        };
        s.panel.setContentView(Some(&page));
        *s.page.borrow_mut() = Some(page);
    }

    fn unload(&self) {
        let s = self.ivars();
        if let Some(page) = s.page.borrow_mut().take() {
            unsafe {
                // The page's configuration holds this object, which holds the page.
                page.configuration()
                    .userContentController()
                    .removeScriptMessageHandlerForName(&NSString::from_str(MESSAGES));
                page.setNavigationDelegate(None);
            }
            s.panel.setContentView(None);
        }
        s.drawn.set(false);
        s.wanted.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_under_the_notch_is_hidden_and_one_another_app_hid_is_left_alone() {
        let rect = |x: f64, w: f64| NSRect::new(NSPoint::new(x, 0.0), NSSize::new(w, 33.0));
        let (screen, shown) = (rect(0.0, 1512.0), rect(848.0, 664.0));
        assert!(hidden(rect(721.0, 32.0), screen, shown));
        assert!(hidden(rect(827.0, 32.0), screen, shown));
        assert!(!hidden(rect(848.0, 32.0), screen, shown));
        assert!(!hidden(rect(1296.0, 32.0), screen, shown));
        assert!(!hidden(rect(-4000.0, 32.0), screen, shown));
        // No notch.
        assert!(!hidden(rect(721.0, 32.0), screen, rect(0.0, 0.0)));
    }

    #[test]
    fn only_the_panels_own_page_loads_in_the_panel() {
        let nit = crate::this_nit::address(crate::this_nit::DEFAULT_PORT);
        let goes = |path: &str| goes(&nit, &format!("{nit}{path}"));
        assert_eq!(goes("/menubar"), Goes::Panel);
        assert_eq!(goes("/auth/abc?to=/menubar"), Goes::Panel);
        // A review, the Launchpad and Settings open in your browser.
        assert_eq!(
            goes("/r/abc/?settings"),
            Goes::Nit("/r/abc/?settings".into())
        );
        assert_eq!(goes("/"), Goes::Nit("/".into()));
        // Not nit, whatever its name starts with.
        assert_eq!(goes(".example.com/menubar"), Goes::Elsewhere);
        let goes = |url: &str| super::goes(&nit, url);
        assert_eq!(goes("https://github.com/a/b/pull/1"), Goes::Elsewhere);
        assert_eq!(goes("file:///etc/passwd"), Goes::Nowhere);
        assert_eq!(goes("about:blank"), Goes::Nowhere);
    }
}
