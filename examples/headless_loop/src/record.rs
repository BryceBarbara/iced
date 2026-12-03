//! The trace file: one line per loop step. The windowed run's file is also the
//! recording the sim replays, so window events and keyboard input are written
//! in full and parsed back here.
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::time::Instant;
use iced_winit::core;
use iced_winit::trace::Trace;
use iced_winit::winit;

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{
    DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase,
    WindowEvent,
};

use std::fs::File;
use std::io::{LineWriter, Write};
use std::sync::{Mutex, OnceLock};

static OUT: Mutex<Option<LineWriter<File>>> = Mutex::new(None);
static START: OnceLock<(Instant, fn() -> Instant)> = OnceLock::new();

pub fn start(path: &str, clock: fn() -> Instant) {
    let _ = START.set((clock(), clock));
    *OUT.lock().unwrap() =
        Some(LineWriter::new(File::create(path).expect("create trace")));
}

fn micros() -> u128 {
    let (start, clock) = START.get().expect("started");
    clock().saturating_duration_since(*start).as_micros()
}

pub fn id(id: &core::window::Id) -> String {
    format!("{id:?}").replace(' ', "")
}

pub fn hook(trace: &Trace<'_>) {
    let line = match trace {
        Trace::Wake { cause } => format!("W {cause} {}", micros()),
        Trace::Window { id: i, event } => format!("E {} {}", id(i), window_event(event)),
        Trace::Input { id: i, event } => format!("I {} {}", id(i), core_event(event)),
        Trace::Batch { id: i, events } => format!("B {} {events}", id(i)),
        Trace::Update { messages } => format!("U {messages}"),
        Trace::View(i) => format!("V {}", id(i)),
        Trace::Relayout(i) => format!("L {}", id(i)),
        Trace::Draw(i) => format!("D {}", id(i)),
        Trace::Present(i) => format!("P {}", id(i)),
    };

    if let Some(out) = OUT.lock().unwrap().as_mut() {
        writeln!(out, "{line}").expect("write trace");
    }
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> String {
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect();
    String::from_utf8(bytes).expect("utf8")
}

fn window_event(event: &WindowEvent) -> String {
    match event {
        WindowEvent::Resized(s) => format!("Resized {} {}", s.width, s.height),
        WindowEvent::Moved(p) => format!("Moved {} {}", p.x, p.y),
        WindowEvent::Focused(b) => format!("Focused {b}"),
        WindowEvent::Occluded(b) => format!("Occluded {b}"),
        WindowEvent::CursorMoved { position, .. } => {
            format!("CursorMoved {} {}", position.x, position.y)
        }
        WindowEvent::CursorEntered { .. } => "CursorEntered".into(),
        WindowEvent::CursorLeft { .. } => "CursorLeft".into(),
        WindowEvent::MouseInput { state, button, .. } => {
            format!("MouseInput {state:?} {button:?}")
        }
        WindowEvent::MouseWheel { delta, phase, .. } => match delta {
            MouseScrollDelta::LineDelta(x, y) => format!("Wheel L {x} {y} {phase:?}"),
            MouseScrollDelta::PixelDelta(p) => format!("Wheel P {} {} {phase:?}", p.x, p.y),
        },
        WindowEvent::ModifiersChanged(m) => format!("Modifiers {}", m.state().bits()),
        WindowEvent::KeyboardInput { .. } => "KeyboardInput".into(),
        WindowEvent::ThemeChanged(t) => format!("ThemeChanged {t:?}"),
        WindowEvent::CloseRequested => "CloseRequested".into(),
        WindowEvent::Destroyed => "Destroyed".into(),
        WindowEvent::RedrawRequested => "RedrawRequested".into(),
        WindowEvent::Ime(Ime::Enabled) => "Ime Enabled".into(),
        WindowEvent::Ime(Ime::Disabled) => "Ime Disabled".into(),
        WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
            format!("ScaleFactorChanged {scale_factor}")
        }
        other => format!("Other {}", format!("{other:?}").replace(' ', "")),
    }
}

/// Rebuilds a recorded window event, or says why it cannot be built.
pub fn parse_window_event(s: &str) -> Result<WindowEvent, String> {
    let w: Vec<&str> = s.split(' ').collect();
    let f = |i: usize| -> f64 { w[i].parse().expect("f64") };
    let device_id = DeviceId::dummy();

    Ok(match w[0] {
        "Resized" => WindowEvent::Resized(PhysicalSize::new(f(1) as u32, f(2) as u32)),
        "Moved" => WindowEvent::Moved(PhysicalPosition::new(f(1) as i32, f(2) as i32)),
        "Focused" => WindowEvent::Focused(w[1] == "true"),
        "Occluded" => WindowEvent::Occluded(w[1] == "true"),
        "CursorMoved" => WindowEvent::CursorMoved {
            device_id,
            position: PhysicalPosition::new(f(1), f(2)),
        },
        "CursorEntered" => WindowEvent::CursorEntered { device_id },
        "CursorLeft" => WindowEvent::CursorLeft { device_id },
        "MouseInput" => WindowEvent::MouseInput {
            device_id,
            state: if w[1] == "Pressed" { ElementState::Pressed } else { ElementState::Released },
            button: match w[2] {
                "Left" => MouseButton::Left,
                "Right" => MouseButton::Right,
                "Middle" => MouseButton::Middle,
                other => return Err(format!("mouse button {other}")),
            },
        },
        "Wheel" => WindowEvent::MouseWheel {
            device_id,
            delta: if w[1] == "L" {
                MouseScrollDelta::LineDelta(f(2) as f32, f(3) as f32)
            } else {
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(f(2), f(3)))
            },
            phase: match w[4] {
                "Started" => TouchPhase::Started,
                "Moved" => TouchPhase::Moved,
                "Ended" => TouchPhase::Ended,
                _ => TouchPhase::Cancelled,
            },
        },
        "Modifiers" => WindowEvent::ModifiersChanged(
            winit::keyboard::ModifiersState::from_bits_truncate(w[1].parse().expect("bits"))
                .into(),
        ),
        "ThemeChanged" => WindowEvent::ThemeChanged(if w[1] == "Dark" {
            winit::window::Theme::Dark
        } else {
            winit::window::Theme::Light
        }),
        "CloseRequested" => WindowEvent::CloseRequested,
        "Destroyed" => WindowEvent::Destroyed,
        "RedrawRequested" => WindowEvent::RedrawRequested,
        "Ime" if w[1] == "Enabled" => WindowEvent::Ime(Ime::Enabled),
        "Ime" if w[1] == "Disabled" => WindowEvent::Ime(Ime::Disabled),
        _ => return Err(format!("unconstructible: {s}")),
    })
}

fn key_s(key: &Key) -> String {
    match key {
        Key::Named(named) => format!("N:{named:?}"),
        Key::Character(c) => format!("C:{}", hex(c)),
        Key::Unidentified => "U".into(),
    }
}

fn parse_key(s: &str) -> Key {
    use key::Named as N;

    if let Some(c) = s.strip_prefix("C:") {
        return Key::Character(unhex(c).into());
    }

    Key::Named(match s.strip_prefix("N:") {
        Some("ArrowUp") => N::ArrowUp,
        Some("ArrowDown") => N::ArrowDown,
        Some("ArrowLeft") => N::ArrowLeft,
        Some("ArrowRight") => N::ArrowRight,
        Some("Escape") => N::Escape,
        Some("Enter") => N::Enter,
        Some("Tab") => N::Tab,
        Some("Backspace") => N::Backspace,
        Some("Shift") => N::Shift,
        Some("Control") => N::Control,
        Some("Space") => N::Space,
        _ => return Key::Unidentified,
    })
}

fn location(s: &str) -> Location {
    match s {
        "Left" => Location::Left,
        "Right" => Location::Right,
        "Numpad" => Location::Numpad,
        _ => Location::Standard,
    }
}

/// Keyboard events are written in full but for the physical key, which the
/// replay leaves unidentified; anything else is its `Debug`.
fn core_event(event: &core::Event) -> String {
    match event {
        core::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            location,
            modifiers,
            text,
            repeat,
            ..
        }) => format!(
            "KeyPressed {} {} {location:?} {} {} {repeat}",
            key_s(key),
            key_s(modified_key),
            modifiers.bits(),
            text.as_deref().map(hex).unwrap_or_else(|| "-".into()),
        ),
        core::Event::Keyboard(keyboard::Event::KeyReleased {
            key,
            modified_key,
            location,
            modifiers,
            ..
        }) => format!(
            "KeyReleased {} {} {location:?} {}",
            key_s(key),
            key_s(modified_key),
            modifiers.bits()
        ),
        other => format!("{other:?}").replace(' ', ""),
    }
}

/// Rebuilds a recorded keyboard event for `Event::Inject`.
pub fn parse_key_event(s: &str) -> Option<core::Event> {
    let w: Vec<&str> = s.split(' ').collect();
    let physical_key = key::Physical::Unidentified(key::NativeCode::Unidentified);
    let modifiers = Modifiers::from_bits_truncate(w[4].parse().expect("bits"));

    let event = match w[0] {
        "KeyPressed" => keyboard::Event::KeyPressed {
            key: parse_key(w[1]),
            modified_key: parse_key(w[2]),
            physical_key,
            location: location(w[3]),
            modifiers,
            text: (w[5] != "-").then(|| unhex(w[5]).into()),
            repeat: w[6] == "true",
        },
        "KeyReleased" => keyboard::Event::KeyReleased {
            key: parse_key(w[1]),
            modified_key: parse_key(w[2]),
            physical_key,
            location: location(w[3]),
            modifiers,
        },
        _ => return None,
    };

    Some(core::Event::Keyboard(event))
}
