use super::*;
use std::borrow::Cow;

impl Engine {
    /// The guards a proposal batch passes before anything is read for a decision, in the order the
    /// boundary applies them. Returns how many provider results the log already admitted for this
    /// batch identity.
    fn admissible_batch(&self, views: &Views, batch: &ProposalBatch) -> Result<usize, TransitionError> {
        if let Some(mark) = batch.spawn {
            if mark.index() >= batch.proposals.len() {
                return Err(TransitionError::SpawnMarkOutOfRange);
            }
            if !self.profile().context_control() {
                return Err(TransitionError::SpawnUncontrolled);
            }
        }
        if batch.proposals.is_empty() && batch.provider_results.is_empty() {
            return Err(TransitionError::EmptyBatch);
        }
        // An ended branch is closed to new work, releases and admissions included.
        if views.has_ended(&batch.trajectory) {
            return Err(TransitionError::BranchEnded);
        }
        let admitted = views.provider_admissions(&batch.id).len();
        let known = admitted > 0 || views.decided_batch(&batch.id).is_some();
        if known
            && !views.provider_admissions(&batch.id).eq(batch
                .provider_results
                .iter()
                .map(|result| (&batch.trajectory, &result.tool, &result.body)))
        {
            return Err(TransitionError::BatchIdentityConflict);
        }
        for result in &batch.provider_results {
            if self.registry.provider_run_annotation(&result.tool).is_none() {
                return Err(TransitionError::Call(match self.registry.declared(&result.tool) {
                    true => EngineError::NotProviderRun(result.tool.as_str().to_string()),
                    false => EngineError::UnknownTool(result.tool.as_str().to_string()),
                }));
            }
        }
        Ok(admitted)
    }

    /// A batch identity the log already decided answers from the record and appends nothing. The
    /// repeat must carry the same trajectory and the same canonical payload, or it is a different
    /// batch wearing a spent identity.
    fn replayed_batch(
        &self,
        views: &Views,
        batch: &ProposalBatch,
        act: &ActEvidence,
    ) -> Result<Option<EngineDecision>, TransitionError> {
        let Some(decided) = views.decided_batch(&batch.id) else {
            return Ok(None);
        };
        if decided.trajectory != batch.trajectory {
            return Err(TransitionError::BatchIdentityConflict);
        }
        let recorded = decided.clone();
        // A repeat asks about a decision already made, so it names the calls its batch recorded.
        // The head need not still resolve them: a revision since may have dropped a tool or
        // tightened what its arguments may be.
        let proposals = match self.resolve_proposals(batch) {
            Ok(proposals) => proposals,
            Err(_) => recorded_repeat(batch, &recorded.proposals).ok_or(TransitionError::BatchIdentityConflict)?,
        };
        if recorded.payload != CanonicalDigest::of_batch(&proposals, batch.spawn) {
            return Err(TransitionError::BatchIdentityConflict);
        }
        // The pinned audience answers are act payload: a repeat under other answers is a
        // different act wearing a spent identity.
        if recorded.evidence != batch.audience {
            return Err(TransitionError::BatchIdentityConflict);
        }
        let under = act.overlay(&recorded.evidence, self.registry.audience())?;
        let follow_up = self.decided_follow_up(views, batch, &proposals, &recorded.released, &under)?;
        act.absorb(&under);
        Ok(Some(EngineDecision {
            append: None,
            follow_up,
        }))
    }

    /// Every proposal carries the annotation its declaration requires. The ask comes back
    /// before the batch composes; a foreign or out-of-policy claim is a refusal.
    fn answered_proposals(&self, proposals: &[ResolvedCall]) -> Result<(), TransitionError> {
        let mut unresolved = Vec::new();
        for call in proposals {
            let declaration = self
                .registry
                .declaration(call)
                .expect("a resolved call names a checkable tool");
            if let Some(annotator) = unanswered(&self.registry, declaration, call)?
                && !unresolved.contains(&annotator)
            {
                unresolved.push(annotator);
            }
        }
        if !unresolved.is_empty() {
            return Err(TransitionError::AnnotationNeeded { annotators: unresolved });
        }
        Ok(())
    }

    pub(super) fn decide_proposals(
        &self,
        view: &EngineView,
        batch: &ProposalBatch,
        act: &ActEvidence,
    ) -> Result<EngineDecision, TransitionError> {
        let views = view.projection().view(&batch.trajectory);
        let admitted = self.admissible_batch(&views, batch)?;
        if let Some(answer) = self.replayed_batch(&views, batch, act)? {
            return Ok(answer);
        }

        let mut facts: Vec<Fact> = Vec::new();
        facts.extend(match admitted {
            0 => batch
                .provider_results
                .iter()
                .enumerate()
                .map(|(position, result)| {
                    let contract = self
                        .registry
                        .provider_run_annotation(&result.tool)
                        .expect("every exposed result was classified above");
                    Fact::ValueAdmitted {
                        trajectory: batch.trajectory.clone(),
                        value: LabeledValue::new(result.body.clone(), contract.output_label()),
                        provenance: Provenance::ProviderRun {
                            tool: result.tool.clone(),
                            batch: batch.id.clone(),
                            position: position as u32,
                            effects: contract.emits.clone(),
                            evidence: act.pinned().clone(),
                        },
                    }
                })
                .collect(),
            _ => Vec::new(),
        });

        let proposals = match self.resolve_proposals(batch) {
            Ok(proposals) => proposals,
            Err((position, error)) => {
                return Ok(EngineDecision {
                    append: self.seal_admissions(view, &batch.id, facts)?,
                    follow_up: FollowUp::Malformed { position, error },
                });
            }
        };
        self.answered_proposals(&proposals)?;

        let mut working = std::borrow::Cow::Borrowed(view.projection());
        for fact in &facts {
            working.to_mut().fold(fact);
        }
        let admissions = Sequence::advance_of(self, view, &facts);
        let composing = ComposingBatch {
            trajectory: &batch.trajectory,
            id: &batch.id,
        };
        let composed = compose_batch(
            &self.registry,
            &mut working,
            composing,
            &proposals,
            batch.spawn,
            &|views, call| {
                views
                    .approvals_for(call, batch.occurrence.as_ref())
                    .filter(|(offer, approval)| {
                        approval.basis == views.basis_after(&admissions, &crate::basis::SubjectKey::Approval(*offer))
                    })
                    .map(|(offer, _)| offer)
                    .collect()
            },
            &|views, call| {
                views.owned_declaration(call, batch.occurrence.as_ref(), |offer, approval| {
                    approval.basis == views.basis_after(&admissions, &crate::basis::SubjectKey::Approval(*offer))
                })
            },
            &|views, subject, at| views.basis_after(&admissions, subject).subject == at,
            act,
        )
        .map_err(|refusal| match refusal {
            ComposeRefusal::Malformed(error) => TransitionError::Call(error),
            ComposeRefusal::MembershipNeeded(needed) => TransitionError::from(needed),
            ComposeRefusal::Evidence(refusal) => TransitionError::ForeignEvidence(refusal),
        })?;

        let released: Vec<Released> = composed
            .iter()
            .zip(&proposals)
            .filter_map(|(release, call)| {
                release.as_ref().map(|release| Released {
                    dispatch: release.dispatch.clone(),
                    call: call.clone(),
                    fork: release.prepares_fork.map(|_| ForkId::of(&release.dispatch)),
                })
            })
            .collect();
        facts.push(Fact::ProposalBatchDecided {
            trajectory: batch.trajectory.clone(),
            batch: batch.id.clone(),
            proposals: proposals.clone(),
            spawn: batch.spawn,
            released: released.iter().map(|release| release.dispatch.clone()).collect(),
            // The act's own pinned answers: batch payload, compared on repeat. A release that
            // spends an approval reads under the approval's pins too, but those are the
            // approval record's, and its opening persists them.
            evidence: act.pinned().clone(),
            occurrence: batch.occurrence.clone(),
        });
        facts.extend(composed.iter().flatten().flat_map(|release| release.facts.clone()));
        // What this decision moves, derived before the offers that have to record where it lands.
        // The declaration prepended below re-derives it over the whole batch; an offer record
        // moves nothing, so the two agree by construction.
        let advance = Sequence::advance_of(self, view, &facts);
        let final_views = working.view(&batch.trajectory);
        let mut refused: Vec<Refused<'_, '_>> = Vec::new();
        for (position, call) in composed
            .iter()
            .enumerate()
            .filter(|(_, release)| release.is_none())
            .map(|(position, _)| (position, &proposals[position]))
        {
            let contract = self.validated_contract(call)?.into_owned();
            let role = CallRole::of(batch.spawn, position);
            let under = self.position_frame(
                &final_views,
                &composing.subject(position),
                call,
                role,
                batch.occurrence.as_ref(),
                &advance,
                act,
            )?;
            let raw = match check::evaluate(
                &contract,
                &final_views,
                call,
                &CallStage::default(),
                role,
                &self.context(&under),
            )? {
                CheckOutcome::Block(raw) => raw,
                CheckOutcome::Allow => {
                    unreachable!("an in-batch release only ever adds gaps to a refused sibling's block")
                }
            };
            refused.push(Refused {
                position,
                call,
                contract,
                raw,
                role,
                under,
            });
        }
        // Every refused position's asks at once, each judged under its own frame.
        let block_stage: Vec<SymbolicAtom> = refused
            .iter()
            .flat_map(|refused| {
                plan::block_atoms(&self.registry, &refused.contract, &refused.raw)
                    .into_iter()
                    .filter(|atom| !refused.under.expansions.settled(atom))
            })
            .collect();
        require_atoms(act, block_stage)?;
        let mut blocked = Vec::new();
        for Refused {
            position,
            call,
            contract,
            raw,
            role,
            under,
        } in refused
        {
            let subject = composing.subject(position);
            let (block, opened_offers) = self.surface_call_block(
                &final_views,
                Opening {
                    act: &crate::basis::DecidedAct::Proposals(batch.id.clone()),
                    advance: &advance,
                    nonce: &batch.offer_nonce,
                    subject: &subject,
                },
                BlockedCall {
                    call,
                    contract: &contract,
                    raw: &raw,
                    stage: &CallStage::default(),
                    role,
                    declaring: plan::Declaring::after(role, &final_views, call, batch.occurrence.as_ref(), &advance),
                },
                &under,
            )?;
            // A frame read on behalf of this act; its operation-scope justification counts them.
            act.absorb(&under);
            facts.extend(opened_offers);
            blocked.push(block);
        }
        let decided = self.declaring(
            view.family(),
            crate::basis::DecidedAct::Proposals(batch.id.clone()),
            advance,
            facts,
        );
        let append = self.seal(view, decided)?;
        Ok(EngineDecision {
            append: Some(append),
            follow_up: FollowUp::Proposals {
                released,
                blocked,
                spent: Vec::new(),
                settled: Vec::new(),
            },
        })
    }

    fn resolve_proposals(&self, batch: &ProposalBatch) -> Result<Vec<ResolvedCall>, (usize, EngineError)> {
        let mut held_messages = vec![None; batch.proposals.len()];
        for evidence in &batch.evidence {
            if let Evidence::Held { position, message } = evidence {
                let Some(slot) = held_messages.get_mut(*position) else {
                    return Err((
                        *position,
                        EngineError::InvalidHeldEvidence("position is outside the proposal batch".into()),
                    ));
                };
                if slot.replace(message.clone()).is_some() {
                    return Err((*position, EngineError::InvalidHeldEvidence("duplicate position".into())));
                }
            }
        }
        let proposals: Vec<ResolvedCall> = batch
            .proposals
            .iter()
            .enumerate()
            .map(|(position, proposed)| {
                self.resolve_call(proposed.tool.clone(), &proposed.arguments)
                    .map(|call| {
                        call.with_annotation(proposed.annotation.clone())
                            .with_held(held_messages[position].clone())
                    })
                    .map_err(|error| (position, error))
            })
            .collect::<Result<_, _>>()?;
        Ok(proposals)
    }

    fn seal_admissions(
        &self,
        view: &EngineView,
        id: &crate::transition::ProposalBatchId,
        facts: Vec<Fact>,
    ) -> Result<Option<ValidatedFactBatch>, TransitionError> {
        if facts.is_empty() {
            return Ok(None);
        }
        let advance = Sequence::advance_of(self, view, &facts);
        let batch = self.declaring(
            view.family(),
            crate::basis::DecidedAct::Proposals(id.clone()),
            advance,
            facts,
        );
        Ok(Some(self.seal(view, batch)?))
    }

    pub(super) fn surface_call_block(
        &self,
        views: &Views,
        opening: Opening<'_>,
        blocked: BlockedCall<'_>,
        act: &ActEvidence,
    ) -> Result<(Blocked, Vec<Fact>), TransitionError> {
        let call = blocked.call;
        let spawn = blocked.role.spawn();
        let planned = plan::plan(&self.registry, views, blocked, &self.context(act))?;
        let (block_id, offers, opened) =
            self.open_offers(views, opening, &call.digest(), &Engine::executable(&planned), act);
        Ok((
            Blocked {
                call: call.clone(),
                block: planned,
                block_id,
                spawn,
                offers,
            },
            opened,
        ))
    }

    pub(super) fn open_offers(
        &self,
        views: &Views,
        opening: Opening<'_>,
        call: &crate::value::CanonicalDigest,
        plans: &[plan::ExecutableRemedyPlan],
        under: &ActEvidence,
    ) -> (
        crate::value::BlockId,
        Vec<(crate::value::OfferId, plan::PlanId)>,
        Vec<Fact>,
    ) {
        let Opening {
            act,
            advance,
            nonce,
            subject,
        } = opening;
        let basis = views.basis_after(advance, subject);
        let (trajectory, block_id) = match subject {
            crate::basis::SubjectKey::Call {
                trajectory,
                batch,
                position,
            } => (
                trajectory,
                crate::value::BlockId::of_proposal(nonce, trajectory, batch, *position, call),
            ),
            crate::basis::SubjectKey::ConfinedResult(dispatch) => (
                dispatch.trajectory(),
                crate::value::BlockId::of_candidate(nonce, dispatch, basis.subject),
            ),
            // A return crosses at the child's stop or is refused there; a prepared approval is
            // spent by releasing its call. Neither carries a stage of its own.
            crate::basis::SubjectKey::Return(_) => unreachable!("no stage stands on a return"),
            crate::basis::SubjectKey::Approval(_) => unreachable!("no stage stands on an approval"),
        };
        let mut ids = Vec::new();
        let mut facts = Vec::new();
        for (index, executable) in plans.iter().enumerate() {
            let offer = crate::value::OfferId::of_plan(
                &block_id,
                index as u32,
                &serde_json_canonicalizer::to_vec(executable).expect("a derived plan canonicalizes"),
            );
            ids.push((offer, executable.id));
            facts.push(Fact::OfferOpened {
                trajectory: trajectory.clone(),
                offer,
                block: block_id,
                act: act.clone(),
                call: *call,
                subject: subject.clone(),
                plan: executable.clone(),
                basis,
                evidence: under.pinned().clone(),
            });
        }
        (block_id, ids, facts)
    }

    fn executable(planned: &PlannedBlock) -> Vec<plan::ExecutableRemedyPlan> {
        planned
            .plans
            .iter()
            .filter_map(plan::RemedyPlan::executable)
            .cloned()
            .collect()
    }

    /// The evidence a refused position is re-checked, planned and surfaced under: `act` behind
    /// [`Engine::position_pins`].
    #[allow(clippy::too_many_arguments)]
    fn position_frame<'a>(
        &self,
        views: &Views,
        subject: &crate::basis::SubjectKey,
        call: &ResolvedCall,
        role: CallRole,
        occurrence: Option<&crate::value::CallOccurrence>,
        advance: &crate::basis::BasisAdvance,
        act: &'a ActEvidence,
    ) -> Result<Cow<'a, ActEvidence>, TransitionError> {
        Ok(
            match self.position_pins(views, subject, call, role, occurrence, advance) {
                Some(pins) => Cow::Owned(act.probe(&pins, self.registry.audience())?),
                None => Cow::Borrowed(act),
            },
        )
    }

    /// The pinned answers a refused position is read under ahead of its act's own.
    ///
    /// A position already decided is read from its record: the pins its pending offer recorded,
    /// its batch's answers beneath them, and `act`'s only for keys neither pins. Nothing about it
    /// is derived again, so a declaration that has since lapsed or been spent changes nothing
    /// its block already said.
    ///
    /// A position decided now is framed by the declaration of a marked spawn standing for it once
    /// `advance` applies: a partial approval, spent together with the approval of the spawn's
    /// remaining gaps, which carries it. Its pins answer the keys they pin and `act` only the
    /// rest, nothing asks a fresh answer for a pinned key, and the offers opened there record
    /// what the declaration pins. Every other position has none; any other approval contributes
    /// nothing unless spent.
    pub(crate) fn position_pins<'v>(
        &self,
        views: &'v Views,
        subject: &crate::basis::SubjectKey,
        call: &ResolvedCall,
        role: CallRole,
        occurrence: Option<&crate::value::CallOccurrence>,
        advance: &crate::basis::BasisAdvance,
    ) -> Option<Cow<'v, AudienceEvidence>> {
        match views.recorded_frame(subject) {
            // A later revision may no longer route a selector the record pinned: no caller can
            // change that record, so its key is simply open again.
            Some(mut recorded) => {
                let audience = self.registry.audience();
                recorded
                    .sources
                    .retain(|claims| audience.route_selector(&claims.provider, &claims.selector).is_ok());
                recorded
                    .lookups
                    .retain(|lookup| audience.providers().contains(&lookup.provider));
                Some(Cow::Owned(recorded))
            }
            None => plan::standing_declaration(role, views, call, occurrence, advance)
                .map(|declaration| Cow::Borrowed(&declaration.evidence)),
        }
    }

    fn decided_follow_up(
        &self,
        views: &Views,
        batch: &ProposalBatch,
        proposals: &[ResolvedCall],
        recorded: &[DispatchId],
        act: &ActEvidence,
    ) -> Result<FollowUp, TransitionError> {
        let composing = ComposingBatch {
            trajectory: &batch.trajectory,
            id: &batch.id,
        };
        // The call each position is about now: the candidate an input hop derived, under the
        // contract its own arguments select and with the pinned evidence that hop consumed,
        // or the proposal.
        let standing: Vec<(&ResolvedCall, ActEvidence)> = proposals
            .iter()
            .enumerate()
            .map(|(position, call)| {
                let subject = composing.subject(position);
                let under = act.overlay(views.candidate_evidence(&subject), self.registry.audience())?;
                // A repeat answers as the decision did, within the frame it was planned under.
                let under = self
                    .position_frame(
                        views,
                        &subject,
                        call,
                        CallRole::of(batch.spawn, position),
                        views.call_occurrence(&subject),
                        &crate::basis::BasisAdvance::default(),
                        &under,
                    )?
                    .into_owned();
                Ok((views.standing_call(&subject).unwrap_or(call), under))
            })
            .collect::<Result<_, TransitionError>>()?;
        let mut released = Vec::new();
        let mut blocked = Vec::new();
        let mut spent = Vec::new();
        let mut settled = Vec::new();
        let mut next = recorded.iter().peekable();
        for (position, call) in proposals.iter().enumerate() {
            // Each release names the position it opened for: identical siblings can be decided
            // apart, so the call alone does not say whose dispatch it is.
            let subject = composing.subject(position);
            match next.next_if(|dispatch| views.subject_dispatch(&subject) == Some(*dispatch)) {
                // Only a dispatch still awaiting its result may be handed back for invocation.
                Some(dispatch) if views.is_open(dispatch) && !views.is_succeeded(dispatch) => released.push(Released {
                    dispatch: dispatch.clone(),
                    call: call.clone(),
                    fork: prepared_fork(views, dispatch),
                }),
                Some(dispatch) => {
                    settled.push(Settled {
                        dispatch: dispatch.clone(),
                        call: call.clone(),
                        outcome: settled_outcome(views, dispatch),
                    });
                }
                None => {
                    // An input hop the agent has since run replaced this proposal, so the call
                    // this position is about now is the candidate, and the check reads its
                    // substitution. Its offers are the ones already pending on
                    // the same subject, which is why the two must be reported together.
                    let (candidate, under) = &standing[position];
                    match self.recheck(views, &subject, &batch.offer_nonce, (*candidate).clone(), under)? {
                        Recheck::Blocked(block) => blocked.push(*block),
                        Recheck::Clear(candidate) => match views.subject_dispatch(&subject).cloned() {
                            Some(dispatch) if views.is_open(&dispatch) && !views.is_succeeded(&dispatch) => {
                                released.push(Released {
                                    dispatch,
                                    call: *candidate,
                                    fork: None,
                                });
                            }
                            Some(dispatch) => settled.push(Settled {
                                outcome: settled_outcome(views, &dispatch),
                                dispatch,
                                call: *candidate,
                            }),
                            None => spent.push(*candidate),
                        },
                    }
                }
            }
        }
        for (_, under) in &standing {
            act.absorb(under);
        }
        Ok(FollowUp::Proposals {
            released,
            blocked,
            spent,
            settled,
        })
    }
}

/// A position composition refused, as its block is planned: judged under its frame.
struct Refused<'p, 'a> {
    position: usize,
    call: &'p ResolvedCall,
    contract: ToolAnnotation,
    raw: RawBlock,
    role: CallRole,
    under: Cow<'a, ActEvidence>,
}

/// The calls `recorded` holds, when `batch` names exactly them — tool and canonical arguments at
/// every position — carrying the annotations `batch` pins; `None` otherwise.
fn recorded_repeat(batch: &ProposalBatch, recorded: &[ResolvedCall]) -> Option<Vec<ResolvedCall>> {
    if batch.proposals.len() != recorded.len() {
        return None;
    }
    batch
        .proposals
        .iter()
        .zip(recorded)
        .map(|(proposed, call)| {
            let arguments = crate::params::CanonicalArguments::parse(&proposed.arguments).ok()?;
            (&proposed.tool == call.tool()
                && arguments.canonical_bytes() == call.canonical_arguments().canonical_bytes())
            .then(|| call.clone().with_annotation(proposed.annotation.clone()))
        })
        .collect()
}

/// The Annotator whose annotation a call still owes, if any. A foreign or
/// out-of-policy answer is a refusal.
fn unanswered(
    registry: &Registry,
    declaration: &crate::contract::ToolDeclaration,
    call: &ResolvedCall,
) -> Result<Option<crate::names::AnnotatorName>, TransitionError> {
    match check::validate_annotation(registry, declaration, call) {
        Ok(()) => Ok(None),
        Err(check::AnnotationRefusal::Needed(annotator)) => Ok(Some(annotator)),
        Err(check::AnnotationRefusal::Foreign(reason)) => Err(TransitionError::ForeignAnnotation { reason }),
        Err(check::AnnotationRefusal::OutsidePolicy(reason)) => Err(TransitionError::InvalidAnnotation { reason }),
    }
}

fn settled_outcome(views: &Views, dispatch: &DispatchId) -> SettledOutcome {
    match views.is_open(dispatch) {
        true => SettledOutcome::Confined,
        false => SettledOutcome::Closed {
            admitted: views.admitted_body(dispatch).cloned(),
        },
    }
}

fn prepared_fork(views: &Views, dispatch: &DispatchId) -> Option<ForkId> {
    let fork = ForkId::of(dispatch);
    (views.prepared_fork(&fork).is_some() && views.bound_child(&fork).is_none() && !views.dispatch_failed(dispatch))
        .then_some(fork)
}
