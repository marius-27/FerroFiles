//! Noticing changes made to a folder by any program, through GIO (inotify
//! on local disks).

use std::path::Path;

use gio::glib;
use gio::prelude::*;

/// Watches one folder's direct children until dropped.
#[derive(Debug)]
pub struct DirWatch {
    monitor: gio::FileMonitor,
    handler: Option<glib::SignalHandlerId>,
}

impl DirWatch {
    /// Calls `on_change` from the current thread's main context after each
    /// change. Events come in bursts, so do little there (see
    /// [`RefreshTimer`](crate::model::RefreshTimer)). Fails where watching is
    /// not supported or the system's watch limit is reached; the folder then
    /// has to be refreshed by hand.
    pub fn start(dir: &Path, on_change: impl Fn() + 'static) -> Result<Self, glib::Error> {
        let monitor = gio::File::for_path(dir)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)?;
        let handler = monitor.connect_changed(move |_, _, _, _| on_change());
        Ok(Self {
            monitor,
            handler: Some(handler),
        })
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        // Events already queued must not reach the callback any more.
        if let Some(handler) = self.handler.take() {
            self.monitor.disconnect(handler);
        }
        self.monitor.cancel();
    }
}
