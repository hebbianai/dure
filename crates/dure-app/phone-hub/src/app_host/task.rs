//! The one task that owns the app's phone connection.
//!
//! It owns the hub in the app, the attachment to the backend's hub, and the
//! decision between them. It handles one message at a time. Two decisions at
//! once could leave both hosting: one stops the hub in the app while the other
//! sees no home yet and starts it again, and the first then moves the identity.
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
    /// backend, and would host in the app only to hand over a moment later.
    fn startup_settled(&self) -> impl Future<Output = ()> + Send;

    fn facts(&self) -> AppFacts;

    fn backend(&self) -> impl Future<Output = BackendHub> + Send;

    /// Start the hub in the app if the person turned it on and it does not run.
    fn start_in_app(&self) -> impl Future<Output = ()> + Send;

    /// Stop the hub in the app, and wait until its relay link is gone.
    fn stop_in_app(&self) -> impl Future<Output = ()> + Send;

    /// Give the app's identity, with its relay, to the backend.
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
        // Phones that moved are the backend's from the first moment, also while
        // it says nothing yet. The app would mint a second identity for them.
        if self.facts().handed_over {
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
        if self.state.notice.as_ref().map(Notice::action) != Some(action) {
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
        if self.state.notice.as_ref().map(Notice::action) == Some(action) {
            acted
        } else {
            Ok(())
        }
    }

    fn facts(&self) -> AppFacts {
        let mut facts = self.effects.facts();
        facts.handed_over |= self.moved;
        facts
    }

    async fn ask(&mut self) -> (Decision, BackendHub) {
        let backend = self.effects.backend().await;
        let decision = decide(&self.facts(), &backend);
        // The backend may have the app's hub by now. Nobody hosts it until
        // somebody says where it is.
        if self.state.route == Route::Moving && backend == BackendHub::NoAnswer {
            return (Decision::AskAgain, backend);
        }
        (decision, backend)
    }

    async fn decide(&mut self) {
        match self.ask().await {
            (Decision::HandOver, BackendHub::Status(status)) if !self.refused_by(&status) => {
                self.hand_over(&status).await;
            }
            (decision, backend) => self.follow(decision, backend).await,
        }
    }

    /// Do what was decided, short of a move. A hub that is not to move now stays
    /// in the app.
    async fn follow(&mut self, decision: Decision, backend: BackendHub) {
        if decision == Decision::AskAgain {
            self.later();
            return;
        }
        self.ask_again = None;
        if backend == BackendHub::NoAnswer {
            self.later();
        }
        match (decision, backend) {
            (Decision::Attach, BackendHub::Status(status)) => self.attach(status).await,
            (Decision::InApp | Decision::HandOver, _) => self.in_app().await,
            (Decision::Off(notice), _) => self.without_a_hub(notice).await,
            (Decision::WaitForPairing | Decision::Attach | Decision::AskAgain, _) => {
                self.without_a_hub(None).await;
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

    async fn in_app(&mut self) {
        self.attached = None;
        self.effects.start_in_app().await;
        let notice = self
            .refused
            .clone()
            .map(|(_, reason)| Notice::HandoverFailed { reason });
        self.publish(Route::InApp, notice);
    }

    /// No hub runs in the app, and it is no screen. Whatever comes next for the
    /// phones is the backend's.
    async fn without_a_hub(&mut self, notice: Option<Notice>) {
        self.attached = None;
        self.effects.stop_in_app().await;
        self.publish(Route::Backend, notice);
    }

    async fn attach(&mut self, status: BackendStatus) {
        self.effects.stop_in_app().await;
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

    /// Give the app's hub to the backend. The hub in the app is gone first:
    /// the backend dials with the same identity.
    async fn hand_over(&mut self, status: &BackendStatus) {
        self.publish(Route::Moving, None);
        self.effects.stop_in_app().await;
        if let Err(HandOverError::Refused(reason)) = self.effects.hand_over().await {
            eprintln!("[hub] The backend did not take the phone hub: {reason}");
            self.refused = Some((generation(status), reason));
        }
        // Whatever the answer was, what the backend says now is what is. Also a
        // refusal: it may have the identity and have failed after that. A home
        // that is still absent left the identity whole in the app, which hosts
        // it again. While the backend does not say, nobody may host it.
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
