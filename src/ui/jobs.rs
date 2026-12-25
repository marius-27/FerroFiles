//! Runs filesystem jobs on a worker thread and hands the result back on
//! the GTK main thread.

use ferrofiles::operations::{self, Job, JobEvent, JobHandle, JobReport};
use gtk::glib;

/// Starts `job` in the background. Events travel over a channel the main
/// loop awaits, so `on_finished` runs on the main thread and may touch GTK.
pub fn run(job: Job, on_finished: impl FnOnce(JobReport) + 'static) -> std::io::Result<JobHandle> {
    let (sender, receiver) = async_channel::unbounded();
    let handle = operations::spawn(
        move |cancel, progress| operations::execute(&job, cancel, progress),
        move |event| {
            // Fails only if the UI side is gone; nothing left to tell then.
            let _ = sender.send_blocking(event);
        },
    )?;

    glib::spawn_future_local(async move {
        let mut on_finished = Some(on_finished);
        while let Ok(event) = receiver.recv().await {
            // Progress is shown once long operations (copy/move) exist.
            if let JobEvent::Finished(report) = event {
                if let Some(callback) = on_finished.take() {
                    callback(report);
                }
                break;
            }
        }
    });
    Ok(handle)
}
