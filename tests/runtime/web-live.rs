//! 显式授权的真实模型验证；游戏动作与搜索派发在 hook 中拦截。
use super::*;

#[tokio::test]
#[ignore = "真实搜索、网页与配置模型辅助提取；只读，不调用任何游戏能力"]
async fn live_web_foundation_search_fetch_and_extract_with_legacy_relay_options() {
    let (mut model, _) = installed();
    model.options.legacy_web_provider = Some(json!("zhipu"));
    model.options.legacy_web_model = Some(json!("removed-extractor"));
    let fixture = ModelFixture::new(|_| panic!("configured real model"));
    let supervisor = supervisor(&fixture);
    supervisor.config.write().unwrap().models[0] = model;
    let run = supervisor
        .journal
        .create(
            "核对角色突破所需的采集物",
            "live-foundation",
            "live-foundation",
            240,
            None,
        )
        .unwrap();
    let token = CancellationToken::new();
    let search = supervisor
        .web_tool(
            &run,
            &ToolCall {
                id: "search".into(),
                name: "web.search".into(),
                arguments: json!({"query":"千织 突破材料","limit":6,"maxTokens":3000}),
            },
            &token,
        )
        .await
        .unwrap();
    assert_eq!(search["searchVerified"], true);
    assert_eq!(search["found"], true);
    assert!(
        supervisor.journal.model_usage(&run.id).unwrap()["byPurpose"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let rows = search["items"].as_array().unwrap();
    let selected = rows
        .iter()
        .find(|row| {
            row["url"]
                .as_str()
                .is_some_and(|url| url.contains("genshin-center.com"))
        })
        .unwrap_or(&rows[0]);
    let page=supervisor.web_tool(&run,&ToolCall{id:"fetch".into(),name:"web.fetch".into(),arguments:json!({"url":selected["url"],"focus":"只核对千织角色等级突破需要采集的地方特产名称和总数量，不扩展天赋或配队。","mode":"extract","maxTokens":3000})},&token).await.unwrap();
    assert_eq!(page["fetchVerified"], true);
    assert_eq!(page["extractionStatus"], "completed");
    assert_eq!(page["sourceRangesValidated"], true);
    assert!(page["pageText"].as_str().unwrap().contains("血斛"));
    let report = json!({"searchVerified":search["searchVerified"],"backend":search["backend"],"sources":rows.len(),
        "sourceUrl":selected["url"],"fetchVerified":page["fetchVerified"],"ranges":page["ranges"],
        "sourceRangesValidated":page["sourceRangesValidated"],"summary":page["summary"],"evidence":page["pageText"],
        "usage":supervisor.journal.model_usage(&run.id).unwrap(),"gameActions":0});
    let root = std::env::var("PUDDING_WEB_REPORT_DIR").expect("report directory");
    std::fs::write(
        std::path::Path::new(&root).join("end-to-end.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!(
        "real search={}, sources={}, fetch={}, extraction={}",
        search["backend"],
        rows.len(),
        page["fetchVerified"],
        page["extractionStatus"]
    );
    supervisor.shutdown();
}

fn installed() -> (crate::config::ModelConfig, Value) {
    let path = std::env::var("PUDDING_MODEL_CONFIG").expect("model config");
    let id = std::env::var("PUDDING_TEST_MODEL").expect("model id");
    let mut raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    crate::config::expand_env(&mut raw).unwrap();
    let mut model: crate::config::ModelConfig = serde_json::from_value(
        raw["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|model| model["id"] == id)
            .unwrap()
            .clone(),
    )
    .unwrap();
    model.id = "fixture".into();
    model.options.legacy_web_model = None;
    (model, raw)
}

#[tokio::test]
#[ignore = "需指定安装版模型配置；真实公开网页读取和隔离模型提取，不启动宿主或游戏"]
async fn live_web_page_is_read_and_extracted_by_configured_auxiliary_model() {
    let (model, _) = installed();
    let fixture = ModelFixture::new(|_| panic!("use real model"));
    let supervisor = supervisor(&fixture);
    supervisor.config.write().unwrap().models[0] = model;
    let prompt = "读取Rust官方学习页面 https://www.rust-lang.org/learn，核对其提供的学习资料";
    let run = supervisor
        .journal
        .create(
            prompt,
            "live-web-extraction",
            "live-web-extraction",
            180,
            None,
        )
        .unwrap();
    let call = ToolCall {
        id: "live-fetch".into(),
        name: "web.fetch".into(),
        arguments: json!({"url":"https://www.rust-lang.org/learn","focus":"页面是否提供帮助安装工具链和练习Rust语法的交互式练习？只提取该资料的名称和用途，不列其他学习资源。","mode":"extract"}),
    };
    let result = supervisor
        .web_tool(&run, &call, &CancellationToken::new())
        .await;
    let passed = result.as_ref().is_ok_and(|value| {
        value["fetchVerified"] == true
            && value["extractionStatus"] == "completed"
            && value["sourceRangesValidated"] == true
            && !value["pageText"].as_str().unwrap_or("").is_empty()
    });
    let report = json!({"passed":passed,"result":result.as_ref().ok(),"error":result.as_ref().err().map(|e|e.user_message()),"usage":supervisor.journal.model_usage(&run.id).unwrap()});
    let root = std::env::var("PUDDING_WEB_REPORT_DIR").expect("report directory");
    std::fs::write(
        std::path::Path::new(&root).join("page-extraction.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!("page extraction: passed={passed}");
    supervisor.shutdown();
    assert!(
        passed,
        "live extraction not confirmed; inspect isolated report"
    );
}
