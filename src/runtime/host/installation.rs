//! 本地插件安装。只读取元数据，不启动插件。
use crate::{
    config::AppConfig,
    error::{Error, Result},
    extension::{
        plugin_entry::PluginEntry,
        plugins::{MANIFEST_PATH, McpTransport, PluginManifest, read_manifest},
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn install(config_dir: &Path, config: &AppConfig, source: &Path) -> Result<String> {
    let source = source.canonicalize()?;
    let manifest: PluginManifest = read_manifest(&source)?
        .ok_or_else(|| Error::Config(format!("插件目录缺少 {MANIFEST_PATH}")))?;
    let id = &manifest.id;
    if id.is_empty()
        || id.len() > 80
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Error::Config("插件标识不合法".into()));
    }
    let runner = manifest.unified_entry()?;
    if let Some(PluginEntry::Service { server, .. }) = &runner
        && server.transport == McpTransport::InProcess
    {
        return Err(Error::Config("内置插件入口由 Pudding 提供".into()));
    }
    if config.plugins.is_bundled(id) {
        return Err(Error::Config("此插件标识由 Pudding 内置插件使用".into()));
    }
    if config.plugins.enabled.contains(id) {
        return Err(Error::Config("更新插件前请先停用它".into()));
    }
    for skill in &manifest.skills {
        let resolved = source.join(skill).canonicalize()?;
        if skill.is_absolute() || !resolved.starts_with(&source) {
            return Err(Error::Config("插件 Skill 引用超出插件目录".into()));
        }
    }
    for tool in &manifest.http_tools {
        jsonschema::validator_for(&tool.input_schema)
            .map_err(|_| Error::Config("插件工具 Schema 无效".into()))?;
        if let Some(schema) = &tool.output_schema {
            jsonschema::validator_for(schema)
                .map_err(|_| Error::Config("插件工具输出 Schema 无效".into()))?;
        }
        tool.execution.validate()?;
    }
    for server in &manifest.mcp_servers {
        server.validate()?;
        for execution in server.tool_execution.values() {
            execution.validate()?;
        }
    }
    let entry_file = if let Some(entry) = &runner {
        entry.packaged_file(&source)?
    } else if let Some(library) = &manifest.native_library {
        Some(crate::extension::native::library_path(
            &source,
            &library.path,
        )?)
    } else {
        None
    };
    // 装到用户自己的插件目录。
    let root = crate::config::user_plugin_directory(config_dir, config)
        .ok_or_else(|| Error::Config("请先配置插件存放目录".into()))?;
    fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let destination = root.join(id);
    if destination.exists()
        && (!destination.is_dir()
            || read_manifest::<PluginManifest>(&destination)?
                .is_none_or(|existing| existing.id != *id))
    {
        return Err(Error::Config(
            "插件安装位置已有无法识别的内容，未覆盖或移动该目录".into(),
        ));
    }
    if source == destination || source.starts_with(&destination) || destination.starts_with(&source)
    {
        return Err(Error::Config("源目录与安装目录不能重叠".into()));
    }
    let mut files = Vec::new();
    collect(&source, &source, &mut files)?;
    if let Some(entry) = entry_file
        && !files.iter().any(|path| source.join(path) == entry)
    {
        return Err(Error::Config("插件入口未包含在可导入的文件中".into()));
    }
    let total = files.iter().try_fold(0u64, |sum, p| {
        Ok::<_, std::io::Error>(sum + fs::metadata(source.join(p))?.len())
    })?;
    if files.len() > 1000 || total > 50 * 1024 * 1024 {
        return Err(Error::Config("插件超过本地安装大小限制".into()));
    }
    let stage = root.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&stage)?;
    activate(&source, &stage, &root, &destination, files)?;
    Ok(id.clone())
}

fn activate(
    source: &Path,
    stage: &Path,
    root: &Path,
    destination: &Path,
    files: Vec<PathBuf>,
) -> Result<()> {
    let result = activate_inner(source, stage, root, destination, files);
    if let Err(error) = result {
        if stage.parent() != Some(root)
            || !stage
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".staging-"))
        {
            return Err(Error::Config(format!(
                "{error}；暂存路径不符合本次安装范围，未清理 {}",
                stage.display()
            )));
        }
        if stage.exists()
            && let Err(cleanup) = fs::remove_dir_all(stage)
        {
            return Err(Error::Config(format!(
                "{error}；无法清理本次暂存目录 {}：{cleanup}",
                stage.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

fn activate_inner(
    source: &Path,
    stage: &Path,
    root: &Path,
    destination: &Path,
    files: Vec<PathBuf>,
) -> Result<()> {
    for path in files {
        let target = stage.join(&path);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::copy(source.join(path), target)?;
    }
    let backup = if destination.exists() {
        Some(retire(root, destination)?)
    } else {
        None
    };
    if let Err(error) = rename_ready(stage, destination) {
        if let Some(backup) = backup
            && let Err(rollback) = rename_ready(&backup, destination)
        {
            return Err(Error::Config(format!(
                "安装插件失败：{error}；旧插件恢复失败：{rollback}。旧文件保留在 {}",
                backup.display()
            )));
        }
        return Err(error.into());
    }
    Ok(())
}

fn rename_ready(source: &Path, destination: &Path) -> std::io::Result<()> {
    for attempt in 0..20 {
        match fs::rename(source, destination) {
            Ok(()) => return Ok(()),
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && attempt < 19 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

pub fn remove(config_dir: &Path, config: &AppConfig, id: &str) -> Result<PathBuf> {
    if config.plugins.enabled.iter().any(|p| p == id) {
        return Err(Error::Config("移出插件前请先停用它".into()));
    }
    // 只能移出用户安装的插件。
    let root = crate::config::user_plugin_directory(config_dir, config)
        .ok_or_else(|| Error::Config("插件未找到".into()))?;
    if root.exists() {
        let root = root.canonicalize()?;
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with('.') || !entry.file_type()?.is_dir()
            {
                continue;
            }
            let path = entry.path();
            let Some(manifest) = read_manifest::<PluginManifest>(&path)? else {
                continue;
            };
            if manifest.id == id {
                return retire(&root, &path);
            }
        }
    }
    Err(Error::Config("插件未找到".into()))
}
fn retire(root: &Path, target: &Path) -> Result<PathBuf> {
    let exact = target.canonicalize()?;
    if exact.parent() != Some(root) {
        return Err(Error::Config("插件路径越界".into()));
    }
    let retired = root.join(".retired");
    fs::create_dir_all(&retired)?;
    let destination = retired.join(format!(
        "{}-{}",
        target.file_name().unwrap().to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    rename_ready(&exact, &destination)?;
    Ok(destination)
}
fn collect(root: &Path, dir: &Path, result: &mut Vec<PathBuf>) -> Result<()> {
    if dir.components().count() > root.components().count() + 16 {
        return Err(Error::Config("插件目录层级过深".into()));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            return Err(Error::Config("插件安装不接受符号链接".into()));
        }
        if entry.file_name() == "node_modules" || entry.file_name() == ".git" {
            continue;
        }
        if ty.is_dir() {
            collect(root, &entry.path(), result)?;
        } else if ty.is_file() {
            result.push(entry.path().strip_prefix(root).unwrap().into());
        } else {
            return Err(Error::Config("插件含有不支持的文件类型".into()));
        }
        if result.len() > 1000 {
            return Err(Error::Config("插件文件数过多".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_plugin_copy_removes_owned_stage_and_preserves_installed_files() {
        let root = crate::test_root("plugin-activation");
        let source = root.join("source");
        let destination = root.join("sample");
        let stage = root.join(".staging-owned-case");
        for directory in [&source, &destination, &stage] {
            fs::create_dir_all(directory).unwrap();
        }
        fs::write(source.join("first.txt"), b"new package").unwrap();
        fs::write(destination.join("existing.txt"), b"installed user content").unwrap();
        let result = activate(
            &source,
            &stage,
            &root,
            &destination,
            vec!["first.txt".into(), "missing.txt".into()],
        );
        assert!(result.is_err());
        assert!(!stage.exists());
        assert_eq!(
            fs::read(destination.join("existing.txt")).unwrap(),
            b"installed user content"
        );
        assert!(!root.join(".retired").exists());
    }
}
