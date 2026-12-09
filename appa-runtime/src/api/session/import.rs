//! Context import: the labels of other families' trajectories joined into an acting one,
//! when the harness carries their context in the acting trajectory's history.

use super::*;
use appa_engine::label::Label;
use appa_engine::registry::TrustChain;
use appa_engine::value::ImportSource;
use appa_eventlog::{Log, StoredLabel};

/// A source as the runtime read it: a session's label under its own family's trust chain, or
/// the floor for a source whose label it could not read.
enum ReadSource {
    Session {
        root: TrajectoryId,
        trajectory: TrajectoryId,
        label: StoredLabel,
    },
    Floor,
}

impl ReadSource {
    /// The source as the acting family's engine imports it: a session's label carried to
    /// `chain` by rank name.
    fn under(&self, chain: &TrustChain) -> (ImportSource, Label) {
        match self {
            ReadSource::Session {
                root,
                trajectory,
                label,
            } => (
                ImportSource::Session {
                    root: root.clone(),
                    trajectory: trajectory.clone(),
                },
                label.under(chain),
            ),
            ReadSource::Floor => (ImportSource::Floor, Label::bottom()),
        }
    }
}

/// Why [`crate::api::Runtime::import_context`] imported nothing: the class a host routes on,
/// and the detail for its logs. Nothing was appended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct ImportRefusal {
    pub class: appa_runtime_api::RefusalClass,
    pub detail: String,
}

impl crate::api::Runtime {
    /// Join the labels of `sources` into the acting trajectory, as one logged import, before
    /// the harness forwards their context in that trajectory's history. A session source joins
    /// at its trajectory's current label. It joins at the floor, the bottom label, when its
    /// family is gone or refuses to replay, or decides under another deployment line or
    /// principal, whose labels this family cannot read alike. An import only narrows: a source
    /// already imported at the same label appends nothing, and nothing is released, offered or approved. The
    /// acting family's opening, and any root fork origin it records, are unchanged.
    pub async fn import_context(
        &self,
        acting: &crate::api::Actor,
        sources: &[ImportSource],
    ) -> Result<(), ImportRefusal> {
        self.import_read(acting, sources).await.map_err(|error| ImportRefusal {
            class: error.class(),
            detail: error.to_string(),
        })
    }

    async fn import_read(&self, acting: &crate::api::Actor, sources: &[ImportSource]) -> Result<(), EventError> {
        let target = self.inner.log(&acting.root)?;
        let read = sources
            .iter()
            .map(|source| match source {
                ImportSource::Session { root, trajectory } => self.read_source(&target, root, trajectory),
                ImportSource::Floor => Ok(ReadSource::Floor),
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.session(&acting.root, crate::api::acting_trajectory(acting))?
            .import_context(&read)
            .await
    }

    fn read_source(
        &self,
        target: &Log,
        root: &TrajectoryId,
        trajectory: &TrajectoryId,
    ) -> Result<ReadSource, EventError> {
        let read = self.inner.log(root).and_then(|log| {
            if !crate::api::peer::decide_alike(target, &log) {
                return Ok(None);
            }
            // One policy snapshot both folds the label and names its rank, so a publish between
            // the two cannot name a rank under a chain that did not fold it.
            let deployment = self.inner.deployment();
            let policy = self.inner.resolve_policy(&deployment, &log)?;
            let view = policy.rebuild_view(&log).map_err(EventError::from)?;
            let label = view
                .views(trajectory)
                .map(|views| views.current_label())
                .ok_or(EventError::UnknownTrajectory)?;
            Ok(Some(StoredLabel::named(&label, policy.engine().trust_chain())))
        });
        match read {
            Ok(Some(label)) => Ok(ReadSource::Session {
                root: root.clone(),
                trajectory: trajectory.clone(),
                label,
            }),
            // A transient failure decides nothing: the next request reads the source again.
            Err(error @ (EventError::Storage(_) | EventError::PolicyMoved { .. })) => Err(error),
            Ok(None) | Err(_) => {
                tracing::debug!(root = %root.0, trajectory = %trajectory.0, "import source unreadable: importing the floor");
                Ok(ReadSource::Floor)
            }
        }
    }
}

impl Session {
    async fn import_context(&self, sources: &[ReadSource]) -> Result<(), EventError> {
        self.drive_with_evidence(
            |context, _| {
                let chain = context.policy.engine().trust_chain();
                Ok(EngineEvent::ImportContext {
                    sources: sources.iter().map(|source| source.under(chain)).collect(),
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
