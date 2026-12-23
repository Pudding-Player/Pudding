//! 只根据已落盘的执行记录计算本轮状态，不读取、复核或改写对话正文。
use super::*;
use contracts::ReceiptState;

impl Supervisor {
    pub(super) fn completion_state(
        &self,
        run: &Run,
        plan: Option<&PlanRevision>,
    ) -> Result<RunState> {
        let journal = &self.journal;
        let all_attempts = journal.attempts(&run.id)?;
        let revision = run.goal_revision;
        let mut attempts = Vec::new();
        let mut unsettled = false;
        for a in &all_attempts {
            // 历史版本的成败不能决定追加要求的结果。仍持有的外部占用跨版本有效。
            if revision.is_some_and(|rev| a.request["goalRevision"].as_u64().unwrap_or(1) != rev) {
                if journal.holds_attempt_lease(a)? {
                    unsettled = true;
                }
                continue;
            }
            unsettled |= matches!(
                a.outcome.as_str(),
                "unknown" | "running" | "submitting" | "prepared" | "completed"
            );
            attempts.push(a);
        }
        let records = revision
            .map(|rev| journal.goal_receipts(&run.id, rev))
            .transpose()?
            .unwrap_or_default();
        let mut corrected = HashSet::new();
        if attempts
            .iter()
            .any(|a| a.evidence["validation"]["readKey"].is_string())
        {
            for attempt in &attempts {
                if contracts::corrected_tool_input(attempt, &records) {
                    corrected.insert(attempt.call_id.as_str());
                }
            }
            // 审批被拒等情况可能根本没有写入尝试。其它失败或未知写入不能被纠正记录抵消。
            if records.iter().any(|r| {
                !matches!(r.effect, ToolEffect::ReadOnly | ToolEffect::InternalState)
                    && matches!(r.state, ReceiptState::Failed | ReceiptState::Unknown)
                    && !corrected.contains(r.call_id.as_str())
            }) {
                corrected.clear();
            }
        }
        let failed = attempts.iter().enumerate().any(|(i, a)| {
            matches!(
                a.outcome.as_str(),
                "failed" | "verifiedFailed" | "notSubmitted"
            ) && !corrected.contains(a.call_id.as_str())
                && !repaired_input(a, &attempts[i + 1..])
        });
        let handed_off = attempts.iter().any(|a| launch_submitted(&a.evidence));
        // 保存快捷入口等本地写入可以直接返回核验回执，不一定有外部派发记录。
        let verified = records
            .iter()
            .any(|r| r.effect == ToolEffect::LocalWrite && r.state == ReceiptState::Verified)
            || attempts
                .iter()
                .any(|a| a.outcome == "verifiedSucceeded" && !launch_submitted(&a.evidence));
        let reads = plan
            .map(|plan| journal.completed_read_steps(&run.id, plan))
            .transpose()?
            .unwrap_or_default();
        let pending = plan
            .into_iter()
            .flat_map(|p| &p.steps)
            .filter(|s| {
                s.capability_id.is_some()
                    || s.execution
                        .as_ref()
                        .is_some_and(|e| e.effect != ToolEffect::InternalState)
            })
            .filter(|s| !reads.contains(&s.id))
            .any(|s| {
                // 已执行的计划步骤不可改写。继续承认这些步骤，避免补充要求导致重放。
                !all_attempts
                    .iter()
                    .any(|a| a.request["stepId"] == s.id && a.outcome == "verifiedSucceeded")
            });
        let partial = self.retrieval_is_partial(run)?;
        Ok(if unsettled {
            RunState::NeedsReview
        } else if partial || failed && (verified || handed_off) {
            RunState::Partial
        } else if failed {
            RunState::Failed
        } else if pending {
            RunState::Partial
        } else if verified && !handed_off {
            RunState::Succeeded
        } else {
            RunState::Answered
        })
    }
}

// 仅同一目标、提供者和方法的后续核验成功能消解派发前的参数错误。
// 宿主拒绝、结果未知和仅收到提交回执都不能据此判为成功。
fn repaired_input(attempt: &Attempt, later: &[&Attempt]) -> bool {
    let request = &attempt.request;
    attempt.outcome == "notSubmitted"
        && attempt.job_id.is_none()
        && attempt.evidence["executed"] == false
        && attempt.evidence["submissionStatus"] == "notSubmitted"
        && attempt.evidence["validation"]["stage"] == "toolInput"
        && attempt.evidence["validation"]["readKey"].is_null()
        && request["provider"].is_string()
        && request["methodId"].is_string()
        && later.iter().any(|next| {
            next.outcome == "verifiedSucceeded"
                && !launch_submitted(&next.evidence)
                && [
                    "provider",
                    "providerVersion",
                    "methodId",
                    "catalogVersion",
                    "instanceId",
                    "goalRevision",
                    "stepId",
                    "iterationKey",
                ]
                .iter()
                .all(|key| request[*key] == next.request[*key])
        })
}
