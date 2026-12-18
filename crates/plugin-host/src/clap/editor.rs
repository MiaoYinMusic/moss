//! Show and resize CLAP editors.

use super::{Main, Shared, abi::*};
use crate::{
    HostError,
    editor_window::{EditorWindow, Size, raise_foreign},
    process::KeyQueue,
};
use objc2::MainThreadMarker;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::Ordering::{Acquire, Relaxed};

pub fn size(w: u32, h: u32) -> Option<Size> {
    ((1..=16384).contains(&w) && (1..=16384).contains(&h)).then_some(Size {
        width: w as i32,
        height: h as i32,
    })
}

pub struct Editor {
    instance: Shared,
    window: Option<EditorWindow>,
    accepted: Cell<Size>,
    followed: Cell<Size>,
    /// The window has another size than the plugin, until the next chance.
    correction: Cell<Option<Size>>,
    resizable: Cell<bool>,
    shown: Cell<bool>,
}

impl Editor {
    fn open(main: &Main, keys: &'static KeyQueue) -> Result<Self, HostError> {
        let p = main.p();
        let g = p.gui().ok_or(HostError::NoEditor)?;
        let (Some(supports), Some(create), Some(_), Some(show)) =
            (g.is_api_supported, g.create, g.destroy, g.show)
        else {
            return Err(HostError::NoEditor);
        };
        let api = WINDOW_API_COCOA.as_ptr();
        // SAFETY: main thread and a static API name.
        let floating = unsafe { !supports(p, api, false) };
        // SAFETY: only create a supported GUI. Drop pairs creation with destroy.
        if !unsafe { (!floating || supports(p, api, true)) && create(p, api, floating) } {
            return Err(HostError::NoEditor);
        }
        let initial = Size {
            width: 640,
            height: 480,
        };
        let mut editor = Self {
            instance: main.instance.clone(),
            window: None,
            accepted: Cell::new(initial),
            followed: Cell::new(initial),
            correction: Cell::default(),
            resizable: Cell::default(),
            shown: Cell::default(),
        };
        if !floating {
            let thread = MainThreadMarker::new().ok_or(HostError::NotMainThread)?;
            let get = g.get_size.ok_or(HostError::NoEditor)?;
            let parent = g.set_parent.ok_or(HostError::NoEditor)?;
            let (mut w, mut h) = (0, 0);
            // SAFETY: GUI created, local results.
            if !unsafe { get(p, &mut w, &mut h) } {
                return Err(HostError::NoEditor);
            }
            let initial = size(w, h).ok_or(HostError::NoEditor)?;
            let window = EditorWindow::open(&main.info.name, initial, thread, keys, |_| false);
            let parent_view = Window {
                api,
                view: window.container(),
            };
            editor.accepted.set(initial);
            editor.followed.set(window.size());
            editor.window = Some(window);
            // SAFETY: Editor retains the parent view until after destroy.
            if !unsafe { parent(p, &parent_view) } {
                return Err(HostError::NoEditor);
            }
            editor.hints(p, g);
        }
        // SAFETY: main thread after attachment, or a floating GUI.
        let shown = unsafe { show(p) };
        // An attached view is visible already. nih-plug and iPlug2 answer false.
        if floating {
            if !shown {
                return Err(HostError::NoEditor);
            }
            raise_foreign()
        }
        editor.shown.set(true);
        Ok(editor)
    }

    fn hints(&self, p: &Plugin, g: &PluginGui) {
        // SAFETY: main thread, open embedded GUI.
        let resizable = g.set_size.is_some() && g.can_resize.is_some_and(|call| unsafe { call(p) });
        self.resizable.set(resizable);
        if resizable && let Some(window) = &self.window {
            window.make_resizable()
        }
    }

    fn follow(&self, requested: u64) {
        let Some(window) = &self.window else { return };
        let p = self.instance.plugin();
        let Some(g) = p.gui() else { return };
        if self.instance.requests.hints.swap(false, Acquire) {
            self.hints(p, g)
        }
        let unpack = |n: u64| size((n >> 32) as u32, n as u32);
        if let Some(s) = unpack(requested).filter(|s| *s != self.accepted.get()) {
            window.resize(s);
            self.accepted.set(s);
            // If it does not fit the screen, the plugin hears of it next time.
            self.followed.set(s);
            self.correction.set(None);
            return;
        }
        let current = window.size();
        if self.followed.replace(current) != current {
            let (mut w, mut h) = (current.width as u32, current.height as u32);
            if self.resizable.get()
                // SAFETY: main thread. Only apply a valid adjusted size.
                && g.adjust_size.is_none_or(|adjust| unsafe { adjust(p, &mut w, &mut h) })
                && let Some(s) = size(w, h)
                // SAFETY: size checked above, GUI still attached.
                && g.set_size.is_some_and(|set| unsafe { set(p, w, h) })
            {
                // Older JUCE wrappers ask for the size that they have just got.
                let echo = self.instance.requests.size.swap(0, Acquire);
                let s = unpack(echo).unwrap_or(s);
                self.accepted.set(s);
                window.resize_container(s);
            }
            let accepted = self.accepted.get();
            self.correction
                .set((accepted != current).then_some(accepted));
        }
        // Once only. The screen can be too small for the plugin.
        if !window.is_being_resized()
            && let Some(s) = self.correction.take()
        {
            window.resize(s);
            self.followed.set(window.size());
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let p = self.instance.plugin();
        let closed = self.instance.requests.closed.swap(0, Acquire);
        if let Some(g) = p.gui() {
            // SAFETY: exactly one destroy per created GUI, before releasing its parent.
            unsafe {
                if closed == 0
                    && self.shown.get()
                    && let Some(hide) = g.hide
                {
                    hide(p);
                }
                if let Some(destroy) = g.destroy {
                    destroy(p)
                }
            }
        }
    }
}

impl Main {
    pub fn visible(&self) -> bool {
        self.requests().closed.load(Acquire) == 0
            && self
                .editor
                .borrow()
                .as_ref()
                .is_some_and(|e| !e.window.as_ref().is_some_and(EditorWindow::close_requested))
    }
    pub fn close(&self) {
        let editor = self.editor.take();
        drop(editor);
        self.requests().size.store(0, Relaxed);
    }
    pub fn show(&self, keys: &'static KeyQueue) -> Result<(), HostError> {
        self.keys.set(Some(keys));
        if !self.visible() {
            self.close();
            self.requests().closed.store(0, Relaxed);
            let editor = Editor::open(self, keys)?;
            self.editor.replace(Some(Rc::new(editor)));
        } else {
            let editor = self.editor.borrow().clone();
            if let Some(window) = editor.as_ref().and_then(|e| e.window.as_ref()) {
                window.show()
            } else if let Some(show) = self.p().gui().and_then(|g| g.show) {
                // SAFETY: already created floating GUI. It can answer false
                // because it is open.
                unsafe { show(self.p()) };
                raise_foreign()
            }
        }
        Ok(())
    }
    pub fn follow_editor(&self) {
        let r = self.requests();
        let action = r.visibility.swap(0, Acquire);
        if action == 2 || !self.visible() {
            self.close()
        }
        if action == 1
            && let Some(keys) = self.keys.get()
        {
            let _ = self.show(keys);
        }
        let editor = self.editor.borrow().clone();
        if let Some(editor) = editor {
            editor.follow(r.size.swap(0, Acquire))
        }
    }
}
