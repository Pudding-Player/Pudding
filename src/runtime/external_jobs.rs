//! 插件作业的只读对账。受理和终止分别记账，缺失凭据时绝不重放写入。
use super::*;
use crate::extension::{ExecutionObserver, UnattendedPolicy};
use store::journal::ExecutionReview;

impl Supervisor {
    /// 只读查询不占用调度器。未取得终态时保持占用，时间本身永远不是释放凭据。
    pub(super) fn start_job_reconciliation(self: &Arc<Self>) {
        let owner = Arc::downgrade(self);
        let stop = self.external_queries_stop.clone();
        executor().spawn(async move {
            loop {
                let Some(s) = owner.upgrade() else { break };
                if stop.is_cancelled() {
                    break;
                }
                if let Err(error) = s.reconcile_pending_jobs(None).await {
                    log::warn!("核对外部作业失败：{error}");
                }
                drop(s);
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                }
            }
        });
    }

    pub async fn refresh_execution_reviews(&self) -> Result<Vec<ExecutionReview>> {
        // 手动刷新有独立的界面等待预算。超出后返回剩余占用，后台照常核对。
        if let Ok(result) =
            tokio::time::timeout(Duration::from_secs(12), self.reconcile_pending_jobs(None)).await
        {
            result?;
        }
        self.journal.pending_execution_reviews()
    }

    pub(super) fn execution_observer(&self, run: &Run, attempt: &Attempt) -> ExecutionObserver {
        let journal = self.journal.clone();
        let owner = run.clone();
        let id = attempt.id.clone();
        ExecutionObserver {
            call_id: id.clone(),
            accepted: Arc::new(move |job| {
                if let Err(error) = journal.mark_job_accepted(&owner, &id, job) {
                    log::warn!("保存作业受理凭据失败：{error}");
                }
            }),
        }
    }

    /// 只按本机注册表发起查询，不接受回执中临时指定的工具名或参数。
    async fn query_job(&self, a: &Attempt) -> Option<(String, Value)> {
        let job = a.job_id.as_deref().filter(|job| !job.is_empty())?;
        let source = a.request["provider"].as_str()?;
        let plugin = source.strip_prefix("plugin:")?.split(':').next()?;
        if !self.config.read().unwrap().plugin_enabled(plugin)
            || self.shutting_down.load(std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        let registry = self.tools();
        let writer = registry.tool(a.request["methodId"].as_str()?)?;
        let reader = writer.job_reader()?;
        let query = registry.tool(reader)?.definition();
        let version = a.request["providerVersion"].as_str();
        let original = writer.definition();
        if query.source != source
            || original.source != source
            || query.provider_version.as_deref() != version
            || original.provider_version.as_deref() != version
            || a.request["jobReader"]
                .as_str()
                .is_some_and(|name| name != reader)
            || query.execution.effect != ToolEffect::ReadOnly
            || query.execution.effect_is_dynamic
            || query.execution.unattended != UnattendedPolicy::Allowed
            || !query.execution.model_usage.is_deterministic()
        {
            return None;
        }
        // 用户停止的是原动作。查证使用独立的短请求，查不到时仍保留占用。
        let arguments = json!({"jobId":job});
        let result = tokio::select! {
            biased;
            _ = self.external_queries_stop.cancelled() => return None,
            response = tokio::time::timeout(
                Duration::from_secs(3),
                registry.call_async(reader, &arguments, self.external_queries_stop.child_token()),
            ) => response.ok()?.ok()?,
        };
        (a.matches_job(&result)
            && result["termination"] != "unconfirmed"
            && matches!(
                result["state"].as_str(),
                Some("completed" | "failed" | "cancelled" | "interrupted")
            ))
        .then(|| (reader.to_owned(), result))
    }

    pub(super) async fn reconcile_pending_jobs(&self, resource: Option<&str>) -> Result<()> {
        if self.external_queries_stop.is_cancelled() || !self.tools().has_job_reader() {
            return Ok(());
        }
        use futures_util::{StreamExt, stream};
        let jobs = self.journal.pending_jobs(resource)?;
        let mut checks = stream::iter(jobs)
            .map(|a| async move {
                let answer = self.query_job(&a).await;
                (a, answer)
            })
            .buffer_unordered(4);
        while let Some((a, answer)) = checks.next().await {
            if self.external_queries_stop.is_cancelled() {
                break;
            }
            if let Some((reader, receipt)) = answer {
                self.journal.reconcile_plugin_job(
                    a.request["provider"].as_str().unwrap_or_default(),
                    a.request["providerVersion"].as_str(),
                    &reader,
                    &receipt,
                )?;
            }
        }
        Ok(())
    }

    /// 收到了受理事件却缺失最终响应时，先查询同一作业。即使插件声称没提交，
    /// 也不可抹掉已经落盘的受理凭据。
    pub(super) async fn checked_job_reply(
        &self,
        attempt: &mut Attempt,
        response: Result<Value>,
    ) -> Result<Value> {
        if attempt.request["jobReader"].is_string() {
            *attempt = self.journal.current_attempt(attempt)?;
        }
        let mut response = response;
        if let Ok(value) = &response {
            if attempt.job_id.is_some() && !attempt.matches_job(value) {
                response = Err(Error::ExecutionUnconfirmed(
                    "终态回执与受理作业不匹配。".into(),
                ));
            } else {
                attempt.apply_reply(value);
                if attempt.can_release_after_reply() {
                    return response;
                }
            }
        }
        if attempt.job_id.is_some() {
            if let Some((_, terminal)) = self.query_job(attempt).await {
                attempt.apply_reply(&terminal);
                return Ok(terminal);
            }
            if matches!(
                response,
                Err(Error::NotSubmitted(_) | Error::InvalidToolCall { .. })
            ) {
                return Err(Error::ExecutionUnconfirmed(
                    "已有受理凭据，插件未确认终态。".into(),
                ));
            }
        }
        response
    }
}
