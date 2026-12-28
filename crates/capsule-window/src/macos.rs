// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A borderless, non-activating `NSPanel` over the menu bar. Everything runs on
//! the main thread; other threads only reach it through the main queue.
//!
//! Fullscreen apps are recognized from window bounds, layers, and owners,
//! which need no permission, unlike window titles.

mod drag;
mod edge_light;
mod lock_screen;

use block2::RcBlock;
use capsule_core::{
    BuildIsland, Canvas, Display, FileDrag, Flow, Island, NextFrame, Notch, Placement,
    PointerEvent, Waker, WINDOW_HEIGHT, WINDOW_WIDTH,
};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy,
    NSApplicationDidChangeScreenParametersNotification, NSApplicationPresentationOptions,
    NSBackingStoreType, NSColor, NSDragOperation, NSDraggingContext, NSDraggingDestination,
    NSDraggingInfo, NSDraggingSession, NSDraggingSource, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSMainMenuWindowLevel, NSPanel, NSPasteboardTypeFileURL,
    NSRunningApplication, NSScreen, NSStatusWindowLevel, NSTrackingArea, NSTrackingAreaOptions,
    NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceDidWakeNotification,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
    CGDisplayIsAsleep, CGImage, CGImageAlphaInfo, CGMainDisplayID, CGShieldingWindowLevel,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{
    ns_string, NSArray, NSData, NSDictionary, NSKeyValueObservingOptions, NSNotification,
    NSNotificationCenter, NSNotificationName, NSNumber, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSOperationQueue, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer, NSUserDefaults,
};
use objc2_quartz_core::{kCAGravityTopLeft, CADisplayLink, CALayer, CATransaction};
use std::cell::RefCell;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSPanel allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSPanel, NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiveCapsulePanel"]
    struct Panel;

    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }

        // AppKit would otherwise push the window down below the menu bar.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

define_class!(
    // SAFETY: NSView allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiveCapsuleView"]
    struct View;

    impl View {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            with_host(|host| {
                // No click gets here while a drag session runs, so one that
                // never reported its end is over.
                host.drag_ended(false);
                host.button(true);
            });
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            with_host(Host::release_button);
        }

        // A drag that the island asked for starts here, where the event that
        // the session needs is at hand.
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            with_host(|host| {
                host.update();
                host.start_drag(self, event);
            });
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, _event: &NSEvent) {
            with_host(Host::update);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            with_host(Host::update);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            with_host(Host::update);
        }

        // Arrives synchronously from inside setFrame, so handle it later.
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            later(Host::reposition);
        }

        #[unsafe(method(displayFrame:))]
        fn display_frame(&self, _link: &CADisplayLink) {
            with_host(Host::frame);
        }
    }

    // SAFETY: NSObjectProtocol has no requirements of its own.
    unsafe impl NSObjectProtocol for View {}

    // SAFETY: the signatures are the protocol's.
    unsafe impl NSDraggingDestination for View {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drag_moved(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drag_moved(info)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            with_host(Host::files_left);
        }

        // A cancelled drag may end without ever having exited.
        #[unsafe(method(draggingEnded:))]
        fn dragging_ended(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) {
            with_host(Host::files_left);
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            ask_host(|host| host.drop_files(info)).unwrap_or(false)
        }
    }

    // SAFETY: the signatures are the protocol's.
    unsafe impl NSDraggingSource for View {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_mask(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            drag::OFFERED
        }

        // Command or Control would ask for a move or a link, which are not on
        // offer, and so refuse the drop.
        #[unsafe(method(ignoreModifierKeysForDraggingSession:))]
        fn ignore_modifiers(&self, _session: &NSDraggingSession) -> bool {
            true
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn session_ended(
            &self,
            _session: &NSDraggingSession,
            _point: NSPoint,
            operation: NSDragOperation,
        ) {
            let taken = operation != NSDragOperation::None;
            // Queued, in case this arrives while the host is busy.
            later(move |host| host.drag_ended(taken));
        }
    }
);

define_class!(
    // SAFETY: NSObject allows subclassing and this type has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LiveCapsulePresentationObserver"]
    struct Presentation;

    impl Presentation {
        // A borderless game can hide the menu bar without changing space or app.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn changed(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSString, AnyObject>>,
            _context: *mut c_void,
        ) {
            later(Host::space_changed);
        }
    }
);

/// Runs `f` unless the host is gone or already busy further up the stack.
fn with_host(f: impl FnOnce(&mut Host)) {
    ask_host(f);
}

/// Like [`with_host`], for callbacks that need an answer.
fn ask_host<T>(f: impl FnOnce(&mut Host) -> T) -> Option<T> {
    autoreleasepool(|_| {
        HOST.with(|cell| {
            let mut slot = cell.try_borrow_mut().ok()?;
            slot.as_mut().map(f)
        })
    })
}

fn drag_moved(info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
    ask_host(|host| host.drag_moved(info)).unwrap_or(NSDragOperation::None)
}

/// Queues `f` on the main thread. Callable from any thread.
fn later(f: impl Fn(&mut Host) + Send + 'static) {
    let block = RcBlock::new(move || with_host(&f));
    // SAFETY: the block only captures `f`, which is Send.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
}

fn waker() -> Waker {
    let pending = Arc::new(AtomicBool::new(false));
    Arc::new(move || {
        if !pending.swap(true, Ordering::AcqRel) {
            let pending = pending.clone();
            let block = RcBlock::new(move || {
                // Cleared even if the host is busy, or no later wake would arrive.
                pending.store(false, Ordering::Release);
                with_host(Host::wake);
            });
            // SAFETY: the block only captures an Arc<AtomicBool>, which is Send.
            unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
        }
    })
}

pub fn run(build: BuildIsland) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the window must run on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    // Entering the loop as an accessory takes focus from the frontmost app, so
    // start as a background process and become an accessory once it runs.
    app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    app.finishLaunching();

    let island = build(waker());
    let mut host = Host::new(mtm, island)?;
    host.read_placement();
    host.reposition();
    host.panel.orderFrontRegardless();
    let monitors = monitor_pointer();
    let observers = observe_displays();
    let presentation = observe_presentation(mtm);
    HOST.with(|cell| *cell.borrow_mut() = Some(host));
    later(|host| {
        NSApplication::sharedApplication(host.mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    });
    with_host(Host::update);

    app.run();

    for monitor in monitors {
        // SAFETY: each object came from an addMonitor call and is removed once.
        unsafe { NSEvent::removeMonitor(&monitor) };
    }
    for (center, observer) in observers {
        // SAFETY: the object is the observer token this center returned.
        unsafe { center.removeObserver((*observer).as_ref()) };
    }
    // SAFETY: the observer was registered on this object for this key path.
    unsafe {
        app.removeObserver_forKeyPath(&presentation, ns_string!(PRESENTATION_KEY));
    }
    let host = HOST.with(|cell| cell.borrow_mut().take());
    if let Some(mut host) = host {
        host.leave_lock_screen();
        host.lock_screen = LockScreen::default();
        host.pace(Pace::Idle);
        host.cancel_recheck();
        if let Some(link) = host.link.take() {
            link.invalidate();
        }
        host.panel.orderOut(None);
    }
    Ok(())
}

/// Mouse-moved monitors need no Accessibility permission, unlike key monitors.
fn monitor_pointer() -> Vec<Retained<AnyObject>> {
    let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDragged;
    let global = RcBlock::new(|_: NonNull<NSEvent>| with_host(Host::update));
    let local = RcBlock::new(|event: NonNull<NSEvent>| {
        with_host(Host::update);
        event.as_ptr()
    });
    let global = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global);
    // SAFETY: the block returns the event it was given, which is valid.
    let local = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) };
    global.into_iter().chain(local).collect()
}

type Observer = (
    Retained<NSNotificationCenter>,
    Retained<objc2::runtime::ProtocolObject<dyn NSObjectProtocol>>,
);

fn observe_displays() -> Vec<Observer> {
    let observe =
        |center: Retained<NSNotificationCenter>, name: &NSNotificationName, f: fn(&mut Host)| {
            let block = RcBlock::new(move |_: NonNull<NSNotification>| later(f));
            // SAFETY: the block captures only a function pointer, so it may run
            // on any thread.
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
            };
            (center, token)
        };
    let moved: fn(&mut Host) = |host| {
        host.reposition();
        host.space_changed();
        // In case a lock or unlock went unheard during a sleep.
        if host.lock_screen.watching.is_some() {
            host.lock_changed();
        }
    };
    // SAFETY: AppKit's notification name constants are always initialized.
    let (screens, woke, space, activated) = unsafe {
        (
            NSApplicationDidChangeScreenParametersNotification,
            NSWorkspaceDidWakeNotification,
            NSWorkspaceActiveSpaceDidChangeNotification,
            NSWorkspaceDidActivateApplicationNotification,
        )
    };
    let workspace = || NSWorkspace::sharedWorkspace().notificationCenter();
    vec![
        observe(NSNotificationCenter::defaultCenter(), screens, moved),
        observe(workspace(), woke, moved),
        observe(workspace(), space, Host::space_changed),
        observe(workspace(), activated, Host::space_changed),
    ]
}

const PRESENTATION_KEY: &str = "currentSystemPresentationOptions";

fn observe_presentation(mtm: MainThreadMarker) -> Retained<Presentation> {
    // SAFETY: plain NSObject initializer on a fresh allocation.
    let observer: Retained<Presentation> = unsafe { msg_send![Presentation::alloc(mtm), init] };
    // SAFETY: the observer implements the callback and is removed before it is
    // released.
    unsafe {
        NSApplication::sharedApplication(mtm).addObserver_forKeyPath_options_context(
            &observer,
            ns_string!(PRESENTATION_KEY),
            NSKeyValueObservingOptions::empty(),
            std::ptr::null_mut(),
        );
    }
    observer
}

/// What is currently scheduled to produce the next frame.
enum Pace {
    Idle,
    /// The display link, on macOS 14 and later.
    Link,
    /// A repeating timer at the refresh rate, before macOS 14.
    Ticking(Retained<NSTimer>),
    Once(Instant, Retained<NSTimer>),
}

/// The drag that the island asked for.
enum Outgoing {
    None,
    /// Waits for a mouse event to start the session from.
    Taken(Vec<PathBuf>),
    Running,
}

/// Seconds between looks at the pointer on the lock screen, where no mouse
/// events arrive from elsewhere.
const LOCK_TICK: f64 = 1.0 / 30.0;
/// Ticks between asking whether the screen is still locked.
const LOCK_CHECK: u32 = 6;
/// The system reports a lock or unlock a moment after announcing it.
const LOCK_SETTLE: Duration = Duration::from_secs(3);

/// What it takes to be on the lock screen, all idle unless asked for.
#[derive(Default)]
struct LockScreen {
    watching: Option<lock_screen::Watching>,
    /// The window is in the space above the lock screen.
    shown: bool,
    timer: Option<Retained<NSTimer>>,
    settled: Option<Instant>,
    ticks: u32,
}

impl Drop for LockScreen {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }
}

struct Host {
    mtm: MainThreadMarker,
    island: Box<dyn Island>,
    panel: Retained<Panel>,
    layer: Retained<CALayer>,
    link: Option<Retained<CADisplayLink>>,
    pace: Pace,
    surface: Surface,
    scale: f64,
    /// Whether the island was last told the pointer is over it.
    inside: bool,
    pressed: bool,
    /// Another app's files are over the island, and it was told so.
    hovering: bool,
    /// The files of the drag over the window, by its sequence number, so that
    /// the pasteboard is read once for each drag.
    offered: Option<(isize, Vec<PathBuf>)>,
    outgoing: Outgoing,
    last_move: (f32, f32),
    exiting: bool,
    grows_from_housing: bool,
    placement: Placement,
    /// The placement names a display the window has not moved to yet.
    stale: bool,
    /// The frame of the screen the window is on, in AppKit coordinates.
    screen_frame: NSRect,
    ground: Ground,
    /// What the island was last told by `set_covered`.
    covered: bool,
    recheck: Option<Retained<NSTimer>>,
    lock_screen: LockScreen,
    /// Made when it is first needed.
    edge_light: Option<edge_light::EdgeLight>,
}

impl Host {
    fn new(mtm: MainThreadMarker, island: Box<dyn Island>) -> Result<Self, String> {
        let size = NSSize::new(WINDOW_WIDTH.into(), WINDOW_HEIGHT.into());
        let bounds = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: the designated NSPanel initializer, on a fresh allocation.
        let panel: Retained<Panel> = unsafe {
            msg_send![
                Panel::alloc(mtm),
                initWithContentRect: bounds,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        // SAFETY: the window is owned by `Retained`, so closing must not release it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setAcceptsMouseMovedEvents(true);
        panel.setIgnoresMouseEvents(true);

        // SAFETY: plain NSView initializer on a fresh allocation.
        let view: Retained<View> = unsafe { msg_send![View::alloc(mtm), initWithFrame: bounds] };
        let layer = CALayer::new();
        // Frames leave out empty rows at the bottom, so pin them to the top.
        // SAFETY: a system gravity constant.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        // Setting the layer before wantsLayer makes the view host it.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owner is the view, which implements the tracking methods.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                mtm.alloc(),
                bounds,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        // SAFETY: AppKit's pasteboard type constant is always initialized.
        let file_url = unsafe { NSPasteboardTypeFileURL };
        view.registerForDraggedTypes(&NSArray::from_slice(&[file_url]));
        panel.setContentView(Some(&view));

        let link = view
            .respondsToSelector(sel!(displayLinkWithTarget:selector:))
            .then(|| {
                // SAFETY: the view implements `displayFrame:` taking the link.
                let link =
                    unsafe { view.displayLinkWithTarget_selector(&view, sel!(displayFrame:)) };
                link.setPaused(true);
                // SAFETY: the current run loop and a system mode constant.
                unsafe {
                    link.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSRunLoopCommonModes)
                };
                link
            });

        Ok(Self {
            mtm,
            island,
            panel,
            layer,
            link,
            pace: Pace::Idle,
            surface: Surface::new()?,
            scale: 0.0,
            inside: false,
            pressed: false,
            hovering: false,
            offered: None,
            outgoing: Outgoing::None,
            last_move: (f32::NAN, f32::NAN),
            exiting: false,
            grows_from_housing: product_name().is_some_and(|name| grows_from_housing(&name)),
            placement: Placement::default(),
            stale: false,
            screen_frame: NSRect::ZERO,
            ground: Ground::default(),
            covered: false,
            recheck: None,
            lock_screen: LockScreen::default(),
            edge_light: None,
        })
    }

    /// Centers the window at the top of the chosen display.
    fn reposition(&mut self) {
        let screens = NSScreen::screens(self.mtm);
        // The first screen is the one with the menu bar.
        let Some(primary) = screens.firstObject() else {
            return;
        };
        let chosen = if self.holding() {
            self.panel.screen()
        } else {
            self.stale = false;
            match self.placement.display {
                Display::Main => None,
                Display::Pointer => screen_at(&screens, NSEvent::mouseLocation()),
            }
        };
        let screen = chosen.unwrap_or_else(|| primary.clone());
        let frame = screen.frame();
        // On a Mac that has a housing but whose island does not grow out of it,
        // the pill floats right below it.
        let housing = notch(&screen);
        let (notch, inset) = match housing {
            Some(notch) if self.grows_from_housing => (Some(notch), 0.0),
            Some(notch) => (None, f64::from(notch.height)),
            None => (None, 0.0),
        };
        self.island.set_notch(notch, Instant::now());
        let width = f64::from(WINDOW_WIDTH);
        let height = f64::from(WINDOW_HEIGHT);
        let origin = NSPoint::new(
            (frame.origin.x + (frame.size.width - width) / 2.0).round(),
            frame.origin.y + frame.size.height - inset - height,
        );
        self.panel
            .setFrame_display(NSRect::new(origin, NSSize::new(width, height)), false);
        let scale = screen.backingScaleFactor();
        if scale != self.scale {
            self.scale = scale;
            self.layer.setContentsScale(scale);
        }
        // The timer keeps the old screen's refresh rate; the display link
        // follows the window by itself.
        if matches!(self.pace, Pace::Ticking(_)) {
            self.pace(Pace::Idle);
        }
        self.screen_frame = frame;
        self.ground = Ground {
            frame: flipped(frame, primary.frame().size.height),
            housing: housing.map_or(0.0, |notch| notch.height.into()),
            menu_bar_expected: menu_bar_expected(screen == primary),
        };
        self.check_cover();
        self.frame();
    }

    /// Whether a press or a file drag keeps the window on its display.
    fn holding(&self) -> bool {
        self.pressed || self.hovering || !matches!(self.outgoing, Outgoing::None)
    }

    /// Moves to the display the placement asks for, if that is another one.
    fn follow(&mut self) {
        if self.holding() {
            return;
        }
        // This runs on every mouse movement, so ask AppKit for the screens only
        // after the pointer has left the current one.
        let crossed = self.placement.display == Display::Pointer && !self.inside && {
            let mouse = NSEvent::mouseLocation();
            !on_screen(self.screen_frame, mouse)
                && screen_at(&NSScreen::screens(self.mtm), mouse).is_some()
        };
        if self.stale || crossed {
            self.reposition();
        }
    }

    fn read_placement(&mut self) {
        let placement = self.island.placement();
        let old = std::mem::replace(&mut self.placement, placement);
        self.stale |= old.display != placement.display;
        if old.watch_fullscreen != placement.watch_fullscreen {
            self.check_cover();
        }
        if old.above_lock_screen != placement.above_lock_screen {
            self.lock_screen.watching =
                placement.above_lock_screen.then(lock_screen::Watching::new);
            // Later, so that the window is on screen first.
            later(Host::lock_changed);
        }
        if old.edge_light != placement.edge_light {
            self.light_edges(placement.edge_light);
        }
    }

    /// Lights the edges of the screen that the island is on.
    fn light_edges(&mut self, on: bool) {
        if !on {
            if let Some(light) = &mut self.edge_light {
                light.dim();
            }
            return;
        }
        let screens = NSScreen::screens(self.mtm);
        let ours = screens.iter().find(|s| s.frame() == self.screen_frame);
        if let Some(screen) = ours.or_else(|| screens.firstObject()) {
            self.edge_light
                .get_or_insert_with(|| edge_light::EdgeLight::new(self.mtm))
                .light(&screen);
        }
    }

    fn edge_light_faded(&mut self) {
        if let Some(light) = &mut self.edge_light {
            light.faded();
        }
    }

    /// Follows the lock screen for a while, or for as long as it is up.
    fn lock_changed(&mut self) {
        self.lock_screen.settled = Some(Instant::now() + LOCK_SETTLE);
        if self.lock_screen.timer.is_none() {
            let block = RcBlock::new(|_: NonNull<NSTimer>| with_host(Host::lock_tick));
            // SAFETY: the block captures nothing, and the timer runs on this
            // thread.
            self.lock_screen.timer = Some(unsafe {
                let timer = NSTimer::timerWithTimeInterval_repeats_block(LOCK_TICK, true, &block);
                NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                timer
            });
        }
        self.sync_lock_screen();
    }

    fn lock_tick(&mut self) {
        self.lock_screen.ticks = self.lock_screen.ticks.wrapping_add(1);
        if self.lock_screen.ticks.is_multiple_of(LOCK_CHECK) {
            self.sync_lock_screen();
        }
        if self.lock_screen.shown {
            if !CGDisplayIsAsleep(CGMainDisplayID()) {
                self.update();
            }
        } else if self
            .lock_screen
            .settled
            .is_none_or(|at| Instant::now() >= at)
        {
            if let Some(timer) = self.lock_screen.timer.take() {
                timer.invalidate();
            }
        }
    }

    /// Above the lock screen exactly while asked to be and really locked.
    fn sync_lock_screen(&mut self) {
        let wanted = self.placement.above_lock_screen && lock_screen::screen_locked();
        if !wanted {
            self.leave_lock_screen();
            return;
        }
        if self.lock_screen.shown {
            return;
        }
        let Some(space) = lock_screen::Space::get() else {
            return;
        };
        self.panel.setLevel(CGShieldingWindowLevel() as isize + 1);
        space.add(self.panel.windowNumber());
        self.panel.orderFrontRegardless();
        self.lock_screen.shown = true;
        // The display link may rest behind the lock screen.
        self.pace(Pace::Idle);
        self.check_cover();
        self.frame();
    }

    fn leave_lock_screen(&mut self) {
        if !self.lock_screen.shown {
            return;
        }
        self.lock_screen.shown = false;
        if let Some(space) = lock_screen::Space::get() {
            space.remove(self.panel.windowNumber());
        }
        self.panel.setLevel(NSStatusWindowLevel);
        // Ordering it in again puts it back into the ordinary spaces.
        self.panel.orderOut(None);
        self.panel.orderFrontRegardless();
        self.pace(Pace::Idle);
        self.check_cover();
        self.update();
    }

    /// Looks again now, and once more when a space transition has finished.
    fn space_changed(&mut self) {
        self.cancel_recheck();
        if !self.placement.watch_fullscreen {
            return;
        }
        let block = RcBlock::new(|_: NonNull<NSTimer>| {
            with_host(|host| {
                host.recheck = None;
                host.check_cover();
                host.update();
            });
        });
        // SAFETY: the block captures nothing, and the timer runs on this thread.
        self.recheck = Some(unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(SETTLE, false, &block);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        });
        self.check_cover();
        self.update();
    }

    fn cancel_recheck(&mut self) {
        if let Some(timer) = self.recheck.take() {
            timer.invalidate();
        }
    }

    /// Tells the island if it became covered or uncovered.
    fn check_cover(&mut self) {
        // Nothing to compare with before the first placement.
        if self.screen_frame.size.width <= 0.0 {
            return;
        }
        // On the lock screen nothing is in the way.
        let covered = self.placement.watch_fullscreen
            && !self.lock_screen.shown
            && is_covered(&windows(), &self.ground, &apps(self.mtm));
        if covered != self.covered {
            self.covered = covered;
            self.island.set_covered(covered, Instant::now());
        }
    }

    fn wake(&mut self) {
        if self.island.wake(Instant::now()) == Flow::Exit {
            self.exit();
            return;
        }
        self.read_placement();
        self.update();
    }

    fn exit(&mut self) {
        self.exiting = true;
        self.pace(Pace::Idle);
        let app = NSApplication::sharedApplication(self.mtm);
        // With a dialog open, `stop` would end the dialog's loop instead.
        if app.modalWindow().is_some() {
            app.abortModal();
            later(Host::exit);
            return;
        }
        app.stop(None);
        // `stop` takes effect only after an event, so post an empty one.
        let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        );
        if let Some(event) = event {
            app.postEvent_atStart(&event, true);
        }
    }

    /// Draws one frame and schedules whatever follows it.
    fn frame(&mut self) {
        if self.exiting {
            return;
        }
        self.surface
            .draw(self.island.as_mut(), self.scale, &self.layer);
        self.update();
    }

    /// Re-reads what the island wants after anything that may have changed it.
    fn update(&mut self) {
        if self.exiting {
            return;
        }
        self.sync_pointer();
        self.follow();
        let now = Instant::now();
        let next = self.island.next_frame(now);
        match next {
            NextFrame::Idle => self.pace(Pace::Idle),
            NextFrame::Now => self.animate(),
            NextFrame::At(at) => {
                if !matches!(self.pace, Pace::Once(current, _) if current == at) {
                    let delay = at.saturating_duration_since(now).as_secs_f64();
                    let timer = timer(delay, false);
                    self.pace(Pace::Once(at, timer));
                }
            }
        }
    }

    fn animate(&mut self) {
        let link = self.link.as_ref().filter(|_| !self.lock_screen.shown);
        match (&self.pace, link) {
            (Pace::Link | Pace::Ticking(_), _) => {}
            (_, Some(link)) => {
                link.setPaused(false);
                self.pace = Pace::Link;
            }
            (_, None) => {
                let timer = timer(1.0 / self.refresh_rate(), true);
                self.pace(Pace::Ticking(timer));
            }
        }
    }

    fn refresh_rate(&self) -> f64 {
        match self.panel.screen() {
            Some(screen) if screen.respondsToSelector(sel!(maximumFramesPerSecond)) => {
                screen.maximumFramesPerSecond().max(60) as f64
            }
            _ => 60.0,
        }
    }

    /// Replaces the schedule, cancelling the old one.
    fn pace(&mut self, pace: Pace) {
        match std::mem::replace(&mut self.pace, pace) {
            Pace::Link => {
                if let Some(link) = &self.link {
                    link.setPaused(true);
                }
            }
            Pace::Ticking(timer) | Pace::Once(_, timer) => timer.invalidate(),
            Pace::Idle => {}
        }
    }

    /// Makes the window click-through or not, and tells the island about movement.
    fn sync_pointer(&mut self) {
        // The buttons are the only sign here of another app's drag.
        let held = NSEvent::pressedMouseButtons() & 1 != 0;
        self.track(drag::held_elsewhere(held, self.pressed));
    }

    fn track(&mut self, held_elsewhere: bool) {
        let (x, y) = self.pointer_position();
        let over = self.over_region(x, y);
        // Accepting events as soon as another app's drag reaches the region is
        // what lets it be dropped here.
        let wanted = over || self.pressed;
        if self.panel.ignoresMouseEvents() == wanted {
            self.panel.setIgnoresMouseEvents(!wanted);
        }
        if self.hovering {
            if over {
                return;
            }
            // A window that has turned click-through may hear of no exit.
            self.hovering = false;
            self.island.files(FileDrag::Left, Instant::now());
        }
        if wanted {
            if !held_elsewhere && (!self.inside || self.last_move != (x, y)) {
                self.inside = true;
                self.last_move = (x, y);
                self.island
                    .pointer(PointerEvent::Moved { x, y }, Instant::now());
                self.ask_for_drag();
            }
        } else if self.inside {
            self.inside = false;
            self.island.pointer(PointerEvent::Left, Instant::now());
        }
    }

    /// Ends the press if the island wants to drag files away with it.
    fn ask_for_drag(&mut self) {
        if !self.pressed {
            return;
        }
        if let Some(files) = self.island.take_drag() {
            self.pressed = false;
            self.outgoing = Outgoing::Taken(files);
        }
    }

    fn start_drag(&mut self, view: &View, event: &NSEvent) {
        let files = match std::mem::replace(&mut self.outgoing, Outgoing::Running) {
            Outgoing::Taken(files) => files,
            other => {
                self.outgoing = other;
                return;
            }
        };
        // A session begun after the release would wait for another click.
        let held = NSEvent::pressedMouseButtons() & 1 != 0;
        if !held || !drag::begin(view, ProtocolObject::from_ref(view), event, &files) {
            self.drag_ended(false);
        }
    }

    /// Reports the end of the island's own drag, once.
    fn drag_ended(&mut self, taken: bool) {
        if matches!(self.outgoing, Outgoing::None) {
            return;
        }
        self.outgoing = Outgoing::None;
        self.island.files(FileDrag::Ended { taken }, Instant::now());
        self.update();
    }

    fn release_button(&mut self) {
        // Released before there was an event to start the drag from.
        if matches!(self.outgoing, Outgoing::Taken(_)) {
            self.drag_ended(false);
        }
        self.button(false);
    }

    /// Answers another app's drag, and tells the island where its files are.
    fn drag_moved(&mut self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let (x, y) = self.pointer_position();
        if self.exiting || !self.offer(info, x, y).accepted() {
            self.files_left();
            return NSDragOperation::None;
        }
        // AppKit repeats updates while the pointer rests.
        if !self.hovering || self.last_move != (x, y) {
            self.hovering = true;
            self.last_move = (x, y);
            self.island.files(FileDrag::Over { x, y }, Instant::now());
            self.update();
        }
        drag::OFFERED
    }

    fn drop_files(&mut self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
        let (x, y) = self.pointer_position();
        let accepted = !self.exiting && self.offer(info, x, y).accepted();
        // Some may have gone while they hovered.
        let files = match self.offered.take() {
            Some((_, files)) if accepted => drag::local_files(files, Path::exists),
            _ => Vec::new(),
        };
        if files.is_empty() {
            self.files_left();
            return false;
        }
        self.hovering = false;
        self.island
            .files(FileDrag::Dropped { x, y, files }, Instant::now());
        self.update();
        true
    }

    fn offer(&mut self, info: &ProtocolObject<dyn NSDraggingInfo>, x: f32, y: f32) -> drag::Offer {
        // Only a drag from this app has a source object here.
        let own = info.draggingSource().is_some();
        let sequence = info.draggingSequenceNumber();
        if !own && !matches!(self.offered, Some((read, _)) if read == sequence) {
            self.offered = Some((sequence, drag::read_files(&info.draggingPasteboard())));
        }
        drag::Offer {
            own,
            copy_allowed: info.draggingSourceOperationMask().contains(drag::OFFERED),
            over_region: self.over_region(x, y),
            has_files: matches!(&self.offered, Some((_, files)) if !files.is_empty()),
        }
    }

    /// Tells the island that the files it was shown are gone.
    fn files_left(&mut self) {
        if self.hovering {
            self.hovering = false;
            self.island.files(FileDrag::Left, Instant::now());
            self.update();
        }
    }

    fn over_region(&self, x: f32, y: f32) -> bool {
        let region = self.island.hit_region();
        region.width > 0.0 && region.height > 0.0 && region.contains(x, y)
    }

    fn pointer_position(&self) -> (f32, f32) {
        let mouse = NSEvent::mouseLocation();
        let frame = self.panel.frame();
        (
            (mouse.x - frame.origin.x) as f32,
            (frame.origin.y + frame.size.height - mouse.y) as f32,
        )
    }

    fn button(&mut self, down: bool) {
        if self.exiting || self.pressed == down {
            return;
        }
        let (x, y) = self.pointer_position();
        // A click can arrive before any movement was seen. The button that is
        // down then is the island's own.
        self.track(false);
        self.pressed = down;
        let event = if down {
            PointerEvent::Down { x, y }
        } else {
            PointerEvent::Up { x, y }
        };
        self.island.pointer(event, Instant::now());
        self.update();
    }
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IORegistryEntryFromPath(port: u32, path: *const c_char) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: *const NSString,
        allocator: *const c_void,
        options: u32,
    ) -> *mut AnyObject;
    fn IOObjectRelease(object: u32) -> i32;
}

/// The Macs whose island hides behind the camera housing and grows out of it.
fn grows_from_housing(product: &[u8]) -> bool {
    [b"MacBook Air", b"MacBook Pro"]
        .iter()
        .any(|name| product.starts_with(*name))
}

/// Every Mac with a camera housing has Apple silicon, and those carry a
/// product name such as "MacBook Air (13-inch, M3, 2024)".
fn product_name() -> Option<Vec<u8>> {
    let key = NSString::from_str("product-name");
    // SAFETY: a valid path and key. The property is null or an owned object,
    // which `Retained` takes over, and the entry is released once.
    let name = unsafe {
        let entry = IORegistryEntryFromPath(0, c"IODeviceTree:/product".as_ptr());
        if entry == 0 {
            return None;
        }
        let name = IORegistryEntryCreateCFProperty(entry, &*key, std::ptr::null(), 0);
        IOObjectRelease(entry);
        Retained::from_raw(name)
    };
    name.and_then(|name| name.downcast::<NSData>().ok())
        .map(|name| name.to_vec())
}

/// The camera housing, which only macOS 12 and later can describe.
fn notch(screen: &NSScreen) -> Option<Notch> {
    if !screen.respondsToSelector(sel!(auxiliaryTopLeftArea)) {
        return None;
    }
    let height = screen.safeAreaInsets().top;
    let sides =
        screen.auxiliaryTopLeftArea().size.width + screen.auxiliaryTopRightArea().size.width;
    let width = screen.frame().size.width - sides;
    (height > 0.0 && sides > 0.0 && width > 0.0).then_some(Notch {
        width: width as f32,
        height: height as f32,
    })
}

/// Whether a point is on a screen. The pointer's `y` reaches the frame's upper
/// edge but never its lower one.
fn on_screen(frame: NSRect, point: NSPoint) -> bool {
    point.x >= frame.origin.x
        && point.x < frame.origin.x + frame.size.width
        && point.y > frame.origin.y
        && point.y <= frame.origin.y + frame.size.height
}

fn screen_at(screens: &NSArray<NSScreen>, point: NSPoint) -> Option<Retained<NSScreen>> {
    screens.iter().find(|s| on_screen(s.frame(), point))
}

/// AppKit's `y` grows upwards from the primary screen's bottom edge, the window
/// list's downwards from its top edge.
fn flipped(frame: NSRect, primary_height: f64) -> NSRect {
    let y = primary_height - frame.origin.y - frame.size.height;
    NSRect::new(NSPoint::new(frame.origin.x, y), frame.size)
}

/// Seconds a space transition takes, with some to spare.
const SETTLE: f64 = 1.2;

/// One entry of the window list, front to back.
#[derive(Debug, Clone, Copy)]
struct Listed {
    pid: i32,
    layer: isize,
    alpha: f64,
    /// Top-left origin, as the window list reports it.
    bounds: NSRect,
}

/// The screen the island is on.
#[derive(Debug, Clone, Copy, Default)]
struct Ground {
    /// In the window list's coordinates.
    frame: NSRect,
    /// Height of the camera housing, or zero.
    housing: f64,
    /// Whether an ordinary space on this screen shows a menu bar, so that a
    /// missing one means something took its place.
    menu_bar_expected: bool,
}

/// Which processes matter when reading the window list.
#[derive(Debug, Clone, Copy)]
struct Apps {
    own: i32,
    dock: Option<i32>,
    front: Option<i32>,
    /// The system's presentation options say the front app is fullscreen or
    /// has hidden the menu bar.
    immersed: bool,
}

/// Whether another app's fullscreen window or space covers the screen.
fn is_covered(windows: &[Listed], ground: &Ground, apps: &Apps) -> bool {
    const SLACK: f64 = 0.5;
    let screen = ground.frame;
    let (left, top) = (screen.origin.x, screen.origin.y);
    let right = left + screen.size.width;
    let bottom = top + screen.size.height;

    let menu_bar = windows.iter().find(|w| {
        w.layer == NSMainMenuWindowLevel
            && w.alpha > 0.0
            && (w.bounds.origin.x - left).abs() <= SLACK
            && (w.bounds.origin.y - top).abs() <= SLACK
            && (w.bounds.size.width - screen.size.width).abs() <= SLACK
            && w.bounds.size.height < 100.0
    });

    windows.iter().any(|w| {
        // Negative layers are the wallpaper and the desktop. The Dock keeps
        // transparent windows as large as the screen above everything.
        if w.layer < 0 || w.alpha <= 0.0 || w.pid == apps.own || Some(w.pid) == apps.dock {
            return false;
        }
        let (x, y) = (w.bounds.origin.x, w.bounds.origin.y);
        let (far_x, far_y) = (x + w.bounds.size.width, y + w.bounds.size.height);
        let wide = x <= left + SLACK && far_x >= right - SLACK;
        let tall = far_y >= bottom - SLACK;
        // Native fullscreen windows may start below the camera housing.
        let reaches = |inset: f64| y <= top + inset + SLACK;
        let front = apps.front == Some(w.pid);

        // Overlay tools keep clear windows as large as the screen on high
        // layers, but unlike games they are never the front app.
        if w.layer > 0 {
            return front && wide && tall && reaches(ground.housing);
        }
        if !tall {
            return false;
        }
        // Nothing but a fullscreen window draws beside the camera housing.
        let beside_housing = ground.housing > 0.0 && reaches(0.0);
        if wide
            && menu_bar.is_none()
            && (beside_housing || ground.menu_bar_expected && reaches(ground.housing))
        {
            return true;
        }
        if !(front && apps.immersed) {
            return false;
        }
        match menu_bar {
            // Some keep the menu bar in fullscreen, so the window starts under it.
            Some(bar) => wide && reaches(bar.bounds.size.height.max(ground.housing)),
            // Each half of a Split View is narrower than the screen.
            None => x < right - SLACK && far_x > left + SLACK && reaches(ground.housing),
        }
    })
}

fn menu_bar_expected(primary: bool) -> bool {
    let hidden = NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("_HIHideMenuBar"));
    // Without separate spaces only the primary display has a menu bar.
    !hidden && (primary || MainThreadMarker::new().is_some_and(NSScreen::screensHaveSeparateSpaces))
}

fn apps(mtm: MainThreadMarker) -> Apps {
    let dock =
        NSRunningApplication::runningApplicationsWithBundleIdentifier(ns_string!("com.apple.dock"));
    let options = NSApplication::sharedApplication(mtm).currentSystemPresentationOptions();
    Apps {
        own: std::process::id() as i32,
        dock: dock.firstObject().map(|app| app.processIdentifier()),
        front: NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|app| app.processIdentifier()),
        immersed: options.intersects(
            NSApplicationPresentationOptions::FullScreen
                | NSApplicationPresentationOptions::HideMenuBar,
        ),
    }
}

/// The windows on the spaces now showing. Needs no permission.
fn windows() -> Vec<Listed> {
    let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0) else {
        return Vec::new();
    };
    // SAFETY: CFArray is toll-free bridged to NSArray, and the list holds
    // dictionaries with string keys. `list` outlives the borrow.
    let list: &NSArray<NSDictionary<NSString, AnyObject>> =
        unsafe { &*std::ptr::from_ref(&*list).cast() };
    list.iter().filter_map(|info| listed(&info)).collect()
}

fn listed(info: &NSDictionary<NSString, AnyObject>) -> Option<Listed> {
    let number = |info: &NSDictionary<NSString, AnyObject>, key: &NSString| {
        info.objectForKey(key)?.downcast::<NSNumber>().ok()
    };
    let bounds = info
        .objectForKey(ns_string!("kCGWindowBounds"))?
        .downcast::<NSDictionary>()
        .ok()?;
    // SAFETY: the bounds dictionary maps strings to numbers.
    let bounds = unsafe { bounds.cast_unchecked::<NSString, AnyObject>() };
    let side = |key: &NSString| Some(number(bounds, key)?.doubleValue());
    Some(Listed {
        pid: number(info, ns_string!("kCGWindowOwnerPID"))?.intValue(),
        layer: number(info, ns_string!("kCGWindowLayer"))?.integerValue(),
        alpha: number(info, ns_string!("kCGWindowAlpha"))?.doubleValue(),
        bounds: NSRect::new(
            NSPoint::new(side(ns_string!("X"))?, side(ns_string!("Y"))?),
            NSSize::new(side(ns_string!("Width"))?, side(ns_string!("Height"))?),
        ),
    })
}

fn timer(delay: f64, repeats: bool) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| {
        with_host(|host| {
            // A fired one-shot is spent, even if the island asks for the same instant.
            if !repeats {
                host.pace = Pace::Idle;
            }
            host.frame();
        });
    });
    // SAFETY: the block captures only a bool, and the timer runs on this thread.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(delay, repeats, &block);
        // Common modes keep animating while the tray menu is open.
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

/// Pixel buffers lent to Core Graphics and returned when it is done with them.
type Pool = Arc<Mutex<Vec<Vec<u8>>>>;

struct Lease {
    pixels: Vec<u8>,
    pool: Pool,
}

struct Surface {
    pool: Pool,
    srgb: CFRetained<CGColorSpace>,
}

impl Surface {
    fn new() -> Result<Self, String> {
        // SAFETY: a system color space name constant.
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
            .ok_or("sRGB color space unavailable")?;
        Ok(Self {
            pool: Pool::default(),
            srgb,
        })
    }

    fn draw(&mut self, island: &mut dyn Island, scale: f64, layer: &CALayer) {
        let width = (f64::from(WINDOW_WIDTH) * scale).round() as usize;
        let height = (f64::from(WINDOW_HEIGHT) * scale).round() as usize;
        if width == 0 || height == 0 {
            return;
        }
        let mut pixels = self
            .pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .unwrap_or_default();
        pixels.resize(width * height * 4, 0);
        island.draw(
            &mut Canvas {
                width: width as u32,
                height: height as u32,
                scale: scale as f32,
                pixels: &mut pixels,
            },
            Instant::now(),
        );
        // Core Animation color-matches every pixel it is given, so leave out the
        // empty rows below the island.
        let rows = pixels
            .chunks_exact(width * 4)
            .rposition(|row| !is_empty(row))
            .map_or(1, |last| last + 1);
        let Some(image) = self.image(pixels, width, rows) else {
            log::warn!("could not create a frame image");
            return;
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // SAFETY: CGImage is a documented type for layer contents.
        unsafe { layer.setContents(Some(AsRef::<AnyObject>::as_ref(&*image))) };
        CATransaction::commit();
    }

    fn image(&self, pixels: Vec<u8>, width: usize, height: usize) -> Option<CFRetained<CGImage>> {
        let lease = Box::into_raw(Box::new(Lease {
            pixels,
            pool: self.pool.clone(),
        }));
        // SAFETY: `lease` is live until `release` frees it, and its pixels are
        // neither moved nor written while Core Graphics holds them.
        let provider = unsafe {
            let data = (*lease).pixels.as_ptr().cast::<c_void>();
            let size = (*lease).pixels.len();
            CGDataProvider::with_data(lease.cast(), data, size, Some(release))
        };
        let Some(provider) = provider else {
            // SAFETY: no provider was made, so `release` will never run.
            drop(unsafe { Box::from_raw(lease) });
            return None;
        };
        // SAFETY: the provider holds at least `width * 4 * height` bytes.
        unsafe {
            CGImage::new(
                width,
                height,
                8,
                32,
                width * 4,
                Some(&self.srgb),
                CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
                Some(&provider),
                std::ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }
}

/// Compares 16 bytes at a time: this runs over every empty row of every frame.
fn is_empty(row: &[u8]) -> bool {
    let (chunks, rest) = row.as_chunks::<16>();
    chunks.iter().all(|c| u128::from_ne_bytes(*c) == 0) && rest.iter().all(|&byte| byte == 0)
}

/// Called once by Core Graphics, possibly off the main thread.
unsafe extern "C-unwind" fn release(info: *mut c_void, _data: NonNull<c_void>, _size: usize) {
    // SAFETY: `info` is the `Lease` boxed in `Surface::image`.
    let lease = unsafe { Box::from_raw(info.cast::<Lease>()) };
    let mut pool = lease.pool.lock().unwrap_or_else(PoisonError::into_inner);
    // Two frames are ever in flight; more would only be left from a scale change.
    if pool.len() < 3 {
        pool.push(lease.pixels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: i32 = 1;
    const DOCK: i32 = 2;
    const APP: i32 = 3;
    const OTHER: i32 = 4;
    const SYSTEM: i32 = 5;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    fn window(pid: i32, layer: isize, bounds: NSRect) -> Listed {
        Listed {
            pid,
            layer,
            alpha: 1.0,
            bounds,
        }
    }

    fn notched() -> Ground {
        Ground {
            frame: rect(0.0, 0.0, 1470.0, 956.0),
            housing: 32.0,
            menu_bar_expected: true,
        }
    }

    fn plain() -> Ground {
        Ground {
            frame: rect(0.0, 0.0, 1920.0, 1080.0),
            housing: 0.0,
            menu_bar_expected: true,
        }
    }

    fn apps(immersed: bool) -> Apps {
        Apps {
            own: OWN,
            dock: Some(DOCK),
            front: Some(APP),
            immersed,
        }
    }

    fn menu_bar(width: f64, height: f64) -> Listed {
        window(SYSTEM, 24, rect(0.0, 0.0, width, height))
    }

    #[test]
    fn the_island_grows_out_of_the_housing_of_an_air_and_a_pro() {
        for (product, grows) in [
            ("MacBook Air (13-inch, M3, 2024)", true),
            ("MacBook Pro (14-inch, Nov 2023)", true),
            ("MacBook Pro (16-inch, 2021)", true),
            ("MacBook Neo", false),
            ("Mac mini (2024)", false),
            ("", false),
        ] {
            assert_eq!(grows_from_housing(product.as_bytes()), grows, "{product:?}");
        }
    }

    /// What an ordinary desktop on a notched MacBook lists, apart from apps.
    fn desktop() -> Vec<Listed> {
        let all = rect(0.0, 0.0, 1470.0, 956.0);
        vec![
            window(OTHER, 27, rect(415.0, 0.0, 640.0, 210.0)),
            window(SYSTEM, 25, rect(1318.0, 0.0, 154.0, 33.0)),
            menu_bar(1470.0, 33.0),
            window(DOCK, 20, all),
            window(SYSTEM, -2_147_483_603, all),
            window(DOCK, -2_147_483_624, all),
            window(SYSTEM, -2_147_483_626, all),
        ]
    }

    fn with(mut windows: Vec<Listed>, more: Listed) -> Vec<Listed> {
        windows.push(more);
        windows
    }

    #[test]
    fn desktop_dock_and_wallpaper_do_not_count() {
        for immersed in [false, true] {
            assert!(!is_covered(&desktop(), &notched(), &apps(immersed)));
        }
        // Mission Control adds more Dock windows and may hide the menu bar.
        let mission = [window(DOCK, 18, rect(0.0, 0.0, 1470.0, 956.0))];
        assert!(!is_covered(&mission, &notched(), &apps(false)));
    }

    #[test]
    fn a_zoomed_window_does_not_count() {
        for bounds in [
            rect(0.0, 34.0, 1470.0, 818.0),
            // With the Dock hidden it reaches the bottom.
            rect(0.0, 34.0, 1470.0, 922.0),
            rect(0.0, 33.0, 1470.0, 923.0),
        ] {
            let windows = with(desktop(), window(APP, 0, bounds));
            assert!(!is_covered(&windows, &notched(), &apps(false)));
        }
        let windows = [
            menu_bar(1920.0, 25.0),
            window(APP, 0, rect(0.0, 25.0, 1920.0, 1055.0)),
        ];
        assert!(!is_covered(&windows, &plain(), &apps(false)));
    }

    #[test]
    fn a_zoomed_window_does_not_count_when_the_menu_bar_hides_itself() {
        let ground = Ground {
            menu_bar_expected: false,
            ..notched()
        };
        let windows = [window(APP, 0, rect(0.0, 32.0, 1470.0, 924.0))];
        assert!(!is_covered(&windows, &ground, &apps(false)));
        assert!(is_covered(&windows, &ground, &apps(true)));
        let ground = Ground {
            menu_bar_expected: false,
            ..plain()
        };
        let windows = [window(APP, 0, rect(0.0, 0.0, 1920.0, 1080.0))];
        assert!(!is_covered(&windows, &ground, &apps(false)));
        assert!(is_covered(&windows, &ground, &apps(true)));
    }

    #[test]
    fn native_fullscreen_with_and_without_a_notch_counts() {
        let below = [window(APP, 0, rect(0.0, 32.0, 1470.0, 924.0))];
        assert!(is_covered(&below, &notched(), &apps(false)));
        assert!(is_covered(&below, &notched(), &apps(true)));
        let whole = [window(APP, 0, rect(0.0, 0.0, 1920.0, 1080.0))];
        assert!(is_covered(&whole, &plain(), &apps(false)));
        // Also when another app has the focus.
        let other = [window(OTHER, 0, rect(0.0, 0.0, 1920.0, 1080.0))];
        assert!(is_covered(&other, &plain(), &apps(false)));
    }

    #[test]
    fn native_fullscreen_keeping_the_menu_bar_counts() {
        let windows = [
            menu_bar(1470.0, 33.0),
            window(APP, 0, rect(0.0, 33.0, 1470.0, 923.0)),
        ];
        assert!(is_covered(&windows, &notched(), &apps(true)));
    }

    #[test]
    fn split_view_counts() {
        let windows = [
            window(APP, 0, rect(0.0, 32.0, 733.0, 924.0)),
            window(OTHER, 0, rect(737.0, 32.0, 733.0, 924.0)),
        ];
        assert!(is_covered(&windows, &notched(), &apps(true)));
        assert!(!is_covered(&windows, &notched(), &apps(false)));
    }

    #[test]
    fn a_borderless_game_on_a_high_layer_counts() {
        let all = rect(0.0, 0.0, 1470.0, 956.0);
        for layer in [25, 1000, 2_147_483_628] {
            let windows = with(desktop(), window(APP, layer, all));
            assert!(is_covered(&windows, &notched(), &apps(false)));
        }
    }

    #[test]
    fn clear_overlays_and_own_windows_do_not_count() {
        let all = rect(0.0, 0.0, 1470.0, 956.0);
        let windows = with(desktop(), window(OTHER, 1000, all));
        assert!(!is_covered(&windows, &notched(), &apps(false)));
        let own = [window(OWN, 0, all), window(OWN, 25, all)];
        assert!(!is_covered(&own, &notched(), &apps(true)));
        let hidden = Listed {
            alpha: 0.0,
            ..window(APP, 0, all)
        };
        assert!(!is_covered(&[hidden], &notched(), &apps(true)));
    }

    #[test]
    fn fullscreen_on_another_display_does_not_count() {
        let second = rect(1470.0, -124.0, 1920.0, 1080.0);
        let windows = with(desktop(), window(APP, 0, second));
        assert!(!is_covered(&windows, &notched(), &apps(true)));
        // But it does for an island on that display.
        let ground = Ground {
            frame: second,
            ..plain()
        };
        assert!(is_covered(&windows, &ground, &apps(true)));
    }

    #[test]
    fn screens_are_found_and_converted() {
        let frame = rect(0.0, 0.0, 1470.0, 956.0);
        assert!(on_screen(frame, NSPoint::new(0.0, 956.0)));
        assert!(!on_screen(frame, NSPoint::new(1470.0, 500.0)));
        assert!(!on_screen(frame, NSPoint::new(10.0, 0.0)));
        let above = flipped(rect(0.0, 956.0, 1920.0, 1080.0), 956.0);
        assert_eq!(above, rect(0.0, -1080.0, 1920.0, 1080.0));
    }
}
