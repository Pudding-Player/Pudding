//! 安装：先把载荷解包到临时目录，再逐项写入安装目录，最后做外壳集成。

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    distribution::compare_versions,
    extension::plugins::{MANIFEST_PATH, read_manifest},
    setup::{
        EXECUTABLE, Error, NAME, Progress, UNINSTALLER, failed, payload::Archive, registry, shell,
    },
};

#[derive(Clone, Copy)]
pub struct InstallOptions {
    pub desktop_shortcut: bool,
    pub analytics_enabled: bool,
}

/// 把载荷装到 `directory`。失败时撤回新建的文件及随包插件的覆盖。
pub fn install(
    archive: &Archive,
    directory: &Path,
    options: InstallOptions,
    progress: Progress,
) -> Result<(), Error> {
    apply(archive, directory, Some(options), progress)
}

/// 在原目录更新程序文件，保留用户数据、配置和已有快捷方式。
pub fn update(archive: &Archive, directory: &Path, progress: Progress) -> Result<(), Error> {
    apply(archive, directory, None, progress)
}

fn apply(
    archive: &Archive,
    directory: &Path,
    options: Option<InstallOptions>,
    progress: Progress,
) -> Result<(), Error> {
    super::validate_directory(&directory.to_string_lossy())?;
    if super::migration::required(directory) {
        close_program_files(archive, directory, "迁移")?;
    }
    ensure_programs_available(archive, directory)?;
    let updating = options.is_none();
    progress(
        0.0,
        if updating {
            "正在准备更新…"
        } else {
            "正在准备安装目录…"
        },
    );
    progress(0.45, "正在迁移旧版配置与数据…");
    let mut legacy = super::migration::Migration::prepare(directory)?;

    // 旧版迁移可能带入插件。以迁移完成后的版本重新确定写入范围。
    let files = ensure_programs_available(archive, directory)?;
    let staging = Staging::create()?;
    extract(&staging.0.join("payload"), &files)?;

    progress(0.5, "正在写入文件…");
    let mut written = Written::new(directory);
    fs::create_dir_all(directory).map_err(failed(format!("无法创建 {}", directory.display())))?;
    // 更名接管时保留完整旧树，不能把用户曾自行放入根 skills 的内容一起丢弃。
    if !super::migration::required(directory) {
        super::remove_retired_skills(archive, directory);
    }
    let outcome = propagate(&staging.0, directory, &files, &mut written, progress).and_then(|()| {
        for entry in archive.entries() {
            if let Some((id, MANIFEST_PATH)) = plugin_file(&entry.path) {
                legacy.retire_superseded_manifest(id)?;
            }
        }
        progress(
            0.9,
            if updating {
                "正在更新程序登记…"
            } else {
                "正在创建快捷方式…"
            },
        );
        integrate(directory, options)
    });
    if let Err(error) = outcome {
        written.rollback();
        return Err(written.describe(error));
    }

    // 新程序和配置就绪后才撤销旧登记并安排退出后的清理。
    legacy.finish()?;

    progress(
        1.0,
        if updating {
            "更新完成"
        } else {
            "安装完成"
        },
    );
    Ok(())
}

type PayloadFile<'a> = (&'a str, &'a [u8]);

#[derive(serde::Deserialize)]
struct PluginVersion {
    id: String,
    version: String,
}

fn plugin_file(path: &str) -> Option<(&str, &str)> {
    path.strip_prefix("plugins/")?.split_once('/')
}

fn files_to_install<'a>(
    archive: &'a Archive,
    directory: &Path,
) -> Result<Vec<PayloadFile<'a>>, Error> {
    let mut files = archive.files();
    let mut retained = HashSet::new();
    for (path, bytes) in &files {
        let Some((id, MANIFEST_PATH)) = plugin_file(path) else {
            continue;
        };
        let bundled: PluginVersion = serde_json::from_slice(bytes).map_err(|error| {
            Error::message(format!("安装包内插件清单 {path} 无法解析：{error}"))
        })?;
        if bundled.id != id {
            return Err(Error::message(format!(
                "安装包内插件 ID 与目录不一致：{path}"
            )));
        }
        let installed = read_manifest::<PluginVersion>(&directory.join("plugins").join(id));
        // 仅在确认同 ID 的已装版本较低时覆盖。旧清单和含其它字段的清单也可比较。
        let install = match installed {
            Ok(None) => true,
            Ok(Some(installed)) if installed.id == id => {
                compare_versions(&installed.version, &bundled.version)
                    .is_ok_and(|order| order.is_lt())
            }
            _ => false,
        };
        if !install {
            retained.insert(id);
        }
    }
    files.retain(|(path, _)| plugin_file(path).is_none_or(|(id, _)| !retained.contains(id)));
    // 最后写入清单，复制中断时仍能用旧版本判断是否需要重试。
    files.sort_by_key(|(path, _)| matches!(plugin_file(path), Some((_, MANIFEST_PATH))));
    Ok(files)
}

/// 只检查本次会替换的程序文件。
fn program_paths(directory: &Path, files: &[PayloadFile<'_>]) -> Vec<PathBuf> {
    let mut programs: Vec<PathBuf> = files
        .iter()
        .map(|(path, _)| destination(directory, path))
        .collect();
    programs.extend([directory.join(EXECUTABLE), directory.join(UNINSTALLER)]);
    programs
}

/// 更新前向用户列出实际待替换文件的占用者。
pub fn blocking_programs(archive: &Archive, directory: &Path) -> Result<Vec<String>, Error> {
    super::validate_directory(&directory.to_string_lossy())?;
    let files = files_to_install(archive, directory)?;
    Ok(super::uninstall::program_owners(&program_paths(
        directory, &files,
    )))
}

/// 仅在用户确认“关闭并更新”后调用，文件释放之前不进入更新写入阶段。
pub fn close_blocking_programs(archive: &Archive, directory: &Path) -> Result<(), Error> {
    super::validate_directory(&directory.to_string_lossy())?;
    close_program_files(archive, directory, "更新")
}

fn close_program_files(archive: &Archive, directory: &Path, operation: &str) -> Result<(), Error> {
    let files = files_to_install(archive, directory)?;
    super::uninstall::close_program_files(&program_paths(directory, &files), operation)
}

pub fn is_legacy_upgrade(directory: &Path) -> bool {
    super::migration::required(directory)
}

/// 在解包与首个写入之前再次检查，防止确认后程序重新启动。
fn ensure_programs_available<'a>(
    archive: &'a Archive,
    directory: &Path,
) -> Result<Vec<PayloadFile<'a>>, Error> {
    let files = files_to_install(archive, directory)?;
    if let Some(busy) = super::uninstall::busy_program(&program_paths(directory, &files)) {
        return Err(Error::message(format!(
            "{} 正在使用中，请关闭占用它的程序后重试。",
            busy.display()
        )));
    }
    Ok(files)
}

/// 解包的临时目录，安装结束后删掉。
struct Staging(PathBuf);

impl Staging {
    fn create() -> Result<Self, Error> {
        // 同一进程里可以起多次安装，路径必须每次都不同。
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "pudding-setup-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let path = super::scratch_root().join(name);
        // 进程号会被复用，同名目录可能是上次崩溃留下的。
        fs::create_dir_all(super::scratch_root()).map_err(failed("无法创建安装缓存目录"))?;
        fs::create_dir(&path).map_err(failed(format!("无法创建临时目录 {}", path.display())))?;
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 本次写入的文件和随包插件的原始文件。
struct Written {
    /// 安装目录。回滚往上删到它为止。
    root: PathBuf,
    /// 安装目录原本就存在时不能删。
    root_created: bool,
    created: Vec<PathBuf>,
    replaced: Vec<PathBuf>,
    plugin_backups: Vec<(PathBuf, PathBuf)>,
}

impl Written {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            root_created: !root.is_dir(),
            created: Vec::new(),
            replaced: Vec::new(),
            plugin_backups: Vec::new(),
        }
    }

    fn backup_plugin_file(&mut self, path: &Path, backup: PathBuf) -> Result<(), Error> {
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent).map_err(failed("无法创建插件回滚目录"))?;
        }
        fs::copy(path, &backup)
            .map_err(failed(format!("无法保存原插件文件 {}", path.display())))?;
        self.plugin_backups.push((path.to_path_buf(), backup));
        Ok(())
    }

    /// 撤回新建文件和随包插件的覆盖，保留仍无法恢复的路径供错误信息使用。
    fn rollback(&mut self) {
        for (path, backup) in self.plugin_backups.iter().rev() {
            if fs::copy(backup, path).is_err() {
                self.replaced.push(path.clone());
            }
        }
        for path in self.created.iter().rev() {
            let _ = fs::remove_file(path);
            self.prune(path);
        }
    }

    /// 从 `path` 所在目录往上删空目录。
    fn prune(&self, path: &Path) {
        let mut directory = path.parent();
        while let Some(current) = directory {
            if current == self.root && !self.root_created {
                return;
            }
            if fs::remove_dir(current).is_err() {
                return;
            }
            if current == self.root {
                return;
            }
            directory = current.parent();
        }
    }

    /// 把写入痕迹并进错误信息。
    fn describe(&self, error: Error) -> Error {
        if self.created.is_empty() && self.replaced.is_empty() {
            return error;
        }
        let mut text = format!("{error}。新建的 {} 个文件已经删除", self.created.len());
        if !self.replaced.is_empty() {
            let listing = self
                .replaced
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("、");
            text.push_str(&format!("；此前就有、已被覆盖的文件：{listing}"));
        }
        Error::message(text)
    }
}

/// 清单里的路径在安装目录里的落点：同名文件，原样放在安装目录下。
pub(super) fn destination(directory: &Path, path: &str) -> PathBuf {
    directory.join(relative(path))
}

/// 把载荷写进临时目录。这一步不碰安装目录。
fn extract(staging: &Path, files: &[PayloadFile<'_>]) -> Result<(), Error> {
    for (path, bytes) in files {
        let destination = staging.join(relative(path));
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(failed(format!("无法创建 {}", parent.display())))?;
        }
        fs::write(&destination, bytes)
            .map_err(failed(format!("无法写入 {}", destination.display())))?;
    }
    Ok(())
}

/// 逐项复制到安装目录。
fn propagate(
    staging: &Path,
    directory: &Path,
    files: &[PayloadFile<'_>],
    written: &mut Written,
    progress: Progress,
) -> Result<(), Error> {
    for (index, (path, _)) in files.iter().enumerate() {
        let relative = relative(path);
        let destination = directory.join(&relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(failed(format!("无法创建 {}", parent.display())))?;
        }
        progress(
            0.5 + 0.4 * index as f64 / files.len() as f64,
            &format!("正在写入 {path}"),
        );
        let existed = destination.is_file();
        let backed_up = existed && plugin_file(path).is_some();
        if backed_up {
            written.backup_plugin_file(&destination, staging.join("previous").join(&relative))?;
        }
        if !existed {
            written.created.push(destination.clone());
        }
        fs::copy(staging.join("payload").join(relative), &destination)
            .map_err(failed(format!("无法写入 {}", destination.display())))?;
        if existed && !backed_up {
            written.replaced.push(destination);
        }
    }
    Ok(())
}

/// 安装目录之外的集成：卸载入口、快捷方式、注册表登记。
fn integrate(directory: &Path, options: Option<InstallOptions>) -> Result<(), Error> {
    let executable = directory.join(EXECUTABLE);
    let uninstaller = directory.join(UNINSTALLER);
    // 卸载入口是安装程序自己的副本。
    let current = std::env::current_exe().map_err(failed("无法定位安装程序自身"))?;
    fs::copy(&current, &uninstaller)
        .map_err(failed(format!("无法写入 {}", uninstaller.display())))?;

    if let Some(options) = options {
        let programs = shell::programs_directory()
            .ok_or_else(|| Error::message("找不到开始菜单目录，无法创建快捷方式"))?;
        shell::create_shortcut(&programs.join(shortcut_name()), &executable, "")?;
        if options.desktop_shortcut
            && let Some(desktop) = shell::desktop_directory()
        {
            shell::create_shortcut(&desktop.join(shortcut_name()), &executable, "")?;
        }
    }
    registry::register(directory, options.map(|options| options.analytics_enabled))
}

/// 开始菜单与桌面上的快捷方式文件名。
pub fn shortcut_name() -> String {
    format!("{NAME}.lnk")
}

/// 清单里的 `/` 分隔路径转成本机路径。
pub(crate) fn relative(path: &str) -> PathBuf {
    path.split('/')
        .fold(PathBuf::new(), |path, part| path.join(part))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn setup_update_preflight_prevents_partial_overwrite_when_program_is_locked() {
        let root = crate::test_root("setup-update-locked-program");
        fs::create_dir_all(root.join("skills")).unwrap();
        fs::write(root.join("settings.json"), b"original settings").unwrap();
        fs::write(root.join("skills/legacy.md"), b"legacy skill").unwrap();
        let executable = root.join(EXECUTABLE);
        fs::write(&executable, b"existing executable").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&executable)
            .unwrap();
        let archive = Archive::new(
            br#"[{"path":"settings.json","size":3},{"path":"pudding.exe","size":3}]"#,
            b"newexe".to_vec(),
        )
        .unwrap();
        let mut progress = Vec::new();
        let error =
            update(&archive, &root, &mut |fraction, _| progress.push(fraction)).unwrap_err();
        assert!(error.to_string().contains(EXECUTABLE));
        assert!(
            progress.is_empty(),
            "a blocked update must not start staging"
        );
        assert_eq!(
            fs::read(root.join("settings.json")).unwrap(),
            b"original settings"
        );
        assert_eq!(
            fs::read(root.join("skills/legacy.md")).unwrap(),
            b"legacy skill"
        );
        drop(lock);
        assert_eq!(fs::read(&executable).unwrap(), b"existing executable");
        assert!(ensure_programs_available(&archive, &root).is_ok());
    }

    #[test]
    fn setup_update_preflight_checks_uninstaller_outside_payload() {
        let root = crate::test_root("setup-update-locked-uninstaller");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(UNINSTALLER);
        fs::write(&path, b"existing uninstaller").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let archive = Archive::new(b"[]", vec![]).unwrap();
        assert!(ensure_programs_available(&archive, &root).is_err());
        drop(lock);
        assert!(ensure_programs_available(&archive, &root).is_ok());
    }
}
