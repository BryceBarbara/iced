//! The simulated host: drives the fork's `run_instance` future the way the
//! winit `Runner::process_event` does (send an event, poll with a no-op waker,
//! drain `Control`), with no real window, a single-thread executor and a
//! virtual clock. It replays a windowed recording: input, wake causes and their
//! times come from the recording; everything the loop asks for (windows,
//! redraws, proxy actions) comes from the loop itself, and every disagreement
//! with the recording is counted.
use crate::record;
use crate::{Message, Toy};

use iced::time::{Duration, Instant};
use iced::{Color, Font, Pixels};
use iced_winit::core::{self, theme};
use iced_winit::futures::{Executor, MaybeSend, Runtime, subscription};
use iced_winit::graphics::{self, Shell, Viewport, compositor};
use iced_winit::runtime::window::raw_window_handle as rwh;
use iced_winit::runtime::{self, Action};
use iced_winit::winit;
use iced_winit::{Control, Event, EventSink, Proxy, RawWindow, clipboard, program};

use futures::channel::{mpsc, oneshot};
use futures::executor::{LocalPool, LocalSpawner};
use futures::task::{Context, LocalSpawnExt, Poll, noop_waker_ref};

use winit::dpi::{PhysicalPosition, PhysicalSize, Position, Size};
use winit::error::{ExternalError, NotSupportedError};
use winit::event::StartCause;
use winit::monitor::MonitorHandle;
use winit::window::{
    Cursor, Fullscreen, Icon, ImePurpose, ResizeDirection, Theme, UserAttentionType,
    WindowId, WindowLevel,
};

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// --- clock
static BASE: OnceLock<Instant> = OnceLock::new();
static OFFSET_US: AtomicU64 = AtomicU64::new(0);

fn virtual_now() -> Instant {
    *BASE.get().expect("base") + Duration::from_micros(OFFSET_US.load(Ordering::Relaxed))
}

// --- executor: one thread, run until stalled after each step
thread_local! {
    static POOL: RefCell<LocalPool> = RefCell::new(LocalPool::new());
    static SPAWNER: LocalSpawner = POOL.with(|pool| pool.borrow().spawner());
}

pub struct SimExecutor(LocalSpawner);

impl Executor for SimExecutor {
    fn new() -> Result<Self, futures::io::Error> {
        Ok(Self(SPAWNER.with(Clone::clone)))
    }

    fn spawn(&self, future: impl Future<Output = ()> + MaybeSend + 'static) {
        self.0.spawn_local(future).expect("spawn");
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        futures::executor::block_on(future)
    }
}

fn run_until_stalled() {
    POOL.with(|pool| pool.borrow_mut().run_until_stalled());
}

// --- window
#[derive(Debug)]
struct WinState {
    id: u64,
    size: PhysicalSize<u32>,
    title: String,
    visible: bool,
    maximized: bool,
    minimized: bool,
    decorated: bool,
    redraw: bool,
    ime: bool,
}

#[derive(Debug, Clone)]
pub struct SimWindow(Arc<Mutex<WinState>>);

impl SimWindow {
    fn state(&self) -> std::sync::MutexGuard<'_, WinState> {
        self.0.lock().unwrap()
    }

    fn take_redraw(&self) -> bool {
        std::mem::take(&mut self.state().redraw)
    }
}

fn refuse(what: &str) -> ! {
    panic!("sim refuses: {what} has no simulated answer")
}

impl rwh::HasWindowHandle for SimWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        Err(rwh::HandleError::NotSupported)
    }
}

impl rwh::HasDisplayHandle for SimWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Err(rwh::HandleError::NotSupported)
    }
}

impl RawWindow for SimWindow {
    fn id(&self) -> WindowId {
        WindowId::from(self.state().id)
    }
    fn theme(&self) -> Option<Theme> {
        None
    }
    fn set_theme(&self, _theme: Option<Theme>) {}
    fn set_title(&self, title: &str) {
        self.state().title = title.to_owned();
    }
    fn request_redraw(&self) {
        self.state().redraw = true;
    }
    fn pre_present_notify(&self) {}
    fn inner_size(&self) -> PhysicalSize<u32> {
        self.state().size
    }
    fn scale_factor(&self) -> f64 {
        1.0
    }
    fn outer_position(&self) -> Result<PhysicalPosition<i32>, NotSupportedError> {
        Ok(PhysicalPosition::new(0, 0))
    }
    fn request_inner_size<S: Into<Size>>(&self, size: S) -> Option<PhysicalSize<u32>> {
        let size = size.into().to_physical(1.0);
        self.state().size = size;
        Some(size)
    }
    fn set_min_inner_size<S: Into<Size>>(&self, _min_size: Option<S>) {}
    fn set_max_inner_size<S: Into<Size>>(&self, _max_size: Option<S>) {}
    fn set_resize_increments<S: Into<Size>>(&self, _increments: Option<S>) {}
    fn set_outer_position<P: Into<Position>>(&self, _position: P) {}
    fn set_resizable(&self, _resizable: bool) {}
    fn is_maximized(&self) -> bool {
        self.state().maximized
    }
    fn set_maximized(&self, maximized: bool) {
        self.state().maximized = maximized;
    }
    fn is_minimized(&self) -> Option<bool> {
        Some(self.state().minimized)
    }
    fn set_minimized(&self, minimized: bool) {
        self.state().minimized = minimized;
    }
    fn is_visible(&self) -> Option<bool> {
        Some(self.state().visible)
    }
    fn set_visible(&self, visible: bool) {
        self.state().visible = visible;
    }
    fn fullscreen(&self) -> Option<Fullscreen> {
        None
    }
    fn set_fullscreen(&self, fullscreen: Option<Fullscreen>) {
        if fullscreen.is_some() {
            refuse("fullscreen");
        }
    }
    fn current_monitor(&self) -> Option<MonitorHandle> {
        None
    }
    fn is_decorated(&self) -> bool {
        self.state().decorated
    }
    fn set_decorations(&self, decorations: bool) {
        self.state().decorated = decorations;
    }
    fn set_window_level(&self, _level: WindowLevel) {}
    fn set_window_icon(&self, _window_icon: Option<Icon>) {}
    fn focus_window(&self) {}
    fn request_user_attention(&self, _request_type: Option<UserAttentionType>) {}
    fn show_window_menu(&self, _position: impl Into<Position>) {}
    fn drag_window(&self) -> Result<(), ExternalError> {
        refuse("drag")
    }
    fn drag_resize_window(&self, _direction: ResizeDirection) -> Result<(), ExternalError> {
        refuse("drag_resize")
    }
    fn set_cursor_hittest(&self, _hittest: bool) -> Result<(), ExternalError> {
        Ok(())
    }
    fn set_cursor(&self, _cursor: impl Into<Cursor>) {}
    fn set_cursor_visible(&self, _visible: bool) {}
    fn set_ime_allowed(&self, allowed: bool) {
        self.state().ime = allowed;
    }
    fn set_ime_cursor_area<P: Into<Position>, S: Into<Size>>(&self, _position: P, _size: S) {}
    fn set_ime_purpose(&self, _purpose: ImePurpose) {}
}

#[derive(Debug, Clone)]
pub struct SimDisplay;

impl rwh::HasDisplayHandle for SimDisplay {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Err(rwh::HandleError::NotSupported)
    }
}

// --- compositor: Surface = (), present is a no-op
pub struct SimCompositor;

impl compositor::Compositor for SimCompositor {
    type Renderer = iced::Renderer;
    type Surface = ();

    async fn with_backend(
        _settings: graphics::Settings,
        _display: impl compositor::Display + Clone,
        _window: impl compositor::Window + Clone,
        _shell: Shell,
        _backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        Ok(Self)
    }

    fn create_renderer(&self) -> Self::Renderer {
        iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(16.0))
    }

    fn create_surface<W: compositor::Window + Clone>(&mut self, _w: W, _width: u32, _height: u32) {}

    fn configure_surface(&mut self, _surface: &mut (), _width: u32, _height: u32) {}

    fn information(&self) -> compositor::Information {
        compositor::Information {
            adapter: "sim".into(),
            backend: "sim".into(),
        }
    }

    fn present(
        &mut self,
        _renderer: &mut Self::Renderer,
        _surface: &mut (),
        _viewport: &Viewport,
        _background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        on_pre_present();
        Ok(())
    }

    fn screenshot(&mut self, _r: &mut Self::Renderer, _v: &Viewport, _bg: Color) -> Vec<u8> {
        Vec::new()
    }
}

// --- clipboard
pub struct SimClipboard {
    window: Option<WindowId>,
    contents: Option<String>,
}

impl core::Clipboard for SimClipboard {
    fn read(&self, _kind: core::clipboard::Kind) -> Option<String> {
        self.contents.clone()
    }

    fn write(&mut self, _kind: core::clipboard::Kind, contents: String) {
        self.contents = Some(contents);
    }
}

impl clipboard::Connect<SimWindow> for SimClipboard {
    fn connect(window: SimWindow) -> Self {
        Self { window: Some(window.id()), contents: None }
    }

    fn unconnected() -> Self {
        Self { window: None, contents: None }
    }

    fn window_id(&self) -> Option<WindowId> {
        self.window
    }
}

// --- proxy sink: the actions the loop sends itself, in order
#[derive(Clone, Default)]
pub struct SimSink(Arc<Mutex<VecDeque<Action<Message>>>>);

impl fmt::Debug for SimSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SimSink({})", self.0.lock().unwrap().len())
    }
}

impl EventSink<Message> for SimSink {
    fn send_event(&self, action: Action<Message>) {
        self.0.lock().unwrap().push_back(action);
    }
}

// --- the host
type SimEvent = Event<Action<Message>, SimWindow>;

struct Host<F> {
    instance: Pin<Box<F>>,
    sender: mpsc::UnboundedSender<SimEvent>,
    receiver: mpsc::UnboundedReceiver<Control>,
    windows: BTreeMap<String, (core::window::Id, SimWindow)>,
    next_raw: u64,
    exiting: bool,
    polls: u64,
}

impl<F: Future<Output = ()>> Host<F> {
    /// `Runner::process_event`, line for line, minus the platform.
    fn process_event(&mut self, event: SimEvent) {
        if self.exiting {
            return;
        }

        self.sender.unbounded_send(event).expect("Send event");
        let mut context = Context::from_waker(noop_waker_ref());

        loop {
            self.polls += 1;

            match self.instance.as_mut().poll(&mut context) {
                Poll::Pending => match self.receiver.try_next() {
                    Ok(Some(control)) => match control {
                        Control::ChangeFlow(_flow) => {}
                        Control::CreateWindow { id, settings, title, scale_factor, on_open, .. } => {
                            self.next_raw += 1;
                            let size = PhysicalSize::new(
                                (settings.size.width * scale_factor).round() as u32,
                                (settings.size.height * scale_factor).round() as u32,
                            );
                            let window = SimWindow(Arc::new(Mutex::new(WinState {
                                id: self.next_raw,
                                size,
                                title,
                                visible: false,
                                maximized: false,
                                minimized: false,
                                decorated: settings.decorations,
                                redraw: false,
                                ime: false,
                            })));
                            let _ = self.windows.insert(record::id(&id), (id, window.clone()));

                            self.process_event(Event::WindowCreated {
                                id,
                                window,
                                exit_on_close_request: settings.exit_on_close_request,
                                make_visible: settings.visible,
                                on_open,
                            });
                        }
                        Control::Exit => {
                            self.process_event(Event::Exit);
                            self.exiting = true;
                            break;
                        }
                        Control::Crash(error) => panic!("crash: {error}"),
                        Control::SetAutomaticWindowTabbing(_) => {}
                    },
                    _ => break,
                },
                Poll::Ready(()) => {
                    self.exiting = true;
                    break;
                }
            }
        }
    }

    fn window_event(&mut self, window: &SimWindow, event: winit::event::WindowEvent) {
        self.process_event(Event::EventLoopAwakened(winit::event::Event::WindowEvent {
            window_id: window.id(),
            event,
        }));
    }
}

struct Wake {
    cause: String,
    micros: u64,
    lines: Vec<String>,
}

fn parse(recording: &str) -> Vec<Wake> {
    let text = std::fs::read_to_string(recording).expect("read recording");
    let mut wakes: Vec<Wake> = Vec::new();

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("W ") {
            let (cause, micros) = rest.split_once(' ').expect("wake");
            wakes.push(Wake {
                cause: cause.to_owned(),
                micros: micros.parse().expect("micros"),
                lines: Vec::new(),
            });
        } else if let Some(wake) = wakes.last_mut() {
            wake.lines.push(line.to_owned());
        }
    }

    wakes
}

/// The first `prefix` line of a wake, split into its window id and the rest.
fn line<'a>(wake: &'a Wake, prefix: &str) -> Option<(&'a str, &'a str)> {
    wake.lines.iter().find_map(|l| l.strip_prefix(prefix)?.split_once(' '))
}

pub fn run(recording: &str, out: &str) {
    let _ = BASE.set(Instant::now());
    core::time::set_clock(virtual_now);
    record::start(out, virtual_now);
    iced_winit::trace::set_hook(Some(record::hook));

    let wakes = parse(recording);

    // `iced_winit::run`'s preamble, with the sim's executor and sink.
    let sink = SimSink::default();
    let (proxy, worker) = Proxy::new(sink.clone());
    let executor = SimExecutor::new().expect("executor");
    executor.spawn(worker);
    let mut runtime = Runtime::new(executor, proxy.clone());

    let (program, task) = runtime.enter(|| program::Instance::new(Toy));

    if let Some(stream) = runtime::task::into_stream(task) {
        runtime.run(stream);
    }

    runtime.track(subscription::into_recipes(
        runtime.enter(|| program.subscription().map(Action::Output)),
    ));

    let (event_sender, event_receiver) = mpsc::unbounded();
    let (control_sender, control_receiver) = mpsc::unbounded();
    let (_theme_sender, theme_receiver) = oneshot::channel();

    let instance = Box::pin(iced_winit::run_instance::<
        Toy,
        SimExecutor,
        SimWindow,
        SimCompositor,
        SimClipboard,
        SimDisplay,
    >(
        program,
        runtime,
        proxy,
        event_receiver,
        control_sender,
        SimDisplay,
        true,
        graphics::Settings::default(),
        Vec::new(),
        theme_receiver,
        virtual_now,
        Some(theme::Mode::None),
    ));

    let mut host = Host {
        instance,
        sender: event_sender,
        receiver: control_receiver,
        windows: BTreeMap::new(),
        next_raw: 0,
        exiting: false,
        polls: 0,
    };

    let mut divergences: Vec<String> = Vec::new();
    let mut steps = 0u64;
    let started = std::time::Instant::now();

    for (n, wake) in wakes.iter().enumerate() {
        OFFSET_US.store(wake.micros, Ordering::Relaxed);
        let awakened = |event| Event::EventLoopAwakened(event);
        steps += 1;

        match wake.cause.as_str() {
            "init" => host.process_event(awakened(winit::event::Event::NewEvents(StartCause::Init))),
            "resume" => host.process_event(awakened(winit::event::Event::NewEvents(
                StartCause::ResumeTimeReached {
                    start: virtual_now(),
                    requested_resume: virtual_now(),
                },
            ))),
            "wait_cancelled" => host.process_event(awakened(winit::event::Event::NewEvents(
                StartCause::WaitCancelled { start: virtual_now(), requested_resume: None },
            ))),
            "poll" => host.process_event(awakened(winit::event::Event::NewEvents(StartCause::Poll))),
            "about_to_wait" => host.process_event(awakened(winit::event::Event::AboutToWait)),
            "user" => {
                let next = sink.0.lock().unwrap().pop_front();

                match next {
                    Some(action) => host.process_event(awakened(winit::event::Event::UserEvent(action))),
                    None => divergences.push(format!("wake {n}: recorded user event, none queued")),
                }
            }
            "redraw" => {
                let Some((id, _)) = line(wake, "E ") else {
                    divergences.push(format!("wake {n}: redraw for an unknown window"));
                    continue;
                };
                let (_, window) = host.windows[id].clone();

                if !window.take_redraw() {
                    divergences.push(format!("wake {n}: redraw the sim never requested ({id})"));
                }

                host.window_event(&window, winit::event::WindowEvent::RedrawRequested);
            }
            "window" => {
                let Some((id, event)) = line(wake, "E ") else {
                    divergences.push(format!("wake {n}: window event for an unknown window"));
                    continue;
                };
                let (id, window) = host.windows[id].clone();

                if event == "KeyboardInput" {
                    // winit cannot build a `KeyEvent`: inject the converted event.
                    if let Some(input) = line(wake, "I ").and_then(|(_, e)| record::parse_key_event(e)) {
                        host.process_event(Event::Inject { id, event: input });
                    } else {
                        divergences.push(format!("wake {n}: keyboard input without a key event"));
                    }
                } else {
                    match record::parse_window_event(event) {
                        Ok(event) => host.window_event(&window, event),
                        Err(reason) => divergences.push(format!("wake {n}: refused, {reason}")),
                    }
                }
            }
            // The host makes these itself, while it drains `Control`.
            "created" | "exit" => steps -= 1,
            other => divergences.push(format!("wake {n}: unknown cause {other}")),
        }

        run_until_stalled();
    }

    let elapsed = started.elapsed();
    let queued = sink.0.lock().unwrap().len();
    let pending: Vec<_> = host.windows.iter().filter(|(_, (_, w))| w.state().redraw).map(|(id, _)| id.clone()).collect();

    println!("steps {steps} polls {} elapsed {elapsed:?} per_step {:?}", host.polls, elapsed / steps.max(1) as u32);
    println!("exited {} queued_actions {queued} pending_redraws {pending:?}", host.exiting);
    println!("divergences {}", divergences.len());
    for d in &divergences {
        println!("  {d}");
    }
}
