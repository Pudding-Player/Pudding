//! 辅助决策通过隔离的 tool call 返回；不注册到业务工具表，也不执行其函数名。
use super::*;

fn tool(name: &str, description: &str, schema: Value) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        label: description.into(),
        description: description.into(),
        input_schema: schema,
        output_schema: None,
        source: "core:decision".into(),
        provider_version: None,
        execution: ToolExecution {
            effect: ToolEffect::InternalState,
            ..ToolExecution::default()
        },
    }
}

pub(super) fn web_extract() -> ToolDefinition {
    tool(
        "runtime.web_extract",
        "提交与本次问题相关的网页事实及原文行号；不执行业务动作",
        json!({
            "type":"object","additionalProperties":false,"required":["summary","relevant","ranges"],
            "properties":{"summary":{"type":"string","maxLength":12000},"relevant":{"type":"boolean"},
            "ranges":{"type":"array","maxItems":32,"items":{"type":"object","additionalProperties":false,
                "required":["startLine","endLine"],"properties":{"startLine":{"type":"integer","minimum":1},"endLine":{"type":"integer","minimum":1}}}}}
        }),
    )
}

pub(super) fn memory(
    tools: &std::collections::BTreeSet<String>,
    methods: &std::collections::BTreeSet<String>,
) -> ToolDefinition {
    let strings =
        |max| json!({"type":"array","maxItems":max,"items":{"type":"string","minLength":1}});
    let required_strings = |max| {
        let mut value = strings(max);
        value["minItems"] = json!(1);
        value
    };
    let method_ids = methods
        .iter()
        .map(|id| json!(id))
        .chain(std::iter::once(Value::Null))
        .collect::<Vec<_>>();
    let step = json!({"type":"object","additionalProperties":false,"required":["tool","action"],
        "properties":{"tool":{"type":"string","enum":tools},"methodId":{"type":["string","null"],"enum":method_ids},
        "action":{"type":"string","minLength":1,"maxLength":200,"description":"这个入口能证明的稳定事实、通用条件或判断机制。省略本次实例、参数值和操作过程。"},
        "inputRoles":{"type":"object","description":"仅说明字段之间的关系及通用取值来源，禁止保存具体值。","additionalProperties":{"type":"string","minLength":1}}}});
    let experience = json!({"type":"object","additionalProperties":false,"required":["intent","conditions","steps","verification","reuse"],
        "properties":{"title":{"type":"string","minLength":1,"maxLength":24,"description":"概括可迁移的能力或约束，省略本次对象与任务名称"},"intent":{"type":"string","minLength":1,"maxLength":160},"summary":{"type":"string","minLength":1,"maxLength":240},
          "keywords":strings(12),"conditions":required_strings(8),"verification":required_strings(8),"pitfalls":strings(8),"anchors":strings(6),
        "reuse":{"type":"object","additionalProperties":false,"required":["differentSituation","decision"],
            "properties":{"kind":{"type":"string","enum":["constraint","verification","compatibility","cause","procedure","instance"],"description":"区分可迁移的约束、核验、兼容性、原因，以及仅描述本次流程或实例的内容。"},
            "differentSituation":{"type":"string","minLength":1,"maxLength":240},"decision":{"type":"string","minLength":1,"maxLength":240}}},
        "mergeInto":{"type":"string","minLength":1,"maxLength":80,"description":"覆盖同一发现的已有经验 id，必须来自 existingExperiences。新增时省略。"},
        "steps":{"type":"array","minItems":1,"maxItems":6,"description":"支撑同一判断的证据入口和条件，按需保留。不能照抄本次调用顺序或编写配置教程。","items":step}}});
    tool(
        "runtime.memory_experiences",
        "提交与真实用户目标相关的经验；没有实质增量时提交空 experiences",
        json!({
            "type":"object","additionalProperties":false,"required":["goalRelevant","experiences"],
            "properties":{"goalRelevant":{"type":"boolean"},"experiences":{"type":"array","maxItems":2,"items":experience}}
        }),
    )
}

pub(super) fn validate(
    response: &crate::model::ModelResponse,
    definition: &ToolDefinition,
) -> Result<()> {
    if gateway::output_truncated(response.finish_reason.as_deref())
        || response.tool_calls.len() != 1
    {
        return Err(Error::ModelProtocol(
            "辅助决策必须返回一个完整的专用工具调用，未接受文字 JSON 或多个调用".into(),
        ));
    }
    let call = &response.tool_calls[0];
    if call.name != definition.name
        || !crate::extension::validate(&call.arguments, &definition.input_schema, "$").is_empty()
    {
        return Err(Error::ModelProtocol(
            "辅助决策工具名称或参数不符合契约，未执行后续操作".into(),
        ));
    }
    Ok(())
}

/// Only ask the model to fill omitted fields; never coerce an enum, reinterpret
/// text as a decision, retry truncated output, or accept another tool name.
pub(super) fn missing_fields_only(
    response: &crate::model::ModelResponse,
    definition: &ToolDefinition,
) -> bool {
    if gateway::output_truncated(response.finish_reason.as_deref())
        || response.tool_calls.len() != 1
        || response.tool_calls[0].name != definition.name
    {
        return false;
    }
    let Ok(validator) = jsonschema::validator_for(&definition.input_schema) else {
        return false;
    };
    let mut missing = false;
    for error in validator.iter_errors(&response.tool_calls[0].arguments) {
        if error.schema_path.to_string().rsplit('/').next() != Some("required") {
            return false;
        }
        missing = true;
    }
    missing
}

/// 结果核对仅补齐缺失的调用或空目标列表，不解释正文、修改枚举或接受截断结果。
pub(super) fn missing_completion_result(
    response: &crate::model::ModelResponse,
    definition: &ToolDefinition,
) -> bool {
    if definition.name != "runtime.review_completion"
        || gateway::output_truncated(response.finish_reason.as_deref())
    {
        return false;
    }
    if response.tool_calls.is_empty() {
        return true;
    }
    if response.tool_calls.len() != 1 || response.tool_calls[0].name != definition.name {
        return false;
    }
    let arguments = &response.tool_calls[0].arguments;
    if !arguments["objectives"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        return false;
    }
    let Ok(validator) = jsonschema::validator_for(&definition.input_schema) else {
        return false;
    };
    let errors = validator.iter_errors(arguments).collect::<Vec<_>>();
    !errors.is_empty()
        && errors
            .iter()
            .all(|error| error.schema_path.to_string() == "/properties/objectives/minItems")
}
