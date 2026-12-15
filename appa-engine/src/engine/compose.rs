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
    stands_at: &impl Fn(&Views, &crate::basis::SubjectKey, crate::basis::SubjectGeneration) -> bool,
    act: &ActEvidence,
) -> Result<Composed, ComposeRefusal> {
    let trajectory = batch.trajectory;
    let mut needed: Vec<SymbolicAtom> = Vec::new();
    // Only a batch of one call spends an approval; the spend reads under the approval's pins.
    let spend = match proposals {
        [call] => prepared_spend(
            registry,
            &working.view(trajectory),
            call,
            spawn,
            approval,
            owned,
            stands_at,
            act,
            &mut needed,
        )?,
        _ => None,
    };
    if !needed.is_empty() {
        needed.sort();
        needed.dedup();
        return Err(ComposeRefusal::MembershipNeeded(crate::label::MembershipNeeded {
            needed,
        }));
    }
    let frame = spend.as_ref().filter(|spend| spend.frames()).map(|spend| &spend.under);
    let mut composed = Vec::with_capacity(proposals.len());
    // Whether any earlier sibling was refused, and so will be re-planned against the final state.
    let mut refused = false;
    // What earlier siblings of this batch have already taken. One derivation releases one call,
    // and a sibling's take does not reach `working` — only the batch's own `BasisAdvanced` does —
    // so two identical proposals would otherwise both stand on it.
    let mut taken: std::collections::BTreeSet<crate::basis::SubjectKey> = std::collections::BTreeSet::new();
    for (position, call) in proposals.iter().enumerate() {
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
            // stage if that clears, taking none.
            let stages: Vec<(crate::basis::SubjectKey, CallStage)> = match role {
                CallRole::MarkedSpawn(_) => Vec::new(),
                CallRole::Ordinary => views
                    .call_candidates_for(call)
                    .filter(|(subject, _)| {
                        !taken.contains(*subject) && views.takeable(subject, None, |at| stands_at(&views, subject, at))
                    })
                    .map(|(subject, recorded)| {
                        (
                            subject.clone(),
                            CallStage::of(Some(&recorded.derived), recorded.lineage.clone()),
                        )
                    })
                    .collect(),
            };
            // A standing approval is spent first, at exactly the stage it was judged at and under
            // its own pins: whether it stands never depends on fresh answers for the keys it
            // pinned, so none are asked. Only where none is spent is the call judged plainly,
            // under the act's own evidence, which no other approval's pins reach, or within the
            // frame of its current declaration.
            let spent = match &spend {
                Some(spend) => spend.release(registry, &contract, &views, call, role)?,
                None => None,
            };
            let chosen = match spent {
                Some(spent) => Some(spent),
                None => {
                    let context = membership_context(registry, frame.unwrap_or(act));
                    let clears = |stage: &CallStage| {
                        check::evaluate(&contract, &views, call, stage, role, &context)
                            .map(|outcome| matches!(outcome, CheckOutcome::Allow))
                            .map_err(ComposeRefusal::MembershipNeeded)
                    };
                    let mut plain = None;
                    for (subject, stage) in stages {
                        if clears(&stage)? {
                            plain = Some(Release::Plain { takes: Some(subject) });
                            break;
                        }
                    }
                    match plain {
                        Some(plain) => Some(plain),
                        None => clears(&CallStage::default())?.then_some(Release::Plain { takes: None }),
                    }
                }
            };
            let Some(chosen) = chosen else {
                refused = true;
                composed.push(None);
                continue;
            };
            let subject = batch.subject(position);
            let (dispatch, opening) = opened_dispatch(&contract, &views, call, subject, chosen.under(act));
            let mut facts = Vec::new();
            if let Some(staged) = chosen.takes() {
                facts.push(Fact::CandidateConsumed {
                    trajectory: trajectory.clone(),
                    subject: staged.clone(),
                    dispatch: dispatch.clone(),
                });
            }
            if let Release::Spent(spend) = &chosen {
                let prepared = views
                    .approval(&spend.offer)
                    .expect("a spend names an approval this state records")
                    .clone();
                facts.push(Fact::CallApprovalConsumed {
                    trajectory: trajectory.clone(),
                    offer: spend.offer,
                    dispatch: dispatch.clone(),
                });
                facts.extend(approved_release(
                    trajectory,
                    &dispatch,
                    &prepared,
                    spend.contribution.as_ref(),
                    &spend.under,
                ));
                // The spent approval's context read on behalf of this act; the act's
                // operation-scope justification must count those asks.
                act.absorb(&spend.under);
            }
            facts.push(opening);
            let prepares_fork = if matches!(role, CallRole::MarkedSpawn(_)) {
                let return_policy = chosen
                    .spent()
                    .and_then(|spend| views.approval(&spend.offer))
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
            if let Some(subject) = chosen.takes() {
                taken.insert(subject.clone());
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
    Ok(Composed {
        releases: composed,
        frame: spend.filter(Spend::frames).map(|spend| spend.under),
    })
}

/// What a batch's composition decided: each position's release, `None` where refused, and the
/// frame a refused call of a single-call batch is planned within.
pub(crate) struct Composed {
    pub(crate) releases: Vec<Option<SiblingRelease>>,
    frame: Option<ActEvidence>,
}

impl Composed {
    /// The evidence a refused call is planned under: the one it was judged under.
    pub(crate) fn planned_under<'a>(&'a self, act: &'a ActEvidence) -> &'a ActEvidence {
        self.frame.as_ref().unwrap_or(act)
    }
}

/// What one call releases on: the act alone, taking the candidate that cleared it if any, or a
/// spent approval with the context its pins overlay on the act. An approval's evidence exists
/// only inside the spend that consumes it.
enum Release<'s> {
    Plain { takes: Option<crate::basis::SubjectKey> },
    Spent(&'s Spend),
}

impl Release<'_> {
    fn under<'a>(&'a self, act: &'a ActEvidence) -> &'a ActEvidence {
        match self {
            Release::Plain { .. } => act,
            Release::Spent(spend) => &spend.under,
        }
    }

    fn takes(&self) -> Option<&crate::basis::SubjectKey> {
        match self {
            Release::Plain { takes } => takes.as_ref(),
            Release::Spent(spend) => match &spend.judged {
                Judged::Stands { candidate } => candidate.as_ref(),
                Judged::DeclarationOnly => None,
            },
        }
    }

    fn spent(&self) -> Option<&Spend> {
        match self {
            Release::Plain { .. } => None,
            Release::Spent(spend) => Some(spend),
        }
    }
}

/// The standing approval a single-call batch spends before judging the call plainly.
struct Spend {
    offer: crate::value::OfferId,
    judged: Judged,
    /// What the approval's bound output sanitizer derives for the result now.
    contribution: Option<Label>,
    /// The approval's pins overlaid on the act: the context a release on it is made under.
    under: ActEvidence,
}

/// What judging the spend found as the batch began.
enum Judged {
    /// [`approval_stands`] held: the check still blocks at the approval's bound stage and its
    /// rulings cover every gap raised there. Carries the candidate it is bound to, which the
    /// release takes.
    Stands {
        candidate: Option<crate::basis::SubjectKey>,
    },
    /// A declaration alone, which covers no gap and settles no narrowing.
    DeclarationOnly,
}

impl Spend {
    /// The release this spend makes under the approval's pins overlaid on the act. A standing
    /// approval releases on its standing judgment, made on this same view under the same answers:
    /// the overlay merges what that judgment's probe did, refusing only a contradiction. A
    /// declaration alone releases the default stage where nothing but the declaration is owed.
    /// `None` where it does not release.
    fn release(
        &self,
        registry: &Registry,
        contract: &ToolAnnotation,
        views: &Views,
        call: &ResolvedCall,
        role: CallRole,
    ) -> Result<Option<Release<'_>>, ComposeRefusal> {
        let releases = match self.judged {
            Judged::Stands { .. } => true,
            Judged::DeclarationOnly => {
                let context = membership_context(registry, &self.under);
                match check::evaluate(contract, views, call, &CallStage::default(), role, &context)
                    .map_err(ComposeRefusal::MembershipNeeded)?
                {
                    CheckOutcome::Allow => false,
                    CheckOutcome::Block(raw) => raw.requirement_gaps.is_empty() && raw.narrowing.is_none(),
                }
            }
        };
        Ok(releases.then_some(Release::Spent(self)))
    }

    /// A current declaration of a marked spawn is a partial approval, spent together with the
    /// approval of the spawn's remaining gaps, which carries it. So while it is current it frames
    /// that spawn: where it does not release the spawn alone, the remaining block is judged and
    /// planned under its pins, no fresh answer is asked for a key they pin, and the gap offer
    /// opened there pins what the declaration does. Any other approval contributes nothing
    /// unless spent.
    fn frames(&self) -> bool {
        match self.judged {
            Judged::DeclarationOnly => true,
            Judged::Stands { .. } => false,
        }
    }
}

/// The approval a single-call batch spends, if one stands: the first standing approval that
/// covers gaps, a declaration alone otherwise. Only the spent approval's pins, or a current
/// declaration's, reach the act; one that does not stand contributes nothing. Asks the judgments read are added to `needed`.
#[allow(clippy::too_many_arguments)]
fn prepared_spend(
    registry: &Registry,
    views: &Views,
    call: &ResolvedCall,
    spawn: Option<SpawnMark>,
    approval: &impl Fn(&Views, &ResolvedCall) -> Vec<crate::value::OfferId>,
    owned: &impl Fn(&Views, &ResolvedCall) -> Option<crate::value::OfferId>,
    stands_at: &impl Fn(&Views, &crate::basis::SubjectKey, crate::basis::SubjectGeneration) -> bool,
    act: &ActEvidence,
    needed: &mut Vec<SymbolicAtom>,
) -> Result<Option<Spend>, ComposeRefusal> {
    // A malformed call is reported by the composition, at its position.
    let Ok(contract) = contract_for_call(registry, call) else {
        return Ok(None);
    };
    let overlaid = |offer: &crate::value::OfferId| {
        let prepared = views
            .approval(offer)
            .expect("a spend names an approval this state records");
        act.overlay(&prepared.evidence, registry.audience())
            .map_err(ComposeRefusal::Evidence)
    };
    // An approval declaring a child's return policy spends only at the marked spawn's position,
    // and one declaring none only at an ordinary one.
    let proposing = CallRole::of(spawn, 0);
    let marked = matches!(proposing, CallRole::MarkedSpawn(_));
    let mut spendable: Vec<crate::value::OfferId> = approval(views, call)
        .into_iter()
        .filter(|offer| {
            views.approval(offer).is_some_and(|prepared| {
                prepared.return_policy.is_some() == marked && prepared.deferral == proposing.deferral()
            })
        })
        .collect();
    // A proposal that owns a declaration standing where the act began releases on that
    // declaration or on an approval that carries it, never on another call's.
    let own = owned(views, call).filter(|own| {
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
    let mut declaration = None;
    for offer in spendable {
        let Some(prepared) = views.approval(&offer) else {
            continue;
        };
        if prepared.declares_only() {
            declaration.get_or_insert(offer);
            continue;
        }
        let Ok(probe) = act.probe(&prepared.evidence, registry.audience()) else {
            continue;
        };
        // Only a spent approval's consumption reads atoms the check's own evaluation never
        // touches: its rulings' mandates.
        let asks = approval_atoms(registry, prepared)
            .into_iter()
            .filter(|atom| !probe.expansions.settled(atom));
        let judged = approval_stands(
            registry,
            views,
            &contract,
            call,
            &offer,
            prepared,
            &|subject, at| stands_at(views, subject, at),
            &membership_context(registry, &probe),
        );
        act.absorb(&probe);
        match judged {
            Ok(Standing::Lapsed) => continue,
            Ok(Standing::Stands(contribution)) => {
                needed.extend(asks);
                let posed = &views
                    .offer(&offer)
                    .expect("an approval stands only on the offer it was posed by")
                    .subject;
                return Ok(Some(Spend {
                    offer,
                    judged: Judged::Stands {
                        candidate: views.recorded_candidate(posed).map(|_| posed.clone()),
                    },
                    contribution,
                    under: overlaid(&offer)?,
                }));
            }
            Err(more) => {
                needed.extend(asks.chain(more.needed));
                return Ok(None);
            }
        }
    }
    declaration
        .map(|offer| {
            Ok(Spend {
                offer,
                judged: Judged::DeclarationOnly,
                contribution: None,
                under: overlaid(&offer)?,
            })
        })
        .transpose()
}

/// [`approval_stands`] judged under the approval's own pins, the act's answers filling only
/// what they leave open: whether an approval stands never depends on what another act read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stands_under_its_pins(
    registry: &Registry,
    views: &Views,
    contract: &ToolAnnotation,
    call: &ResolvedCall,
    offer: &crate::value::OfferId,
    prepared: &crate::projection::PreparedApproval,
    stands_at: &dyn Fn(&crate::basis::SubjectKey, crate::basis::SubjectGeneration) -> bool,
    act: &ActEvidence,
) -> Result<Standing, crate::label::MembershipNeeded> {
    // Pins this build cannot read leave nothing to stand on.
    let Ok(probe) = act.probe(&prepared.evidence, registry.audience()) else {
        return Ok(Standing::Lapsed);
    };
    let judged = approval_stands(
        registry,
        views,
        contract,
        call,
        offer,
        prepared,
        stands_at,
        &membership_context(registry, &probe),
    );
    act.absorb(&probe);
    judged
}

/// Whether a prepared approval answers its call under the rules deciding now.
pub(crate) enum Standing {
    Lapsed,
    /// It stands, with what its bound output sanitizer derives for the result.
    Stands(Option<Label>),
}

/// Does a prepared approval still answer its call under the rules deciding now? Spending one is
/// a decision of this build, whichever build prepared it. It answers the call as its offer posed
/// it, at that offer's stage, and stands only where the check still blocks there now, its
/// rulings cover every gap raised, its narrowing settlement is one the current rules offer, and a bound output
/// sanitizer still derives the result. One that does not stand is neither spent nor current. A
/// declaration alone stands: it covers no gap. `Err` asks for the answers this reads.
#[allow(clippy::too_many_arguments)]
pub(crate) fn approval_stands(
    registry: &Registry,
    views: &Views,
    contract: &ToolAnnotation,
    call: &ResolvedCall,
    offer: &crate::value::OfferId,
    prepared: &crate::projection::PreparedApproval,
    stands_at: &dyn Fn(&crate::basis::SubjectKey, crate::basis::SubjectGeneration) -> bool,
    context: &MembershipContext<'_>,
) -> Result<Standing, crate::label::MembershipNeeded> {
    if prepared.declares_only() {
        return Ok(Standing::Stands(None));
    }
    let Some(posed) = views.offer(offer).map(|recorded| &recorded.subject) else {
        return Ok(Standing::Lapsed);
    };
    // An approval judged at a derivation is bound to it: one whose candidate its release
    // cannot take has no stage to release at.
    if views.recorded_candidate(posed).is_some() && !views.takeable(posed, Some(offer), |at| stands_at(posed, at)) {
        return Ok(Standing::Lapsed);
    }
    // Where nothing blocks the call now, the approval has nothing to answer: its pins and its
    // rulings would only stand in for the judgment the proposal gets without it.
    let CheckOutcome::Block(raised) = check::evaluate(
        contract,
        views,
        call,
        &views.call_stage(posed),
        views.call_role(posed),
        context,
    )?
    else {
        return Ok(Standing::Lapsed);
    };
    match crate::execute::rulings_cover(
        registry,
        contract,
        &raised,
        prepared
            .rulings
            .iter()
            .map(|given| (&given.authority, given.covers.as_slice())),
        context,
    ) {
        Ok(()) => {}
        Err(crate::execute::PlanError::MembershipNeeded(needed)) => return Err(needed),
        Err(_) => return Ok(Standing::Lapsed),
    }
    if !crate::plan::settles_narrowing(
        registry,
        views,
        contract,
        call,
        raised.narrowing.as_ref(),
        prepared.acceptance.as_ref(),
        prepared.output.as_ref(),
        context,
    )? {
        return Ok(Standing::Lapsed);
    }
    match &prepared.output {
        // A bound sanitizer that derives nothing leaves the approval nothing to land.
        Some(crate::plan::OutputRemedy::Sanitize(sanitizer)) => {
            Ok(
                crate::plan::bound_contribution(registry, contract, &call.output_label(contract), sanitizer, context)?
                    .map_or(Standing::Lapsed, |derived| Standing::Stands(Some(derived))),
            )
        }
        _ => Ok(Standing::Stands(None)),
    }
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
