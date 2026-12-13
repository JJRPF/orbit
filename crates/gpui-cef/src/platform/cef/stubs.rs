//! What the macOS backend has through AppKit, Metal and WebKit, and Linux has
//! no use for. Linux pages are always off-screen (`WebviewOptions::windowed`
//! has no effect there): CEF paints them into a buffer and gpui draws it, as
//! it does for a macOS page that is not windowed. So there is no native view
//! to lay out, no shared texture to copy and no second engine to host, and
//! each of these answers "none" or does nothing.

/// A shared GPU frame. CEF is not asked for them on Linux, so none exists.
#[derive(Clone)]
pub(crate) enum PixelBuffer {}

impl PixelBuffer {
    pub(crate) fn get_width(&self) -> usize {
        match *self {}
    }

    pub(crate) fn get_height(&self) -> usize {
        match *self {}
    }
}

pub(crate) mod copy {
    use super::PixelBuffer;

    pub(crate) struct SurfaceCopier;

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    impl SurfaceCopier {
        pub(crate) fn new() -> Result<Self, String> {
            Err("shared textures are not used on Linux".into())
        }

        pub(crate) fn copy(&mut self, source: &PixelBuffer) -> Result<PixelBuffer, String> {
            match *source {}
        }
    }
}

pub(crate) mod native {
    use std::ffi::c_void;

    use gpui::{Bounds, Pixels, Size, Window};

    /// There is no native view to hold.
    pub(crate) struct LooseView(());

    impl LooseView {
        pub(crate) fn hold<T>(_page: T) -> Option<Self> {
            None
        }

        pub(crate) fn dispose(self) {}
    }

    pub(crate) fn parent_view(_window: &Window) -> Option<*mut c_void> {
        None
    }

    #[derive(Clone, Copy)]
    pub(crate) struct NativeView(());

    #[allow(dead_code)]
    impl NativeView {
        pub(crate) fn wrap<T>(_page: T, _corner_radius: f32) -> Option<Self> {
            None
        }

        pub(crate) fn page_ptr(&self) -> *mut c_void {
            std::ptr::null_mut()
        }

        pub(crate) fn host_ptr(&self) -> *mut c_void {
            std::ptr::null_mut()
        }

        pub(crate) fn move_to(&mut self, _host: *mut c_void) {}

        pub(crate) fn set_corner_radius(&self, _radius: f32) {}

        pub(crate) fn set_frame(
            &self,
            _bounds: Bounds<Pixels>,
            _held: Option<Size<Pixels>>,
            _holes: &[(Bounds<Pixels>, f32, f32)],
        ) {
        }

        pub(crate) fn dispose(self) {}

        pub(crate) fn set_veiled(&self, _veiled: bool) {}

        pub(crate) fn set_hidden(&self, _hidden: bool) {}

        pub(crate) fn has_keyboard(&self) -> bool {
            false
        }

        pub(crate) fn take_keyboard(&self, _page: bool) {}
    }
}

pub(crate) mod nsapp {
    /// CEF needs nothing of the application object here.
    pub(crate) fn hold_termination() -> Result<(), &'static str> {
        Ok(())
    }

    pub(crate) fn adopt_cef_app_protocol() -> Result<(), &'static str> {
        Ok(())
    }
}

pub(crate) mod swipe {
    use std::rc::Rc;

    use super::super::shared::Shared;

    pub(crate) fn register(_shared: &Rc<Shared>) {}
}

pub(crate) mod webkit {
    use std::{ffi::c_void, rc::Rc};

    use super::super::shared::Shared;

    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    pub(crate) struct State {
        pub title: String,
        pub url: String,
        pub loading: bool,
        pub can_go_back: bool,
        pub can_go_forward: bool,
    }

    /// WebKit is macOS's own: there is no page of it here.
    #[derive(Clone, Copy)]
    pub(crate) struct WebKitPage(());

    #[allow(dead_code)]
    impl WebKitPage {
        pub(crate) fn create(
            _parent: *mut c_void,
            _size: (f64, f64),
            _url: &str,
            _page: &Rc<Shared>,
        ) -> Option<Self> {
            None
        }

        pub(crate) fn view_ptr(&self) -> *mut c_void {
            std::ptr::null_mut()
        }

        pub(crate) fn load_url(&self, _url: &str) {}

        pub(crate) fn reload(&self, _ignoring_cache: bool) {}

        pub(crate) fn stop(&self) {}

        pub(crate) fn go_back(&self) {}

        pub(crate) fn go_forward(&self) {}

        pub(crate) fn eval(&self, _script: &str) {}

        pub(crate) fn set_magnification(&self, _factor: f64) {}

        pub(crate) fn magnification(&self) -> f64 {
            1.
        }

        pub(crate) fn state(&self) -> State {
            State::default()
        }

        pub(crate) fn dispose(self) {}
    }
}
