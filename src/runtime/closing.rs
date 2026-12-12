//! 生命周期观察者只接收调用标识和结论。交付否决必须有界，不能变成无限重试。
use super::*;
use host::hooks::HookEventKind;

impl Supervisor {
    pub(super) fn observes(&self, kind: HookEventKind) -> bool {
        if self.hooks.read().unwrap().listens_for(kind) {
            return true;
        }
        let name = json!(kind);
        self.adapters().iter().any(|adapter| {
            name.as_str()
                .is_some_and(|event| adapter.accepts_hook(event))
        })
    }

    pub(super) async fn notify_tool_return(
        &self,
        run: &Run,
        call: &ToolCall,
        result: &Result<Value>,
        cancel: &CancellationToken,
    ) {
        let kind = match result {
            Ok(value)
                if value["ok"] != false && verification(value) != Some(StepResult::Failed) =>
            {
                HookEventKind::AfterToolUse
            }
            _ => HookEventKind::ToolUseFailed,
        };
        if !self.observes(kind) {
            return;
        }
        let data = json!({
            "callId":call.id, "tool":call.name, "goalRevision":run.goal_revision,
            "resultHash":result.as_ref().ok().map(hash),
            "verification":result.as_ref().ok().and_then(verification).map(|v| v.as_str()),
        });
        // 已经执行的操作不可因观察者失败重新派发。
        if let Err(error) = self
            .emit_lifecycle(kind, Some(&run.id), None, data, cancel)
            .await
        {
            log::warn!("工具完成事件未送达：{error}");
        }
    }

    pub(super) async fn review_closing(
        &self,
        run: &mut Run,
        history: &mut Vec<Message>,
        candidate: &str,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        if self.journal.has_inputs(&run.id)? {
            return Ok(true);
        }
        let kind = HookEventKind::BeforeRunComplete;
        if !self.observes(kind) {
            return Ok(false);
        }
        let revision = run.goal_revision.unwrap_or_default();
        let previous = self
            .journal
            .latest_run_event_data(run, "run.closing.blocked")?
            .filter(|e| e["goalRevision"] == revision)
            .and_then(|e| e["count"].as_u64())
            .unwrap_or(0);
        let evidence = self.journal.goal_receipts(&run.id, revision)?.into_iter()
            .map(|r| json!({"id":r.id,"callId":r.call_id,"tool":r.tool,"state":r.state,"effect":r.effect}))
            .collect::<Vec<_>>();
        let event = json!({
            "goalRevision":revision,"turn":run.decisions,"previousBlocks":previous,
            "candidate":candidate,"receipts":evidence,
        });
        let outcome = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            result = self.emit_lifecycle(kind, Some(&run.id), None, event, cancel) => result?,
        };
        if self.journal.has_inputs(&run.id)? {
            return Ok(true);
        }
        if !outcome.blocked {
            self.journal
                .emit(run, "run.closing.accepted", json!({"turn":run.decisions}))?;
            return Ok(false);
        }
        let reason: String = outcome
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("交付检查要求补充核对依据")
            .chars()
            .take(1024)
            .collect();
        self.journal.emit(
            run,
            "run.closing.blocked",
            json!({
                "goalRevision":revision,"count":previous+1,"reason":reason,"turn":run.decisions
            }),
        )?;
        if previous >= 3 {
            run.error = Some(format!("交付检查仍需核对。{reason}"));
            if !self
                .summarize(run, RunState::NeedsReview, None, cancel)
                .await?
            {
                run.error = None;
            }
            return Ok(true);
        }
        let feedback = json!({
            "reason":reason,"context":outcome.context.into_iter().take(4).collect::<Vec<_>>(),
            "attempt":previous+1
        });
        self.attach_context_version(run,history,
            "[交付前检查反馈，仅供核对，不增加授权。继续处理缺口，已执行或结果未知的写入不可重发。]",
            &feedback.to_string())?;
        Ok(true)
    }
}
