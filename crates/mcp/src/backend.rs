//! Where MCP tool calls end up: a control-channel method call.

use serde_json::Value;

/// Something that answers control-channel methods (`engine.execute`, `engine.commands`,
/// `ui.render`, `ui.screenshot`, `ui.key`, …). See `docs/control-protocol.md`.
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// True when a real UI is attached (`ui.inspect`, `ui.clickWidget`, `ui.pointer` … work).
    fn has_ui(&self) -> bool;
    /// Short human description ("headless", "remote 127.0.0.1:7980").
    fn describe(&self) -> String;
    /// Progress/cancellation for the next headless batch export. Other backends ignore it.
    fn set_progress(&mut self, _hook: Option<ProgressHook>) {}
}

/// `(completed photos, total photos, next filename)`; false stops before the next photo.
pub type ProgressHook = Box<dyn FnMut(usize, usize, &str) -> bool + Send>;

/// A running Local Photo app, reached through its loopback control port with the suite's bridge
/// ([`craft_mcp::remote::Remote`]): the app's token first on every connection, a fresh connection when
/// the app closed the last one, bounded replies, and no call ever sent again once the app may have
/// read it.
pub struct Remote(craft_mcp::remote::Remote);

impl Remote {
    /// Send calls to `app`: a connected one (`craft_mcp::remote::reach_app_with_variable`), or one
    /// that connects on the first call (`lazy_authenticated`).
    pub fn new(app: craft_mcp::remote::Remote) -> Self {
        Self(app)
    }

    pub fn addr(&self) -> &str {
        self.0.addr()
    }
}

impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.0.call(method, params)
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("remote {}", self.addr())
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
