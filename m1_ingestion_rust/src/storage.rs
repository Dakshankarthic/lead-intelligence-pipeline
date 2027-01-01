use std::path::Path;

use chrono::Utc;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};

use crate::error::IngestError;
use crate::models::{RawRecord, RunTelemetry};

#[derive(Debug, Clone, Copy)]
pub struct BaselineStats {
    pub prior_runs: i64,
    pub avg_pulled: f64,
    pub avg_null_rate: f64,
}

pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    /// Opens (or creates) a SQLite database configured in WAL mode and initializes schema.
    pub async fn connect(db_path: &Path) -> Result<Self, IngestError> {
        let opts = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;

        let store = Self { pool };
        store.init_schema().await?;
        Ok(store)
    }

    async fn init_schema(&self) -> Result<(), IngestError> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS raw_records (
                record_id    TEXT PRIMARY KEY,
                source       TEXT NOT NULL,
                raw_text     TEXT NOT NULL,
                company_hint TEXT,
                address      TEXT,
                content_hash TEXT NOT NULL UNIQUE,
                fetched_at   TEXT NOT NULL
            );
            "#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS ingestion_runs (
                run_id             TEXT PRIMARY KEY,
                source             TEXT NOT NULL,
                pulled             INTEGER NOT NULL,
                inserted           INTEGER NOT NULL,
                skipped_duplicates INTEGER NOT NULL,
                malformed          INTEGER NOT NULL,
                null_rate          REAL NOT NULL,
                ran_at             TEXT NOT NULL
            );
            "#,
        )
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Inserts a batch of records inside a single SQLite transaction.
    /// Duplicates (matching either `record_id` or `content_hash`) are safely ignored.
    /// Returns `(inserted_count, skipped_duplicate_count)`.
    pub async fn upsert_batch(&self, records: &[RawRecord]) -> Result<(usize, usize), IngestError> {
        let mut tx = self.pool.begin().await?;
        let mut inserted = 0usize;
        let mut skipped = 0usize;

        for rec in records {
            let res = sqlx::query(
                r#"
                INSERT OR IGNORE INTO raw_records
                    (record_id, source, raw_text, company_hint, address, content_hash, fetched_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )
            .bind(&rec.record_id)
            .bind(&rec.source)
            .bind(&rec.raw_text)
            .bind(&rec.company_hint)
            .bind(&rec.address)
            .bind(&rec.content_hash)
            .bind(rec.fetched_at.to_rfc3339())
            .execute(&mut *tx)
            .await?;

            if res.rows_affected() == 1 {
                inserted += 1;
            } else {
                skipped += 1;
            }
        }

        tx.commit().await?;
        Ok((inserted, skipped))
    }

    /// Fetches rolling 7-day baseline averages for a source prior to the current run.
    pub async fn fetch_7day_baseline(&self, source: &str) -> Result<BaselineStats, IngestError> {
        let cutoff = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        let row = sqlx::query(
            r#"
            SELECT
                COUNT(*) AS prior_runs,
                COALESCE(AVG(CAST(pulled AS REAL)), 0.0) AS avg_pulled,
                COALESCE(AVG(null_rate), 0.0) AS avg_null_rate
            FROM ingestion_runs
            WHERE source = ?1 AND ran_at >= ?2
            "#,
        )
        .bind(source)
        .bind(cutoff)
        .fetch_one(&self.pool)
        .await?;

        Ok(BaselineStats {
            prior_runs: row.get("prior_runs"),
            avg_pulled: row.get("avg_pulled"),
            avg_null_rate: row.get("avg_null_rate"),
        })
    }

    /// Records run telemetry into `ingestion_runs` for future rolling-baseline checks.
    pub async fn record_run(&self, telemetry: &RunTelemetry) -> Result<(), IngestError> {
        sqlx::query(
            r#"
            INSERT INTO ingestion_runs
                (run_id, source, pulled, inserted, skipped_duplicates, malformed, null_rate, ran_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            "#,
        )
        .bind(&telemetry.run_id)
        .bind(&telemetry.source)
        .bind(telemetry.pulled as i64)
        .bind(telemetry.inserted as i64)
        .bind(telemetry.skipped_duplicates as i64)
        .bind(telemetry.malformed as i64)
        .bind(telemetry.null_rate)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Returns total unique records stored in `raw_records`.
    pub async fn total_records(&self) -> Result<i64, IngestError> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt FROM raw_records")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.get("cnt"))
    }
}
