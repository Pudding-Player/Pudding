"""只解析已固定版本的宿主源码，不导入宿主，不根据源码授予调用权限。"""
import ast
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAMILIES = {
    "march7th": ("", ("app", "module", "utils", "tasks")),
    "zzz": ("src", ("zzz_od", "one_dragon", "one_dragon_qt")),
}
FUNCTIONS = (ast.FunctionDef, ast.AsyncFunctionDef)
OMIT = re.compile(r"(?i)(?:https?://|[A-Z]:\\|bearer\s|(?:token|password|cookie|secret)\s*[:=]|[\w+/.-]{72})")


def clean(text, size=220):
    text = " ".join((text or "").split()).strip(" #")
    return "" if OMIT.search(text) else text[:size]


def literal(node):
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else ""


def label(node):
    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in ("gt", "tr", "_"):
        return literal(node.args[0]) if node.args else ""
    if isinstance(node, ast.JoinedStr):
        return "".join(literal(v) or (label(v.value) if isinstance(v, ast.FormattedValue) else "") for v in node.values)
    return literal(node)


def arg(node, key):
    return next((k.value for k in node.keywords if k.arg == key), None)


def named(node):
    return getattr(node, "id", getattr(node, "attr", ""))


def description(node):
    text = ast.get_docstring(node) or ""
    lines = []
    for line in text.splitlines():
        if re.match(r"^\s*(?::(?:param|return|type)|Args:|Returns:|Raises:|Attributes:|Examples?:|>>>|[*#-] )", line):
            break
        if not line and lines:
            break
        lines.append(line)
    return clean(" ".join(lines))


def param_docs(node):
    docs = {}
    for line in (ast.get_docstring(node) or "").splitlines():
        match = re.match(r"^\s*(?::param\s+)?(\w+)(?:\s*\([^)]*\))?\s*[:：]\s*(.+)$", line)
        if match and match[1] not in ("self", "ctx", "cls") and clean(match[2]):
            docs[match[1]] = clean(match[2], 150)
    return docs


def collect(tree, module, file, lines, entries):
    def visit(owner, prefix="", context=""):
        for i, node in enumerate(owner.body):
            if isinstance(node, ast.ClassDef):
                name = prefix + node.name
                init = next((v for v in node.body if isinstance(v, FUNCTIONS) and v.name == "__init__"), None)
                steps = []
                for member in node.body:
                    if not isinstance(member, FUNCTIONS):
                        continue
                    for dec in member.decorator_list:
                        if isinstance(dec, ast.Call) and named(dec.func) == "operation_node":
                            step = clean(label(arg(dec, "name")), 60)
                            if step and step not in steps:
                                steps.append(step)
                title = ""
                if init:
                    for call in ast.walk(init):
                        if isinstance(call, ast.Call) and named(call.func) == "__init__":
                            title = clean(label(arg(call, "op_name")), 100)
                            if title:
                                break
                purpose = description(node) or title or (description(init) if init else "")
                if not purpose and steps:
                    purpose = "涉及的操作节点包括" + "、".join(steps[:5])
                info = {"at": f"{file}:{node.lineno}", "purpose": purpose}
                if not purpose:
                    for base in node.bases:
                        inherited = entries.get(module + "." + named(base))
                        if inherited and inherited.get("purpose"):
                            info = {**inherited, "at": info["at"], "inheritedFrom": inherited["at"]}
                            break
                if steps:
                    info["nodes"] = steps[:16]
                if init and (params := param_docs(init)):
                    info["parameters"] = params
                entries[module + "." + name] = info
                visit(node, name + ".", purpose or context)
            elif isinstance(node, FUNCTIONS):
                if node.name.startswith("__") and node.name != "__init__":
                    continue
                key = module + "." + prefix + node.name
                purpose = description(node)
                if node.name == "__init__" and prefix:
                    purpose = entries[module + "." + prefix[:-1]]["purpose"] or purpose
                if not purpose:
                    for dec in node.decorator_list:
                        if isinstance(dec, ast.Call) and named(dec.func) == "operation_node":
                            purpose = clean(label(arg(dec, "name")))
                if not purpose and node.lineno > 1:
                    previous = lines[node.lineno - 2].strip()
                    if previous.startswith("#") and re.search("[\u4e00-\u9fff]", previous):
                        purpose = clean(previous)
                info = {"at": f"{file}:{node.lineno}", "purpose": purpose}
                if not purpose and context:
                    info["context"] = context[:100]
                if params := param_docs(node):
                    info["parameters"] = params
                if not purpose:
                    calls = list(dict.fromkeys(named(c.func) for c in ast.walk(node)
                                               if isinstance(c, ast.Call) and isinstance(c.func, ast.Attribute)
                                               and not c.func.attr.startswith("_")))
                    if calls:
                        info["uses"] = calls[:5]
                if key not in entries or not entries[key]["purpose"]:
                    entries[key] = info
                for field in ast.walk(node):
                    target = field.target if isinstance(field, ast.AnnAssign) else (
                        field.targets[0] if isinstance(field, ast.Assign) and len(field.targets) == 1 else None)
                    if not isinstance(target, ast.Attribute) or not isinstance(target.value, ast.Name) or target.value.id != "self":
                        continue
                    comment = lines[field.lineno - 1].partition("#")[2] if field.lineno == field.end_lineno else ""
                    if not comment and field.lineno > 1 and lines[field.lineno-2].strip().startswith("#"):
                        comment = lines[field.lineno - 2]
                    if comment and re.search("[\u4e00-\u9fff]", comment) and clean(comment):
                        entries.setdefault(module + "." + prefix + target.attr,
                                           {"at": f"{file}:{field.lineno}", "purpose": clean(comment)})
            elif isinstance(node, (ast.Assign, ast.AnnAssign)) and i + 1 < len(owner.body):
                next_node = owner.body[i + 1]
                target = node.target if isinstance(node, ast.AnnAssign) else node.targets[0]
                doc = literal(next_node.value) if isinstance(next_node, ast.Expr) else ""
                if doc and isinstance(target, ast.Name) and clean(doc):
                    entries[module + "." + prefix + target.id] = {"at": f"{file}:{node.lineno}", "purpose": clean(doc)}

    visit(tree, context=description(tree))


def generate(plugin, base, roots):
    repo = ROOT / ".code" / plugin
    dest = ROOT / "bridges" / plugin / "plugins" / plugin
    version = json.loads((dest / ".pudding-plugin/manifest.json").read_text(encoding="utf8"))["officialSource"]["revision"]

    def git(*args):
        return subprocess.check_output(["git", "-C", str(repo), *args]).decode("utf8").strip()

    if git("rev-parse", "HEAD") != version or git("status", "--porcelain", "--untracked-files=no"):
        raise RuntimeError(f"{plugin} 源码与插件固定提交不一致")
    entries, tasks, settings, apps = {}, {}, {}, {}
    factories = {}
    data = {"revision": version, "entries": entries, "tasks": tasks, "settings": settings, "applications": apps}
    for file in sorted(git("ls-files", "-z", "--", "*.py").strip("\0").split("\0")):
        path = Path(file)
        if base and path.parts[0] != base:
            continue
        rel = path.relative_to(base) if base else path
        if rel.parts[0] not in roots:
            continue
        mod = ".".join(rel.with_suffix("").parts).removesuffix(".__init__")
        text = (repo / file).read_text(encoding="utf-8-sig")
        tree = ast.parse(text, filename=file)
        collect(tree, mod, file, text.splitlines(), entries)
        if mod == "utils.tasks":
            for stmt in tree.body:
                if isinstance(stmt, ast.Assign) and named(stmt.targets[0]) == "AVAILABLE_TASKS":
                    for identifier, text in zip(stmt.value.keys, stmt.value.values):
                        if literal(identifier) and clean(literal(text)):
                            record = tasks.setdefault(literal(identifier), {
                                "purpose": clean(literal(text)), "at": f"{file}:{identifier.lineno}"})
                            record["label"] = clean(literal(text))
        if mod == "module.tool_catalog":
            for call in ast.walk(tree):
                if isinstance(call, ast.Call) and named(call.func) == "Tool" and len(call.args) >= 3:
                    identifier, name, detail = (literal(v) for v in call.args[:3])
                    if identifier and clean(detail):
                        tasks[identifier] = {"purpose": clean(detail), "label": clean(name), "at": f"{file}:{call.lineno}"}
        if file.endswith("_factory.py"):
            imports = {item.asname or item.name: f"{stmt.module}.{item.name}"
                       for stmt in tree.body if isinstance(stmt, ast.ImportFrom) and stmt.module
                       for item in stmt.names}
            constants = set()
            applications = set()
            for cls in tree.body:
                if not isinstance(cls, ast.ClassDef):
                    continue
                for func in cls.body:
                    if not isinstance(func, FUNCTIONS):
                        continue
                    for part in ast.walk(func):
                        if func.name == "__init__" and isinstance(part, ast.Call) and named(part.func) == "__init__":
                            for item in part.args:
                                symbol = imports.get(named(item), "")
                                if symbol.endswith("_const"):
                                    constants.add(symbol)
                        if func.name == "create_application" and isinstance(part, ast.Return) and isinstance(part.value, ast.Call):
                            symbol = imports.get(named(part.value.func))
                            if symbol:
                                applications.add(symbol)
            if len(constants) == len(applications) == 1:
                factories[constants.pop()] = applications.pop()
        if mod == "module.task_catalog":
            menus = next((ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                          and named(n.targets[0]) == "TASK_MENUS"), {})
            for call in ast.walk(tree):
                if not isinstance(call, ast.Call) or named(call.func) != "Task" or len(call.args) < 5:
                    continue
                task, purpose, _, action, _ = call.args[:5]
                variants = {literal(action): "", **menus.get(literal(task), {})}
                for key, title in variants.items():
                    if key and not key.startswith("_"):
                        tasks[key] = {"purpose": clean(" ".join([literal(purpose), title])),
                                      "at": f"{file}:{call.lineno}"}
        if mod == "module.settings_registry":
            for call in ast.walk(tree):
                if isinstance(call, ast.Call) and named(call.func) in ("_plan", "_global", "Setting") and len(call.args) >= 5:
                    title = clean(literal(call.args[1]))
                    for key in getattr(call.args[4], "elts", []):
                        if title and literal(key):
                            settings.setdefault(literal(key), {"purpose": title, "at": f"{file}:{call.lineno}"})
        if file.endswith("_const.py"):
            consts = {named(n.targets[0]): literal(n.value) for n in tree.body if isinstance(n, ast.Assign)}
            if consts.get("APP_ID") and consts.get("APP_NAME"):
                apps[consts["APP_ID"]] = {"purpose": clean(consts["APP_NAME"]), "at": file, "module": mod}
    for record in apps.values():
        application = entries.get(factories.get(record.pop("module")))
        if application and application.get("purpose"):
            record.update(application)
    result = json.dumps(data, ensure_ascii=False, separators=(",", ":"), sort_keys=True) + "\n"
    output = dest / "provider/src/host-guides.json"
    if "--check" in sys.argv:
        if result != output.read_text(encoding="utf8"):
            raise RuntimeError(f"{plugin} 宿主说明待同步")
    else:
        output.write_text(result, encoding="utf8", newline="\n")
    print(plugin, {k: len(v) for k, v in data.items() if k != "revision"})


if __name__ == "__main__":
    for plugin, (base, roots) in FAMILIES.items():
        generate(plugin, base, roots)
