// 当前宿主本体的公共 Python 接口；独立于 MCP 以及业务工具的固定目录。
#pragma once
#include "python_view.hpp"
#include <chrono>

namespace pudding::disclosure {
template<class PyObject> class PythonRuntime {
    using Obj = PyObject*;
    using Size = intptr_t;
    HMODULE module_;
    std::vector<std::string> prefixes_;
    std::map<std::string, Obj> objects_;
    std::map<std::string,bool> awaited_,futures_;
    size_t nextObject_ = 0;
    void (*inc_)(Obj);
    void (*dec_)(Obj);
    Obj (*modules_)();
    Obj (*keys_)(Obj);
    Obj (*get_)(Obj, const char*);
    Size (*size_)(Obj);
    Obj (*item_)(Obj, Size);
    Size (*dictSize_)(Obj);
    const char* (*utf8_)(Obj);
    struct Binding { Obj owner; Object contract; std::string fingerprint; };
    std::map<std::string, Binding> bindings_;
    std::map<Obj,bool> pinned_;
    Object cachedCatalog_{nullptr};
    Size moduleCount_=-1;
    bool dirty_=true;
    std::chrono::steady_clock::time_point built_{};
    std::string version_;
    static std::string Hash(const std::string& text) { return std::to_string(std::hash<std::string>{}(text)); }
    std::string Save(Obj object) {
        for (const auto& [id, value] : objects_) if (value == object) return id;
        auto id = "object-" + std::to_string(++nextObject_);
        inc_(object); objects_[id] = object;dirty_=true; return id;
    }
    void Build(PythonView<PyObject>& view, const std::map<std::string, Obj>& roots) {
        cachedCatalog_=nullptr;bindings_.clear();for(auto item:pinned_)dec_(item.first);pinned_.clear();std::map<Obj, bool> visited;
        auto visitor = [this](Obj owner, const Object& selector, const Object& contract) {
            auto name = Text(contract, L"name"); auto target = Text(selector, L"target");
            std::string id = "runtime." + target;
            for (auto part : selector.GetNamedArray(L"path", Array{})) id += "." + winrt::to_string(part.GetString());
            id += "." + name;
            Object entry = Object::Parse(contract.Stringify());
            if(!pinned_.contains(owner)){inc_(owner);pinned_[owner]=true;}
            Text(entry, L"methodId", id); Text(entry, L"group", "runtime");
            Flag(entry, L"callable", true);
            Text(entry, L"displayName", Text(contract, L"qualifiedName").empty() ? id : Text(contract, L"qualifiedName"));
            Text(entry, L"summary", Text(contract, L"documentation").empty() ? "宿主当前已加载对象的真实本体接口，包含内部业务成员" : Text(contract, L"documentation"));
            Text(entry, L"source", "runtime:" + Text(contract, L"declaredModule"));
            Text(entry, L"methodVersion", Hash(Text(contract, L"contractFingerprint") + winrt::to_string(contract.Stringify())));
            entry.Remove(L"contractFingerprint"); entry.Insert(L"selector", selector);
            if (Text(contract, L"kind") == "field") {
                Object schema; Text(schema, L"type", "object"); Flag(schema, L"additionalProperties", false);
                schema.Insert(L"properties", Object{}); entry.Insert(L"inputSchema", schema);
                Text(entry, L"fieldOperation", "get"); Text(entry, L"methodId", id + ".get");
                bindings_.emplace(id + ".get", Binding{owner, entry,Text(contract,L"contractFingerprint")});
                if (contract.GetNamedBoolean(L"writable", false)) {
                    entry = Object::Parse(entry.Stringify()); Text(entry, L"fieldOperation", "set");
                    Text(entry, L"effect", "hostCommand"); Text(entry, L"methodId", id + ".set");
                    entry.Insert(L"inputSchema", Object::Parse(LR"({"type":"object","properties":{"value":{},"valueVersion":{"type":"string"}},"required":["value","valueVersion"],"additionalProperties":false})"));
                    bindings_.emplace(id + ".set", Binding{owner, entry,Text(contract,L"contractFingerprint")});
                }
            } else bindings_.emplace(id, Binding{owner, entry,Text(contract,L"contractFingerprint")});
        };
        for (const auto& [name, root] : roots) { Object selector; Text(selector, L"target", name); view.VisitApi(root, selector, visitor, visited); }
        for (const auto& [name, root] : objects_) { Object selector; Text(selector, L"target", name); view.VisitApi(root, selector, visitor, visited); }
        auto modules = modules_(); auto keys = keys_(modules);
        std::vector<std::string> names;
        if (keys) {
            for (Size i = 0; i < size_(keys); ++i) {
                const char* text = utf8_(item_(keys, i)); if (!text) continue;
                std::string name(text);
                for (const auto& prefix : prefixes_) if (name == prefix || name.rfind(prefix + ".", 0) == 0) { names.push_back(name); break; }
            }
            dec_(keys);
        }
        std::sort(names.begin(), names.end());
        for (const auto& name : names) { Object selector; Text(selector, L"target", "module:" + name); view.VisitApi(get_(modules, name.c_str()), selector, visitor, visited); }
        std::string canonical;
        for (const auto& [id, binding] : bindings_) canonical += id + ":" + Text(binding.contract, L"methodVersion") + "\n";
        version_ = "python-" + Hash(canonical);
        moduleCount_=dictSize_(modules_());dirty_=false;built_=std::chrono::steady_clock::now();
    }
    Obj ResolveOwner(PythonView<PyObject>& view,const Object& descriptor,const std::map<std::string,Obj>& roots){
        auto selector=descriptor.GetNamedObject(L"selector");auto target=Text(selector,L"target");Obj root=nullptr;
        auto known=roots.find(target);if(known!=roots.end())root=known->second;
        else if(target.starts_with("module:"))root=get_(modules_(),target.substr(7).c_str());
        else{auto object=objects_.find(target);if(object!=objects_.end())root=object->second;}
        for(auto part:selector.GetNamedArray(L"path",Array{})){if(!root)return nullptr;root=view.ApiChild(root,winrt::to_string(part.GetString()));}return root;
    }
public:
    explicit PythonRuntime(HMODULE module, std::vector<std::string> prefixes) : module_(module), prefixes_(std::move(prefixes)) {
#define PD_RUNTIME_BIND(field, symbol) field = reinterpret_cast<decltype(field)>(::GetProcAddress(module, symbol))
        PD_RUNTIME_BIND(inc_, "Py_IncRef"); PD_RUNTIME_BIND(dec_, "Py_DecRef");
        PD_RUNTIME_BIND(modules_, "PyImport_GetModuleDict"); PD_RUNTIME_BIND(keys_, "PyDict_Keys");
        PD_RUNTIME_BIND(get_, "PyDict_GetItemString"); PD_RUNTIME_BIND(size_, "PyList_Size");
        PD_RUNTIME_BIND(item_, "PyList_GetItem"); PD_RUNTIME_BIND(utf8_, "PyUnicode_AsUTF8");
        PD_RUNTIME_BIND(dictSize_,"PyDict_Size");
#undef PD_RUNTIME_BIND
    }
    Object Handle(const std::string& route, const Object& args, const std::map<std::string, Obj>& roots) {
        PythonView<PyObject> view(module_, prefixes_);
        if (!view.ActionReady()) return Error("runtime_unavailable", "当前解释器缺少本体接口所需 C API");
        if(route=="/runtime/call"||route=="/runtime/await"||route=="/runtime/poll") {
            auto id=Text(args,L"objectId");auto found=objects_.find(id);if(found==objects_.end())return Error("object_unavailable","本会话没有此对象引用");
            auto resolve=[this](const std::string& name){auto item=objects_.find(name);return item==objects_.end()?nullptr:item->second;};
            auto save=[this](Obj value){return Save(value);};
            try {
                if(route=="/runtime/poll"){if(!futures_.contains(id))return Error("invalid_object","该引用不是本通道创建的异步调用");return view.PollObject(found->second,save);}
                if(route=="/runtime/await") {
                    if(awaited_.contains(id))return Error("already_submitted","该协程已提交，不重复调度");
                    auto loop=resolve(Text(args,L"loopObjectId"));if(args.HasKey(L"loopObjectId")&&!loop)return Error("object_unavailable","事件循环引用已失效");auto future=view.AwaitObject(found->second,loop,modules_());auto futureId=Save(future);dec_(future);awaited_[id]=true;futures_[futureId]=true;
                    Object out;Flag(out,L"accepted",true);Text(out,L"objectId",futureId);Text(out,L"state","running");return out;
                }
                auto result=view.CallObject(found->second,args.GetNamedArray(L"arguments",Array{}),args.GetNamedObject(L"keywords",Object{}),resolve);
                Object out;Flag(out,L"returned",true);out.Insert(L"result",view.ApiResult(result,save));dec_(result);return out;
            } catch(const std::invalid_argument&){return Error("invalid_arguments","请核对对象参数、事件循环引用和真实类型契约");}
              catch(const std::exception&){return Error("outcome_unknown","宿主对象调用未获得完整结果，请核实现场，不自动重放");}
        }
        if (route == "/runtime/release") {
            auto id = Text(args, L"objectId"); auto found = objects_.find(id);
            if (found == objects_.end()) return Error("not_found", "本会话没有此对象引用");
            dec_(found->second); objects_.erase(found);awaited_.erase(id);futures_.erase(id);dirty_=true; Object result; Flag(result, L"released", true); return result;
        }
        bool expired=std::chrono::steady_clock::now()-built_>std::chrono::seconds(30);
        if(dirty_||dictSize_(modules_())!=moduleCount_||args.GetNamedBoolean(L"refresh",false)||(route=="/runtime/catalog"&&expired))Build(view, roots);
        if (route == "/runtime/catalog") {
            if(!cachedCatalog_){
                Object result; Array methods;
                for (const auto& [id, binding] : bindings_) {
                    Object entry = Object::Parse(binding.contract.Stringify());
                    for (auto key : {L"inputSchema", L"parameters", L"documentation", L"selector"}) if (entry.HasKey(key)) entry.Remove(key);
                    methods.Append(entry);
                }
                result.Insert(L"methods", methods); Text(result, L"catalogVersion", version_);
                result.Insert(L"total", Value::CreateNumberValue(static_cast<double>(methods.Size())));
                Flag(result,L"usesExistingObjectsOnly",true);Flag(result,L"mcpIndependent",true);cachedCatalog_=result;
            }
            if(args.GetNamedBoolean(L"all",false))return cachedCatalog_;
            auto query=Text(args,L"query");std::transform(query.begin(),query.end(),query.begin(),[](unsigned char value){return static_cast<char>(std::tolower(value));});
            auto offset=Page(args,L"offset",0,1000000),limit=Page(args,L"limit",100,1000);if(!limit)limit=1;
            Object result;Array page;unsigned total=0;
            for(auto value:cachedCatalog_.GetNamedArray(L"methods")){auto entry=value.GetObject();if(!query.empty()){auto text=Text(entry,L"methodId")+" "+Text(entry,L"displayName")+" "+Text(entry,L"summary");std::transform(text.begin(),text.end(),text.begin(),[](unsigned char c){return static_cast<char>(std::tolower(c));});if(text.find(query)==std::string::npos)continue;}if(total++<static_cast<unsigned>(offset)||page.Size()>=static_cast<unsigned>(limit))continue;page.Append(entry);}
            result.Insert(L"methods",page);result.Insert(L"total",Value::CreateNumberValue(total));result.Insert(L"offset",Value::CreateNumberValue(offset));result.Insert(L"limit",Value::CreateNumberValue(limit));
            result.Insert(L"nextOffset",offset+page.Size()<total?Value::CreateNumberValue(offset+page.Size()):Value::CreateNullValue());Text(result,L"catalogVersion",version_);Flag(result,L"mcpIndependent",true);return result;
        }
        auto found = bindings_.find(Text(args, L"methodId"));
        if (found == bindings_.end()) return Error("not_found", "当前宿主本体中没有此接口");
        auto owner=ResolveOwner(view,found->second.contract,roots);Object liveContract;
        if(owner){auto name=Text(found->second.contract,L"name");auto operation=Text(found->second.contract,L"fieldOperation");liveContract=operation.empty()?view.ApiContract(owner,name):view.ApiField(owner,name,view.ApiChild(owner,name));}
        if(owner!=found->second.owner||Text(liveContract,L"contractFingerprint")!=found->second.fingerprint){Build(view,roots);found=bindings_.find(Text(args,L"methodId"));if(found==bindings_.end())return Error("not_found","本体对象或方法已变化，请重新读取契约");}
        auto descriptor = Object::Parse(found->second.contract.Stringify()); Text(descriptor, L"catalogVersion", version_);
        if (route == "/runtime/describe") return descriptor;
        if (Text(args, L"catalogVersion") != version_) return Error("catalog_conflict", "本体对象或方法签名已变化，请重新读取契约");
        auto arguments = args.GetNamedObject(L"arguments", Object{});
        try {
            auto fieldOperation = Text(descriptor, L"fieldOperation");
            if (!fieldOperation.empty()) {
                auto current = view.ReadApiField(found->second.owner, Text(descriptor, L"name"));
                auto before = Hash(view.ApiValueFingerprint(current)); dec_(current);
                if (fieldOperation == "set") {
                    if (Text(arguments, L"valueVersion") != before || !arguments.HasKey(L"value")) return Error("value_conflict", "字段已变化，请重新读取原值版本");
                    view.WriteApiField(found->second.owner, Text(descriptor, L"name"), arguments.Lookup(L"value"),
                        [this](const std::string& id) { auto item = objects_.find(id); return item == objects_.end() ? nullptr : item->second; });
                }
                auto value = view.ReadApiField(found->second.owner, Text(descriptor, L"name"));
                Object out;
                if (descriptor.GetNamedBoolean(L"sensitive",false)) {Object masked;Flag(masked,L"redacted",true);out.Insert(L"value",masked);}
                else out.Insert(L"value", view.ApiResult(value, [this](Obj object) { return Save(object); }));
                Text(out, L"valueVersion", Hash(view.ApiValueFingerprint(value))); Flag(out, L"persisted", false); dec_(value); return out;
            }
            auto result = view.CallApi(found->second.owner, Text(descriptor, L"name"), arguments,
                [this](const std::string& id) { auto item = objects_.find(id); return item == objects_.end() ? nullptr : item->second; });
            Object out; Flag(out, L"returned", true); Text(out, L"methodId", Text(args, L"methodId"));
            json::IJsonValue json{nullptr};
            if (view.ApiSensitive(Text(descriptor,L"name")) || (Text(descriptor,L"name")=="get_value" && view.ApiSensitive(Text(arguments,L"key")))) {
                Object masked;Flag(masked,L"redacted",true);json=masked;
            } else json = view.ApiResult(result, [this](Obj value) { return Save(value); });
            dec_(result);
            out.Insert(L"result", json); Text(out, L"resultMeaning", "宿主方法已返回；任务接纳、进度与完成仍按实际回执核验。");
            return out;
        } catch (const std::invalid_argument&) { return Error("invalid_arguments", "参数与当前本体契约或对象引用不一致"); }
          catch (const std::exception&) { return Error("outcome_unknown", "宿主调用未获得完整结果，请回读核实，不自动重放"); }
    }
};
} // namespace pudding::disclosure
