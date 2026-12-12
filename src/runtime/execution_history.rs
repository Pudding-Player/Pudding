//! Forward only the issuing provider's opaque receipts to its next interactive write.
use super::{Attempt, RunSource};
use serde_json::{Value, json};

pub(super) fn for_request(source: &RunSource, request: &Value, attempts: &[Attempt]) -> Vec<Value> {
    if !matches!(source, RunSource::Agent) || !request["provider"].is_string() {
        return Vec::new();
    }
    attempts
        .iter()
        .filter(|a| {
            a.received_result()
                && a.request["provider"] == request["provider"]
                && a.request["providerVersion"] == request["providerVersion"]
                && a.request["goalRevision"] == request["goalRevision"]
        })
        .filter_map(|a| {
            let guard = a.evidence.get("executionGuard").filter(|v| v.is_object())?;
            Some(json!({"jobId":a.job_id, "outcome":a.outcome, "guard":guard}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_belong_to_one_provider_goal_and_interactive_run() {
        let request =
            json!({"provider":"plugin:example:tools","providerVersion":"3","goalRevision":2});
        let mut attempt = Attempt {
            id: "write".into(),
            run_id: "r".into(),
            call_id: "c".into(),
            instance_id: "instance".into(),
            request: request.clone(),
            request_hash: String::new(),
            job_id: Some("j".into()),
            outcome: "verifiedSucceeded".into(),
            evidence: json!({"executionGuard":{"marker":27},"private":"payload"}),
        };
        let select = |source: &RunSource, r: &Value, a: &Attempt| {
            for_request(source, r, std::slice::from_ref(a))
        };
        assert_eq!(
            select(&RunSource::Agent, &request, &attempt),
            vec![json!({"jobId":"j","outcome":"verifiedSucceeded","guard":{"marker":27}})]
        );
        for key in ["provider", "providerVersion", "goalRevision"] {
            let mut other = request.clone();
            other[key] = json!("other");
            assert!(select(&RunSource::Agent, &other, &attempt).is_empty());
        }
        let saved = RunSource::SavedStrategy {
            strategy_id: "s".into(),
        };
        assert!(select(&saved, &request, &attempt).is_empty());
        attempt.outcome = "notSubmitted".into();
        assert!(select(&RunSource::Agent, &request, &attempt).is_empty());
    }
}
