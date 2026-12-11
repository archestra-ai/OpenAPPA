//! PostgreSQL storage for embedded hosts. The host installs the schema; Rust
//! retains the SQLite event encoding and policy-file validation. Each pooled
//! connection has a dedicated thread, which keeps the synchronous log API
//! usable from async hooks.
//!
//! A host that needs several statements on one connection — its own rows
//! written beside a hook dispatch — leases one ([`LogStore::lease`]) and runs
//! its own SQL there through [`LeasedPostgres::with_client`]. Work on
//! different leases runs concurrently. A returned connection has any
//! transaction the host left open rolled back. One that returns closed, or
//! that does not answer that reset, is dropped, and a later checkout opens
//! another in its place.
//!
//! Receipts, held peer messages and embedded peer messages
//! coordinate through rows alone. A primary key admits one row per identity
//! (`INSERT … ON CONFLICT DO NOTHING`), and writers that must not interleave
//! lock a row they share (`SELECT … FOR UPDATE`) for one transaction: the
//! receipt row itself, the receiver's `openappa_peer_inboxes` row, or the
//! family's `openappa_roots` row. Whether a pending receipt's owner still
//! drives it is the lease on its row, judged by the database clock.
//!
//! A decided batch is fenced at its deployment's head: its append reads the head with
//! `SELECT … FOR SHARE` on the `openappa_deployments` row as its last lock, and a publish moves
//! the head with an `UPDATE` of that row, so the two serialize. Every transaction here opens at
//! READ COMMITTED explicitly: under a stricter host default a locking read of a row a publish
//! moved would fail with a serialization error rather than read the new head.
//!
//! The host's migrations provide the schema: `openappa_events`, `openappa_policy_files`,
//! `openappa_deployments`, `openappa_policy_revisions`, `openappa_host_keys`, the receipt tables `openappa_operations` and
//! `openappa_processed_results`, `openappa_held_peer_messages` with
//! `openappa_peer_inboxes`, `openappa_roots`, and optionally `openappa_view_checkpoints`.
//! `tests/fixtures/host_schema.sql` holds the full DDL.

use std::fmt::Write;
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use crate::encryption::{StorageCipher, field_context};
use ::postgres::{Client, GenericClient};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::*;
use crate::embedded::{
    DirectTake, EmbeddedClaim, EmbeddedError, EmbeddedRow, EmbeddedStatus, NewEmbedded, ReadClaim, ReadTake,
    StoredEmbedded, TICKET_BOUND, TICKET_OPENING, classify_read, next_read_ticket, read_ticket, same_payload,
};
use crate::encoding::{SequenceGap, contiguous_from, decode_body, open_log, opening_policy_key, push_batch};
use crate::held::{NewHeld, StoredNotice, millis, quota_limit};
use crate::receipts::{
    Completion, SessionScope, StoredLease, StoredOperation, StoredOperationInput, StoredResult,
    resolve_operation_claim, resolve_operation_completion, resolve_result_claim, resolve_result_completion,
};

mod target;
use target::Target;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PostgresError(pub String);

impl From<::postgres::Error> for PostgresError {
    fn from(error: ::postgres::Error) -> Self {
        let Some(database) = error.as_db_error() else {
            return Self(error.to_string());
        };
        // The driver's Display says only "db error". Its server message, detail, hint and
        // query context can contain receipt values, so retain only the code and schema objects.
        let mut diagnostic = format!(
            "PostgreSQL {} (SQLSTATE {})",
            database.parsed_severity().unwrap_or(::postgres::error::Severity::Error),
            database.code().code(),
        );
        for (field, name) in [
            ("schema", database.schema()),
            ("table", database.table()),
            ("column", database.column()),
            ("datatype", database.datatype()),
            ("constraint", database.constraint()),
        ] {
            if let Some(name) = name {
                let _ = write!(diagnostic, "; {field}={name:?}");
            }
        }
        Self(diagnostic)
    }
}

/// Why a store could not hand out a connection.
#[derive(Debug, thiserror::Error)]
pub enum LeaseError {
    #[error("no PostgreSQL connection became free within {0:?}")]
    Exhausted(Duration),
    #[error("PostgreSQL connection failed: {0}")]
    Connect(#[from] PostgresError),
    #[error("only a PostgreSQL store leases connections")]
    NotPostgres,
}

impl From<LeaseError> for PostgresError {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Connect(error) => error,
            other => Self(other.to_string()),
        }
    }
}

struct ConnectionState {
    client: Client,
    /// Host SQL ran on this connection, so it may have left a transaction open.
    host_sql: bool,
}

type Job = Box<dyn FnOnce(&mut ConnectionState) + Send>;

/// One connection on its own thread. The thread ends when the worker drops.
struct Worker {
    sender: mpsc::Sender<Job>,
}

impl Worker {
    /// `wait` bounds each connection attempt and the opening as a whole, unless the URL
    /// sets its own `connect_timeout`.
    fn connect(target: Target, wait: Duration, stall: Option<Duration>) -> Result<Worker, PostgresError> {
        let (sender, receiver) = mpsc::channel::<Job>();
        let (ready, initialized) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("appa-postgres".into())
            .spawn(move || {
                let connect = || -> Result<Client, PostgresError> {
                    if let Some(stall) = stall {
                        std::thread::sleep(stall);
                    }
                    let Target { mut config, tls } = target;
                    if config.get_connect_timeout().is_none() {
                        config.connect_timeout(wait);
                    }
                    let mut client = config.connect(tls)?;
                    // Deliberately no DDL. Core host migrations are required at startup;
                    // optional file-event migrations are checked only when file tracking uses them.
                    client.batch_execute(
                        "SELECT root, seq, payload FROM openappa_events LIMIT 0;
                    SELECT hash, bytes FROM openappa_policy_files LIMIT 0;
                    SELECT name, head FROM openappa_deployments LIMIT 0;
                    SELECT deployment, revision, hash FROM openappa_policy_revisions LIMIT 0;
                    SELECT key, root FROM openappa_host_keys LIMIT 0;
                    SELECT seq, id, receiver, digest, label, body, expires_at, notified FROM openappa_held_peer_messages LIMIT 0;
                    SELECT seq, id, root, sender, recipient, pending_spawn, dispatch, digest, label, body, status, read_call_id, decision, expires_at, read_arguments, created_at FROM openappa_embedded_peer_messages LIMIT 0;
                    SET lock_timeout = '30s'; SET statement_timeout = '60s'",
                    )?;
                    check_receipt_keys(&mut client)?;
                    Ok(client)
                };
                match connect() {
                    Ok(client) => {
                        let _ = ready.send(Ok(()));
                        let mut state = ConnectionState {
                            client,
                            host_sql: false,
                        };
                        for job in receiver {
                            job(&mut state);
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|e| PostgresError(e.to_string()))?;
        initialized
            .recv_timeout(wait)
            .map_err(|_| PostgresError("the PostgreSQL connection did not open in time".into()))??;
        Ok(Worker { sender })
    }

    /// Run `job` on the connection's thread. `None`: the worker is gone, or it gave no
    /// answer within `wait`.
    fn ask<T: Send + 'static>(
        &self,
        wait: Option<Duration>,
        job: impl FnOnce(&mut ConnectionState) -> T + Send + 'static,
    ) -> Option<T> {
        let (send, recv) = mpsc::sync_channel(1);
        self.sender
            .send(Box::new(move |state| {
                let _ = send.send(job(state));
            }))
            .ok()?;
        match wait {
            Some(wait) => recv.recv_timeout(wait).ok(),
            None => recv.recv().ok(),
        }
    }

    fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut ConnectionState) -> Result<T, PostgresError> + Send + 'static,
    ) -> Result<T, PostgresError> {
        self.ask(None, operation)
            .ok_or_else(|| PostgresError("connection worker stopped".into()))?
    }

    /// Leave the connection as a fresh one would be: no open transaction, and so no row lock
    /// it held. `false` means the connection cannot be reused, and an answer that does not come
    /// within `wait` counts as one.
    fn reset(&self, wait: Duration, stall: Option<Duration>) -> bool {
        self.ask(Some(wait), move |state| {
            if let Some(stall) = stall {
                std::thread::sleep(stall);
            }
            let mut reset = || -> Result<(), ::postgres::Error> {
                if state.host_sql {
                    state.host_sql = false;
                    state.client.batch_execute("ROLLBACK")?;
                }
                Ok(())
            };
            reset().is_ok() && !state.client.is_closed()
        })
        .unwrap_or(false)
    }

    /// Whether an idle connection still serves. The client learns that the server ended
    /// it, or left it inside a failed transaction, only by using it.
    fn serves(&self, wait: Duration) -> bool {
        self.ask(Some(wait), |state| state.client.batch_execute("SELECT 1").is_ok())
            .unwrap_or(false)
    }
}

struct Pool {
    target: Target,
    max_connections: NonZeroUsize,
    state: Mutex<PoolState>,
    freed: Condvar,
}

/// A connection that came back this recently is leased again without being asked whether
/// it still serves, so a busy pool pays no round-trip for the check.
const TRUSTED_IDLE: Duration = Duration::from_secs(1);

struct PoolState {
    /// Each with the moment it came back.
    idle: Vec<(Worker, Instant)>,
    /// Connections that exist: idle, leased, or being opened.
    open: usize,
    checkout_wait: Duration,
    reset_wait: Duration,
    /// Armed only by the `fault-injection` fail point.
    stall_next_reset: Option<Duration>,
    /// Armed only by the `fault-injection` fail point.
    stall_next_connect: Option<Duration>,
}

impl Pool {
    fn state(&self) -> std::sync::MutexGuard<'_, PoolState> {
        self.state
            .lock()
            .expect("the pool mutex is never poisoned: no panic runs while it is held")
    }

    fn checkout(self: &Arc<Self>) -> Result<Lease, LeaseError> {
        let mut state = self.state();
        let wait = state.checkout_wait;
        let deadline = Instant::now() + wait;
        loop {
            if let Some((worker, returned)) = state.idle.pop() {
                let wait = state.reset_wait;
                drop(state);
                if returned.elapsed() < TRUSTED_IDLE || worker.serves(wait) {
                    return Ok(Lease {
                        pool: Arc::clone(self),
                        worker: Some(worker),
                    });
                }
                drop(worker);
                self.forget();
                state = self.state();
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(LeaseError::Exhausted(wait));
            }
            if state.open < self.max_connections.get() {
                state.open += 1;
                let stall = state.stall_next_connect.take();
                drop(state);
                return match Worker::connect(self.target.clone(), remaining, stall) {
                    Ok(worker) => Ok(Lease {
                        pool: Arc::clone(self),
                        worker: Some(worker),
                    }),
                    Err(error) => {
                        self.forget();
                        Err(LeaseError::Connect(error))
                    }
                };
            }
            state = self
                .freed
                .wait_timeout(state, remaining)
                .expect("the pool mutex is never poisoned: no panic runs while it is held")
                .0;
        }
    }

    /// A connection that existed no longer does; a waiter may open its replacement.
    fn forget(&self) {
        self.state().open -= 1;
        self.freed.notify_one();
    }

    fn release(&self, worker: Worker) {
        let (wait, stall) = {
            let mut state = self.state();
            (state.reset_wait, state.stall_next_reset.take())
        };
        if worker.reset(wait, stall) {
            self.state().idle.push((worker, Instant::now()));
            self.freed.notify_one();
        } else {
            // A worker that did not answer is abandoned with its thread; the server ends
            // that connection's transaction and locks when the connection itself ends.
            self.forget();
        }
    }
}

/// One pooled connection, held by a leased store. It goes back to the pool when the store
/// drops.
struct Lease {
    pool: Arc<Pool>,
    worker: Option<Worker>,
}

impl Lease {
    fn worker(&self) -> &Worker {
        self.worker.as_ref().expect("a lease holds its worker until it drops")
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.pool.release(worker);
        }
    }
}

pub(crate) struct PostgresStore {
    pool: Arc<Pool>,
    lease: Option<LeasedPostgres>,
    /// Shared with every view and lease of this store.
    logs: Arc<LogCache>,
    /// Shared with every view and lease of this store.
    held_roots: Arc<HeldRoots>,
    pub(crate) cipher: StorageCipher,
}

/// The roots this process's unleased steps hold. A step waits here for its root before it
/// checks a connection out, so steps queued behind one family's row lock hold no connection
/// and the rest of the pool keeps serving other families.
#[derive(Default)]
struct HeldRoots {
    held: Mutex<std::collections::HashSet<String>>,
    freed: Condvar,
}

/// One root held in [`HeldRoots`] until it drops.
struct HeldRoot {
    roots: Arc<HeldRoots>,
    root: String,
}

impl HeldRoots {
    fn held(&self) -> std::sync::MutexGuard<'_, std::collections::HashSet<String>> {
        self.held
            .lock()
            .expect("the held-roots mutex is never poisoned: no panic runs while it is held")
    }

    fn hold(self: &Arc<Self>, root: &str, wait: Duration) -> Result<HeldRoot, PostgresError> {
        let deadline = Instant::now() + wait;
        let mut held = self.held();
        while held.contains(root) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(PostgresError(format!(
                    "another step of this process held the root for {wait:?}"
                )));
            }
            held = self
                .freed
                .wait_timeout(held, remaining)
                .expect("the held-roots mutex is never poisoned: no panic runs while it is held")
                .0;
        }
        held.insert(root.to_owned());
        Ok(HeldRoot {
            roots: Arc::clone(self),
            root: root.to_owned(),
        })
    }
}

impl Drop for HeldRoot {
    fn drop(&mut self) {
        self.roots.held().remove(&self.root);
        self.roots.freed.notify_all();
    }
}

/// Target payload byte budget per chunk when streaming event batches from PostgreSQL.
/// A single batch larger than this budget is fetched alone.
const STREAM_CHUNK_BYTES: usize = 16 * 1024 * 1024;

/// The logs this process read last, so a later read of the same root decodes only the batches
/// accepted since. Batches are append-only, so a cached log stays a true prefix; a read still
/// fetches the cached log's last batch again, opens it with the caller's cipher, and drops the
/// entry when its digest differs, which catches a log that was removed or rewritten behind the
/// cache.
///
/// Every view of one store shares the cache, whatever its cipher. Each log is kept for the
/// [`ReaderId`] that decrypted it, and only a view of that reader reads it back: a view with a
/// different key or scope, or without a key, decodes the stored batches itself.
struct LogCache {
    budget: usize,
    checkpoint_interval: std::sync::atomic::AtomicU64,
    checkpoints_table_ready: std::sync::atomic::AtomicBool,
    entries: Mutex<CachedLogs>,
}

const MAX_TRACKED_CHECKPOINT_ROOTS: usize = 4096;

#[derive(Default)]
struct CachedLogs {
    logs: std::collections::HashMap<(ReaderId, String), CachedLog>,
    /// `(reader, root)` entries in the order they were last used, oldest first.
    order: std::collections::VecDeque<(ReaderId, String)>,
    bytes: usize,
    /// Last checkpoint basis attempted per `(reader, root)`, retained even when `logs` has zero
    /// byte budget or a family exceeds `budget / 2` so missing-table or failed writes wait another
    /// checkpoint interval instead of re-encoding on every event.
    attempted_checkpoints: std::collections::HashMap<(ReaderId, String), u64>,
    attempted_order: std::collections::VecDeque<(ReaderId, String)>,
}

#[derive(Debug, Clone)]
pub(super) struct ReadTip {
    store: std::sync::Weak<LogCache>,
    digest: [u8; 32],
}

#[derive(Clone)]
struct CachedLog {
    log: Log,
    bytes: usize,
    /// SHA-256 of the plaintext of the log's last batch, avoiding retention of a multi-MiB tip.
    last_batch_digest: [u8; 32],
}

fn batch_digest(plaintext: &[u8]) -> [u8; 32] {
    Sha256::digest(plaintext).into()
}

/// Pack consecutive `(seq, byte_len)` rows into inclusive `seq` ranges whose total encoded byte
/// length stays within `max_bytes` (taking at least one row when a single row exceeds it).
fn plan_chunks(rows: &[(u64, usize)], max_bytes: usize) -> Vec<(u64, u64)> {
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        let start = rows[index].0;
        let mut end = start;
        let mut bytes = rows[index].1;
        index += 1;
        while index < rows.len() && bytes.saturating_add(rows[index].1) <= max_bytes {
            end = rows[index].0;
            bytes = bytes.saturating_add(rows[index].1);
            index += 1;
        }
        chunks.push((start, end));
    }
    chunks
}

impl LogCache {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            checkpoint_interval: std::sync::atomic::AtomicU64::new(crate::checkpoint::DEFAULT_CHECKPOINT_INTERVAL),
            checkpoints_table_ready: std::sync::atomic::AtomicBool::new(false),
            entries: Mutex::default(),
        }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, CachedLogs> {
        self.entries
            .lock()
            .expect("the log cache mutex is never poisoned: no panic runs while it is held")
    }

    /// `root`'s cached log, when `reader` decrypted it.
    fn get(&self, reader: ReaderId, root: &str) -> Option<CachedLog> {
        let key = (reader, root.to_owned());
        self.entries().logs.get(&key).cloned()
    }

    fn forget(&self, reader: ReaderId, root: &str) {
        let key = (reader, root.to_owned());
        let mut entries = self.entries();
        if let Some(gone) = entries.logs.remove(&key) {
            entries.bytes -= gone.bytes;
            entries.order.retain(|cached| cached != &key);
        }
        if entries.attempted_checkpoints.remove(&key).is_some() {
            entries.attempted_order.retain(|tracked| tracked != &key);
        }
    }

    /// Keep `log`, keyed by `log.reader()`, unless the cache already holds a later read of its
    /// root by the same reader.
    fn keep(&self, log: &Log, last_batch_digest: [u8; 32]) {
        let key = (log.reader(), log.root().as_str().to_owned());
        let byte_size = log.retained_bytes();
        let mut entries = self.entries();
        if byte_size > self.budget / 2 {
            return;
        }
        if entries
            .logs
            .get(&key)
            .is_some_and(|cached| cached.log.basis() >= log.basis())
        {
            // A read the cache already answered still counts as a use.
            entries.order.retain(|cached| cached != &key);
            entries.order.push_back(key);
            return;
        }
        if let Some(older) = entries.logs.remove(&key) {
            entries.bytes -= older.bytes;
            entries.order.retain(|cached| cached != &key);
        }
        while byte_size > self.budget.saturating_sub(entries.bytes) {
            let Some(oldest) = entries.order.pop_front() else {
                break;
            };
            let gone = entries.logs.remove(&oldest);
            debug_assert!(gone.is_some(), "every key in the order has a cached log");
            if let Some(gone) = gone {
                entries.bytes -= gone.bytes;
            }
        }
        let cached_log = log.clone();
        entries.order.push_back(key.clone());
        entries.bytes += byte_size;
        entries.logs.insert(
            key,
            CachedLog {
                log: cached_log,
                bytes: byte_size,
                last_batch_digest,
            },
        );
    }

    fn attempted_checkpoint_basis(&self, reader: ReaderId, root: &str) -> u64 {
        let key = (reader, root.to_owned());
        self.entries().attempted_checkpoints.get(&key).copied().unwrap_or(0)
    }

    fn note_checkpoint(&self, reader: ReaderId, root: &str, basis: u64) {
        let key = (reader, root.to_owned());
        let mut entries = self.entries();
        if let Some(entry) = entries.logs.get_mut(&key)
            && entry.log.checkpoint_basis < basis
        {
            entry.log.checkpoint_basis = basis;
        }
        if let Some(existing) = entries.attempted_checkpoints.get_mut(&key) {
            if *existing < basis {
                *existing = basis;
            }
            return;
        }
        while entries.attempted_checkpoints.len() >= MAX_TRACKED_CHECKPOINT_ROOTS {
            let Some(oldest) = entries.attempted_order.pop_front() else {
                break;
            };
            entries.attempted_checkpoints.remove(&oldest);
        }
        entries.attempted_order.push_back(key.clone());
        entries.attempted_checkpoints.insert(key, basis);
    }
}

/// One read-decide-append step on one root's log: a transaction on one connection that holds
/// the root's row lock from the read to the append, so writers of a family take turns instead
/// of losing a compare-and-swap to each other. The lock and the connection are held for this
/// step only; dropping the step without an append rolls the transaction back.
pub(crate) struct PostgresStep<'a> {
    store: &'a PostgresStore,
    /// The connection checked out for this step when the store is not leased.
    own: Option<Lease>,
    root: TrajectoryId,
    open: bool,
    /// Declared after `own`, so the connection is back in the pool before the next waiter for
    /// this root wakes.
    _held: Option<HeldRoot>,
}

/// The connection a leased store runs on, for the host's own SQL. Only a leased store hands
/// one out ([`LogStore::postgres`]).
pub struct LeasedPostgres {
    lease: Lease,
}

impl LeasedPostgres {
    /// Host integration SQL (its own tables and transactions) runs on the leased connection, the
    /// one the event log and receipts use. A transaction it leaves open is rolled back when the
    /// connection returns to the pool. Never expose this capability to clients.
    pub fn with_client<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Client) -> Result<T, PostgresError> + Send + 'static,
    ) -> Result<T, PostgresError> {
        self.lease.worker().run(move |state| {
            state.host_sql = true;
            operation(&mut state.client)
        })
    }
}

impl PostgresStore {
    pub(super) fn log_cache_bytes(&self) -> usize {
        self.logs.budget
    }

    pub(super) fn set_checkpoint_interval(&self, interval: std::num::NonZeroU64) {
        self.logs
            .checkpoint_interval
            .store(interval.get(), std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn checkpoint_interval(&self) -> u64 {
        self.logs.checkpoint_interval.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn should_checkpoint(&self, based_on: &Log, target_basis: u64) -> bool {
        let interval = self.checkpoint_interval();
        let last_basis = based_on.checkpoint_basis().max(
            self.logs
                .attempted_checkpoint_basis(self.cipher.reader(), based_on.root().as_str()),
        );
        target_basis > 0 && target_basis.saturating_sub(last_basis) >= interval
    }

    pub(super) fn checkpoints_ready_for_write(&self, based_on: &Log, target_basis: u64) -> bool {
        if self
            .logs
            .checkpoints_table_ready
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return true;
        }
        let reader = self.cipher.reader();
        let root_id = based_on.root().as_str();
        match self.query(|client| {
            Ok(client
                .query_one("SELECT to_regclass('openappa_view_checkpoints') IS NOT NULL", &[])?
                .get::<_, bool>(0))
        }) {
            Ok(true) => {
                self.logs
                    .checkpoints_table_ready
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            Ok(false) => {
                self.logs.note_checkpoint(reader, root_id, target_basis);
                false
            }
            Err(error) => {
                tracing::warn!(root = %root_id, basis = target_basis, %error, "failed to probe view checkpoints table");
                self.logs.note_checkpoint(reader, root_id, target_basis);
                false
            }
        }
    }

    pub(super) fn advance_log_for_checkpoint(&self, based_on: &Log, batch_plaintext: &[u8]) -> Option<Log> {
        let target_basis = based_on.basis() + 1;
        if !self.checkpoints_ready_for_write(based_on, target_basis) {
            return None;
        }
        let mut next = based_on.clone();
        push_batch(&mut next, batch_plaintext).ok()?;
        next.reader = self.cipher.reader();
        next.postgres_tip = Some(ReadTip {
            store: Arc::downgrade(&self.logs),
            digest: batch_digest(batch_plaintext),
        });
        Some(next)
    }

    pub(super) fn open(url: String, max_connections: NonZeroUsize, cache_bytes: usize) -> Result<Self, PostgresError> {
        let pool = Arc::new(Pool {
            target: Target::from_url(&url)?,
            max_connections,
            state: Mutex::new(PoolState {
                idle: Vec::new(),
                open: 0,
                checkout_wait: Duration::from_secs(30),
                reset_wait: Duration::from_secs(5),
                stall_next_reset: None,
                stall_next_connect: None,
            }),
            freed: Condvar::new(),
        });
        // The first connection opens now, so a missing host migration refuses startup.
        drop(pool.checkout()?);
        Ok(Self {
            pool,
            lease: None,
            logs: Arc::new(LogCache::new(cache_bytes)),
            held_roots: Arc::default(),
            cipher: StorageCipher::Plain,
        })
    }

    /// A view of this store whose reads and writes use `cipher`. It shares the store's pool and
    /// decoded-log cache; the cache answers it only with logs its own reader decrypted.
    pub(crate) fn encrypted_view(&self, cipher: StorageCipher) -> Self {
        Self {
            pool: Arc::clone(&self.pool),
            lease: None,
            logs: Arc::clone(&self.logs),
            held_roots: Arc::clone(&self.held_roots),
            cipher,
        }
    }

    /// A store pinned to one pooled connection; an unleased store takes a connection per
    /// operation.
    ///
    /// A full pool blocks the calling thread until a connection returns, and refuses with
    /// [`LeaseError::Exhausted`] after the checkout wait. A host that must not block admits
    /// no more concurrent work than `max_connections` before it asks for a lease.
    pub(crate) fn lease(&self) -> Result<PostgresStore, LeaseError> {
        Ok(PostgresStore {
            pool: Arc::clone(&self.pool),
            lease: Some(LeasedPostgres {
                lease: self.pool.checkout()?,
            }),
            logs: Arc::clone(&self.logs),
            held_roots: Arc::clone(&self.held_roots),
            cipher: self.cipher.clone(),
        })
    }

    pub(crate) fn leased(&self) -> Option<&LeasedPostgres> {
        self.lease.as_ref()
    }

    fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut ConnectionState) -> Result<T, PostgresError> + Send + 'static,
    ) -> Result<T, PostgresError> {
        match &self.lease {
            Some(leased) => leased.lease.worker().run(operation),
            None => self.pool.checkout()?.worker().run(operation),
        }
    }

    /// The library's own statements, which take no session-level lock.
    fn query<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Client) -> Result<T, PostgresError> + Send + 'static,
    ) -> Result<T, PostgresError> {
        self.run(move |state| operation(&mut state.client))
    }

    /// Run `operation` in one transaction, committed when it succeeds and rolled back when it
    /// fails. Writers that must not interleave lock a row they share inside it.
    fn transaction<T, E>(&self, operation: impl FnOnce(&mut Client) -> Result<T, E> + Send + 'static) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<PostgresError> + Send + 'static,
    {
        self.query(move |client| {
            client.batch_execute(BEGIN)?;
            let result = operation(client);
            match result {
                Ok(_) => client.batch_execute("COMMIT")?,
                // The operation's own error is the one to report. A connection that cannot
                // roll back is dropped by the pool's reset, and the server ends the
                // transaction with it.
                Err(_) => {
                    let _ = client.batch_execute("ROLLBACK");
                }
            }
            Ok(result)
        })?
    }

    /// How long a checkout waits for a free connection, and how long a returned connection
    /// has to answer its reset.
    #[cfg(all(test, feature = "fault-injection"))]
    pub(crate) fn set_waits(&self, checkout: Duration, reset: Duration) {
        let mut state = self.pool.state();
        state.checkout_wait = checkout;
        state.reset_wait = reset;
    }

    /// Arm the fail point: the next returned connection takes `stall` to answer its reset.
    #[cfg(all(test, feature = "fault-injection"))]
    pub(crate) fn stall_next_reset(&self, stall: Duration) {
        self.pool.state().stall_next_reset = Some(stall);
    }

    /// Arm the fail point: the next connection the pool opens takes `stall` before connecting.
    #[cfg(all(test, feature = "fault-injection"))]
    pub(crate) fn stall_next_connect(&self, stall: Duration) {
        self.pool.state().stall_next_connect = Some(stall);
    }

    /// Claims an operation receipt under `lease` before starting work. The primary key admits
    /// one pending row; a claim that finds one already there locks it and resolves it by its
    /// status and lease.
    pub(crate) fn claim_operation(
        &self,
        request: OperationRequest,
        lease: ReceiptLease,
    ) -> Result<OperationClaim, ReceiptError> {
        let input = serde_json::to_value(StoredOperationInput::from_request(&request))
            .map_err(|error| ReceiptError::storage(error.to_string()))?;
        let cipher = self.cipher.clone();
        let input = cipher.seal_json(&operation_field(&request.key, "input"), &input)?;
        self.transaction(move |client| {
            let key = &request.key;
            check_root_cipher(client, request.root.as_str(), &cipher)?;
            for _ in 0..CLAIM_ATTEMPTS {
                let inserted = client.execute(
                    "INSERT INTO openappa_operations \
                         (organization_id, caller_id, session_id, operation_id, root, input, status, lease_owner, lease_expires_at) \
                     VALUES ($1,$2,$3,$4,$5,$6,'pending',$7, now() + $8::bigint * interval '1 microsecond') \
                     ON CONFLICT DO NOTHING",
                    &[
                        &key.session.organization_id,
                        &key.binding.caller_id(),
                        &key.session.session_id,
                        &key.operation_id,
                        &request.root.as_str(),
                        &input,
                        &lease.owner().as_str(),
                        &lease.ttl_micros(),
                    ],
                )?;
                if inserted == 1 {
                    return Ok(OperationClaim::Claimed);
                }
                // Gone again when the host deleted it after the insert met it.
                let Some(stored) = read_operation(client, key, &cipher)? else {
                    continue;
                };
                let claim = resolve_operation_claim(stored, &request, lease.owner())?;
                if claim.holds() {
                    client.execute(
                        "UPDATE openappa_operations \
                         SET lease_owner=$4, lease_expires_at = now() + $5::bigint * interval '1 microsecond' \
                         WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3",
                        &[
                            &key.session.organization_id,
                            &key.session.session_id,
                            &key.operation_id,
                            &lease.owner().as_str(),
                            &lease.ttl_micros(),
                        ],
                    )?;
                }
                return Ok(claim);
            }
            Err(ReceiptError::storage("the operation receipt changed under every claim attempt"))
        })
    }

    /// Completes a claimed operation receipt with its final decision, only while `owner` holds
    /// its lease.
    pub(crate) fn complete_operation(
        &self,
        key: OperationKey,
        decision: Value,
        owner: LeaseOwner,
    ) -> Result<(), ReceiptError> {
        let cipher = self.cipher.clone();
        self.transaction(move |client| {
            let existing = read_operation(client, &key, &cipher)?;
            if let Completion::Write = resolve_operation_completion(existing, &key, &decision, &owner)? {
                let decision = cipher.seal_json(&operation_field(&key, "decision"), &decision)?;
                client.execute(
                    "UPDATE openappa_operations SET status='complete', decision=$4 \
                     WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3",
                    &[
                        &key.session.organization_id,
                        &key.session.session_id,
                        &key.operation_id,
                        &decision,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Claims a durable processed-result receipt under `lease`, as [`Self::claim_operation`]
    /// claims an operation.
    pub(crate) fn claim_processed_result(
        &self,
        request: ProcessedResultRequest,
        lease: ReceiptLease,
    ) -> Result<ProcessedResultClaim, ReceiptError> {
        let cipher = self.cipher.clone();
        self.transaction(move |client| {
            let key = &request.key;
            check_root_cipher(client, request.root.as_str(), &cipher)?;
            for _ in 0..CLAIM_ATTEMPTS {
                let inserted = client.execute(
                    "INSERT INTO openappa_processed_results \
                         (organization_id, caller_id, session_id, tool_call_id, root, status, lease_owner, lease_expires_at) \
                     VALUES ($1,$2,$3,$4,$5,'pending',$6, now() + $7::bigint * interval '1 microsecond') \
                     ON CONFLICT DO NOTHING",
                    &[
                        &key.session.organization_id,
                        &key.caller_id,
                        &key.session.session_id,
                        &key.tool_call_id,
                        &request.root.as_str(),
                        &lease.owner().as_str(),
                        &lease.ttl_micros(),
                    ],
                )?;
                if inserted == 1 {
                    return Ok(ProcessedResultClaim::Claimed);
                }
                let Some(stored) = read_result(client, key, &cipher)? else {
                    continue;
                };
                let claim = resolve_result_claim(stored, &request, lease.owner())?;
                if claim.holds() {
                    client.execute(
                        "UPDATE openappa_processed_results \
                         SET lease_owner=$4, lease_expires_at = now() + $5::bigint * interval '1 microsecond' \
                         WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3",
                        &[
                            &key.session.organization_id,
                            &key.session.session_id,
                            &key.tool_call_id,
                            &lease.owner().as_str(),
                            &lease.ttl_micros(),
                        ],
                    )?;
                }
                return Ok(claim);
            }
            Err(ReceiptError::storage("the processed result receipt changed under every claim attempt"))
        })
    }

    /// Completes a processed-result receipt with its approved output and decision, only while
    /// `owner` holds its lease. The completion time is the database clock's.
    pub(crate) fn complete_processed_result(
        &self,
        key: ProcessedResultKey,
        approved_output: String,
        decision: Value,
        owner: LeaseOwner,
    ) -> Result<(), ReceiptError> {
        let cipher = self.cipher.clone();
        self.transaction(move |client| {
            let existing = read_result(client, &key, &cipher)?;
            if let Completion::Write = resolve_result_completion(existing, &key, &approved_output, &decision, &owner)? {
                let approved_output = cipher.seal_text(&result_field(&key, "approved_output"), &approved_output)?;
                let decision = cipher.seal_json(&result_field(&key, "decision"), &decision)?;
                client.execute(
                    "UPDATE openappa_processed_results \
                     SET status='complete', approved_output=$4, decision=$5, completed_at=clock_timestamp() \
                     WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3",
                    &[
                        &key.session.organization_id,
                        &key.session.session_id,
                        &key.tool_call_id,
                        &approved_output,
                        &decision,
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Extends `lease` on each listed receipt still pending under its owner, in one transaction
    /// that locks the rows in key order.
    pub(crate) fn renew_receipts(
        &self,
        lease: ReceiptLease,
        operations: Vec<OperationKey>,
        results: Vec<ProcessedResultKey>,
    ) -> Result<Renewal, ReceiptError> {
        self.transaction(move |client| {
            let mut renewal = Renewal::Kept;
            for key in operations_in_key_order(operations) {
                let (organization, session, id) =
                    (&key.session.organization_id, &key.session.session_id, &key.operation_id);
                let renewed = client.execute(
                    "UPDATE openappa_operations SET lease_expires_at = now() + $5::bigint * interval '1 microsecond' \
                     WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3 \
                       AND status='pending' AND lease_owner=$4",
                    &[organization, session, id, &lease.owner().as_str(), &lease.ttl_micros()],
                )?;
                if renewed == 0
                    && client
                        .query_opt(
                            "SELECT 1 FROM openappa_operations \
                             WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3 AND status='complete' \
                               AND lease_owner=$4",
                            &[organization, session, id, &lease.owner().as_str()],
                        )?
                        .is_none()
                {
                    renewal = Renewal::Lost;
                }
            }
            for key in results_in_key_order(results) {
                let (organization, session, id) =
                    (&key.session.organization_id, &key.session.session_id, &key.tool_call_id);
                let renewed = client.execute(
                    "UPDATE openappa_processed_results SET lease_expires_at = now() + $5::bigint * interval '1 microsecond' \
                     WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3 \
                       AND status='pending' AND lease_owner=$4",
                    &[organization, session, id, &lease.owner().as_str(), &lease.ttl_micros()],
                )?;
                if renewed == 0
                    && client
                        .query_opt(
                            "SELECT 1 FROM openappa_processed_results \
                             WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3 AND status='complete' \
                               AND lease_owner=$4",
                            &[organization, session, id, &lease.owner().as_str()],
                        )?
                        .is_none()
                {
                    renewal = Renewal::Lost;
                }
            }
            Ok(renewal)
        })
    }

    /// Ends `owner`'s lease on each listed receipt still pending under it, by the database
    /// clock, in one transaction that locks the rows in key order.
    pub(crate) fn release_receipts(
        &self,
        owner: LeaseOwner,
        operations: Vec<OperationKey>,
        results: Vec<ProcessedResultKey>,
    ) -> Result<(), ReceiptError> {
        self.transaction(move |client| {
            for key in operations_in_key_order(operations) {
                client.execute(
                    "UPDATE openappa_operations SET lease_expires_at = now() \
                     WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3 \
                       AND status='pending' AND lease_owner=$4",
                    &[
                        &key.session.organization_id,
                        &key.session.session_id,
                        &key.operation_id,
                        &owner.as_str(),
                    ],
                )?;
            }
            for key in results_in_key_order(results) {
                client.execute(
                    "UPDATE openappa_processed_results SET lease_expires_at = now() \
                     WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3 \
                       AND status='pending' AND lease_owner=$4",
                    &[
                        &key.session.organization_id,
                        &key.session.session_id,
                        &key.tool_call_id,
                        &owner.as_str(),
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Checks whether pending receipts exist for a root trajectory.
    pub(crate) fn has_pending_receipts(&self, root: &TrajectoryId) -> Result<bool, PostgresError> {
        let root = root.as_str().to_owned();
        self.query(move |client| {
            Ok(client
                .query_opt(
                    "SELECT 1 FROM openappa_operations WHERE root=$1 AND status='pending' \
                     UNION ALL \
                     SELECT 1 FROM openappa_processed_results WHERE root=$1 AND status='pending' \
                     LIMIT 1",
                    &[&root],
                )?
                .is_some())
        })
    }

    pub(crate) fn hold_peer_message(
        &self,
        receiver: &TrajectoryId,
        digest: PeerDigest,
        body: &str,
        held: &NewHeld,
        now: SystemTime,
        quota: usize,
    ) -> Result<(), HeldError> {
        if self.cipher.is_encrypted() {
            return Err(HeldError::Storage(
                "peer sharing is unavailable for an encrypted storage view".into(),
            ));
        }
        let receiver = receiver.as_str().to_owned();
        let (id, digest, label, body) = (
            held.id.as_str().to_owned(),
            digest.to_string(),
            held.label.clone(),
            body.to_owned(),
        );
        let (expires_at, now, quota) = (held.expires_at, millis(now), quota_limit(quota));
        self.transaction(move |client| {
            lock_inbox(client, &receiver)?;
            client.execute(
                "INSERT INTO openappa_held_peer_messages (id, receiver, digest, label, body, expires_at, notified) \
                 VALUES ($1, $2, $3, $4, $5, $6, false)",
                &[&id, &receiver, &digest, &label, &body, &expires_at],
            )?;
            // Every receiver's expired rows go, so a session that ended unread leaves none.
            client.execute(
                "DELETE FROM openappa_held_peer_messages WHERE expires_at <= $1",
                &[&now],
            )?;
            client.execute(
                "DELETE FROM openappa_held_peer_messages WHERE receiver = $1 AND seq NOT IN ( \
                     SELECT seq FROM openappa_held_peer_messages WHERE receiver = $1 ORDER BY seq DESC LIMIT $2)",
                &[&receiver, &quota],
            )?;
            Ok(())
        })
    }

    pub(crate) fn peer_notices(&self, receiver: &TrajectoryId, now: SystemTime) -> Result<Vec<HeldNotice>, HeldError> {
        let receiver = receiver.as_str().to_owned();
        let now = millis(now);
        // Asked on every acknowledged hook: a receiver with nothing new takes no lock.
        let (probe_receiver, probe_now) = (receiver.clone(), now);
        let pending: bool = self
            .query(move |client| {
                Ok(client.query_one(
                    "SELECT EXISTS (SELECT 1 FROM openappa_held_peer_messages \
                     WHERE receiver = $1 AND NOT notified AND expires_at > $2)",
                    &[&probe_receiver, &probe_now],
                )?)
            })?
            .get(0);
        if !pending {
            return Ok(Vec::new());
        }
        self.transaction(move |client| {
            lock_inbox(client, &receiver)?;
            client
                .query(
                    "UPDATE openappa_held_peer_messages SET notified = true \
                     WHERE receiver = $1 AND NOT notified AND expires_at > $2 \
                     RETURNING seq, id, digest, label, expires_at",
                    &[&receiver, &now],
                )?
                .into_iter()
                .map(|row| (row.get::<_, i64>(0), held_row(&row, 1)))
                .collect::<std::collections::BTreeMap<_, _>>()
                .into_values()
                .map(StoredNotice::decode)
                .collect()
        })
    }

    pub(crate) fn peek_peer_message(
        &self,
        receiver: &TrajectoryId,
        id: &HeldPeerId,
        now: SystemTime,
    ) -> Result<Option<HeldNotice>, HeldError> {
        let (receiver, id, now) = (receiver.as_str().to_owned(), id.as_str().to_owned(), millis(now));
        self.query(move |client| {
            Ok(client.query_opt(
                "SELECT id, digest, label, expires_at FROM openappa_held_peer_messages \
                 WHERE receiver = $1 AND id = $2 AND expires_at > $3",
                &[&receiver, &id, &now],
            )?)
        })?
        .map(|row| held_row(&row, 0).decode())
        .transpose()
    }

    pub(crate) fn take_peer_message(
        &self,
        receiver: &TrajectoryId,
        id: &HeldPeerId,
        now: SystemTime,
    ) -> Result<Option<HeldPeerMessage>, HeldError> {
        let (receiver, id, now) = (receiver.as_str().to_owned(), id.as_str().to_owned(), millis(now));
        self.transaction(move |client| {
            lock_inbox(client, &receiver)?;
            client
                .query_opt(
                    "DELETE FROM openappa_held_peer_messages WHERE receiver = $1 AND id = $2 \
                     RETURNING id, digest, label, expires_at, body",
                    &[&receiver, &id],
                )?
                .map(|row| (held_row(&row, 0), row.get::<_, String>(4)))
                .filter(|(stored, _)| stored.expires_at > now)
                .map(|(stored, body)| {
                    Ok(HeldPeerMessage {
                        notice: stored.decode()?,
                        body,
                    })
                })
                .transpose()
        })
    }

    pub(crate) fn claim_embedded_peer(&self, fresh: &NewEmbedded) -> Result<EmbeddedClaim, EmbeddedError> {
        if self.cipher.is_encrypted() {
            return Err(EmbeddedError::Storage(
                "peer sharing is unavailable for an encrypted storage view".into(),
            ));
        }
        let fresh = fresh.clone();
        self.transaction(move |client| {
            lock_root(client, &fresh.root)?;
            claim_embedded_pg(client, &fresh)
        })
    }

    pub(crate) fn load_embedded_peer(&self, root: &str, id: &str) -> Result<Option<EmbeddedRow>, EmbeddedError> {
        let (root, id) = (root.to_owned(), id.to_owned());
        let stored = self
            .query(move |client| {
                Ok(client
                    .query_opt(&embedded_select("root = $1 AND id = $2"), &[&root, &id])?
                    .map(|row| embedded_pg_row(&row)))
            })
            .map_err(EmbeddedError::from)?;
        stored.map(StoredEmbedded::decode).transpose()
    }

    /// The row a peer read may replay its receipt from; an encrypted view shares no peer data.
    pub(crate) fn load_shared_embedded_peer(&self, root: &str, id: &str) -> Result<Option<EmbeddedRow>, EmbeddedError> {
        if self.cipher.is_encrypted() {
            return Err(EmbeddedError::Storage(
                "peer sharing is unavailable for an encrypted storage view".into(),
            ));
        }
        self.load_embedded_peer(root, id)
    }

    pub(crate) fn expire_embedded_inbox(&self, root: &str, now: i64) -> Result<(), EmbeddedError> {
        let root = root.to_owned();
        self.query(move |client| {
            client.execute(
                "UPDATE openappa_embedded_peer_messages SET body = NULL
                 WHERE root = $1 AND status IN ('held', 'direct') AND expires_at <= $2",
                &[&root, &now],
            )?;
            Ok(())
        })
        .map_err(EmbeddedError::from)
    }

    pub(crate) fn list_embedded_peer(
        &self,
        root: &str,
        recipient: &str,
        now: i64,
    ) -> Result<Vec<EmbeddedRow>, EmbeddedError> {
        let (root, recipient) = (root.to_owned(), recipient.to_owned());
        let stored = self
            .query(move |client| {
                client.execute(
                    "UPDATE openappa_embedded_peer_messages SET body = NULL
                     WHERE root = $1 AND recipient = $2 AND status IN ('held', 'direct') AND expires_at <= $3",
                    &[&root, &recipient, &now],
                )?;
                Ok(client
                    .query(
                        "SELECT id, sender, recipient, pending_spawn, dispatch, digest, label, body, status, read_call_id, decision, expires_at, read_arguments
                         FROM openappa_embedded_peer_messages
                         WHERE root = $1 AND recipient = $2 AND status = 'held' AND body IS NOT NULL AND expires_at > $3
                         ORDER BY seq ASC",
                        &[&root, &recipient, &now],
                    )?
                    .into_iter()
                    .map(|row| embedded_pg_row(&row))
                    .collect::<Vec<_>>())
            })
            .map_err(EmbeddedError::from)?;
        stored.into_iter().map(StoredEmbedded::decode).collect()
    }

    pub(crate) fn take_embedded_direct(
        &self,
        root: &str,
        id: &str,
        recipient: &str,
    ) -> Result<DirectTake, EmbeddedError> {
        let (root, id, recipient) = (root.to_owned(), id.to_owned(), recipient.to_owned());
        self.transaction(move |client| {
            lock_root(client, &root)?;
            let Some(row) = load_embedded_pg(client, &root, &id)? else {
                return Ok(DirectTake::Missing);
            };
            if row.recipient != recipient {
                return Ok(DirectTake::Missing);
            }
            match row.status {
                EmbeddedStatus::Direct => Ok(DirectTake::Already(row)),
                EmbeddedStatus::Read => Ok(DirectTake::Busy),
                EmbeddedStatus::Held => {
                    client.execute(
                        "UPDATE openappa_embedded_peer_messages SET status = 'direct'
                         WHERE root = $1 AND id = $2 AND status = 'held'",
                        &[&root, &id],
                    )?;
                    Ok(DirectTake::Taken(row))
                }
            }
        })
    }

    pub(crate) fn claim_embedded_read(
        &self,
        root: &str,
        id: &str,
        recipient: &str,
        call_id: &str,
        arguments: &str,
    ) -> Result<ReadTake, EmbeddedError> {
        if self.cipher.is_encrypted() {
            return Err(EmbeddedError::Storage(
                "peer sharing is unavailable for an encrypted storage view".into(),
            ));
        }
        let (root, id, recipient, call_id, arguments) = (
            root.to_owned(),
            id.to_owned(),
            recipient.to_owned(),
            call_id.to_owned(),
            arguments.to_owned(),
        );
        self.transaction(move |client| {
            lock_root(client, &root)?;
            let Some(row) = load_embedded_pg(client, &root, &id)? else {
                return Ok(ReadTake::Missing);
            };
            if row.recipient != recipient {
                return Ok(ReadTake::Missing);
            }
            if let Some(taken) = classify_read(&row, &call_id, &arguments) {
                return Ok(taken);
            }
            match row.status {
                EmbeddedStatus::Held => claim_held_read_pg(client, &root, &id, &recipient, &call_id, &arguments),
                EmbeddedStatus::Read => resume_embedded_read_pg(client, &root, &id, &row),
                EmbeddedStatus::Direct => Ok(ReadTake::Busy),
            }
        })
    }

    pub(crate) fn finish_embedded_read(
        &self,
        root: &str,
        id: &str,
        call_id: &str,
        generation: i64,
        decision: &str,
    ) -> Result<bool, EmbeddedError> {
        if self.cipher.is_encrypted() {
            return Err(EmbeddedError::Storage(
                "peer sharing is unavailable for an encrypted storage view".into(),
            ));
        }
        let (root, id, call_id) = (root.to_owned(), id.to_owned(), call_id.to_owned());
        let decision = serde_json::from_str::<serde_json::Value>(decision)
            .map_err(|error| EmbeddedError::Storage(format!("invalid read receipt JSON: {error}")))?;
        self.transaction(move |client| {
            lock_root(client, &root)?;
            let changed = client.execute(
                "UPDATE openappa_embedded_peer_messages SET decision = $4
                 WHERE root = $1 AND id = $2 AND read_call_id = $3 AND status = 'read'
                   AND decision->>'kind' IN ('opening', 'bound')
                   AND (decision->>'generation')::bigint = $5",
                &[&root, &id, &call_id, &decision, &generation],
            )?;
            Ok(changed == 1)
        })
    }

    pub(crate) fn release_embedded_read(
        &self,
        root: &str,
        id: &str,
        call_id: &str,
        generation: i64,
    ) -> Result<bool, EmbeddedError> {
        let (root, id, call_id) = (root.to_owned(), id.to_owned(), call_id.to_owned());
        self.transaction(move |client| {
            lock_root(client, &root)?;
            let changed = client.execute(
                "UPDATE openappa_embedded_peer_messages
                 SET status = 'held', read_call_id = NULL, read_arguments = NULL, decision = NULL
                 WHERE root = $1 AND id = $2 AND read_call_id = $3 AND status = 'read'
                   AND decision->>'kind' = 'opening' AND (decision->>'generation')::bigint = $4",
                &[&root, &id, &call_id, &generation],
            )?;
            Ok(changed == 1)
        })
    }

    pub(super) fn has_root(&self, root: &TrajectoryId) -> Result<bool, PostgresError> {
        let root = root.as_str().to_owned();
        self.query(move |client| {
            Ok(client
                .query_opt("SELECT 1 FROM openappa_events WHERE root = $1 LIMIT 1", &[&root])?
                .is_some())
        })
    }

    pub(super) fn create(
        &self,
        root: &TrajectoryId,
        key: &PolicyFileKey,
        policy: &[u8],
        batch: crate::Batch<'_>,
    ) -> Result<TrajectoryId, CreateError> {
        let id = root.as_str().to_owned();
        let bytes = self
            .cipher
            .seal_bytes(&event_field(&id, 0), &batch.bytes)
            .map_err(PostgresError::from)?;
        let fence = batch.fence.map(StoredFence::new);
        let host_key = batch.key;
        let hash = key.as_str().to_owned();
        let policy = policy.to_vec();
        let created = self.query(move |client| {
            let mut transaction = read_committed(client)?;
            transaction.execute(
                "INSERT INTO openappa_policy_files (hash, bytes) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                &[&hash, &policy],
            )?;
            transaction.execute("INSERT INTO openappa_roots (root) VALUES ($1) ON CONFLICT DO NOTHING", &[&id])?;
            if let Some(head) = fence.as_ref().map(|fence| fence.moved(&mut transaction)).transpose()?.flatten() {
                return Ok(Err(CreateError::PolicyMoved { head }));
            }
            // The (root, seq) key refuses a second opening; the root's row is what its writers lock.
            let inserted = transaction.execute(
                "INSERT INTO openappa_events (root, seq, payload) VALUES ($1, 0, $2) ON CONFLICT (root, seq) DO NOTHING",
                &[&id, &bytes],
            )?;
            if inserted == 0 {
                return Ok(Err(CreateError::AlreadyExists { root: id }));
            }
            if let Some(key) = &host_key {
                transaction.execute(
                    "INSERT INTO openappa_host_keys (key, root) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                    &[key, &id],
                )?;
            }
            transaction.commit()?;
            Ok(Ok(()))
        })?;
        created.map(|()| root.clone())
    }

    /// See [`LogStore::head`].
    pub(super) fn head(&self, deployment: &DeploymentName) -> Result<Option<PolicyHead>, ReadError> {
        let name = deployment.as_str().to_owned();
        let row = self.query(move |client| {
            Ok(client
                .query_opt(
                    "SELECT d.head, r.hash FROM openappa_deployments d
                     JOIN openappa_policy_revisions r ON r.deployment = d.name AND r.revision = d.head
                     WHERE d.name = $1",
                    &[&name],
                )?
                .map(|row| (row.get::<_, i64>(0), row.get::<_, String>(1))))
        })?;
        row.map(|(revision, key)| {
            Ok(PolicyHead {
                revision: stored_revision(revision)?,
                key: serde_json::from_value(Value::String(key.clone())).map_err(|error| ReadError::UndecodableKey {
                    key,
                    detail: error.to_string(),
                })?,
            })
        })
        .transpose()
    }

    /// See [`LogStore::publish`]. The head moves by an `UPDATE` of the deployment's row, which
    /// waits for every decided append holding that row and makes each later one read the new
    /// head.
    pub(super) fn publish(
        &self,
        deployment: &DeploymentName,
        expected: Option<PolicyRevision>,
        head: &PolicyHead,
        policy: &[u8],
    ) -> Result<(), PublishError> {
        let name = deployment.as_str().to_owned();
        let hash = head.key.as_str().to_owned();
        let revision = head.revision.value() as i64;
        let expected = expected.map(|expected| expected.value() as i64);
        let policy = policy.to_vec();
        self.query(move |client| {
            let mut transaction = read_committed(client)?;
            transaction.execute(
                "INSERT INTO openappa_policy_files (hash, bytes) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                &[&hash, &policy],
            )?;
            let moved = match expected {
                None => transaction.execute(
                    "INSERT INTO openappa_deployments (name, head) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                    &[&name, &revision],
                )?,
                Some(expected) => transaction.execute(
                    "UPDATE openappa_deployments SET head = $3 WHERE name = $1 AND head = $2",
                    &[&name, &expected, &revision],
                )?,
            };
            if moved != 1 {
                let head = transaction
                    .query_opt("SELECT head FROM openappa_deployments WHERE name = $1", &[&name])?
                    .map(|row| stored_revision(row.get(0)))
                    .transpose()?;
                return Ok(Err(PublishError::Moved { head }));
            }
            transaction.execute(
                "INSERT INTO openappa_policy_revisions (deployment, revision, hash) VALUES ($1, $2, $3)",
                &[&name, &revision, &hash],
            )?;
            transaction.commit()?;
            Ok(Ok(()))
        })?
    }

    /// See [`LogStore::policy_key`].
    pub(super) fn policy_key(
        &self,
        deployment: &DeploymentName,
        revision: PolicyRevision,
    ) -> Result<String, ReadError> {
        let name = deployment.as_str().to_owned();
        let stored = revision.value() as i64;
        self.query(move |client| {
            Ok(client
                .query_opt(
                    "SELECT hash FROM openappa_policy_revisions WHERE deployment = $1 AND revision = $2",
                    &[&name, &stored],
                )?
                .map(|row| row.get::<_, String>(0)))
        })?
        .ok_or_else(|| ReadError::UnknownRevision {
            deployment: deployment.as_str().to_owned(),
            revision,
        })
    }

    /// See [`LogStore::published_as`].
    pub(super) fn published_as(
        &self,
        deployment: &DeploymentName,
        key: &str,
    ) -> Result<Option<PolicyRevision>, ReadError> {
        let (name, key) = (deployment.as_str().to_owned(), key.to_owned());
        Ok(self.query(move |client| {
            client
                .query_one(
                    "SELECT MIN(revision) FROM openappa_policy_revisions WHERE deployment = $1 AND hash = $2",
                    &[&name, &key],
                )?
                .get::<_, Option<i64>>(0)
                .map(stored_revision)
                .transpose()
        })?)
    }

    /// See [`LogStore::policy_file`].
    pub(super) fn policy_file(
        &self,
        deployment: &DeploymentName,
        revision: PolicyRevision,
    ) -> Result<(String, Vec<u8>), ReadError> {
        let name = deployment.as_str().to_owned();
        let stored = revision.value() as i64;
        let row = self.query(move |client| {
            Ok(client
                .query_opt(
                    "SELECT r.hash, f.bytes FROM openappa_policy_revisions r
                     LEFT JOIN openappa_policy_files f ON f.hash = r.hash
                     WHERE r.deployment = $1 AND r.revision = $2",
                    &[&name, &stored],
                )?
                .map(|row| (row.get::<_, String>(0), row.get::<_, Option<Vec<u8>>>(1))))
        })?;
        match row {
            None => Err(ReadError::UnknownRevision {
                deployment: deployment.as_str().to_owned(),
                revision,
            }),
            Some((key, None)) => Err(ReadError::PolicyFileMissing { key }),
            Some((key, Some(bytes))) => Ok((key, bytes)),
        }
    }

    pub(super) fn body(
        &self,
        root: &TrajectoryId,
        at: appa_engine::value::BodyAt,
        digest: appa_engine::value::RawResultDigest,
    ) -> Result<Arc<str>, ReadError> {
        match &self.lease {
            Some(leased) => self.body_on(leased.lease.worker(), root, at, digest),
            None => {
                let lease = self.pool.checkout().map_err(PostgresError::from)?;
                self.body_on(lease.worker(), root, at, digest)
            }
        }
    }

    fn body_on(
        &self,
        worker: &Worker,
        root: &TrajectoryId,
        at: appa_engine::value::BodyAt,
        digest: appa_engine::value::RawResultDigest,
    ) -> Result<Arc<str>, ReadError> {
        let id = root.as_str().to_owned();
        let seq = at.seq;
        let raw: Option<Vec<u8>> = worker.run({
            let id = id.clone();
            move |state| {
                let pos = stored_position(seq)?;
                Ok(state
                    .client
                    .query_opt(
                        "SELECT payload FROM openappa_events WHERE root = $1 AND seq = $2",
                        &[&id, &pos],
                    )?
                    .map(|row| row.get(0)))
            }
        })?;
        let Some(raw) = raw else {
            return Err(ReadError::DetachedBody {
                seq: at.seq,
                fact: at.fact,
                reason: DetachedBodyReason::Missing,
            });
        };
        let plaintext = self
            .cipher
            .open_bytes(&event_field(&id, at.seq), &raw)
            .map_err(PostgresError::from)?;
        decode_body(at.seq, &plaintext, at.fact, digest)
    }

    pub(super) fn log(&self, root: &TrajectoryId) -> Result<Log, ReadError> {
        match &self.lease {
            Some(leased) => self.log_on(leased.lease.worker(), root),
            None => {
                let lease = self.pool.checkout().map_err(PostgresError::from)?;
                self.log_on(lease.worker(), root)
            }
        }
    }

    /// Read `root`'s log on `worker`'s connection, decoding only what the cache lacks.
    fn log_on(&self, worker: &Worker, root: &TrajectoryId) -> Result<Log, ReadError> {
        let reader = self.cipher.reader();
        let cached = self.logs.get(reader, root.as_str());
        self.read_from(worker, root, cached)
    }

    fn load_checkpoint(&self, worker: &Worker, root: &TrajectoryId) -> Result<Option<CachedLog>, ReadError> {
        struct RawCheckpointRow {
            basis: i64,
            version: String,
            payload: Vec<u8>,
        }

        enum QueriedCheckpoint {
            TableAbsent,
            Loaded(Option<RawCheckpointRow>),
        }

        enum QueryOutcome {
            Queried(QueriedCheckpoint),
            Failed {
                error: PostgresError,
                undefined_table: bool,
            },
        }

        let ready = self
            .logs
            .checkpoints_table_ready
            .load(std::sync::atomic::Ordering::Relaxed);
        let id = root.as_str().to_owned();
        let outcome = worker.run({
            let id = id.clone();
            move |state| {
                // Both `PostgresStep` and `LeasedPostgres::with_client` mark `state.host_sql`.
                // When an explicit transaction block is active, guard the auxiliary checkpoint
                // queries with a savepoint so a query failure does not leave the connection in
                // SQLSTATE 25P02 (`in_failed_sql_transaction`). Outside a transaction block,
                // PostgreSQL rejects `SAVEPOINT` with `25P01` (`no_active_sql_transaction`) and
                // leaves autocommit recovery intact.
                let has_savepoint = if state.host_sql {
                    match state.client.batch_execute("SAVEPOINT appa_checkpoint_load") {
                        Ok(()) => true,
                        Err(pg_err)
                            if pg_err.as_db_error().is_some_and(|db| {
                                db.code() == &::postgres::error::SqlState::NO_ACTIVE_SQL_TRANSACTION
                            }) =>
                        {
                            false
                        }
                        Err(pg_err) => return Err(PostgresError::from(pg_err)),
                    }
                } else {
                    false
                };
                let queried = (|| -> Result<QueriedCheckpoint, ::postgres::Error> {
                    if !ready {
                        let exists: bool = state
                            .client
                            .query_one("SELECT to_regclass('openappa_view_checkpoints') IS NOT NULL", &[])?
                            .get(0);
                        if !exists {
                            return Ok(QueriedCheckpoint::TableAbsent);
                        }
                    }
                    let row = state
                        .client
                        .query_opt(
                            "SELECT basis_seq, engine_version, payload FROM openappa_view_checkpoints WHERE root = $1",
                            &[&id],
                        )?
                        .map(|row| RawCheckpointRow {
                            basis: row.get(0),
                            version: row.get(1),
                            payload: row.get(2),
                        });
                    Ok(QueriedCheckpoint::Loaded(row))
                })();
                match queried {
                    Ok(result) => {
                        if has_savepoint {
                            state.client.batch_execute("RELEASE SAVEPOINT appa_checkpoint_load")?;
                        }
                        Ok(QueryOutcome::Queried(result))
                    }
                    Err(pg_err) => {
                        let undefined_table = pg_err
                            .as_db_error()
                            .is_some_and(|db| db.code() == &::postgres::error::SqlState::UNDEFINED_TABLE);
                        if has_savepoint {
                            let _ = state.client.batch_execute(
                                "ROLLBACK TO SAVEPOINT appa_checkpoint_load; RELEASE SAVEPOINT appa_checkpoint_load",
                            );
                        }
                        Ok(QueryOutcome::Failed {
                            error: PostgresError::from(pg_err),
                            undefined_table,
                        })
                    }
                }
            }
        })?;
        let row = match outcome {
            QueryOutcome::Queried(QueriedCheckpoint::TableAbsent) => return Ok(None),
            QueryOutcome::Queried(QueriedCheckpoint::Loaded(row)) => {
                if !ready {
                    self.logs
                        .checkpoints_table_ready
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
                row
            }
            QueryOutcome::Failed { error, undefined_table } => {
                if undefined_table {
                    self.logs
                        .checkpoints_table_ready
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
                tracing::warn!(
                    root = %id,
                    %error,
                    "ignoring failed view checkpoint query and falling back to event replay"
                );
                return Ok(None);
            }
        };
        let Some(RawCheckpointRow {
            basis: raw_basis,
            version: row_version,
            payload: raw_payload,
        }) = row
        else {
            return Ok(None);
        };
        let Ok(basis) = u64::try_from(raw_basis) else {
            return Ok(None);
        };
        if basis == 0 {
            return Ok(None);
        }
        // Authenticate / decrypt BEFORE checking `engine_version` so missing keys, wrong keys,
        // wrong scopes, plaintext rows in encrypted sessions, or tampered ciphertexts always fail
        // closed rather than bypassing cipher verification as an upgrade cache miss.
        let compressed = self
            .cipher
            .open_bytes(
                &crate::checkpoint::checkpoint_field(&id, basis, &row_version),
                &raw_payload,
            )
            .map_err(PostgresError::from)?;
        drop(raw_payload);
        if row_version != crate::checkpoint::checkpoint_version() {
            tracing::debug!(
                root = %id,
                basis,
                found_version = %row_version,
                expected_version = %crate::checkpoint::checkpoint_version(),
                "ignoring view checkpoint written by another engine version"
            );
            return Ok(None);
        }
        let decoded = match crate::checkpoint::decode_checkpoint(root, basis, &compressed) {
            Ok(decoded) => decoded,
            Err(reason) => {
                tracing::warn!(
                    root = %id,
                    basis,
                    %reason,
                    "ignoring unreadable view checkpoint and falling back to event replay"
                );
                return Ok(None);
            }
        };
        drop(compressed);
        let hash = decoded.policy_file_key.as_str().to_owned();
        let lookup = hash.clone();
        let Some(policy) = worker.run(move |state| {
            Ok(state
                .client
                .query_opt("SELECT bytes FROM openappa_policy_files WHERE hash = $1", &[&lookup])?
                .map(|row| row.get::<_, Vec<u8>>(0)))
        })?
        else {
            tracing::warn!(
                root = %id,
                basis,
                policy_hash = %hash,
                "ignoring view checkpoint with missing policy file and falling back to event replay"
            );
            return Ok(None);
        };
        let last_batch_digest = decoded.last_batch_digest;
        let log = match decoded.into_log(policy) {
            Ok(log) => log,
            Err(error) => {
                tracing::warn!(
                    root = %id,
                    basis,
                    %error,
                    "ignoring view checkpoint with invalid policy bytes and falling back to event replay"
                );
                return Ok(None);
            }
        };
        let bytes = log.retained_bytes();
        Ok(Some(CachedLog {
            log,
            bytes,
            last_batch_digest,
        }))
    }

    pub(super) fn save_checkpoint(&self, log: &Log, view: &appa_engine::transition::EngineView) {
        let Some(tip) = log.postgres_tip.as_ref() else {
            return;
        };
        if log.basis() == 0
            || view.family() != log.root()
            || view.position() != log.basis()
            || view.stamp() != log.stamp()
        {
            return;
        }
        let Ok(basis_i64) = stored_position(log.basis()) else {
            return;
        };
        let policy_revision = match view.stamp().map(|rev| i64::try_from(rev.value())).transpose() {
            Ok(rev) => rev,
            Err(_) => return,
        };
        if !self.checkpoints_ready_for_write(log, log.basis()) {
            return;
        }
        let reader = self.cipher.reader();
        let root_id = log.root().as_str().to_owned();
        self.logs.note_checkpoint(reader, &root_id, log.basis());

        let compressed = match crate::checkpoint::encode_checkpoint(log, tip.digest, view) {
            Ok(bytes) => bytes,
            Err(reason) => {
                tracing::warn!(root = %root_id, basis = log.basis(), %reason, "failed to encode view checkpoint");
                return;
            }
        };
        let version = crate::checkpoint::checkpoint_version();
        let sealed = match self.cipher.seal_bytes(
            &crate::checkpoint::checkpoint_field(&root_id, log.basis(), version),
            &compressed,
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(root = %root_id, basis = log.basis(), %error, "failed to seal view checkpoint");
                return;
            }
        };
        drop(compressed);

        let logs = Arc::clone(&self.logs);
        let version_owned = version.to_owned();
        let saved_root = root_id.clone();
        let result = self.query(move |client| {
            if let Err(pg_err) = client.execute(
                "INSERT INTO openappa_view_checkpoints (root, basis_seq, engine_version, policy_revision, payload, updated_at)
                 VALUES ($1, $2, $3, $4, $5, now())
                 ON CONFLICT (root) DO UPDATE SET
                     basis_seq = EXCLUDED.basis_seq,
                     engine_version = EXCLUDED.engine_version,
                     policy_revision = EXCLUDED.policy_revision,
                     payload = EXCLUDED.payload,
                     updated_at = now()
                 WHERE openappa_view_checkpoints.basis_seq < EXCLUDED.basis_seq
                    OR (
                        openappa_view_checkpoints.basis_seq = EXCLUDED.basis_seq
                        AND openappa_view_checkpoints.engine_version <> EXCLUDED.engine_version
                    )",
                &[&saved_root, &basis_i64, &version_owned, &policy_revision, &sealed],
            ) {
                if pg_err
                    .as_db_error()
                    .is_some_and(|db| db.code() == &::postgres::error::SqlState::UNDEFINED_TABLE)
                {
                    logs.checkpoints_table_ready
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
                return Err(PostgresError::from(pg_err));
            }
            Ok(())
        });
        if let Err(error) = result {
            tracing::warn!(root = %root_id, basis = log.basis(), %error, "failed to persist view checkpoint");
        }
    }

    fn read_from(&self, worker: &Worker, root: &TrajectoryId, cached: Option<CachedLog>) -> Result<Log, ReadError> {
        let reader = self.cipher.reader();
        let seed = match cached {
            Some(cached) => Some(cached),
            None => self.load_checkpoint(worker, root)?,
        };
        match self.read_log(worker, root, seed)? {
            Some(log) => Ok(log),
            // The cached copy or stored checkpoint no longer matches what is stored: read the whole log once.
            None => {
                self.logs.forget(reader, root.as_str());
                Ok(self
                    .read_log(worker, root, None)?
                    .expect("a read without a cached copy has nothing to mismatch"))
            }
        }
    }

    /// Read `root`'s log, extending `cached` when it is still a prefix of what is stored.
    /// `None` when `cached` no longer matches the stored log.
    fn read_log(
        &self,
        worker: &Worker,
        root: &TrajectoryId,
        cached: Option<CachedLog>,
    ) -> Result<Option<Log>, ReadError> {
        let id = root.as_str().to_owned();
        // A cached log is read again from its last batch, which must still be the stored one.
        let from = cached.as_ref().map_or(0, |cached| cached.log.basis() - 1);
        let (prefix, sizes) = worker.run({
            let id = id.clone();
            move |state| {
                let start = stored_position(from)?;
                // The batches before the cached last one are not read again, only counted, so a
                // removed row still refuses the log as a gap.
                let prefix: i64 = match from {
                    0 => 0,
                    _ => state
                        .client
                        .query_one(
                            "SELECT count(*) FROM openappa_events WHERE root = $1 AND seq < $2",
                            &[&id, &start],
                        )?
                        .get(0),
                };
                let rows = state.client.query(
                    "SELECT seq, octet_length(payload) FROM openappa_events WHERE root = $1 AND seq >= $2 ORDER BY seq",
                    &[&id, &start],
                )?;
                let mut sizes = Vec::with_capacity(rows.len());
                for (row, expected) in rows.into_iter().zip(from..) {
                    let found: i64 = row.get(0);
                    if u64::try_from(found) != Ok(expected) {
                        return Err(PostgresError(SequenceGap { expected, found }.to_string()));
                    }
                    let len: i32 = row.get(1);
                    sizes.push((expected, usize::try_from(len).unwrap_or(0)));
                }
                Ok((prefix as u64, sizes))
            }
        })?;
        if sizes.is_empty() {
            return match cached {
                Some(_) => Ok(None),
                None => Err(ReadError::UnknownRoot { root: id }),
            };
        }
        if cached.is_some() && prefix != from {
            return Ok(None);
        }

        let last_seq = sizes.last().expect("sizes is non-empty").0;
        let is_cold = cached.is_none();
        let chunks = plan_chunks(&sizes, STREAM_CHUNK_BYTES);
        let mut state_log: Option<Log> = None;
        let mut tip_digest = [0u8; 32];
        let mut cached = cached;

        for (chunk_start, chunk_end) in chunks {
            let chunk_rows = worker.run({
                let id = id.clone();
                move |state| {
                    let lo = stored_position(chunk_start)?;
                    let hi = stored_position(chunk_end)?;
                    let rows = state.client.query(
                        "SELECT seq, payload FROM openappa_events WHERE root = $1 AND seq >= $2 AND seq <= $3 ORDER BY seq",
                        &[&id, &lo, &hi],
                    )?;
                    let expected_len = (chunk_end - chunk_start + 1) as usize;
                    let payloads = contiguous_from(
                        chunk_start,
                        rows.into_iter().map(|row| (row.get(0), row.get(1))).collect(),
                    )
                    .map_err(|gap| PostgresError(gap.to_string()))?;
                    if payloads.len() != expected_len {
                        let expected = chunk_start + payloads.len() as u64;
                        return Err(PostgresError(
                            SequenceGap { expected, found: -1 }.to_string(),
                        ));
                    }
                    Ok(payloads)
                }
            })?;

            for (offset, raw) in chunk_rows.into_iter().enumerate() {
                let seq = chunk_start + offset as u64;
                let plaintext = self
                    .cipher
                    .open_bytes(&event_field(&id, seq), &raw)
                    .map_err(PostgresError::from)?;
                drop(raw);
                let digest = if seq == from || seq == last_seq {
                    Some(batch_digest(&plaintext))
                } else {
                    None
                };
                if seq == from {
                    match cached.take() {
                        Some(CachedLog {
                            log, last_batch_digest, ..
                        }) => {
                            if digest != Some(last_batch_digest) {
                                return Ok(None);
                            }
                            state_log = Some(log);
                        }
                        None => {
                            let hash = opening_policy_key(root, &plaintext)?.as_str().to_owned();
                            let lookup = hash.clone();
                            let policy = worker
                                .run(move |state| {
                                    Ok(state
                                        .client
                                        .query_opt(
                                            "SELECT bytes FROM openappa_policy_files WHERE hash = $1",
                                            &[&lookup],
                                        )?
                                        .map(|row| row.get::<_, Vec<u8>>(0)))
                                })?
                                .ok_or(ReadError::PolicyFileMissing { key: hash })?;
                            state_log = Some(open_log(root, &plaintext, policy)?);
                        }
                    }
                } else {
                    let log = state_log
                        .as_mut()
                        .expect("seq == from initializes state_log before later batches");
                    push_batch(log, &plaintext)?;
                }
                if seq == last_seq {
                    tip_digest = digest.expect("last_seq always computes batch_digest");
                }
            }
        }

        let mut log = state_log.expect("non-empty sizes produces a decoded log");
        // Every cold read gets a fresh lineage so a rewritten log invalidates HeldViews even
        // when root, reader, basis, fact count, and final fact happen to match.
        if is_cold || log.lineage.is_none() {
            log.lineage = Some(LogLineage::default());
        }
        log.reader = self.cipher.reader();
        log.checkpoint_basis = log
            .checkpoint_basis
            .max(self.logs.attempted_checkpoint_basis(log.reader, &id));
        log.postgres_tip = Some(ReadTip {
            store: Arc::downgrade(&self.logs),
            digest: tip_digest,
        });
        self.logs.keep(&log, tip_digest);
        Ok(Some(log))
    }

    /// Begin one read-decide-append step on `root`: a transaction holding the root's row lock.
    /// A leased store runs the step on its own connection, so the host must not have a
    /// transaction of its own open there until the step ends.
    pub(super) fn step(&self, root: &TrajectoryId) -> Result<PostgresStep<'_>, PostgresError> {
        let (held, own) = match &self.lease {
            Some(_) => (None, None),
            None => {
                let wait = self.pool.state().checkout_wait;
                let held = self.held_roots.hold(root.as_str(), wait)?;
                (Some(held), Some(self.pool.checkout()?))
            }
        };
        // Open from the first statement on, so a failed lock still rolls the transaction back.
        let step = PostgresStep {
            store: self,
            own,
            root: root.clone(),
            open: true,
            _held: held,
        };
        let key = root.as_str().to_owned();
        step.worker().run(move |state| {
            // A step dropped without an answer from its thread leaves the reset to end it.
            state.host_sql = true;
            state.client.batch_execute(BEGIN)?;
            lock_root(&mut state.client, &key)?;
            Ok(())
        })?;
        Ok(step)
    }

    /// See [`LogStore::roots_mentioning`].
    pub(super) fn roots_mentioning(&self, key: &str) -> Result<Vec<TrajectoryId>, ReadError> {
        let key = key.to_owned();
        let roots = self.query(move |client| {
            Ok(client
                .query(
                    "SELECT root FROM openappa_host_keys WHERE key = $1 ORDER BY root",
                    &[&key],
                )?
                .into_iter()
                .map(|row| row.get::<_, String>(0))
                .collect::<Vec<_>>())
        })?;
        Ok(roots.into_iter().map(TrajectoryId::new).collect())
    }

    pub(super) fn append(&self, root: &TrajectoryId, basis: u64, batch: crate::Batch<'_>) -> Result<(), AppendError> {
        let batch = Batch::new(root, basis, batch, None, &self.cipher)?;
        let cipher = self.cipher.clone();
        self.query(move |client| {
            let mut transaction = read_committed(client)?;
            let written = batch.write(&mut transaction, &cipher)?;
            if written == Written::Done {
                transaction.commit()?;
            }
            Ok(written)
        })?
        .into()
    }

    pub(super) fn append_holding_read(
        &self,
        root: &TrajectoryId,
        basis: u64,
        batch: crate::Batch<'_>,
        hold: &crate::embedded::EmbeddedAppendHold<'_>,
    ) -> Result<(), AppendError> {
        let batch = Batch::new(root, basis, batch, Some(HeldRead::new(hold)), &self.cipher)?;
        let cipher = self.cipher.clone();
        self.query(move |client| {
            let mut transaction = read_committed(client)?;
            let written = batch.write(&mut transaction, &cipher)?;
            if written == Written::Done {
                transaction.commit()?;
            }
            Ok(written)
        })?
        .into()
    }
}

impl PostgresStep<'_> {
    fn worker(&self) -> &Worker {
        match (&self.own, &self.store.lease) {
            (Some(own), _) => own.worker(),
            (None, Some(leased)) => leased.lease.worker(),
            (None, None) => unreachable!("a step on an unleased store checks out its own connection"),
        }
    }

    /// The root's log as it stands while this step holds the root.
    pub(super) fn log_after(&self, prefix: Option<&Log>) -> Result<Log, ReadError> {
        let reader = self.store.cipher.reader();
        let cached = self.store.logs.get(reader, self.root.as_str());
        let candidate = cached.or_else(|| {
            let log = prefix?;
            let tip = log.postgres_tip.as_ref()?;
            (log.root() == &self.root && log.reader() == reader && tip.store.ptr_eq(&Arc::downgrade(&self.store.logs)))
                .then(|| CachedLog {
                    log: log.clone(),
                    bytes: log.retained_bytes(),
                    last_batch_digest: tip.digest,
                })
        });
        self.store.read_from(self.worker(), &self.root, candidate)
    }

    pub(super) fn body(
        &self,
        at: appa_engine::value::BodyAt,
        digest: appa_engine::value::RawResultDigest,
    ) -> Result<Arc<str>, ReadError> {
        self.store.body_on(self.worker(), &self.root, at, digest)
    }

    /// Append one batch at `basis` and end the step. A conflict writes nothing.
    pub(super) fn append(
        mut self,
        basis: u64,
        batch: crate::Batch<'_>,
        hold: Option<&crate::embedded::EmbeddedAppendHold<'_>>,
    ) -> Result<(), AppendError> {
        let batch = Batch::new(&self.root, basis, batch, hold.map(HeldRead::new), &self.store.cipher)?;
        let cipher = self.store.cipher.clone();
        let written = self.worker().run(move |state| {
            let written = batch.write(&mut state.client, &cipher)?;
            if written == Written::Done {
                state.client.batch_execute("COMMIT")?;
            }
            Ok(written)
        })?;
        if written == Written::Done {
            self.open = false;
        }
        written.into()
    }
}

impl Drop for PostgresStep<'_> {
    fn drop(&mut self) {
        if self.open {
            // Should the connection not answer, the pool's reset ends the transaction instead.
            let _ = self.worker().run(|state| Ok(state.client.batch_execute("ROLLBACK")?));
        }
    }
}

/// A log position as the `bigint` column stores it. A position past `i64::MAX` cannot be
/// stored, so it is refused rather than wrapped.
fn stored_position(position: u64) -> Result<i64, PostgresError> {
    i64::try_from(position).map_err(|_| PostgresError(format!("the log position {position} cannot be stored")))
}

/// Lock `root`'s family row for the rest of the transaction, creating the row on first use.
/// Writers of one family serialize on it; the lock ends with the transaction.
fn lock_root(client: &mut Client, root: &str) -> Result<(), ::postgres::Error> {
    let lock = "SELECT 1 FROM openappa_roots WHERE root = $1 FOR UPDATE";
    if client.query_opt(lock, &[&root])?.is_some() {
        return Ok(());
    }
    client.execute(
        "INSERT INTO openappa_roots (root) VALUES ($1) ON CONFLICT DO NOTHING",
        &[&root],
    )?;
    client.query_one(lock, &[&root])?;
    Ok(())
}

/// Every transaction opens here: at READ COMMITTED whatever the host's default, so a locking
/// read of the deployment row a publish moved reads the new head instead of failing.
const BEGIN: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";

fn read_committed(client: &mut Client) -> Result<::postgres::Transaction<'_>, ::postgres::Error> {
    client
        .build_transaction()
        .isolation_level(::postgres::IsolationLevel::ReadCommitted)
        .start()
}

/// A revision as the `bigint` column stores it, refused when the column holds none.
fn stored_revision(revision: i64) -> Result<PolicyRevision, PostgresError> {
    u64::try_from(revision)
        .ok()
        .filter(|revision| *revision > 0)
        .map(PolicyRevision::new)
        .ok_or_else(|| PostgresError(format!("a stored policy revision is not positive: {revision}")))
}

/// The head a decided batch requires, owned for the connection's thread.
struct StoredFence {
    deployment: String,
    revision: PolicyRevision,
}

impl StoredFence {
    fn new(fence: crate::Fence<'_>) -> StoredFence {
        StoredFence {
            deployment: fence.deployment.as_str().to_owned(),
            revision: fence.revision,
        }
    }

    /// Where the head stands when it is not this fence's revision; `None` when the fence holds.
    /// The row stays share-locked to the end of the transaction, so no publish moves the head
    /// before this batch commits.
    fn moved(&self, client: &mut impl GenericClient) -> Result<Option<Option<PolicyRevision>>, PostgresError> {
        let head = client
            .query_opt(
                "SELECT head FROM openappa_deployments WHERE name = $1 FOR SHARE",
                &[&self.deployment],
            )?
            .map(|row| stored_revision(row.get(0)))
            .transpose()?;
        Ok((head != Some(self.revision)).then_some(head))
    }
}

/// One batch to write at one position of one root's log.
struct Batch {
    root: String,
    basis: u64,
    bytes: Vec<u8>,
    key: Option<String>,
    fence: Option<StoredFence>,
    hold: Option<HeldRead>,
}

/// The embedded read a batch binds, which must still be this read's when the batch lands.
struct HeldRead {
    id: String,
    call_id: String,
    generation: i64,
    bind: bool,
}

impl HeldRead {
    fn new(hold: &crate::embedded::EmbeddedAppendHold<'_>) -> HeldRead {
        HeldRead {
            id: hold.id.to_owned(),
            call_id: hold.call_id.to_owned(),
            generation: hold.generation,
            bind: hold.bind,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Done,
    /// The position is taken; the log stands at this position now.
    Conflict(u64),
    ReadClaimLost,
    /// The deployment's head is not the revision the batch was decided at.
    PolicyMoved(Option<PolicyRevision>),
}

impl From<Written> for Result<(), AppendError> {
    fn from(written: Written) -> Self {
        match written {
            Written::Done => Ok(()),
            Written::Conflict(current) => Err(AppendError::Conflict { current }),
            Written::ReadClaimLost => Err(AppendError::ReadClaimLost),
            Written::PolicyMoved(head) => Err(AppendError::PolicyMoved { head }),
        }
    }
}

impl Batch {
    /// The batch sealed for its position: the stamp inside the bytes is authenticated with them.
    fn new(
        root: &TrajectoryId,
        basis: u64,
        batch: crate::Batch<'_>,
        hold: Option<HeldRead>,
        cipher: &StorageCipher,
    ) -> Result<Batch, PostgresError> {
        Ok(Batch {
            root: root.as_str().to_owned(),
            basis,
            bytes: cipher.seal_bytes(&event_field(root.as_str(), basis), &batch.bytes)?,
            key: batch.key,
            fence: batch.fence.map(StoredFence::new),
            hold,
        })
    }

    /// Write this batch inside the caller's transaction. The `(root, seq)` key is the
    /// compare-and-swap: a position another writer took inserts nothing.
    fn write(&self, client: &mut impl GenericClient, cipher: &StorageCipher) -> Result<Written, PostgresError> {
        check_root_cipher(client, &self.root, cipher)?;
        let current: i64 = client
            .query_one(
                "SELECT COALESCE(MAX(seq) + 1, 0) FROM openappa_events WHERE root = $1",
                &[&self.root],
            )?
            .get(0);
        let current = u64::try_from(current)
            .map_err(|_| PostgresError(format!("the log ends at a negative position: {current}")))?;
        if current != self.basis {
            return Ok(Written::Conflict(current));
        }
        if let Some(hold) = &self.hold {
            let bound = serde_json::json!({"generation": hold.generation, "kind": TICKET_BOUND});
            let changed = client.execute(
                "UPDATE openappa_embedded_peer_messages
                 SET decision = CASE WHEN $6 THEN $5 ELSE decision END
                 WHERE root = $1 AND id = $2 AND read_call_id = $3 AND status = 'read'
                   AND decision->>'kind' IN ('opening', 'bound')
                   AND (decision->>'generation')::bigint = $4",
                &[
                    &self.root,
                    &hold.id,
                    &hold.call_id,
                    &hold.generation,
                    &bound,
                    &hold.bind,
                ],
            )?;
            if changed != 1 {
                return Ok(Written::ReadClaimLost);
            }
        }
        // The insert's position CAS catches a writer that wins after the earlier read.
        // FOR SHARE then holds the observed head until commit, so a publish cannot move it
        // between this fence check and the batch insert.
        if let Some(head) = self
            .fence
            .as_ref()
            .map(|fence| fence.moved(client))
            .transpose()?
            .flatten()
        {
            return Ok(Written::PolicyMoved(head));
        }
        let inserted = client.execute(
            "INSERT INTO openappa_events (root, seq, payload) VALUES ($1, $2, $3) ON CONFLICT (root, seq) DO NOTHING",
            &[&self.root, &stored_position(self.basis)?, &self.bytes],
        )?;
        if inserted == 0 {
            // The log ended at `basis` a statement ago in this transaction, so the writer that
            // took the position wrote exactly one batch there.
            return Ok(Written::Conflict(self.basis + 1));
        }
        if let Some(key) = &self.key {
            client.execute(
                "INSERT INTO openappa_host_keys (key, root) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                &[&key, &self.root],
            )?;
        }
        Ok(Written::Done)
    }
}

impl From<PostgresError> for ReceiptError {
    fn from(error: PostgresError) -> Self {
        Self::Storage(error.0)
    }
}

impl From<::postgres::Error> for ReceiptError {
    fn from(error: ::postgres::Error) -> Self {
        PostgresError::from(error).into()
    }
}

/// Lock one operation receipt row for the rest of the transaction and read it, its lease
/// judged by the database clock.
fn read_operation(
    client: &mut Client,
    key: &OperationKey,
    cipher: &StorageCipher,
) -> Result<Option<StoredOperation>, ReceiptError> {
    client
        .query_opt(
            "SELECT organization_id, caller_id, session_id, root, input, status, decision, \
                    lease_owner, COALESCE(lease_expires_at > now(), false) \
             FROM openappa_operations WHERE organization_id=$1 AND session_id=$2 AND operation_id=$3 FOR UPDATE",
            &[&key.session.organization_id, &key.session.session_id, &key.operation_id],
        )?
        .map(|row| {
            let input = StoredOperationInput::decode(cipher.open_json(&operation_field(key, "input"), row.get(4))?)?;
            Ok(StoredOperation {
                session: SessionScope {
                    organization_id: row.get(0),
                    session_id: row.get(2),
                },
                binding: input.binding(row.get(1))?,
                root: row.get(3),
                semantic: input.semantic,
                status: row.get(5),
                decision: row.get::<_, Option<Value>>(6).map(|value| {
                    cipher
                        .open_json(&operation_field(key, "decision"), value)
                        .map_err(ReceiptError::from)
                }),
                lease: StoredLease {
                    owner: row.get(7),
                    live: row.get(8),
                },
            })
        })
        .transpose()
}

/// Lock one processed-result receipt row and read it, as [`read_operation`] does.
fn read_result(
    client: &mut Client,
    key: &ProcessedResultKey,
    cipher: &StorageCipher,
) -> Result<Option<StoredResult>, ReceiptError> {
    client
        .query_opt(
            "SELECT organization_id, session_id, root, status, approved_output, decision, \
                    lease_owner, COALESCE(lease_expires_at > now(), false) \
             FROM openappa_processed_results WHERE organization_id=$1 AND session_id=$2 AND tool_call_id=$3 FOR UPDATE",
            &[&key.session.organization_id, &key.session.session_id, &key.tool_call_id],
        )?
        .map(|row| {
            let root: String = row.get(2);
            check_root_cipher(client, &root, cipher)?;
            Ok(StoredResult {
                session: SessionScope {
                    organization_id: row.get(0),
                    session_id: row.get(1),
                },
                root,
                status: row.get(3),
                approved_output: row
                    .get::<_, Option<String>>(4)
                    .map(|value| cipher.open_text(&result_field(key, "approved_output"), value))
                    .transpose()?,
                decision: row.get::<_, Option<Value>>(5).map(|value| {
                    cipher
                        .open_json(&result_field(key, "decision"), value)
                        .map_err(ReceiptError::from)
                }),
                lease: StoredLease {
                    owner: row.get(6),
                    live: row.get(7),
                },
            })
        })
        .transpose()
}

fn check_root_cipher(client: &mut impl GenericClient, root: &str, cipher: &StorageCipher) -> Result<(), PostgresError> {
    if let Some(row) = client.query_opt("SELECT payload FROM openappa_events WHERE root=$1 AND seq=0", &[&root])? {
        let bytes: Vec<u8> = row.get(0);
        cipher.open_bytes(&event_field(root, 0), &bytes)?;
    }
    Ok(())
}

fn operation_field(key: &OperationKey, field: &str) -> String {
    field_context(&[
        "openappa_operations",
        &key.session.organization_id,
        &key.session.session_id,
        &key.operation_id,
        field,
    ])
}

fn result_field(key: &ProcessedResultKey, field: &str) -> String {
    field_context(&[
        "openappa_processed_results",
        &key.session.organization_id,
        &key.session.session_id,
        &key.tool_call_id,
        field,
    ])
}

fn event_field(root: &str, seq: u64) -> String {
    field_context(&["openappa_events", root, &seq.to_string(), "payload"])
}

/// The primary key each receipt table must carry, column for column. A host on another key
/// would let one organization's receipt collide with another's, so its store refuses to open.
const RECEIPT_KEYS: [(&str, &[&str]); 2] = [
    (
        "openappa_operations",
        &["organization_id", "session_id", "operation_id"],
    ),
    (
        "openappa_processed_results",
        &["organization_id", "session_id", "tool_call_id"],
    ),
];

fn check_receipt_keys(client: &mut Client) -> Result<(), PostgresError> {
    for (table, expected) in RECEIPT_KEYS {
        let found: Vec<String> = client
            .query(
                "SELECT a.attname::text \
                 FROM pg_constraint c \
                 CROSS JOIN LATERAL unnest(c.conkey) WITH ORDINALITY AS k(attnum, position) \
                 JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.attnum \
                 WHERE c.contype = 'p' AND c.conrelid = to_regclass($1) \
                 ORDER BY k.position",
                &[&table],
            )?
            .iter()
            .map(|row| row.get(0))
            .collect();
        if found != expected {
            return Err(PostgresError(format!(
                "incompatible host migration: {table} has primary key ({}), expected ({})",
                found.join(", "),
                expected.join(", ")
            )));
        }
    }
    Ok(())
}

/// A held row's notice columns, starting at column `from`: id, digest, label, expiry.
fn held_row(row: &::postgres::Row, from: usize) -> StoredNotice {
    StoredNotice {
        id: row.get(from),
        digest: row.get(from + 1),
        label: row.get(from + 2),
        expires_at: row.get(from + 3),
    }
}

impl From<PostgresError> for HeldError {
    fn from(error: PostgresError) -> Self {
        Self::Storage(error.0)
    }
}

impl From<::postgres::Error> for HeldError {
    fn from(error: ::postgres::Error) -> Self {
        PostgresError::from(error).into()
    }
}

fn claim_held_read_pg(
    client: &mut Client,
    root: &str,
    id: &str,
    recipient: &str,
    call_id: &str,
    arguments: &str,
) -> Result<ReadTake, EmbeddedError> {
    let taken: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM openappa_embedded_peer_messages
             WHERE root = $1 AND recipient = $2 AND read_call_id = $3 AND id != $4",
            &[&root, &recipient, &call_id, &id],
        )?
        .get(0);
    if taken > 0 {
        return Ok(ReadTake::Busy);
    }
    let ticket =
        serde_json::from_str::<serde_json::Value>(&read_ticket(TICKET_OPENING, 1)).expect("the opening ticket is json");
    let changed = match client.execute(
        "UPDATE openappa_embedded_peer_messages
         SET status = 'read', read_call_id = $3, read_arguments = $4, decision = $5
         WHERE root = $1 AND id = $2 AND status = 'held'",
        &[&root, &id, &call_id, &arguments, &ticket],
    ) {
        Ok(changed) => changed,
        Err(error) if error.code() == Some(&::postgres::error::SqlState::UNIQUE_VIOLATION) => {
            return Ok(ReadTake::Busy);
        }
        Err(error) => return Err(error.into()),
    };
    if changed == 0 {
        return Ok(ReadTake::Busy);
    }
    owned_read_pg(client, root, id, 1)
}

fn resume_embedded_read_pg(
    client: &mut Client,
    root: &str,
    id: &str,
    row: &EmbeddedRow,
) -> Result<ReadTake, EmbeddedError> {
    let (kind, next) = next_read_ticket(row.decision.as_deref())?;
    let generation = next - 1;
    let ticket = serde_json::json!({"generation": next, "kind": kind});
    let changed = if row.decision.is_none() {
        client.execute(
            "UPDATE openappa_embedded_peer_messages SET decision = $3
             WHERE root = $1 AND id = $2 AND status = 'read' AND decision IS NULL",
            &[&root, &id, &ticket],
        )?
    } else {
        client.execute(
            "UPDATE openappa_embedded_peer_messages SET decision = $4
             WHERE root = $1 AND id = $2 AND status = 'read'
               AND decision->>'kind' = $3 AND (decision->>'generation')::bigint = $5",
            &[&root, &id, &kind, &ticket, &generation],
        )?
    };
    if changed == 0 {
        return Ok(ReadTake::Busy);
    }
    owned_read_pg(client, root, id, next)
}

fn owned_read_pg(client: &mut Client, root: &str, id: &str, generation: i64) -> Result<ReadTake, EmbeddedError> {
    Ok(ReadTake::Ready(ReadClaim {
        row: load_embedded_pg(client, root, id)?
            .ok_or_else(|| EmbeddedError::Storage("the claimed embedded peer row is missing".to_string()))?,
        generation,
    }))
}

fn claim_embedded_pg(client: &mut Client, fresh: &NewEmbedded) -> Result<EmbeddedClaim, EmbeddedError> {
    client.execute(
        "UPDATE openappa_embedded_peer_messages SET body = NULL
         WHERE root = $1 AND status IN ('held', 'direct') AND expires_at <= $2",
        &[&fresh.root, &fresh.created_at],
    )?;
    if let Some(existing) = load_embedded_dispatch_pg(client, &fresh.root, &fresh.sender, &fresh.dispatch)? {
        return Ok(if same_payload(&existing, fresh) {
            EmbeddedClaim::Stored(existing)
        } else {
            EmbeddedClaim::Conflict
        });
    }
    let unread_count: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM openappa_embedded_peer_messages
             WHERE root = $1 AND recipient = $2 AND status = 'held' AND body IS NOT NULL AND expires_at > $3",
            &[&fresh.root, &fresh.recipient, &fresh.created_at],
        )?
        .get(0);
    if unread_count >= crate::embedded::UNREAD_QUOTA as i64 {
        return Ok(EmbeddedClaim::Quota);
    }
    client.execute(
        "INSERT INTO openappa_embedded_peer_messages (
            id, root, sender, recipient, pending_spawn, dispatch, digest, label, body, status, expires_at, created_at
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'held', $10, $11)",
        &[
            &fresh.id,
            &fresh.root,
            &fresh.sender,
            &fresh.recipient,
            &fresh.pending_spawn,
            &fresh.dispatch,
            &fresh.digest,
            &fresh.label,
            &fresh.body,
            &fresh.expires_at,
            &fresh.created_at,
        ],
    )?;
    Ok(EmbeddedClaim::Stored(
        load_embedded_pg(client, &fresh.root, &fresh.id)?
            .ok_or_else(|| EmbeddedError::Storage("the inserted embedded peer row is missing".to_string()))?,
    ))
}

fn load_embedded_pg(client: &mut Client, root: &str, id: &str) -> Result<Option<EmbeddedRow>, EmbeddedError> {
    client
        .query_opt(
            "SELECT id, sender, recipient, pending_spawn, dispatch, digest, label, body, status, read_call_id, decision, expires_at, read_arguments
             FROM openappa_embedded_peer_messages WHERE root = $1 AND id = $2",
            &[&root, &id],
        )?
        .map(|row| StoredEmbedded::decode(embedded_pg_row(&row)))
        .transpose()
}

fn load_embedded_dispatch_pg(
    client: &mut Client,
    root: &str,
    sender: &str,
    dispatch: &str,
) -> Result<Option<EmbeddedRow>, EmbeddedError> {
    client
        .query_opt(
            "SELECT id, sender, recipient, pending_spawn, dispatch, digest, label, body, status, read_call_id, decision, expires_at, read_arguments
             FROM openappa_embedded_peer_messages WHERE root = $1 AND sender = $2 AND dispatch = $3",
            &[&root, &sender, &dispatch],
        )?
        .map(|row| StoredEmbedded::decode(embedded_pg_row(&row)))
        .transpose()
}

fn embedded_pg_row(row: &::postgres::Row) -> StoredEmbedded {
    let decision: Option<serde_json::Value> = row.get(10);
    StoredEmbedded {
        id: row.get(0),
        sender: row.get(1),
        recipient: row.get(2),
        pending_spawn: row.get(3),
        dispatch: row.get(4),
        digest: row.get(5),
        label: row.get(6),
        body: row.get(7),
        status: row.get(8),
        read_call_id: row.get(9),
        decision: decision.map(|value| value.to_string()),
        expires_at: row.get(11),
        read_arguments: row.get(12),
    }
}

fn embedded_select(predicate: &str) -> String {
    format!(
        "SELECT id, sender, recipient, pending_spawn, dispatch, digest, label, body, status, read_call_id, decision, expires_at, read_arguments
         FROM openappa_embedded_peer_messages WHERE {predicate}"
    )
}

/// Lock the receiver's row in `openappa_peer_inboxes` until the transaction ends, as
/// `lock_root` locks a family. Writers of one receiver's held messages serialize on it.
fn lock_inbox(client: &mut Client, receiver: &str) -> Result<(), ::postgres::Error> {
    client.execute(
        "INSERT INTO openappa_peer_inboxes (receiver) VALUES ($1) ON CONFLICT DO NOTHING",
        &[&receiver],
    )?;
    client.query_one(
        "SELECT 1 FROM openappa_peer_inboxes WHERE receiver = $1 FOR UPDATE",
        &[&receiver],
    )?;
    Ok(())
}

#[cfg(feature = "fault-injection")]
impl PostgresStore {
    pub(crate) fn testing_clear_embedded_decision(&self, root: &str, id: &str) -> Result<(), EmbeddedError> {
        let (root, id) = (root.to_owned(), id.to_owned());
        self.query(move |client| {
            client.execute(
                "UPDATE openappa_embedded_peer_messages SET decision = NULL WHERE root = $1 AND id = $2",
                &[&root, &id],
            )?;
            Ok(())
        })
        .map_err(EmbeddedError::from)
    }

    pub(crate) fn testing_expire_embedded(&self, root: &str, id: &str) -> Result<(), EmbeddedError> {
        let (root, id) = (root.to_owned(), id.to_owned());
        self.query(move |client| {
            client.execute(
                "UPDATE openappa_embedded_peer_messages SET expires_at = 0 WHERE root = $1 AND id = $2",
                &[&root, &id],
            )?;
            Ok(())
        })
        .map_err(EmbeddedError::from)
    }

    pub(crate) fn testing_replace_embedded_body(&self, root: &str, id: &str, body: &str) -> Result<(), EmbeddedError> {
        let (root, id, body) = (root.to_owned(), id.to_owned(), body.to_owned());
        self.query(move |client| {
            client.execute(
                "UPDATE openappa_embedded_peer_messages SET body = $3 WHERE root = $1 AND id = $2",
                &[&root, &id, &body],
            )?;
            Ok(())
        })
        .map_err(EmbeddedError::from)
    }
}

impl From<PostgresError> for EmbeddedError {
    fn from(error: PostgresError) -> Self {
        Self::Storage(error.0)
    }
}

impl From<::postgres::Error> for EmbeddedError {
    fn from(error: ::postgres::Error) -> Self {
        PostgresError::from(error).into()
    }
}

/// How many times a claim inserts again after the row its insert met was deleted before the
/// claim could lock it.
const CLAIM_ATTEMPTS: usize = 3;

/// The operation keys in primary-key order, so two writes that lock several receipt rows lock
/// them in one order and cannot deadlock.
fn operations_in_key_order(mut keys: Vec<OperationKey>) -> Vec<OperationKey> {
    keys.sort_by(|a, b| {
        (&a.session.organization_id, &a.session.session_id, &a.operation_id).cmp(&(
            &b.session.organization_id,
            &b.session.session_id,
            &b.operation_id,
        ))
    });
    keys
}

/// The result keys in primary-key order, as [`operations_in_key_order`].
fn results_in_key_order(mut keys: Vec<ProcessedResultKey>) -> Vec<ProcessedResultKey> {
    keys.sort_by(|a, b| {
        (&a.session.organization_id, &a.session.session_id, &a.tool_call_id).cmp(&(
            &b.session.organization_id,
            &b.session.session_id,
            &b.tool_call_id,
        ))
    });
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{create, opening, root};
    use crate::{Backend, LogStore};

    fn log_for(reader: ReaderId) -> Log {
        let store = LogStore::open(Backend::Memory).expect("an in-memory store opens");
        create(&store, opening(&root())).expect("a fresh root opens");
        let mut log = store.log(&root()).expect("the log reads");
        log.reader = reader;
        log
    }

    fn keyed(key: u8, scope: &str) -> ReaderId {
        StorageCipher::encrypted(&[key; 32], scope.into())
            .expect("the test key is valid")
            .reader()
    }

    #[test]
    fn a_cached_log_answers_only_the_reader_that_decrypted_it() {
        let cache = LogCache::new(1024 * 1024);
        let reader = keyed(7, "conversation-a");
        let log = log_for(reader);
        let root = log.root().as_str().to_owned();
        let tip = batch_digest(b"last");
        cache.keep(&log, tip);

        let hit = cache.get(reader, &root).expect("the same key and scope read it back");
        assert!(
            Arc::ptr_eq(&hit.log.data, &log.data),
            "the decoded log is shared, not copied"
        );
        assert_eq!(hit.last_batch_digest, tip);
        for other in [keyed(8, "conversation-a"), keyed(7, "conversation-b"), ReaderId::PLAIN] {
            assert!(
                cache.get(other, &root).is_none(),
                "{other:?} does not read another reader's log"
            );
        }
    }

    #[test]
    fn another_readers_read_is_isolated_from_the_first_reader() {
        let cache = LogCache::new(1024 * 1024);
        let reader_a = keyed(7, "conversation-a");
        let log_a = log_for(reader_a);
        let log_plain = log_for(ReaderId::PLAIN);
        let root = log_a.root().as_str().to_owned();
        let tip = batch_digest(b"last");
        cache.keep(&log_a, tip);
        cache.keep(&log_plain, tip);
        assert!(cache.get(reader_a, &root).is_some());
        assert!(cache.get(ReaderId::PLAIN, &root).is_some());
        cache.forget(ReaderId::PLAIN, &root);
        assert!(cache.get(ReaderId::PLAIN, &root).is_none());
        assert!(cache.get(reader_a, &root).is_some());
        assert_eq!(cache.entries().bytes, log_a.retained_bytes());
    }

    #[test]
    fn a_large_entry_evicts_the_least_recently_used_log() {
        let logs: Vec<_> = (1..=4).map(|key| log_for(keyed(key, "one-scope"))).collect();
        let weight = logs[0].retained_bytes();
        let cache = LogCache::new(3 * weight);
        let tip = batch_digest(b"tip");
        for log in &logs[..3] {
            cache.keep(log, tip);
        }
        cache.keep(&logs[0], tip);
        let mut larger = logs[3].clone();
        Arc::make_mut(&mut larger.data).retained_batch_bytes += weight / 2;
        cache.keep(&larger, tip);
        let retained = |log: &Log| cache.get(log.reader(), log.root().as_str()).is_some();
        assert!(retained(&logs[0]) && retained(&larger));
        assert!(!retained(&logs[1]) && !retained(&logs[2]));
        assert_eq!(cache.entries().bytes, weight + larger.retained_bytes());
    }

    #[test]
    fn stream_chunks_pack_small_batches_and_isolate_oversized_ones() {
        let rows = vec![(0, 100), (1, 200), (2, 1000), (3, 50), (4, 50)];
        assert_eq!(plan_chunks(&rows, 500), vec![(0, 1), (2, 2), (3, 4)]);
        assert_eq!(plan_chunks(&[], 500), Vec::<(u64, u64)>::new());
    }
}
