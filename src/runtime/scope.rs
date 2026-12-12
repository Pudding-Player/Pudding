//! Explicit shortcut boundaries and mechanical no-progress limits.
//! Task interpretation and continuation belong to the main model and loaded skills.
use super::*;

impl Supervisor {
    /// A standalone skill invocation is a human request to save an entry, not
    /// permission to execute its bound action. Historical/tool text cannot grant it.
    pub(super) fn shortcut_only(&self, run: &Run) -> Result<bool> {
        if run.shortcut_configuration {
            return Ok(true);
        }
        if !matches!(run.source, RunSource::Agent)
            || self
                .config
                .read()
                .unwrap()
                .agent
                .disabled_skills
                .iter()
                .any(|name| name == "create-shortcut")
        {
            return Ok(false);
        }
        Ok(self.journal.goal(&run.id)?.is_some_and(|goal| {
            matches!(goal.inputs.first(), Some(input)
                if input.origin == contracts::InputOrigin::HumanMessage
                    && input.text.trim() == "$create-shortcut")
        }))
    }

    pub(super) fn check_progress(&self, run: &Run, call: &ToolCall) -> Result<()> {
        if !matches!(run.source, RunSource::Agent) {
            return Ok(());
        }
        let Some(goal) = self.journal.goal(&run.id)? else {
            return Ok(());
        };
        let limit = self.config.read().unwrap().runtime.max_stagnant_calls;
        if limit == 0 {
            return Ok(());
        }
        let receipts = self.journal.goal_receipts(&run.id, goal.revision)?;
        let signature = hash(&call.arguments);
        let matching = receipts
            .iter()
            .rev()
            .filter(|r| {
                !r.evidence["error"]
                    .as_str()
                    .is_some_and(|error| error.ends_with(STAGNANT_CALL))
            })
            .take_while(|r| r.tool == call.name && r.arguments_hash == signature)
            .take(limit.max(2))
            .collect::<Vec<_>>();
        if matching.len() == limit.max(2)
            && matching.iter().all(|r| {
                r.effect == ToolEffect::ReadOnly || r.evidence["submissionStatus"] == "notSubmitted"
            })
            && matching.windows(2).all(|pair| {
                contracts::progress_value(&pair[0].evidence)
                    == contracts::progress_value(&pair[1].evidence)
            })
        {
            return Err(Error::Tool(STAGNANT_CALL.into()));
        }
        Ok(())
    }

    pub(super) fn stalled_observations(
        &self,
        run: &Run,
        revision: u64,
        limit: usize,
    ) -> Result<bool> {
        if limit == 0 {
            return Ok(false);
        }
        let receipts = self.journal.goal_receipts(&run.id, revision)?;
        let mut seen = HashSet::new();
        let mut stagnant = 0;
        for receipt in receipts {
            let evidence = &receipt.evidence;
            let body = &evidence["value"];
            if receipt.effect != ToolEffect::ReadOnly
                && receipt.state != contracts::ReceiptState::Failed
            {
                // 写入、用户答复等改变了现场，相同查询需要重新核实。
                seen.clear();
                stagnant = 0;
                continue;
            }
            let empty = evidence["ok"] == true
                && (body["total"] == 0
                    || body["found"] == false
                    || body["resolved"] == false
                    || body["items"].as_array().is_some_and(Vec::is_empty))
                && body["sourceCandidates"]
                    .as_array()
                    .is_none_or(Vec::is_empty);
            let mut observation = contracts::progress_value(evidence);
            let same_results = !body["items"].is_null() || !body["methods"].is_null();
            if same_results && let Some(body) = observation["value"].as_object_mut() {
                body.remove("query");
                body.remove("gapId");
            }
            let signature = (
                receipt.tool,
                (!same_results).then_some(receipt.arguments_hash),
                hash(&observation),
            );
            let repeated = !seen.insert(signature);
            if empty || evidence["ok"] == false || repeated {
                stagnant += 1;
            } else {
                stagnant = 0;
            }
        }
        Ok(stagnant >= limit)
    }

    pub(super) async fn finish_with_observations(
        &self,
        run: &mut Run,
        reason: &str,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        let mut text = format!("{reason} 本次任务尚未完成。");
        let revision = self.journal.goal(&run.id)?.map(|goal| goal.revision);
        if let Some(revision) = revision {
            let receipts = self.journal.goal_receipts(&run.id, revision)?;
            let mut facts = Vec::new();
            for receipt in receipts.iter().rev() {
                let body = &receipt.evidence["value"];
                let setting = body["path"]
                    .as_str()
                    .zip(body.get("currentValue"))
                    .filter(|(_, value)| value.is_boolean() || value.is_number());
                let version = body["absolutePath"]
                    .as_str()
                    .zip(body["fileVersion"].as_str());
                let fact = if let Some((path, version)) = version {
                    Some(format!("{path} 的文件版本为 {version}。"))
                } else if let Some((path, value)) = setting {
                    Some(format!("{path} 当前值为 {value}。"))
                } else if body["submissionStatus"] == "notSubmitted"
                    || receipt.evidence["submissionStatus"] == "notSubmitted"
                {
                    Some("有请求明确未提交。".into())
                } else if receipt.state == contracts::ReceiptState::Verified {
                    Some("已有一个步骤通过执行结果核验。".into())
                } else if receipt.state == contracts::ReceiptState::Unknown {
                    Some("已有操作的结果需要核对，未重复提交。".into())
                } else {
                    None
                };
                if let Some(fact) = fact
                    && !facts.contains(&fact)
                {
                    facts.push(fact);
                    if facts.len() == 4 {
                        break;
                    }
                }
            }
            if !facts.is_empty() {
                text.push_str("\n\n已确认的信息\n");
                for fact in facts {
                    text.push_str(&format!("- {fact}\n"));
                }
            }
        }
        let has_unresolved_action = self.journal.attempts(&run.id)?.iter().any(|attempt| {
            matches!(
                attempt.outcome.as_str(),
                "unknown" | "running" | "submitting" | "prepared" | "completed"
            )
        });
        run.result = Some(text.clone());
        let state = if has_unresolved_action {
            RunState::NeedsReview
        } else {
            RunState::Partial
        };
        if self
            .summarize(run, state, Some(message(Role::Assistant, text)), cancel)
            .await?
        {
            return Ok(true);
        }
        run.result = None;
        Ok(false)
    }
}

const STAGNANT_CALL: &str =
    "相同调用没有带来新证据，未重复执行。用已有证据采取下一步，或说明具体阻碍。";
