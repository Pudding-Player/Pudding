// 静态字典发现与缺口动作预览／执行；检查阶段不求值 property 或调用业务方法。
#pragma once
#include "disclosure.hpp"
#include <windows.h>
#ifdef GetObject
#undef GetObject
#endif
#include <cctype>
#include <map>
#include <memory>

namespace pudding::disclosure {
template<class PyObject> class PythonView {
    using Obj = PyObject*;
    using Size = intptr_t;
    void (*inc)(Obj) = nullptr; void (*dec)(Obj) = nullptr;
    Obj (*type)(Obj) = nullptr; Obj (*attr)(Obj, const char*) = nullptr;
    int (*isInstance)(Obj, Obj) = nullptr;
    int (*setAttr)(Obj, const char*, Obj) = nullptr;
    Obj (*genericDict)(Obj, void*) = nullptr; Obj (*moduleDict)(Obj) = nullptr;
    Obj (*dictCopy)(Obj) = nullptr; Obj (*dictKeys)(Obj) = nullptr;
    Obj (*dictGet)(Obj, const char*) = nullptr; int (*dictSet)(Obj, Obj, Obj) = nullptr;
    Obj (*dictItem)(Obj, Obj) = nullptr;
    Size (*listSize)(Obj) = nullptr; Obj (*listGet)(Obj, Size) = nullptr;
    Size (*tupleSize)(Obj) = nullptr; Obj (*tupleGet)(Obj, Size) = nullptr;
    const char* (*utf8)(Obj) = nullptr; void (*clear)() = nullptr;
    const char* (*utf8Size)(Obj, Size*) = nullptr; Obj (*occurred)() = nullptr;
    Obj (*callNoArgs)(Obj) = nullptr; Obj (*functionCode)(Obj) = nullptr;
    long long (*asLong)(Obj) = nullptr;
    double (*asDouble)(Obj) = nullptr; int (*truth)(Obj) = nullptr;
    Obj (*newString)(const char*) = nullptr; Obj (*newLong)(long long) = nullptr;
    Obj (*newSizedString)(const char*, Size) = nullptr;
    Obj (*newDouble)(double) = nullptr; Obj (*newBool)(long) = nullptr;
    Obj (*stringValue)(Obj) = nullptr; Obj (*bigInteger)(const char*, char**, int) = nullptr;
    Obj (*newList)(Size) = nullptr; int (*appendList)(Obj, Obj) = nullptr;
    Obj (*newDict)() = nullptr; int (*setString)(Obj, const char*, Obj) = nullptr;
    Obj (*newTuple)(Size) = nullptr; int (*setTuple)(Obj, Size, Obj) = nullptr;
    Obj (*call)(Obj, Obj, Obj) = nullptr; Obj (*newMethod)(Obj, Obj) = nullptr;
    Obj boolType = nullptr, longType = nullptr, floatType = nullptr, none = nullptr;
    std::vector<std::string> prefixes;
    Obj typeType = nullptr, moduleType = nullptr, dictType = nullptr, stringType = nullptr;
    Obj functionType = nullptr, methodType = nullptr;
    struct Drop { PythonView* api; void operator()(PyObject* obj) const { if (obj) api->dec(obj); } };
    using Ref = std::unique_ptr<PyObject, Drop>;
    std::map<Obj,Obj> apiClassDictionaries,apiObjectDictionaries;
    Ref Own(Obj obj) { return Ref(obj, Drop{this}); }
    bool Is(Obj obj, Obj expected) {
        if (!obj || !expected) return false;
        auto t = Own(type(obj)); return t.get() == expected;
    }
    std::string String(Obj obj) {
        if (!Is(obj, stringType)) return "";
        Size length = 0;
        auto text = utf8Size ? utf8Size(obj, &length) : utf8(obj);
        if (!text) { clear(); return ""; }
        return utf8Size ? std::string(text, static_cast<size_t>(length)) : std::string(text);
    }
    static bool Sensitive(std::string key) {
        std::transform(key.begin(), key.end(), key.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        for (auto token : {"token", "password", "passwd", "secret", "credential", "private_key", "apikey", "api_key", "cookie", "authorization"})
            if (key.find(token) != std::string::npos) return true;
        return false;
    }
    // type.__dict__ 是内置 getset；自定义 metaclass 不经过此回退。
    Ref ClassDict(Obj cls) {
        if (!Is(cls, typeType)) return Own(nullptr);
        auto proxy = Own(attr(cls, "__dict__"));
        if (!proxy) { clear(); return Own(nullptr); }
        auto copy = Own(attr(proxy.get(), "copy"));
        if (!copy) { clear(); return Own(nullptr); }
        auto out = Own(callNoArgs(copy.get()));
        if (!out || !Is(out.get(), dictType)) { clear(); return Own(nullptr); }
        return out;
    }
    Ref Dictionary(Obj obj) {
        if (Is(obj, dictType)) return Own(dictCopy(obj));
        if (Is(obj, moduleType)) return Own(dictCopy(moduleDict(obj)));
        bool clsObject = Is(obj, typeType);
        auto cls = Own(clsObject ? (inc(obj), obj) : type(obj));
        Ref result = clsObject ? ClassDict(obj) : Own(genericDict(obj, nullptr));
        if (!result) { clear(); result = ClassDict(cls.get()); }
        if (!result) return result;
        if (!Is(result.get(), dictType)) return Own(nullptr);
        // 实例字典转成独立快照；不把任何元信息写回宿主。
        result = Own(dictCopy(result.get()));
        if (!result) { clear(); return result; }
        if (!Is(cls.get(), typeType)) return result;
        auto mro = Own(attr(cls.get(), "__mro__"));
        if (!mro) { clear(); return result; }
        auto n = tupleSize(mro.get());
        for (Size i = 0; i < n && i < 32; ++i) {
            auto base = ClassDict(tupleGet(mro.get(), i));
            if (!base) continue;
            auto keys = Own(dictKeys(base.get())); if (!keys) { clear(); continue; }
            auto count = listSize(keys.get());
            for (Size j = 0; j < count && j < 4096; ++j) {
                auto key = listGet(keys.get(), j); auto name = String(key);
                if (name.empty() || dictGet(result.get(), name.c_str())) continue;
                auto value = dictGet(base.get(), name.c_str());
                if (value && dictSet(result.get(), key, value) < 0) clear();
            }
        }
        return result;
    }
    std::string TypeName(Obj obj) {
        auto cls = Own(type(obj));
        if (!cls || !Is(cls.get(), typeType)) return "object";
        auto name = Own(attr(cls.get(), "__name__"));
        if (!name) { clear(); return "object"; } return String(name.get());
    }
    bool OwnedModule(const std::string& module) const {
        for (const auto& prefix : prefixes)
            if (module == prefix || module.rfind(prefix + ".", 0) == 0) return true;
        return false;
    }
    bool Owned(Obj obj) {
        if (Is(obj, dictType)) return true;
        auto owner = Is(obj, moduleType) ? Own((inc(obj), obj)) : Own(type(obj));
        if (!owner || (!Is(obj, moduleType) && !Is(owner.get(), typeType))) return false;
        auto name = Own(attr(owner.get(), Is(obj, moduleType) ? "__name__" : "__module__"));
        if (!name) { clear(); return false; } return OwnedModule(String(name.get()));
    }
    bool Scalar(Obj obj) { return obj == none || Is(obj, boolType) || Is(obj, longType) || Is(obj, floatType) || Is(obj, stringType); }
    Ref DirectDictionary(Obj obj) {
        if (Is(obj, dictType)) return Own((inc(obj), obj));
        if (Is(obj, moduleType)) { auto d = moduleDict(obj); return Own(d ? (inc(d), d) : nullptr); }
        if (Is(obj, typeType)) return Own(nullptr);
        auto d = Own(genericDict(obj, nullptr));
        if (!d) clear(); return d;
    }
    Ref Resolve(Obj root, const Object& selector) {
        if (!root || Text(selector, L"target") == "modules" || !Owned(root)) return Own(nullptr);
        auto current = Own((inc(root), root));
        auto path = selector.GetNamedArray(L"path", Array{});
        if (path.Size() > 8) return Own(nullptr);
        for (auto part : path) {
            if (part.ValueType() != json::JsonValueType::String) return Own(nullptr);
            auto name = winrt::to_string(part.GetString());
            if (Sensitive(name) || UnsafeName(name)) return Own(nullptr);
            auto dictionary = Dictionary(current.get());
            auto next = dictionary ? dictGet(dictionary.get(), name.c_str()) : nullptr;
            if (!next || !Owned(next)) return Own(nullptr);
            inc(next); current = Own(next);
        }
        return current;
    }
    std::string Fingerprint(Obj owner, Obj member, const std::string& name) {
        std::ostringstream out; out << owner << ':' << member;
        if (Is(member, functionType)) {
            out << ':' << functionCode(member);
            out << ':' << BindSelf(owner, member, name);
            auto defaults = Own(attr(member, "__defaults__"));
            auto kwdefaults = Own(attr(member, "__kwdefaults__"));
            out << ':' << defaults.get() << ':' << kwdefaults.get();
            if (kwdefaults && Is(kwdefaults.get(), dictType)) {
                auto keys = Own(dictKeys(kwdefaults.get()));
                if (keys) for (Size i = 0; i < listSize(keys.get()); ++i) {
                    auto key = listGet(keys.get(), i); auto text = String(key);
                    out << ':' << std::hash<std::string>{}(text) << ':' << dictGet(kwdefaults.get(), text.c_str());
                }
            }
        }
        return out.str();
    }
    bool CallableFunction(Obj owner, Obj member) {
        if (!Is(member, functionType) || Is(owner, typeType)) return false;
        auto module = Own(attr(member, "__module__"));
        if (!module) { clear(); return false; }
        return OwnedModule(String(module.get()));
    }
    bool BindSelf(Obj owner, Obj member, const std::string& name) {
        if (Is(owner, moduleType) || Is(owner, dictType)) return false;
        auto direct = DirectDictionary(owner);
        return !direct || dictGet(direct.get(), name.c_str()) != member;
    }
    json::IJsonValue ScalarValue(Obj value) {
        if (value == none) return Value::CreateNullValue();
        if (Is(value, boolType)) return Value::CreateBooleanValue(truth(value) == 1);
        if (Is(value, longType)) {
            auto number = asLong(value);
            if (occurred()) { clear(); throw std::invalid_argument("整数无法无损转换"); }
            if (number < -9007199254740991LL || number > 9007199254740991LL) throw std::invalid_argument("整数超出无损 JSON 范围");
            return Value::CreateNumberValue(static_cast<double>(number));
        }
        if (Is(value, floatType)) {
            auto number = asDouble(value);
            if (!std::isfinite(number)) throw std::invalid_argument("非有限浮点数不支持动态修改");
            return Value::CreateNumberValue(number);
        }
        if (Is(value, stringType)) {
            auto text = String(value);
            if (text.size() > 4096) throw std::invalid_argument("字段字符串过长，不提供动态写入");
            return Value::CreateStringValue(winrt::to_hstring(text));
        }
        throw std::invalid_argument("动态字段只支持已有简单值");
    }
    Ref FromJson(json::IJsonValue v, unsigned depth = 0) {
        if (depth > 4) throw std::invalid_argument("参数结构超过四层");
        switch (v.ValueType()) {
        case json::JsonValueType::Null: return Own((inc(none), none));
        case json::JsonValueType::Boolean: return Own(newBool(v.GetBoolean()));
        case json::JsonValueType::Number: {
            auto n = v.GetNumber();
            if (!std::isfinite(n) || std::abs(n) > 9007199254740991.0) throw std::invalid_argument("数值超出无损 JSON 范围");
            return Own(std::floor(n) == n ? newLong(static_cast<long long>(n)) : newDouble(n));
        }
        case json::JsonValueType::String: {
            auto s = winrt::to_string(v.GetString());
            if (s.size() > 4096 || s.find('\0') != std::string::npos) throw std::invalid_argument("字符串过长或含 NUL");
            return Own(newString(s.c_str()));
        }
        case json::JsonValueType::Array: {
            auto array = v.GetArray(); if (array.Size() > 64) throw std::invalid_argument("参数数组超过 64 项");
            auto result = Own(newList(0)); if (!result) throw std::runtime_error("参数分配失败");
            for (auto item : array) { auto py = FromJson(item, depth + 1); if (!py || appendList(result.get(), py.get()) < 0) throw std::runtime_error("参数转换失败"); }
            return result;
        }
        case json::JsonValueType::Object: {
            auto object = v.GetObject(); if (object.Size() > 64) throw std::invalid_argument("参数对象超过 64 项");
            auto result = Own(newDict()); if (!result) throw std::runtime_error("参数分配失败");
            for (auto pair : object) {
                auto key = winrt::to_string(pair.Key()); if (UnsafeName(key)) throw std::invalid_argument("参数含敏感或可执行字段");
                auto py = FromJson(pair.Value(), depth + 1);
                if (!py || setString(result.get(), key.c_str(), py.get()) < 0) throw std::runtime_error("参数转换失败");
            }
            return result;
        }
        }
        throw std::invalid_argument("不支持的 JSON 参数");
    }
    Object Candidate(Obj owner, const std::string& name, Obj value, const Object& selector) {
        Object candidate = Object::Parse(selector.Stringify());
        Text(candidate, L"member", name); Text(candidate, L"fingerprint", Fingerprint(owner, value, name));
        return candidate;
    }
    Object Member(const std::string& name, Obj value) {
        Object o; Text(o, L"name", name); Text(o, L"valueType", TypeName(value));
        Flag(o, L"callable", false); Flag(o, L"executionVerified", false);
        bool function = Is(value, functionType);
        Text(o, L"kind", function || Is(value, methodType) ? "method" : "member");
        Flag(o, L"sensitive", Sensitive(name));
        if (function && !Sensitive(name)) {
            for (auto field : {"__module__", "__qualname__", "__doc__"}) {
                auto text = Own(attr(value, field));
                if (!text) { clear(); continue; }
                auto content = String(text.get());
                // 长说明优先保留开头的业务语义及参数段，截断时保持 UTF-8 字符完整。
                if (content.size() > 8192) {
                    size_t end = 8192;
                    while (end && (static_cast<unsigned char>(content[end]) & 0xc0) == 0x80) --end;
                    content.resize(end);
                    content += "…";
                    Flag(o, L"documentationTruncated", true);
                }
                Text(o, field == std::string("__module__") ? L"declaredModule" : field == std::string("__qualname__") ? L"qualifiedName" : L"documentation", content);
            }
            Obj code = functionCode(value); // borrowed; exact Python function only
            if (code) {
                auto vars = Own(attr(code, "co_varnames"));
                auto count = Own(attr(code, "co_argcount"));
                auto kw = Own(attr(code, "co_kwonlyargcount"));
                auto defaults = Own(attr(value, "__defaults__"));
                auto keywordDefaults = Own(attr(value, "__kwdefaults__"));
                if (vars && count && kw) {
                    auto positional = asLong(count.get()), keyword = asLong(kw.get());
                    auto optional = defaults && defaults.get() != none ? tupleSize(defaults.get()) : 0;
                    Array parameters;
                    auto size = tupleSize(vars.get());
                    for (Size i = 0; i < size && i < positional + keyword && i < 64; ++i) {
                        Object p; Text(p, L"name", String(tupleGet(vars.get(), i)));
                        auto paramName = String(tupleGet(vars.get(), i));
                        bool required = i < positional ? i < positional - optional :
                            !keywordDefaults || keywordDefaults.get() == none || !dictGet(keywordDefaults.get(), paramName.c_str());
                        Flag(p, L"required", required);
                        Text(p, L"kind", i < positional ? "positional" : "keywordOnly"); parameters.Append(p);
                    }
                    o.Insert(L"parameters", parameters);
                    Text(o, L"signatureEvidence", "Python code metadata; defaults and semantics require a supported contract");
                } else clear();
            } else clear();
        }
        return o;
    }
public:
    using Guard = std::function<std::string(const Object&, const Object&)>;
    using ObjectResolver = std::function<Obj(const std::string&)>;
    using ObjectSaver = std::function<std::string(Obj)>;
    using ApiVisitor = std::function<void(Obj, const Object&, const Object&)>;
    bool ApiSensitive(const std::string& name) const { return Sensitive(name); }
    explicit PythonView(HMODULE module, std::vector<std::string> ownedPrefixes = {}) : prefixes(std::move(ownedPrefixes)) {
#define PD_BIND(field, symbol) field = reinterpret_cast<decltype(field)>(::GetProcAddress(module, symbol))
        PD_BIND(inc, "Py_IncRef"); PD_BIND(dec, "Py_DecRef"); PD_BIND(type, "PyObject_Type");
        PD_BIND(isInstance, "PyObject_IsInstance");
        PD_BIND(attr, "PyObject_GetAttrString"); PD_BIND(genericDict, "PyObject_GenericGetDict");
        PD_BIND(setAttr, "PyObject_SetAttrString");
        PD_BIND(moduleDict, "PyModule_GetDict"); PD_BIND(dictCopy, "PyDict_Copy");
        PD_BIND(dictKeys, "PyDict_Keys"); PD_BIND(dictGet, "PyDict_GetItemString"); PD_BIND(dictSet, "PyDict_SetItem");
        PD_BIND(dictItem, "PyDict_GetItem");
        PD_BIND(listSize, "PyList_Size"); PD_BIND(listGet, "PyList_GetItem");
        PD_BIND(tupleSize, "PyTuple_Size"); PD_BIND(tupleGet, "PyTuple_GetItem");
        PD_BIND(utf8, "PyUnicode_AsUTF8"); PD_BIND(clear, "PyErr_Clear"); PD_BIND(callNoArgs, "PyObject_CallNoArgs");
        PD_BIND(utf8Size, "PyUnicode_AsUTF8AndSize"); PD_BIND(occurred, "PyErr_Occurred");
        PD_BIND(functionCode, "PyFunction_GetCode"); PD_BIND(asLong, "PyLong_AsLongLong");
        PD_BIND(asDouble, "PyFloat_AsDouble"); PD_BIND(truth, "PyObject_IsTrue");
        PD_BIND(newString, "PyUnicode_FromString"); PD_BIND(newLong, "PyLong_FromLongLong");
        PD_BIND(newSizedString, "PyUnicode_FromStringAndSize");
        PD_BIND(newDouble, "PyFloat_FromDouble"); PD_BIND(newBool, "PyBool_FromLong");
        PD_BIND(stringValue, "PyObject_Str"); PD_BIND(bigInteger, "PyLong_FromString");
        PD_BIND(newList, "PyList_New"); PD_BIND(appendList, "PyList_Append"); PD_BIND(newDict, "PyDict_New");
        PD_BIND(setString, "PyDict_SetItemString"); PD_BIND(newTuple, "PyTuple_New"); PD_BIND(setTuple, "PyTuple_SetItem");
        PD_BIND(call, "PyObject_Call"); PD_BIND(newMethod, "PyMethod_New");
#undef PD_BIND
        auto data = [&](const char* name) { return reinterpret_cast<Obj>(::GetProcAddress(module, name)); };
        typeType = data("PyType_Type"); moduleType = data("PyModule_Type"); dictType = data("PyDict_Type");
        stringType = data("PyUnicode_Type"); functionType = data("PyFunction_Type"); methodType = data("PyMethod_Type");
        boolType = data("PyBool_Type"); longType = data("PyLong_Type"); floatType = data("PyFloat_Type"); none = data("_Py_NoneStruct");
    }
    bool ActionReady() const {
        return Ready() && utf8Size && occurred && asDouble && truth && newString && newLong && newDouble && newBool && newList && appendList &&
            newDict && setString && newTuple && setTuple && call && newMethod && boolType && longType && floatType && none && !prefixes.empty();
    }
    ~PythonView(){for(const auto& item:apiObjectDictionaries)dec(item.second);for(const auto& item:apiClassDictionaries)dec(item.second);}
    bool ApiClass(Obj object){if(!object||!isInstance)return false;auto result=isInstance(object,typeType);if(result<0)clear();return result==1;}
    Ref ApiTypeAttribute(Obj object,const char* name){
        auto typeDictionary=ClassDict(typeType);auto descriptor=typeDictionary?dictGet(typeDictionary.get(),name):nullptr;
        auto getter=Own(descriptor?attr(descriptor,"__get__"):nullptr);if(!getter){clear();return Own(nullptr);}
        auto owner=Own(type(object));auto arguments=Own(newTuple(2));inc(object);setTuple(arguments.get(),0,object);inc(owner.get());setTuple(arguments.get(),1,owner.get());
        auto value=Own(call(getter.get(),arguments.get(),nullptr));if(!value)clear();return value;
    }
    Ref ApiClassDictionary(Obj object){
        auto cached=apiClassDictionaries.find(object);if(cached!=apiClassDictionaries.end())return Own((inc(cached->second),cached->second));
        auto dictionary=Is(object,typeType)?ClassDict(object):Own(nullptr);
        if(!dictionary){auto proxy=ApiTypeAttribute(object,"__dict__");auto copier=Own(proxy?attr(proxy.get(),"copy"):nullptr);dictionary=Own(copier?callNoArgs(copier.get()):nullptr);if(!dictionary){clear();return dictionary;}}
        inc(dictionary.get());apiClassDictionaries.emplace(object,dictionary.get());return dictionary;
    }
    Ref ApiDictionary(Obj object){
        auto cached=apiObjectDictionaries.find(object);if(cached!=apiObjectDictionaries.end())return Own((inc(cached->second),cached->second));
        Ref dictionary=Is(object,moduleType)?Own(dictCopy(moduleDict(object))):Is(object,dictType)?Own(dictCopy(object)):ApiClass(object)?ApiClassDictionary(object):Own(genericDict(object,nullptr));
        if(!dictionary){clear();dictionary=Own(newDict());}else dictionary=Own(dictCopy(dictionary.get()));
        if(!dictionary)return dictionary;
        if(!Is(object,moduleType)){
            auto klass=ApiClass(object)?Own((inc(object),object)):Own(type(object));auto mro=ApiTypeAttribute(klass.get(),"__mro__");
            for(Size i=0;mro&&i<tupleSize(mro.get());++i){auto members=ApiClassDictionary(tupleGet(mro.get(),i));auto keys=Own(members?dictKeys(members.get()):nullptr);for(Size j=0;keys&&j<listSize(keys.get());++j){auto key=listGet(keys.get(),j);auto name=String(key);if(name.empty()||dictGet(dictionary.get(),name.c_str()))continue;auto value=dictGet(members.get(),name.c_str());if(value)dictSet(dictionary.get(),key,value);}}
        }
        inc(dictionary.get());apiObjectDictionaries.emplace(object,dictionary.get());return dictionary;
    }
    Obj ApiChild(Obj owner,const std::string& name){auto dictionary=ApiDictionary(owner);return dictionary?dictGet(dictionary.get(),name.c_str()):nullptr;}
    // 普通宿主接口目录。只检查当前对象字典和 Python 函数元数据，不执行 getter 或创建业务对象。
    bool ApiOwned(Obj object) {
        if (Is(object, functionType)) {
            auto name = Own(attr(object, "__module__"));
            if (!name) { clear(); return false; }
            return OwnedModule(String(name.get()));
        }
        if(Is(object,moduleType)||Is(object,dictType))return Owned(object);
        auto klass=ApiClass(object)?Own((inc(object),object)):Own(type(object));
        auto dictionary=klass?ApiClassDictionary(klass.get()):Own(nullptr);auto name=dictionary?dictGet(dictionary.get(),"__module__"):nullptr;
        return name&&OwnedModule(String(name));
    }
    Ref ApiCallable(Obj owner, const std::string& name) {
        auto dictionary = ApiDictionary(owner);
        auto value = dictionary ? dictGet(dictionary.get(), name.c_str()) : nullptr;
        if (!value) return Own(nullptr);
        if (Is(value, functionType)) {
            if (!ApiOwned(value)) return Own(nullptr);
            return !ApiClass(owner) && BindSelf(owner, value, name) ? Own(newMethod(value, owner)) : Own((inc(value), value));
        }
        if (ApiClass(value) && ApiOwned(value)) return Own((inc(value), value));
        auto kind = TypeName(value);
        if (kind == "staticmethod" || kind == "classmethod") {
            auto function = Own(attr(value, "__func__"));
            if (!function || !Is(function.get(), functionType) || !ApiOwned(function.get())) { clear(); return Own(nullptr); }
            if (kind == "staticmethod") return function;
            auto klass = ApiClass(owner) ? Own((inc(owner), owner)) : Own(type(owner));
            return Own(newMethod(function.get(), klass.get()));
        }
        return Own(nullptr);
    }
    Object ApiContract(Obj owner, const std::string& name) {
        auto dictionary = ApiDictionary(owner);
        auto raw = dictionary ? dictGet(dictionary.get(), name.c_str()) : nullptr;
        auto callable = ApiCallable(owner, name);
        Object result;
        if (!raw || !callable) return result;
        bool constructor = ApiClass(raw);
        bool bound = !constructor && !ApiClass(owner) && Is(raw, functionType) && BindSelf(owner, raw, name);
        Ref function = Own(nullptr);
        if (constructor) {
            auto members = ApiDictionary(raw);
            auto init = members ? dictGet(members.get(), "__init__") : nullptr;
            if (init && Is(init, functionType)) function = Own((inc(init), init));
            bound = true;
        } else if (Is(raw, functionType)) function = Own((inc(raw), raw));
        else {
            function = Own(attr(raw, "__func__"));
            if (!function) clear();
            bound = TypeName(raw) == "classmethod";
        }
        result = function && Is(function.get(), functionType) ? Member(name, function.get()) : Object{};
        Text(result, L"name", name); Text(result, L"kind", constructor ? "constructor" : "method");
        Text(result, L"effect", "hostCommand"); Flag(result, L"callable", true);
        Text(result, L"contractFingerprint", Fingerprint(owner, raw, name));
        Object schema, properties; Array required, parameters;
        Text(schema, L"type", "object"); Flag(schema, L"additionalProperties", false);
        auto declared = result.GetNamedArray(L"parameters", Array{});
        Obj code = function && Is(function.get(), functionType) ? functionCode(function.get()) : nullptr;
        auto positionalOnly = code ? Own(attr(code, "co_posonlyargcount")) : Own(nullptr);
        auto flags = code ? Own(attr(code, "co_flags")) : Own(nullptr);
        auto variables = code ? Own(attr(code, "co_varnames")) : Own(nullptr);
        auto annotations = function ? Own(attr(function.get(), "__annotations__")) : Own(nullptr);
        if (!annotations) clear();
        auto positionalCount = positionalOnly ? asLong(positionalOnly.get()) : 0;
        auto codeFlags = flags ? asLong(flags.get()) : 0;
        Flag(result,L"coroutine",(codeFlags & 128) != 0);
        for (uint32_t i = bound ? 1u : 0u; i < declared.Size(); ++i) {
            auto parameter = declared.GetObjectAt(i); auto parameterName = Text(parameter, L"name");
            Object field;
            auto annotation = annotations && Is(annotations.get(), dictType) ? dictGet(annotations.get(), parameterName.c_str()) : nullptr;
            std::string typeName = annotation ? (Is(annotation, stringType) ? String(annotation) : Is(annotation, typeType) ? String(Own(attr(annotation, "__name__")).get()) : "") : "";
            if (!typeName.empty()) Text(field, L"x-python-annotation", typeName);
            if (i < positionalCount) Flag(parameter, L"positionalOnly", true);
            Text(field, L"description", "宿主真实参数；复杂对象使用本会话返回的 {$object: objectId} 引用。");
            properties.Insert(winrt::to_hstring(parameterName), field);
            if (parameter.GetNamedBoolean(L"required", false)) required.Append(Value::CreateStringValue(winrt::to_hstring(parameterName)));
            parameters.Append(parameter);
        }
        auto extraIndex = declared.Size();
        for (auto flag : {4LL, 8LL}) if ((codeFlags & flag) && variables && extraIndex < static_cast<uint32_t>(tupleSize(variables.get()))) {
            auto parameterName = String(tupleGet(variables.get(), extraIndex++));
            Object field, parameter; Text(field, L"type", flag == 4 ? "array" : "object");
            Text(parameter, L"name", parameterName); Text(parameter, L"kind", flag == 4 ? "varargs" : "kwargs");
            Flag(parameter, L"required", false); properties.Insert(winrt::to_hstring(parameterName), field); parameters.Append(parameter);
        }
        if (!code) {
            properties.Insert(L"args", Object::Parse(L"{\"type\":\"array\"}"));
            properties.Insert(L"kwargs", Object::Parse(L"{\"type\":\"object\"}"));
            Flag(result, L"rawArguments", true);
        }
        schema.Insert(L"properties", properties); schema.Insert(L"required", required);
        result.Insert(L"namedInputSchema", schema);
        auto rawSchema=Object::Parse(LR"({"type":"object","properties":{"$args":{"type":"array"},"$kwargs":{"type":"object"}},"anyOf":[{"required":["$args"]},{"required":["$kwargs"]}],"additionalProperties":false})");
        Object combined; Array forms; forms.Append(schema); forms.Append(rawSchema); combined.Insert(L"anyOf",forms);
        result.Insert(L"inputSchema", combined); result.Insert(L"parameters", parameters);
        return result;
    }
    Object ApiField(Obj owner, const std::string& name, Obj value) {
        Object contract;
        if(!value)return contract;
        auto kind = TypeName(value);
        auto valueType = Own(type(value));
        auto valueModule = valueType ? ApiTypeAttribute(valueType.get(), "__module__") : Own(nullptr);
        const bool cachedProperty = kind == "cached_property" && valueModule && String(valueModule.get()) == "functools";
        if (Is(value, functionType) || ApiClass(value) || kind == "method_descriptor" || kind == "builtin_function_or_method" || kind == "staticmethod" || kind == "classmethod") return contract;
        Text(contract, L"name", name); Text(contract, L"kind", "field");
        Text(contract, L"valueType", kind); Text(contract, L"effect", "readOnly"); Flag(contract,L"sensitive",Sensitive(name));
        Flag(contract,L"directData",!cachedProperty&&kind!="property"&&kind!="Property"&&kind.find("descriptor")==std::string::npos);
        Flag(contract, L"writable", true);
        if (kind == "property" || cachedProperty) {
            auto getter = Own(attr(value, cachedProperty ? "func" : "fget"));
            auto setter = cachedProperty ? Own(nullptr) : Own(attr(value, "fset"));
            if (!getter || getter.get() == none || !ApiOwned(getter.get())) { clear(); return Object{}; }
            Text(contract, L"effect", "hostCommand");
            Flag(contract, L"evaluatedProperty", true);
            Flag(contract, L"writable", setter && setter.get() != none && ApiOwned(setter.get()));
        }
        std::ostringstream fingerprint; fingerprint << owner << ':' << name << ':' << kind;
        if (kind == "property" || cachedProperty) fingerprint << ':' << value;
        Text(contract, L"contractFingerprint", fingerprint.str());
        return contract;
    }
    Obj ReadApiField(Obj owner, const std::string& name, bool evaluate = false) {
        auto value=ApiChild(owner,name);
        if(value){auto contract=ApiField(owner,name,value);if(!contract.GetNamedBoolean(L"directData",false)) {
            if (!evaluate || !contract.GetNamedBoolean(L"evaluatedProperty",false) || ApiClass(owner)) throw std::invalid_argument("字段没有可求值的读取契约");
            value=attr(owner,name.c_str());
        } else inc(value);}
        if (!value) { clear(); throw std::runtime_error("宿主字段读取失败"); }
        return value;
    }
    std::string ApiValueFingerprint(Obj value, unsigned depth = 0) {
        if (Scalar(value)) return winrt::to_string(ApiScalar(value).Stringify());
        if (depth < 12 && Is(value, dictType)) {
            auto keys = Own(dictKeys(value)); std::string text = "{";
            for (Size i = 0; keys && i < listSize(keys.get()); ++i) { auto key = listGet(keys.get(), i); text += ApiValueFingerprint(key,depth+1) + ":" + ApiValueFingerprint(dictItem(value,key), depth + 1) + ";"; }
            return text + "}";
        }
        if (depth < 12 && TypeName(value) == "list") {
            std::string text = "["; for (Size i = 0; i < listSize(value); ++i) text += ApiValueFingerprint(listGet(value, i), depth + 1) + ";"; return text + "]";
        }
        std::ostringstream text; text << value; return text.str();
    }
    void WriteApiField(Obj owner, const std::string& name, json::IJsonValue value, const ObjectResolver& resolve) {
        auto current = Own(ReadApiField(owner, name, true));
        auto replacement = ApiArgument(value, resolve);
        if (Is(current.get(), floatType) && value.ValueType() == json::JsonValueType::Number) replacement = Own(newDouble(value.GetNumber()));
        auto status=Is(owner,dictType)?setString(owner,name.c_str(),replacement.get()):setAttr?setAttr(owner,name.c_str(),replacement.get()):-1;
        if (status < 0) { clear(); throw std::runtime_error("宿主字段写入失败"); }
        for (auto* cache : {&apiClassDictionaries,&apiObjectDictionaries}) {
            auto found=cache->find(owner);
            if (found!=cache->end()) {dec(found->second);cache->erase(found);}
        }
    }
    void VisitApi(Obj root, const Object& selector, const ApiVisitor& visitor,
                  std::map<Obj, bool>& visited, unsigned depth = 0) {
        if (!root || !ApiOwned(root) || visited.contains(root) || depth > 12) return;
        visited[root] = true;
        auto dictionary = ApiDictionary(root); if (!dictionary) return;
        auto keys = Own(dictKeys(dictionary.get())); if (!keys) { clear(); return; }
        // 只读取类型本身的声明位置。字段值不参与说明匹配，也不执行属性 getter。
        std::string moduleName, ownerName;
        if (Is(root,moduleType)) {
            if (auto module = dictGet(dictionary.get(),"__name__")) moduleName=String(module);
        } else if (!Is(root,dictType)) {
            auto klass=ApiClass(root)?Own((inc(root),root)):Own(type(root));
            if (klass) {
                auto module=ApiTypeAttribute(klass.get(),"__module__");
                auto owner=ApiTypeAttribute(klass.get(),"__qualname__");
                if (module && owner) {moduleName=String(module.get());ownerName=String(owner.get());}
            }
        }
        std::vector<std::string> names;
        for (Size i = 0; i < listSize(keys.get()); ++i) {
            auto name = String(listGet(keys.get(), i));
            if (!name.empty() && !name.starts_with("__")) names.push_back(name);
        }
        std::sort(names.begin(), names.end());
        for (const auto& name : names) {
            auto value = dictGet(dictionary.get(), name.c_str());
            auto kind = TypeName(value);
            if (Is(value, functionType) || ApiClass(value) || kind == "staticmethod" || kind == "classmethod") {
                auto contract = ApiContract(root, name);
                if (contract.Size()) visitor(root, selector, contract);
            } else {
                auto field = ApiField(root, name, value);
                if (field.Size()) {
                    if (!moduleName.empty()) {
                        Text(field,L"declaredModule",moduleName);
                        Text(field,L"qualifiedName",ownerName.empty()?name:ownerName+"."+name);
                    }
                    visitor(root, selector, field);
                }
            }
            if (!value || Is(value, functionType) || Is(value, dictType) || Is(value, moduleType) || !ApiOwned(value)) continue;
            auto child = Object::Parse(selector.Stringify());
            auto path = child.GetNamedArray(L"path", Array{}); path.Append(Value::CreateStringValue(winrt::to_hstring(name)));
            child.Insert(L"path", path); VisitApi(value, child, visitor, visited, depth + 1);
        }
    }
    Ref ApiArgument(json::IJsonValue value, const ObjectResolver& resolve, unsigned depth = 0) {
        if (depth > 12) throw std::invalid_argument("参数结构过深");
        if (value.ValueType() == json::JsonValueType::Object) {
            auto object = value.GetObject();
            if(object.Size()==1 && object.HasKey(L"$tuple")) {
                auto array=object.GetNamedArray(L"$tuple");auto tuple=Own(newTuple(array.Size()));
                for(uint32_t i=0;i<array.Size();++i){auto next=ApiArgument(array.GetAt(i),resolve,depth+1);if(!next||setTuple(tuple.get(),i,next.release())<0)throw std::invalid_argument("元组参数无效");}return tuple;
            }
            if(object.Size()==1 && object.HasKey(L"$mapping")) {
                auto result=Own(newDict());for(auto pair:object.GetNamedArray(L"$mapping")){auto items=pair.GetArray();if(items.Size()!=2)throw std::invalid_argument("映射参数无效");auto key=ApiArgument(items.GetAt(0),resolve,depth+1),next=ApiArgument(items.GetAt(1),resolve,depth+1);if(!key||!next||dictSet(result.get(),key.get(),next.get())<0)throw std::invalid_argument("映射参数无效");}return result;
            }
            if (object.Size() == 1 && object.HasKey(L"$integer")) {
                auto text=Text(object,L"$integer");
                if (text.empty() || text.find_first_not_of("-0123456789")!=std::string::npos || !bigInteger) throw std::invalid_argument("整数参数无效");
                auto number=Own(bigInteger(text.c_str(),nullptr,10));if(!number){clear();throw std::invalid_argument("整数参数无效");}return number;
            }
            if (object.Size() == 1 && object.HasKey(L"$object")) {
                auto found = resolve(Text(object, L"$object"));
                if (!found) throw std::invalid_argument("宿主对象引用已失效");
                return Own((inc(found), found));
            }
            auto result = Own(newDict());
            for (auto entry : object) {
                auto next = ApiArgument(entry.Value(), resolve, depth + 1);
                if (!next || setString(result.get(), winrt::to_string(entry.Key()).c_str(), next.get()) < 0) throw std::invalid_argument("参数字典转换失败");
            }
            return result;
        }
        if (value.ValueType() == json::JsonValueType::Array) {
            auto result = Own(newList(0));
            for (auto item : value.GetArray()) {
                auto next = ApiArgument(item, resolve, depth + 1);
                if (!next || appendList(result.get(), next.get()) < 0) throw std::invalid_argument("参数列表转换失败");
            }
            return result;
        }
        if(value.ValueType()==json::JsonValueType::String){auto text=winrt::to_string(value.GetString());return Own(newSizedString?newSizedString(text.data(),static_cast<Size>(text.size())):newString(text.c_str()));}
        return FromJson(value);
    }
    Obj CallApi(Obj owner, const std::string& name, const Object& arguments, const ObjectResolver& resolve) {
        auto contract = ApiContract(owner, name); auto callable = ApiCallable(owner, name);
        if (!callable || !contract.Size()) throw std::invalid_argument("宿主方法已变化");
        Array positional; Object keywords;
        if (arguments.HasKey(L"$args") || arguments.HasKey(L"$kwargs")) {
            for (auto entry : arguments) if (entry.Key()!=L"$args" && entry.Key()!=L"$kwargs") throw std::invalid_argument("原始参数不能混用命名形式");
            positional=arguments.GetNamedArray(L"$args",Array{}); keywords=arguments.GetNamedObject(L"$kwargs",Object{});
        } else if (contract.GetNamedBoolean(L"rawArguments", false)) {
            positional = arguments.GetNamedArray(L"args", Array{}); keywords = arguments.GetNamedObject(L"kwargs", Object{});
        } else {
            auto schema = contract.GetNamedObject(L"namedInputSchema");
            auto properties = schema.GetNamedObject(L"properties");
            for (auto entry : arguments) if (!properties.HasKey(entry.Key())) throw std::invalid_argument("参数不在当前方法签名内");
            for (auto required : schema.GetNamedArray(L"required")) if (!arguments.HasKey(required.GetString())) throw std::invalid_argument("缺少宿主方法的必填参数");
            for (auto entry : contract.GetNamedArray(L"parameters")) {
                auto parameter = entry.GetObject(); auto key = winrt::to_hstring(Text(parameter, L"name"));
                if (!arguments.HasKey(key)) continue;
                auto value = arguments.Lookup(key); auto kind = Text(parameter, L"kind");
                if (kind == "varargs") for (auto item : value.GetArray()) positional.Append(item);
                else if (kind == "kwargs") for (auto item : value.GetObject()) keywords.Insert(item.Key(), item.Value());
                else if (parameter.GetNamedBoolean(L"positionalOnly", false)) positional.Append(value);
                else keywords.Insert(key, value);
            }
        }
        auto tuple = Own(newTuple(positional.Size())); auto named = ApiArgument(keywords, resolve);
        for (uint32_t i = 0; i < positional.Size(); ++i) {
            auto value = ApiArgument(positional.GetAt(i), resolve);
            if (!value || setTuple(tuple.get(), i, value.release()) < 0) throw std::invalid_argument("位置参数转换失败");
        }
        auto result = call(callable.get(), tuple.get(), named.get());
        if (!result) { clear(); throw std::runtime_error("宿主方法抛出异常；调用结果需核实，不能自动重放"); }
        return result;
    }
    Obj CallObject(Obj callable,const Array& positional,const Object& keywords,const ObjectResolver& resolve) {
        auto tuple=Own(newTuple(positional.Size())),named=ApiArgument(keywords,resolve);
        for(uint32_t i=0;i<positional.Size();++i){auto value=ApiArgument(positional.GetAt(i),resolve);if(!value||setTuple(tuple.get(),i,value.release())<0)throw std::invalid_argument("对象参数转换失败");}
        auto result=call(callable,tuple.get(),named.get());if(!result){clear();throw std::runtime_error("宿主对象调用失败");}return result;
    }
    Obj AwaitObject(Obj coroutine,Obj loop,Obj modules) {
        auto asyncio=dictGet(modules,"asyncio");if(!asyncio||!Is(asyncio,moduleType))throw std::invalid_argument("宿主尚未加载 asyncio");
        auto dictionary=moduleDict(asyncio);auto current=Own(nullptr);
        if(!loop){auto getter=dictGet(dictionary,"get_running_loop");current=Own(getter?callNoArgs(getter):nullptr);if(!current){clear();throw std::invalid_argument("请提供宿主现存事件循环对象引用");}loop=current.get();}
        auto runner=dictGet(dictionary,"run_coroutine_threadsafe");auto tuple=Own(newTuple(2));inc(coroutine);inc(loop);setTuple(tuple.get(),0,coroutine);setTuple(tuple.get(),1,loop);
        auto future=runner?call(runner,tuple.get(),nullptr):nullptr;if(!future){clear();throw std::runtime_error("未能把协程提交到宿主事件循环");}return future;
    }
    Object PollObject(Obj future,const ObjectSaver& save) {
        auto done=Own(attr(future,"done"));auto ready=Own(done?callNoArgs(done.get()):nullptr);Object out;
        if(!ready){clear();return Error("future_unavailable","异步调用对象已不可用");}
        if(!truth(ready.get())){Text(out,L"state","running");return out;}
        auto getter=Own(attr(future,"result"));auto result=Own(getter?callNoArgs(getter.get()):nullptr);
        if(!result){clear();Text(out,L"state","failed");Text(out,L"error","宿主异步调用未成功，请读取宿主日志核实。");return out;}
        Text(out,L"state","completed");out.Insert(L"result",ApiResult(result.get(),save));return out;
    }
    json::IJsonValue ApiScalar(Obj object) {
        if(Is(object,stringType))return Value::CreateStringValue(winrt::to_hstring(String(object)));
        if(Is(object,longType)) {
            auto number=asLong(object);bool overflow=occurred()!=nullptr;if(overflow)clear();
            if(overflow||number < -9007199254740991LL||number > 9007199254740991LL){auto text=Own(stringValue(object));Object value;Text(value,L"$integer",String(text.get()));return value;}
        }
        return ScalarValue(object);
    }
    json::IJsonValue ApiResult(Obj object, const ObjectSaver& save, unsigned depth = 0) {
        if (Scalar(object)) return ApiScalar(object);
        if (depth < 12 && Is(object, dictType)) {
            Object result; auto keys = Own(dictKeys(object));
            bool named=true;for(Size i=0;keys&&i<listSize(keys.get());++i)if(!Is(listGet(keys.get(),i),stringType))named=false;
            if(!named){Array pairs;for(Size i=0;keys&&i<listSize(keys.get());++i){auto key=listGet(keys.get(),i);Array pair;pair.Append(ApiResult(key,save,depth+1));pair.Append(ApiResult(dictItem(object,key),save,depth+1));pairs.Append(pair);}Object mapped;mapped.Insert(L"$mapping",pairs);return mapped;}
            for (Size i = 0; keys && i < listSize(keys.get()); ++i) {
                auto key = String(listGet(keys.get(), i)); if (key.empty()) continue;
                if (Sensitive(key)) { Object masked; Flag(masked, L"redacted", true); result.Insert(winrt::to_hstring(key), masked); }
                else result.Insert(winrt::to_hstring(key), ApiResult(dictGet(object, key.c_str()), save, depth + 1));
            }
            return result;
        }
        if (depth < 12 && TypeName(object) == "list") {
            Array result; for (Size i = 0; i < listSize(object); ++i) result.Append(ApiResult(listGet(object, i), save, depth + 1)); return result;
        }
        if (depth < 12 && TypeName(object) == "tuple") {
            Array result; for (Size i = 0; i < tupleSize(object); ++i) result.Append(ApiResult(tupleGet(object, i), save, depth + 1)); Object tuple;tuple.Insert(L"$tuple",result);return tuple;
        }
        Object result;auto reference=save(object);if(!reference.empty())Text(result,L"$object",reference);else Flag(result,L"metadataOnly",true);Text(result, L"pythonType", TypeName(object)); return result;
    }
    // 只定位现存唯一实例；不构造对象。重命名或迁移后的宿主类可据现场模块元数据指定。
    auto Root(const std::string& target, Obj modules, Obj known = nullptr) {
        if (!Ready() || !modules) return Own(nullptr);
        if (known) return Own((inc(known), known));
        if (target == "modules") return Own((inc(modules), modules));
        if (target.rfind("module:", 0) == 0) {
            auto name = target.substr(7);
            auto module = OwnedModule(name) ? dictGet(modules, name.c_str()) : nullptr;
            return Own(module ? (inc(module), module) : nullptr);
        }
        if (target.rfind("instance:", 0) != 0) return Own(nullptr);
        auto full = target.substr(9); auto split = full.find_last_of('.');
        if (split == std::string::npos || !OwnedModule(full.substr(0, split))) return Own(nullptr);
        auto module = dictGet(modules, full.substr(0, split).c_str());
        auto klass = module && Is(module, moduleType) ? dictGet(moduleDict(module), full.substr(split + 1).c_str()) : nullptr;
        if (!klass || !Is(klass, typeType)) return Own(nullptr);
        auto gc = dictGet(modules, "gc");
        auto getObjects = gc && Is(gc, moduleType) ? dictGet(moduleDict(gc), "get_objects") : nullptr;
        if (!getObjects) return Own(nullptr);
        auto objects = Own(callNoArgs(getObjects));
        if (!objects) { clear(); return Own(nullptr); }
        Ref found = Own(nullptr);
        auto n = listSize(objects.get());
        for (Size i = 0; i < n; ++i) {
            auto item = listGet(objects.get(), i);
            if (!Is(item, klass)) continue;
            if (found) return Own(nullptr);
            found = Own((inc(item), item));
        }
        return found;
    }
    Object Prepare(Obj root, const Object& args, const Guard& guard) {
        if (!GapRequest(args)) return GapError();
        if (!ActionReady()) return Error("dynamic_unavailable", "当前解释器缺少动态调用所需 C API");
        auto gap = LoadReceipt(Text(args, L"gapId"), "gap");
        auto candidate = LoadReceipt(Text(args, L"memberId"), "member");
        if (Text(candidate, L"gapId") != Text(args, L"gapId")) return Error("gap_conflict", "成员不属于本次缺口检查");
        auto owner = Resolve(root, candidate);
        auto dictionary = owner ? Dictionary(owner.get()) : Own(nullptr);
        auto name = Text(candidate, L"member");
        auto value = dictionary ? dictGet(dictionary.get(), name.c_str()) : nullptr;
        if (!value || UnsafeName(name) || Fingerprint(owner.get(), value, name) != Text(candidate, L"fingerprint"))
            return Error("member_changed", "目标对象或成员已变化，请重新检查");
        auto operation = Text(args, L"operation");
        Object payload;
        for (auto key : {L"arguments", L"keywords", L"value"}) if (args.HasKey(key)) payload.Insert(key, args.Lookup(key));
        Text(payload, L"operation", operation);
        auto denied = guard(candidate, payload);
        if (!denied.empty()) return Error("use_regular_or_denied", denied);
        Object preview; Text(preview, L"target", Text(candidate, L"target"));
        preview.Insert(L"path", candidate.GetNamedArray(L"path", Array{})); Text(preview, L"member", name);
        Text(preview, L"operation", operation); Text(preview, L"gapObservation", Text(gap, L"observation"));
        Text(preview, L"purpose", Text(args, L"purpose"));
        if (Text(args, L"purpose").size() < 8) return Error("purpose_required", "需要本次操作的具体目的与语义依据");
        if (operation == "invoke") {
            if (!CallableFunction(owner.get(), value)) return Error("method_unavailable", "只调用已加载宿主自己的 Python 方法，不调用构造器、未知 descriptor 或外部运行时函数");
            auto metadata = Member(name, value);
            if (metadata.HasKey(L"parameters")) for (auto p : metadata.GetNamedArray(L"parameters"))
                if (UnsafeName(Text(p.GetObject(), L"name"))) return Error("parameter_forbidden", "方法参数涉及凭据、路径或代码执行，请使用专用受限接口");
            auto positional = args.GetNamedArray(L"arguments", Array{});
            auto keywords = args.GetNamedObject(L"keywords", Object{});
            if (positional.Size() > 32 || keywords.Size() > 32) return Error("invalid_request", "动态调用参数超过 32 项");
            // 只做值转换核对；准备阶段不调用业务方法。
            for (auto v : positional) { auto check = FromJson(v); if (!check) throw std::runtime_error("参数转换失败"); }
            auto check = FromJson(keywords); if (!check) throw std::runtime_error("参数转换失败");
            payload.Insert(L"arguments", positional); payload.Insert(L"keywords", keywords);
            preview.Insert(L"arguments", positional); preview.Insert(L"keywords", keywords);
            preview.Insert(L"signature", metadata);
            Flag(preview, L"boundSelf", BindSelf(owner.get(), value, name));
            Text(preview, L"verification", "调用返回只证明该方法返回；业务完成须用现场状态核验");
        } else if (operation == "set") {
            auto direct = DirectDictionary(owner.get());
            auto old = direct ? dictGet(direct.get(), name.c_str()) : nullptr;
            if (!old || !Scalar(old) || !args.HasKey(L"value")) return Error("field_unavailable", "只修改已有实例或字典中的简单字段，不创建字段、不执行 setter descriptor");
            auto next = Is(old, floatType) && args.Lookup(L"value").ValueType() == json::JsonValueType::Number
                ? Own(newDouble(args.Lookup(L"value").GetNumber())) : FromJson(args.Lookup(L"value"));
            if (!next || !Scalar(next.get()) || TypeName(next.get()) != TypeName(old)) return Error("type_conflict", "动态字段保持现有简单类型");
            auto before = ScalarValue(old); preview.Insert(L"before", before); preview.Insert(L"after", args.Lookup(L"value"));
            payload.Insert(L"before", before);
            Text(preview, L"verification", "原位修改并回读；仅保证运行时字段，不假定已保存到磁盘");
        } else return Error("invalid_operation", "operation 只接受 invoke/set");
        candidate.Insert(L"payload", payload); candidate.Insert(L"preview", preview);
        Text(candidate, L"gapId", Text(args, L"gapId"));
        Object out; Text(out, L"planId", StoreReceipt("plan", candidate));
        out.Insert(L"preview", preview); Flag(out, L"prepared", true); Flag(out, L"executed", false);
        out.Insert(L"expiresInMs", Value::CreateNumberValue(300000));
        Text(out, L"next", "仅在预览符合本次用户目标与授权时提交一次对应动态写工具；不缓存、不保存快捷任务、不自动重试。");
        return out;
    }
    Object Execute(Obj root, const Object& plan, const Guard& guard) {
        auto payload = plan.GetNamedObject(L"payload");
        auto owner = Resolve(root, plan); auto dictionary = owner ? Dictionary(owner.get()) : Own(nullptr);
        auto name = Text(plan, L"member"), operation = Text(payload, L"operation");
        auto value = dictionary ? dictGet(dictionary.get(), name.c_str()) : nullptr;
        if (!value || Fingerprint(owner.get(), value, name) != Text(plan, L"fingerprint"))
            return Error("member_changed", "对象、字段或方法签名已变化，本次未执行");
        auto denied = guard(plan, payload);
        if (!denied.empty()) return Error("use_regular_or_denied", denied);
        Object out; Flag(out, L"fallbackOnly", true);
        if (operation == "set") {
            auto direct = DirectDictionary(owner.get()); auto old = direct ? dictGet(direct.get(), name.c_str()) : nullptr;
            if (!old || ScalarValue(old).Stringify() != payload.Lookup(L"before").Stringify())
                return Error("revision_conflict", "字段值已变化，本次未执行");
            auto next = Is(old, floatType) && payload.Lookup(L"value").ValueType() == json::JsonValueType::Number
                ? Own(newDouble(payload.Lookup(L"value").GetNumber())) : FromJson(payload.Lookup(L"value"));
            if (!next || setString(direct.get(), name.c_str(), next.get()) < 0) { clear(); return Error("outcome_unknown", "字段写入异常，不自动重试"); }
            auto readback = dictGet(direct.get(), name.c_str());
            bool verified = readback && Scalar(readback) && ScalarValue(readback).Stringify() == payload.Lookup(L"value").Stringify();
            Flag(out, L"applied", true); Flag(out, L"verified", verified);
            Text(out, L"persistence", "runtimeOnly");
        } else {
            if (!CallableFunction(owner.get(), value)) return Error("method_changed", "目标已不再是可调用宿主方法，本次未执行");
            auto callable = BindSelf(owner.get(), value, name) ? Own(newMethod(value, owner.get())) : Own((inc(value), value));
            auto positional = payload.GetNamedArray(L"arguments");
            auto tuple = Own(newTuple(positional.Size())); auto keywords = FromJson(payload.GetNamedObject(L"keywords"));
            if (!callable || !tuple || !keywords) throw std::runtime_error("动态调用参数分配失败");
            for (uint32_t i = 0; i < positional.Size(); ++i) {
                auto py = FromJson(positional.GetAt(i)); if (!py) throw std::runtime_error("参数转换失败");
                if (setTuple(tuple.get(), i, py.release()) < 0) throw std::runtime_error("参数转换失败");
            }
            auto result = Own(call(callable.get(), tuple.get(), keywords.get()));
            if (!result) { clear(); return Error("outcome_unknown", "宿主方法抛出异常，可能已产生副作用；请核实现场，不自动重试"); }
            Flag(out, L"returned", true); Flag(out, L"executionVerified", false); Text(out, L"returnType", TypeName(result.get()));
            if (result.get() == none || Is(result.get(), boolType) || Is(result.get(), longType) || Is(result.get(), floatType))
                out.Insert(L"result", ScalarValue(result.get()));
            Text(out, L"resultMeaning", "方法已返回；这不是任务接纳、停止或业务完成证明。复杂返回对象及未知文本不直接展开。");
        }
        return out;
    }
    bool Ready() const {
        return inc && dec && type && attr && genericDict && moduleDict && dictCopy && dictKeys && dictGet && dictSet &&
            listSize && listGet && tupleSize && tupleGet && utf8 && clear && callNoArgs && functionCode && asLong &&
            typeType && moduleType && dictType && stringType && functionType && methodType && none;
    }
    Object Inspect(Obj root, const Object& args) {
        if (!GapRequest(args)) return GapError();
        // Qt GUI 不一定初始化过 COM；只为本次元数据 JSON 激活准备套间。
        thread_local bool apartment = [] {
            try { winrt::init_apartment(winrt::apartment_type::multi_threaded); } catch (...) {}
            return true;
        }();
        (void)apartment;
        if (!Ready()) return Error("inspection_unavailable", "当前解释器缺少被动检查所需 C API；未执行动态属性读取回退");
        if (!root) return Error("root_unavailable", "目标根对象未加载；可检查 modules 或已加载业务模块");
        int offset = Page(args, L"offset", 0, 1000000), limit = Page(args, L"limit", 20, 50);
        if (limit < 1) return Error("invalid_request", "limit 必须为 1..50");
        auto current = Own((inc(root), root));
        Array path;
        if (args.HasKey(L"path")) path = args.GetNamedArray(L"path");
        if (path.Size() > 8) return Error("invalid_request", "path 最多 8 层");
        for (auto segment : path) {
            if (segment.ValueType() != json::JsonValueType::String) return Error("invalid_request", "path 只接受成员名");
            auto name = winrt::to_string(segment.GetString());
            if (name.empty() || name.size() > 256 || Sensitive(name)) return Error("member_forbidden", "不检查敏感或无效成员");
            auto dict = Dictionary(current.get());
            auto next = dict ? dictGet(dict.get(), name.c_str()) : nullptr;
            if (!next) return Error("static_member_unavailable", "静态字典中没有此成员；不会求值 property、调用 getter 或创建对象");
            inc(next); current = Own(next);
        }
        auto dictionary = Dictionary(current.get());
        if (!dictionary) return Error("static_members_unavailable", "该对象不支持被动字典检查；未调用动态属性或宿主方法");
        auto keys = Own(dictKeys(dictionary.get()));
        if (!keys) { clear(); return Error("inspection_failed", "读取成员名失败"); }
        std::vector<std::string> names;
        auto n = listSize(keys.get());
        auto needle = Text(args, L"query");
        for (Size i = 0; i < n; ++i) {
            auto name = String(listGet(keys.get(), i));
            if (!name.empty() && (needle.empty() || name.find(needle) != std::string::npos)) names.push_back(name);
        }
        std::sort(names.begin(), names.end());
        auto end = (std::min)(names.size(), static_cast<size_t>(offset) + limit);
        Array members;
        auto gapId = Text(args, L"gapId");
        if (!gapId.empty()) (void)LoadReceipt(gapId, "gap");
        bool dynamicOwner = ActionReady() && Text(args, L"target") != "modules" && Owned(root) && Owned(current.get());
        for (size_t i = offset; i < end; ++i) {
            auto value = dictGet(dictionary.get(), names[i].c_str());
            auto member = Member(names[i], value);
            if (dynamicOwner && !gapId.empty() && !UnsafeName(names[i])) {
                auto direct = DirectDictionary(current.get());
                bool canSet = Scalar(value) && direct && dictGet(direct.get(), names[i].c_str()) == value;
                bool canInvoke = CallableFunction(current.get(), value);
                if (canSet || canInvoke) {
                    auto candidate = Candidate(current.get(), names[i], value, args);
                    Text(candidate, L"gapId", gapId);
                    Text(member, L"memberId", StoreReceipt("member", candidate));
                    Flag(member, L"canPrepareInvoke", canInvoke); Flag(member, L"canPrepareSet", canSet);
                }
            }
            members.Append(member);
        }
        Object out; Text(out, L"source", "runtimeStaticMetadata"); Text(out, L"target", Text(args, L"target"));
        Text(out, L"valueType", TypeName(current.get())); out.Insert(L"path", path); out.Insert(L"members", members);
        out.Insert(L"total", Value::CreateNumberValue(static_cast<double>(names.size())));
        if (end < names.size()) out.Insert(L"nextOffset", Value::CreateNumberValue(static_cast<double>(end)));
        else out.Insert(L"nextOffset", Value::CreateNullValue());
        Flag(out, L"executionVerified", false); Flag(out, L"fallbackOnly", true);
        Text(out, L"next", "存在成员不代表语义已核验。确需补足时，使用本次 gapId/memberId 先预览；符合用户授权才一次性执行。已有业务接口仍优先，禁止从名称猜效果。");
        return out;
    }
};
} // namespace pudding::disclosure
