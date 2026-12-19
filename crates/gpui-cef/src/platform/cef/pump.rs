//! The timer that drives CEF's message loop.
//!
//! # Why not gpui's executor
//!
//! The first attempt ran the pump on `cx.spawn` plus
//! `background_executor().timer()`. When the app is idle, gpui's foreground
//! executor barely makes progress — measured at one tick every one to five
//! seconds. CEF only advances here, so at that rate a page never even finishes
//! loading.
//!
//! Worse, the dependency is circular: the pump does not run, so CEF produces no
//! frames, so gpui does not repaint, so the executor does not run, so the pump
//! does not run.
//!
//! So this bypasses gpui and installs a `CFRunLoopTimer` directly on the main
//! thread's run loop. It is registered in `kCFRunLoopCommonModes`, so it keeps
//! ticking while the run loop is nested — during a window resize, for instance.
//!
//! Because the callback comes straight from the run loop, nobody is borrowing
//! gpui's `App` at that moment. That matters: `do_message_loop_work()` runs
//! Chromium tasks, and gpui's paint callbacks can re-enter from inside them.
//!
//! # One timer for the whole process
//!
//! `do_message_loop_work()` drives all of CEF, not one browser, so there is a
//! single timer per process and webviews register with it. A timer per webview
//! would pump CEF once per webview per tick, which is pure waste as soon as an
//! app shows more than one.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use gpui::{AnyWindowHandle, AppContext as _, AsyncApp, WeakEntity};

use super::{
    native::{LooseView, NativeView},
    shared::Shared,
    Webview,
};

/// How often to drive CEF, in seconds. Roughly 60fps.
const INTERVAL: f64 = 1. / 60.;

/// How often to drive CEF once nothing has happened for [`IDLE_AFTER`]. With
/// `external_message_pump`, Chromium asks for the pump through
/// `on_schedule_message_pump_work` whenever it has work, delayed work
/// included, and what Orbit queues for the pump asks too, so an idle browser
/// needs the regular tick only as a safety net. Waking 60 times a second for
/// nothing costs battery all day. 30Hz is what CEF's own reference pump
/// (cefclient's `MainMessageLoopExternalPump`, `kMaxTimerDelay`) waits at
/// most between calls, so this goes no further than CEF itself does.
const IDLE_INTERVAL: f64 = 1. / 30.;

/// How long after the last sign of work the pump keeps its full pace.
const IDLE_AFTER: f64 = 1.;

/// When work was last asked for, as `CFAbsoluteTime` bits. Written from any
/// thread by [`schedule`].
static LAST_WORK: AtomicU64 = AtomicU64::new(0);

fn note_work(now: f64) {
    LAST_WORK.store(now.to_bits(), Ordering::Release);
}

fn last_work() -> f64 {
    f64::from_bits(LAST_WORK.load(Ordering::Acquire))
}

/// How often to drive CEF while it owes a frame for a resize. Chromium needs
/// several begin-frames to get a new size through layout, commit and draw;
/// pumping them quickly gets the frame out in a few milliseconds instead of
/// three or four display frames.
///
/// Faster than this (4ms was tried) wedges Chromium's frame scheduler: it stops
/// producing frames altogether while the window keeps resizing.
const CATCH_UP_INTERVAL: f64 = 0.008;

/// The pump's timer, which can be pulled forward from any thread: a
/// `CFRunLoopTimer` on macOS, a task on gpui's executor elsewhere.
#[cfg(target_os = "macos")]
use mac_timer as timer;
#[cfg(not(target_os = "macos"))]
use task_timer as timer;

/// Seconds, from a clock that only moves forward. Anything that is compared
/// with [`timer::next_fire`] is in these.
fn now() -> f64 {
    timer::now()
}

/// Gets rid of a closed page's native view on the next tick.
pub(crate) fn dispose(view: NativeView) {
    DISPOSALS.with(|disposals| disposals.borrow_mut().push(Disposal::Wrapped(view)));
    schedule(0.);
}

/// Takes a closed page's view out of its window on the next tick, for a page
/// whose view was never wrapped, or whose wrapper has already gone (see
/// `LifeSpanHandler::do_close`).
pub(crate) fn dispose_loose(view: LooseView) {
    DISPOSALS.with(|disposals| disposals.borrow_mut().push(Disposal::Loose(view)));
    schedule(0.);
}

/// A view to get rid of. In the order they came: a wrapper's own disposal
/// comes before a loose hold on the same view.
enum Disposal {
    Wrapped(NativeView),
    Loose(LooseView),
}

/// Runs the pump after `delay` seconds instead of waiting for its next regular
/// tick. Safe to call from any thread.
///
/// CEF says through `on_schedule_message_pump_work` when it has work, and a
/// resize wants handling right away: each hop that waits for the regular
/// 16ms tick shows up as the page lagging behind the window edge.
pub(crate) fn schedule(delay: f64) {
    if !timer::running() {
        return;
    }
    // Never later than the regular tick would have run anyway: an idle tick
    // at the latest, and a busy one is never further out than this.
    let delay = delay.clamp(0., IDLE_INTERVAL);
    let now = now();
    // Work for now keeps the pump at full pace for a while. Work CEF has
    // put off is only a time to wake at.
    if delay <= INTERVAL {
        note_work(now);
    }
    let wanted = now + delay;
    // Only ever pull the tick earlier. CEF asks constantly, and pushing
    // the fire date out on every request postpones the tick indefinitely:
    // CEF then stops painting until it goes quiet.
    if wanted < timer::next_fire() {
        timer::set_next_fire(wanted);
        timer::wake();
    }
}

/// Hears what happens to the browser as a whole, from the pump.
pub(crate) type RuntimeListener = Box<dyn FnMut(crate::RuntimeEvent)>;

/// Queues `event` for the runtime's listener. CEF calls in from inside its
/// own message loop, where running application code is not safe, so it waits
/// for the pump like everything else.
pub(crate) fn post(event: crate::RuntimeEvent) {
    RUNTIME_EVENTS.with(|events| events.borrow_mut().push(event));
    schedule(0.);
}

pub(crate) fn set_runtime_listener(listener: RuntimeListener) {
    RUNTIME_LISTENER.with(|slot| *slot.borrow_mut() = Some(listener));
}

/// The application, for checking on gpui after a caught panic when no page
/// is open. Set when the runtime starts.
pub(crate) fn set_app(cx: AsyncApp) {
    APP.with(|slot| *slot.borrow_mut() = Some(cx));
}

/// Where the process is on its way out. See [`begin_quit`].
#[derive(Clone, Copy, PartialEq)]
enum Quit {
    Running,
    /// Every browser has been told to close; waiting for them to finish.
    Closing {
        since: f64,
    },
    /// CEF is shut down, and the pump must leave it alone.
    Done,
}

/// How long to wait for browsers to close before shutting down regardless, in
/// seconds. A hung renderer must not be able to keep the app from quitting.
const QUIT_TIMEOUT: f64 = 3.;

/// Starts closing every browser, for quitting. The pump takes it from there,
/// shutting CEF down once they have gone and calling `finished`.
///
/// It has to be the pump: gpui's own quit path exits the process from inside
/// `applicationWillTerminate`, without returning to `main`, so `cef_shutdown`
/// there would never run. Cookies and history would then not be flushed, and
/// the profile lock would stay behind.
pub(crate) fn begin_quit(finished: fn()) {
    QUIT_FINISHED.with(|slot| slot.set(Some(finished)));
    QUIT.with(|quit| {
        if quit.get() == Quit::Running {
            quit.set(Quit::Closing { since: now() });
        }
    });
    if PUMP.with(|slot| slot.borrow().is_none()) {
        // Nothing ever opened: nothing to wait for.
        finish_quit();
    }
    schedule(0.);
}

/// Whether the pump has finished with CEF, and the process can go.
pub(crate) fn quit_finished() -> bool {
    QUIT.with(|quit| quit.get() == Quit::Done)
}

fn finish_quit() {
    if QUIT.with(|quit| quit.replace(Quit::Done)) == Quit::Done {
        return;
    }
    log::info!("shutting CEF down");
    cef::shutdown();
    SHUT_DOWN.store(true, Ordering::SeqCst);
    if let Some(finished) = QUIT_FINISHED.with(|slot| slot.take()) {
        finished();
    }
}

/// Whether CEF has been shut down already.
pub(crate) fn is_shut_down() -> bool {
    SHUT_DOWN.load(Ordering::SeqCst)
}

static SHUT_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static QUIT: Cell<Quit> = const { Cell::new(Quit::Running) };
    static QUIT_FINISHED: Cell<Option<fn()>> = const { Cell::new(None) };
    static RUNTIME_EVENTS: RefCell<Vec<crate::RuntimeEvent>> = const { RefCell::new(Vec::new()) };
    static RUNTIME_LISTENER: RefCell<Option<RuntimeListener>> = const { RefCell::new(None) };
    static APP: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };

    /// Native views of closed pages, to get rid of from the pump. AppKit calls
    /// on them run Chromium code, which must not happen from inside gpui, and
    /// a closing page may no longer have a pump registration of its own.
    static DISPOSALS: RefCell<Vec<Disposal>> = const { RefCell::new(Vec::new()) };

    /// The one timer, created on first use and left running for the life of the
    /// process. CEF still needs pumping for its own housekeeping after the last
    /// webview goes away.
    static PUMP: RefCell<Option<Pump>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct View {
    id: u64,
    shared: Rc<Shared>,
    media: Rc<super::media::MediaState>,
    page: Rc<super::page::PageState>,
    /// On the shared-texture path, frame production has to be driven from here.
    accelerated: bool,
    webview: WeakEntity<Webview>,
    /// The window the webview was made in, for handing it shortcuts and
    /// focus until it is first laid out (see `Shared::window`).
    window: AnyWindowHandle,
    cx: AsyncApp,
}

#[derive(Default)]
struct PumpState {
    next_id: Cell<u64>,
    views: RefCell<Vec<View>>,
}

struct Pump {
    // What the timer's context points at. Has to outlive the timer.
    state: Rc<PumpState>,
}

/// Keeps one webview registered with the pump; unregisters on drop.
pub(crate) struct Registration {
    id: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let id = self.id;
        PUMP.with(|slot| {
            // The pump never borrows this slot from inside the tick, but stay
            // defensive: failing to unregister is better than a panic on drop.
            if let Ok(slot) = slot.try_borrow() {
                if let Some(pump) = slot.as_ref() {
                    if let Ok(mut views) = pump.state.views.try_borrow_mut() {
                        views.retain(|view| view.id != id);
                    }
                }
            }
        });
    }
}

/// Starts the pump, for work CEF has to do before any webview exists.
pub(crate) fn ensure_running() {
    PUMP.with(|slot| {
        slot.borrow_mut().get_or_insert_with(Pump::start);
    });
}

/// Registers a webview with the process-wide pump, starting it if needed.
pub(crate) fn register(
    shared: Rc<Shared>,
    media: Rc<super::media::MediaState>,
    page: Rc<super::page::PageState>,
    accelerated: bool,
    webview: WeakEntity<Webview>,
    window: AnyWindowHandle,
    cx: AsyncApp,
) -> Registration {
    PUMP.with(|slot| {
        let mut slot = slot.borrow_mut();
        let pump = slot.get_or_insert_with(Pump::start);

        let id = pump.state.next_id.get();
        pump.state.next_id.set(id + 1);
        pump.state.views.borrow_mut().push(View {
            id,
            shared,
            media,
            page,
            accelerated,
            webview,
            window,
            cx,
        });

        Registration { id }
    })
}

impl Pump {
    fn start() -> Self {
        let state = Rc::new(PumpState::default());
        timer::start(&state);
        Self { state }
    }
}

/// One tick: what the timer runs.
fn on_tick(state: &PumpState) {
    if quit_finished() {
        return;
    }

    // Driving CEF here, with gpui's App unborrowed, is the whole point. Calling
    // this while the App is borrowed lets gpui's paint re-enter from the run
    // loop Chromium spins, which panics with "RefCell already borrowed".
    log::trace!(target: "perf", "tick");
    cef::do_message_loop_work();

    for view in DISPOSALS.with(|disposals| disposals.take()) {
        match view {
            Disposal::Wrapped(view) => view.dispose(),
            Disposal::Loose(view) => view.dispose(),
        }
    }

    if let Quit::Closing { since } = QUIT.with(|quit| quit.get()) {
        tick_quitting(state, since);
        return;
    }

    // Everything from here on runs application code, each event and each
    // page on its own: one that panics is dropped, and the rest go on. The
    // message loop work above is CEF's and stays outside, so CEF is never
    // left halfway through it.
    let events = RUNTIME_EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()));
    if !events.is_empty() {
        // Taken out of its slot while it runs: a panic must not leave the
        // slot borrowed for good.
        let listener = RUNTIME_LISTENER.with(|slot| slot.borrow_mut().take());
        if let Some(mut listener) = listener {
            for event in events {
                crate::panics::guard("a browser event", || listener(event));
            }
            RUNTIME_LISTENER.with(|slot| {
                slot.borrow_mut().get_or_insert(listener);
            });
        }
        check_after_panics(None);
    }

    // Snapshot, because the updates below run application code that may add or
    // remove webviews.
    let views = match state.views.try_borrow() {
        Ok(views) => views.clone(),
        Err(_) => return,
    };

    let mut frames_wanted = false;
    for view in views {
        crate::panics::guard("a page's events", || tick_view(&view));
        check_after_panics(Some(&view.cx));
        // Off-screen pages draw only when the pump sends a begin-frame.
        frames_wanted |= view.accelerated && !view.shared.is_windowed();
    }

    if !frames_wanted {
        slow_down_when_idle();
    }
}

/// Once a panic has been caught (see `crate::panics`), makes sure gpui came
/// through it, and ends the process if it did not: a browser whose windows
/// never redraw again, and that cannot be quit, is worse than one that
/// crashed and comes back on the next launch.
fn check_after_panics(cx: Option<&AsyncApp>) {
    if !crate::panics::take_caught() {
        return;
    }
    let app = APP.with(|slot| slot.borrow().clone());
    let Some(cx) = cx.cloned().or(app) else {
        log::error!("a panic was caught before the browser was up; ending");
        std::process::abort();
    };
    if gpui_still_runs(&cx) {
        log::warn!("gpui came through the panic; carrying on");
        return;
    }
    log::error!("gpui cannot go on after the panic; ending, as the panic would have");
    std::process::abort();
}

/// Whether gpui still runs what is put off for it. A panic through one of
/// gpui's updates leaves it counting that update as under way for good, and
/// then nothing put off is run again: not a redraw, not a deferred call, not
/// this one.
fn gpui_still_runs(cx: &AsyncApp) -> bool {
    let ran = Rc::new(Cell::new(false));
    let flag = ran.clone();
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cx.update(|cx| cx.defer(move |_| flag.set(true)));
    }));
    asked.is_ok() && ran.get()
}

/// Lets the regular tick fall back to [`IDLE_INTERVAL`] once nothing has
/// asked for work in a while. Set from inside the tick, CFRunLoop keeps the
/// new date instead of adding the timer's own interval.
fn slow_down_when_idle() {
    if !timer::running() {
        return;
    }
    let now = now();
    let seen = last_work();
    if now - seen < IDLE_AFTER {
        return;
    }
    let next = now + IDLE_INTERVAL;
    if timer::next_fire() < next {
        timer::set_next_fire(next);
    }
    // Work asked for from another thread in the meantime must not wait
    // for the slow tick.
    if last_work() != seen {
        timer::set_next_fire(now);
    }
}

/// Quitting: tells each browser to go, then waits for them to. What a page
/// has waiting is answered here, while CEF can still take it, and after the
/// close: a "Leave site?" turned down once a close is forced lets it through.
fn tick_quitting(state: &PumpState, since: f64) {
    if let Ok(views) = state.views.try_borrow() {
        for view in views.iter() {
            view.shared.close_for_quit();
            view.media.deny_all();
            view.page.cancel_all();
        }
    }
    let waited = now() - since;
    if super::handlers::live_browsers() == 0 || waited > QUIT_TIMEOUT {
        if waited > QUIT_TIMEOUT {
            log::warn!("browsers did not close in time; shutting down regardless");
        }
        finish_quit();
    }
}

fn tick_view(view: &View) {
    view.shared.end_target_session();
    if view.shared.browser_id() != 0 {
        view.page.take_auth_asks(view.shared.browser_id());
        if view.page.passwords.take_events(view.shared.browser_id()) {
            view.shared.mark_dirty();
        }
    }
    view.shared.follow_webkit();
    if view.shared.is_windowed() {
        tick_windowed(view);
    } else {
        tick_off_screen(view);
    }

    let stale = view.shared.take_stale_cpu_frames();
    let messages = view.shared.take_messages();
    #[cfg(target_os = "linux")]
    let copied = view.shared.page_clipboard().take_copied();
    #[cfg(not(target_os = "linux"))]
    let copied: Option<String> = None;
    let events = view.shared.take_events();
    let dirty = view.shared.take_dirty();
    if stale.is_empty() && !dirty {
        return;
    }

    let mut cx = view.cx.clone();
    let _ = view.webview.update(&mut cx, |_, cx| {
        // Release the textures the CPU path is done with.
        for frame in stale {
            cx.drop_image(frame, None);
        }
        for message in messages {
            cx.emit(crate::WebviewEvent::Message(message));
        }
        if let Some(text) = copied {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        for event in events {
            cx.emit(event);
        }
        if dirty {
            cx.notify();
        }
    });
}

/// Windowed mode: CEF draws, resizes and takes input by itself. What is left is
/// applying view changes gpui asked for, and passing shortcuts and focus the
/// page's view received back to gpui.
fn tick_windowed(view: &View) {
    view.shared.apply_native();

    let shortcuts = view.shared.take_shortcuts();
    let page_got_focus = view.shared.take_page_got_focus();
    if shortcuts.is_empty() && !page_got_focus {
        return;
    }
    let webview = view.webview.clone();
    let mut cx = view.cx.clone();
    // The window the page is laid out in now, which a page moved into
    // another window (a call popped out) no longer shares with its creator.
    let target = view.shared.window().unwrap_or(view.window);
    let result = cx.update_window(target, |_, window, cx| {
        if page_got_focus {
            if let Some(webview) = webview.upgrade() {
                let focus = webview.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
            }
        }
        for keystroke in shortcuts {
            window.dispatch_keystroke(keystroke, cx);
        }
    });
    if let Err(error) = result {
        log::warn!("could not hand a page event to gpui: {error}");
    }
}

/// Off-screen mode: resizes, capture refreshes and begin-frames.
fn tick_off_screen(view: &View) {
    let resized = view.shared.take_resize_to_send();
    if resized {
        if let Some(host) = view.shared.host() {
            use cef::ImplBrowserHost as _;
            log::trace!(target: "perf", "was_resized");
            if let Some(before) = view.shared.scale_news() {
                #[cfg(not(target_os = "macos"))]
                {
                    // The page was zoomed to the old scale's pixels.
                    let now = view.shared.scale_factor();
                    let level = host.zoom_level();
                    // Per-host zoom is shared by every view of a site, so a
                    // page made while gpui still reported another scale can
                    // already be zoomed for this one (see `settle_zoom`).
                    // Adding the difference then zooms it a whole scale too
                    // far, and that is what is remembered next time.
                    let zoomed = if view.shared.fixed_zoom() {
                        // Not what it was plus a change: what the scale says.
                        let base = super::zoom_base(now);
                        ((level - base).abs() >= f64::EPSILON).then_some(base)
                    } else {
                        super::zoom_after_scale_change(level, before, now)
                    };
                    if let Some(zoomed) = zoomed {
                        host.set_zoom_level(zoomed);
                        log::debug!(
                            target: "perf",
                            "zoom {level} -> {zoomed} for scale {before} -> {now}"
                        );
                        host.notify_screen_info_changed();
                    }
                }
                #[cfg(target_os = "macos")]
                let _ = before;
            }
            host.was_resized();
        }
    }

    // See `Shared::take_capture_refresh`: without this, a resize can leave CEF
    // waiting forever for a frame its capturer never produces.
    if view.shared.take_capture_refresh() {
        if let Some(host) = view.shared.host() {
            use cef::ImplBrowserHost as _;
            log::trace!(target: "perf", "invalidate");
            host.invalidate(cef::PaintElementType::VIEW);
        }
    }

    // With external_begin_frame_enabled, this is what makes CEF draw a frame.
    // The pump can tick more often than 60Hz (whenever CEF has work), so
    // frames are paced to the regular interval, except that a resize asks for
    // one immediately.
    let catching_up = view.accelerated && view.shared.resize_in_flight();
    let pace = if catching_up {
        CATCH_UP_INTERVAL
    } else {
        INTERVAL
    };
    if view.accelerated && (resized || view.shared.begin_frame_due(pace)) {
        if let Some(host) = view.shared.host() {
            use cef::ImplBrowserHost as _;
            host.send_external_begin_frame();
        }
    }
    if catching_up {
        schedule(CATCH_UP_INTERVAL);
    }
}

/// The timer on macOS: a `CFRunLoopTimer` on the main run loop, in every mode.
#[cfg(target_os = "macos")]
mod mac_timer {
    use std::{
        ffi::c_void,
        rc::Rc,
        sync::atomic::{AtomicPtr, Ordering},
    };

    use core_foundation::{
        base::TCFType,
        date::CFAbsoluteTimeGetCurrent,
        runloop::{
            kCFRunLoopCommonModes, CFRunLoop, CFRunLoopGetMain, CFRunLoopTimer,
            CFRunLoopTimerContext, CFRunLoopTimerGetNextFireDate, CFRunLoopTimerRef,
            CFRunLoopTimerSetNextFireDate, CFRunLoopWakeUp,
        },
    };

    use super::{PumpState, INTERVAL};

    /// Set once when the pump starts; the timer lives for the rest of the
    /// process.
    static TIMER: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    pub(super) fn now() -> f64 {
        // SAFETY: a plain clock read.
        unsafe { CFAbsoluteTimeGetCurrent() }
    }

    pub(super) fn running() -> bool {
        !TIMER.load(Ordering::Acquire).is_null()
    }

    pub(super) fn next_fire() -> f64 {
        // SAFETY: the timer is never released, and CFRunLoop's timer calls
        // are thread-safe.
        unsafe { CFRunLoopTimerGetNextFireDate(TIMER.load(Ordering::Acquire) as CFRunLoopTimerRef) }
    }

    pub(super) fn set_next_fire(at: f64) {
        // SAFETY: as above.
        unsafe {
            CFRunLoopTimerSetNextFireDate(TIMER.load(Ordering::Acquire) as CFRunLoopTimerRef, at)
        }
    }

    pub(super) fn wake() {
        // SAFETY: as above.
        unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) }
    }

    pub(super) fn start(state: &Rc<PumpState>) {
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info: Rc::as_ptr(state) as *mut c_void,
            retain: None,
            release: None,
            copyDescription: None,
        };
        let timer = CFRunLoopTimer::new(now() + INTERVAL, INTERVAL, 0, 0, on_tick, &mut context);
        // SAFETY: the main thread's run loop.
        unsafe {
            CFRunLoop::get_main().add_timer(&timer, kCFRunLoopCommonModes);
        }
        TIMER.store(
            timer.as_concrete_TypeRef() as *mut c_void,
            Ordering::Release,
        );
        // Never removed.
        std::mem::forget(timer);
    }

    extern "C" fn on_tick(_timer: CFRunLoopTimerRef, info: *mut c_void) {
        if info.is_null() {
            return;
        }
        // SAFETY: the state `start` was given, alive as long as the pump.
        super::on_tick(unsafe { &*(info as *const PumpState) });
    }
}

/// The timer elsewhere: a task on gpui's foreground executor that sleeps until
/// the pump's next date and runs a tick there. Any thread can move the date
/// earlier, and wakes the task to see it.
///
/// Nobody holds gpui's `App` while a task is polled, so the tick runs with it
/// free, as it does from a run loop timer.
#[cfg(not(target_os = "macos"))]
mod task_timer {
    use std::{
        rc::Rc,
        sync::{
            atomic::{AtomicBool, AtomicU64, Ordering},
            Mutex, OnceLock,
        },
        time::{Duration, Instant},
    };

    use futures::{channel::mpsc, FutureExt as _, StreamExt as _};

    use super::{PumpState, APP, INTERVAL};

    static NEXT_FIRE: AtomicU64 = AtomicU64::new(0);
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static WAKE: Mutex<Option<mpsc::UnboundedSender<()>>> = Mutex::new(None);

    pub(super) fn now() -> f64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64()
    }

    pub(super) fn running() -> bool {
        RUNNING.load(Ordering::Acquire)
    }

    pub(super) fn next_fire() -> f64 {
        f64::from_bits(NEXT_FIRE.load(Ordering::Acquire))
    }

    pub(super) fn set_next_fire(at: f64) {
        NEXT_FIRE.store(at.to_bits(), Ordering::Release);
    }

    pub(super) fn wake() {
        if let Some(sender) = WAKE.lock().unwrap().as_ref() {
            let _ = sender.unbounded_send(());
        }
    }

    pub(super) fn start(state: &Rc<PumpState>) {
        let Some(cx) = APP.with(|slot| slot.borrow().clone()) else {
            log::error!("the pump was started before the runtime");
            return;
        };
        let (sender, mut woken) = mpsc::unbounded();
        *WAKE.lock().unwrap() = Some(sender);
        set_next_fire(now() + INTERVAL);
        RUNNING.store(true, Ordering::Release);

        let state = state.clone();
        let executor = cx.background_executor().clone();
        cx.foreground_executor()
            .spawn(async move {
                loop {
                    let wait = (next_fire() - now()).max(0.);
                    futures::select_biased! {
                        _ = woken.next().fuse() => {}
                        _ = executor.timer(Duration::from_secs_f64(wait)).fuse() => {}
                    }
                    if now() + 0.0005 < next_fire() {
                        // Woken to look at a date that is still ahead.
                        continue;
                    }
                    // Like a repeating timer: the next tick is one interval on
                    // unless the tick itself, or CEF, says otherwise.
                    set_next_fire(now() + INTERVAL);
                    super::on_tick(&state);
                }
            })
            .detach();
    }
}
