use super::*;

/// The records a spent approval lands on its dispatch. `contribution` is what its bound output
/// sanitizer derives for the result now; the spend gate admits a sanitizing approval only where
/// it derives one, and the seal refuses a landing that departs from the approval.
fn approved_release(
    trajectory: &TrajectoryId,
    dispatch: &DispatchId,
    approval: &crate::projection::PreparedApproval,
    contribution: Option<&Label>,
    act: &ActEvidence,
) -> Vec<Fact> {
    let mut facts = Vec::new();
    if let Some(narrowing) = &approval.acceptance {
        facts.push(Fact::Acceptance {
            trajectory: trajectory.clone(),
            dispatch: dispatch.clone(),
            plan: approval.plan,
            narrowing: narrowing.clone(),
        });
    }
    facts.extend(approval.rulings.iter().map(|given| Fact::Ruling {
        trajectory: trajectory.clone(),
        dispatch: dispatch.clone(),
        plan: approval.plan,
        authority: given.authority.clone(),
        covers: given.covers.clone(),
        reviewed: given.reviewed.clone(),
        evidence: act.pinned().clone(),
    }));
    match &approval.output {
        Some(crate::plan::OutputRemedy::Withhold) => facts.push(Fact::OutputWithheld {
            trajectory: trajectory.clone(),
            dispatch: dispatch.clone(),
            plan: approval.plan,
        }),
        Some(crate::plan::OutputRemedy::Sanitize(sanitizer)) => {
            facts.extend(contribution.map(|contribution| Fact::OutputSanitizerBound {
                trajectory: trajectory.clone(),
                dispatch: dispatch.clone(),
                plan: approval.plan,
                sanitizer: sanitizer.clone(),
                contribution: contribution.clone(),
                evidence: act.pinned().clone(),
            }));
        }
        None => {}
    }
    facts
}

/// Build the `DispatchOpened` fact for a call: its proposed committed label, the effects it would
/// commit on success, its occurrence (a repeat identical call is a new dispatch), and the subject
/// whose decision released it.
pub(crate) fn opened_dispatch(
    contract: &ToolAnnotation,
    views: &Views,
    call: &ResolvedCall,
    subject: crate::basis::SubjectKey,
    act: &ActEvidence,
) -> (DispatchId, Fact) {
    let digest = call.digest();
    let occurrence = views.dispatch_count(&digest);
    let dispatch = DispatchId::new(views.trajectory().clone(), digest, occurrence);
    let current = views.current_label();
    let fact = Fact::DispatchOpened {
        trajectory: views.trajectory().clone(),
        dispatch: dispatch.clone(),
        tool: call.tool().clone(),
        arguments: call.canonical_arguments().clone(),
        proposed_label: current.combine(&call.output_label(contract)),
        receiving: current.clone(),
        proposed_effects: contract.emits.clone(),
        annotation: call.annotation().cloned(),
        held: call.held().cloned(),
        evidence: act.pinned().clone(),
        subject,
        terms: crate::fact::ReleaseTerms::of(contract),
    };
    (dispatch, fact)
}

pub(crate) struct SiblingRelease {
    pub(crate) dispatch: DispatchId,
    /// The kind of fork a marked spawn's release prepares, at `ForkId::of(&dispatch)`.
    pub(crate) prepares_fork: Option<crate::transition::SpawnKind>,
    pub(crate) facts: Vec<Fact>,
}

/// Which batch a composition is running: the trajectory it belongs to, and the batch's own id.
/// Together they name each position's subject — what the openings record, so a repeat
/// answers with the dispatch its own position opened.
#[derive(Clone, Copy)]
pub(crate) struct ComposingBatch<'a> {
    pub(crate) trajectory: &'a TrajectoryId,
    pub(crate) id: &'a crate::transition::ProposalBatchId,
}

impl ComposingBatch<'_> {
    pub(crate) fn subject(&self, position: usize) -> crate::basis::SubjectKey {
        crate::basis::SubjectKey::Call {
            trajectory: self.trajectory.clone(),
            batch: self.id.clone(),
            position: position as u32,
        }
    }
}

pub(crate) enum ComposeRefusal {
    Malformed(EngineError),
    MembershipNeeded(crate::label::MembershipNeeded),
    Evidence(crate::audience::EvidenceRefusal),
}

pub(crate) fn membership_context<'e>(registry: &'e Registry, act: &'e ActEvidence) -> MembershipContext<'e> {
    let audience = registry.audience();
    MembershipContext::new(audience.within_assertions(), audience.providers(), &act.expansions)
}

/// The atoms a spent approval's consumption reads: each ruling's mandate over its covered
/// gaps. The bound output sanitizer reads its transition against the result when it applies.
fn approval_atoms(registry: &Registry, approval: &crate::projection::PreparedApproval) -> Vec<SymbolicAtom> {
    let providers = registry.audience().providers();
    approval
        .rulings
        .iter()
        .filter_map(|given| registry.authority(&given.authority).map(|authority| (authority, given)))
        .flat_map(|(authority, given)| authority.mandate.reads(&given.covers, providers))
        .collect()
}

/// The ordered in-batch composition, position by position: what each proposed sibling
/// does, and the records that say so. `None` at a position is a refusal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_batch<'a>(
    registry: &Registry,
    working: &mut std::borrow::Cow<'a, Projection>,
    batch: ComposingBatch<'_>,
    proposals: &[ResolvedCall],
    spawn: Option<SpawnMark>,
    approval: &impl Fn(&Views, &ResolvedCall) -> Vec<crate::value::OfferId>,
    owned: &impl Fn(&Views, &ResolvedCall) -> Option<crate::value::OfferId>,
    staged: &impl Fn(
        &Views,
        &ResolvedCall,
        &std::collections::BTreeSet<crate::basis::SubjectKey>,
    ) -> Vec<crate::basis::SubjectKey>,
    act: &ActEvidence,
) -> Result<Vec<Option<SiblingRelease>>, ComposeRefusal> {
    let trajectory = batch.trajectory;
    let singleton = proposals.len() == 1;
    let mut needed: Vec<SymbolicAtom> = Vec::new();
    // Owned only where a spent approval overlays its pins; every other sibling reads the act's.
    // Beside it, what the approval's bound output sanitizer derives for the result, where it does.
    let mut per_call: Vec<(
        std::borrow::Cow<'_, ActEvidence>,
        Option<crate::value::OfferId>,
        Option<Label>,
    )> = Vec::with_capacity(proposals.len());
    {
        let views = working.view(trajectory);
        for (position, call) in proposals.iter().enumerate() {
            let Ok(contract) = contract_for_call(registry, call) else {
                // Reported as malformed by the composition below, at its position.
                per_call.push((std::borrow::Cow::Borrowed(act), None, None));
                continue;
            };
            // An approval declaring a child's return policy spends only at the marked spawn's
            // position, and one declaring none only at an ordinary one.
            let proposing = CallRole::of(spawn, position);
            let marked = matches!(proposing, CallRole::MarkedSpawn(_));
            //
            // A marked spawn may hold its return declaration beside the approval that covers its
            // other gaps, which carries the same declaration; the covering one is spent.
            let mut spendable: Vec<crate::value::OfferId> = if singleton { approval(&views, call) } else { Vec::new() }
                .into_iter()
                .filter(|offer| {
                    views.approval(offer).is_some_and(|prepared| {
                        prepared.return_policy.is_some() == marked && prepared.deferral == proposing.deferral()
                    })
                })
                .collect();
            // A proposal that owns a declaration standing where the act began releases on that
            // declaration or on an approval that carries it, never on another call's.
            let own = owned(&views, call).filter(|own| {
                marked
                    && views
                        .approval(own)
                        .is_some_and(|prepared| prepared.deferral == proposing.deferral())
            });
            if let Some(own) = own {
                spendable.retain(|offer| {
                    *offer == own
                        || views
                            .approval(offer)
                            .is_some_and(|prepared| prepared.carries == Some(own))
                });
            }
            // An approval bound to this proposal's own occurrence is the one made for it.
            spendable.sort_by_key(|offer| {
                views
                    .approval(offer)
                    .is_none_or(|prepared| prepared.occurrence.is_none())
            });
            let spends = spendable
                .iter()
                .find(|offer| views.approval(offer).is_some_and(|prepared| !prepared.declares_only()))
                .or(spendable.first())
                .copied();
            let under = match spends.and_then(|offer| views.approval(&offer)) {
                Some(prepared) => std::borrow::Cow::Owned(
                    act.overlay(&prepared.evidence, registry.audience())
                        .map_err(ComposeRefusal::Evidence)?,
                ),
                None => std::borrow::Cow::Borrowed(act),
            };
            // The check's own reads surface from its three-valued evaluation below — asking
            // by the label's actual state, not the contract's whole vocabulary. Only a spent
            // approval's consumption reads atoms the evaluation never touches.
            let mut contribution = None;
            if let Some(prepared) = spends.and_then(|offer| views.approval(&offer)) {
                needed.extend(
                    approval_atoms(registry, prepared)
                        .into_iter()
                        .filter(|atom| !under.expansions.settled(atom)),
                );
                if let Some(crate::plan::OutputRemedy::Sanitize(sanitizer)) = &prepared.output {
                    match crate::plan::bound_contribution(
                        registry,
                        &contract,
                        &call.output_label(&contract),
                        sanitizer,
                        &membership_context(registry, &under),
                    ) {
                        Ok(derived) => contribution = derived,
                        Err(asked) => needed.extend(asked.needed),
                    }
                }
            }
            per_call.push((under, spends, contribution));
        }
    }
    if !needed.is_empty() {
        needed.sort();
        needed.dedup();
        return Err(ComposeRefusal::MembershipNeeded(crate::label::MembershipNeeded {
            needed,
        }));
    }
    let mut composed = Vec::with_capacity(proposals.len());
    // Whether any earlier sibling was refused, and so will be re-planned against the final state.
    let mut refused = false;
    // What earlier siblings of this batch have already taken. One derivation releases one call,
    // and a sibling's take does not reach `working` — only the batch's own `BasisAdvanced` does —
    // so two identical proposals would otherwise both stand on it.
    let mut taken: std::collections::BTreeSet<crate::basis::SubjectKey> = std::collections::BTreeSet::new();
    for (position, call) in proposals.iter().enumerate() {
        let (under, spends, contribution) = &per_call[position];
        let release = {
            let views = working.view(trajectory);
            let malformed = ComposeRefusal::Malformed;
            let contract = contract_for_call(registry, call).map_err(malformed)?;
            contract
                .parameters
                .validate(call.arguments())
                .map_err(|error| malformed(EngineError::InvalidCall(error)))?;
            let role = CallRole::of(spawn, position);
            // The derivations earlier blocks' remedies staged for exactly these bytes. Taking one
            // puts the call at that sanitizer's stage — its derived label and spent lineage —
            // while every other term is judged against current state, so a trajectory that
            // narrowed since the derivation landed re-gates the call rather than releasing it on
            // the terms it was staged under. A marked spawn takes none: its fork's return policy
            // rides on an approval, which a derivation does not carry.
            //
            // A derivation's label is a claim about the bytes, so where several stand for the same
            // bytes the call clears if any of them covers it: it is judged under each in subject
            // order and takes the first that clears. Failing those, it releases at the default
            // stage if that clears, taking none, else it blocks under the first.
            let stages: Vec<(crate::basis::SubjectKey, CallStage)> = match role {
                CallRole::MarkedSpawn(_) => Vec::new(),
                CallRole::Ordinary => staged(&views, call, &taken)
                    .into_iter()
                    .filter_map(|subject| {
                        let recorded = views.recorded_candidate(&subject)?;
                        Some((
                            subject,
                            CallStage::of(Some(&recorded.derived), recorded.lineage.clone()),
                        ))
                    })
                    .collect(),
            };
            let context = membership_context(registry, under);
            let mut judged: Option<(crate::basis::SubjectKey, CheckOutcome)> = None;
            for (subject, stage) in stages {
                let outcome = check::evaluate(&contract, &views, call, &stage, role, &context)
                    .map_err(ComposeRefusal::MembershipNeeded)?;
                let clears = matches!(outcome, CheckOutcome::Allow);
                if clears || judged.is_none() {
                    judged = Some((subject, outcome));
                }
                if clears {
                    break;
                }
            }
            let (takes, outcome) = match judged {
                Some((subject, CheckOutcome::Allow)) => (Some(subject), CheckOutcome::Allow),
                blocked => {
                    let unstaged = check::evaluate(&contract, &views, call, &CallStage::default(), role, &context)
                        .map_err(ComposeRefusal::MembershipNeeded)?;
                    match (blocked, unstaged) {
                        (_, CheckOutcome::Allow) => (None, CheckOutcome::Allow),
                        (Some((subject, outcome)), CheckOutcome::Block(_)) => (Some(subject), outcome),
                        (None, outcome) => (None, outcome),
                    }
                }
            };
            // Spending an approval is a decision of this build, whichever build prepared it. The
            // approval answers the call as its offer posed it, at that offer's stage: it releases
            // only where its rulings cover every gap the check raises there now and its
            // settlement is one the current rules offer for the narrowing. A declaration alone
            // covers no gap and settles no narrowing.
            let covers = |raw: &crate::check::RawBlock, offer: &crate::value::OfferId| {
                let Some(prepared) = views.approval(offer) else {
                    return false;
                };
                if prepared.declares_only() {
                    return raw.requirement_gaps.is_empty() && raw.narrowing.is_none();
                }
                let Some(posed) = views.offer(offer).map(|recorded| &recorded.subject) else {
                    return false;
                };
                let stage = views.call_stage(posed);
                let raised = match check::evaluate(&contract, &views, call, &stage, views.call_role(posed), &context) {
                    Ok(CheckOutcome::Allow) => return true,
                    Ok(CheckOutcome::Block(raised)) => raised,
                    // An answer the act did not carry covers nothing: the call stays blocked.
                    Err(_) => return false,
                };
                crate::execute::rulings_cover(
                    registry,
                    &contract,
                    &raised,
                    prepared
                        .rulings
                        .iter()
                        .map(|given| (&given.authority, given.covers.as_slice())),
                    &context,
                )
                .is_ok()
                    && crate::plan::settles_narrowing(
                        registry,
                        &views,
                        &contract,
                        call,
                        raised.narrowing.as_ref(),
                        prepared.acceptance.as_ref(),
                        prepared.output.as_ref(),
                        &context,
                    )
                    && (!matches!(prepared.output, Some(crate::plan::OutputRemedy::Sanitize(_)))
                        || contribution.is_some())
            };
            let consumes = match &outcome {
                CheckOutcome::Allow => None,
                CheckOutcome::Block(raw) => match spends.filter(|offer| covers(raw, offer)) {
                    Some(offer) => Some(offer),
                    None => {
                        refused = true;
                        composed.push(None);
                        continue;
                    }
                },
            };
            let subject = batch.subject(position);
            let (dispatch, opening) = opened_dispatch(&contract, &views, call, subject, under);
            let mut facts = Vec::new();
            if let Some(staged) = &takes {
                facts.push(Fact::CandidateConsumed {
                    trajectory: trajectory.clone(),
                    subject: staged.clone(),
                    dispatch: dispatch.clone(),
                });
            }
            if let Some(offer) = consumes {
                let prepared = views
                    .approval(&offer)
                    .expect("the currency test answered with an approval this state records")
                    .clone();
                facts.push(Fact::CallApprovalConsumed {
                    trajectory: trajectory.clone(),
                    offer,
                    dispatch: dispatch.clone(),
                });
                facts.extend(approved_release(
                    trajectory,
                    &dispatch,
                    &prepared,
                    contribution.as_ref(),
                    under,
                ));
            }
            facts.push(opening);
            let prepares_fork = if matches!(role, CallRole::MarkedSpawn(_)) {
                let return_policy = consumes
                    .and_then(|offer| views.approval(&offer))
                    .and_then(|prepared| prepared.return_policy.clone())
                    .expect(
                        "a marked spawn releases only by spending an approval that declares its child's return policy",
                    );
                let kind = spawn
                    .map(SpawnMark::kind)
                    .expect("a marked spawn's role comes from the batch's spawn mark");
                facts.push(Fact::ForkPrepared {
                    trajectory: trajectory.clone(),
                    fork: ForkId::of(&dispatch),
                    snapshot: views.freeze_basis(),
                    return_policy,
                    kind,
                });
                Some(kind)
            } else {
                None
            };
            if let Some(subject) = takes {
                taken.insert(subject);
            }
            SiblingRelease {
                dispatch,
                prepares_fork,
                facts,
            }
        };
        if position + 1 < proposals.len() || refused {
            working.to_mut().fold_all(&release.facts);
        }
        composed.push(Some(release));
    }
    // A spent approval's overlay context read on behalf of this act; the act's
    // operation-scope justification must count those asks.
    for (under, _, _) in &per_call {
        if let std::borrow::Cow::Owned(under) = under {
            act.absorb(under);
        }
    }
    Ok(composed)
}

fn contract_for_call<'a>(
    registry: &'a Registry,
    call: &'a ResolvedCall,
) -> Result<std::borrow::Cow<'a, ToolAnnotation>, EngineError> {
    registry.annotation_of(call).ok_or_else(|| {
        if registry.provider_run_annotation(call.tool()).is_some() {
            EngineError::ProviderRunTool(call.tool().as_str().to_string())
        } else {
            EngineError::UnknownTool(call.tool().as_str().to_string())
        }
    })
}
