#pragma once

#include "contracts.hpp"
#include "disclosure.hpp"

namespace pudding::mcp {
using disclosure::Array;
using disclosure::Flag;
using disclosure::Object;
using disclosure::Text;
using disclosure::Value;
using Id = winrt::Windows::Data::Json::IJsonValue;
using Type = winrt::Windows::Data::Json::JsonValueType;

struct HttpReply {
    int status;
    std::string body;
};

inline bool SupportsVersion(std::string_view version) {
    return version == "2025-03-26" || version == "2025-06-18" || version == "2025-11-25";
}

inline HttpReply Result(const Id& id, const Object& result) {
    Object response;
    Text(response, L"jsonrpc", "2.0");
    response.Insert(L"id", id);
    response.Insert(L"result", result);
    return {200, winrt::to_string(response.Stringify())};
}

inline HttpReply Error(const Id& id, int httpStatus, int code, std::string_view message) {
    Object response, error;
    Text(response, L"jsonrpc", "2.0");
    if (id) response.Insert(L"id", id);
    else response.Insert(L"id", Value::CreateNullValue());
    error.Insert(L"code", Value::CreateNumberValue(code));
    Text(error, L"message", message);
    response.Insert(L"error", error);
    return {httpStatus, winrt::to_string(response.Stringify())};
}

inline Object ToolResult(const HttpReply& reply) {
    Object result, structured, text;
    const bool hasObject = Object::TryParse(winrt::to_hstring(reply.body), structured);
    const auto error = hasObject ? structured.TryLookup(L"error") : Id{nullptr};
    const bool failed = reply.status < 200 || reply.status >= 300 || !hasObject ||
        (error && error.ValueType() != Type::Null);
    Text(text, L"type", "text");
    Text(text, L"text", hasObject ? reply.body : "宿主桥返回了无效结果");
    Array content;
    content.Append(text);
    result.Insert(L"content", content);
    if (hasObject) result.Insert(L"structuredContent", structured);
    if (failed) Flag(result, L"isError", true);
    return result;
}

// Each implementation supplies its existing authenticated route dispatcher.
// The generated binding table is the only source of routes for tools/call.
template <typename Dispatch>
HttpReply Handle(std::string_view body, std::string_view protocolVersion, Dispatch&& dispatch) {
    Object request;
    try {
        if (!Object::TryParse(winrt::to_hstring(body), request)) {
            return Error(nullptr, 400, -32700, "请求必须为 UTF-8 JSON 对象");
        }
    } catch (const winrt::hresult_error&) {
        return Error(nullptr, 400, -32700, "请求必须为 UTF-8 JSON 对象");
    }
    const auto id = request.TryLookup(L"id");
    const auto method = Text(request, L"method");
    if (Text(request, L"jsonrpc") != "2.0" || method.empty() ||
        (id && id.ValueType() != Type::String && id.ValueType() != Type::Number)) {
        return Error(nullptr, 400, -32600, "JSON-RPC 请求无效");
    }
    if (!protocolVersion.empty() && !SupportsVersion(protocolVersion)) {
        return Error(id, 400, -32600, "MCP-Protocol-Version 不受支持");
    }
    if (!id) {
        if (method.starts_with("notifications/")) return {202, {}};
        return Error(nullptr, 400, -32600, "请求缺少 id");
    }
    const auto parameters = request.TryLookup(L"params");
    if (parameters && parameters.ValueType() != Type::Object) {
        return Error(id, 200, -32602, "params 必须为对象");
    }
    const auto params = parameters ? parameters.GetObject() : Object{};
    if (method == "initialize") {
        Object result, serverInfo, capabilities;
        const auto requested = Text(params, L"protocolVersion");
        Text(result, L"protocolVersion", SupportsVersion(requested) ? requested : "2025-11-25");
        Text(serverInfo, L"name", disclosure::kMcpServerName);
        Text(serverInfo, L"version", disclosure::kMcpServerVersion);
        capabilities.Insert(L"tools", Object{});
        result.Insert(L"serverInfo", serverInfo);
        result.Insert(L"capabilities", capabilities);
        return Result(id, result);
    }
    if (method == "ping") return Result(id, Object{});
    if (method != "tools/list" && method != "tools/call") {
        return Error(id, 200, -32601, "MCP 方法不存在");
    }

    const auto bindings = Array::Parse(winrt::to_hstring(disclosure::kMcpBindings));
    if (method == "tools/list") {
        Object result;
        Array tools;
        for (const auto& binding : bindings) tools.Append(binding.GetObject().GetNamedObject(L"tool"));
        result.Insert(L"tools", tools);
        return Result(id, result);
    }
    const auto name = Text(params, L"name");
    const auto arguments = params.TryLookup(L"arguments");
    if (name.empty() || (arguments && arguments.ValueType() != Type::Object)) {
        return Error(id, 200, -32602, "工具名或 arguments 无效");
    }
    for (const auto& binding : bindings) {
        const auto entry = binding.GetObject();
        if (Text(entry.GetNamedObject(L"tool"), L"name") != name) continue;
        const auto input = arguments ? arguments.GetObject() : Object{};
        return Result(id, ToolResult(dispatch(Text(entry, L"path"), winrt::to_string(input.Stringify()))));
    }
    return Error(id, 200, -32602, "MCP 工具不存在");
}
}
