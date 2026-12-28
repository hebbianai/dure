//! Context commands go to the backend owning the visible agent. Load updates
//! share the open conversation's watch, including its pace and cancellation.
use crate::{
    conversation::SessionRequest,
    permission::PhonePermission,
    server::{self, ConnectionRegistration},
};
use dure_hub_protocol::{
    HubCatalog,
    agent_context::{AgentLoad, ContextOutcome, ContextRequest, LoadUpdate},
    watch::{Change, Changes, Ender, WatchPace, WatchSignal},
};
use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, RecvTimeoutError, TrySendError, sync_channel},
};
use std::time::Duration;

pub enum Target<'a> {
    Chat(&'a str),
    Terminal(&'a SessionRequest),
}

pub type Publish = Box<dyn Fn(Option<AgentLoad>) + Send>;

pub trait AgentContexts: Send + Sync {
    fn act(
        &self,
        catalog: &HubCatalog,
        device: &str,
        agent: &str,
        request: ContextRequest,
        permission: &PhonePermission,
    ) -> ContextOutcome;

    /// Called only after the conversation itself admitted the watch.
    fn watch(&self, target: Target<'_>, publish: Publish) -> Option<Box<dyn Send>>;
}

#[derive(Default)]
pub(crate) struct LoadChanges(Option<AgentLoad>);

impl LoadChanges {
    pub(crate) fn update(&mut self, next: Option<AgentLoad>) -> LoadUpdate {
        if self.0 == next {
            return LoadUpdate::Same;
        }
        self.0 = next.clone();
        LoadUpdate::Changed(next)
    }
}

struct Joined {
    events: Receiver<Change>,
    end: Arc<dyn Fn() + Send + Sync>,
}

impl Changes for Joined {
    fn next(&self, wait: Duration) -> Change {
        match self.events.recv_timeout(wait) {
            Ok(event) => event,
            Err(RecvTimeoutError::Disconnected) => Change::Ended,
            Err(RecvTimeoutError::Timeout) => Change::Silent,
        }
    }
    fn ender(&self) -> Ender {
        let end = self.end.clone();
        Box::new(move || end())
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        (self.end)();
    }
}

pub(crate) fn serve(
    connection: Option<&ConnectionRegistration>,
    changes: Box<dyn Changes>,
    pace: WatchPace,
    contexts: Option<&dyn AgentContexts>,
    target: Target<'_>,
    mut say: impl FnMut(WatchSignal, LoadUpdate) -> std::io::Result<()>,
) {
    let (tx, events) = sync_channel(1);
    let latest = Arc::new(Mutex::new(None));
    let published = latest.clone();
    let wake = tx.clone();
    let subscription = contexts.and_then(|service| {
        service.watch(
            target,
            Box::new(move |load| {
                let mut last = published
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if *last != load {
                    *last = load;
                    let _ = wake.try_send(Change::Changed);
                }
            }),
        )
    });
    let Some(_subscription) = subscription else {
        return server::serve_watch(connection, changes.as_ref(), pace, |signal| {
            say(signal, LoadUpdate::Same)
        });
    };
    // The file follower and chat subscription both block on their own receivers.
    // One wake stands for the latest reading, even during a burst of writes.
    let joined = Joined {
        events,
        end: Arc::from(changes.ender()),
    };
    if std::thread::Builder::new()
        .name("phone-chat-watch".into())
        .spawn(move || {
            loop {
                match changes.next(WatchPace::QUIET) {
                    Change::Changed => {
                        if matches!(
                            tx.try_send(Change::Changed),
                            Err(TrySendError::Disconnected(_))
                        ) {
                            break;
                        }
                    }
                    Change::Silent => {}
                    Change::Ended => {
                        let _ = tx.send(Change::Ended);
                        break;
                    }
                }
            }
        })
        .is_err()
    {
        return;
    }
    let mut seen = LoadChanges::default();
    server::serve_watch(connection, &joined, pace, |signal| {
        let next = latest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        say(signal, seen.update(next))
    });
}
