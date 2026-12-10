//! Putting a permission question to whoever is attached, from inside a turn. A tool runs on a
//! blocking thread deep inside a turn and the only person who can answer is behind an async socket,
//! so the question goes out as an event and the answer comes back on a plain [`std::sync::mpsc`]
//! receiver. Nobody attached means no: a question nobody can see is not a question.

use magi_proto::permit::{Action, Decision, Grant, Lifetime, Scope};
use magi_proto::{Cursor, HarnessEvent, ToolCallId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type OverrideCheck = Arc<dyn Fn(&Action) -> bool + Send + Sync>;

pub(crate) mod observing;
mod waiting;
pub(crate) use waiting::WaitError;

/// How long a question waits before it answers itself with a refusal.
const PATIENCE: Duration = Duration::from_secs(300);

thread_local! {
    /// Raised when whoever the questions asked on this thread are for has gone.
    static WITHDRAWN: std::cell::RefCell<Option<Arc<AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `ask` so that every question it puts on this thread is withdrawn once `withdrawn` is
/// raised, rather than left open until it times out.
pub(crate) fn withdrawable<T>(withdrawn: Arc<AtomicBool>, ask: impl FnOnce() -> T) -> T {
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            WITHDRAWN.with(|held| held.replace(None));
        }
    }
    WITHDRAWN.with(|held| held.replace(Some(withdrawn)));
    let _scope = Scope;
    ask()
}

/// Whether the questions asked on this thread have been withdrawn.
fn withdrawn() -> bool {
    WITHDRAWN.with(|held| {
        held.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
    })
}

/// The questions currently outstanding. Two maps, because a permission comes back as a
/// [`Decision`] and a general question as the id of a chosen option.
#[derive(Default)]
pub struct Pending {
    approvers: std::sync::atomic::AtomicUsize,
    forwarding: std::sync::atomic::AtomicUsize,
    waiting: Mutex<HashMap<ToolCallId, std::sync::mpsc::Sender<Decision>>>,
    choosing: Mutex<HashMap<ToolCallId, std::sync::mpsc::Sender<String>>>,
    /// Each open question as it was published, in the order asked. A question is an event and is
    /// never journalled, so this is the only place a screen that attaches later can learn of it.
    asked: Mutex<Vec<(ToolCallId, HarnessEvent)>>,
    grants: Mutex<Vec<Grant>>,
    profile_grants: Mutex<Vec<Grant>>,
    overrides: Mutex<Option<OverrideCheck>>,
}

/// Counts one controlling client able to answer permissions; decrements when it disconnects.
pub struct Approving<'a> {
    pending: &'a Pending,
    active: bool,
}

impl<'a> Approving<'a> {
    #[must_use]
    pub fn attach(pending: &'a Pending, active: bool) -> Self {
        if active {
            pending.approvers.fetch_add(1, Ordering::AcqRel);
        }
        Self { pending, active }
    }
}

impl Drop for Approving<'_> {
    fn drop(&mut self) {
        if self.active {
            self.pending.approvers.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Pending {
    #[must_use]
    pub fn approvers(&self) -> usize {
        self.approvers.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn has_approver(&self) -> bool {
        self.approvers() > 0
    }

    pub fn counts(&self) -> (usize, usize) {
        let mut approvals = self.forwarding.load(std::sync::atomic::Ordering::Relaxed);
        let mut questions = 0;
        for event in self.open() {
            match event {
                HarnessEvent::PermissionAsked { .. } => approvals += 1,
                HarnessEvent::Asked { .. } => questions += 1,
                _ => {}
            }
        }
        (approvals, questions)
    }

    pub fn cancel(&self) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.clear();
        }
        if let Ok(mut choosing) = self.choosing.lock() {
            choosing.clear();
        }
        if let Ok(mut asked) = self.asked.lock() {
            asked.clear();
        }
    }
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every question still waiting for an answer, oldest first, for a screen that has just
    /// attached: without this a turn waits on a prompt nobody was ever shown.
    #[must_use]
    pub fn open(&self) -> Vec<HarnessEvent> {
        self.asked
            .lock()
            .map(|asked| asked.iter().map(|(_, event)| event.clone()).collect())
            .unwrap_or_default()
    }

    fn opened(&self, id: &ToolCallId, event: HarnessEvent) {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push((id.clone(), event));
        }
    }

    fn closed(&self, id: &ToolCallId) {
        if let Ok(mut asked) = self.asked.lock() {
            asked.retain(|(open, _)| open != id);
        }
    }

    /// Seed the live standing and profile grants tracked for immediate re-evaluation of pending asks.
    pub fn seed_grants(&self, grants: Vec<Grant>, profile_grants: Vec<Grant>) {
        if let Ok(mut held) = self.grants.lock() {
            *held = grants;
        }
        if let Ok(mut held) = self.profile_grants.lock() {
            *held = profile_grants;
        }
    }

    /// Replace ephemeral active-profile grants.
    pub fn set_profile_grants(&self, profile_grants: Vec<Grant>) {
        if let Ok(mut held) = self.profile_grants.lock() {
            *held = profile_grants;
        }
    }

    /// Install a predicate identifying actions forced to ask (`magi.ask` / ambiguous commands).
    pub fn set_overrides(&self, check: OverrideCheck) {
        if let Ok(mut held) = self.overrides.lock() {
            *held = Some(check);
        }
    }

    /// Whether `action` is forced by `magi.ask`, `magi.deny`, or ambiguity.
    #[must_use]
    pub fn is_overridden(&self, action: &Action) -> bool {
        let check = self.overrides.lock().ok().and_then(|held| held.clone());
        check.is_some_and(|f| f(action))
    }

    fn ledger(&self) -> magi_tools::permit::Ledger {
        let grants = self
            .grants
            .lock()
            .map(|held| held.clone())
            .unwrap_or_default();
        let profile_grants = self
            .profile_grants
            .lock()
            .map(|held| held.clone())
            .unwrap_or_default();
        magi_tools::permit::Ledger::with_profile(grants, profile_grants)
    }

    /// Whether live standing or profile grants already cover `action`.
    #[must_use]
    pub fn allows(&self, action: &Action) -> bool {
        self.ledger().allows(action)
    }

    /// Scope choices to offer for `action`, omitting already-covered commands.
    #[must_use]
    pub fn offers_for(&self, action: &Action) -> Vec<Scope> {
        if self.is_overridden(action) {
            return vec![Scope::Once];
        }
        self.ledger().offers_for(action)
    }

    /// Deliver an answer to whoever is waiting for it, recording any new standing grant and
    /// immediately settling other queued asks covered by the updated ledger.
    pub fn answer(&self, id: &ToolCallId, decision: Decision) {
        let _ = self.answer_granting(id, decision);
    }

    /// Same as [`Self::answer`], returning the newly recorded standing grant when one was added.
    pub(crate) fn answer_granting(&self, id: &ToolCallId, decision: Decision) -> Option<Grant> {
        let action = self.asked.lock().ok().and_then(|asked| {
            asked.iter().find_map(|(open, event)| {
                if open == id
                    && let HarnessEvent::PermissionAsked { action, .. } = event
                {
                    Some(action.clone())
                } else {
                    None
                }
            })
        });
        self.closed(id);
        if let Ok(mut waiting) = self.waiting.lock()
            && let Some(sender) = waiting.remove(id)
        {
            let _ = sender.send(decision.clone());
        }
        let Decision::Allow { scope, lifetime } = decision else {
            return None;
        };
        let grant = magi_tools::permit::standing(&action?, &scope)?;
        if let Ok(mut held) = self.grants.lock()
            && !held.contains(&grant)
        {
            held.push(grant.clone());
        }
        let ledger = self.ledger();
        let covered: Vec<ToolCallId> = self
            .asked
            .lock()
            .map(|asked| {
                asked
                    .iter()
                    .filter_map(|(other_id, event)| match event {
                        HarnessEvent::PermissionAsked { action, offers, .. }
                            if offers.len() > 1
                                && !self.is_overridden(action)
                                && ledger.allows(action) =>
                        {
                            Some(other_id.clone())
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for other_id in covered {
            self.closed(&other_id);
            if let Ok(mut waiting) = self.waiting.lock()
                && let Some(sender) = waiting.remove(&other_id)
            {
                let _ = sender.send(Decision::Allow {
                    scope: Scope::Once,
                    lifetime,
                });
            }
        }
        Some(grant)
    }

    /// Register a question and hand back the end to wait on.
    fn register(
        &self,
        id: ToolCallId,
        event: HarnessEvent,
    ) -> Option<std::sync::mpsc::Receiver<Decision>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.waiting.lock().ok()?.insert(id.clone(), sender);
        self.opened(&id, event);
        Some(receiver)
    }

    /// Deliver a chosen option to whoever is waiting for it; an id nobody waits on is dropped.
    pub fn chose(&self, id: &ToolCallId, choice: String) {
        self.closed(id);
        let Ok(mut choosing) = self.choosing.lock() else {
            return;
        };
        if let Some(sender) = choosing.remove(id) {
            let _ = sender.send(choice);
        }
    }

    /// Register a general question and hand back the end to wait on.
    fn awaiting(
        &self,
        id: ToolCallId,
        event: HarnessEvent,
    ) -> Option<std::sync::mpsc::Receiver<String>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.choosing.lock().ok()?.insert(id.clone(), sender);
        self.opened(&id, event);
        Some(receiver)
    }

    /// Forget a chosen-option question.
    fn drop_choice(&self, id: &ToolCallId) {
        self.closed(id);
        if let Ok(mut choosing) = self.choosing.lock() {
            choosing.remove(id);
        }
    }

    /// Forget a question, so a timed-out one does not sit in the map for the session.
    fn forget(&self, id: &ToolCallId) {
        self.closed(id);
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.remove(id);
        }
    }
}

/// Asks by publishing an event, and waits on the channel.
pub struct Asker {
    pending: Arc<Pending>,
    publish: Box<dyn Fn(HarnessEvent) + Send + Sync>,
    cursor: Box<dyn Fn() -> Cursor + Send + Sync>,
    attached: Box<dyn Fn() -> bool + Send + Sync>,
    park_unattended: bool,
    local_first: bool,
    label: Option<String>,
    next: std::sync::atomic::AtomicU64,
    parent: Option<std::path::PathBuf>,
    stopped: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Asker {
    pub(crate) async fn serving(
        session: Arc<tokio::sync::Mutex<crate::session::Session>>,
        pending: Arc<Pending>,
        parent: Option<std::path::PathBuf>,
        label: Option<String>,
        park_unattended: bool,
    ) -> Self {
        let events = session.lock().await.publisher();
        let watched = Arc::clone(&pending);
        Self::new(
            pending,
            Box::new(move |event| {
                let _ = events.send(event);
            }),
            Box::new(|| Cursor::ZERO),
            Box::new(move || watched.has_approver()),
        )
        .parking(park_unattended)
        .prefer_local(true)
        .labeled(label)
        .forwarded(parent)
        .cancellable(Box::new(move || {
            session
                .try_lock()
                .is_ok_and(|held| held.busy() && held.cancel().is_requested())
        }))
    }

    /// An asker that publishes with `publish` and numbers its questions from zero.
    #[must_use]
    pub fn new(
        pending: Arc<Pending>,
        publish: Box<dyn Fn(HarnessEvent) + Send + Sync>,
        cursor: Box<dyn Fn() -> Cursor + Send + Sync>,
        attached: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            pending,
            publish,
            cursor,
            attached,
            park_unattended: false,
            local_first: false,
            label: None,
            next: std::sync::atomic::AtomicU64::new(0),
            parent: None,
            stopped: Box::new(|| false),
        }
    }

    #[must_use]
    pub fn parking(mut self, park: bool) -> Self {
        self.park_unattended = park;
        self
    }

    #[must_use]
    pub fn prefer_local(mut self, local: bool) -> Self {
        self.local_first = local;
        self
    }

    #[must_use]
    pub fn labeled(mut self, label: Option<String>) -> Self {
        self.label = label.filter(|s| !s.trim().is_empty());
        self
    }

    pub fn forwarded(mut self, parent: Option<std::path::PathBuf>) -> Self {
        self.parent = parent;
        self
    }

    pub fn cancellable(mut self, stopped: Box<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.stopped = stopped;
        self
    }

    /// Whether the turn was stopped, or whoever this question is for has gone.
    fn halted(&self) -> bool {
        (self.stopped)() || withdrawn()
    }

    fn wait<T>(
        &self,
        receiver: &std::sync::mpsc::Receiver<T>,
        patience: Duration,
    ) -> Result<T, WaitError> {
        let until = std::time::Instant::now() + patience;
        loop {
            if self.halted() {
                return Err(WaitError::Cancelled);
            }
            if std::time::Instant::now() >= until {
                return Err(WaitError::Expired);
            }
            match receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(answer) => return Ok(answer),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(WaitError::Unavailable);
                }
            }
        }
    }

    fn local(
        &self,
        tool: &str,
        action: &Action,
        advice: Option<&magi_proto::judging::Advice>,
        patience: Duration,
    ) -> Decision {
        use crate::events::PermissionOutcome;
        let mut trace = observing::Trace::new();
        if !(self.attached)() && !self.park_unattended {
            trace.finish(PermissionOutcome::Unavailable);
            return Decision::Deny;
        }
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(id) = unguessable('p', n) else {
            trace.finish(PermissionOutcome::Unavailable);
            return Decision::Deny;
        };
        if !self.pending.is_overridden(action) && self.pending.allows(action) {
            trace.finish(PermissionOutcome::Allowed);
            return Decision::Allow {
                scope: Scope::Once,
                lifetime: Lifetime::Session,
            };
        }
        let asked = HarnessEvent::PermissionAsked {
            cursor: (self.cursor)(),
            id: id.clone(),
            tool: tool.to_owned(),
            action: action.clone(),
            offers: self.pending.offers_for(action),
            advice: advice.cloned(),
        };
        let Some(receiver) = self.pending.register(id.clone(), asked.clone()) else {
            trace.finish(PermissionOutcome::Unavailable);
            return Decision::Deny;
        };
        (self.publish)(asked);
        trace.transition(PermissionOutcome::Offered);
        let answer = self.wait(&receiver, patience);
        self.pending.forget(&id);
        trace.result(&answer);
        answer.unwrap_or(Decision::Deny)
    }
}

impl magi_tools::approve::Approver for Asker {
    fn ask(&self, tool: &str, action: &Action) -> Decision {
        self.ask_advised(tool, action, None)
    }

    fn ask_advised(
        &self,
        tool: &str,
        action: &Action,
        advice: Option<&magi_proto::judging::Advice>,
    ) -> Decision {
        if self.halted() {
            observing::Trace::new().finish(crate::events::PermissionOutcome::Cancelled);
            return Decision::Deny;
        }
        if self.local_first && (self.attached)() {
            return self.local(tool, action, advice, PATIENCE);
        }
        if let Some(socket) = self.parent.as_deref() {
            let _waiting = Forwarding::new(&self.pending);
            return super::reviewing::forward_labeled(
                socket,
                self.label.as_deref(),
                tool,
                action,
                &|| self.halted(),
            );
        }
        self.local(tool, action, advice, PATIENCE)
    }
}

struct Forwarding<'a>(&'a Pending);

impl<'a> Forwarding<'a> {
    fn new(pending: &'a Pending) -> Self {
        pending
            .forwarding
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(pending)
    }
}

impl Drop for Forwarding<'_> {
    fn drop(&mut self) {
        self.0
            .forwarding
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl magi_tools::question::Asks for Asker {
    fn ask(&self, tool: &str, ask: &magi_proto::tooling::Ask) -> Option<String> {
        if self.halted() || (!(self.attached)() && !self.park_unattended) {
            // Nobody is looking, so nobody can answer; choosing on their behalf is what this prevents.
            return None;
        }
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = unguessable('q', n)?;
        let asked = HarnessEvent::Asked {
            cursor: (self.cursor)(),
            id: id.clone(),
            tool: tool.to_owned(),
            question: ask.question.clone(),
            options: ask.options.clone(),
            detail: ask.detail.clone(),
        };
        let receiver = self.pending.awaiting(id.clone(), asked.clone())?;
        (self.publish)(asked);

        // The same patience a permission gets. An unanswered question is not a refusal — the tool decides.
        let answer = self.wait(&receiver, PATIENCE).ok();
        self.pending.drop_choice(&id);
        answer
    }
}

/// The three ways a turn reaches whoever is attached: a permission, a question, and rows a tool
/// draws in itself. They have never travelled apart.
#[derive(Clone)]
pub struct Person {
    pub approver: Arc<dyn magi_tools::approve::Approver>,
    pub asks: Arc<dyn magi_tools::question::Asks>,
    pub holds: Arc<dyn magi_tools::holding::Holds>,
    /// What answers a question a tool puts to the session rather than to the person.
    pub knows: Arc<dyn magi_tools::holding::Answers>,
    /// The surfaces currently on screen, so a keypress reaches the one holding the rows.
    pub surfaces: Arc<crate::holder::Holding>,
    /// Who is asked about what no rule covers, and how the second model has been doing.
    pub standing: Arc<crate::judging::Standing>,
}

impl Person {
    /// Every face of one asker, plus the holder, which is not an asker: it spawns and pumps frames.
    #[must_use]
    pub fn of(
        asker: Arc<Asker>,
        holds: Arc<dyn magi_tools::holding::Holds>,
        knows: Arc<dyn magi_tools::holding::Answers>,
        surfaces: Arc<crate::holder::Holding>,
    ) -> Self {
        Self {
            approver: Arc::clone(&asker) as Arc<_>,
            asks: asker as Arc<_>,
            holds,
            knows,
            surfaces,
            standing: Arc::new(crate::judging::Standing::default()),
        }
    }
}

/// A question's id: its kind, its number and random hex, so it cannot be answered by guessing.
fn unguessable(kind: char, n: u64) -> Option<ToolCallId> {
    let hex = magi_ipc::random_hex(8).ok()?;
    Some(ToolCallId::new(format!("{kind}{n}-{hex}")))
}
#[cfg(test)]
#[path = "asking/tests.rs"]
mod tests;
