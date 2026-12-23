//! The one task that owns the app's phone connection.
//!
//! It owns the attachment to the backend's hub, the move of an earlier
//! version's identity there, and the decision between them. It handles one
//! message at a time: a pairing in the middle of a move could give the backend
//! a second identity.
//!
//! So everything that changes who hosts, or must not land in the middle of a
//! move, goes through here: each time a main window opens, the end of a backend
//! recovery, the end of an attachment, pairing, revoking and the device list
//! ([`HostTask::inside`]), and what the person presses in Settings. An alert
//! only reads what is published. It waits on the push service, and that must
//! not hold up a decision.
//!
//! What the task does to the app and the backend is [`AppEffects`].

use super::{Action, AppFacts, BackendHub, BackendStatus, Decision, HostState, Notice, Route};
use super::{ScreenAddress, decide};
use crate::screen_link::screen::Ended;
use crate::screen_link::wire::Detached;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// The waits between questions to a backend that does not answer yet: the
/// first, and the longest they grow to.
const FIRST_REST: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(30);

/// Told once, when an attachment is over.
pub type OnEnd = Box<dyn FnOnce(Ended) + Send>;

/// What the task does. The desktop app in the app, a script in the tests.
pub trait AppEffects: Send + Sync + 'static {
    /// This app as the hub's screen. Dropping it lets go.
    type Attachment: Send;

    /// Resolves once the app's start-up activation of its backend has settled,
    /// also when it failed. Before that the app may still run beside the old
    /// backend.
    fn startup_settled(&self) -> impl Future<Output = ()> + Send;

    fn facts(&self) -> AppFacts;

    fn backend(&self) -> impl Future<Output = BackendHub> + Send;

    /// Give the identity an earlier version hosted in the app, with its relay,
    /// to the backend.
    fn hand_over(&self) -> impl Future<Output = Result<(), HandOverError>> + Send;

    /// Remember that this app's phones live in the backend.
    fn mark_handed_over(&self);

    /// Attach as the screen of a hub that lists `features`. `ended` is called
    /// once when that is over.
    fn attach(
        &self,
        screen: &ScreenAddress,
        features: &[String],
        ended: OnEnd,
    ) -> impl Future<Output = Result<Self::Attachment, String>> + Send;

    /// Do what a notice offers. `TryAgain` is the task's own.
    fn act(&self, action: Action) -> impl Future<Output = Result<(), String>> + Send;

    fn publish(&self, state: HostState);
}

/// Why the backend did not take the app's hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandOverError {
    /// It may have: the answer was lost.
    Unknown,
    /// It said no. It may have taken the identity and failed after that.
    Refused(String),
}

/// The task, for everything that talks to it.
#[derive(Clone)]
pub struct HostTask {
    messages: mpsc::UnboundedSender<Message>,
    /// A decision is asked for and has not begun.
    asked: Arc<AtomicBool>,
}

enum Message {
    Decide,
    Ended(u64, Ended),
    Act(Action, oneshot::Sender<Result<(), String>>),
    Inside(Job),
}

type Job = Box<dyn FnOnce(Route) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

impl HostTask {
    /// The task for `effects`, and its work, which the caller runs.
    pub fn new<E: AppEffects>(effects: E) -> (Self, impl Future<Output = ()> + Send) {
        let (messages, inbox) = mpsc::unbounded_channel();
        let task = Self {
            messages,
            asked: Arc::default(),
        };
        let work = Work {
            effects,
            inbox,
            ended: task.messages.downgrade(),
            asked: Arc::clone(&task.asked),
            state: HostState::default(),
            moved: false,
            attached: None,
            attachments: 0,
            replaced: false,
            refused: None,
            ask_again: None,
            rest: FIRST_REST,
        };
        (task, work.run())
    }

    /// Something happened that may change who hosts. Any number of these before
    /// the next decision make one.
    pub fn decide(&self) {
        if !self.asked.swap(true, Ordering::AcqRel) {
            let _ = self.messages.send(Message::Decide);
        }
    }

    /// Do what the notice in Settings offers. A press on a notice that is gone
    /// does nothing.
    pub async fn act(&self, action: Action) -> Result<(), String> {
        let (done, wait) = oneshot::channel();
        let _ = self.messages.send(Message::Act(action, done));
        wait.await.map_err(|_| CLOSING.to_string())?
    }

    /// Run `job` inside the task, with the route it holds, so it lands before a
    /// move or after it.
    pub async fn inside<T, F>(
        &self,
        job: impl FnOnce(Route) -> F + Send + 'static,
    ) -> Result<T, String>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let (done, wait) = oneshot::channel();
        let job: Job = Box::new(move |route| {
            Box::pin(async move {
                let _ = done.send(job(route).await);
            })
        });
        let _ = self.messages.send(Message::Inside(job));
        wait.await.map_err(|_| CLOSING.to_string())?
    }
}

const CLOSING: &str = "Dure is closing";

/// Which backend this is.
fn generation(status: &BackendStatus) -> String {
    let screen = status.screen.as_ref();
    screen.map_or_else(String::new, |screen| screen.generation.clone())
}

struct Work<E: AppEffects> {
    effects: E,
    inbox: mpsc::UnboundedReceiver<Message>,
    /// Weak: the task ends when nobody can talk to it any more.
    ended: mpsc::WeakUnboundedSender<Message>,
    asked: Arc<AtomicBool>,
    state: HostState,
    /// The phones moved, whether or not that could be written down.
    moved: bool,
    /// The current attachment and its number. The hub ends an older one after
    /// a newer one began, so an end counts only for the number it names.
    attached: Option<(u64, E::Attachment)>,
    attachments: u64,
    /// Another app of this channel took this one's place. It is left alone for
    /// as long as it is there.
    replaced: bool,
    /// A backend that refused the app's hub, by its generation, and why. It is
    /// not asked again by itself.
    refused: Option<(String, String)>,
    ask_again: Option<Instant>,
    rest: Duration,
}

impl<E: AppEffects> Work<E> {
    async fn run(mut self) {
        // The released app's phones are the backend's from the first moment,
        // also while it says nothing yet, unless an identity waits to move.
        // Another channel's wait for the backend to say whose the home is.
        if self.facts().may_pair_first() {
            self.publish(Route::Backend, None);
        }
        self.effects.startup_settled().await;
        self.decide().await;
        loop {
            let message = match self.ask_again {
                Some(at) => match tokio::time::timeout_at(at, self.inbox.recv()).await {
                    Ok(message) => message,
                    Err(_) => {
                        self.decide().await;
                        continue;
                    }
                },
                None => self.inbox.recv().await,
            };
            match message {
                Some(Message::Decide) => {
                    self.asked.store(false, Ordering::Release);
                    self.decide().await;
                }
                Some(Message::Ended(number, how)) => {
                    let current = self
                        .attached
                        .take_if(|(attached, _)| *attached == number)
                        .is_some();
                    if current {
                        self.replaced = how == Ended::Detached(Detached::Replaced);
                        self.decide().await;
                    }
                }
                Some(Message::Act(action, done)) => {
                    let acted = self.act(action).await;
                    let _ = done.send(acted);
                }
                Some(Message::Inside(job)) => {
                    job(self.state.route).await;
                    // A pairing may have turned on the hub this app is to be
                    // the screen of.
                    if self.state.route == Route::Backend && self.attached.is_none() {
                        self.decide().await;
                    }
                }
                None => return,
            }
        }
    }

    async fn act(&mut self, action: Action) -> Result<(), String> {
        if self.offered() != Some(action) {
            return Ok(());
        }
        let acted = if action == Action::TryAgain {
            self.refused = None;
            Ok(())
        } else {
            self.effects.act(action).await
        };
        // Also after a failure: the home may have been put right meanwhile, and
        // then nothing is left to act on.
        self.decide().await;
        if self.offered() == Some(action) {
            acted
        } else {
            Ok(())
        }
    }

    /// What the notice in Settings offers now.
    fn offered(&self) -> Option<Action> {
        self.state.notice.as_ref().and_then(Notice::action)
    }

    fn facts(&self) -> AppFacts {
        let mut facts = self.effects.facts();
        facts.handed_over |= self.moved;
        facts
    }

    async fn ask(&mut self) -> (Decision, BackendHub) {
        let backend = self.effects.backend().await;
        (decide(&self.facts(), &backend), backend)
    }

    async fn decide(&mut self) {
        match self.ask().await {
            (Decision::HandOver, BackendHub::Status(status)) if !self.refused_by(&status) => {
                self.hand_over(&status).await;
            }
            (decision, backend) => self.follow(decision, backend).await,
        }
    }

    /// Do what was decided, short of a move.
    async fn follow(&mut self, decision: Decision, backend: BackendHub) {
        match &decision {
            Decision::AskAgain => {
                // Nothing says any more that the backend can't host.
                if self.state.notice.is_some() && self.offered().is_none() {
                    self.publish(self.state.route, None);
                }
                self.later();
                return;
            }
            Decision::Blocked(notice) => {
                self.publish(self.state.route, Some(notice.clone()));
                self.later();
                return;
            }
            _ => {}
        }
        self.ask_again = None;
        match (decision, backend) {
            (Decision::Attach, BackendHub::Status(status)) => self.attach(status).await,
            // A move that did not happen. The identity is whole in the app's
            // data, and nothing serves it until it moves: no pairing may give
            // the backend another. A refusal is the person's to try again; an
            // answer that was lost is asked again.
            (Decision::HandOver, _) => {
                self.attached = None;
                let notice = self
                    .refused
                    .clone()
                    .map(|(_, reason)| Notice::HandoverFailed { reason });
                if notice.is_none() {
                    self.later();
                }
                self.publish(Route::Waiting, notice);
            }
            (Decision::Off(notice), _) => self.without_a_hub(notice),
            (
                Decision::WaitForPairing
                | Decision::Attach
                | Decision::AskAgain
                | Decision::Blocked(_),
                _,
            ) => {
                self.attached = None;
                self.publish(Route::Backend, None);
            }
        }
        if self.ask_again.is_none() {
            self.rest = FIRST_REST;
        }
    }

    /// Ask the backend again after a while.
    fn later(&mut self) {
        self.ask_again = Some(Instant::now() + self.rest);
        self.rest = (self.rest * 2).min(LONGEST_REST);
    }

    /// The app is no screen, and the person is told why. The backend's hub
    /// is reached for the person's next pairing only where it may be first
    /// ([`AppFacts::may_pair_first`]) and the home is not another's (no
    /// notice): a pairing would otherwise make the home another channel's, or
    /// a second identity.
    fn without_a_hub(&mut self, notice: Option<Notice>) {
        self.attached = None;
        let route = if notice.is_some() && self.facts().may_pair_first() {
            Route::Backend
        } else {
            Route::Waiting
        };
        self.publish(route, notice);
    }

    async fn attach(&mut self, status: BackendStatus) {
        self.moved = true;
        self.effects.mark_handed_over();
        self.refused = None;
        self.publish(Route::Backend, None);
        if self.attached.is_some() {
            return;
        }
        let Some(screen) = status.screen else {
            self.later();
            return;
        };
        if self.replaced && screen.attached {
            self.later();
            return;
        }
        self.attachments += 1;
        let number = self.attachments;
        let ended = self.ended.clone();
        let attached = self
            .effects
            .attach(
                &screen,
                &status.features,
                Box::new(move |how| {
                    if let Some(messages) = ended.upgrade() {
                        let _ = messages.send(Message::Ended(number, how));
                    }
                }),
            )
            .await;
        match attached {
            Ok(attachment) => {
                self.replaced = false;
                self.attached = Some((number, attachment));
            }
            Err(error) => {
                eprintln!("[hub] Could not attach to the backend's phone hub: {error}");
                self.later();
            }
        }
    }

    /// Whether this backend refused the app's hub. Another one may take it.
    fn refused_by(&mut self, status: &BackendStatus) -> bool {
        let generation = generation(status);
        self.refused
            .take_if(|(refusing, _)| *refusing != generation);
        self.refused.is_some()
    }

    /// Give the identity an earlier version hosted in the app to the backend.
    /// Nothing serves the phones meanwhile.
    async fn hand_over(&mut self, status: &BackendStatus) {
        self.publish(Route::Waiting, None);
        if let Err(HandOverError::Refused(reason)) = self.effects.hand_over().await {
            eprintln!("[hub] The backend did not take the phone hub: {reason}");
            self.refused = Some((generation(status), reason));
        }
        // Whatever the answer was, what the backend says now is what is. Also a
        // refusal: it may have the identity and have failed after that. A home
        // that is still absent left the identity whole in the app's data, and
        // the phones are off until it moves. While the backend does not say,
        // nobody serves them.
        let (decision, backend) = self.ask().await;
        self.follow(decision, backend).await;
    }

    fn publish(&mut self, route: Route, notice: Option<Notice>) {
        let state = HostState { route, notice };
        if self.state != state {
            self.state = state.clone();
            self.effects.publish(state);
        }
    }
}

#[cfg(test)]
#[path = "task_tests.rs"]
mod tests;
