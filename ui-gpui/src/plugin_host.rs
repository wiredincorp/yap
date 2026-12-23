//! Shows a plugin's own editor inside the window. The editor is a window of
//! the engine's process; this asks the engine to open it as a child of ours,
//! fit it to the space kept free for it, and move, clip or hide it.

use std::sync::mpsc::{Receiver, TryRecvError};

use gpui::{Bounds, Pixels, Window};
use serde_json::Value;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GW_CHILD, GetWindow, IsHungAppWindow,
};

use crate::ipc::{EngineClient, PluginEditorSize};
use crate::theme::window_hwnd;

/// Whether the plugin editor in our window does not respond.
pub fn editor_hangs(window: &Window) -> bool {
    let Some(ours) = window_hwnd(window) else {
        return false;
    };
    // SAFETY: plain queries, which do not wait for the editor's thread.
    unsafe {
        GetWindow(HWND(ours as *mut _), GW_CHILD)
            .is_ok_and(|child| IsHungAppWindow(child).as_bool())
    }
}

type Reply = Receiver<Result<Value, String>>;
/// Position, clip rectangle and whether it shows, in physical pixels.
type Placement = ((i32, i32), (i32, i32, i32, i32), bool);

#[derive(Default)]
pub struct PluginHost {
    active: Option<String>,
    embedding: Option<Reply>,
    fitting: Option<Reply>,
    fitted_to: Option<(i32, i32)>,
    size: Option<PluginEditorSize>,
    placed: Option<Placement>,
    pub error: Option<String>,
    /// The plugin whose editor the user moved to a window of its own.
    pub popped_out: Option<String>,
}

fn take(reply: &mut Option<Reply>) -> Option<Result<PluginEditorSize, String>> {
    let result = match reply.as_ref()?.try_recv() {
        Ok(Ok(value)) => serde_json::from_value(value).map_err(|error| error.to_string()),
        Ok(Err(error)) => Err(error),
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err("The engine stopped".into()),
    };
    *reply = None;
    Some(result)
}

impl PluginHost {
    pub fn is_opening(&self) -> bool {
        self.active.is_some() && self.size.is_none() && self.error.is_none()
    }

    /// Whether part of the editor is cut off.
    pub fn is_clipped(&self) -> bool {
        self.size.as_ref().is_some_and(|size| !size.fits)
    }

    /// The plugin changed its editor's size.
    pub fn resized(&mut self, id: &str, width: i32, height: i32) {
        if self.active.as_deref() != Some(id) {
            return;
        }
        if let Some(size) = &mut self.size {
            size.width = width;
            size.height = height;
            if self.fitted_to.is_some_and(|(w, h)| width > w || height > h) {
                self.fitted_to = None;
            }
        }
    }

    /// Forget the editor: its engine is gone, or it moved to its own window.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Lets the engine's process take the foreground, which plugins need to
    /// open menus and dialogs. Only works while our window has it.
    pub fn allow_foreground(engine_pid: Option<u32>) {
        if let Some(pid) = engine_pid {
            // SAFETY: a plain Win32 call; it fails harmlessly for a gone process.
            unsafe {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
    }

    /// Shows the editor of `wanted` in `slot`, or closes the one that is open.
    pub fn sync(
        &mut self,
        engine: &EngineClient,
        engine_pid: Option<u32>,
        window: &Window,
        wanted: Option<&str>,
        slot: Option<Bounds<Pixels>>,
        visible: bool,
    ) {
        if wanted.is_some() && self.popped_out.as_deref() == wanted {
            return;
        }
        if self.active.as_deref() != wanted {
            self.close(engine);
        }
        let (Some(id), Some(slot)) = (wanted, slot) else {
            return;
        };
        if !engine.is_connected() || self.error.is_some() {
            return;
        }
        let scale = window.scale_factor();
        let pixels = |value: Pixels| (f32::from(value) * scale).round() as i32;
        let (x, y) = (pixels(slot.origin.x), pixels(slot.origin.y));
        let space = (
            pixels(slot.size.width).max(1),
            pixels(slot.size.height).max(1),
        );
        if self.active.is_none() {
            let Some(hwnd) = window_hwnd(window) else {
                return;
            };
            Self::allow_foreground(engine_pid);
            self.active = Some(id.to_owned());
            self.embedding = Some(engine.embed_plugin_editor(id, hwnd, x, y));
        }
        match take(&mut self.embedding) {
            Some(Ok(size)) => self.size = Some(size),
            Some(Err(error)) => self.error = Some(error),
            None => {}
        }
        if let Some(Ok(size)) = take(&mut self.fitting) {
            self.size = Some(size);
        }
        let Some(size) = &self.size else {
            return;
        };
        let (width, height) = (size.width, size.height);
        if visible && self.fitting.is_none() && self.fitted_to != Some(space) {
            self.fitted_to = Some(space);
            self.fitting = Some(engine.resize_plugin_editor(id, space.0, space.1));
        }
        let at = (
            x + (space.0 - width).max(0) / 2,
            y + (space.1 - height).max(0) / 2,
        );
        // Shown once it has been fitted, so it never flashes at its own size.
        let shown = visible && (self.placed.is_some_and(|p| p.2) || self.fitting.is_none());
        let placement = (at, (x, y, space.0, space.1), shown);
        if self.placed != Some(placement) {
            self.placed = Some(placement);
            engine.place_plugin_editor(id, placement.0, placement.1, placement.2);
        }
    }

    pub fn close(&mut self, engine: &EngineClient) {
        if let Some(id) = self.active.take() {
            engine.close_embedded_plugin_editor(&id);
        }
        self.forget();
    }
}
