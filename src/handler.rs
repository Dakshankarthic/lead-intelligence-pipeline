use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};

use crate::error::JobError;
use crate::job::{Job, JobResult};

pub trait JobHandler {
    fn execute(&self, job: &Job) -> impl Future<Output = Result<JobResult, JobError>> + Send;
}

#[derive(Debug)]
enum MockMode {
    Fixed(Result<JobResult, JobError>),
    Scripted(VecDeque<Result<JobResult, JobError>>),
}

#[derive(Debug)]
struct MockState {
    mode: MockMode,
    calls: usize,
}

#[derive(Debug, Clone)]
pub struct MockHandler {
    state: Arc<Mutex<MockState>>,
}

impl MockHandler {
    pub fn succeeding() -> Self {
        Self::with_result(JobResult::mock())
    }

    pub fn with_result(result: JobResult) -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                mode: MockMode::Fixed(Ok(result)),
                calls: 0,
            })),
        }
    }

    pub fn failing(error: JobError) -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                mode: MockMode::Fixed(Err(error)),
                calls: 0,
            })),
        }
    }

    pub fn scripted(steps: Vec<Result<JobResult, JobError>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                mode: MockMode::Scripted(VecDeque::from(steps)),
                calls: 0,
            })),
        }
    }

    pub fn call_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .calls
    }
}

impl JobHandler for MockHandler {
    async fn execute(&self, _job: &Job) -> Result<JobResult, JobError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.calls = state.calls.saturating_add(1);

        match &mut state.mode {
            MockMode::Fixed(result) => result.clone(),
            MockMode::Scripted(steps) => steps
                .pop_front()
                .unwrap_or_else(|| Err(JobError::Permanent("mock_script_exhausted".to_string()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::job::Decision;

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
        assert_eq!(fut.await, Ok(JobResult::mock()));
        assert_eq!(handler.call_count(), 1);
    }

    #[tokio::test]
    async fn mock_handler_fails_with_timeout() {
        let handler = MockHandler::failing(JobError::Timeout);
        let job = sample_job();
        let fut = handler.execute(&job);
        assert_send(&fut);
        assert_eq!(fut.await, Err(JobError::Timeout));
        assert_eq!(handler.call_count(), 1);
    }

    #[tokio::test]
    async fn mock_handler_fails_with_permanent_error() {
        let err = JobError::Permanent("bad payload".to_string());
        let handler = MockHandler::failing(err.clone());
        let job = sample_job();
        assert_eq!(handler.execute(&job).await, Err(err));
        assert_eq!(handler.call_count(), 1);
    }

    #[tokio::test]
    async fn mock_handler_runs_scripted_steps_in_order() {
        let final_result = JobResult {
            decision: Decision::Match,
            match_confidence: 0.94,
            reason_codes: vec!["EXACT_NAME".to_string()],
        };
        let handler = MockHandler::scripted(vec![
            Err(JobError::Server { status: 503 }),
            Err(JobError::Timeout),
            Ok(final_result.clone()),
        ]);
        let job = sample_job();

        assert_eq!(
            handler.execute(&job).await,
            Err(JobError::Server { status: 503 })
        );
        assert_eq!(handler.execute(&job).await, Err(JobError::Timeout));
        assert_eq!(handler.execute(&job).await, Ok(final_result));
        assert_eq!(
            handler.execute(&job).await,
            Err(JobError::Permanent("mock_script_exhausted".to_string()))
        );
        assert_eq!(handler.call_count(), 4);
    }
}
