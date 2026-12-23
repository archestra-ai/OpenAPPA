use super::*;

pub(super) fn is_open_call(
    call: &ProposedCall,
    canonical: impl FnOnce() -> Option<Vec<u8>>,
    open: &OpenDispatch,
) -> bool {
    call.tool == open.tool && canonical().as_deref() == Some(open.bytes.as_slice())
}

/// Which dispatch a reported outcome belongs to, or why none can take
/// it. Total over everything the log shows: the reported call in the
/// engine's canonical domain and the dispatches this
/// trajectory has open. `canonical` is deferred because a report with
/// no open dispatch — the duplicate every crash recovery produces —
/// settles without canonicalizing anything.
///
/// A host call id selects one occurrence among parallel dispatches. A
/// legacy event without an id can report only when exactly one dispatch
/// is open; a byte match among several occurrences would be a guess.
pub(super) fn classify_report_identified<'a>(
    call: &ProposedCall,
    call_id: Option<&str>,
    canonical: impl FnOnce() -> Option<Vec<u8>>,
    open: &[OpenDispatch],
    bindings: impl Iterator<Item = appa_eventlog::CallBinding<'a>>,
    trajectory: &appa_engine::value::TrajectoryId,
) -> Result<appa_engine::value::DispatchId, UnreportableOutcome> {
    let open = match call_id {
        Some(call_id) => {
            let Some(binding) = bindings
                .into_iter()
                .find(|binding| binding.trajectory == trajectory && binding.call_id == call_id)
            else {
                return Err(UnreportableOutcome::NoOpenDispatch);
            };
            let Some(open) = open.iter().find(|open| open.id == *binding.dispatch) else {
                return Err(UnreportableOutcome::NoOpenDispatch);
            };
            open
        }
        None => {
            let [open] = open else {
                return Err(UnreportableOutcome::NoOpenDispatch);
            };
            open
        }
    };
    if !is_open_call(call, canonical, open) {
        return Err(UnreportableOutcome::ByteMismatch);
    }
    Ok(open.id.clone())
}

/// Whether an open dispatch is an identified spawn: a spawn the harness named with a call id.
/// The harness reports its result under that id, so a report or a proposal that carries none
/// never concerns it, for as long as it is open.
pub(super) fn identified_spawn<'a>(
    engine: &crate::engine::RuntimeEngine,
    view: &EngineView,
    mut bindings: impl Iterator<Item = appa_eventlog::CallBinding<'a>>,
    trajectory: &appa_engine::value::TrajectoryId,
    open: &OpenDispatch,
) -> bool {
    bindings.any(|binding| binding.trajectory == trajectory && *binding.dispatch == open.id)
        && !matches!(
            engine.fork_status(view, &appa_engine::value::ForkId::of(&open.id)),
            ForkStatus::Unprepared
        )
}

/// Whether an open dispatch is an identified spawn whose child runs on past its parent's
/// turn: its fork is bound to a live child.
pub(super) fn child_runs_on<'a>(
    engine: &crate::engine::RuntimeEngine,
    view: &EngineView,
    bindings: impl Iterator<Item = appa_eventlog::CallBinding<'a>>,
    trajectory: &appa_engine::value::TrajectoryId,
    open: &OpenDispatch,
) -> bool {
    identified_spawn(engine, view, bindings, trajectory, open)
        && matches!(
            engine.fork_status(view, &appa_engine::value::ForkId::of(&open.id)),
            ForkStatus::Bound(child) if engine.liveness(view, &child) == Liveness::Live
        )
}

/// Whether a single spawn whose child names it as `naming` waits behind the family's single
/// spawns in flight: behind any of them when its child may name none, and behind one whose
/// child may name none otherwise. The one rule a release and a held spawn's recheck both read.
pub(in crate::api) fn single_spawn_waits(
    engine: &crate::engine::RuntimeEngine,
    view: &EngineView,
    log: &appa_eventlog::Log,
    naming: SpawnNaming,
) -> bool {
    let in_flight = engine.forks_in_flight(view);
    match naming {
        SpawnNaming::Unnamed => !in_flight.is_empty(),
        SpawnNaming::Named if in_flight.is_empty() => false,
        SpawnNaming::Named => {
            // One pass over the host records, however many forks wait: a spawn the host gave
            // no call id has no binding, and its child names it no more than an unnamed one's.
            let named: std::collections::HashSet<&appa_engine::value::DispatchId> = log
                .call_bindings()
                .filter(|binding| binding.naming == SpawnNaming::Named)
                .map(|binding| binding.dispatch)
                .collect();
            in_flight.iter().any(|fork| !named.contains(fork.dispatch()))
        }
    }
}

pub(super) const REPLAY_LIMIT: u32 = 8;

/// What an append binds beside its facts: a proposal's host call id, the prompt a fan-out
/// spawn it releases is keyed by, the spawn it is and the invocation it runs in, which take a
/// declaration ahead; or the declaration an approved remedy applies.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Opening<'a> {
    calls: &'a [(String, ProposedCall)],
    call_id: Option<&'a str>,
    prompt: Option<&'a PromptKey>,
    spawn: Option<SpawnKind>,
    invocation: Option<appa_eventlog::InvocationNonce>,
    applies: Option<&'a AheadClaim<'a>>,
    took: Option<&'a Took>,
}

/// Where a spawn's proposal leaves the declaration its call or invocation durably took, as the
/// commit that decided it (or the record a replay answered from) says.
pub(super) type Took = std::sync::Mutex<Option<appa_eventlog::AheadAttempt>>;

impl Opening<'_> {
    /// How the child of the single spawn this proposal is names it; unnamed for every other
    /// proposal and occasion.
    fn naming(&self) -> SpawnNaming {
        match self.spawn {
            Some(SpawnKind::Single(naming)) => naming,
            Some(SpawnKind::FanOut) | None => SpawnNaming::Unnamed,
        }
    }

    /// What this proposal's call already took, or its invocation reserved.
    fn recorded(&self, ahead: &AheadState, trajectory: &TrajectoryId) -> Option<appa_eventlog::AheadAttempt> {
        match (self.call_id, self.invocation) {
            (Some(call_id), _) => ahead.assignment(trajectory, call_id).flatten().cloned(),
            (None, Some(invocation)) => ahead.reservation_of(trajectory, invocation).cloned(),
            (None, None) => None,
        }
    }
}

/// What a spawn's block does with the declaration it took, judged at the position and under
/// the revision the judgment commits at.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Judgment {
    Settled(appa_eventlog::AheadOutcome),
    /// Apply the declaration through this offer, with the arguments it was recorded with.
    Apply {
        offer: OfferId,
        arguments: RemedyArguments,
    },
    /// The block's fitting offer no longer stands, as any movement of the family, the
    /// trajectory's flow or the policy leaves it: a fresh decision offers it again.
    Stale,
}

/// The declaration offer of a block that fits a return's arguments.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Fit {
    Live(OfferId),
    /// The fitting offer no longer stands: a fresh decision offers it again.
    Stale,
    /// The fitting offer was executed or refused, as another delivery of the call leaves it.
    Ended,
    /// No offer of the block declares the route the arguments ask for.
    Unfit,
    /// The caller can correct the declaration or choose a different offer.
    Invalid(String),
}

/// A judged host write's failure: the deriver's own refusal, or the store's.
enum Judged<Refusal> {
    Refused(Refusal),
    Failed(EventError),
}

impl<Refusal> From<EventError> for Judged<Refusal> {
    fn from(error: EventError) -> Self {
        Judged::Failed(error)
    }
}

/// The most external-resolution rounds (consult batches) one decision at one policy revision
/// gathers before refusing operationally. A decision whose append meets a moved head, while
/// this view now serves that head, is made again there with fresh evidence and a fresh
/// budget; [`PUBLISHES_FOLLOWED`] bounds those attempts, the first one included.
/// Gathering closes at least one ask per round, so the cap bounds how long one decision
/// asks, not whether it converges: it stops a gathering bug or a hostile external, and also
/// a call whose staged rewrites owe more batches than this (each candidate judged in turn
/// can owe a selector read and a member lookup).
pub(in crate::api) const RESOLUTION_ROUNDS: u32 = 8;

/// How many publishes one event follows before it refuses. Each one means the head moved
/// while the event was decided; a run this long is a publisher looping, not a policy change.
/// Exceeding it surfaces [`EventError::PolicyMoved`], an operational refusal the harness
/// retries: the next attempt decides at the head.
pub(super) const PUBLISHES_FOLLOWED: u32 = 4;

/// What one attempt of an event may read before it decides: the log as this
/// attempt rebuilt it. A branch's parent, the dispatch it has open, the
/// trajectory an offer belongs to — all are answered from here, so a
/// replay after a lost race reads the state that actually won rather
/// than the state it first saw.
pub(crate) struct Decided<'a> {
    session: &'a Session,
    pub(super) policy: &'a crate::engine::PolicyEngine<'a>,
    pub(in crate::api) view: &'a EngineView,
    pub(in crate::api) log: &'a appa_eventlog::Log,
}

impl Session {
    pub(in crate::api) fn open_fan_out_call_id(&self, prompt: &PromptKey) -> Result<Option<String>, EventError> {
        self.with_view(|context| Ok(context.open_fan_out_binding(prompt).map(|(id, _)| id)))
    }

    /// Read the family's log as it stands, without an event: the view under this event's
    /// deployment snapshot.
    pub(super) fn with_view<T>(
        &self,
        read: impl FnOnce(&Decided<'_>) -> Result<T, EventError>,
    ) -> Result<T, EventError> {
        let log = self.inner.log(&self.root)?;
        let deployment = self.deployment();
        let policy = self.inner.resolve_policy(&deployment, &log)?;
        let view = policy.rebuild_view(&log).map_err(EventError::from)?;
        read(&Decided {
            session: self,
            policy: &policy,
            view: &view,
            log: &log,
        })
    }

    /// Record one host observation judged at the position it is written at and under the
    /// policy revision it commits at: the derivation runs inside the compare-and-swap on the
    /// view of that revision, and the write is fenced at it. A publish between the judgment
    /// and the write writes nothing; when this view now serves the head the judgment is made
    /// again there, and otherwise the operational [`EventError::PolicyMoved`] reaches the host.
    pub(crate) fn append_host_judged<Refusal: From<EventError>, Answer>(
        &self,
        derive: impl Fn(&Decided<'_>) -> Result<(Option<appa_eventlog::HostObservation>, Answer), Refusal>,
    ) -> Result<Answer, Refusal> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let deployment = self.deployment();
            // Resolved before the step, as a decision's drive does: resolving may read through
            // a connection of its own, which a step holding one must not wait on.
            let policy = self.inner.resolve_policy(&deployment, &self.inner.log(&self.root)?)?;
            let written = self.inner.write_host::<Judged<Refusal>, Answer>(&self.root, |log| {
                let view = policy.rebuild_view(log).map_err(EventError::from)?;
                let revision = appa_engine::profile::PolicyRevision::new(deployment.serving_revision()?);
                let (observation, answer) = derive(&Decided {
                    session: self,
                    policy: &policy,
                    view: &view,
                    log,
                })
                .map_err(Judged::Refused)?;
                Ok((
                    observation.map(|observation| crate::api::HostWrite::judged(observation, revision)),
                    answer,
                ))
            });
            match written {
                Err(Judged::Failed(EventError::PolicyMoved { .. }))
                    if attempt < PUBLISHES_FOLLOWED && self.follow_head(&deployment) =>
                {
                    tracing::debug!(root = %self.root.0, attempt, "a publish moved the head under the judgment: judging again at the head");
                }
                Ok(answer) => return Ok(answer),
                Err(Judged::Refused(refusal)) => return Err(refusal),
                Err(Judged::Failed(error)) => return Err(error.into()),
            }
        }
    }
}

impl Decided<'_> {
    pub(super) fn raw_return_floor(&self) -> bool {
        matches!(
            self.engine().return_policy_of(self.view, &self.session.trajectory),
            Some(appa_engine::fact::ReturnPolicy::Crossing(
                appa_engine::fact::CrossingReturn { sanitizer: None, .. }
            ))
        )
    }

    /// An unnamed single spawn binds whichever child starts naming no spawn, so it is released
    /// only while no single spawn of the family waits for its child. A named one's child
    /// presents its binding, so it waits beside other named spawns, but not beside an unnamed
    /// one: that one's child would no longer be the only candidate. A fan-out spawn's children
    /// bind by the prompt it was released under, so it waits only on another fan-out of the
    /// same prompt. Answers the prompt a released fan-out binds.
    fn fan_out_gate(
        &self,
        facts: &[appa_engine::fact::Fact],
        opens_dispatch: bool,
        opening: Opening<'_>,
    ) -> Result<Option<String>, EventError> {
        let released = facts.iter().find_map(|fact| match fact {
            appa_engine::fact::Fact::ForkPrepared { kind, .. } => Some(*kind),
            _ => None,
        });
        match (opens_dispatch, released) {
            (true, Some(appa_engine::transition::SpawnKind::Single)) if self.single_spawn_waits(opening.naming()) => {
                Err(EventError::SpawnOutstanding)
            }
            (true, Some(appa_engine::transition::SpawnKind::FanOut)) => match (opening.call_id, opening.prompt) {
                (Some(_), Some(prompt)) if self.open_fan_out(prompt).is_some() => Err(EventError::FanOutOutstanding),
                (Some(_), Some(prompt)) => Ok(Some(prompt.0.clone())),
                _ => Err(EventError::FanOutUnkeyed),
            },
            _ => Ok(None),
        }
    }

    pub(super) fn single_spawn_waits(&self, naming: SpawnNaming) -> bool {
        single_spawn_waits(self.engine(), self.view, self.log, naming)
    }

    /// The host's record of this decision: the call id the dispatch it opens is bound to, or
    /// the batch a denied proposal is answered from.
    ///
    /// A spawn's first decision also takes the declaration ahead its trajectory has live, in
    /// the same batch, so the declaration has one owner and commits with that decision or not
    /// at all. A call's later decisions take nothing; a spawn without a call id reserves the
    /// declaration for its invocation instead.
    fn host_record(
        &self,
        facts: &[appa_engine::fact::Fact],
        opening: Opening<'_>,
        opens_dispatch: Option<appa_engine::value::DispatchId>,
        fan_out_prompt: Option<String>,
    ) -> Result<
        (
            Option<appa_eventlog::HostObservation>,
            Option<appa_eventlog::AheadAttempt>,
        ),
        EventError,
    > {
        let trajectory = &self.session.trajectory;
        // Only a spawn takes a declaration, so only a spawn's decision reads them.
        let ahead = opening.spawn.map(|_| AheadState::fold(self.log.host_records()));
        let observation = self.host_observation(facts, opening, opens_dispatch, fan_out_prompt, ahead.as_ref())?;
        let took = ahead
            .as_ref()
            .and_then(|ahead| match (&observation, opening.recorded(ahead, trajectory)) {
                (_, Some(recorded)) => Some(recorded),
                (
                    Some(
                        appa_eventlog::HostObservation::CallBound { ahead: taken, .. }
                        | appa_eventlog::HostObservation::CallDenied { ahead: taken, .. },
                    ),
                    None,
                ) => taken.clone(),
                (Some(appa_eventlog::HostObservation::AheadReserved { attempt, .. }), None) => Some(attempt.clone()),
                _ => None,
            });
        Ok((observation, took))
    }

    fn host_observation(
        &self,
        facts: &[appa_engine::fact::Fact],
        opening: Opening<'_>,
        opens_dispatch: Option<appa_engine::value::DispatchId>,
        fan_out_prompt: Option<String>,
        ahead: Option<&AheadState>,
    ) -> Result<Option<appa_eventlog::HostObservation>, EventError> {
        let trajectory = &self.session.trajectory;
        let takes = |call_id: &str| {
            let ahead = ahead?;
            match ahead.assignment(trajectory, call_id) {
                None => ahead.live(trajectory).cloned(),
                Some(_) => None,
            }
        };
        Ok(match (opening.call_id, opens_dispatch) {
            (Some(call_id), Some(dispatch)) => {
                if call_id.is_empty()
                    || self
                        .log
                        .call_bindings()
                        .any(|binding| *binding.trajectory == self.session.trajectory && binding.call_id == call_id)
                {
                    return Err(EventError::CallIdReused);
                }
                Some(appa_eventlog::HostObservation::CallBound {
                    trajectory: self.session.trajectory.clone(),
                    call_id: call_id.to_string(),
                    dispatch,
                    prompt: fan_out_prompt,
                    ahead: takes(call_id),
                    naming: opening.naming(),
                })
            }
            // A decided proposal batch that opens nothing denied the call: bind the host
            // id to the decision's batch identity, so a repeat of this delivery is
            // answered from the record rather than decided again with fresh offers.
            (Some(call_id), None) if !call_id.is_empty() => facts.iter().find_map(|fact| match fact {
                appa_engine::fact::Fact::ProposalBatchDecided { batch, released, .. } if released.is_empty() => {
                    Some(appa_eventlog::HostObservation::CallDenied {
                        trajectory: self.session.trajectory.clone(),
                        call_id: call_id.to_string(),
                        batch: batch.as_str().to_string(),
                        ahead: takes(call_id),
                    })
                }
                _ => None,
            }),
            (None, _) => match (ahead, opening.invocation) {
                (Some(ahead), Some(invocation)) if ahead.reservation_of(trajectory, invocation).is_none() => ahead
                    .live(trajectory)
                    .map(|attempt| appa_eventlog::HostObservation::AheadReserved {
                        trajectory: trajectory.clone(),
                        attempt: attempt.clone(),
                        invocation,
                    }),
                _ => None,
            },
            _ => None,
        })
    }

    /// The declaration a blocked spawn took, judged: a fan-out spawn, a changed label, a turn
    /// boundary since the declaration, and no offer of the block that fits it each settle it;
    /// otherwise the block's fitting declaration offer applies it.
    pub(super) fn judge(&self, ahead: &AheadState, claim: &AheadClaim<'_>) -> Result<Judgment, EventError> {
        use appa_eventlog::AheadOutcome;
        let trajectory = &self.session.trajectory;
        let declared = ahead.declared(trajectory, claim.attempt).ok_or_else(|| {
            EventError::EngineInvariant("a spawn took a declaration its family never recorded".to_string())
        })?;
        if claim.spawn == SpawnKind::FanOut {
            return Ok(Judgment::Settled(AheadOutcome::FanOut));
        }
        let label = declared.label.under(self.engine().registry().trust_chain());
        if self.engine().label_of(self.view, trajectory) != Some(label) {
            return Ok(Judgment::Settled(AheadOutcome::Lapsed));
        }
        if ahead.cleared(trajectory, declared) {
            return Ok(Judgment::Settled(AheadOutcome::Ended));
        }
        Ok(match self.fitting_offer(claim.offers, &declared.arguments) {
            Fit::Live(offer) => Judgment::Apply {
                offer,
                arguments: declared.arguments.clone(),
            },
            Fit::Stale => Judgment::Stale,
            Fit::Ended | Fit::Unfit | Fit::Invalid(_) => Judgment::Settled(AheadOutcome::Unfit),
        })
    }

    /// A declaration made ahead must still pass the committing policy, just like
    /// one carried by the spawn. Neither may fall back to another return route.
    pub(super) fn fitting_offer(&self, offers: &[appa_runtime_api::OfferedRemedy], arguments: &RemedyArguments) -> Fit {
        match self.engine().check_declaration(
            self.view,
            &self.session.trajectory,
            arguments,
            crate::engine::DeclarationSite::Spawn(offers),
        ) {
            Ok(checked) => self.offer_for_route(offers, &checked.route),
            Err(detail) => Fit::Invalid(detail),
        }
    }

    /// Only an offer that declares and asks no authority fits.
    pub(super) fn offer_for_route(
        &self,
        offers: &[appa_runtime_api::OfferedRemedy],
        route: &appa_runtime_api::OfferedReturn,
    ) -> Fit {
        let trajectory = &self.session.trajectory;
        let fitting: Vec<(OfferId, crate::api::OfferStanding)> = offers
            .iter()
            .filter(|offer| offer.returns.as_ref() == Some(route))
            .filter_map(|offer| crate::engine::resolve_rendered(self.log, &OfferId(offer.id.clone())))
            .filter(|offer| self.engine().offer_declares_only(self.view, trajectory, offer))
            .map(|offer| {
                let standing = self.engine().offer_standing(self.view, trajectory, &offer);
                (offer, standing)
            })
            .collect();
        let live = fitting
            .iter()
            .find(|(_, standing)| matches!(standing, crate::api::OfferStanding::Live(_)));
        match live {
            Some((offer, _)) => Fit::Live(offer.clone()),
            None if fitting
                .iter()
                .any(|(_, standing)| matches!(standing, crate::api::OfferStanding::Stale)) =>
            {
                Fit::Stale
            }
            None if !fitting.is_empty() => Fit::Ended,
            None => Fit::Unfit,
        }
    }

    pub(in crate::api) fn engine(&self) -> &crate::engine::RuntimeEngine {
        self.policy.engine()
    }

    pub(super) fn open_dispatches(&self) -> Vec<OpenDispatch> {
        self.engine().open_dispatches(self.view, &self.session.trajectory)
    }

    pub(super) fn identified_spawn(&self, open: &OpenDispatch) -> bool {
        identified_spawn(
            self.engine(),
            self.view,
            self.log.call_bindings(),
            &self.session.trajectory,
            open,
        )
    }

    pub(super) fn canonical_bytes(&self, call: &ProposedCall) -> Option<Vec<u8>> {
        self.engine().canonical_bytes(call)
    }

    pub(super) fn classify_report(
        &self,
        call: &ProposedCall,
        call_id: Option<&str>,
    ) -> Result<appa_engine::value::DispatchId, EventError> {
        let open = self.open_dispatches();
        // A report without a call id never names an identified spawn: its result comes under
        // its own call id.
        let named: Vec<OpenDispatch> = match call_id {
            Some(_) => open.clone(),
            None => open
                .iter()
                .filter(|open| !self.identified_spawn(open))
                .cloned()
                .collect(),
        };
        self.classify_among(call, call_id, &named, &open)
    }

    /// The spawn a resume names. A resume carries no call id, so the child it names picks
    /// the spawn whose fork is bound to it, when the call matches that spawn byte for byte;
    /// with no such spawn open, the resume is classified as any spawn's report.
    pub(super) fn classify_resume(
        &self,
        call: &ProposedCall,
        child: &TrajectoryId,
    ) -> Result<appa_engine::value::DispatchId, EventError> {
        let open = self.open_dispatches();
        let bound: Vec<OpenDispatch> = open
            .iter()
            .filter(|open| {
                matches!(
                    self.fork_status(&appa_engine::value::ForkId::of(&open.id)),
                    ForkStatus::Bound(bound) if bound == *child
                )
            })
            .cloned()
            .collect();
        match bound.as_slice() {
            [spawn] if is_open_call(call, || self.canonical_bytes(call), spawn) => Ok(spawn.id.clone()),
            [_] => Err(self
                .session
                .refuse_report(UnreportableOutcome::ByteMismatch, call, &open)),
            _ => self.classify_spawn_report(call, None),
        }
    }

    /// A spawn's own report: its result, or a resume that names it by the call alone. Every
    /// open dispatch can be the one it names.
    pub(super) fn classify_spawn_report(
        &self,
        call: &ProposedCall,
        call_id: Option<&str>,
    ) -> Result<appa_engine::value::DispatchId, EventError> {
        let open = self.open_dispatches();
        self.classify_among(call, call_id, &open, &open)
    }

    pub(super) fn classify_among(
        &self,
        call: &ProposedCall,
        call_id: Option<&str>,
        named: &[OpenDispatch],
        open: &[OpenDispatch],
    ) -> Result<appa_engine::value::DispatchId, EventError> {
        match classify_report_identified(
            call,
            call_id,
            || self.canonical_bytes(call),
            named,
            self.log.call_bindings(),
            &self.session.trajectory,
        ) {
            Ok(dispatch) => Ok(dispatch),
            // A bound id whose dispatch left the open set is the duplicate every crash
            // recovery produces: the report belongs to the closed occurrence, and the
            // engine re-answers it from the record. Only a byte-exact repeat is one.
            Err(UnreportableOutcome::NoOpenDispatch) => match self.classify_closed_report(call, call_id) {
                Some(dispatch) => Ok(dispatch),
                None => Err(self
                    .session
                    .refuse_report(UnreportableOutcome::NoOpenDispatch, call, open)),
            },
            Err(case) => Err(self.session.refuse_report(case, call, open)),
        }
    }

    /// The closed dispatch a repeated report belongs to: the one the host's call id is bound
    /// to, when the report carries that call byte for byte. Anything else — an unknown id, an
    /// id bound to different bytes — is no replay and classifies nothing.
    pub(super) fn classify_closed_report(
        &self,
        call: &ProposedCall,
        call_id: Option<&str>,
    ) -> Option<appa_engine::value::DispatchId> {
        let call_id = call_id?;
        let binding = self
            .log
            .call_bindings()
            .find(|binding| *binding.trajectory == self.session.trajectory && binding.call_id == call_id)?;
        if self.open_dispatches().iter().any(|open| open.id == *binding.dispatch) {
            return None;
        }
        let recorded = self.engine().recorded_dispatch_call(self.view, binding.dispatch)?;
        is_open_call(call, || self.canonical_bytes(call), &recorded).then(|| binding.dispatch.clone())
    }

    /// The batch identity this proposal was already decided under, when the host's call id
    /// names a recorded decision: the batch that released the bound dispatch, or the batch a
    /// denial was recorded under while its block still stands. A bound id naming different
    /// bytes is a reused id, refused; a denied id whose block no longer stands is a fresh
    /// proposal, so the deny → remedy → re-propose round decides anew.
    pub(super) fn replay_batch(
        &self,
        call: &ProposedCall,
        call_id: Option<&str>,
    ) -> Result<Option<crate::engine::ReplayProposal>, EventError> {
        let Some(call_id) = call_id else {
            return Ok(None);
        };
        if let Some(binding) = self
            .log
            .call_bindings()
            .find(|binding| *binding.trajectory == self.session.trajectory && binding.call_id == call_id)
        {
            let recorded = self
                .engine()
                .recorded_dispatch_call(self.view, binding.dispatch)
                .ok_or_else(|| EventError::EngineInvariant("a bound call names no recorded dispatch".to_string()))?;
            if !is_open_call(call, || self.canonical_bytes(call), &recorded) {
                return Err(EventError::CallIdReused);
            }
            let batch = self
                .engine()
                .decided_batch_of(self.view, binding.dispatch)
                .ok_or_else(|| EventError::EngineInvariant("a bound call names no decided batch".to_string()))?;
            return Ok(Some(crate::engine::ReplayProposal {
                batch,
                position: binding.position,
                dispatch: Some(binding.dispatch.clone()),
            }));
        }
        if let Some((batch, position)) = self.log.denied_call_position(&self.session.trajectory, call_id) {
            let batch = ProposalBatchId::new(batch);
            if self
                .view
                .views(&self.session.trajectory)
                .is_some_and(|v| v.proposal_block(&batch, position as u32).is_some())
            {
                return Ok(Some(crate::engine::ReplayProposal {
                    batch,
                    position,
                    dispatch: None,
                }));
            }
        }
        Ok(None)
    }

    /// Is a call this trajectory has open one the harness gave no identity for? Its outcome can
    /// only be matched by tool and bytes, which cannot tell two calls apart, so nothing else may
    /// open beside it.
    pub(super) fn has_unbound_open_dispatch(&self) -> bool {
        self.open_dispatches().iter().any(|open| {
            !self
                .log
                .call_bindings()
                .any(|binding| *binding.trajectory == self.session.trajectory && *binding.dispatch == open.id)
        })
    }

    /// Whether an open dispatch's result can wait for the agent past the turn it was made in.
    /// The user answers the root's agent in a later turn, so a result staged there keeps the
    /// offers that still stand. A call the host did not identify is not kept, because it would refuse the host's
    /// next one; nor is a child's, because a child returns only once nothing of it is open.
    pub(super) fn waits_past_the_turn(&self, open: &OpenDispatch) -> bool {
        self.session.trajectory == self.session.root
            && self.log.call_bindings().any(|binding| *binding.dispatch == open.id)
            && self
                .view
                .views(&self.session.trajectory)
                .is_some_and(|views| views.is_acceptable(&open.id))
    }

    pub(super) fn parent_of(&self, child: &TrajectoryId) -> Option<TrajectoryId> {
        self.engine().parent_of(self.view, child)
    }

    pub(super) fn offer_pursuer(&self, offer: &OfferId) -> Option<TrajectoryId> {
        self.engine().offer_pursuer(self.view, offer)
    }

    /// What a child bound to `fork` is told at its start, where the fork's policy shapes its return.
    pub(super) fn fork_return_contract(&self, fork: &appa_engine::value::ForkId) -> Option<String> {
        self.engine()
            .fork_return_contract(self.view, &self.session.trajectory, fork)
    }

    /// What this trajectory's single-spawn `dispatch` answers its result with once its child's
    /// answer was deferred; `None` for fan-out spawns (whose own result is a launch receipt) and
    /// every other dispatch.
    pub(super) fn deferral_notice(&self, dispatch: &appa_engine::value::DispatchId) -> Option<String> {
        self.engine()
            .deferred_return_of(self.view, &self.session.trajectory, dispatch)
            .map(|deferred| self.engine().deferral_notice(&deferred, &self.session.presentation))
    }

    /// The dispatch this trajectory's call `call_id` was released as.
    pub(super) fn spawn_dispatch(&self, call_id: &str) -> Option<appa_engine::value::DispatchId> {
        self.log
            .call_bindings()
            .find(|binding| binding.trajectory == &self.session.trajectory && binding.call_id == call_id)
            .map(|binding| binding.dispatch.clone())
    }

    /// The `call_id` this trajectory's spawn `dispatch` was released as.
    pub(super) fn spawn_call_id(&self, dispatch: &appa_engine::value::DispatchId) -> Option<String> {
        self.log
            .call_bindings()
            .find(|binding| binding.trajectory == &self.session.trajectory && binding.dispatch == dispatch)
            .map(|binding| binding.call_id.to_string())
    }

    pub(super) fn child_end(&self, child: &TrajectoryId) -> super::child::ChildEnd {
        let deferred = self.parent_of(child).is_some_and(|parent| {
            self.engine()
                .deferred_returns(self.view, &parent)
                .iter()
                .any(|deferred| deferred.id.child() == child)
        });
        match deferred {
            true => super::child::ChildEnd::Deferred,
            false => super::child::ChildEnd::Void,
        }
    }

    pub(super) fn fork_status(&self, fork: &appa_engine::value::ForkId) -> ForkStatus {
        self.engine().fork_status(self.view, fork)
    }

    pub(super) fn latest_return(&self, child: &TrajectoryId) -> Option<String> {
        self.engine().latest_return(self.view, child)
    }

    pub(super) fn open_fan_out_binding(&self, prompt: &PromptKey) -> Option<(String, appa_engine::value::ForkId)> {
        let settled = self.log.settled_calls();
        self.log
            .call_bindings()
            .filter(|binding| binding.prompt == Some(prompt.0.as_str()))
            .filter(|binding| !settled.contains(&(binding.trajectory, binding.call_id)))
            .find_map(|binding| {
                let fork = appa_engine::value::ForkId::of(binding.dispatch);
                matches!(self.fork_status(&fork), ForkStatus::FanOut).then(|| (binding.call_id.to_string(), fork))
            })
    }

    /// The fan-out spawn released under this prompt that still binds children: its fork
    /// prepared, its call not reported finished, its parent live.
    pub(super) fn open_fan_out(&self, prompt: &PromptKey) -> Option<appa_engine::value::ForkId> {
        self.open_fan_out_binding(prompt).map(|(_, fork)| fork)
    }

    /// The fork a fan-out spawn's child binds to: the one it already has, else a new member
    /// of the fan-out released under its prompt.
    pub(super) fn fan_out_fork(
        &self,
        child: &TrajectoryId,
        prompt: &PromptKey,
    ) -> Result<appa_engine::value::ForkId, EventError> {
        match self.engine().fork_of(self.view, child) {
            Some(fork) => Ok(fork),
            None => self.open_fan_out(prompt).ok_or(EventError::SpawnNotTaken),
        }
    }

    pub(super) fn in_flight_fork(&self, child: &TrajectoryId) -> Result<appa_engine::value::ForkId, EventError> {
        if let Some(fork) = self.engine().fork_of(self.view, child) {
            return Ok(fork);
        }
        match self.engine().forks_in_flight(self.view).as_slice() {
            [fork] => Ok(fork.clone()),
            [] => Err(EventError::SpawnNotTaken),
            _ => Err(EventError::SpawnAmbiguous),
        }
    }
}

impl Session {
    /// Decide one event at the head. A decision made at a revision a publish moved past does
    /// not commit ([`EventError::PolicyMoved`]); when this view now serves the head, the event
    /// is decided afresh there, consults included: an answer gathered for the earlier
    /// revision's question is not carried to the next.
    pub(super) async fn drive_with_evidence(
        &self,
        mut event: impl FnMut(&Decided<'_>, Vec<ExternalEvidence>) -> Result<EngineEvent, EventError>,
        elicitation: Option<&Elicitation>,
        ruling: Option<appa_runtime_api::Ruling>,
        occasion: Occasion<'_>,
    ) -> Result<EngineDecision, EventError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let deployment = self.deployment();
            match self
                .drive_at(&deployment, &mut event, elicitation, ruling, occasion)
                .await
            {
                Err(EventError::PolicyMoved { .. })
                    if attempt < PUBLISHES_FOLLOWED && self.follow_head(&deployment) =>
                {
                    tracing::debug!(
                        root = %self.root.0,
                        attempt,
                        "a publish moved the head under the decision: deciding again at the head"
                    );
                }
                decided => return decided,
            }
        }
    }

    pub(super) async fn drive_at(
        &self,
        deployment: &Deployment,
        mut event: impl FnMut(&Decided<'_>, Vec<ExternalEvidence>) -> Result<EngineEvent, EventError>,
        elicitation: Option<&Elicitation>,
        ruling: Option<appa_runtime_api::Ruling>,
        occasion: Occasion<'_>,
    ) -> Result<EngineDecision, EventError> {
        let opening = match occasion {
            Occasion::Proposal {
                call_id,
                prompt,
                spawn,
                invocation,
                took,
            } => Opening {
                call_id,
                prompt,
                spawn,
                invocation,
                applies: None,
                took: Some(took),
                calls: &[],
            },
            Occasion::Batch(calls) => Opening {
                calls,
                ..Opening::default()
            },
            Occasion::AheadApply { claim, .. } => Opening {
                applies: Some(claim),
                ..Opening::default()
            },
            Occasion::Report { .. } | Occasion::Remedy { .. } | Occasion::Other => Opening::default(),
        };
        let opened = self.inner.log(&self.root)?;
        let policy = self.inner.resolve_policy(deployment, &opened)?;
        tracing::Span::current().record(
            "appa.policy.id",
            match policy.engine().revision() {
                Some(revision) => format!("{}@{revision}", opened.deployment()),
                None => crate::engine::policy_file_key(opened.policy_file()),
            },
        );
        // The family's opening pins one principal for every trajectory and consult round.
        let pinned = match opened.facts().first() {
            Some(appa_engine::fact::Fact::TrajectoryOpened(opening)) => opening.principal.clone(),
            _ => None,
        };
        let principal = pinned.as_ref();
        let mut prefix = Some(opened);

        // External answers carry the exact call or group they answered for, and the
        // engine matches them only while that is still the one in front of it — a
        // rewritten call is annotated afresh by construction, so this loop carries
        // evidence blindly. Every round either decides or gathers an answer the engine
        // did not hold. Rounds are finite, so a round that changes nothing is the only
        // way this loop fails to converge.
        let mut evidence: Vec<ExternalEvidence> = Vec::new();
        // One engine pass beyond the last batch hands that batch's answers to the engine.
        for consulted in 0..=RESOLUTION_ROUNDS {
            let carried = evidence.clone();
            let entering = carried.is_empty();
            let decision = self.drive(&policy, prefix.take(), entering, opening, |context| {
                event(context, carried.clone())
            })?;
            match decision.then {
                Next::ResolveExternal(_) | Next::ProposalConsults(_) if consulted == RESOLUTION_ROUNDS => break,
                Next::ProposalConsults(requests) => {
                    let mut consults = Vec::with_capacity(requests.len());
                    for (id, request) in requests {
                        consults.push(async move {
                            let occasion = Occasion::Report { call_id: Some(&id) };
                            let answer = self.consult(request, principal, None, ruling, occasion).await;
                            ExternalEvidence::ForProposal {
                                id,
                                answer: Box::new(answer),
                            }
                        });
                    }
                    evidence.extend(crate::external::settle_batch(consults).await);
                }
                // The engine batches every missing answer into one request set, and evidence
                // is matched by name, never by position. Without a reviewer the
                // consults run concurrently — an annotation consult can take a model call's
                // seconds, and the batch should cost its slowest member, not their sum. With a
                // reviewer they stay serial: one staged review on screen at a time.
                Next::ResolveExternal(requests) => match elicitation {
                    None => {
                        // Every sibling settles together; the next engine pass turns any
                        // no-answer into a declared fallback or an operational refusal.
                        // Embedded hosts supply the ruling outside an MCP elicitation context.
                        let consults = requests
                            .into_iter()
                            .map(|request| self.consult(request, principal, None, ruling, occasion));
                        for answered in crate::external::settle_batch(consults).await {
                            evidence.push(answered);
                        }
                    }
                    Some(_) => {
                        for request in requests {
                            let answered = self.consult(request, principal, elicitation, ruling, occasion).await;
                            evidence.push(answered);
                        }
                    }
                },
                _ => return Ok(decision),
            }
            if evidence.len() == carried.len() {
                return Err(EventError::UnexpectedDecision);
            }
        }
        // The invocation refuses operationally rather than hold the turn lease against its
        // sources for longer than the cap allows.
        Err(EventError::ResolutionDiverged {
            rounds: RESOLUTION_ROUNDS,
        })
    }

    pub(super) fn drive(
        &self,
        policy: &crate::engine::PolicyEngine<'_>,
        mut prefix: Option<appa_eventlog::Log>,
        entering: bool,
        opening: Opening<'_>,
        mut event: impl FnMut(&Decided<'_>) -> Result<EngineEvent, EventError>,
    ) -> Result<EngineDecision, EventError> {
        for attempt in 1..=REPLAY_LIMIT {
            // A single call reads the tail while holding the root lock. A proposal batch
            // can consult external services first and checks its snapshot basis at append.
            let step = if opening.calls.is_empty() {
                Some(self.inner.step(&self.root)?)
            } else {
                None
            };
            let log = match (&step, prefix.take()) {
                (Some(step), prefix) => step
                    .log_after(prefix.as_ref())
                    .inspect_err(|error| {
                        self.inner
                            .note_store_error(Some(&self.root), crate::events::StoreOperation::Read, error)
                    })
                    .map_err(crate::api::read_refused)?,
                (None, Some(opened)) => opened,
                (None, None) => self.inner.log(&self.root)?,
            };
            let view = policy.rebuild_view(&log).map_err(EventError::from)?;
            let context = Decided {
                session: self,
                policy,
                view: &view,
                log: &log,
            };
            if entering {
                match policy.engine().liveness(&view, &self.trajectory) {
                    Liveness::Ended => return Err(EventError::TrajectoryEnded),
                    Liveness::Unopened => return Err(EventError::SpawnNotTaken),
                    Liveness::Live => {}
                }
            }
            let event = event(&context)?;
            if let EngineEvent::ChildReturn { child, .. } = &event
                && !policy.engine().open_dispatches(&view, child).is_empty()
            {
                return Err(EventError::ChildDispatchOpen);
            }
            const MAX_HYDRATIONS: usize = 16;
            let decision = {
                let mut hydrated: Option<appa_engine::transition::EngineView> = None;
                let mut hydrations = 0usize;
                loop {
                    let active_view = hydrated.as_ref().unwrap_or(&view);
                    match policy
                        .engine()
                        .handle(active_view, &self.trajectory, event.clone(), &self.presentation)
                    {
                        Ok(decision) => break decision,
                        Err(crate::engine::EngineRefusal::BodyDetached { at, digest })
                            if hydrations < MAX_HYDRATIONS =>
                        {
                            hydrations += 1;
                            let text = match &step {
                                Some(step) => self.inner.step_body(step, &self.root, at, digest)?,
                                None => self
                                    .inner
                                    .store
                                    .body(&self.root, at, digest)
                                    .map_err(crate::api::read_refused)?,
                            };
                            let target = hydrated.get_or_insert_with(|| view.clone());
                            let attached = target.attach_body(at, text).map_err(|error| {
                                EventError::UntrustedLog(format!(
                                    "detached body at seq {} fact {} mismatch: {error}",
                                    at.seq, at.fact
                                ))
                            })?;
                            if !attached {
                                return Err(EventError::from(crate::engine::EngineRefusal::BodyDetached {
                                    at,
                                    digest,
                                }));
                            }
                        }
                        Err(error) => return Err(EventError::from(error)),
                    }
                }
            };

            let Some(facts) = decision.append.as_ref() else {
                drop(step);
                if self.inner.store.should_checkpoint(&log, log.basis())
                    && self.inner.store.checkpoints_ready_for_write(&log, log.basis())
                    && let Some(durable) = policy.durable_view(&log, &view)
                {
                    self.inner.store.save_checkpoint(&log, &durable);
                }
                if let (Some(took), Some(_)) = (opening.took, opening.spawn) {
                    let ahead = AheadState::fold(log.host_records());
                    *took.lock().expect("the slot's lock is never poisoned") =
                        opening.recorded(&ahead, &self.trajectory);
                }
                return Ok(decision);
            };
            let opens_dispatch = facts.iter().find_map(|fact| match fact {
                appa_engine::fact::Fact::DispatchOpened { dispatch, .. }
                    if dispatch.trajectory() == &self.trajectory =>
                {
                    Some(dispatch.clone())
                }
                _ => None,
            });
            // Only a batch that opens a dispatch can be the second one. An outcome closes a
            // dispatch and drives the count down, so refusing it would leave a parallel batch
            // with no way to drain: every report would be refused for the calls it is settling.
            //
            // Parallel calls need every one of them to carry an identity, not just the newest.
            // An unidentified call already open cannot be told apart from this one when its
            // outcome arrives, so the second dispatch is refused whichever end is unidentified.
            // An identified spawn is not counted: its result comes under its own call id.
            if opens_dispatch.is_some() {
                let spawns: Vec<_> = context
                    .open_dispatches()
                    .into_iter()
                    .filter(|open| context.identified_spawn(open))
                    .map(|open| open.id)
                    .collect();
                if policy
                    .engine()
                    .opens_a_second_dispatch(&view, &self.trajectory, facts, &spawns)
                    && ((opening.calls.is_empty() && opening.call_id.is_none()) || context.has_unbound_open_dispatch())
                {
                    return Err(EventError::CallOutstanding);
                }
            }
            let fan_out_prompt = context.fan_out_gate(facts, opens_dispatch.is_some(), opening)?;
            // An approved application of a declaration ahead settles it in the remedy's own
            // batch, which is stamped, so the settlement is fenced with the approval.
            let (host_record, took) = match (opening.applies, &decision.then) {
                (
                    None,
                    Next::ToolCalls {
                        answers,
                        recorded,
                        batch,
                    },
                ) => {
                    let mut calls: Vec<_> = recorded
                        .iter()
                        .map(|i| appa_eventlog::ProposalCall {
                            call_id: opening.calls[*i].0.clone(),
                            dispatch: match &answers[*i] {
                                crate::engine::BatchAnswer::Allowed(released) => Some(released.dispatch.clone()),
                                _ => None,
                            },
                        })
                        .collect();
                    let trajectory = self.trajectory.clone();
                    let batch = batch.as_str().to_owned();
                    let observation = if calls.len() == 1 {
                        calls.pop().map(|call| call.into_observation(trajectory, batch))
                    } else {
                        Some(appa_eventlog::HostObservation::ProposalCalls {
                            trajectory,
                            batch,
                            calls,
                        })
                    };
                    (observation, None)
                }
                (Some(claim), Next::Approved { .. }) => (
                    Some(appa_eventlog::HostObservation::AheadSettled {
                        trajectory: self.trajectory.clone(),
                        attempt: claim.attempt.clone(),
                        outcome: appa_eventlog::AheadOutcome::Applied,
                    }),
                    None,
                ),
                (Some(_), _) => (None, None),
                (None, _) => context.host_record(facts, opening, opens_dispatch, fan_out_prompt)?,
            };
            let binds_read = facts.iter().any(|fact| {
                matches!(
                    fact,
                    appa_engine::fact::Fact::DispatchOpened { .. } | appa_engine::fact::Fact::ValueAdmitted { .. }
                )
            });
            let hold = crate::api::embedded::EMBEDDED_READ_HOLD
                .try_with(|hold| hold.clone())
                .ok()
                .filter(|hold| hold.root == self.root.as_str());
            // A batch an engine at a revision decided carries that revision on its first record,
            // and commits only while the revision is still the deployment's head.
            let step = match step {
                Some(step) => step,
                None => self.inner.step(&self.root)?,
            };
            let held_read = hold.as_ref().map(|hold| appa_eventlog::embedded::EmbeddedAppendHold {
                id: &hold.id,
                call_id: &hold.call_id,
                generation: hold.generation,
                bind: binds_read,
            });
            match step.append_decided(&log, facts, host_record.as_ref(), held_read.as_ref()) {
                Ok(committed) => {
                    let advanced = policy.committed(&log, view, facts, committed.encoded_bytes);
                    if let (Some(checkpoint_log), Some(advanced_view)) =
                        (committed.checkpoint_log.as_ref(), advanced.as_ref())
                    {
                        self.inner.store.save_checkpoint(checkpoint_log, advanced_view);
                    }
                    crate::api::embedded::observe_commit(&self.root, log.basis() + 1, || {
                        let label = advanced.as_ref()?.views(&self.root)?.current_label();
                        policy.engine().render_label(&label)
                    });
                    self.inner.shared.spawn_holds.appended(&self.root);
                    self.inner.deliver_records(&self.root);
                    if let Some(slot) = opening.took {
                        *slot.lock().expect("the slot's lock is never poisoned") = took;
                    }
                    return Ok(decision);
                }
                Err(appa_eventlog::AppendError::ReadClaimLost) => {
                    return Err(EventError::OutcomeMismatch);
                }
                // A publish moved the head after this event read it: the decision was made at a
                // revision that no longer decides. Nothing was written; the event decides again
                // once this view serves the head.
                Err(appa_eventlog::AppendError::PolicyMoved { head }) => {
                    return Err(EventError::PolicyMoved {
                        deployment: self.inner.line().to_string(),
                        head: head.map_or_else(|| "none".to_string(), |head| head.to_string()),
                    });
                }
                Err(appa_eventlog::AppendError::Conflict { .. }) => {
                    tracing::debug!(
                        root = %self.root.0,
                        attempt,
                        "another writer won the append: discarding the decision and replaying the event"
                    );
                    continue;
                }
                Err(error) => {
                    self.inner
                        .note_store_error(Some(&self.root), crate::events::StoreOperation::Append, &error);
                    return Err(EventError::Storage(error.to_string()));
                }
            }
        }
        Err(EventError::Contended { attempts: REPLAY_LIMIT })
    }
}
