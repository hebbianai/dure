//! What ends this process from outside, seen before it does. Windows gives a
//! console program a few seconds then. One that is ended by its handle gets no
//! word of it, as after SIGKILL.

use tokio::signal::windows::{
    CtrlClose, CtrlLogoff, CtrlShutdown, ctrl_close, ctrl_logoff, ctrl_shutdown,
};

pub(super) struct Ending {
    close: Option<CtrlClose>,
    logoff: Option<CtrlLogoff>,
    shutdown: Option<CtrlShutdown>,
}

macro_rules! came {
    ($event:expr) => {
        async {
            match $event.as_mut() {
                Some(event) => {
                    event.recv().await;
                }
                None => std::future::pending().await,
            }
        }
    };
}

impl Ending {
    pub(super) fn observe() -> Self {
        Self {
            close: ctrl_close().ok(),
            logoff: ctrl_logoff().ok(),
            shutdown: ctrl_shutdown().ok(),
        }
    }

    /// The one that came, as the code the process then ends with, and its name.
    pub(super) async fn next(&mut self) -> (i32, &'static str) {
        let name = tokio::select! {
            () = came!(self.close) => "CTRL_CLOSE_EVENT",
            () = came!(self.logoff) => "CTRL_LOGOFF_EVENT",
            () = came!(self.shutdown) => "CTRL_SHUTDOWN_EVENT",
        };
        (1, name)
    }

    pub(super) fn deliver(code: i32) {
        std::process::exit(code);
    }
}
