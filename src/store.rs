use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use thiserror::Error;

use crate::job::{Job, JobResult, JobStatus};

const MAX_CONNECTIONS: u32 = 5;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const CREATE_JOBS_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'processing', 'done', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    result TEXT,
    last_error TEXT,
    next_attempt_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
)
"#;

const CREATE_JOBS_INDEX_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_jobs_status_next_attempt_at
    ON jobs (status, next_attempt_at, created_at, id)
"#;

#[derive(Debug, Clone)]
pub struct JobStore {
    pool: SqlitePool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    pub job: Job,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredJob {
    pub id: String,
    pub payload: Value,
    pub status: JobStatus,
    pub attempts: u32,
    pub result: Option<JobResult>,
    pub last_error: Option<String>,
    pub next_attempt_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusCounts {
    pub pending: u64,
    pub processing: u64,
    pub done: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub requeued: u64,
    pub failed: u64,
    pub failed_job_ids: Vec<String>,
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("failed to serialize or parse job JSON: {0}")]
    Payload(#[from] serde_json::Error),

    #[error("cannot transition job '{id}' to {target:?}: job not found or not in processing state")]
    InvalidTransition { id: String, target: JobStatus },

    #[error("corrupt database value for {field}: {value}")]
    CorruptData { field: &'static str, value: String },
}

impl JobStore {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path.as_ref())
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(BUSY_TIMEOUT);

        let pool = SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .connect_with(options)
            .await?;

        sqlx::query(CREATE_JOBS_TABLE_SQL).execute(&pool).await?;
        ensure_result_column(&pool).await?;
        sqlx::query(CREATE_JOBS_INDEX_SQL).execute(&pool).await?;

        Ok(Self { pool })
    }

    pub async fn enqueue(&self, job: &Job) -> Result<bool, StoreError> {
        let payload = serde_json::to_string(&job.payload)?;
        let now = now_unix_ms();

        let result = sqlx::query(
            r#"
            INSERT OR IGNORE INTO jobs (
                id, payload, status, attempts, result, last_error, next_attempt_at, created_at, updated_at
            )
            VALUES (?1, ?2, 'pending', 0, NULL, NULL, ?3, ?3, ?3)
            "#,
        )
        .bind(&job.id)
        .bind(&payload)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(result.rows_affected() == 1)
    }

    pub async fn claim_next(&self, now: i64) -> Result<Option<ClaimedJob>, StoreError> {
        let maybe_row = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'processing',
                attempts = attempts + 1,
                updated_at = ?1
            WHERE id = (
                SELECT id
                FROM jobs
                WHERE status = 'pending'
                  AND next_attempt_at <= ?1
                ORDER BY next_attempt_at ASC, created_at ASC, id ASC
                LIMIT 1
            )
            RETURNING id, payload, attempts
            "#,
        )
        .bind(now)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = maybe_row else {
            return Ok(None);
        };

        let id: String = row.try_get("id")?;
        let raw_payload: String = row.try_get("payload")?;
        let attempts_i64: i64 = row.try_get("attempts")?;

        let payload = serde_json::from_str(&raw_payload)?;
        let attempts = u32::try_from(attempts_i64).map_err(|_| StoreError::CorruptData {
            field: "attempts",
            value: attempts_i64.to_string(),
        })?;

        Ok(Some(ClaimedJob {
            job: Job { id, payload },
            attempts,
        }))
    }

    pub async fn claim_next_from(
        &self,
        now: i64,
        allowed_ids: &[String],
    ) -> Result<Option<ClaimedJob>, StoreError> {
        if allowed_ids.is_empty() {
            return Ok(None);
        }
        let ids_json = serde_json::to_string(allowed_ids)?;
        let maybe_row = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'processing',
                attempts = attempts + 1,
                updated_at = ?1
            WHERE id = (
                SELECT id
                FROM jobs
                WHERE status = 'pending'
                  AND next_attempt_at <= ?1
                  AND id IN (SELECT value FROM json_each(?2))
                ORDER BY next_attempt_at ASC, created_at ASC, id ASC
                LIMIT 1
            )
            RETURNING id, payload, attempts
            "#,
        )
        .bind(now)
        .bind(&ids_json)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = maybe_row else {
            return Ok(None);
        };

        let id: String = row.try_get("id")?;
        let raw_payload: String = row.try_get("payload")?;
        let attempts_i64: i64 = row.try_get("attempts")?;

        let payload = serde_json::from_str(&raw_payload)?;
        let attempts = u32::try_from(attempts_i64).map_err(|_| StoreError::CorruptData {
            field: "attempts",
            value: attempts_i64.to_string(),
        })?;

        Ok(Some(ClaimedJob {
            job: Job { id, payload },
            attempts,
        }))
    }

    pub async fn mark_done(&self, id: &str, result: &JobResult) -> Result<(), StoreError> {
        let result_json = serde_json::to_string(result)?;
        let now = now_unix_ms();

        let update = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'done',
                result = ?1,
                updated_at = ?2
            WHERE id = ?3
              AND status = 'processing'
            "#,
        )
        .bind(&result_json)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;

        ensure_transitioned(update.rows_affected(), id, JobStatus::Done)
    }

    pub async fn mark_failed(&self, id: &str, error: &str) -> Result<(), StoreError> {
        let now = now_unix_ms();

        let result = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'failed',
                last_error = ?1,
                updated_at = ?2
            WHERE id = ?3
              AND status = 'processing'
            "#,
        )
        .bind(error)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;

        ensure_transitioned(result.rows_affected(), id, JobStatus::Failed)
    }

    pub async fn release_for_retry(
        &self,
        id: &str,
        error: &str,
        next_attempt_at: i64,
    ) -> Result<(), StoreError> {
        let now = now_unix_ms();

        let result = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'pending',
                last_error = ?1,
                next_attempt_at = ?2,
                updated_at = ?3
            WHERE id = ?4
              AND status = 'processing'
            "#,
        )
        .bind(error)
        .bind(next_attempt_at)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;

        ensure_transitioned(result.rows_affected(), id, JobStatus::Pending)
    }

    /// Returns a claimed-but-unsent job back to `pending` without consuming an attempt.
    pub async fn release_unstarted(&self, id: &str) -> Result<(), StoreError> {
        let now = now_unix_ms();

        let result = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'pending',
                attempts = MAX(attempts - 1, 0),
                next_attempt_at = ?1,
                updated_at = ?1
            WHERE id = ?2
              AND status = 'processing'
            "#,
        )
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;

        ensure_transitioned(result.rows_affected(), id, JobStatus::Pending)
    }

    pub async fn recover_interrupted(
        &self,
        max_retries: u32,
    ) -> Result<RecoveryReport, StoreError> {
        let max_attempts = i64::from(max_retries) + 1;
        let now = now_unix_ms();
        let exhausted_reason = "interrupted_max_attempts";

        let mut tx = self.pool.begin().await?;

        let requeued = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'pending',
                next_attempt_at = ?1,
                updated_at = ?1
            WHERE status = 'processing'
              AND attempts < ?2
            "#,
        )
        .bind(now)
        .bind(max_attempts)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        let failed_rows = sqlx::query(
            r#"
            UPDATE jobs
            SET status = 'failed',
                last_error = ?1,
                updated_at = ?2
            WHERE status = 'processing'
              AND attempts >= ?3
            RETURNING id
            "#,
        )
        .bind(exhausted_reason)
        .bind(now)
        .bind(max_attempts)
        .fetch_all(&mut *tx)
        .await?;

        let mut failed_job_ids = Vec::with_capacity(failed_rows.len());
        for row in failed_rows {
            failed_job_ids.push(row.try_get::<String, _>("id")?);
        }
        let failed = u64::try_from(failed_job_ids.len()).unwrap_or(u64::MAX);

        tx.commit().await?;

        Ok(RecoveryReport {
            requeued,
            failed,
            failed_job_ids,
        })
    }

    pub async fn next_pending_at(&self) -> Result<Option<i64>, StoreError> {
        let next_at: Option<i64> =
            sqlx::query_scalar("SELECT MIN(next_attempt_at) FROM jobs WHERE status = 'pending'")
                .fetch_one(&self.pool)
                .await?;
        Ok(next_at)
    }

    pub async fn next_pending_at_from(
        &self,
        allowed_ids: &[String],
    ) -> Result<Option<i64>, StoreError> {
        if allowed_ids.is_empty() {
            return Ok(None);
        }
        let ids_json = serde_json::to_string(allowed_ids)?;
        let next_at: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(next_attempt_at) FROM jobs WHERE status = 'pending' AND id IN (SELECT value FROM json_each(?1))",
        )
        .bind(&ids_json)
        .fetch_one(&self.pool)
        .await?;
        Ok(next_at)
    }

    pub async fn has_pending_not_in(&self, excluded_ids: &[String]) -> Result<bool, StoreError> {
        if excluded_ids.is_empty() {
            return Ok(self.next_pending_at().await?.is_some());
        }
        let ids_json = serde_json::to_string(excluded_ids)?;
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE status = 'pending' AND id NOT IN (SELECT value FROM json_each(?1)))",
        )
        .bind(&ids_json)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists != 0)
    }

    pub async fn get_job(&self, id: &str) -> Result<Option<StoredJob>, StoreError> {
        let maybe_row = sqlx::query(
            r#"
            SELECT id, payload, status, attempts, result, last_error, next_attempt_at
            FROM jobs
            WHERE id = ?1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = maybe_row else {
            return Ok(None);
        };

        let id: String = row.try_get("id")?;
        let payload_raw: String = row.try_get("payload")?;
        let status_raw: String = row.try_get("status")?;
        let attempts_i64: i64 = row.try_get("attempts")?;
        let result_raw: Option<String> = row.try_get("result")?;
        let last_error: Option<String> = row.try_get("last_error")?;
        let next_attempt_at: i64 = row.try_get("next_attempt_at")?;

        let payload = serde_json::from_str(&payload_raw)?;
        let status = parse_status(&status_raw)?;
        let attempts = u32::try_from(attempts_i64).map_err(|_| StoreError::CorruptData {
            field: "attempts",
            value: attempts_i64.to_string(),
        })?;
        let result = match result_raw {
            Some(json) => Some(serde_json::from_str(&json)?),
            None => None,
        };

        Ok(Some(StoredJob {
            id,
            payload,
            status,
            attempts,
            result,
            last_error,
            next_attempt_at,
        }))
    }

    pub async fn counts(&self) -> Result<StatusCounts, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT status, COUNT(*) AS count
            FROM jobs
            GROUP BY status
            "#,
        )
        .fetch_all(&self.pool)
        .await?;

        let mut counts = StatusCounts::default();
        for row in rows {
            let status_raw: String = row.try_get("status")?;
            let count_i64: i64 = row.try_get("count")?;
            let count = u64::try_from(count_i64).map_err(|_| StoreError::CorruptData {
                field: "count",
                value: count_i64.to_string(),
            })?;

            match parse_status(&status_raw)? {
                JobStatus::Pending => counts.pending = count,
                JobStatus::Processing => counts.processing = count,
                JobStatus::Done => counts.done = count,
                JobStatus::Failed => counts.failed = count,
            }
        }

        Ok(counts)
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

async fn ensure_result_column(pool: &SqlitePool) -> Result<(), StoreError> {
    let rows = sqlx::query("PRAGMA table_info(jobs)")
        .fetch_all(pool)
        .await?;

    let mut has_result = false;
    for row in rows {
        let name: String = row.try_get("name")?;
        if name == "result" {
            has_result = true;
            break;
        }
    }

    if !has_result {
        sqlx::query("ALTER TABLE jobs ADD COLUMN result TEXT")
            .execute(pool)
            .await?;
    }

    Ok(())
}

fn parse_status(raw: &str) -> Result<JobStatus, StoreError> {
    match raw {
        "pending" => Ok(JobStatus::Pending),
        "processing" => Ok(JobStatus::Processing),
        "done" => Ok(JobStatus::Done),
        "failed" => Ok(JobStatus::Failed),
        _ => Err(StoreError::CorruptData {
            field: "status",
            value: raw.to_string(),
        }),
    }
}

fn ensure_transitioned(rows_affected: u64, id: &str, target: JobStatus) -> Result<(), StoreError> {
    if rows_affected == 0 {
        return Err(StoreError::InvalidTransition {
            id: id.to_string(),
            target,
        });
    }
    Ok(())
}

pub(crate) fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;

    use crate::job::Decision;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn make_job(id: &str, value: i64) -> Job {
        Job {
            id: id.to_string(),
            payload: json!({ "v": value }),
        }
    }

    fn sample_result() -> JobResult {
        JobResult {
            decision: Decision::Match,
            match_confidence: 0.92,
            reason_codes: vec!["EXACT_NAME".to_string()],
        }
    }

    fn far_future_ms() -> i64 {
        now_unix_ms() + 86_400_000
    }

    async fn fetch_last_error(store: &JobStore, id: &str) -> Result<Option<String>, sqlx::Error> {
        let row = sqlx::query("SELECT last_error FROM jobs WHERE id = ?1")
            .bind(id)
            .fetch_one(&store.pool)
            .await?;
        row.try_get("last_error")
    }

    #[tokio::test]
    async fn pragmas_are_wal_full_and_busy_timeout() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let store = JobStore::open(&db_path).await?;

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&store.pool)
            .await?;
        let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
            .fetch_one(&store.pool)
            .await?;
        let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&store.pool)
            .await?;

        assert!(journal_mode.eq_ignore_ascii_case("wal"));
        assert_eq!(synchronous, 2);
        assert_eq!(busy_timeout, 5000);

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn upgrades_legacy_table_without_result_column() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("legacy.db");

        let options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(true);
        let raw_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        sqlx::query(
            r#"
            CREATE TABLE jobs (
                id TEXT PRIMARY KEY NOT NULL,
                payload TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending', 'processing', 'done', 'failed')),
                attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                last_error TEXT,
                next_attempt_at INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            )
            "#,
        )
        .execute(&raw_pool)
        .await?;
        raw_pool.close().await;

        let store = JobStore::open(&db_path).await?;
        store.enqueue(&make_job("legacy-1", 1)).await?;
        let claimed = store
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected legacy job")?;
        let expected = sample_result();
        store.mark_done(&claimed.job.id, &expected).await?;

        let stored = store
            .get_job("legacy-1")
            .await?
            .ok_or("expected stored legacy job")?;
        assert_eq!(stored.status, JobStatus::Done);
        assert_eq!(stored.result, Some(expected));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn duplicate_enqueue_is_ignored_and_never_resets() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let store = JobStore::open(&db_path).await?;

        assert!(store.enqueue(&make_job("j1", 1)).await?);
        assert!(!store.enqueue(&make_job("j1", 2)).await?);

        let claimed = store
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected job j1 to be claimed")?;
        assert_eq!(claimed.job.id, "j1");
        assert_eq!(claimed.job.payload, json!({ "v": 1 }));
        assert_eq!(claimed.attempts, 1);

        let expected = sample_result();
        store.mark_done("j1", &expected).await?;

        assert!(!store.enqueue(&make_job("j1", 3)).await?);
        assert_eq!(
            store.counts().await?,
            StatusCounts {
                done: 1,
                ..StatusCounts::default()
            }
        );
        assert_eq!(store.claim_next(far_future_ms()).await?, None);
        let stored = store.get_job("j1").await?.ok_or("expected stored job j1")?;
        assert_eq!(stored.result, Some(expected));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn done_job_not_claimed_after_reopening() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let expected = sample_result();

        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("j1", 1)).await?;
            let claimed = store
                .claim_next(far_future_ms())
                .await?
                .ok_or("expected job j1 to be claimed")?;
            assert_eq!(claimed.job.id, "j1");
            store.mark_done("j1", &expected).await?;
            store.close().await;
        }

        let reopened = JobStore::open(&db_path).await?;
        assert_eq!(reopened.claim_next(far_future_ms()).await?, None);
        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                done: 1,
                ..StatusCounts::default()
            }
        );
        let stored = reopened
            .get_job("j1")
            .await?
            .ok_or("expected stored job j1")?;
        assert_eq!(stored.result, Some(expected));
        reopened.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn crash_recovery_after_reopening() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");

        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("j1", 1)).await?;
            let claimed = store
                .claim_next(far_future_ms())
                .await?
                .ok_or("expected job j1 to be claimed")?;
            assert_eq!(claimed.attempts, 1);
            store.close().await;
        }

        let reopened = JobStore::open(&db_path).await?;
        let report = reopened.recover_interrupted(3).await?;
        assert_eq!(
            report,
            RecoveryReport {
                requeued: 1,
                failed: 0,
                failed_job_ids: Vec::new(),
            }
        );
        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                pending: 1,
                ..StatusCounts::default()
            }
        );

        let reclaimed = reopened
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected recovered job j1 to be claimed")?;
        assert_eq!(reclaimed.job.id, "j1");
        assert_eq!(reclaimed.attempts, 2);

        reopened.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn used_up_job_becomes_failed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");

        // max_retries = 1 allows 2 total attempts.
        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("j1", 1)).await?;
            let first = store
                .claim_next(far_future_ms())
                .await?
                .ok_or("expected first claim")?;
            assert_eq!(first.attempts, 1);
            assert_eq!(
                store.recover_interrupted(1).await?,
                RecoveryReport {
                    requeued: 1,
                    failed: 0,
                    failed_job_ids: Vec::new(),
                }
            );
            let second = store
                .claim_next(far_future_ms())
                .await?
                .ok_or("expected second claim")?;
            assert_eq!(second.attempts, 2);
            store.close().await;
        }

        let reopened = JobStore::open(&db_path).await?;
        assert_eq!(
            reopened.recover_interrupted(1).await?,
            RecoveryReport {
                requeued: 0,
                failed: 1,
                failed_job_ids: vec!["j1".to_string()],
            }
        );
        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                failed: 1,
                ..StatusCounts::default()
            }
        );
        let reason = fetch_last_error(&reopened, "j1")
            .await?
            .ok_or("expected failure reason")?;
        assert_eq!(reason, "interrupted_max_attempts");

        // max_retries = 0 allows 1 total attempt.
        reopened.enqueue(&make_job("j2", 2)).await?;
        let only = reopened
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected j2 claim")?;
        assert_eq!(only.attempts, 1);
        assert_eq!(
            reopened.recover_interrupted(0).await?,
            RecoveryReport {
                requeued: 0,
                failed: 1,
                failed_job_ids: vec!["j2".to_string()],
            }
        );
        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                failed: 2,
                ..StatusCounts::default()
            }
        );
        let reason2 = fetch_last_error(&reopened, "j2")
            .await?
            .ok_or("expected failure reason for j2")?;
        assert_eq!(reason2, "interrupted_max_attempts");

        reopened.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn delayed_job_not_claimed_early() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let store = JobStore::open(&db_path).await?;

        let now = now_unix_ms();
        let retry_at = now + 60_000;

        store.enqueue(&make_job("j1", 1)).await?;
        let first = store
            .claim_next(now + 1_000)
            .await?
            .ok_or("expected job j1 to be claimed")?;
        assert_eq!(first.attempts, 1);

        store.release_for_retry("j1", "http_429", retry_at).await?;

        assert_eq!(store.next_pending_at().await?, Some(retry_at));
        assert_eq!(store.claim_next(now).await?, None);
        assert_eq!(store.claim_next(retry_at - 1).await?, None);

        let second = store
            .claim_next(retry_at)
            .await?
            .ok_or("expected job j1 to be due at retry_at")?;
        assert_eq!(second.job.id, "j1");
        assert_eq!(second.attempts, 2);
        assert_eq!(store.next_pending_at().await?, None);

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_claims_never_return_the_same_job() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let store = JobStore::open(&db_path).await?;

        let total_jobs = 20usize;
        let total_tasks = 32usize;
        for i in 0..total_jobs {
            store
                .enqueue(&make_job(&format!("job-{i}"), i as i64))
                .await?;
        }

        let claim_time = far_future_ms();
        let mut handles = Vec::with_capacity(total_tasks);
        for _ in 0..total_tasks {
            let store_clone = store.clone();
            handles.push(tokio::spawn(async move {
                store_clone.claim_next(claim_time).await
            }));
        }

        let mut claimed_ids = Vec::new();
        let mut none_count = 0usize;
        for handle in handles {
            match handle.await?? {
                Some(claimed) => claimed_ids.push(claimed.job.id),
                None => none_count += 1,
            }
        }

        let unique_ids: HashSet<&str> = claimed_ids.iter().map(String::as_str).collect();
        assert_eq!(claimed_ids.len(), total_jobs);
        assert_eq!(unique_ids.len(), total_jobs);
        assert_eq!(none_count, total_tasks - total_jobs);
        assert_eq!(
            store.counts().await?,
            StatusCounts {
                processing: total_jobs as u64,
                ..StatusCounts::default()
            }
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn invalid_status_change_returns_error() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let store = JobStore::open(&db_path).await?;
        let retry_at = far_future_ms();
        let expected = sample_result();

        // Missing job
        assert!(matches!(
            store.mark_done("missing", &expected).await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store.mark_failed("missing", "http_500").await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store
                .release_for_retry("missing", "http_500", retry_at)
                .await,
            Err(StoreError::InvalidTransition { .. })
        ));

        // Pending job
        store.enqueue(&make_job("pending-job", 1)).await?;
        assert!(matches!(
            store.mark_done("pending-job", &expected).await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store.mark_failed("pending-job", "http_500").await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store
                .release_for_retry("pending-job", "http_500", retry_at)
                .await,
            Err(StoreError::InvalidTransition { .. })
        ));

        // Done job
        let claimed_done = store
            .claim_next(retry_at)
            .await?
            .ok_or("expected pending-job")?;
        store.mark_done(&claimed_done.job.id, &expected).await?;
        assert!(matches!(
            store.mark_done(&claimed_done.job.id, &expected).await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store.mark_failed(&claimed_done.job.id, "http_500").await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store
                .release_for_retry(&claimed_done.job.id, "http_500", retry_at)
                .await,
            Err(StoreError::InvalidTransition { .. })
        ));

        // Failed job
        store.enqueue(&make_job("failed-job", 2)).await?;
        let claimed_failed = store
            .claim_next(retry_at)
            .await?
            .ok_or("expected failed-job")?;
        store
            .mark_failed(&claimed_failed.job.id, "permanent_error")
            .await?;
        assert!(matches!(
            store.mark_done(&claimed_failed.job.id, &expected).await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store.mark_failed(&claimed_failed.job.id, "http_500").await,
            Err(StoreError::InvalidTransition { .. })
        ));
        assert!(matches!(
            store
                .release_for_retry(&claimed_failed.job.id, "http_500", retry_at)
                .await,
            Err(StoreError::InvalidTransition { .. })
        ));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn release_unstarted_restores_attempt_and_requires_processing() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;

        store.enqueue(&make_job("j1", 1)).await?;
        assert!(matches!(
            store.release_unstarted("j1").await,
            Err(StoreError::InvalidTransition { .. })
        ));

        let claimed = store
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected j1")?;
        assert_eq!(claimed.attempts, 1);

        store.release_unstarted("j1").await?;
        let stored = store.get_job("j1").await?.ok_or("expected j1")?;
        assert_eq!(stored.status, JobStatus::Pending);
        assert_eq!(stored.attempts, 0);

        let reclaimed = store
            .claim_next(far_future_ms())
            .await?
            .ok_or("expected j1 reclaimed")?;
        assert_eq!(reclaimed.attempts, 1);

        store.close().await;
        Ok(())
    }
}
