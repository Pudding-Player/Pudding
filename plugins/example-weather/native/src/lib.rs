use std::{error::Error, ptr, slice, time::Duration};

use serde_json::{Value, json};

fn handle(request: &Value) -> Result<Value, Box<dyn Error>> {
    match request["operation"].as_str() {
        Some("describe") => Ok(json!([{
            "name": "weather.current",
            "title": "查询天气",
            "description": "从插件配置的天气接口读取指定城市的当前天气。",
            "inputSchema": {
                "type": "object",
                "properties": {"city": {"type": "string", "minLength": 1}},
                "required": ["city"],
                "additionalProperties": false
            },
            "execution": {"effect": "readOnly", "risk": "observe"}
        }])),
        Some("invoke") if request["tool"] == "weather.current" => {
            let city = request["arguments"]["city"]
                .as_str()
                .ok_or("缺少城市参数")?;
            let url = request["settings"]["url"]
                .as_str()
                .filter(|url| *url != "https://example.invalid/weather")
                .ok_or("请先在插件清单中配置天气接口")?;
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .new_agent();
            let mut response = agent.get(url).query("city", city).call()?;
            Ok(response
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_json()?)
        }
        _ => Err("未知插件请求".into()),
    }
}

/// # Safety
/// Pudding provides valid, nonoverlapping buffers and a writable length pointer.
/// See `src/extension/native-plugin.h` for the complete calling contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pudding_plugin_v1(
    request: *const u8,
    request_len: usize,
    response: *mut u8,
    capacity: usize,
    written: *mut usize,
) -> i32 {
    if request.is_null() || response.is_null() || written.is_null() {
        return 1;
    }
    let request = unsafe { slice::from_raw_parts(request, request_len) };
    let result = serde_json::from_slice(request)
        .map_err(Into::<Box<dyn Error>>::into)
        .and_then(|request| handle(&request));
    let (status, output) = match result {
        Ok(value) => (0, value.to_string()),
        Err(error) => (1, error.to_string()),
    };
    if output.len() > capacity {
        unsafe { *written = 0 };
        return 2;
    }
    unsafe {
        ptr::copy_nonoverlapping(output.as_ptr(), response, output.len());
        *written = output.len();
    }
    status
}
