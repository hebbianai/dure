//! What the desktop keeps as a hub's screen, from one attachment to the next.
//!
//! The main window publishes when something changes, not when the app attaches.
//! So a new attachment is told what was published before it, and nothing when
//! that was nothing: an empty sidebar would replace the one the hub kept. The
//! person's alert rules go only to a hub that takes them.
//!
//! The other way round the hub tells the phones' terminal widths. When it is
//! gone its phones are too, and no terminal may stay at a phone's width.

use super::screen::Attachment;
use crate::alerts::AlertRules;
use crate::folder_questions::FolderQuestionState;
use crate::layout::{LayoutState, SidebarLayout};
use crate::ssh_key_asks::KeyAskState;
use crate::start_agent::LaunchOfferState;
use crate::terminal_width::Snapshot;
use dure_hub_protocol::folder_question::HubFolderQuestion;
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::offer::HostMachine;
use dure_hub_protocol::ssh_key_ask::HubSshKeyAsk;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

#[derive(Default)]
pub struct DesktopScreen(Mutex<State>);

#[derive(Default)]
struct State {
    /// What the main window has published since the app started.
    layout_published: bool,
    offer_published: bool,
    key_asks_published: bool,
    folder_questions_published: bool,
    /// The person's alert rules, once the app read them.
    alert_rules: Option<AlertRules>,
    /// The account each backend profile reaches, as far as the app proved it.
    accounts: BTreeMap<String, HostMachine>,
    /// The task that decides who hosts owns it.
    attachment: Weak<Attachment>,
    /// Whether its hub takes the alert rules.
    takes_alert_rules: bool,
    /// How many attachments there were. The last one's number names it.
    attachments: u64,
    /// The widths of the last attachment, once it was told any.
    widths: Option<Snapshot>,
}

impl DesktopScreen {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// The main window published its sidebar: keep it in `layout`, and tell the
    /// hub this app is attached to.
    pub fn publish_layout(&self, layout: &LayoutState, mut published: SidebarLayout) {
        let mut state = self.state();
        published.name_boxes(&state.accounts);
        layout.set(published.clone());
        state.layout_published = true;
        if let Some(attachment) = state.attachment.upgrade() {
            attachment.publish_layout(published);
        }
    }

    /// The app proved `accounts`, by backend profile, and no other from now on.
    /// The hub hears it where that names another box of the sidebar.
    pub fn accounts_are(&self, layout: &LayoutState, accounts: BTreeMap<String, HostMachine>) {
        let mut state = self.state();
        state.accounts = accounts;
        let before = layout.get();
        let mut named = before.clone();
        named.name_boxes(&state.accounts);
        // Also before the main window published a sidebar: it lists no server.
        if named == before {
            return;
        }
        layout.set(named.clone());
        if let Some(attachment) = state.attachment.upgrade() {
            attachment.publish_layout(named);
        }
    }

    /// The same as [`Self::publish_layout`] for where a phone may start an agent.
    pub fn publish_launch_offer(&self, offer: &LaunchOfferState, published: HubLaunchOffer) {
        let mut state = self.state();
        offer.set(published.clone());
        state.offer_published = true;
        if let Some(attachment) = state.attachment.upgrade() {
            attachment.publish_launch_offer(published);
        }
    }

    /// The same for the server keys that wait on the person. `asks` keeps
    /// what this app's own hub serves.
    pub fn publish_ssh_key_asks(&self, asks: &KeyAskState, published: Vec<HubSshKeyAsk>) {
        let mut state = self.state();
        asks.set(published.clone());
        state.key_asks_published = true;
        if let Some(attachment) = state.attachment.upgrade() {
            attachment.publish_ssh_key_asks(published);
        }
    }

    /// The same for the starts that wait for the person to trust their folder.
    pub fn publish_folder_questions(
        &self,
        questions: &FolderQuestionState,
        published: Vec<HubFolderQuestion>,
    ) {
        let mut state = self.state();
        questions.set(published);
        state.folder_questions_published = true;
        if let Some(attachment) = state.attachment.upgrade() {
            // Only what a phone is shown: a server can list any number of starts,
            // and a message past the link's limit would be dropped whole.
            attachment.publish_folder_questions(questions.get());
        }
    }

    /// The same for the person's alert rules, to a hub that takes them.
    pub fn publish_alert_rules(&self, rules: AlertRules) {
        let mut state = self.state();
        state.alert_rules = Some(rules);
        if let Some(attachment) = state.attachment.upgrade()
            && state.takes_alert_rules
        {
            attachment.publish_alert_rules(rules);
        }
    }

    /// An attachment is about to begin. Its number goes with everything it is
    /// told.
    pub fn attaching(&self) -> u64 {
        let mut state = self.state();
        state.attachments += 1;
        state.attachments
    }

    /// It began: tell the hub what was published before, and from now on.
    /// The alert rules only when its hub takes them (`takes_alert_rules`).
    pub fn attached(
        &self,
        attachment: &Arc<Attachment>,
        layout: &LayoutState,
        offer: &LaunchOfferState,
        asks: &KeyAskState,
        questions: &FolderQuestionState,
        takes_alert_rules: bool,
    ) {
        let mut state = self.state();
        if state.layout_published {
            attachment.publish_layout(layout.get());
        }
        if state.offer_published {
            attachment.publish_launch_offer(offer.get());
        }
        if state.key_asks_published {
            attachment.publish_ssh_key_asks(asks.get());
        }
        if state.folder_questions_published {
            attachment.publish_folder_questions(questions.get());
        }
        if let Some(rules) = state.alert_rules.filter(|_| takes_alert_rules) {
            attachment.publish_alert_rules(rules);
        }
        state.attachment = Arc::downgrade(attachment);
        state.takes_alert_rules = takes_alert_rules;
    }

    /// The hub this app is attached to was turned on, or a phone may pair with
    /// it now. Until then it kept nothing of how to reach the sidebar's remote
    /// boxes, so it is told the sidebar again.
    pub fn publish_layout_again(&self, layout: &LayoutState) {
        let state = self.state();
        if state.layout_published
            && let Some(attachment) = state.attachment.upgrade()
        {
            attachment.publish_layout(layout.get());
        }
    }

    /// The hub told attachment `number` the widths. Returns them as the windows
    /// take them, or None when that attachment is over.
    ///
    /// A window takes a later revision of one generation and never one it has
    /// left, so each attachment is a generation of its own.
    pub fn widths_are(&self, number: u64, mut widths: Snapshot) -> Option<Snapshot> {
        widths.generation = format!("{}-{number}", widths.generation);
        self.show(number, widths)
    }

    /// Attachment `number` is over: no phone has a width. As `widths_are`.
    pub fn detached(&self, number: u64) -> Option<Snapshot> {
        self.show(
            number,
            Snapshot {
                generation: format!("detached-{number}"),
                revision: "0".into(),
                observations: Vec::new(),
            },
        )
    }

    fn show(&self, number: u64, widths: Snapshot) -> Option<Snapshot> {
        let mut state = self.state();
        if state.attachments != number {
            return None;
        }
        state.widths = Some(widths.clone());
        Some(widths)
    }

    /// The widths a window starts from. None when this app never was a screen.
    #[must_use]
    pub fn widths(&self) -> Option<Snapshot> {
        self.state().widths.clone()
    }
}
