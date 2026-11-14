use super::*;

impl Supervisor {
    /// 总结意图先落盘；自动经验复盘由后台队列接续。
    pub(super) async fn summarize(
        &self,
        run: &mut Run,
        state: RunState,
        reply: Option<Message>,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        if !self.journal.prepare_summary(run, state, reply)? {
            return Ok(false);
        }
        self.resume_summary(run, cancel).await
    }

    pub(super) async fn resume_summary(
        &self,
        run: &mut Run,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if self.journal.has_inputs(&run.id)? {
            self.journal.discard_summary(&run.id)?;
            return Ok(false);
        }
        let summary = self
            .journal
            .summary_checkpoint(&run.id)?
            .ok_or_else(|| Error::Conflict("缺少总结检查点".into()))?;
        let mut source = summary.run;
        source.state = summary.state;
        if self.memory_enabled() && matches!(run.source, RunSource::Agent) {
            let report = self.memory.flush_revisions(run, true)?;
            if report["updated"] != 0 || report["conflicts"] != 0 {
                self.journal.emit(run, "memory.revised", report)?;
            }
            let queued = self.enqueue_experience_learning(&source);
            if let Err(error) = &queued {
                log::warn!("经验复盘登记失败：{error}");
            }
            // 兼容升级前留在总结阶段的提炼。已取得的响应可交给后台继续；
            // 发出后未留下响应的请求不能安全重发。
            if queued.unwrap_or(false)
                && self.memory.learning_status(&run.id)?.as_deref() == Some("inflight")
            {
                if self.memory.learning_result(&run.id)?.is_some()
                    || !self
                        .journal
                        .summary_request_started(&run.id, summary.request_boundary)?
                {
                    self.memory.defer_learning(&run.id)?;
                } else {
                    self.memory.finish_learning(&run.id, false, 0, 0)?;
                    self.journal.emit(run, "memory.review.failed", json!({"reason":"interruptedUnknownResponse","stage":"summary","silent":true}))?;
                }
            }
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        self.journal.finish_summary(run)
    }
}
