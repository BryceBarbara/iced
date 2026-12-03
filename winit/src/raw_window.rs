//! The window the event loop drives, as a trait.
//!
//! [`run_instance`](crate::run_instance) talks to its windows only through
//! [`RawWindow`], so a host other than winit (a deterministic simulator) can
//! run the very same loop. Every method mirrors the signature of the
//! [`winit::window::Window`] method of the same name; the winit host
//! implements it for `Arc<winit::window::Window>` by forwarding.
use crate::graphics::compositor;

use winit::dpi::{PhysicalPosition, PhysicalSize, Position, Size};
use winit::error::{ExternalError, NotSupportedError};
use winit::monitor::MonitorHandle;
use winit::window::{
    Cursor, Fullscreen, Icon, ImePurpose, ResizeDirection, Theme,
    UserAttentionType, WindowId, WindowLevel,
};

use std::sync::Arc;

/// A window driven by [`run_instance`](crate::run_instance).
///
/// Each method mirrors the [`winit::window::Window`] method of the same name.
#[allow(missing_docs)]
pub trait RawWindow: compositor::Window + Clone {
    fn id(&self) -> WindowId;
    fn theme(&self) -> Option<Theme>;
    fn set_theme(&self, theme: Option<Theme>);
    fn set_title(&self, title: &str);
    fn request_redraw(&self);
    fn pre_present_notify(&self);
    fn inner_size(&self) -> PhysicalSize<u32>;
    fn scale_factor(&self) -> f64;
    fn outer_position(&self) -> Result<PhysicalPosition<i32>, NotSupportedError>;
    fn request_inner_size<S: Into<Size>>(&self, size: S) -> Option<PhysicalSize<u32>>;
    fn set_min_inner_size<S: Into<Size>>(&self, min_size: Option<S>);
    fn set_max_inner_size<S: Into<Size>>(&self, max_size: Option<S>);
    fn set_resize_increments<S: Into<Size>>(&self, increments: Option<S>);
    fn set_outer_position<P: Into<Position>>(&self, position: P);
    fn set_resizable(&self, resizable: bool);
    fn is_maximized(&self) -> bool;
    fn set_maximized(&self, maximized: bool);
    fn is_minimized(&self) -> Option<bool>;
    fn set_minimized(&self, minimized: bool);
    fn is_visible(&self) -> Option<bool>;
    fn set_visible(&self, visible: bool);
    fn fullscreen(&self) -> Option<Fullscreen>;
    fn set_fullscreen(&self, fullscreen: Option<Fullscreen>);
    fn current_monitor(&self) -> Option<MonitorHandle>;
    fn is_decorated(&self) -> bool;
    fn set_decorations(&self, decorations: bool);
    fn set_window_level(&self, level: WindowLevel);
    fn set_window_icon(&self, window_icon: Option<Icon>);
    fn focus_window(&self);
    fn request_user_attention(&self, request_type: Option<UserAttentionType>);
    fn show_window_menu(&self, position: impl Into<Position>);
    fn drag_window(&self) -> Result<(), ExternalError>;
    fn drag_resize_window(&self, direction: ResizeDirection) -> Result<(), ExternalError>;
    fn set_cursor_hittest(&self, hittest: bool) -> Result<(), ExternalError>;
    fn set_cursor(&self, cursor: impl Into<Cursor>);
    fn set_cursor_visible(&self, visible: bool);
    fn set_ime_allowed(&self, allowed: bool);
    fn set_ime_cursor_area<P: Into<Position>, S: Into<Size>>(&self, position: P, size: S);
    fn set_ime_purpose(&self, purpose: ImePurpose);
}

/// Forwards each listed method to the inherent [`winit::window::Window`] one.
macro_rules! forward {
    ($( fn $name:ident $(<$($g:ident: $b:path),*>)? (&self $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)?; )*) => {
        $(
            fn $name $(<$($g: $b),*>)? (&self $(, $arg: $ty)*) $(-> $ret)? {
                winit::window::Window::$name(self $(, $arg)*)
            }
        )*
    };
}

impl RawWindow for Arc<winit::window::Window> {
    forward! {
        fn id(&self) -> WindowId;
        fn theme(&self) -> Option<Theme>;
        fn set_theme(&self, theme: Option<Theme>);
        fn set_title(&self, title: &str);
        fn request_redraw(&self);
        fn pre_present_notify(&self);
        fn inner_size(&self) -> PhysicalSize<u32>;
        fn scale_factor(&self) -> f64;
        fn outer_position(&self) -> Result<PhysicalPosition<i32>, NotSupportedError>;
        fn request_inner_size<S: Into<Size>>(&self, size: S) -> Option<PhysicalSize<u32>>;
        fn set_min_inner_size<S: Into<Size>>(&self, min_size: Option<S>);
        fn set_max_inner_size<S: Into<Size>>(&self, max_size: Option<S>);
        fn set_resize_increments<S: Into<Size>>(&self, increments: Option<S>);
        fn set_outer_position<P: Into<Position>>(&self, position: P);
        fn set_resizable(&self, resizable: bool);
        fn is_maximized(&self) -> bool;
        fn set_maximized(&self, maximized: bool);
        fn is_minimized(&self) -> Option<bool>;
        fn set_minimized(&self, minimized: bool);
        fn is_visible(&self) -> Option<bool>;
        fn set_visible(&self, visible: bool);
        fn fullscreen(&self) -> Option<Fullscreen>;
        fn set_fullscreen(&self, fullscreen: Option<Fullscreen>);
        fn current_monitor(&self) -> Option<MonitorHandle>;
        fn is_decorated(&self) -> bool;
        fn set_decorations(&self, decorations: bool);
        fn set_window_level(&self, level: WindowLevel);
        fn set_window_icon(&self, window_icon: Option<Icon>);
        fn focus_window(&self);
        fn request_user_attention(&self, request_type: Option<UserAttentionType>);
        fn drag_window(&self) -> Result<(), ExternalError>;
        fn drag_resize_window(&self, direction: ResizeDirection) -> Result<(), ExternalError>;
        fn set_cursor_hittest(&self, hittest: bool) -> Result<(), ExternalError>;
        fn set_cursor_visible(&self, visible: bool);
        fn set_ime_allowed(&self, allowed: bool);
        fn set_ime_cursor_area<P: Into<Position>, S: Into<Size>>(&self, position: P, size: S);
        fn set_ime_purpose(&self, purpose: ImePurpose);
    }

    fn show_window_menu(&self, position: impl Into<Position>) {
        winit::window::Window::show_window_menu(self, position);
    }

    fn set_cursor(&self, cursor: impl Into<Cursor>) {
        winit::window::Window::set_cursor(self, cursor);
    }
}
