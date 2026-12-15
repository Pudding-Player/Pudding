"""按本机插件交付清单生成独立的 CNB 附件，不遍历用户安装目录。"""

import hashlib
import json
import os
import re
from pathlib import Path
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "target/.tmp/bridge-distribution"
CNB = "https://cnb.cool/pudding-player/Pudding/-"


def read(path):
    return json.loads(path.read_bytes())


def encode(value):
    return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pack(bridge, built):
    key = bridge["id"]
    require(re.fullmatch(r"[a-z][a-z0-9_-]*", key), "插件 ID 无效")
    directory = ROOT / "dist/plugins" / key
    require(directory.resolve() == directory, "插件目录禁止重定向")
    manifest = read(directory / ".pudding-plugin/manifest.json")
    package = read(directory / "bridge-package.json")
    version = read(directory / "version.json")
    number = manifest["version"]
    require(re.fullmatch(r"\d+\.\d+\.\d+(?:\+[A-Za-z0-9.-]+)?", number), "只分发正式插件版本")
    require(all(item["id"] == key and item["version"] == number for item in (package, manifest, version)),
            f"{key} 交付清单不匹配")
    require(package["published"] is False and package["platform"] == "win-x64", "需要本地 Windows x64 包")
    require(built["revision"] == bridge["revision"] and not built["dirty"], f"{key} 必须从锁定提交构建")
    source = manifest["officialSource"]
    tag = f"{key}-v{number}"
    stem = f"{key}-{number}"
    download = f"{CNB}/releases/download/{tag}/{stem}"
    require(manifest["versionUrl"] == f"{CNB}/git/raw/main/.github/updates/plugins/{key}.json"
            and version["releaseUrl"] == f"{CNB}/releases/tag/{tag}"
            and version["downloadUrl"] == download + "-win-x64.zip"
            and source["urls"][0] == download + "-source.tar.gz", f"{key} 的更新地址与版本不符")
    files = {}
    for item in package["files"]:
        path = item["path"]
        file = directory / path
        require(file.resolve() == file and file.is_relative_to(directory)
                and ".." not in path.split("/") and "\\" not in path
                and path not in files and path != "bridge-package.json", f"非法文件 {path}")
        data = file.read_bytes()
        require(len(data) == item["size"] and sha(data) == item["sha256"], f"包文件校验失败 {path}")
        files[path] = data
    for name in (".pudding-plugin/manifest.json", "version.json", "README.md"):
        require(files[name] == (ROOT / bridge["path"] / "plugins" / key / name).read_bytes(),
                f"{key} 包内的 {name} 与桥仓不一致")
    for binary in built["files"]:
        name = Path(binary["path"]).name
        path = name if name == bridge.get("provider", {}).get("executable") else "bridge/" + name
        require(sha(files[path]) == binary["sha256"], f"{key} 包内程序与构建记录不符")
    package.update(published=True, revision=bridge["revision"], versionUrl=manifest["versionUrl"])
    files["bridge-package.json"] = encode(package)
    archive = OUTPUT / (stem + "-win-x64.zip")
    with ZipFile(archive, "x") as output:
        for name, data in sorted(files.items()):
            output.writestr(ZipInfo(key + "/" + name), data, compress_type=ZIP_DEFLATED)
    with ZipFile(archive) as result:
        require(len(result.infolist()) == len(files) and all(
            result.read(key + "/" + name) == data for name, data in files.items()), "压缩包回读失败")
    version.update(name=manifest["name"], platform=package["platform"], revision=bridge["revision"],
                   versionUrl=manifest["versionUrl"], officialSource=source, size=archive.stat().st_size,
                   sha256=sha(archive.read_bytes()), bundled=bridge["bundled"])
    (OUTPUT / f"{key}.json").write_bytes(encode(version))
    print(f"{tag} {len(files)} files {version['sha256']}")


if __name__ == "__main__":
    requested = os.environ.get("PLUGIN_ID", "all")
    bridges = [b for b in read(ROOT / "scripts/bridges.lock.json")["bridges"]
               if b.get("enabled", True) and requested in ("all", b["id"])]
    require(bridges, "请选择启用的插件")
    builds = {b["id"]: b for b in read(ROOT / "target/bridge/bridge-build.json")["bridges"]}
    require(OUTPUT.resolve() == OUTPUT and not OUTPUT.exists(), "输出位置已存在或被重定向")
    OUTPUT.mkdir(parents=True)
    for bridge in bridges:
        pack(bridge, builds[bridge["id"]])
