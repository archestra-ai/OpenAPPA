use super::*;
use appa_runtime_api::Initiator;

pub(super) fn remedy_presentation(
    feedback: String,
    outcomes: Option<appa_runtime_api::Outcomes>,
    offers: Vec<appa_runtime_api::OfferedRemedy>,
    pending: Vec<PendingReview>,
    display: Vec<crate::api::RemedyDisplay>,
    externals: &crate::external::ExternalServices,
) -> RemedyPresentation {
    RemedyPresentation {
        feedback,
        outcomes,
        offers,
        review: reviews(&pending, externals),
        display,
    }
}

/// The reviews a harness with its own channel shows: one per offer whose plan consults a
/// `hitl` authority, the texts of several such authorities joined. A joined review names no
/// one authority, hint or scope, so those read as unknown and a host shows the whole text.
/// Authorities of every other backend answer themselves and need no person here.
pub(in crate::api) fn reviews(
    pending_reviews: &[PendingReview],
    externals: &crate::external::ExternalServices,
) -> Vec<appa_runtime_api::Review> {
    let mut reviews: Vec<appa_runtime_api::Review> = Vec::new();
    for pending in pending_reviews {
        if !externals.is_hitl(&pending.authority) {
            continue;
        }
        match reviews.iter_mut().find(|review| review.offer == pending.offer.0) {
            Some(review) => {
                review.text.push_str("\n\n");
                review.text.push_str(&pending.text);
                review.authority = None;
                review.hint = None;
                review.scope = None;
            }
            None => reviews.push(appa_runtime_api::Review {
                offer: pending.offer.0.clone(),
                text: pending.text.clone(),
                authority: Some(pending.authority.clone()),
                hint: pending.hint.clone(),
                scope: Some(pending.scope.clone()),
            }),
        }
    }
    reviews
}

/// The return and the decision a reference names among the deferred returns one parent owns.
pub(in crate::api) fn referenced_return(
    owned: &[crate::engine::DeferredReturn],
    reference: &ReturnReference,
) -> Option<(appa_engine::value::ChildReturnId, ReturnDecision)> {
    owned.iter().find_map(|deferred| {
        [ReturnDecision::Accept, ReturnDecision::Discard]
            .into_iter()
            .find(|decision| ReturnReference::of(&deferred.id, *decision) == *reference)
            .map(|decision| (deferred.id.clone(), decision))
    })
}

impl Session {
    pub(in crate::api) fn owns_return(&self, reference: &ReturnReference) -> Result<bool, EventError> {
        self.with_view(|context| {
            let owned = context.engine().deferred_returns(context.view, &self.trajectory);
            Ok(referenced_return(&owned, reference).is_some())
        })
    }

    pub(in crate::api) fn deferred_return(
        &self,
        call_id: &str,
    ) -> Result<Option<crate::api::DeferredReturnNotice>, EventError> {
        self.with_view(|context| {
            let Some(dispatch) = context.spawn_dispatch(call_id) else {
                return Ok(None);
            };
            if context
                .engine()
                .prepared_spawn_kind(context.view, &self.trajectory, &dispatch)
                == Some(appa_engine::transition::SpawnKind::FanOut)
            {
                return Err(EventError::FanOutDeferredReturn);
            }
            let Some(deferred) = context
                .engine()
                .deferred_return_of(context.view, &self.trajectory, &dispatch)
            else {
                return Ok(None);
            };
            Ok(Some(crate::api::DeferredReturnNotice {
                feedback: context.engine().deferral_notice(&deferred, &self.presentation),
                accept: ReturnReference::of(&deferred.id, ReturnDecision::Accept),
                discard: ReturnReference::of(&deferred.id, ReturnDecision::Discard),
            }))
        })
    }

    pub(in crate::api) fn deferred_returns(&self) -> Result<Vec<crate::api::OwnedDeferredReturn>, EventError> {
        self.with_view(|context| {
            Ok(context
                .engine()
                .deferred_returns(context.view, &self.trajectory)
                .into_iter()
                .map(|deferred| {
                    let call_id = context
                        .engine()
                        .child_spawn_dispatch(context.view, &self.trajectory, deferred.id.child())
                        .and_then(|dispatch| context.spawn_call_id(&dispatch));
                    crate::api::OwnedDeferredReturn {
                        call_id,
                        child: deferred.id.child().clone(),
                        feedback: context.engine().deferral_notice(&deferred, &self.presentation),
                        accept: ReturnReference::of(&deferred.id, ReturnDecision::Accept),
                        discard: ReturnReference::of(&deferred.id, ReturnDecision::Discard),
                    }
                })
                .collect())
        })
    }

    pub(in crate::api) fn clear_ahead(&self) -> Result<(), EventError> {
        self.append_host_judged(|context| {
            let ahead = AheadState::fold(context.log.host_records());
            let observation =
                ahead
                    .live(&self.trajectory)
                    .cloned()
                    .map(|attempt| appa_eventlog::HostObservation::AheadSettled {
                        trajectory: self.trajectory.clone(),
                        attempt,
                        outcome: appa_eventlog::AheadOutcome::Ended,
                    });
            Ok((observation, ()))
        })
    }

    pub(in crate::api) fn defers_return(&self, call_id: &str) -> Result<bool, EventError> {
        self.with_view(|context| {
            Ok(context.spawn_dispatch(call_id).is_some_and(|dispatch| {
                context
                    .engine()
                    .defers_return(context.view, &self.trajectory, &dispatch)
            }))
        })
    }

    pub(in crate::api) fn takes_no_return(&self, call_id: &str) -> Result<bool, EventError> {
        self.with_view(|context| {
            Ok(context.spawn_dispatch(call_id).is_some_and(|dispatch| {
                context
                    .engine()
                    .takes_no_return(context.view, &self.trajectory, &dispatch)
            }))
        })
    }

    /// This trajectory's decision on a deferred return it owns, named by reference. The
    /// ownership is read in the step that appends the decision.
    pub(in crate::api) async fn on_settle(
        &self,
        reference: &ReturnReference,
    ) -> Result<SettlementDecision, EventError> {
        let trajectory = self.trajectory.clone();
        let decision = self
            .drive_with_evidence(
                |context, _| {
                    let owned = context.engine().deferred_returns(context.view, &trajectory);
                    let (id, decision) = referenced_return(&owned, reference).ok_or(EventError::UnknownOffer)?;
                    Ok(EngineEvent::SettleReturn {
                        trajectory: trajectory.clone(),
                        id,
                        decision,
                    })
                },
                None,
                None,
                Occasion::Other,
            )
            .await?;
        match decision.then {
            Next::PresentToModel(Presentation::Value { value }) => Ok(SettlementDecision::Accepted { value }),
            Next::PresentToModel(Presentation::Discarded) => Ok(SettlementDecision::Discarded),
            Next::PresentToModel(Presentation::Declined { feedback }) => {
                Ok(SettlementDecision::Unacceptable { feedback })
            }
            _ => Err(EventError::UnexpectedDecision),
        }
    }

    /// The model called the `execute_remedy_plan` MCP tool. Executes one
    /// offer by its canonical id, which the runtime
    /// resolved from the quoted form before this point. An offer this
    /// trajectory does not pursue is refused.
    pub async fn on_remedy(
        &self,
        offer: OfferId,
        arguments: RemedyArguments,
        elicitation: Option<&Elicitation>,
        ruling: Option<appa_runtime_api::Ruling>,
    ) -> Result<RemedyDecision, EventError> {
        self.on_remedy_at(
            &offer,
            Initiator::Agent,
            DeclaredReturn::Arguments(arguments),
            elicitation,
            ruling,
            Occasion::Remedy { offer: &offer },
            None,
        )
        .await
    }

    /// Execute an offer the runtime takes itself under the family's
    /// [`appa_runtime_api::AutoApply`], through the execution an agent's takes, recorded as
    /// the runtime's.
    pub(super) async fn auto_apply(
        &self,
        offer: OfferId,
        applying: Option<Applying>,
    ) -> Result<RemedyDecision, EventError> {
        self.on_remedy_at(
            &offer,
            Initiator::AutoApply,
            DeclaredReturn::Arguments(RemedyArguments::default()),
            None,
            None,
            Occasion::Remedy { offer: &offer },
            applying,
        )
        .await
    }

    /// Apply the return a blocked single spawn's own proposal declares through its block's offer.
    #[cfg(test)]
    pub(super) async fn apply_declared_return(
        &self,
        offer: &OfferId,
        declared: DeclaredReturn,
        applying: Applying,
    ) -> Result<RemedyDecision, EventError> {
        self.apply_declared_return_for(offer, declared, Some(applying)).await
    }

    /// Apply the return a blocked spawn's own proposal declares through its block's offer.
    pub(super) async fn apply_declared_return_for(
        &self,
        offer: &OfferId,
        declared: DeclaredReturn,
        applying: Option<Applying>,
    ) -> Result<RemedyDecision, EventError> {
        self.on_remedy_at(
            offer,
            Initiator::Agent,
            declared,
            None,
            None,
            Occasion::Remedy { offer },
            applying,
        )
        .await
    }

    /// Apply the declaration a blocked spawn took through its block's offer. The application
    /// is judged again where it commits, so one the family settled or moved meanwhile is
    /// refused rather than applied.
    pub(super) async fn apply_ahead(
        &self,
        offer: &OfferId,
        claim: &AheadClaim<'_>,
        arguments: RemedyArguments,
        applying: Applying,
    ) -> Result<RemedyDecision, EventError> {
        self.on_remedy_at(
            offer,
            Initiator::Agent,
            DeclaredReturn::Arguments(arguments),
            None,
            None,
            Occasion::AheadApply { offer, claim },
            Some(applying),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn on_remedy_at(
        &self,
        offer: &OfferId,
        initiator: Initiator,
        declared: DeclaredReturn,
        elicitation: Option<&Elicitation>,
        ruling: Option<appa_runtime_api::Ruling>,
        occasion: Occasion<'_>,
        applying: Option<Applying>,
    ) -> Result<RemedyDecision, EventError> {
        let trajectory = self.trajectory.clone();
        let decision = self
            .drive_with_evidence(
                |context, evidence| {
                    if context.offer_pursuer(offer).as_ref() != Some(&trajectory) {
                        return Err(EventError::UnknownOffer);
                    }
                    if let Occasion::AheadApply { claim, .. } = occasion {
                        let ahead = AheadState::fold(context.log.host_records());
                        if ahead.settlement(&trajectory, claim.attempt).is_some()
                            || !matches!(
                                context.judge(&ahead, claim)?,
                                Judgment::Apply { offer: judged, .. } if judged == *offer
                            )
                        {
                            return Err(EventError::AheadMoved);
                        }
                    }
                    // A declaration applied for a spawn that would wait is not applied: its
                    // approval would stand for a release that does not happen. An offer no
                    // longer live records nothing, and the engine refuses it as before, so a
                    // delivery that lost the race still reads the release the other one made.
                    if let Some(applying) = &applying
                        && matches!(
                            context.engine().offer_standing(context.view, &trajectory, offer),
                            crate::api::OfferStanding::Live(_)
                        )
                    {
                        match applying.spawn {
                            SpawnKind::Single(naming) if context.single_spawn_waits(naming) => {
                                return Err(EventError::SpawnOutstanding);
                            }
                            SpawnKind::FanOut => match (&applying.occurrence, &applying.prompt) {
                                (Some(_), Some(prompt)) if context.open_fan_out(prompt).is_some() => {
                                    return Err(EventError::FanOutOutstanding);
                                }
                                (Some(_), Some(_)) => {}
                                _ => return Err(EventError::FanOutUnkeyed),
                            },
                            SpawnKind::Single(_) => {}
                        }
                    }
                    Ok(EngineEvent::ExecuteOffer {
                        trajectory: trajectory.clone(),
                        offer: offer.clone(),
                        initiator,
                        declared: declared.clone(),
                        evidence,
                        entropy: fresh_entropy(),
                        cwd: self.inner.working_directory(&self.root),
                        occurrence: applying.as_ref().and_then(|applying| applying.occurrence.clone()),
                    })
                },
                elicitation,
                ruling,
                occasion,
            )
            .await?;

        match decision.then {
            Next::Approved { tool, bytes, rewritten } => Ok(RemedyDecision::Authorized {
                call: ExactCall { tool, bytes },
                rewritten,
            }),
            Next::PresentToModel(Presentation::Value { value }) => Ok(RemedyDecision::Returned { value }),
            Next::PresentToModel(Presentation::Declined { feedback }) => Ok(RemedyDecision::Declined {
                presentation: RemedyPresentation {
                    feedback,
                    outcomes: None,
                    offers: Vec::new(),
                    review: Vec::new(),
                    display: Vec::new(),
                },
                denied_by: Vec::new(),
                rewritten: None,
            }),
            Next::PresentToModel(Presentation::NoAnswer {
                feedback,
                retry,
                offers,
                review,
            }) => Ok(RemedyDecision::NoAnswer {
                feedback,
                retry,
                offers,
                review: reviews(&review, &self.deployment().externals),
            }),
            Next::PresentToModel(Presentation::Blocked {
                feedback,
                denied_by,
                rewritten,
                outcomes,
                offers,
                review,
                display,
            }) => Ok(RemedyDecision::Declined {
                denied_by,
                rewritten,
                presentation: remedy_presentation(
                    feedback,
                    Some(outcomes),
                    offers,
                    review,
                    display.into_iter().collect(),
                    &self.deployment().externals,
                ),
            }),
            _ => Err(EventError::UnexpectedDecision),
        }
    }
}
