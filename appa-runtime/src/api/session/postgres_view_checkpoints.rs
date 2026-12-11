use std::io::Read as _;
use std::num::{NonZeroU64, NonZeroUsize};

use super::super::{OutcomeBody, Runtime};
use super::*;
use crate::api::{ToolCallDecision, ToolOutcome, ToolResultDecision};
use crate::config::Config;
use appa_eventlog::encryption::StorageCipher;
use appa_eventlog::{Backend, DeploymentName, LogStore};

const POLICY_V1: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "fetch"
parameters = { type = "object", properties = { step = { type = "integer" }, note = { type = "string" } } }
delta = {}

[policy.deployment]
context_control = true

[externals]
timeout_ms = 2000
max_body_bytes = 65536
"#;

const POLICY_V2: &str = r#"
[policy]
version = 2

[[policy.tool]]
name = "fetch"
parameters = { type = "object", properties = { step = { type = "integer" }, note = { type = "string" } } }
delta = {}

[[policy.tool]]
name = "summarize"
parameters = { type = "object", properties = { step = { type = "integer" } } }
delta = {}

[policy.deployment]
context_control = true

[externals]
timeout_ms = 2000
max_body_bytes = 65536
"#;

fn config_from(toml_text: &str) -> Config {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("appa.toml");
    std::fs::write(&path, toml_text).expect("policy writes");
    Config::load(&path).expect("policy validates")
}

fn fetch_call(step: i64, note: &str) -> ProposedCall {
    ProposedCall {
        tool: "fetch".to_owned(),
        arguments: serde_json::value::to_raw_value(&serde_json::json!({ "step": step, "note": note }))
            .expect("call serializes"),
        cwd: None,
    }
}

fn open_pg_store(url: &str, cache_bytes: usize) -> Arc<LogStore> {
    Arc::new(
        LogStore::open_with_cache_budget(
            Backend::Postgres {
                url: url.to_owned(),
                max_connections: NonZeroUsize::new(2).expect("non-zero pool"),
            },
            cache_bytes,
        )
        .expect("PostgreSQL store opens"),
    )
}

fn cleanup_root(store: &LogStore, root: &TrajectoryId) {
    let key = root.0.clone();
    store
        .lease()
        .expect("lease")
        .postgres()
        .expect("postgres handle")
        .with_client(move |client| {
            let _ = client.execute("DELETE FROM openappa_view_checkpoints WHERE root = $1", &[&key]);
            client.execute("DELETE FROM openappa_events WHERE root = $1", &[&key])?;
            client.execute("DELETE FROM openappa_roots WHERE root = $1", &[&key])?;
            Ok(())
        })
        .expect("cleanup succeeds");
}

async fn run_fetch_turn(runtime: &Runtime, root: &TrajectoryId, step: i64, note: &str, output: &str) {
    let call_id = format!("call-{step}");
    let session = runtime.session(root, root).expect("session attaches");
    let decision = session
        .on_tool_call_identified(fetch_call(step, note), Some(call_id.clone()), None, None)
        .await
        .expect("tool call succeeds");
    assert!(
        matches!(decision, ToolCallDecision::Allow { .. }),
        "expected Allow, got {decision:?}"
    );
    let outcome = session
        .on_tool_result_identified(
            fetch_call(step, note),
            Some(call_id),
            ToolOutcome::Success {
                body: OutcomeBody::Available(output.to_owned()),
            },
        )
        .await
        .expect("tool result succeeds");
    assert_eq!(outcome, ToolResultDecision::Keep);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires OPENAPPA_TEST_DATABASE_URL and host migrations"]
async fn postgres_cold_pod_hydrates_from_checkpoint_with_zero_full_replays_and_zero_inline_outputs() {
    let url = std::env::var("OPENAPPA_TEST_DATABASE_URL").expect("OPENAPPA_TEST_DATABASE_URL");
    let unique = tempfile::tempdir().expect("unique dir");
    let root = TrajectoryId(format!("pg-ckpt-plain:{}", unique.path().display()));
    let line = DeploymentName::new(root.0.clone());

    // Pod A writes 7 completed calls (1 opening + 14 batches = 15 batches) with interval = 4,
    // so checkpoints land at basis 4, 8, 12, plus an open in-flight call at batch 15 (basis = 16 -> Wait: 16 hits 16 if interval=4, so use interval=5: checkpoints at 5, 10, 15, plus open call at batch 16!).
    let store_a = open_pg_store(&url, 64 * 1024 * 1024);
    let pod_a =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&store_a), line.clone()).expect("pod A opens");
    pod_a.set_checkpoint_interval(NonZeroU64::new(5).unwrap());
    pod_a.create_session(root.clone(), None).expect("root session creates");

    let small_secret = "SMALL_INLINE_TOOL_OUTPUT_SECRET_8821";
    let large_secret = format!("LARGE_DETACHED_TOOL_OUTPUT_SECRET_{}", "W".repeat(5500));

    for step in 0..7 {
        let out = if step % 2 == 0 {
            small_secret
        } else {
            large_secret.as_str()
        };
        run_fetch_turn(&pod_a, &root, step, "pod-a-note", out).await;
    }
    // Leave an in-flight call open in the tail AFTER the basis=15 checkpoint (at seq=15, basis=16).
    let inflight_session = pod_a.session(&root, &root).expect("pod A session");
    let inflight_decision = inflight_session
        .on_tool_call_identified(
            fetch_call(99, "inflight-across-pod-restart"),
            Some("call-inflight".to_owned()),
            None,
            None,
        )
        .await
        .expect("inflight call opens");
    assert!(matches!(inflight_decision, ToolCallDecision::Allow { .. }));

    // Inspect `openappa_view_checkpoints` directly: 1 row at basis_seq = 15, zero tool output bytes!
    let root_key = root.0.clone();
    let (basis_seq, version, raw_payload) = store_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            let rows = client.query(
                "SELECT basis_seq, engine_version, payload FROM openappa_view_checkpoints WHERE root = $1",
                &[&root_key],
            )?;
            assert_eq!(rows.len(), 1, "at most one checkpoint row per root");
            Ok((
                rows[0].get::<_, i64>(0),
                rows[0].get::<_, String>(1),
                rows[0].get::<_, Vec<u8>>(2),
            ))
        })
        .expect("checkpoint query succeeds");
    assert_eq!(basis_seq, 15);
    assert_eq!(version, appa_eventlog::checkpoint::checkpoint_version());

    let mut decompressed = String::new();
    flate2::read::ZlibDecoder::new(raw_payload.as_slice())
        .read_to_string(&mut decompressed)
        .expect("plain checkpoint payload is valid zlib JSON");
    assert!(
        !decompressed.contains(small_secret),
        "small (< 4 KiB) tool outputs must be detached from persisted checkpoints"
    );
    assert!(
        !decompressed.contains("LARGE_DETACHED_TOOL_OUTPUT_SECRET_"),
        "large (>= 4 KiB) tool outputs must be detached from persisted checkpoints"
    );

    // Cold Pod B (fresh store + fresh runtime, even with L1 cache budget = 0 AND normal budget)
    // settles the in-flight call across a published v2 policy revision with ZERO Fact-0 replays!
    let store_b = open_pg_store(&url, 64 * 1024 * 1024);
    let pod_b = Runtime::open_with_store_on(config_from(POLICY_V2), Arc::clone(&store_b), line.clone())
        .expect("pod B opens with v2 policy");
    pod_b.set_checkpoint_interval(NonZeroU64::new(5).unwrap());
    assert_eq!(pod_b.full_replays(), 0);

    let session_b = pod_b.session(&root, &root).expect("pod B attaches cold");
    let closed_inflight = session_b
        .on_tool_result_identified(
            fetch_call(99, "inflight-across-pod-restart"),
            Some("call-inflight".to_owned()),
            ToolOutcome::Success {
                body: OutcomeBody::Available("settled-on-cold-pod-b".to_owned()),
            },
        )
        .await
        .expect("cold pod B settles in-flight call");
    assert_eq!(closed_inflight, ToolResultDecision::Keep);
    assert_eq!(
        pod_b.full_replays(),
        0,
        "cold pod B must hydrate from openappa_view_checkpoints + tail without Fact-0 replay"
    );

    // Also verify zero-budget cold pod C (`cache_bytes = 0`) hydrates with `full_replays == 0`!
    let store_c = open_pg_store(&url, 0);
    let pod_c = Runtime::open_with_store_on(config_from(POLICY_V2), Arc::clone(&store_c), line)
        .expect("zero-cache pod C opens");
    pod_c.set_checkpoint_interval(NonZeroU64::new(5).unwrap());
    run_fetch_turn(&pod_c, &root, 100, "pod-c-zero-l1", "pod-c-result").await;
    assert_eq!(
        pod_c.full_replays(),
        0,
        "zero-L1-budget pod C must hydrate every step from checkpoint + tail with zero Fact-0 replays"
    );

    cleanup_root(&store_a, &root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires OPENAPPA_TEST_DATABASE_URL and host migrations"]
async fn postgres_encrypted_checkpoints_authenticate_under_conversation_key_and_fail_closed_on_tamper() {
    let url = std::env::var("OPENAPPA_TEST_DATABASE_URL").expect("OPENAPPA_TEST_DATABASE_URL");
    let unique = tempfile::tempdir().expect("unique dir");
    let root = TrajectoryId(format!("pg-ckpt-enc:{}", unique.path().display()));
    let line = DeploymentName::new(root.0.clone());

    let dek = [0x42u8; 32];
    let scope = "org-alpha:conversation-secret".to_owned();
    let cipher = StorageCipher::encrypted(&dek, scope.clone()).expect("valid cipher");

    let base_a = open_pg_store(&url, 64 * 1024 * 1024);
    base_a.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let enc_store_a = Arc::new(base_a.encrypted_view(cipher.clone()).expect("encrypted view"));
    let base_pod_a =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&base_a), line.clone()).expect("pod A opens");
    let pod_a = base_pod_a.on(Arc::clone(&enc_store_a));

    pod_a
        .create_session(root.clone(), None)
        .expect("encrypted root creates");
    let sensitive_arg = "CONFIDENTIAL_ARGUMENT_MARKER_5510";
    let sensitive_out = "CONFIDENTIAL_OUTPUT_MARKER_9910";
    for step in 0..3 {
        run_fetch_turn(&pod_a, &root, step, sensitive_arg, sensitive_out).await;
    }

    // 1 opening + 6 batches = 7 batches -> checkpoint written at basis_seq = 4.
    let root_key = root.0.clone();
    let payload: Vec<u8> = base_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            let row = client.query_one(
                "SELECT payload FROM openappa_view_checkpoints WHERE root = $1",
                &[&root_key],
            )?;
            Ok(row.get(0))
        })
        .expect("encrypted checkpoint row exists");
    assert!(
        payload.starts_with(b"\0appa-storage-v1\0"),
        "encrypted session checkpoint must carry StorageCipher magic header"
    );
    for needle in [
        sensitive_arg.as_bytes(),
        sensitive_out.as_bytes(),
        b"fetch",
        root.0.as_bytes(),
    ] {
        assert!(
            !payload.windows(needle.len()).any(|window| window == needle),
            "encrypted checkpoint leaked plaintext bytes"
        );
    }

    // Cold Pod B with matching key + scope hydrates with `full_replays == 0`.
    let base_b = open_pg_store(&url, 64 * 1024 * 1024);
    base_b.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let base_pod_b =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&base_b), line.clone()).expect("pod B opens");
    let pod_b = base_pod_b.on(Arc::new(base_b.encrypted_view(cipher.clone()).unwrap()));
    run_fetch_turn(&pod_b, &root, 10, sensitive_arg, sensitive_out).await;
    assert_eq!(pod_b.full_replays(), 0);

    // Cold Pod with missing key (Plain), wrong key, or wrong scope MUST fail closed!
    for bad_cipher in [
        StorageCipher::Plain,
        StorageCipher::encrypted(&[0x99u8; 32], scope.clone()).unwrap(),
        StorageCipher::encrypted(&dek, "org-alpha:other-conversation".to_owned()).unwrap(),
    ] {
        let cold_base = open_pg_store(&url, 64 * 1024 * 1024);
        let cold_runtime = Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&cold_base), line.clone())
            .expect("cold runtime opens")
            .on(Arc::new(cold_base.encrypted_view(bad_cipher).unwrap()));
        let cold_session = cold_runtime.session(&root, &root).expect("handle builds");
        let err = cold_session
            .on_tool_call_identified(fetch_call(20, "probe"), Some("probe-call".to_owned()), None, None)
            .await;
        assert!(err.is_err(), "mismatched cipher must refuse cold checkpoint read");
    }

    // Tampering checkpoint ciphertext (even while forging `engine_version` to look like an old version!)
    // MUST still fail authentication rather than silently falling back to `seq = 0`.
    let root_tamper = root.0.clone();
    let mut tampered = payload.clone();
    let last_idx = tampered.len() - 1;
    tampered[last_idx] ^= 0x01;
    base_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            client.execute(
                "UPDATE openappa_view_checkpoints SET engine_version = 'appa-checkpoint-v1:0.0.0:forged', payload = $2 WHERE root = $1",
                &[&root_tamper, &tampered],
            )?;
            Ok(())
        })
        .expect("tamper update");

    let verify_base = open_pg_store(&url, 64 * 1024 * 1024);
    let verify_pod = Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&verify_base), line)
        .expect("verify pod opens")
        .on(Arc::new(verify_base.encrypted_view(cipher).unwrap()));
    let verify_session = verify_pod.session(&root, &root).expect("handle");
    let tampered_res = verify_session
        .on_tool_call_identified(
            fetch_call(30, "after-tamper"),
            Some("tamper-call".to_owned()),
            None,
            None,
        )
        .await;
    assert!(
        tampered_res.is_err(),
        "tampered checkpoint ciphertext must fail authentication even when engine_version differs"
    );

    cleanup_root(&base_a, &root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires OPENAPPA_TEST_DATABASE_URL and host migrations"]
async fn postgres_stale_engine_version_and_pre_migration_schema_fall_back_cleanly() {
    let url = std::env::var("OPENAPPA_TEST_DATABASE_URL").expect("OPENAPPA_TEST_DATABASE_URL");
    let unique = tempfile::tempdir().expect("unique dir");
    let root = TrajectoryId(format!("pg-ckpt-upgrade:{}", unique.path().display()));
    let line = DeploymentName::new(root.0.clone());

    let store_a = open_pg_store(&url, 64 * 1024 * 1024);
    store_a.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let pod_a =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&store_a), line.clone()).expect("pod A opens");
    pod_a.create_session(root.clone(), None).expect("root creates");
    for step in 0..3 {
        run_fetch_turn(&pod_a, &root, step, "v1-pod", "ok").await;
    }

    // Simulate an older OpenAPPA release having written a checkpoint under an older `engine_version`.
    let root_key = root.0.clone();
    store_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            client.execute(
                "UPDATE openappa_view_checkpoints SET engine_version = 'appa-checkpoint-v1:0.48.0:olderbuild' WHERE root = $1",
                &[&root_key],
            )?;
            Ok(())
        })
        .expect("simulate older engine_version");

    // Cold Pod B treats the older `engine_version` as a soft miss, replays once from Fact 0,
    // and self-warms `openappa_view_checkpoints` to the current `engine_version` on commit!
    let store_b = open_pg_store(&url, 64 * 1024 * 1024);
    store_b.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let pod_b =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&store_b), line.clone()).expect("pod B opens");
    run_fetch_turn(&pod_b, &root, 3, "upgrade-self-warm", "ok").await;
    assert_eq!(pod_b.full_replays(), 1, "one-time Fact-0 fallback on version upgrade");

    // Cold Pod C now sees the self-warmed checkpoint at the current `engine_version` -> `full_replays == 0`!
    let store_c = open_pg_store(&url, 64 * 1024 * 1024);
    store_c.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let pod_c =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&store_c), line.clone()).expect("pod C opens");
    run_fetch_turn(&pod_c, &root, 4, "warm-after-upgrade", "ok").await;
    assert_eq!(
        pod_c.full_replays(),
        0,
        "self-warmed checkpoint prevents subsequent cold pods from replaying Fact 0"
    );

    // Clear the stored checkpoint row, publish POLICY_V2 (revision 2) ahead of the family's
    // revision-1 log stamp, and run a no-append repeat decision on a zero-budget pod (`cache_bytes = 0`):
    // `durable_view` must rebuild and persist the uncrossed revision-1 checkpoint instead of
    // returning the revision-2 crossed working view.
    let clear_key = root.0.clone();
    store_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            client.execute("DELETE FROM openappa_view_checkpoints WHERE root = $1", &[&clear_key])?;
            Ok(())
        })
        .expect("clear checkpoint before revision-crossed no-append read");
    let store_no_append = open_pg_store(&url, 0);
    store_no_append.set_checkpoint_interval(NonZeroU64::new(4).unwrap());
    let pod_v2_no_append = Runtime::open_with_store_on(config_from(POLICY_V2), Arc::clone(&store_no_append), line)
        .expect("pod opens with v2 policy");
    let replay_session = pod_v2_no_append.session(&root, &root).expect("session attaches");
    let repeated = replay_session
        .on_tool_call_identified(
            fetch_call(4, "warm-after-upgrade"),
            Some("call-4".to_owned()),
            None,
            None,
        )
        .await
        .expect("repeat tool call succeeds without appending");
    assert!(matches!(repeated, ToolCallDecision::Allow { .. }));
    let check_key = root.0.clone();
    let (saved_basis, saved_rev): (i64, Option<i64>) = store_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            let row = client.query_one(
                "SELECT basis_seq, policy_revision FROM openappa_view_checkpoints WHERE root = $1",
                &[&check_key],
            )?;
            Ok((row.get(0), row.get(1)))
        })
        .expect("no-append decision after policy publish persisted durable checkpoint");
    assert_eq!(saved_basis, 11);
    assert_eq!(saved_rev, Some(1));

    cleanup_root(&store_a, &root);

    // Now test zero-downtime rolling deploy BEFORE `openappa_view_checkpoints` migration runs:
    // create an isolated Postgres schema with all core tables EXCEPT `openappa_view_checkpoints`,
    // run turns past `checkpoint_interval`, then apply the migration live and verify checkpoints start landing!
    let rolling_schema = format!(
        "ckpt_roll_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let ddl = include_str!("../../../../appa-eventlog/tests/fixtures/host_schema.sql");
    let (pre_migration_ddl, checkpoint_table_ddl) = ddl
        .split_once("CREATE TABLE openappa_view_checkpoints")
        .expect("host_schema.sql defines openappa_view_checkpoints");
    let checkpoint_table_ddl = format!("CREATE TABLE openappa_view_checkpoints{checkpoint_table_ddl}");

    {
        let schema_create = rolling_schema.clone();
        let pre_ddl = pre_migration_ddl.to_owned();
        store_a
            .lease()
            .expect("lease")
            .postgres()
            .expect("pg")
            .with_client(move |client| {
                client.batch_execute(&format!(
                    "CREATE SCHEMA \"{schema_create}\"; SET search_path TO \"{schema_create}\"; {pre_ddl}"
                ))?;
                client.batch_execute("SET search_path TO public")?;
                Ok(())
            })
            .expect("pre-migration schema created");
    }

    let sep = if url.contains('?') { '&' } else { '?' };
    let rolling_url = format!("{url}{sep}options=-c%20search_path%3D{rolling_schema}");
    let rolling_root = TrajectoryId("rolling-root".to_owned());
    let rolling_line = DeploymentName::new("rolling-line");

    let rolling_store = open_pg_store(&rolling_url, 0);
    rolling_store.set_checkpoint_interval(NonZeroU64::new(3).unwrap());
    let rolling_pod =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&rolling_store), rolling_line.clone())
            .expect("pod opens before checkpoint migration exists");
    rolling_pod
        .create_session(rolling_root.clone(), None)
        .expect("session opens before migration");
    // 1 opening + step 0 (call + result) reaches basis = 3, triggering one pre-migration probe
    // that records attempted basis = 3 even with a zero-byte LogCache budget.
    run_fetch_turn(&rolling_pod, &rolling_root, 0, "pre-migration", "ok").await;
    let log_at_3 = rolling_store.log(&rolling_root).expect("log at basis 3");
    assert_eq!(log_at_3.basis(), 3);
    assert!(
        !rolling_store.should_checkpoint(&log_at_3, 4) && !rolling_store.should_checkpoint(&log_at_3, 5),
        "missing table attempt at basis 3 must back off until basis 6 instead of retrying every event"
    );
    assert!(rolling_store.should_checkpoint(&log_at_3, 6));
    for step in 1..3 {
        run_fetch_turn(&rolling_pod, &rolling_root, step, "pre-migration", "ok").await;
    }

    // Apply `CREATE TABLE openappa_view_checkpoints` live while `rolling_pod` is running!
    {
        let schema_mig = rolling_schema.clone();
        let ckpt_ddl = checkpoint_table_ddl.clone();
        store_a
            .lease()
            .expect("lease")
            .postgres()
            .expect("pg")
            .with_client(move |client| {
                client.batch_execute(&format!("SET search_path TO \"{schema_mig}\"; {ckpt_ddl}"))?;
                client.batch_execute("SET search_path TO public")?;
                Ok(())
            })
            .expect("live checkpoint migration applied");
    }

    // Next turn on `rolling_pod` (reaching basis = 9, 3 batches past attempt at 6) detects the new table live and writes a checkpoint!
    run_fetch_turn(&rolling_pod, &rolling_root, 3, "post-migration", "ok").await;

    let cold_rolling_store = open_pg_store(&rolling_url, 64 * 1024 * 1024);
    let cold_rolling_pod = Runtime::open_with_store_on(
        config_from(POLICY_V1),
        Arc::clone(&cold_rolling_store),
        rolling_line.clone(),
    )
    .expect("cold pod opens after migration");
    run_fetch_turn(&cold_rolling_pod, &rolling_root, 4, "cold-post-migration", "ok").await;
    assert_eq!(
        cold_rolling_pod.full_replays(),
        0,
        "checkpoint written immediately after live migration hydrates cold pods with zero Fact-0 replays"
    );

    // Simulate a rolled-back migration (`DROP TABLE`) after `cold_rolling_pod` latched `checkpoints_table_ready = true`,
    // followed by a broken `openappa_view_checkpoints` relation where `to_regclass` is non-null, `SELECT` errors,
    // and `INSERT` errors: reads inside `PostgresStep` must roll back their savepoint and fall back to event replay,
    // and failed writes must advance the attempt marker instead of retrying on every event.
    {
        let schema_break = rolling_schema.clone();
        store_a
            .lease()
            .expect("lease")
            .postgres()
            .expect("pg")
            .with_client(move |client| {
                client.batch_execute(&format!(
                    "SET search_path TO \"{schema_break}\";
                     DROP TABLE openappa_view_checkpoints;
                     SET search_path TO public"
                ))?;
                Ok(())
            })
            .expect("drop checkpoint table");
    }
    cold_rolling_store.set_checkpoint_interval(NonZeroU64::new(3).unwrap());
    let dropped_store = open_pg_store(&rolling_url, 0);
    dropped_store.set_checkpoint_interval(NonZeroU64::new(3).unwrap());
    let dropped_pod =
        Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&dropped_store), rolling_line.clone())
            .expect("pod opens after table drop");
    run_fetch_turn(&cold_rolling_pod, &rolling_root, 5, "after-drop-latched", "ok").await;
    run_fetch_turn(&dropped_pod, &rolling_root, 6, "after-drop-cold", "ok").await;

    {
        let schema_view = rolling_schema.clone();
        store_a
            .lease()
            .expect("lease")
            .postgres()
            .expect("pg")
            .with_client(move |client| {
                client.batch_execute(&format!(
                    "SET search_path TO \"{schema_view}\";
                     CREATE VIEW openappa_view_checkpoints AS
                     SELECT NULL::text AS root,
                            (1 / 0)::bigint AS basis_seq,
                            NULL::text AS engine_version,
                            NULL::bigint AS policy_revision,
                            NULL::bytea AS payload,
                            now() AS updated_at;
                     SET search_path TO public"
                ))?;
                Ok(())
            })
            .expect("install broken checkpoint view");
    }
    let broken_store = open_pg_store(&rolling_url, 0);
    broken_store.set_checkpoint_interval(NonZeroU64::new(3).unwrap());
    let broken_pod = Runtime::open_with_store_on(config_from(POLICY_V1), Arc::clone(&broken_store), rolling_line)
        .expect("pod opens with broken checkpoint relation");
    run_fetch_turn(&broken_pod, &rolling_root, 7, "broken-select-and-insert", "ok").await;
    assert!(
        broken_pod.full_replays() >= 1,
        "failing checkpoint SELECT must fall back cleanly to event replay"
    );
    let log_after_failed_write = broken_store.log(&rolling_root).expect("log reads via fallback");
    assert!(
        !broken_store.should_checkpoint(&log_after_failed_write, log_after_failed_write.basis() + 1),
        "failed checkpoint write must advance attempt basis and wait for the next interval"
    );

    // Also verify a cold `LogStore::log` read on a leased store inside a host-opened `BEGIN`
    // transaction recovers via savepoint when `openappa_view_checkpoints` fails `SELECT`, leaving
    // the surrounding host transaction healthy for subsequent SQL and `COMMIT`.
    let leased_broken_store = open_pg_store(&rolling_url, 0);
    let leased = leased_broken_store.lease().expect("leased store");
    let pg_handle = leased.postgres().expect("leased postgres");
    pg_handle
        .with_client(|client| {
            client.batch_execute("BEGIN")?;
            Ok(())
        })
        .expect("host opens transaction on lease");
    let replayed_in_host_tx = leased
        .log(&rolling_root)
        .expect("cold leased log read inside host BEGIN must recover via savepoint and replay events");
    assert_eq!(replayed_in_host_tx.basis(), log_after_failed_write.basis());
    let still_healthy: i32 = pg_handle
        .with_client(|client| {
            let value: i32 = client.query_one("SELECT 42", &[])?.get(0);
            client.batch_execute("COMMIT")?;
            Ok(value)
        })
        .expect("subsequent host SQL and COMMIT succeed on the same transaction");
    assert_eq!(still_healthy, 42);
    drop(leased);
    drop(leased_broken_store);

    drop(broken_pod);
    drop(broken_store);
    drop(dropped_pod);
    drop(dropped_store);
    drop(cold_rolling_pod);
    drop(cold_rolling_store);
    drop(rolling_pod);
    drop(rolling_store);
    store_a
        .lease()
        .expect("lease")
        .postgres()
        .expect("pg")
        .with_client(move |client| {
            client.batch_execute(&format!("DROP SCHEMA \"{rolling_schema}\" CASCADE"))?;
            Ok(())
        })
        .expect("rolling test schema cleaned up");
}
