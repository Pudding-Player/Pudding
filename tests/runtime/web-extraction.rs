use super::*;

fn source(supervisor: &Supervisor, run: &Run, text: &str) -> String {
    source_at(supervisor, run, "https://docs.example.org/guide", text)
}

fn source_at(supervisor: &Supervisor, run: &Run, url: &str, text: &str) -> String {
    let id = supervisor
        .operations
        .artifacts
        .put(text.as_bytes())
        .unwrap();
    supervisor
        .operations
        .store
        .link_artifact(&id, "run", &run.id, "webSource")
        .unwrap();
    supervisor.journal.emit(run,"web.source",json!({"url":url,"finalUrl":url,"sourceId":id,"fetchedAt":unix_now(),"title":"Guide","contentType":"text/plain","links":["https://docs.example.org/reference"]})).unwrap();
    id
}

#[tokio::test]
async fn web_diff_reads_changes_without_extraction_and_tracks_unread_lines() {
    let fixture = ModelFixture::new(|_| panic!("raw diff must not call a model"));
    let supervisor = supervisor(&fixture);
    let run = supervisor
        .journal
        .create("评审 GitHub 改动", "diff-paging", "diff-paging", 60, None)
        .unwrap();
    let url = "https://github.com/org/project/pull/19.diff";
    let diff = "diff --git a/view.js b/view.js\n--- a/view.js\n+++ b/view.js\n@@ -1 +1 @@\n-old()\n+updated()\n";
    let id = source_at(&supervisor, &run, url, diff);
    let mut request = ToolCall {
        id: "diff".into(),
        name: "web.fetch".into(),
        arguments: json!({
            "url":"https://github.com/org/project/pull/19/changes","lineCount":3,
        }),
    };
    let cancel = CancellationToken::new();
    let first = supervisor.web_tool(&run, &request, &cancel).await.unwrap();
    assert_eq!(first["contentKind"], "unifiedDiff");
    assert_eq!(first["url"], url);
    assert_eq!(first["sourceId"], id);
    assert_eq!(first["complete"], false);
    assert_eq!(first["hasMore"], true);
    assert_eq!(first["nextLine"], 4);
    supervisor
        .record_retrieval_page(&run, &request, &json!({"ok":true,"value":first}))
        .unwrap();
    assert!(
        supervisor
            .retrieval_checkpoint(&run, json!("评审结论"))
            .unwrap()
            .is_some()
    );
    request.arguments = json!({"url":"https://github.com/org/project/pull/19","mode":"diff","sourceId":id,"startLine":4});
    let last = supervisor.web_tool(&run, &request, &cancel).await.unwrap();
    assert_eq!(last["hasMore"], false);
    assert_eq!(last["complete"], false); // The response contains only the suffix.
    assert!(last["pageText"].as_str().unwrap().contains("+updated()"));
    supervisor
        .record_retrieval_page(&run, &request, &json!({"ok":true,"value":last}))
        .unwrap();
    assert!(
        supervisor
            .retrieval_checkpoint(&run, json!("评审结论"))
            .unwrap()
            .is_none()
    );
    assert!(fixture.requests.lock().unwrap().is_empty());
    supervisor.shutdown();
}

#[tokio::test]
async fn attached_diff_continues_before_tool_discovery_and_stops_repeated_checkpoint() {
    let fixture = ModelFixture::new(|_| panic!("cached diff must not call a model"));
    let supervisor = supervisor(&fixture);
    let mut run = supervisor
        .journal
        .create("核对改动", "attached-diff", "attached-diff", 60, None)
        .unwrap();
    let url = "https://github.com/org/project/pull/24.diff";
    let diff = "diff --git a/view.js b/view.js\n--- a/view.js\n+++ b/view.js\n@@ -1 +1 @@\n-old()\n+newValue()\n";
    source_at(&supervisor, &run, url, diff);
    let call = ToolCall {
        id: "attached-page".into(),
        name: "web.fetch".into(),
        arguments: json!({"url":url,"mode":"diff","lineCount":3}),
    };
    let cancel = CancellationToken::new();
    let first = supervisor.web_tool(&run, &call, &cancel).await.unwrap();
    supervisor
        .record_retrieval_page(&run, &call, &json!({"ok":true,"value":first}))
        .unwrap();
    assert!(
        supervisor
            .retrieval_checkpoint(&run, json!("先下结论"))
            .unwrap()
            .is_some()
    );
    let error = supervisor
        .retrieval_checkpoint(&run, json!("还是下结论"))
        .unwrap_err();
    assert!(error.user_message().contains("检索范围没有推进"));
    let continued = supervisor
        .continue_retrieval(&mut run, &json!({}), 4096, &cancel, &mut HashSet::new())
        .await
        .unwrap();
    assert_eq!(continued["stopReason"], "exhausted");
    assert_eq!(continued["pages"][0]["arguments"]["startLine"], 4);
    assert!(
        continued["pages"][0]["value"]["pageText"]
            .as_str()
            .unwrap()
            .contains("+newValue()")
    );
    assert!(
        supervisor
            .retrieval_checkpoint(&run, json!("完整结论"))
            .unwrap()
            .is_none()
    );
    assert!(fixture.requests.lock().unwrap().is_empty());
    supervisor.shutdown();
}
fn call() -> ToolCall {
    ToolCall {
        id: "web-fetch".into(),
        name: "web.fetch".into(),
        arguments: json!({"url":"https://docs.example.org/guide","focus":"needle contract","mode":"extract"}),
    }
}
fn extracted(request: &Value) -> Value {
    let messages = request["messages"].as_array().unwrap();
    let user = messages.iter().find(|m| m["role"] == "user").unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(!user.contains("PRIVATE_CONVERSATION_MARKER"));
    assert_eq!(request["tools"].as_array().unwrap().len(), 1);
    let number = regex::Regex::new(r"(?m)^(\d+): Needle contract is valid for version 7")
        .unwrap()
        .captures(user)
        .unwrap()[1]
        .parse::<usize>()
        .unwrap();
    tool_calls(vec![(
        "runtime.web_extract",
        json!({"summary":"该契约适用于版本7。","relevant":true,"ranges":[{"startLine":number,"endLine":number}]}),
    )])
}

#[tokio::test]
async fn web_extraction_isolated_model_keeps_verbatim_evidence_and_caches_per_question() {
    let fixture = ModelFixture::new(|request| (200, extracted(request)));
    let supervisor = supervisor(&fixture);
    let quote = "读取这份说明 https://docs.example.org/guide";
    let run = supervisor
        .journal
        .create(quote, "web-extraction", "web-extraction", 60, None)
        .unwrap();
    supervisor
        .journal
        .append_message(
            &run,
            &context::message(Role::User, "PRIVATE_CONVERSATION_MARKER"),
        )
        .unwrap();
    let text = format!(
        "{}\nNeedle contract is valid for version 7\n",
        (0..300)
            .map(|i| format!("unrelated boilerplate {i}\n\n"))
            .collect::<String>()
    );
    let id = source(&supervisor, &run, &text);
    let mut request = call();
    request.arguments["maxInputTokens"] = json!(1024);
    let value = supervisor
        .web_tool(&run, &request, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(value["extractionStatus"], "completed");
    assert_eq!(value["sourceRangesValidated"], true);
    assert_eq!(value["artifactId"], id);
    assert!(
        value["pageText"]
            .as_str()
            .unwrap()
            .contains("Needle contract is valid for version 7")
    );
    assert!(!value["pageText"].as_str().unwrap().contains("boilerplate"));
    assert_eq!(value["untrusted"], true);
    assert_eq!(value["verified"], false);
    assert_eq!(value["coverage"]["complete"], false);
    assert!(!value["sourceRangesValidated"].is_null());
    let cached = supervisor
        .web_tool(&run, &request, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(cached["extractionCacheHit"], true);
    assert_eq!(fixture.requests.lock().unwrap().len(), 1);
    let mut raw = request.clone();
    raw.arguments["mode"] = json!("raw");
    raw.arguments["sourceId"] = json!(id);
    raw.arguments["startLine"] = value["ranges"][0]["startLine"].clone();
    raw.arguments["lineCount"] = json!(1);
    let page = supervisor
        .web_tool(&run, &raw, &CancellationToken::new())
        .await
        .unwrap();
    assert!(page["pageText"].as_str().unwrap().contains("version 7"));
    assert_eq!(fixture.requests.lock().unwrap().len(), 1);
    assert_eq!(
        supervisor.journal.model_usage(&run.id).unwrap()["byPurpose"][0]["purpose"],
        "web.extract"
    );
    assert_eq!(
        String::from_utf8(supervisor.operations.artifacts.get(id.as_str()).unwrap()).unwrap(),
        text
    );
    supervisor.shutdown();
}

#[tokio::test]
async fn web_extraction_rejects_invented_lines_and_does_not_cache_failed_extractions() {
    let fixture = ModelFixture::new(|_| {
        (
            200,
            tool_calls(vec![(
                "runtime.web_extract",
                json!({"summary":"unsupported claim","relevant":true,"ranges":[{"startLine":999,"endLine":999}]}),
            )]),
        )
    });
    let supervisor = supervisor(&fixture);
    let quote = "读取这份说明 https://docs.example.org/guide";
    let run = supervisor
        .journal
        .create(quote, "web-invalid-lines", "web-invalid-lines", 60, None)
        .unwrap();
    source(
        &supervisor,
        &run,
        "Needle contract is valid for version 7\n",
    );
    for _ in 0..2 {
        let value = supervisor
            .web_tool(&run, &call(), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(value["extractionStatus"], "failed");
        assert_eq!(value["complete"], false);
        assert_eq!(value["pageText"], "");
        assert!(
            !value["summary"]
                .as_str()
                .unwrap()
                .contains("unsupported claim")
        );
        assert_eq!(value["fetchVerified"], true);
    }
    assert_eq!(fixture.requests.lock().unwrap().len(), 2);
    supervisor.shutdown();
}

#[tokio::test]
async fn web_extraction_uses_current_model_and_reuses_page_cache_across_turns() {
    let primary = ModelFixture::new(|request| (200, extracted(request)));
    let helper = ModelFixture::new(|_| panic!("legacy helper must not be selected"));
    let supervisor = supervisor(&primary);
    {
        let mut config = supervisor.config.write().unwrap();
        let mut model = config.models[0].clone();
        model.id = "extractor".into();
        model.base_url = helper.url.clone();
        config.models[0].options.legacy_web_model = Some(json!(model.id));
        config.models.push(model);
    }
    let quote = "读取这份说明 https://docs.example.org/guide";
    let first = supervisor
        .journal
        .create(quote, "web-cross-turn", "web-cross-turn-first", 60, None)
        .unwrap();
    let id = source(
        &supervisor,
        &first,
        "Needle contract is valid for version 7\n",
    );
    supervisor
        .web_tool(&first, &call(), &CancellationToken::new())
        .await
        .unwrap();
    let second = supervisor
        .journal
        .create(quote, "web-cross-turn", "web-cross-turn-second", 60, None)
        .unwrap();
    let value = supervisor
        .web_tool(&second, &call(), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(value["pageCacheHit"], true);
    assert_eq!(value["extractionCacheHit"], true);
    assert!(
        supervisor
            .operations
            .store
            .can_read_artifact(&id, "run", &second.id)
            .unwrap()
    );
    assert_eq!(helper.requests.lock().unwrap().len(), 0);
    assert_eq!(primary.requests.lock().unwrap().len(), 1);
    supervisor.shutdown();
}

#[tokio::test]
async fn web_source_identifier_does_not_read_another_conversations_artifact() {
    let fixture = ModelFixture::new(|_| panic!("must not call model"));
    let supervisor = supervisor(&fixture);
    let quote = "读取这份说明 https://docs.example.org/guide";
    let first = supervisor
        .journal
        .create(quote, "web-private-first", "web-private-first", 60, None)
        .unwrap();
    let id = source(
        &supervisor,
        &first,
        "private source in another conversation",
    );
    let second = supervisor
        .journal
        .create(quote, "web-private-second", "web-private-second", 60, None)
        .unwrap();
    let mut request = call();
    request.arguments["sourceId"] = json!(id);
    assert!(
        supervisor
            .web_tool(&second, &request, &CancellationToken::new())
            .await
            .is_err()
    );
    supervisor.shutdown();
}

#[tokio::test]
async fn web_plugin_switch_blocks_network_but_raw_read_does_not_need_a_helper_model() {
    let fixture = ModelFixture::new(|_| panic!("must not call model"));
    let supervisor = supervisor(&fixture);
    let quote = "读取这份说明 https://docs.example.org/guide";
    let run = supervisor
        .journal
        .create(quote, "web-skill-switch", "web-skill-switch", 60, None)
        .unwrap();
    source(&supervisor, &run, "Original document line\n");
    let mut automatic = call();
    automatic.arguments.as_object_mut().unwrap().remove("mode");
    let short = supervisor
        .web_tool(&run, &automatic, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(short["contentKind"], "pageText");
    assert_eq!(fixture.requests.lock().unwrap().len(), 0);
    supervisor.config.write().unwrap().models[0]
        .options
        .legacy_web_model = Some(json!("missing-extractor"));
    let mut request = call();
    request.arguments["mode"] = json!("raw");
    let value = supervisor
        .web_tool(&run, &request, &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        value["pageText"]
            .as_str()
            .unwrap()
            .contains("Original document line")
    );
    supervisor
        .config
        .write()
        .unwrap()
        .plugins
        .disabled
        .push(crate::extension::providers::WEB_PROVIDER.into());
    assert!(
        supervisor
            .web_tool(&run, &request, &CancellationToken::new())
            .await
            .is_err()
    );
    supervisor.shutdown();
}
