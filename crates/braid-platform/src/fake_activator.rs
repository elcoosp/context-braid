//! The activation/open fake (M2) — split from `fake.rs` for the M1 A3
//! source budget; re-exported through [`crate::fake`] so the handle bundle
//! path is unchanged. M57 adds the terminal focus/query recording.

use crate::traits::AppActivator;
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Records every activation/open so tests can assert the daemon asked the
/// right app to come forward.
#[derive(Default)]
pub struct FakeAppActivator {
    opened_urls: Mutex<Vec<String>>,
    activated_browsers: Mutex<Vec<String>>,
    focused_editor_windows: Mutex<Vec<(String, String)>>,
    opened_editors: Mutex<Vec<(String, PathBuf)>>,
    opened_editor_commands: Mutex<Vec<(Vec<String>, PathBuf)>>,
    open_editor_error: Mutex<Option<String>>,
    /// M57: the terminal focus spawns, in order.
    focused_terminal_sessions: Mutex<Vec<Vec<String>>>,
    /// M57: the terminal queries captured, in order.
    captured_terminal_queries: Mutex<Vec<Vec<String>>>,
    /// M57: scripted query outputs, consumed front-first.
    terminal_query_script: Mutex<Vec<std::result::Result<String, String>>>,
    focus_terminal_error: Mutex<Option<String>>,
}

impl FakeAppActivator {
    /// URLs seen by [`AppActivator::open_url_background`].
    #[must_use]
    pub fn opened_urls(&self) -> Vec<String> {
        match self.opened_urls.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// Browsers activated so far.
    #[must_use]
    pub fn activated_browsers(&self) -> Vec<String> {
        match self.activated_browsers.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// The favorite-editor opens recorded so far (M59 A2 contract tests):
    /// `(favorite, repo_path)` pairs.
    #[must_use]
    pub fn opened_editors(&self) -> Vec<(String, PathBuf)> {
        match self.opened_editors.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// The editor-command launches (M59 T3): `(argv, repo_path)` pairs.
    #[must_use]
    pub fn opened_editor_commands(&self) -> Vec<(Vec<String>, PathBuf)> {
        match self.opened_editor_commands.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// Makes the next [`AppActivator::open_in_favorite_editor`] or
    /// [`AppActivator::open_editor_command`] fail with the given message.
    pub fn fail_open_editor(&self, message: &str) {
        if let Ok(mut guard) = self.open_editor_error.lock() {
            *guard = Some(message.to_string());
        }
    }

    /// The terminal focus spawns recorded so far (M57 A1 scripted-fake
    /// contract tests), in order.
    #[must_use]
    pub fn focused_terminal_sessions(&self) -> Vec<Vec<String>> {
        match self.focused_terminal_sessions.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// The terminal queries captured so far (M57 T2), in order.
    #[must_use]
    pub fn captured_terminal_queries(&self) -> Vec<Vec<String>> {
        match self.captured_terminal_queries.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// Scripts the next [`AppActivator::capture_terminal_query`] answers,
    /// consumed front-first; an empty script answers `Ok(String::new())`.
    pub fn push_terminal_query_output(&self, output: std::result::Result<String, String>) {
        if let Ok(mut guard) = self.terminal_query_script.lock() {
            guard.push(output);
        }
    }

    /// Makes every subsequent [`AppActivator::focus_terminal_session`] fail
    /// with the given message (E5001 surface in tests).
    pub fn fail_focus_terminal(&self, message: &str) {
        if let Ok(mut guard) = self.focus_terminal_error.lock() {
            *guard = Some(message.to_string());
        }
    }
}

impl AppActivator for FakeAppActivator {
    fn activate_browser_app(&self, browser: &str) {
        if let Ok(mut guard) = self.activated_browsers.lock() {
            guard.push(browser.to_string());
        }
    }

    fn focus_specific_editor_window(&self, favorite: &str, repo_name: &str) {
        if let Ok(mut guard) = self.focused_editor_windows.lock() {
            guard.push((favorite.to_string(), repo_name.to_string()));
        }
    }

    fn open_in_favorite_editor(&self, favorite: &str, repo_path: &Path) -> Result<()> {
        if let Ok(mut guard) = self.opened_editors.lock() {
            guard.push((favorite.to_string(), repo_path.to_path_buf()));
        }
        let err = match self.open_editor_error.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        };
        match err {
            Some(message) => Err(anyhow!(message)),
            None => Ok(()),
        }
    }

    fn open_editor_command(&self, argv: &[String], repo_path: &Path) -> Result<()> {
        if let Ok(mut guard) = self.opened_editor_commands.lock() {
            guard.push((argv.to_vec(), repo_path.to_path_buf()));
        }
        let err = match self.open_editor_error.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        };
        match err {
            Some(message) => Err(anyhow!(message)),
            None => Ok(()),
        }
    }

    fn open_in_terminal(&self, _repo_path: &str) {}

    fn capture_terminal_query(&self, argv: &[String]) -> Result<String> {
        if let Ok(mut guard) = self.captured_terminal_queries.lock() {
            guard.push(argv.to_vec());
        }
        let scripted = match self.terminal_query_script.lock() {
            Ok(mut guard) => guard.pop(),
            Err(_) => None,
        };
        match scripted {
            Some(Ok(output)) => Ok(output),
            Some(Err(message)) => Err(anyhow!(message)),
            None => Ok(String::new()),
        }
    }

    fn focus_terminal_session(&self, argv: &[String]) -> Result<()> {
        if let Ok(mut guard) = self.focused_terminal_sessions.lock() {
            guard.push(argv.to_vec());
        }
        let err = match self.focus_terminal_error.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        };
        match err {
            Some(message) => Err(anyhow!(message)),
            None => Ok(()),
        }
    }

    fn open_url_background(&self, url: &str) {
        if let Ok(mut guard) = self.opened_urls.lock() {
            guard.push(url.to_string());
        }
    }
}
