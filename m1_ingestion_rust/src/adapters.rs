use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use scraper::{Html, Selector};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::error::IngestError;
use crate::models::{InboundPayload, RawRecord};
use crate::normalize::build_raw_record;

/// Output of a source adapter fetch pass, preserving malformed line counts for telemetry.
#[derive(Debug, Default)]
pub struct FetchBatch {
    pub records: Vec<RawRecord>,
    pub malformed: usize,
}

/// Pluggable trait for any external or local ingestion feed.
#[async_trait]
pub trait SourceAdapter: Send + Sync {
    fn source_name(&self) -> &str;
    async fn fetch(&self) -> Result<FetchBatch, IngestError>;
}

/// Streaming line-by-line JSONL file adapter (bounded memory per line).
pub struct JsonlFileAdapter {
    source: String,
    path: PathBuf,
    max_records: usize,
}

impl JsonlFileAdapter {
    pub fn new(source: impl Into<String>, path: impl Into<PathBuf>, max_records: usize) -> Self {
        Self {
            source: source.into(),
            path: path.into(),
            max_records,
        }
    }
}

#[async_trait]
impl SourceAdapter for JsonlFileAdapter {
    fn source_name(&self) -> &str {
        &self.source
    }

    async fn fetch(&self) -> Result<FetchBatch, IngestError> {
        let file = File::open(&self.path).await?;
        let mut lines = BufReader::new(file).lines();
        let mut batch = FetchBatch::default();

        while let Some(line) = lines.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if batch.records.len() >= self.max_records {
                break;
            }
            match serde_json::from_str::<InboundPayload>(trimmed) {
                Ok(payload) => match build_raw_record(&self.source, payload) {
                    Some(rec) => batch.records.push(rec),
                    None => batch.malformed += 1,
                },
                Err(_) => batch.malformed += 1,
            }
        }
        Ok(batch)
    }
}

/// HTTP JSON array adapter with configurable request timeout.
pub struct HttpJsonAdapter {
    source: String,
    url: String,
    timeout: Duration,
    max_records: usize,
}

impl HttpJsonAdapter {
    pub fn new(
        source: impl Into<String>,
        url: impl Into<String>,
        timeout: Duration,
        max_records: usize,
    ) -> Self {
        Self {
            source: source.into(),
            url: url.into(),
            timeout,
            max_records,
        }
    }
}

#[async_trait]
impl SourceAdapter for HttpJsonAdapter {
    fn source_name(&self) -> &str {
        &self.source
    }

    async fn fetch(&self) -> Result<FetchBatch, IngestError> {
        let client = reqwest::Client::builder().timeout(self.timeout).build()?;
        let items: Vec<serde_json::Value> = client
            .get(&self.url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let mut batch = FetchBatch::default();

        for value in items.into_iter().take(self.max_records) {
            match serde_json::from_value::<InboundPayload>(value) {
                Ok(payload) => match build_raw_record(&self.source, payload) {
                    Some(rec) => batch.records.push(rec),
                    None => batch.malformed += 1,
                },
                Err(_) => batch.malformed += 1,
            }
        }
        Ok(batch)
    }
}

/// HTML card parser adapter (parses raw HTML string using a CSS selector).
/// Returns 0 records cleanly when HTML classes change, enabling the drift detector to fire.
pub struct HtmlPermitAdapter {
    source: String,
    html_body: String,
    card_selector: String,
}

impl HtmlPermitAdapter {
    pub fn new(
        source: impl Into<String>,
        html_body: impl Into<String>,
        card_selector: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            html_body: html_body.into(),
            card_selector: card_selector.into(),
        }
    }
}

#[async_trait]
impl SourceAdapter for HtmlPermitAdapter {
    fn source_name(&self) -> &str {
        &self.source
    }

    async fn fetch(&self) -> Result<FetchBatch, IngestError> {
        let selector = Selector::parse(&self.card_selector)
            .map_err(|e| IngestError::HtmlParse(e.to_string()))?;
        let document = Html::parse_document(&self.html_body);
        let mut batch = FetchBatch::default();

        for element in document.select(&selector) {
            let text = element.text().collect::<Vec<_>>().join(" ");
            let payload = InboundPayload {
                record_id: element.value().attr("data-id").map(ToString::to_string),
                raw_text: Some(text),
                company_hint: element
                    .value()
                    .attr("data-company")
                    .map(ToString::to_string),
                address: element
                    .value()
                    .attr("data-address")
                    .map(ToString::to_string),
            };
            match build_raw_record(&self.source, payload) {
                Some(rec) => batch.records.push(rec),
                None => batch.malformed += 1,
            }
        }
        Ok(batch)
    }
}
