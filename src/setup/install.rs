//! 安装：先把载荷解包到临时目录，再逐项写入安装目录，最后做外壳集成。

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::setup::{
    DATA_DIRECTORY, EXECUTABLE, Error, NAME, Progress, UNINSTALLER, failed, is_bridge_config,
    payload::Archive, registry, shell,
};
use serde_json::{Value, json};

/// 桥组件里定位布局用的那一个：它在哪，桥的配置就该在哪。
const BRIDGE_INJECTOR: &str = "BgiBridge.Injector.exe";

#[derive(Clone, Copy)]
pub struct InstallOptions {
    pub desktop_shortcut: bool,
    pub analytics_enabled: bool,
}

/// 把载荷装到 `directory`。失败时删掉本次新建的文件，已被覆盖的只能在错误信息里列出。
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
        super::uninstall::close_program_files(&program_paths(archive, directory), "迁移")?;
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
    let staging = Staging::create()?;
    extract(&staging.0, archive)?;

    progress(0.45, "正在迁移旧版配置与数据…");
    let mut legacy = super::migration::Migration::prepare(directory)?;

    progress(0.5, "正在写入文件…");
    let mut written = Written::new(directory);
    fs::create_dir_all(directory).map_err(failed(format!("无法创建 {}", directory.display())))?;
    migrate(archive, directory)?;
    let outcome =
        propagate(&staging.0, directory, archive, &mut written, progress).and_then(|()| {
            pin_data_root(directory, archive)?;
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

/// 只列出本次会替换或迁移的文件，不包括用户数据或仍由宿主使用的桥缓存。
fn program_paths(archive: &Archive, directory: &Path) -> Vec<PathBuf> {
    let mut programs: Vec<PathBuf> = archive
        .entries()
        .iter()
        .map(|entry| destination(directory, archive, &entry.path))
        .collect();
    programs.extend([directory.join(EXECUTABLE), directory.join(UNINSTALLER)]);
    if bridge_directory(archive).is_some()
        && let Ok(entries) = fs::read_dir(directory)
    {
        programs.extend(entries.flatten().filter_map(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("bgibridge.")
                .then(|| entry.path())
        }));
    }
    programs
}

/// 更新前向用户列出实际待替换文件的占用者。
pub fn blocking_programs(archive: &Archive, directory: &Path) -> Result<Vec<String>, Error> {
    super::validate_directory(&directory.to_string_lossy())?;
    Ok(super::uninstall::program_owners(&program_paths(
        archive, directory,
    )))
}

/// 仅在用户确认“关闭并更新”后调用，文件释放之前不进入更新写入阶段。
pub fn close_blocking_programs(archive: &Archive, directory: &Path) -> Result<(), Error> {
    super::validate_directory(&directory.to_string_lossy())?;
    super::uninstall::close_program_files(&program_paths(archive, directory), "更新")
}

pub fn is_legacy_upgrade(directory: &Path) -> bool {
    super::migration::required(directory)
}

/// 在解包与首个写入之前再次检查，防止确认后程序重新启动。
fn ensure_programs_available(archive: &Archive, directory: &Path) -> Result<(), Error> {
    if let Some(busy) = super::uninstall::busy_program(&program_paths(archive, directory)) {
        return Err(Error::message(format!(
            "{} 正在使用中，请关闭占用它的程序后重试。",
            busy.display()
        )));
    }
    Ok(())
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

/// 本次写入的文件。回滚只撤得掉新建的那些。
struct Written {
    /// 安装目录。回滚往上删到它为止。
    root: PathBuf,
    /// 安装目录原本就存在时不能删。
    root_created: bool,
    created: Vec<PathBuf>,
    replaced: Vec<PathBuf>,
}

impl Written {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            root_created: !root.is_dir(),
            created: Vec::new(),
            replaced: Vec::new(),
        }
    }

    /// 删掉本次新建的文件与随之空掉的目录。
    fn rollback(&self) {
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

/// 旧版把桥的文件平铺在根下、技能放在根下的 `skills\`，装载新布局的包时把它们归位。
/// 载荷自己还是旧布局时不动。
fn migrate(archive: &Archive, directory: &Path) -> Result<(), Error> {
    // 更名接管时保留完整旧树，不能把用户曾自行放入根 skills 的内容一起丢弃。
    if !super::migration::required(directory) {
        super::remove_retired_skills(archive, directory);
    }
    if bridge_directory(archive).is_none() {
        return Ok(());
    }
    let flat = directory.join("bridge.config.json");
    let nested = directory.join(bridge_config_path(archive));
    // 先搬到 `bridge\`，下面的写入会跳过它。
    if flat.is_file() && !nested.is_file() {
        if let Some(parent) = nested.parent() {
            fs::create_dir_all(parent).map_err(failed(format!("无法创建 {}", parent.display())))?;
        }
        fs::rename(&flat, &nested).map_err(failed(format!("无法移动 {}", flat.display())))?;
    }

    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("bgibridge.") {
            // 新包会把桥重新写到 `bridge\` 下；旧文件删不掉就留着。
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// 桥组件在载荷里的目录。返回 `None` 表示平铺在安装目录根下。
fn bridge_directory(archive: &Archive) -> Option<&str> {
    archive.entries().iter().find_map(|entry| {
        let (directory, name) = entry.path.rsplit_once('/')?;
        (name == BRIDGE_INJECTOR).then_some(directory)
    })
}

/// 桥配置在安装目录里的相对位置：桥组件在哪，它就在哪，文件名固定。
fn bridge_config_path(archive: &Archive) -> PathBuf {
    match bridge_directory(archive) {
        Some(directory) => relative(directory).join("bridge.config.json"),
        None => PathBuf::from("bridge.config.json"),
    }
}

/// 清单里的路径在安装目录里的落点。桥配置的模板名一律归到 `bridge_config_path`。
pub(super) fn destination(directory: &Path, archive: &Archive, path: &str) -> PathBuf {
    if is_bridge_config(path) {
        directory.join(bridge_config_path(archive))
    } else {
        directory.join(relative(path))
    }
}

/// 把载荷写进临时目录。这一步不碰安装目录。
fn extract(staging: &Path, archive: &Archive) -> Result<(), Error> {
    for (path, bytes) in archive.files() {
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
    archive: &Archive,
    written: &mut Written,
    progress: Progress,
) -> Result<(), Error> {
    let files = archive.files();
    for (index, (path, _)) in files.iter().enumerate() {
        let destination = destination(directory, archive, path);
        // 覆盖安装保留已有的桥配置，不换成包里的模板。
        if is_bridge_config(path) && destination.is_file() {
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(failed(format!("无法创建 {}", parent.display())))?;
        }
        progress(
            0.5 + 0.4 * index as f64 / files.len() as f64,
            &format!("正在写入 {path}"),
        );
        let existed = destination.is_file();
        let outcome = fs::copy(staging.join(relative(path)), &destination)
            .map_err(failed(format!("无法写入 {}", destination.display())));
        if let Err(error) = outcome {
            written.prune(&destination);
            return Err(error);
        }
        if existed {
            written.replaced.push(destination);
        } else {
            written.created.push(destination);
        }
    }
    Ok(())
}

/// 数据根固定为安装根的 `user\`：配置里没有这个字段时，恢复工具和引导 DLL 会在
/// `bridge\user\` 另建一棵树。
fn pin_data_root(directory: &Path, archive: &Archive) -> Result<(), Error> {
    if bridge_directory(archive).is_none() {
        return Ok(());
    }
    let path = directory.join(bridge_config_path(archive));
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(mut settings) = serde_json::from_str::<Value>(&text) else {
        return Ok(());
    };
    if !settings.is_object() {
        return Ok(());
    }
    let wanted = directory.join(DATA_DIRECTORY).to_string_lossy().to_string();
    if settings.get("userDirectory").and_then(Value::as_str) == Some(wanted.as_str()) {
        return Ok(());
    }
    settings["userDirectory"] = json!(wanted);
    crate::config::atomic_write(&path, &settings)
        .map_err(|error| Error::message(format!("无法写入 {}：{error}", path.display())))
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
