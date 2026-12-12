//! 通过生产编译、调度与 Journal 复现任务回执、恢复和资源占用。
use super::*;
use crate::extension::{FunctionTool, ModelUsage, UnattendedPolicy};
use operation::{permissions::PermissionMode, task::bound_fingerprint};
use std::sync::atomic::{AtomicUsize, Ordering};

fn configured(result: Value) -> (Arc<Supervisor>, Arc<AtomicUsize>) {
    let supervisor = record_result_tests::interrupt_supervisor("guarded-workflow");
    {
        let mut config = supervisor.config.write().unwrap();
        config.plugins.enabled.push("fixture".into());
        config.runtime.permission_mode = PermissionMode::FullAccess;
        config.runtime.memory_enabled = false;
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut tools = ToolRegistry::default();
    tools
        .register(
            FunctionTool::new(
                "plugin.fixture.run",
                "执行",
                json!({"type":"object","additionalProperties":false}),
                "plugin:fixture:local",
                move |_: &Value| {
                    count.fetch_add(1, Ordering::Relaxed);
                    Ok(result.clone())
                },
            )
            .with_execution(ToolExecution {
                deferred: false,
                effect: ToolEffect::LocalWrite,
                verification: VerificationMode::Job,
                unattended: UnattendedPolicy::Allowed,
                model_usage: ModelUsage::None,
                ..ToolExecution::default()
            }),
        )
        .unwrap();
    supervisor.update_extensions(Arc::new(SkillRegistry::default()), Arc::new(tools), vec![]);
    (supervisor, calls)
}

fn publish(supervisor: &Supervisor, with_wait: bool) -> String {
    let action = json!({"tool":"plugin.fixture.run","arguments":{}});
    let mut steps = vec![json!({"title":"第一项","action":action})];
    if with_wait {
        steps.push(json!({"title":"等待","waitSeconds":30}));
    }
    steps.push(json!({"title":"第二项","action":action}));
    let saved = supervisor.save_shortcut(&json!({
        "name":"顺序任务","binding":{"targetName":"已保存动作","applicationName":"测试程序","steps":steps}
    }),None).unwrap();
    assert_eq!(saved["verification"]["scope"], "publication");
    assert_eq!(saved["verified"], true);
    assert_eq!(
        contracts::receipt_state(&json!({"ok":true,"value":saved}), ToolEffect::LocalWrite),
        contracts::ReceiptState::Verified
    );
    let id = saved["taskId"].as_str().unwrap();
    let stored = supervisor.tasks.published_revision(id).unwrap().unwrap();
    assert_eq!(
        stored.revision,
        saved["publishedRevision"].as_u64().unwrap()
    );
    assert!(stored.shortcut.is_some());
    id.to_owned()
}

fn submit(supervisor: &Supervisor, id: &str, scheduled: bool) -> Run {
    if scheduled {
        let revision = supervisor.tasks.published_revision(id).unwrap().unwrap();
        let signature =
            bound_fingerprint(&revision, &supervisor.execution_tool_definitions()).unwrap();
        supervisor
            .submit_bound_workflow(revision, "fixture-occurrence", &signature)
            .unwrap()
    } else {
        supervisor
            .submit_workflow(id, Some(1), "fixture-run", None)
            .unwrap()
    }
}

#[tokio::test]
async fn verified_jobs_advance_shortcuts_and_bound_workflows_only_on_success() {
    for scheduled in [false, true] {
        for (state, verification, expected, count) in [
            ("completed", "succeeded", RunState::Succeeded, 2),
            ("completed", "unknown", RunState::NeedsReview, 1),
            ("failed", "unknown", RunState::Failed, 1),
            ("interrupted", "unknown", RunState::Failed, 1),
        ] {
            let (supervisor, calls) = configured(json!({
                "jobId":"test-job","state":state,"verification":{"status":verification}
            }));
            let id = publish(&supervisor, false);
            let mut run = submit(&supervisor, &id, scheduled);
            supervisor
                .session(&mut run, &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(
                run.state, expected,
                "scheduled={scheduled}, job={state}/{verification}, {:?}",
                run.error
            );
            assert_eq!(calls.load(Ordering::Relaxed), count);
            let attempts = supervisor.journal.attempts(&run.id).unwrap();
            for (index, attempt) in attempts.iter().enumerate() {
                assert_eq!(attempt.request["stepId"], format!("step-{index}"));
                assert_eq!(attempt.request["iterationKey"], "");
                assert!(!supervisor.journal.holds_attempt_lease(attempt).unwrap());
            }
        }
    }
}

#[tokio::test]
async fn repeated_item_keys_are_distinct_workflow_attempts() {
    use operation::task::{ForEachNode, TaskNode, ValueRef};
    let (supervisor, calls) = configured(
        json!({"jobId":"job","state":"completed","verification":{"status":"succeeded"}}),
    );
    let id = publish(&supervisor, false);
    let mut run = submit(&supervisor, &id, false);
    let mut revision = supervisor.tasks.published_revision(&id).unwrap().unwrap();
    revision.shortcut = None;
    revision.nodes = vec![TaskNode::ForEach(ForEachNode {
        id: "each".into(),
        title: "逐项执行".into(),
        item_key: "id".into(),
        max_items: 2,
        items: ValueRef::Literal {
            value: json!([{"id":"x/y#z"},{"id":"x/y#z"}]),
        },
        nodes: vec![revision.nodes[0].clone()],
    })];
    let policy = supervisor.config.read().unwrap().runtime.clone();
    supervisor
        .run_workflow_revision(&mut run, &revision, &policy, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(run.state, RunState::Succeeded);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    let attempts = supervisor.journal.attempts(&run.id).unwrap();
    assert_ne!(
        attempts[0].request["iterationKey"],
        attempts[1].request["iterationKey"]
    );
}

#[tokio::test]
async fn interrupted_wait_is_resumed_without_reissuing_a_verified_write() {
    let (supervisor, calls) = configured(
        json!({"jobId":"job","state":"completed","verification":{"status":"succeeded"}}),
    );
    let id = publish(&supervisor, true);
    let mut run = submit(&supervisor, &id, false);
    let cancel = CancellationToken::new();
    let mut session = Box::pin(supervisor.session(&mut run, &cancel));
    let deadline = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(deadline);
    let mut wait = loop {
        tokio::select! {
            result=&mut session => panic!("等待提前结束：{result:?}"),
            _=&mut deadline => panic!("未进入等待"),
            _=tokio::time::sleep(Duration::from_millis(10)) => {}
        }
        let active = supervisor.journal.pending().unwrap().pop().unwrap();
        if let Some(wait) = supervisor
            .journal
            .attempts(&active.id)
            .unwrap()
            .into_iter()
            .find(|a| a.request["kind"] == "wait")
        {
            break wait;
        }
    };
    drop(session);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    wait.evidence["deadline"] = json!(unix_now() - 1);
    supervisor.journal.attempt(&wait).unwrap();
    supervisor.recover_mode(false).unwrap();
    let mut recovered = supervisor.journal.get(&run.id).unwrap();
    assert_eq!(recovered.state, RunState::Recovering);
    tokio::time::timeout(
        Duration::from_secs(2),
        supervisor.session(&mut recovered, &CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(recovered.state, RunState::Succeeded);
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(supervisor.journal.attempts(&run.id).unwrap().len(), 3);
}

#[tokio::test]
async fn bound_serial_write_respects_existing_conversation_lease() {
    let (supervisor, calls) = configured(json!({"verification":{"status":"succeeded"}}));
    let owner = supervisor
        .submit("占用资源", None, "owner", None, None)
        .unwrap();
    let attempt = supervisor
        .journal
        .prepare(&owner, "write", json!({}), "plugins-global")
        .unwrap();
    assert!(supervisor.journal.acquire(&attempt).unwrap());
    let id = publish(&supervisor, false);
    let mut run = submit(&supervisor, &id, true);
    supervisor
        .session(&mut run, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert_eq!(run.state, RunState::Failed);
    assert!(supervisor.journal.holds_attempt_lease(&attempt).unwrap());
}

#[test]
fn preparation_budget_tracks_explicit_and_bound_models() {
    let supervisor = record_result_tests::interrupt_supervisor("model-budget");
    {
        let mut config = supervisor.config.write().unwrap();
        let mut large = config.models[0].clone();
        large.id = "large".into();
        large.options.context_window = 131072;
        config.models[0].options.context_window = 8192;
        config.models.push(large);
    }
    let first = supervisor
        .submit("好", None, "large-first", None, Some("large"))
        .unwrap();
    let next = supervisor
        .submit(
            "继续",
            Some(&first.conversation_id),
            "large-again",
            None,
            None,
        )
        .unwrap();
    assert_eq!(next.model_id.as_deref(), Some("large"));
    assert!(
        supervisor
            .submit("好", None, "missing", None, Some("missing"))
            .is_err()
    );
}

#[test]
fn restart_only_reclaims_confirmed_interruption_for_the_same_job() {
    for (job, termination, held) in [
        ("original", "confirmed", false),
        ("original", "unconfirmed", true),
        ("different", "confirmed", true),
    ] {
        let (supervisor, _) = configured(json!({}));
        let mut run = supervisor
            .submit("执行", None, "interrupted", None, None)
            .unwrap();
        let mut prior = supervisor
            .journal
            .prepare(&run, "call", json!({}), "plugins-global")
            .unwrap();
        assert!(supervisor.journal.acquire(&prior).unwrap());
        prior.outcome = "unknown".into();
        prior.job_id = Some("original".into());
        prior.evidence = json!({"state":"interrupted","jobId":job,"termination":termination});
        supervisor.journal.attempt(&prior).unwrap();
        supervisor
            .journal
            .save(&mut run, RunState::NeedsReview)
            .unwrap();
        supervisor.journal.reclaim_settled_leases().unwrap();
        assert_eq!(
            supervisor.journal.holds_attempt_lease(&prior).unwrap(),
            held
        );
    }
}

#[test]
fn cancellation_with_unconfirmed_external_execution_explains_the_remaining_lease() {
    for finish in [false, true] {
        let (supervisor, _) = configured(json!({}));
        let mut run = supervisor
            .submit("操作", None, "cancelled", None, None)
            .unwrap();
        let mut pending = supervisor
            .journal
            .prepare(&run, "first", json!({}), "plugins-global")
            .unwrap();
        assert!(supervisor.journal.acquire(&pending).unwrap());
        pending.outcome = "unknown".into();
        pending.evidence = json!({"termination":"unconfirmed"});
        supervisor.journal.attempt(&pending).unwrap();
        if finish {
            supervisor
                .journal
                .finish(&mut run, RunState::Cancelled)
                .unwrap();
        } else {
            supervisor
                .journal
                .save(&mut run, RunState::Cancelled)
                .unwrap();
        }
        let stored = supervisor.journal.get(&run.id).unwrap();
        assert_eq!(stored.state, RunState::Cancelled);
        assert_eq!(
            stored.error.as_deref(),
            Some("已停止等待，外部执行结果仍需核对。")
        );
        assert!(supervisor.journal.holds_attempt_lease(&pending).unwrap());
    }
}

#[tokio::test]
async fn saved_strategy_stops_on_unverified_or_failed_job() {
    for (job_state, expected) in [
        ("failed", RunState::Failed),
        ("completed", RunState::NeedsReview),
    ] {
        let (supervisor, calls) = configured(
            json!({"jobId":"job","state":job_state,"verification":{"status":"unknown"}}),
        );
        let strategy:SavedStrategy=serde_json::from_value(json!({
            "id":"strategy","name":"有序计划","sourceRunId":"source","createdAt":now(),"updatedAt":now(),
            "plan":{"goal":"运行两个动作","revision":1,"steps":[
                {"id":"one","title":"第一项","tool":"plugin.fixture.run","arguments":{}},
                {"id":"two","title":"第二项","tool":"plugin.fixture.run","arguments":{},"dependsOn":["one"]}
            ]}
        })).unwrap();
        let mut run = supervisor
            .journal
            .create_manual_run(&strategy, "fixture", 60)
            .unwrap();
        supervisor
            .session(&mut run, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(run.state, expected);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(run.result.as_deref().unwrap().contains("已完成 0 个"));
    }
}

#[test]
fn temporary_exposure_does_not_expand_the_saved_binding_schema() {
    let s = record_result_tests::interrupt_supervisor("temporary-exposure");
    let mut tools = ToolRegistry::default();
    let mut execution = crate::extension::ToolExecution::read_only();
    execution.deferred = true;
    execution.always_load = false;
    tools
        .register(
            FunctionTool::new(
                "fixture.ephemeral",
                "temporary discovery",
                json!({"type":"object"}),
                "plugin:fixture",
                |_| Ok(json!({})),
            )
            .with_execution(execution),
        )
        .unwrap();
    s.extensions.write().unwrap().tools = Arc::new(tools);
    let exposed = s.definitions(&HashSet::from(["fixture.ephemeral".to_owned()]));
    assert!(exposed.iter().any(|d| d.name == "fixture.ephemeral"));
    assert!(s.tool_catalog().get("fixture.ephemeral").is_none());
    let save = exposed.iter().find(|d| d.name == "shortcut.save").unwrap();
    let names = save
        .input_schema
        .pointer("/properties/binding/properties/action/properties/tool/enum")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(!names.iter().any(|name| name == "fixture.ephemeral"));
}
