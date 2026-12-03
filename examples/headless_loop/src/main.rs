//! A two-window toy daemon (a counter and a `text_input`) run on the real winit
//! loop (`windowed <trace>`) or replayed from a windowed trace on the simulated
//! host (`sim <recording> <trace>`). Both write the fork's loop trace.
mod record;
mod sim;

use iced::widget::{button, column, text, text_input};
use iced::{Element, Event, Subscription, Task, Theme, event, keyboard, window};
use iced_winit::program::Program;

#[derive(Debug, Clone)]
pub enum Message {
    Opened(window::Id),
    Increment,
    Input(String),
    Exit,
}

#[derive(Default)]
pub struct State {
    count: i64,
    value: String,
    windows: Vec<window::Id>,
}

pub struct Toy;

fn settings(width: f32, height: f32) -> window::Settings {
    window::Settings {
        size: iced::Size::new(width, height),
        ..window::Settings::default()
    }
}

impl Program for Toy {
    type State = State;
    type Message = Message;
    type Theme = Theme;
    type Renderer = iced::Renderer;
    type Executor = iced::executor::Default;

    fn name() -> &'static str {
        "headless_loop"
    }

    fn settings(&self) -> iced::Settings {
        iced::Settings::default()
    }

    fn window(&self) -> Option<window::Settings> {
        None
    }

    fn boot(&self) -> (State, Task<Message>) {
        let (_a, open_a) = window::open(settings(400.0, 300.0));
        let (_b, open_b) = window::open(settings(420.0, 200.0));

        (
            State::default(),
            open_a.map(Message::Opened).chain(open_b.map(Message::Opened)),
        )
    }

    fn update(&self, state: &mut State, message: Message) -> Task<Message> {
        match message {
            Message::Opened(id) => {
                state.windows.push(id);

                if state.windows.len() == 2 {
                    return iced_winit::runtime::widget::operation::focus("input");
                }
            }
            Message::Increment => state.count += 1,
            Message::Input(value) => state.value = value,
            Message::Exit => return iced_winit::runtime::exit(),
        }

        Task::none()
    }

    fn view<'a>(
        &self,
        state: &'a State,
        window: window::Id,
    ) -> Element<'a, Message, Theme, iced::Renderer> {
        if state.windows.first() == Some(&window) {
            column![
                text(format!("count {}", state.count)),
                button("+").on_press(Message::Increment),
            ]
            .into()
        } else {
            text_input("type here", &state.value)
                .id("input")
                .on_input(Message::Input)
                .into()
        }
    }

    fn subscription(&self, _state: &State) -> Subscription<Message> {
        event::listen_with(|event, _status, _window| match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                ..
            }) => match named {
                keyboard::key::Named::ArrowUp => Some(Message::Increment),
                keyboard::key::Named::Escape => Some(Message::Exit),
                _ => None,
            },
            _ => None,
        })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("windowed") => {
            record::start(&args[2], iced::time::Instant::now);
            iced_winit::trace::set_hook(Some(record::hook));
            iced_winit::run(Toy).expect("run");
        }
        Some("sim") => sim::run(&args[2], &args[3]),
        _ => eprintln!("usage: headless_loop windowed <trace> | sim <recording> <trace>"),
    }
}
