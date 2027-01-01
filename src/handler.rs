use std::future::Future;

use crate::error::JobError;
use crate::job::Job;

pub trait JobHandler {
    fn execute(&self, job: &Job) -> impl Future<Output = Result<(), JobError>> + Send;
}

#[derive(Debug, Clone)]
pub struct MockHandler {
    result: Result<(), JobError>,
}

impl MockHandler {
    pub fn succeeding() -> Self {
        Self { result: Ok(()) }
    }

    pub fn failing(error: JobError) -> Self {
        Self { result: Err(error) }
    }
}

impl JobHandler for MockHandler {
    async fn execute(&self, _job: &Job) -> Result<(), JobError> {
        self.result.clone()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn assert_send<T: Send>(_: &T) {}

    fn sample_job() -> Job {
        Job {
            id: "job-1".to_string(),
            payload: json!({ "action": "test" }),
        }
    }

    #[tokio::test]
    async fn mock_handler_succeeds() {
        let handler = MockHandler::succeeding();
        let job = sample_job();
        let fut = handler.execute(&job);
        assert_send(&fut);
        assert_eq!(fut.await, Ok(()));
    }

    #[tokio::test]
    async fn mock_handler_fails_with_timeout() {
        let handler = MockHandler::failing(JobError::Timeout);
        let job = sample_job();
        let fut = handler.execute(&job);
        assert_send(&fut);
        assert_eq!(fut.await, Err(JobError::Timeout));
    }

    #[tokio::test]
    async fn mock_handler_fails_with_permanent_error() {
        let err = JobError::Permanent("bad payload".to_string());
        let handler = MockHandler::failing(err.clone());
        let job = sample_job();
        assert_eq!(handler.execute(&job).await, Err(err));
    }
}
