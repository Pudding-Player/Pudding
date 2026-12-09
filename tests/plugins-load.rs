use std::{collections::HashSet, path::PathBuf};

use pudding::extension::{
    ToolEffect, ToolExecution, ToolExposure, ToolRegistry,
    plugins::{MANIFEST_PATH, PluginManager, PluginState, read_manifest},
    providers::bridge_available,
    skills::{SkillRegistry, SkillSource},
};

const IDS: [&str; 3] = ["march7th", "maaend", "zzz"];

fn plugin_roots() -> Vec<PathBuf> {
    if let Some(path) = std::env::var_os("PUDDING_PLUGIN_FIXTURE_ROOT") {
        return vec![PathBuf::from(path)];
    }
    IDS.map(|id| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("bridges")
            .join(id)
            .join("plugins")
    })
    .to_vec()
}

#[test]
fn independent_bridges_declare_mcp_tools_and_load_skills_without_starting_hosts() {
    let roots = plugin_roots();
    let mut ports = HashSet::new();
    for id in IDS {
        let (directory, manifest) = roots
            .iter()
            .map(|root| root.join(id))
            .find_map(|directory| {
                read_manifest::<serde_json::Value>(&directory)
                    .unwrap()
                    .map(|manifest| (directory, manifest))
            })
            .unwrap();
        assert_eq!(manifest["id"], id);
        assert_eq!(manifest["schemaVersion"], 2);
        let entry = &manifest["entry"];
        let url = url::Url::parse(entry["run"].as_str().unwrap()).unwrap();
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        assert_eq!(url.path(), "/mcp");
        assert!(ports.insert(url.port().unwrap()));
        assert!(
            entry["headers"]["X-Pudding-Token"]
                .as_str()
                .unwrap()
                .starts_with("${ENV:")
        );

        let policies = entry["toolExecution"].as_object().unwrap();
        assert!(!policies.is_empty());
        for (name, policy) in policies {
            let execution: ToolExecution = serde_json::from_value(policy.clone()).unwrap();
            execution.validate().unwrap();
            assert!(execution.deferred);
            assert!(!execution.always_load && !execution.prompt_visible);
            assert_eq!(execution.exposure, ToolExposure::OnDemand);
            if name.ends_with(".search") {
                assert!(execution.search_provider);
            }
            assert_ne!(execution.effect, ToolEffect::Unknown);
        }
        let tool_file = directory.join("bridge/tools.json");
        if tool_file.is_file() {
            let definitions: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(tool_file).unwrap()).unwrap();
            assert_eq!(definitions.len(), policies.len());
            for tool in definitions {
                assert!(policies.contains_key(tool["name"].as_str().unwrap()));
                jsonschema::validator_for(&tool["inputSchema"]).unwrap();
                if let Some(schema) = tool.get("outputSchema") {
                    jsonschema::validator_for(schema).unwrap();
                }
            }
        }

        let mut skills = SkillRegistry::default();
        let skill_paths = manifest["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| {
                (
                    directory.join(path.as_str().unwrap()),
                    SkillSource::Plugin(id.into()),
                )
            })
            .collect::<Vec<_>>();
        skills.load(&skill_paths).unwrap();
        assert!(
            skills
                .list()
                .iter()
                .any(|skill| skill.source.plugin() == Some(id))
        );
        for skill in skills
            .list()
            .iter()
            // 常驻入口与按需操作资料分层；后者不限定为入口的固定三份引用。
            .filter(|skill| skill.source.plugin() == Some(id) && skill.always_load)
        {
            assert!(
                skill.body.chars().count() < 1200,
                "入口只保留领域约定与引用"
            );
            for path in [
                "references/tasks.md",
                "references/config.md",
                "references/connection.md",
            ] {
                assert!(skill.body.contains(path));
                let reference = skills.read_reference(&skill.name, path).unwrap();
                assert!(!reference.is_empty());
                for forbidden in [
                    ".http.",
                    "currencywars",
                    "货币战争",
                    "catalogHash",
                    "instanceId",
                    "taskId",
                ] {
                    assert!(
                        !reference.contains(forbidden),
                        "具体调用和对象只从当前契约取得：{id}/{path}"
                    );
                    assert!(!skill.body.contains(forbidden));
                    assert!(!skill.description.contains(forbidden));
                }
            }
        }
    }
}

#[test]
fn independent_bridges_are_disabled_by_default() {
    let mut manager = PluginManager::default();
    let mut tools = ToolRegistry::default();
    let mut skills = SkillRegistry::default();
    manager
        .load(
            &plugin_roots(),
            &[],
            &[
                "bgi".into(),
                "windows-scheduler".into(),
                "web-search".into(),
            ],
            &mut tools,
            &mut skills,
        )
        .unwrap();
    for id in IDS {
        let state = manager
            .list()
            .iter()
            .find(|p| p.manifest.id == id)
            .map(|p| p.state);
        let expected = bridge_available(id).then_some(PluginState::Disabled);
        assert_eq!(state, expected);
    }
    assert!(tools.is_empty());
    assert!(skills.is_empty());
}

#[test]
#[ignore = "需要已组装的独立插件包，只导入隔离用户目录，不启动桥"]
fn packaged_plugins_import_without_starting_hosts() {
    let source = PathBuf::from(
        std::env::var_os("PUDDING_PLUGIN_FIXTURE_ROOT")
            .expect("必须明确指定已经校验的独立插件交付目录"),
    )
    .canonicalize()
    .unwrap();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        source,
        workspace.join("dist/plugins").canonicalize().unwrap()
    );
    let config_dir = workspace.join("target/.tmp/local-adapters/plugin-import");
    assert!(
        !config_dir.exists(),
        "隔离导入目录必须为空，已有内容需核实清理"
    );
    std::fs::create_dir_all(&config_dir).unwrap();
    let mut config: pudding::AppConfig =
        serde_json::from_str(include_str!("../pudding.config.example.json")).unwrap();
    config.plugins.directories = vec![config_dir.join("plugins")];
    config.plugins.enabled.clear();
    for id in IDS {
        let result =
            pudding::runtime::host::installation::install(&config_dir, &config, &source.join(id))
                .unwrap();
        assert_eq!(result, id);
        let installed = config_dir.join("plugins").join(id);
        for relative in [MANIFEST_PATH, "bridge-package.json", "start-bridge.ps1"] {
            assert_eq!(
                std::fs::read(source.join(id).join(relative)).unwrap(),
                std::fs::read(installed.join(relative)).unwrap(),
                "导入应原样保存文件：{id}/{relative}",
            );
        }
    }
    let mut manager = PluginManager::default();
    let mut tools = ToolRegistry::default();
    let mut skills = SkillRegistry::default();
    manager
        .load(
            &config.plugins.directories,
            &[],
            &[],
            &mut tools,
            &mut skills,
        )
        .unwrap();
    assert_eq!(manager.list().len(), 3);
    assert!(
        manager
            .list()
            .iter()
            .all(|item| item.state == PluginState::Disabled)
    );
    assert!(tools.is_empty());
    assert!(skills.is_empty());
    assert!(manager.adapters().is_empty());
}
