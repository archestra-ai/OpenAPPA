use super::*;
use appa_eventlog::AheadOutcome;

/// What a spawn's block says when the return its trajectory declared ahead has lapsed. The
/// block's reason already says to declare right before the subagent call.
pub(super) const LAPSED_AHEAD: &str = "[appa] The return you declared ahead lapsed, so it was not applied: a call between it \
    and this subagent call changed this session's label.";

/// What a spawn's block says when no declaration it offers fits the return declared ahead.
pub(super) const UNFIT_AHEAD: &str =
    "[appa] The return you declared ahead does not fit this call, so it was not applied.";

/// What a fan-out spawn's block says about a return declared ahead, which it does not apply.
pub(super) const FAN_OUT_AHEAD: &str = "[appa] A return declared ahead covers a single subagent call, so it was not applied. \
    A call that starts several subagents declares at its block.";

/// What a spawn's block says when no declaration it offers fits the return its proposal
/// declares.
pub(super) const UNFIT_DECLARED: &str =
    "[appa] The return this subagent call declares does not fit it, so it was not applied.";

/// Follows a notice on a block that offers plans.
pub(super) const APPLY_BELOW: &str = " Apply a plan below.";

/// How many rounds a blocked spawn spends settling or applying the declaration it took or
/// carries before it refuses operationally. Each round either commits a settlement, applies,
/// or meets a family another writer changed under it.
const DECLARATION_ROUNDS: u32 = 3;

/// How many plans one proposal applies itself before its block stands. A plan can go stale
/// between its block and its execution, and an approval can meet a label another dispatch
/// moved; each round proposes again and reads the block that stands then.
const AUTO_APPLY_ROUNDS: usize = 3;

/// The host call occurrence a spawn's proposal is: the approvals its own declaration makes are
/// spent by it alone. Every non-spawn or unidentified proposal is bound to none.
pub(super) fn occurrence_of(
    spawn: Option<SpawnKind>,
    call_id: Option<&str>,
) -> Option<appa_engine::value::CallOccurrence> {
    match (spawn, call_id) {
        (Some(SpawnKind::Single(_) | SpawnKind::FanOut), Some(call_id)) => {
            Some(appa_engine::value::CallOccurrence::new(call_id))
        }
        _ => None,
    }
}

/// The spawn a declaration or auto-applied plan is applied for.
fn applying(proposal: &Proposal) -> Option<Applying> {
    Some(Applying {
        occurrence: occurrence_of(proposal.spawn, proposal.call_id.as_deref()),
        spawn: proposal.spawn?,
        prompt: proposal.prompt.clone(),
    })
}

/// One proposed tool call and what came with it: the host's call id, the spawn it starts, the
/// prompt a fan-out spawn is keyed by, the return a single spawn declares, and the held peer
/// message a held read delivers.
struct Proposal {
    call: ProposedCall,
    call_id: Option<String>,
    spawn: Option<SpawnKind>,
    prompt: Option<PromptKey>,
    declares: Option<DeclaredReturn>,
    held_message: Option<appa_engine::value::HeldMessage>,
}

impl Session {
    pub(crate) async fn on_tool_calls(
        &self,
        calls: &[(String, ProposedCall)],
    ) -> Result<Vec<Result<ToolCallDecision, EventError>>, EventError> {
        let mut ids = std::collections::HashSet::new();
        if calls.iter().any(|(id, _)| id.is_empty() || !ids.insert(id)) {
            return Err(EventError::CallIdReused);
        }
        let mut auto_apply = appa_runtime_api::AutoApply::default();
        let mut raw_floor = false;
        let record_missing = |error: &EventError| {
            if let Some(fact) = error.missing_fact() {
                self.inner.record(Some(&self.root), fact.event());
            }
        };
        let decision = self
            .drive_with_evidence(
                |context, evidence| {
                    auto_apply = crate::api::pinned_settings(context.log).auto_apply;
                    raw_floor = context.raw_return_floor();
                    let mut proposals = Vec::with_capacity(calls.len());
                    for (id, call) in calls {
                        let singleton = call.tool == crate::do_something::NAME
                            || crate::api::peer::held_read(call).is_some()
                            || !matches!(context.replay_batch(call, Some(id)), Ok(None));
                        proposals.push((id.clone(), call.clone(), singleton));
                    }
                    Ok(EngineEvent::ToolCalls {
                        calls: proposals,
                        evidence,
                        entropy: fresh_entropy(),
                    })
                },
                None,
                None,
                Occasion::Batch(calls),
            )
            .await
            .inspect_err(record_missing)?;
        let Next::ToolCalls { answers, .. } = decision.then else {
            return Err(EventError::UnexpectedDecision);
        };
        let mut decisions = Vec::with_capacity(calls.len());
        for ((id, call), answer) in calls.iter().zip(answers) {
            use crate::engine::BatchAnswer;
            let one = || self.on_tool_call_identified(call.clone(), Some(id.clone()), None, None);
            let decision = match answer {
                BatchAnswer::Singleton => one().await,
                BatchAnswer::Refused(error) => Err(EventError::from(error)).inspect_err(record_missing),
                BatchAnswer::Allowed(release) => Ok(ToolCallDecision::Allow {
                    spawn: release.fork,
                    dispatch: release.dispatch,
                }),
                BatchAnswer::Denied(entry) => {
                    match self.proposal_auto_applied_offer(&entry.offers, auto_apply, raw_floor) {
                        Ok(Some(_)) => one().await,
                        Err(error) => Err(error),
                        Ok(None) => {
                            if let Some(fact) = entry.unobtained {
                                self.inner.record(Some(&self.root), fact.event());
                            }
                            if let Some(cause) = entry.no_remedy {
                                self.inner
                                    .record(Some(&self.root), crate::events::RuntimeEvent::NoRemedy(cause));
                            }
                            Ok(ToolCallDecision::Deny {
                                feedback: entry.text,
                                outcomes: entry.outcomes,
                                offers: entry.offers,
                                display: entry.display.into_iter().collect(),
                                review: reviews(&entry.review, &self.deployment().externals),
                            })
                        }
                    }
                }
            };
            decisions.push(decision);
        }
        Ok(decisions)
    }

    pub async fn on_tool_call_identified(
        &self,
        call: ProposedCall,
        call_id: Option<String>,
        spawn: Option<SpawnKind>,
        prompt: Option<PromptKey>,
    ) -> Result<ToolCallDecision, EventError> {
        self.on_proposal(Proposal {
            call,
            call_id,
            spawn,
            prompt,
            declares: None,
            held_message: None,
        })
        .await
    }

    /// A single spawn proposed with the return it declares for its subagent.
    #[cfg(test)]
    pub(crate) async fn on_spawn_declaring(
        &self,
        call: ProposedCall,
        call_id: Option<String>,
        naming: SpawnNaming,
        prompt: Option<PromptKey>,
        declares: DeclaredReturn,
    ) -> Result<ToolCallDecision, EventError> {
        self.on_spawn_declaring_as(call, call_id, SpawnKind::Single(naming), prompt, declares)
            .await
    }

    pub(crate) async fn on_spawn_declaring_as(
        &self,
        call: ProposedCall,
        call_id: Option<String>,
        kind: SpawnKind,
        prompt: Option<PromptKey>,
        declares: DeclaredReturn,
    ) -> Result<ToolCallDecision, EventError> {
        if kind == SpawnKind::FanOut && (call_id.is_none() || prompt.is_none()) {
            return Err(EventError::FanOutUnkeyed);
        }
        if declares == DeclaredReturn::Deferred && call_id.is_none() {
            return Err(EventError::DeferralUnkeyed);
        }
        self.on_proposal(Proposal {
            call,
            call_id,
            spawn: Some(kind),
            prompt,
            declares: Some(declares),
            held_message: None,
        })
        .await
    }

    #[tracing::instrument(target = "appa_telemetry", name = "appa.policy.check", skip_all, fields(
        appa.trajectory.root = crate::telemetry::name(&self.root.0),
        appa.trajectory.id = crate::telemetry::name(&self.trajectory.0),
        appa.tool.name = crate::telemetry::name(&proposal.call.tool),
        appa.tool.call.id = proposal.call_id.as_deref().map(crate::telemetry::name).unwrap_or_default(),
        appa.outcome = tracing::field::Empty,
        appa.policy.id = tracing::field::Empty,
        appa.policy.gaps = tracing::field::Empty,
        appa.policy.narrowing = tracing::field::Empty,
    ))]
    async fn on_proposal(&self, proposal: Proposal) -> Result<ToolCallDecision, EventError> {
        // A named spawn is told apart from its siblings in flight by the call id its record
        // binds, so one without an id is refused before anything is written.
        if proposal.spawn == Some(SpawnKind::Single(SpawnNaming::Named)) && proposal.call_id.is_none() {
            return Err(EventError::NamedSpawnUnkeyed);
        }
        let started = std::time::Instant::now();
        let tool = proposal.call.tool.clone();
        let result = self.check_tool_call(proposal).await;
        // A fact the engine went without is recorded where its denial is formed; one an
        // error carries is recorded here, the one exit every proposal leaves through.
        if let Some(fact) = result.as_ref().err().and_then(EventError::missing_fact) {
            self.inner.record(Some(&self.root), fact.event());
        }
        crate::telemetry::policy(&result, &tool, started.elapsed().as_secs_f64());
        result
    }

    async fn check_tool_call(&self, proposal: Proposal) -> Result<ToolCallDecision, EventError> {
        let held_message = match crate::api::peer::held_read(&proposal.call) {
            Some(id) => {
                let log = self.inner.log(&self.root)?;
                let chain = self.inner.trust_chain(&self.deployment(), &log)?;
                Some(crate::api::peer::held_message(
                    &self.inner.store,
                    &self.root,
                    &id,
                    &chain,
                )?)
            }
            None => None,
        };
        self.propose_tool_call(Proposal {
            held_message,
            ..proposal
        })
        .await
    }

    pub(crate) async fn propose_with_held(
        &self,
        call: ProposedCall,
        call_id: Option<String>,
        held: appa_engine::value::HeldMessage,
    ) -> Result<ToolCallDecision, EventError> {
        self.propose_tool_call(Proposal {
            call,
            call_id,
            spawn: None,
            prompt: None,
            declares: None,
            held_message: Some(held),
        })
        .await
    }

    /// A return this trajectory declared ahead covers its next spawn, which takes it whatever
    /// its decision: the spawn's first durable decision records the take. A blocked single
    /// spawn applies it through the block's own declaration offer, one that asks no authority,
    /// and is proposed again, so it meets only what else blocks it. A declaration held at
    /// another label has lapsed; one no offer fits, or one a fan-out spawn meets, is not
    /// applied, and one a turn boundary cleared is dropped. Each settlement is judged and
    /// written where it commits, the first one wins, and a retry of the call reads it back.
    ///
    /// A blocked single spawn that took no declaration ahead applies the return its proposal
    /// declares, if it declares one ([`Session::apply_declared`]). A deployment that does not
    /// control subagent context releases a spawn unmarked, so nothing is applied there: the
    /// host declares for every spawn and cannot know the deployment's choice.
    async fn propose_tool_call(&self, proposal: Proposal) -> Result<ToolCallDecision, EventError> {
        // A release refuses an empty call id; refused here, before a block or a plan writes.
        if proposal.call_id.as_deref() == Some("") {
            return Err(EventError::CallIdReused);
        }
        let invocation = appa_eventlog::InvocationNonce(rand::random());
        let (mut decision, took) = self.propose_resolving(&proposal, Some(invocation)).await?;
        let (Some(spawn), ToolCallDecision::Deny { .. }) = (proposal.spawn, &decision) else {
            return Ok(decision);
        };
        let Some(attempt) = took else {
            return match &proposal.declares {
                Some(declares) => self.apply_declared(&proposal, declares, decision).await,
                None => Ok(decision),
            };
        };
        for _ in 0..DECLARATION_ROUNDS {
            let ToolCallDecision::Deny { offers, .. } = &decision else {
                return Ok(decision);
            };
            let offers = offers.clone();
            let claim = AheadClaim {
                attempt: &attempt,
                spawn,
                offers: &offers,
            };
            let (offer, arguments) = match self.settle_terminal(&claim)? {
                Judgment::Settled(AheadOutcome::Applied) => {
                    return Ok(self.propose_resolving(&proposal, Some(invocation)).await?.0);
                }
                Judgment::Settled(AheadOutcome::Ended) => return Ok(decision),
                Judgment::Settled(AheadOutcome::Lapsed) => return Ok(noted(&decision, LAPSED_AHEAD)),
                Judgment::Settled(AheadOutcome::Unfit) => return Ok(noted(&decision, UNFIT_AHEAD)),
                Judgment::Settled(AheadOutcome::FanOut) => return Ok(noted(&decision, FAN_OUT_AHEAD)),
                Judgment::Apply { offer, arguments } => (offer, arguments),
                Judgment::Stale => {
                    decision = self.propose_resolving(&proposal, Some(invocation)).await?.0;
                    continue;
                }
            };
            match self
                .apply_ahead(
                    &offer,
                    &claim,
                    arguments,
                    applying(&proposal).expect("took is Some only on a spawn proposal"),
                )
                .await
            {
                Ok(RemedyDecision::Authorized { .. }) => {
                    return Ok(self.propose_resolving(&proposal, Some(invocation)).await?.0);
                }
                Ok(_) => {}
                // A spawn that would wait applies nothing; the host holds it and proposes again.
                Err(
                    error @ (EventError::SpawnOutstanding | EventError::FanOutOutstanding | EventError::FanOutUnkeyed),
                ) => return Err(error),
                Err(error) if error.is_operational() => return Err(error),
                // The next round's commit decides what an application the engine refused means.
                Err(error) => {
                    tracing::debug!(trajectory = %self.trajectory.0, %error, "the declaration made ahead was not applied");
                }
            }
        }
        // A release the last round's proposal committed is its answer, not contention.
        match decision {
            ToolCallDecision::Deny { .. } => Err(EventError::Contended {
                attempts: DECLARATION_ROUNDS,
            }),
            released => Ok(released),
        }
    }

    /// Apply the return a blocked single spawn's proposal declares through its block's own
    /// declaration plan, one that asks no authority, and propose the call again, so it meets
    /// only what else blocks it. The decision returned is the last proposal's. A block that
    /// offers no declaration plan is planned on a declaration that already stands for this
    /// call, as a retry of the call finds, and stands as it is. A fitting plan that no longer
    /// stands, gone stale or taken by another delivery of the call, sends the call to be
    /// proposed again. A block none of whose declaration plans fits the arguments says so.
    /// Nothing is recorded beside the engine's own facts: a retry reads what stands in the log.
    async fn apply_declared(
        &self,
        proposal: &Proposal,
        declares: &DeclaredReturn,
        mut decision: ToolCallDecision,
    ) -> Result<ToolCallDecision, EventError> {
        let mut rounds = 0..DECLARATION_ROUNDS;
        loop {
            let ToolCallDecision::Deny { offers, .. } = &decision else {
                return Ok(decision);
            };
            if !offers.iter().any(|offer| offer.returns.is_some()) {
                return Ok(decision);
            }
            let fit = self.with_view(|context| {
                Ok(match declares {
                    // Arguments the policy does not accept here are refused by every application.
                    DeclaredReturn::Arguments(arguments) => {
                        match context
                            .engine()
                            .declare_ahead(context.view, &self.trajectory, arguments)
                        {
                            Err(_) => Fit::Unfit,
                            Ok(_) => context.fitting_offer(offers, arguments),
                        }
                    }
                    // A deferred return rides the plan that takes the return as spoken.
                    DeclaredReturn::Deferred => context.fitting_offer(offers, &RemedyArguments::default()),
                })
            })?;
            let live = match fit {
                Fit::Unfit => return Ok(noted(&decision, UNFIT_DECLARED)),
                Fit::Stale | Fit::Ended => None,
                Fit::Live(offer) => Some(offer),
            };
            // The decision of the last round's proposal is judged above before the rounds end,
            // so a release that proposal committed is never answered as contention.
            if rounds.next().is_none() {
                return Err(EventError::Contended {
                    attempts: DECLARATION_ROUNDS,
                });
            }
            if let Some(offer) = live {
                match self
                    .apply_declared_return_for(&offer, declares.clone(), applying(proposal))
                    .await
                {
                    Ok(_) => {}
                    Err(
                        error @ (EventError::SpawnOutstanding
                        | EventError::FanOutOutstanding
                        | EventError::FanOutUnkeyed),
                    ) => return Err(error),
                    Err(error) if error.is_operational() => return Err(error),
                    // The next proposal reads what the family holds after the refusal.
                    Err(error) => {
                        tracing::debug!(trajectory = %self.trajectory.0, %error, "the declared return was not applied");
                    }
                }
            }
            decision = self.propose_resolving(proposal, None).await?.0;
        }
    }

    /// Propose, and while the block offers a plan the family lets the runtime apply itself
    /// ([`Session::auto_applied_offer`]), apply that plan through the same execution an agent's
    /// plan takes and propose again: the agent sees the call released, never the block.
    /// The plan is read from the block that stands, never an earlier one, and every execution is
    /// followed by a proposal, so the decision returned is never older than the last fact this
    /// loop appended. An approval already recorded stays recorded, and the next proposal of the
    /// call spends it. A stock `approve` authority never denies and an acceptance asks no one,
    /// so a plan that was not applied lost a race: another dispatch moved its basis or took its
    /// subject. The next proposal reads what stands after that, and the rounds bound how often
    /// it is tried. An
    /// operational failure to apply the plan refuses the call, never re-proposes it. Only the
    /// first proposal takes a declaration made ahead: when it took none, the later ones run
    /// outside the invocation, so a declaration made meanwhile waits for the next spawn. A
    /// proposal outside any invocation takes none.
    async fn propose_resolving(
        &self,
        proposal: &Proposal,
        invocation: Option<appa_eventlog::InvocationNonce>,
    ) -> Result<(ToolCallDecision, Option<appa_eventlog::AheadAttempt>), EventError> {
        let (mut decision, took, mut auto_apply, mut raw_floor) = self.propose_once(proposal, invocation).await?;
        // With no stock approve, only an acceptance within a raw floor declared on this
        // trajectory's return can qualify under `RulingsOnly`: without one, the denial stands
        // as decided, with no second read of the store.
        for _ in 0..AUTO_APPLY_ROUNDS {
            let ToolCallDecision::Deny { offers, .. } = &decision else {
                break;
            };
            let Some(offer) = self.proposal_auto_applied_offer(offers, auto_apply, raw_floor)? else {
                break;
            };
            // A spawn's own gaps applied in its hook are its own: the approval is kept for its
            // occurrence, and is not applied while the spawn would wait or be refused.
            match self.auto_apply(offer, applying(proposal)).await {
                Ok(RemedyDecision::Authorized { .. }) => {}
                Err(
                    error @ (EventError::SpawnOutstanding | EventError::FanOutOutstanding | EventError::FanOutUnkeyed),
                ) => return Err(error),
                Err(error) if error.is_operational() => return Err(error),
                applied => {
                    tracing::debug!(trajectory = %self.trajectory.0, ?applied, "an auto-applied plan was not applied");
                }
            }
            (decision, _, auto_apply, raw_floor) = self.propose_once(proposal, took.as_ref().and(invocation)).await?;
        }
        Ok((decision, took))
    }

    fn proposal_auto_applied_offer(
        &self,
        offers: &[appa_runtime_api::OfferedRemedy],
        auto_apply: appa_runtime_api::AutoApply,
        raw_floor: bool,
    ) -> Result<Option<OfferId>, EventError> {
        if auto_apply == appa_runtime_api::AutoApply::RulingsOnly
            && !raw_floor
            && !self.deployment().externals.has_stock_approve()
        {
            return Ok(None);
        }
        self.auto_applied_offer(offers, auto_apply)
    }

    /// The offered plan the runtime applies itself under `auto_apply`, the family's pinned
    /// setting as the snapshot that decided the block read it, if the block has one: stock
    /// `approve` rulings, and the acceptance of a narrowing where the family or the raw floor
    /// declared on this child's return allows it. Of
    /// several, the one whose most demanding step asks the least, and the first of those in
    /// offer order.
    pub(super) fn auto_applied_offer(
        &self,
        offers: &[appa_runtime_api::OfferedRemedy],
        auto_apply: appa_runtime_api::AutoApply,
    ) -> Result<Option<OfferId>, EventError> {
        let deployment = self.deployment();
        // A plan that declares a return or rewrites arguments is never applied unasked.
        let eligible: Vec<OfferId> = offers
            .iter()
            .filter(|offer| offer.returns.is_none() && offer.input_sanitizer.is_none())
            .map(|offer| OfferId(offer.id.clone()))
            .collect();
        if eligible.is_empty() {
            return Ok(None);
        }
        self.with_view(|context| {
            let resolved: Vec<OfferId> = crate::engine::resolve_rendered_all(context.log, &eligible)
                .into_iter()
                .flatten()
                .collect();
            Ok(context
                .engine()
                .auto_applied(context.view, &self.trajectory, &resolved, auto_apply, |authority| {
                    deployment.externals.is_stock_approve(authority)
                }))
        })
    }

    /// Settle the declaration a blocked spawn took where its judgment is terminal, in one
    /// judged write: the settlement already recorded, else this judgment at the position and
    /// revision it commits at. A judgment that applies writes nothing here.
    fn settle_terminal(&self, claim: &AheadClaim<'_>) -> Result<Judgment, EventError> {
        self.append_host_judged(|context| {
            let ahead = AheadState::fold(context.log.host_records());
            if let Some(outcome) = ahead.settlement(&self.trajectory, claim.attempt) {
                return Ok((None, Judgment::Settled(outcome)));
            }
            Ok(match context.judge(&ahead, claim)? {
                Judgment::Settled(outcome) => (
                    Some(appa_eventlog::HostObservation::AheadSettled {
                        trajectory: self.trajectory.clone(),
                        attempt: claim.attempt.clone(),
                        outcome,
                    }),
                    Judgment::Settled(outcome),
                ),
                apply => (None, apply),
            })
        })
    }

    /// One proposal, with the auto-apply its family pinned and whether this trajectory's return
    /// declares a raw floor, as the snapshot that decided it read them.
    async fn propose_once(
        &self,
        proposal: &Proposal,
        invocation: Option<appa_eventlog::InvocationNonce>,
    ) -> Result<
        (
            ToolCallDecision,
            Option<appa_eventlog::AheadAttempt>,
            appa_runtime_api::AutoApply,
            bool,
        ),
        EventError,
    > {
        let took = Took::default();
        let Proposal {
            call,
            call_id,
            spawn,
            prompt,
            held_message,
            declares,
        } = proposal;
        let spawn = *spawn;
        let mark = spawn.map(|kind| match (kind, declares) {
            (SpawnKind::Single(_), Some(DeclaredReturn::Deferred)) => SpawnMark::deferred(0),
            (SpawnKind::Single(_), _) => SpawnMark::at(0),
            (SpawnKind::FanOut, Some(DeclaredReturn::Deferred)) => SpawnMark::deferred_fan_out(0),
            (SpawnKind::FanOut, _) => SpawnMark::fan_out(0),
        });
        self.inner.note_working_directory(&self.root, call.cwd.as_deref());
        if spawn.is_some()
            && self.inner.shared.naming.spawn_coverage() == crate::api::SpawnCoverage::Declared
            && !self.names_tool(&call.tool)?
        {
            tracing::debug!(trajectory = %self.trajectory.0, tool = %call.tool, "spawn denied: the policy names no such agent");
            return Err(EventError::UndeclaredSpawn {
                tool: call.tool.clone(),
            });
        }
        let mut auto_apply = appa_runtime_api::AutoApply::default();
        let mut raw_floor = false;
        let decision = self
            .drive_with_evidence(
                |context, mut evidence| {
                    if spawn == Some(SpawnKind::FanOut) && declares.is_some() {
                        match (call_id.as_deref(), prompt.as_ref()) {
                            (Some(_), Some(prompt)) if context.open_fan_out(prompt).is_some() => {
                                return Err(EventError::FanOutOutstanding);
                            }
                            (Some(_), Some(_)) => {}
                            _ => return Err(EventError::FanOutUnkeyed),
                        }
                    }
                    auto_apply = crate::api::pinned_settings(context.log).auto_apply;
                    raw_floor = context.raw_return_floor();
                    if let Some(message) = held_message {
                        evidence.push(ExternalEvidence::Held {
                            message: message.clone(),
                        });
                    }
                    Ok(EngineEvent::ModelResponse {
                        call: call.clone(),
                        evidence,
                        entropy: fresh_entropy(),
                        spawn: mark,
                        replay: context.replay_batch(call, call_id.as_deref())?,
                        occurrence: occurrence_of(spawn, call_id.as_deref()),
                    })
                },
                None,
                None,
                Occasion::Proposal {
                    call_id: call_id.as_deref(),
                    prompt: prompt.as_ref(),
                    spawn,
                    invocation,
                    took: &took,
                },
            )
            .await?;
        let took = took.into_inner().expect("the slot's lock is never poisoned");

        let decision = match decision.then {
            Next::ModelResponse { invocations, feedback } => match (invocations.as_slice(), feedback.as_slice()) {
                ([released], []) => {
                    tracing::debug!(
                        trajectory = %self.trajectory.0,
                        tool = %released.tool,
                        spawn = released.fork.is_some(),
                        "call released"
                    );
                    Ok(ToolCallDecision::Allow {
                        spawn: released.fork.clone(),
                        dispatch: released.dispatch.clone(),
                    })
                }
                ([], [entry]) => {
                    tracing::debug!(trajectory = %self.trajectory.0, "call blocked");
                    if let Some(fact) = &entry.unobtained {
                        self.inner.record(Some(&self.root), fact.clone().event());
                    }
                    if let Some(cause) = &entry.no_remedy {
                        self.inner
                            .record(Some(&self.root), crate::events::RuntimeEvent::NoRemedy(cause.clone()));
                    }
                    Ok(ToolCallDecision::Deny {
                        feedback: entry.text.clone(),
                        outcomes: entry.outcomes,
                        offers: entry.offers.clone(),
                        display: entry.display.iter().cloned().collect(),
                        review: reviews(&entry.review, &self.deployment().externals),
                    })
                }
                _ => Err(EventError::UnexpectedDecision),
            },
            _ => Err(EventError::UnexpectedDecision),
        };
        decision.map(|decision| (decision, took, auto_apply, raw_floor))
    }

    /// Whether the serving policy writes a contract for this tool's exact name — the
    /// wildcard does not count. What a spawn needs under [`crate::api::SpawnCoverage::Declared`].
    pub(super) fn names_tool(&self, tool: &str) -> Result<bool, EventError> {
        let log = self.inner.log(&self.root)?;
        let deployment = self.deployment();
        let policy = self.inner.resolve_policy(&deployment, &log)?;
        Ok(policy.engine().names_tool(tool))
    }

    /// Close one call this trajectory has open as `Indeterminate`: a released
    /// call that got no outcome before its turn or its child ended.
    /// The dispatch is re-read from the view on every replay, so a
    /// contended append never closes an occurrence the winning writer
    /// already closed. A staged derivation opens nothing and so has
    /// nothing to close.
    pub(super) async fn abandon_dispatch(&self, dispatch: appa_engine::value::DispatchId) -> Result<(), EventError> {
        self.drive_with_evidence(
            move |context, evidence| {
                if !context.open_dispatches().iter().any(|open| open.id == dispatch) {
                    return Err(EventError::UnknownDispatch);
                }
                Ok(EngineEvent::ToolOutcome {
                    dispatch: dispatch.clone(),
                    outcome: ToolOutcome::Indeterminate,
                    evidence,
                    entropy: fresh_entropy(),
                })
            },
            None,
            None,
            Occasion::Other,
        )
        .await
        .map(|_| ())
    }
}

/// A denial with `notice` before its feedback, pointing at the plans when it offers any.
fn noted(decision: &ToolCallDecision, notice: &str) -> ToolCallDecision {
    match decision {
        ToolCallDecision::Deny {
            feedback,
            outcomes,
            offers,
            display,
            review,
        } => {
            let apply = if offers.is_empty() { "" } else { APPLY_BELOW };
            ToolCallDecision::Deny {
                feedback: format!("{notice}{apply}\n\n{feedback}"),
                outcomes: *outcomes,
                offers: offers.clone(),
                display: display.clone(),
                review: review.clone(),
            }
        }
        allowed => allowed.clone(),
    }
}
