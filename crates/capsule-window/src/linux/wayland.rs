// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A layer-shell surface on the overlay layer, drawn through wl_shm.
//!
//! A client cannot learn where the pointer is. For [`Display::Pointer`] the
//! surface goes where the compositor puts it, usually the focused output, and
//! follows the focused window only where the toplevel protocol names one.

mod drag;
mod logic;
mod toplevel;

use crate::linux::dnd::host_name;
use capsule_core::{
    BuildIsland, Canvas, Display, Flow, Island, NextFrame, Placement, PointerEvent, Waker,
    WINDOW_HEIGHT, WINDOW_WIDTH,
};
use drag::{Drag, Press};
use logic::{Backoff, Tracker};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
    delegate_dispatch2, delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{self, ping},
        calloop_wayland_source::WaylandSource,
        client::{
            globals::{registry_queue_init, GlobalList, GlobalListContents},
            protocol::{wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_surface, wl_touch},
            Connection, Dispatch, Proxy, QueueHandle,
        },
        protocols::wp::{
            fractional_scale::v1::client::{
                wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
                wp_fractional_scale_v1::{self, WpFractionalScaleV1},
            },
            viewporter::client::{
                wp_viewport::{self, WpViewport},
                wp_viewporter::{self, WpViewporter},
            },
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{
            CursorIcon, PointerEvent as SeatPointerEvent, PointerEventKind, PointerHandler,
            ThemeSpec, ThemedPointer, BTN_LEFT,
        },
        touch::TouchHandler,
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure, SurfaceKind,
        },
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};
use std::{
    env,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use toplevel::{Handle, Toplevels};

/// A frame callback this late means the output is off or the surface hidden;
/// pending changes are then drawn without it.
const STALL: Duration = Duration::from_secs(1);
const LAYER_SHELL: &str = "zwlr_layer_shell_v1";

/// True when a Wayland compositor is reachable and offers layer-shell.
pub fn supported() -> bool {
    let Some(name) = env::var_os("WAYLAND_DISPLAY") else {
        // An inherited socket cannot be queried without using up its object
        // ids, so trust whoever handed it over.
        return inherited_socket().is_some();
    };
    let mut path = PathBuf::from(name);
    if path.is_relative() {
        match env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => path = dir.join(path),
            _ => return false,
        }
    }
    offers_layer_shell(path).unwrap_or(false)
}

fn inherited_socket() -> Option<i32> {
    let fd = env::var("WAYLAND_SOCKET").ok()?.parse::<i32>().ok()?;
    (fd >= 0).then_some(fd)
}

/// Looks on a connection of its own, closed again on return.
fn offers_layer_shell(path: PathBuf) -> Option<bool> {
    struct Probe;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    let connection = Connection::from_socket(UnixStream::connect(path).ok()?).ok()?;
    let (globals, _queue) = registry_queue_init::<Probe>(&connection).ok()?;
    Some(
        globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == LAYER_SHELL)),
    )
}

pub fn run(build: BuildIsland) -> Result<(), String> {
    // wayland-client aborts on a negative descriptor rather than failing.
    if env::var_os("WAYLAND_SOCKET").is_some() && inherited_socket().is_none() {
        return Err("WAYLAND_SOCKET is not a file descriptor".into());
    }
    let connection = Connection::connect_to_env().map_err(describe("connect to Wayland"))?;
    let (globals, queue) =
        registry_queue_init::<App>(&connection).map_err(describe("list Wayland globals"))?;
    let qh = queue.handle();
    let queue_handle = qh.clone();

    let compositor =
        CompositorState::bind(&globals, &qh).map_err(describe("bind wl_compositor"))?;
    let layer_shell = LayerShell::bind(&globals, &qh).map_err(describe("bind layer-shell"))?;
    let shm = Shm::bind(&globals, &qh).map_err(describe("bind wl_shm"))?;
    let (width, height) = logic::buffer_size(1.0);
    let pool = SlotPool::new((width * height * 4 * 2) as usize, &shm)
        .map_err(describe("create shared memory"))?;
    let scaling = bind_scaling(&globals, &qh);

    let mut event_loop =
        calloop::EventLoop::<App>::try_new().map_err(describe("create the event loop"))?;
    let (ping, ping_source) = ping::make_ping().map_err(describe("create the waker"))?;
    event_loop
        .handle()
        .insert_source(ping_source, |(), (), app| app.woken = true)
        .map_err(describe("watch the waker"))?;
    WaylandSource::new(connection.clone(), queue)
        .insert(event_loop.handle())
        .map_err(describe("watch the Wayland socket"))?;

    let registry = RegistryState::new(&globals);
    let seats = SeatState::new(&globals, &qh);
    let outputs = OutputState::new(&globals, &qh);
    let waker: Waker = Arc::new(move || ping.ping());
    let mut app = App {
        island: build(waker),
        qh,
        registry,
        seats,
        outputs,
        compositor,
        layer_shell,
        shm,
        pool,
        scaling,
        window: None,
        retry_at: Instant::now(),
        backoff: Backoff::default(),
        pointers: Vec::new(),
        touches: Vec::new(),
        mouse: Tracker::default(),
        finger: Tracker::default(),
        finger_id: None,
        drag: Drag::new(&globals, &queue_handle, event_loop.handle(), host_name()),
        placement: Placement::default(),
        toplevels: None,
        toplevels_tried: false,
        covering: None,
        covered: false,
        woken: false,
        exit: false,
    };
    app.read_placement();

    loop {
        let timeout = [app.step()?, app.drag_wait()].into_iter().flatten().min();
        if app.exit {
            return Ok(());
        }
        if let Some(error) = connection.backend().last_error() {
            return Err(format!("lost the Wayland connection: {error}"));
        }
        event_loop
            .dispatch(timeout, &mut app)
            .map_err(describe("talk to the compositor"))?;
    }
}

fn describe<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |error| format!("could not {what}: {error}")
}

/// Fractional scaling needs both globals; without them the buffer scale is whole.
fn bind_scaling(
    globals: &GlobalList,
    qh: &QueueHandle<App>,
) -> Option<(WpFractionalScaleManagerV1, WpViewporter)> {
    let manager = globals.bind(qh, 1..=1, Scaling).ok()?;
    let viewporter = globals.bind(qh, 1..=1, Scaling).ok()?;
    Some((manager, viewporter))
}

/// One mapped layer surface and everything that dies with it.
struct Window {
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    layer: LayerSurface,
    buffers: [Option<Buffer>; 2],
    created: Instant,
    scale: f64,
    configured: bool,
    /// The contents are stale whatever the island says.
    redraw: bool,
    frame_pending: Option<Instant>,
    region: Option<Option<[i32; 4]>>,
    layer_kind: Layer,
    /// The display setting it was created under.
    display: Display,
    /// The output asked for; `None` leaves the choice to the compositor.
    requested: Option<wl_output::WlOutput>,
    entered: Vec<wl_output::WlOutput>,
}

impl Drop for Window {
    fn drop(&mut self) {
        // Extension objects go before the surface they extend.
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
    }
}

impl Window {
    fn set_scale(&mut self, scale: f64) {
        let scale = logic::sane_scale(scale);
        if scale != self.scale {
            self.scale = scale;
            self.buffers = [None, None];
            self.redraw = true;
        }
    }

    /// Layer-shell 1 cannot change a surface's layer.
    fn can_change_layer(&self) -> bool {
        match self.layer.kind() {
            SurfaceKind::Wlr(surface) => surface.version() >= 2,
            _ => false,
        }
    }

    /// Returns true when there is a change to commit.
    fn set_region(&mut self, compositor: &CompositorState, region: Option<[i32; 4]>) -> bool {
        if self.region == Some(region) {
            return false;
        }
        let wl_region = match Region::new(compositor) {
            Ok(wl_region) => wl_region,
            Err(error) => {
                log::warn!("could not set the input region: {error}");
                return false;
            }
        };
        if let Some([x, y, width, height]) = region {
            wl_region.add(x, y, width, height);
        }
        self.layer
            .wl_surface()
            .set_input_region(Some(wl_region.wl_region()));
        self.region = Some(region);
        true
    }
}

struct App {
    island: Box<dyn Island>,
    qh: QueueHandle<App>,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    scaling: Option<(WpFractionalScaleManagerV1, WpViewporter)>,
    window: Option<Window>,
    retry_at: Instant,
    backoff: Backoff,
    pointers: Vec<(wl_seat::WlSeat, ThemedPointer)>,
    touches: Vec<(wl_seat::WlSeat, wl_touch::WlTouch)>,
    mouse: Tracker,
    finger: Tracker,
    finger_id: Option<i32>,
    drag: Drag,
    placement: Placement,
    toplevels: Option<Toplevels>,
    toplevels_tried: bool,
    /// The toplevel that covers our output.
    covering: Option<Handle>,
    /// What the island was last told.
    covered: bool,
    woken: bool,
    exit: bool,
}

impl App {
    /// Does whatever is due and returns how long the loop may sleep.
    fn step(&mut self) -> Result<Option<Duration>, String> {
        let now = Instant::now();
        if std::mem::take(&mut self.woken) {
            if self.island.wake(now) == Flow::Exit {
                self.exit = true;
            } else {
                self.read_placement();
            }
        }
        if self.exit {
            return Ok(None);
        }
        self.expire_drags();
        self.report_cover();
        let Some(window) = self.window.as_mut() else {
            if now < self.retry_at {
                return Ok(Some(self.retry_at - now));
            }
            self.window = Some(self.create_window(now));
            return Ok(None);
        };
        if !window.configured {
            return Ok(None);
        }
        if self.replace_surface(now) {
            return Ok(None);
        }
        let Some(window) = self.window.as_mut() else {
            return Ok(Some(Duration::ZERO));
        };

        let due = if window.redraw {
            Some(now)
        } else {
            match self.island.next_frame(now) {
                NextFrame::Now => Some(now),
                NextFrame::At(at) => Some(at),
                NextFrame::Idle => None,
            }
        };
        let mut wait = None;
        match (due, window.frame_pending) {
            (Some(at), _) if at > now => wait = Some(at - now),
            (Some(_), Some(since)) if now < since + STALL => wait = Some(since + STALL - now),
            (Some(_), _) => {
                // Look again at once: what comes next may have changed.
                if self.draw(now)? {
                    return Ok(Some(Duration::ZERO));
                }
                // Both buffers are held; their release wakes the loop.
            }
            (None, _) => {}
        }

        let region = logic::input_region(self.island.hit_region());
        if let Some(window) = self.window.as_mut() {
            if window.set_region(&self.compositor, region) {
                window.layer.commit();
            }
        }
        Ok(wait)
    }

    fn read_placement(&mut self) {
        self.placement = self.island.placement();
        let needed = self.placement.watch_fullscreen || self.placement.display == Display::Pointer;
        if needed && !self.toplevels_tried {
            self.toplevels_tried = true;
            self.toplevels = Toplevels::bind(&self.registry, &self.qh);
        }
    }

    fn live(&self, output: &wl_output::WlOutput) -> bool {
        self.outputs.outputs().any(|o| &o == output)
    }

    /// The output the surface is on, as far as known.
    fn island_output(&self) -> Option<wl_output::WlOutput> {
        let window = self.window.as_ref()?;
        let known = window.entered.last().or(window.requested.as_ref());
        if let Some(output) = known.filter(|o| self.live(o)) {
            return Some(output.clone());
        }
        let mut all = self.outputs.outputs();
        all.next().filter(|_| all.next().is_none())
    }

    fn report_cover(&mut self) {
        let covered = match &self.toplevels {
            Some(toplevels) if self.placement.watch_fullscreen => {
                // Between two surfaces the last answer stands.
                let Some(output) = self.island_output() else {
                    return;
                };
                self.covering = logic::covering(&toplevels.seen(), &output, self.covering.as_ref());
                self.covering.is_some()
            }
            _ => {
                self.covering = None;
                false
            }
        };
        if covered != self.covered {
            self.covered = covered;
            self.island.set_covered(covered, Instant::now());
        }
    }

    fn wanted_layer(&self) -> Layer {
        let watch = self.placement.watch_fullscreen;
        if logic::yields_to_fullscreen(watch, self.toplevels.is_some()) {
            Layer::Top
        } else {
            Layer::Overlay
        }
    }

    /// Brings the surface in line with the placement: changes its layer, or
    /// makes a new one for another output. True when it did the latter.
    fn replace_surface(&mut self, now: Instant) -> bool {
        let layer = self.wanted_layer();
        let several = self.outputs.outputs().nth(1).is_some();
        let island = self.island_output();
        let display = self.placement.display;
        let moved = display == Display::Pointer
            && self
                .toplevels
                .as_ref()
                .zip(island.as_ref())
                .and_then(|(t, island)| logic::follow(&t.seen(), island).cloned())
                .is_some_and(|target| self.live(&target));
        // A drag needs the surface where and as it is.
        let dragging = self.drag.active();
        let Some(window) = self.window.as_mut() else {
            return false;
        };
        if window.layer_kind != layer && window.can_change_layer() {
            window.layer.set_layer(layer);
            window.layer.commit();
            window.layer_kind = layer;
        }
        if window.display != display && !several {
            window.display = display;
        }
        let asked = window.layer_kind != layer || window.display != display;
        if dragging || (!asked && !moved) {
            return false;
        }
        // A changed setting waits only for the button; following the focus
        // also leaves a surface alone while the pointer is on it.
        let hit = self.island.hit_region();
        let held = self.mouse.pressed() || self.finger.pressed();
        if held || (!asked && (self.mouse.busy(hit) || self.finger.busy(hit))) {
            return false;
        }
        self.abort_mouse();
        self.abort_touch();
        self.window = None;
        self.window = Some(self.create_window(now));
        true
    }

    fn create_window(&mut self, now: Instant) -> Window {
        let display = self.placement.display;
        let requested = match (&self.toplevels, display) {
            (Some(toplevels), Display::Pointer) => logic::active_output(&toplevels.seen())
                .filter(|o| self.live(o))
                .cloned(),
            _ => None,
        };
        let layer_kind = self.wanted_layer();
        let surface = self.compositor.create_surface(&self.qh);
        let (fractional, viewport) = match &self.scaling {
            Some((manager, viewporter)) => {
                let fractional = manager.get_fractional_scale(&surface, &self.qh, Scaling);
                let viewport = viewporter.get_viewport(&surface, &self.qh, Scaling);
                viewport.set_destination(WINDOW_WIDTH as i32, WINDOW_HEIGHT as i32);
                (Some(fractional), Some(viewport))
            }
            None => (None, None),
        };
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            surface,
            layer_kind,
            Some("livecapsule"),
            requested.as_ref(),
        );
        layer.set_anchor(Anchor::TOP);
        layer.set_size(WINDOW_WIDTH as u32, WINDOW_HEIGHT as u32);
        // -1 overlaps panels and reserves nothing.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let mut window = Window {
            fractional,
            viewport,
            layer,
            buffers: [None, None],
            created: now,
            scale: 1.0,
            configured: false,
            redraw: true,
            frame_pending: None,
            region: None,
            layer_kind,
            display,
            requested,
            entered: Vec::new(),
        };
        window.set_region(
            &self.compositor,
            logic::input_region(self.island.hit_region()),
        );
        window.layer.commit();
        window
    }

    /// Returns false when the compositor still holds both buffers.
    fn draw(&mut self, now: Instant) -> Result<bool, String> {
        let Some(window) = self.window.as_mut() else {
            return Ok(false);
        };
        let (width, height) = logic::buffer_size(window.scale);
        let length = width as usize * height as usize * 4;
        let pool = &mut self.pool;
        let Some(index) = window.buffers.iter().position(|buffer| match buffer {
            Some(buffer) => pool.canvas(buffer).is_some(),
            None => true,
        }) else {
            return Ok(false);
        };
        let slot = &mut window.buffers[index];
        if slot.is_none() {
            let (buffer, _) = pool
                .create_buffer(
                    width as i32,
                    height as i32,
                    width as i32 * 4,
                    wl_shm::Format::Argb8888,
                )
                .map_err(describe("allocate a buffer"))?;
            *slot = Some(buffer);
        }
        let Some(buffer) = slot else {
            return Ok(false);
        };
        let Some(pixels) = pool
            .canvas(buffer)
            .and_then(|memory| memory.get_mut(..length))
        else {
            return Ok(false);
        };
        self.island.draw(
            &mut Canvas {
                width,
                height,
                scale: window.scale as f32,
                pixels,
            },
            now,
        );
        logic::rgba_to_bgra(pixels);

        let surface = window.layer.wl_surface().clone();
        if let Err(error) = buffer.attach_to(&surface) {
            log::warn!("could not attach a buffer: {error}");
            window.buffers[index] = None;
            return Ok(false);
        }
        if window.viewport.is_none() && surface.version() >= 3 {
            surface.set_buffer_scale(window.scale as i32);
        }
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, width as i32, height as i32);
        } else {
            surface.damage(0, 0, WINDOW_WIDTH as i32, WINDOW_HEIGHT as i32);
        }
        // A callback still outstanding from a hidden surface is enough.
        if window.frame_pending.is_none() {
            surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        }
        window.frame_pending = Some(now);
        window.redraw = false;
        window.set_region(
            &self.compositor,
            logic::input_region(self.island.hit_region()),
        );
        window.layer.commit();
        Ok(true)
    }

    fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.window
            .as_ref()
            .is_some_and(|window| window.layer.wl_surface() == surface)
    }

    fn send(&mut self, events: impl IntoIterator<Item = PointerEvent>) {
        for event in events {
            self.island.pointer(event, Instant::now());
        }
    }

    fn abort_mouse(&mut self) {
        let events = self.mouse.abort();
        self.send(events);
    }

    fn abort_touch(&mut self) {
        self.finger_id = None;
        let events = self.finger.abort();
        self.send(events);
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(window) = self.window.take_if(|window| &window.layer == layer) else {
            return;
        };
        let now = Instant::now();
        self.retry_at = now + self.backoff.next(now - window.created);
        self.abort_mouse();
        self.abort_touch();
        self.abort_drags();
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        // The suggested size is ignored: the island's window never resizes.
        if let Some(window) = self.window.as_mut().filter(|w| &w.layer == layer) {
            window.configured = true;
            window.redraw = true;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // With fractional scaling the preferred scale event is authoritative.
        if let Some(window) = self.window.as_mut() {
            if window.layer.wl_surface() == surface
                && window.viewport.is_none()
                && surface.version() >= 3
            {
                window.set_scale(f64::from(factor));
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(window) = self.window.as_mut() {
            if window.layer.wl_surface() == surface {
                window.frame_pending = None;
            }
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some(window) = self.window.as_mut() {
            if window.layer.wl_surface() == surface {
                window.entered.push(output.clone());
            }
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some(window) = self.window.as_mut() {
            if window.layer.wl_surface() == surface {
                window.entered.retain(|o| o != output);
            }
        }
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        // A monitor came back: no reason to sit out the backoff.
        self.retry_at = Instant::now();
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        self.drag.add_seat(qh, &seat);
        match capability {
            Capability::Pointer => {
                let cursor = self.compositor.create_surface(qh);
                match self.seats.get_pointer_with_theme::<Self, ()>(
                    qh,
                    &seat,
                    self.shm.wl_shm(),
                    cursor,
                    ThemeSpec::System,
                ) {
                    Ok(pointer) => self.pointers.push((seat, pointer)),
                    Err(error) => log::warn!("could not use the pointer: {error}"),
                }
            }
            Capability::Touch => match self.seats.get_touch(qh, &seat) {
                Ok(touch) => self.touches.push((seat, touch)),
                Err(error) => log::warn!("could not use the touchscreen: {error}"),
            },
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer => {
                // Dropping a themed pointer releases it.
                self.pointers.retain(|(owner, _)| owner != &seat);
                self.abort_mouse();
                self.abort_drags();
            }
            Capability::Touch => {
                self.touches.retain(|(owner, touch)| {
                    if owner == &seat && touch.version() >= 3 {
                        touch.release();
                    }
                    owner != &seat
                });
                self.abort_touch();
                self.abort_drags();
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, conn: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.remove_capability(conn, qh, seat.clone(), Capability::Pointer);
        self.remove_capability(conn, qh, seat.clone(), Capability::Touch);
        self.drag.remove_seat(&seat);
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[SeatPointerEvent],
    ) {
        for event in events {
            if !self.owns(&event.surface) {
                continue;
            }
            let (x, y) = (event.position.0 as f32, event.position.1 as f32);
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some((_, themed)) =
                        self.pointers.iter().find(|(_, p)| p.pointer() == pointer)
                    {
                        if let Err(error) = themed.set_cursor(conn, CursorIcon::Default) {
                            log::debug!("could not set the cursor: {error}");
                        }
                    }
                    let events = self.mouse.enter(x, y);
                    self.send(events);
                }
                PointerEventKind::Motion { .. } => {
                    let event = self.mouse.motion(x, y);
                    self.send([event]);
                    if self.mouse.pressed() {
                        self.ask_for_drag(None);
                    }
                }
                PointerEventKind::Leave { .. } => {
                    self.pointer_taken();
                    let event = self.mouse.leave();
                    self.send(event);
                }
                PointerEventKind::Press {
                    button: BTN_LEFT,
                    serial,
                    ..
                } => {
                    self.pointer_returned();
                    let seat = self.pointers.iter().find(|(_, p)| p.pointer() == pointer);
                    self.drag.mouse_press = seat.map(|(seat, _)| Press {
                        seat: seat.clone(),
                        serial,
                    });
                    let event = self.mouse.press(x, y);
                    self.send([event]);
                }
                PointerEventKind::Release {
                    button: BTN_LEFT, ..
                } => {
                    self.pointer_returned();
                    let up = self.mouse.release(x, y);
                    self.send(up);
                    let left = self.mouse.settle(self.island.hit_region());
                    self.send(left);
                }
                _ => {}
            }
        }
    }
}

impl TouchHandler for App {
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        touch: &wl_touch::WlTouch,
        serial: u32,
        _: u32,
        surface: wl_surface::WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        self.finger_returned(id);
        if self.finger_id.is_some() || !self.owns(&surface) {
            return;
        }
        self.finger_id = Some(id);
        let seat = self.touches.iter().find(|(_, t)| t == touch);
        self.drag.finger_press = seat.map(|(seat, _)| Press {
            seat: seat.clone(),
            serial,
        });
        let (x, y) = (position.0 as f32, position.1 as f32);
        let mut events = self.finger.enter(x, y);
        events.push(self.finger.press(x, y));
        self.send(events);
    }

    fn up(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        _: u32,
        id: i32,
    ) {
        self.finger_returned(id);
        if self.finger_id != Some(id) {
            return;
        }
        self.finger_id = None;
        let (x, y) = self.finger.position();
        let up = self.finger.release(x, y);
        self.send(up);
        self.finger.lift();
        let left = self.finger.settle(self.island.hit_region());
        self.send(left);
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        id: i32,
        position: (f64, f64),
    ) {
        if self.finger_id == Some(id) {
            let event = self.finger.motion(position.0 as f32, position.1 as f32);
            self.send([event]);
            if self.finger.pressed() {
                self.ask_for_drag(Some(id));
            }
        }
    }

    fn shape(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
        _: f64,
    ) {
    }

    fn orientation(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
    ) {
    }

    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {
        self.abort_touch();
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

/// Marks the scaling objects, for which SCTK has no handlers of its own.
struct Scaling;

impl Dispatch2<WpFractionalScaleV1, App> for Scaling {
    fn event(
        &self,
        app: &mut App,
        proxy: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = event else {
            return;
        };
        if let Some(window) = app.window.as_mut() {
            if window.fractional.as_ref() == Some(proxy) {
                window.set_scale(f64::from(scale) / 120.0);
            }
        }
    }
}

impl Dispatch2<WpFractionalScaleManagerV1, App> for Scaling {
    fn event(
        &self,
        _: &mut App,
        _: &WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpViewporter, App> for Scaling {
    fn event(
        &self,
        _: &mut App,
        _: &WpViewporter,
        _: wp_viewporter::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpViewport, App> for Scaling {
    fn event(
        &self,
        _: &mut App,
        _: &WpViewport,
        _: wp_viewport::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
