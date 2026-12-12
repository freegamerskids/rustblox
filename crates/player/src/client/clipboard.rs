//! The system clipboard behind the `TextBox` copy and paste shortcuts.
//!
//! winit has no clipboard API, so the window backend owns a small platform
//! clipboard. Access is lazy: a session that never presses Ctrl+C or Ctrl+V
//! never opens the display clipboard, and a headless test supplies a memory
//! implementation instead. A clipboard that cannot be opened is not a fatal
//! window error; the window reports one warning and keeps running.

use std::fmt;

/// The text clipboard the window shortcuts use.
pub trait Clipboard {
    /// Returns the clipboard text, or `None` when it is empty or unavailable.
    fn get_text(&mut self) -> Option<String>;

    /// Replaces the clipboard text; returns whether the platform accepted it.
    fn set_text(&mut self, text: &str) -> bool;

    /// Takes a warning produced by the last failed operation.
    fn take_warning(&mut self) -> Option<String> {
        None
    }
}

/// The desktop clipboard, opened on first use.
pub struct SystemClipboard {
    inner: Option<arboard::Clipboard>,
    /// Set after a failed open so every shortcut does not retry the display
    /// connection.
    unavailable: bool,
    warning: Option<String>,
}

impl SystemClipboard {
    /// Creates a lazily opened desktop clipboard.
    pub fn new() -> Self {
        Self {
            inner: None,
            unavailable: false,
            warning: None,
        }
    }

    /// Opens the clipboard, recording the first failure.
    fn open(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.unavailable {
            return None;
        }
        if self.inner.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.inner = Some(clipboard),
                Err(error) => {
                    self.unavailable = true;
                    self.warning = Some(format!("the system clipboard is unavailable: {error}"));
                    return None;
                }
            }
        }
        self.inner.as_mut()
    }

    /// Records an operation failure for the window's warning stream.
    fn fail(&mut self, operation: &str, error: &dyn fmt::Display) {
        self.warning = Some(format!("clipboard {operation} failed: {error}"));
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SystemClipboard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SystemClipboard")
            .field("open", &self.inner.is_some())
            .field("unavailable", &self.unavailable)
            .finish()
    }
}

impl Clipboard for SystemClipboard {
    fn get_text(&mut self) -> Option<String> {
        let clipboard = self.open()?;
        match clipboard.get_text() {
            Ok(text) => Some(text),
            Err(error) => {
                self.fail("paste", &error);
                None
            }
        }
    }

    fn set_text(&mut self, text: &str) -> bool {
        let Some(clipboard) = self.open() else {
            return false;
        };
        match clipboard.set_text(text.to_owned()) {
            Ok(()) => true,
            Err(error) => {
                self.fail("copy", &error);
                false
            }
        }
    }

    fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }
}

#[cfg(test)]
mod tests {
    use super::{Clipboard, SystemClipboard};

    #[test]
    fn a_system_clipboard_is_lazy_and_debuggable() {
        let mut clipboard = SystemClipboard::new();
        let debug = format!("{clipboard:?}");
        assert!(debug.contains("open: false"), "{debug}");
        assert!(clipboard.take_warning().is_none());
    }
}
