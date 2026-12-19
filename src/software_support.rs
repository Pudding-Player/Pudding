use crate::{
    Error, Result,
    extension::plugins::{MANIFEST_PATH, OfficialSource, PluginManifest, read_manifest},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX_CATALOG: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MAX_TREE: u64 = 4 * MAX_ARCHIVE;

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preferences {
    pub(crate) auto_connect: bool,
    pub(crate) launch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) launch_silently: Option<bool>,
    pub(crate) reconnect: bool,
    pub(crate) close_launched: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Artifact {
    url: String,
    bytes: u64,
    sha256: String,
}

impl OfficialSource {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.repository.trim().is_empty()
            || self.repository.len() > 200
            || self.repository.chars().any(char::is_control)
            || !(1..=6).contains(&self.urls.len())
            || self.urls.iter().collect::<HashSet<_>>().len() != self.urls.len()
            || self.urls.iter().any(|raw| {
                raw.len() > 2048 || !url::Url::parse(raw).is_ok_and(|url| source_url(&url))
            })
            || !hex_digest(&self.revision, 40)
            || !hex_digest(&self.sha256, 64)
            || !(1..=MAX_ARCHIVE).contains(&self.bytes)
            || !valid_date(&self.published_at)
            || self.version.trim().is_empty()
            || self.version.len() > 128
            || self.version.chars().any(char::is_control)
        {
            return Err(Error::Config(
                "插件声明的官方源码版本或校验信息无效。".into(),
            ));
        }
        Ok(())
    }

    fn artifacts(&self, app: &str, plugin_version: &str) -> Result<Vec<Artifact>> {
        self.validate()?;
        let mut artifacts: Vec<_> = self
            .urls
            .iter()
            .map(|url| Artifact {
                url: url.clone(),
                bytes: self.bytes,
                sha256: self.sha256.clone(),
            })
            .collect();
        // 旧安装包会保留同版插件，部分清单的 CNB 附件路径遗漏了构建号。
        // 仅匹配官方旧路径，优先尝试完整版本，仍按插件原有大小和摘要校验。
        if let Some((base, _)) = plugin_version.split_once('+')
            && semver::Version::parse(plugin_version).is_ok()
        {
            let mirror = |v: &str| {
                format!(
                    "https://cnb.cool/pudding-player/Pudding/-/releases/download/{app}-v{v}/{app}-{v}-source.tar.gz"
                )
            };
            let full = mirror(plugin_version);
            if self.urls[0] == mirror(base) && !self.urls.contains(&full) {
                artifacts.insert(
                    0,
                    Artifact {
                        url: full,
                        bytes: self.bytes,
                        sha256: self.sha256.clone(),
                    },
                );
            }
        }
        Ok(artifacts)
    }
}

fn source_url(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.domain().is_some_and(|host| {
            let host = host.trim_end_matches('.');
            host.contains('.') && !host.ends_with(".localhost") && !host.ends_with(".local")
        })
}

fn source_client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("Pudding/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            let host = url.domain().unwrap_or_default();
            let origin = attempt
                .previous()
                .first()
                .and_then(url::Url::domain)
                .unwrap_or_default();
            let cdn = (origin == "cnb.cool"
                && (host.ends_with(".cnb.cool") || host.ends_with(".myqcloud.com")))
                || (origin == "github.com" && host.ends_with(".githubusercontent.com"));
            if attempt.previous().len() <= 5 && source_url(url) && (host == origin || cdn) {
                attempt.follow()
            } else {
                attempt.error("源码下载重定向无效")
            }
        }))
        .build()?)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceRelease {
    build_identity: String,
    display_version: String,
    source_revision: String,
    published_at: String,
    attachment_revision: u32,
    source_format: u32,
    compatible_connections: String,
    artifact: Artifact,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppReleases {
    sources: Vec<SourceRelease>,
    #[serde(default)]
    connections: Vec<ConnectionRelease>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionRelease {
    connection_version: String,
    platform: String,
    pudding_compatibility: String,
    #[serde(default)]
    supported_builds: Vec<String>,
    artifact: Artifact,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    schema_version: u32,
    sequence: u64,
    apps: HashMap<String, AppReleases>,
}

#[derive(Deserialize, Serialize)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadState {
    state: &'static str,
    received: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'static str>,
}

struct Download {
    state: DownloadState,
    cancel: Arc<AtomicBool>,
}

pub(crate) struct Support {
    root: PathBuf,
    catalog_lock: Mutex<()>,
    connection_install: Mutex<()>,
    downloads: Mutex<HashMap<String, Download>>,
}

impl Support {
    /// 偏好只依赖安装清单和本地文件。已有的独立 HTTP 插件默认随启用状态接入。
    pub(crate) fn preferences(&self, app: &str, external: bool) -> Result<Preferences> {
        Self::validate_app(app)?;
        match fs::read(self.root.join(format!("{app}-preferences.json"))) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Preferences {
                auto_connect: external,
                ..Default::default()
            }),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn save_preferences(&self, app: &str, value: &Preferences) -> Result<()> {
        Self::validate_app(app)?;
        fs::create_dir_all(&self.root)?;
        crate::config::atomic_write(
            &self.root.join(format!("{app}-preferences.json")),
            &serde_json::to_value(value)?,
        )
    }

    pub(crate) fn new(user: &Path) -> Self {
        Self {
            root: crate::data_directory::path(user).join("software-support"),
            catalog_lock: Mutex::new(()),
            connection_install: Mutex::new(()),
            downloads: Mutex::new(HashMap::new()),
        }
    }

    /// 软件标识会拼进本机路径：以 ASCII 小写字母或数字起始，其后允许小写字母、
    /// 数字、`-`、`_`，最长 64，且不能是 Windows 保留设备名。
    pub(crate) fn validate_app(app: &str) -> Result<()> {
        let portable = app.len() <= 64
            && app
                .as_bytes()
                .first()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && app.bytes().skip(1).all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
            })
            && !reserved_device_name(app);
        if portable {
            Ok(())
        } else {
            Err(Error::Tool("软件标识无效。".into()))
        }
    }

    /// 已验签目录里该软件的全部条目；目录只解析一次。
    fn app_releases(&self, app: &str) -> Result<AppReleases> {
        // 拒绝使用损坏或无法验签的旧目录。独立插件的源码由自己的固定摘要验证。
        Ok(self
            .read_catalog()
            .unwrap_or_else(|error| {
                log::warn!("忽略不可用的本地版本目录：{error}");
                None
            })
            .and_then(|mut catalog| catalog.apps.remove(app))
            .unwrap_or_default())
    }

    fn read_catalog(&self) -> Result<Option<Catalog>> {
        match File::open(self.root.join("catalog.json")) {
            Ok(file) => Ok(Some(decode_catalog(&read_limited(file)?)?.0)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn refresh(&self) -> Result<()> {
        let (url, _) = trust_root()?;
        https_host(url)?;
        let bytes = read_limited(
            client()?
                .get(url)
                .timeout(Duration::from_secs(15))
                .send()?
                .error_for_status()?,
        )?;
        let (next, envelope) = decode_catalog(&bytes)?;
        let _guard = self.catalog_lock.lock().unwrap();
        if let Some(previous) = self.read_catalog()? {
            if previous.sequence > next.sequence {
                return Err(Error::Tool("分发目录版本比本机缓存旧。".into()));
            }
            if previous.sequence == next.sequence {
                let stored: Envelope =
                    serde_json::from_reader(File::open(self.root.join("catalog.json"))?)?;
                if stored.payload == envelope.payload {
                    return Ok(());
                }
                return Err(Error::Tool("分发目录序号冲突。".into()));
            }
        }
        fs::create_dir_all(&self.root)?;
        crate::config::atomic_write(
            &self.root.join("catalog.json"),
            &serde_json::to_value(envelope)?,
        )
    }

    fn compatible_releases(&self, app: &str, connection: &str) -> Result<Vec<SourceRelease>> {
        Self::validate_app(app)?;
        let connection = semver::Version::parse(connection).ok();
        let mut releases: Vec<_> = self
            .app_releases(app)?
            .sources
            .into_iter()
            .filter(|item| {
                connection.as_ref().is_some_and(|version| {
                    semver::VersionReq::parse(&item.compatible_connections)
                        .is_ok_and(|rule| rule.matches(version))
                })
            })
            .collect();
        releases.sort_by(|a, b| {
            b.attachment_revision
                .cmp(&a.attachment_revision)
                .then_with(|| b.published_at.cmp(&a.published_at))
        });
        Ok(releases)
    }

    fn latest_releases(mut releases: Vec<SourceRelease>) -> Vec<SourceRelease> {
        let mut seen = HashSet::new();
        releases.retain(|release| seen.insert(release.build_identity.clone()));
        releases.sort_by(|a, b| {
            b.published_at
                .cmp(&a.published_at)
                .then_with(|| b.build_identity.cmp(&a.build_identity))
        });
        releases
    }

    fn tree(&self, digest: &str) -> PathBuf {
        self.root.join("sources").join(digest)
    }

    fn installed(&self, digest: &str) -> bool {
        if !hex_digest(digest, 64) {
            return false;
        }
        let directory = self.tree(digest);
        [
            &self.root,
            &self.root.join("sources"),
            &directory,
            &directory.join("tree"),
        ]
        .iter()
        .all(|dir| {
            fs::symlink_metadata(dir)
                .is_ok_and(|meta| meta.is_dir() && !crate::data_directory::is_link(&meta))
        }) && fs::symlink_metadata(directory.join(".pudding-source")).is_ok_and(|meta| {
            meta.is_file() && !crate::data_directory::is_link(&meta) && meta.len() == 64
        }) && fs::read_to_string(directory.join(".pudding-source"))
            .is_ok_and(|marker| marker == digest)
    }

    // 查阅偏好属于软件，跨版本保留，不改变连接设置或插件的启停状态。
    fn source_enabled(&self, app: &str) -> Result<bool> {
        Self::validate_app(app)?;
        match fs::read(self.root.join(format!("{app}-source-access.json"))) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn set_source_enabled(&self, app: &str, enabled: bool) -> Result<()> {
        Self::validate_app(app)?;
        fs::create_dir_all(&self.root)?;
        crate::config::atomic_write(
            &self.root.join(format!("{app}-source-access.json")),
            &json!(enabled),
        )
    }

    pub(crate) fn remove_source(
        &self,
        app: &str,
        connection: &str,
        source: Option<&OfficialSource>,
        digest: &str,
    ) -> Result<()> {
        Self::validate_app(app)?;
        if !hex_digest(digest, 64)
            || !(source.is_some_and(|s| s.sha256 == digest)
                || self
                    .compatible_releases(app, connection)?
                    .iter()
                    .any(|item| item.artifact.sha256 == digest))
        {
            return Err(Error::Tool("源码版本已变更，请重新打开插件详情。".into()));
        }
        // 与下载登记互斥。只接受清单里的摘要，不接收前端传入的文件路径。
        let mut jobs = self.downloads.lock().unwrap();
        if jobs
            .get(digest)
            .is_some_and(|job| job.state.state == "downloading")
        {
            return Err(Error::Conflict("这份源码正在下载，请先取消下载。".into()));
        }
        let directory = self.tree(digest);
        if !self.installed(digest)
            || fs::read_dir(&directory)?.any(|entry| {
                entry.map_or(true, |item| {
                    item.file_name() != "tree" && item.file_name() != ".pudding-source"
                })
            })
        {
            return Err(Error::Tool("无法确认本地源码目录，未删除任何文件。".into()));
        }
        fs::remove_dir_all(&directory)?;
        jobs.remove(digest);
        Ok(())
    }

    pub(crate) fn view(
        &self,
        app: &str,
        connection: &str,
        host: Option<&str>,
        source: Option<&OfficialSource>,
    ) -> Result<Value> {
        let compatible = self.compatible_releases(app, connection)?;
        let mut releases = Self::latest_releases(compatible.clone());
        let downloads = self.downloads.lock().unwrap();
        let previous = compatible.iter().find(|item| {
            host == Some(item.build_identity.as_str()) && self.installed(&item.artifact.sha256)
        });
        // 同一构建的旧修订仍可单独删除，不能用新修订的下载 ID 代替。
        let latest_count = releases.len();
        let mut listed: HashSet<_> = releases.iter().map(|r| r.artifact.sha256.clone()).collect();
        releases.extend(
            compatible
                .iter()
                .filter(|item| {
                    listed.insert(item.artifact.sha256.clone())
                        && self.installed(&item.artifact.sha256)
                })
                .cloned(),
        );
        let mut packages: Vec<_> = releases.iter().enumerate().map(|(index, release)| {
            let current = index < latest_count && host == Some(release.build_identity.as_str());
            let digest = &release.artifact.sha256;
            json!({
                "id": digest, "version": release.display_version,
                "publishedAt": release.published_at, "bytes": release.artifact.bytes,
                "installed": self.installed(digest), "current": current,
                "updateAvailable": current && previous.is_some_and(|item| item.artifact.sha256 != *digest),
                "download": downloads.get(digest).map(|job| &job.state),
            })
        }).collect();
        if let Some(source) = source {
            source.validate()?;
            if !packages.iter().any(|item| item["id"] == source.sha256) {
                packages.push(json!({
                    "id": source.sha256, "version": source.version, "repository": source.repository, "pluginVersion":connection,
                    "hosts":source.urls.iter().filter_map(|s|https_host(s).ok()).collect::<Vec<_>>(),
                    "revision": source.revision, "publishedAt": source.published_at, "bytes": source.bytes,
                    "installed": self.installed(&source.sha256), "current": false,
                    "download": downloads.get(&source.sha256).map(|job| &job.state),
                }));
            }
        }
        drop(downloads);
        let update = self.connection_update(app, connection, host)?;
        let pending = self.connection_path(app).is_some_and(|path| {
            read_manifest::<Value>(&path)
                .ok()
                .flatten()
                .and_then(|manifest| {
                    crate::distribution::compare_versions(manifest["version"].as_str()?, connection)
                        .ok()
                })
                .is_some_and(|order| order.is_gt())
        });
        Ok(
            json!({"configured":trust_root().is_ok(),"packages":packages, "sourceEnabled":self.source_enabled(app)?,
            "connectionUpdate":update.map(|release|json!({"version":release.connection_version,"bytes":release.artifact.bytes})),
            "connectionPending":pending}),
        )
    }

    fn connection_update(
        &self,
        app: &str,
        connection: &str,
        host: Option<&str>,
    ) -> Result<Option<ConnectionRelease>> {
        let pudding = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("product version");
        Ok(self
            .app_releases(app)?
            .connections
            .into_iter()
            .filter(|release| {
                let compatible = semver::VersionReq::parse(&release.pudding_compatibility)
                    .is_ok_and(|requirement| requirement.matches(&pudding));
                crate::distribution::compare_versions(&release.connection_version, connection)
                    .is_ok_and(|order| order.is_gt())
                    && compatible
                    && release.platform == "windows-x64"
                    && cfg!(all(windows, target_arch = "x86_64"))
                    && (release.supported_builds.is_empty()
                        || host.is_some_and(|build| {
                            release.supported_builds.iter().any(|id| id == build)
                        }))
            })
            .max_by(|a, b| {
                crate::distribution::compare_versions(&a.connection_version, &b.connection_version)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }))
    }

    /// 启动时可覆盖内置插件的已安装连接组件：只认已验签目录里的合法键，目录解析一次。
    pub(crate) fn installed_connections(&self) -> Vec<(String, PathBuf)> {
        let Some(mut catalog) = self.read_catalog().ok().flatten() else {
            return Vec::new();
        };
        let Ok(pudding) = semver::Version::parse(env!("CARGO_PKG_VERSION")) else {
            return Vec::new();
        };
        catalog
            .apps
            .drain()
            .filter(|(app, _)| Self::validate_app(app).is_ok())
            .filter_map(|(app, releases)| {
                installed_connection(&self.root, &app, &releases, &pudding).map(|path| (app, path))
            })
            .collect()
    }

    pub(crate) fn connection_path(&self, app: &str) -> Option<PathBuf> {
        Self::validate_app(app).ok()?;
        let pudding = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
        installed_connection(&self.root, app, &self.app_releases(app).ok()?, &pudding)
    }

    pub(crate) fn install_connection(
        &self,
        app: &str,
        current: &str,
        host: Option<&str>,
    ) -> Result<()> {
        Self::validate_app(app)?;
        let _guard = self.connection_install.lock().unwrap();
        let release = self
            .connection_update(app, current, host)?
            .ok_or_else(|| Error::Tool("当前软件没有可用的连接组件更新。".into()))?;
        let digest = &release.artifact.sha256;
        let destination = self.root.join("connections").join(digest);
        let validate = |tree: &Path| -> Result<()> {
            let manifest: PluginManifest = read_manifest(tree)?
                .ok_or_else(|| Error::Tool(format!("连接组件缺少 {MANIFEST_PATH}")))?;
            let entry = manifest.unified_entry()?;
            if manifest.id != app
                || manifest.version != release.connection_version
                || !manifest.adapters.is_empty()
                || manifest
                    .mcp_servers
                    .iter()
                    .any(|server| server.validate().is_err())
                || manifest
                    .http_tools
                    .iter()
                    .any(|tool| tool.execution.validate().is_err())
            {
                return Err(Error::Tool("连接组件的版本或软件标识不匹配。".into()));
            }
            if let Some(entry) = entry {
                entry.packaged_file(tree)?;
            }
            if !manifest
                .skills
                .iter()
                .all(|path| safe_relative(path) && tree.join(path).is_dir())
                || manifest.skills.is_empty()
            {
                return Err(Error::Tool("连接组件缺少有效的基础技能目录。".into()));
            }
            Ok(())
        };
        self.fetch_archive(
            &release.artifact,
            &destination,
            &AtomicBool::new(false),
            false,
            validate,
        )?;
        let _catalog = self.catalog_lock.lock().unwrap();
        if self
            .connection_update(app, current, host)?
            .as_ref()
            .map(|next| &next.artifact.sha256)
            != Some(digest)
        {
            return Err(Error::Conflict("可用版本已变更，请重新检查更新。".into()));
        }
        crate::config::atomic_write(
            &self.root.join("connections").join(format!("{app}.json")),
            &json!(digest),
        )
    }

    /// 精确匹配构建的已验签源码优先。插件固定的快照只作为阅读参考，离线也能使用。
    pub(crate) fn active_source(
        &self,
        app: &str,
        connection: &str,
        build: impl FnOnce() -> Option<String>,
        source: Option<&OfficialSource>,
    ) -> Result<(PathBuf, Value)> {
        if !self.source_enabled(app)? {
            return Err(Error::Tool(
                "用户已关闭此软件的源码查阅。请仅使用现有接口和日志，不要通过其他途径读取源码。"
                    .into(),
            ));
        }
        let compatible = self.compatible_releases(app, connection)?;
        if !compatible.is_empty()
            && let Some(build) = build()
            && let Some(release) = compatible
                .into_iter()
                .find(|item| item.build_identity == build && self.installed(&item.artifact.sha256))
        {
            return Ok((
                self.tree(&release.artifact.sha256).join("tree"),
                json!({"app":app,"version":release.display_version,"revision":release.source_revision,"buildMatched":true}),
            ));
        }
        if let Some(source) = source {
            source.validate()?;
            if self.installed(&source.sha256) {
                return Ok((
                    self.tree(&source.sha256).join("tree"),
                    json!({"app":app,"pluginVersion":connection,"repository":source.repository,"version":source.version,"revision":source.revision,"buildMatched":false}),
                ));
            }
            return Err(Error::Tool(
                "可从「工具与扩展 → 插件」打开对应软件并下载源码。也可以直接使用插件已提供的接口。"
                    .into(),
            ));
        }
        Err(Error::Tool(
            "请根据软件当前提供的接口和运行状态核对。".into(),
        ))
    }

    pub(crate) fn download(
        self: &Arc<Self>,
        app: &str,
        connection: &str,
        source: Option<&OfficialSource>,
        digest: &str,
    ) -> Result<()> {
        Self::validate_app(app)?;
        let official = source.filter(|source| source.sha256 == digest);
        let artifacts = match official {
            Some(source) => source.artifacts(app, connection)?,
            None => vec![
                Self::latest_releases(self.compatible_releases(app, connection)?)
                    .into_iter()
                    .find(|release| release.artifact.sha256 == digest)
                    .ok_or_else(|| Error::Tool("源码版本已变更，请重新打开插件详情。".into()))?
                    .artifact,
            ],
        };
        let snapshot = official.is_some();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut downloads = self.downloads.lock().unwrap();
        if self.installed(digest) {
            return Ok(());
        }
        if downloads
            .get(digest)
            .is_some_and(|job| job.state.state == "downloading")
        {
            return Ok(());
        }
        downloads.insert(
            digest.into(),
            Download {
                state: DownloadState {
                    state: "downloading",
                    received: 0,
                    message: None,
                },
                cancel: cancel.clone(),
            },
        );
        drop(downloads);
        let service = self.clone();
        std::thread::spawn(move || {
            let digest = &artifacts[0].sha256;
            let destination = service.tree(digest);
            let mut result = Err(Error::Cancelled);
            for artifact in &artifacts {
                if cancel.load(Ordering::Relaxed) {
                    result = Err(Error::Cancelled);
                    break;
                }
                if let Some(job) = service.downloads.lock().unwrap().get_mut(digest) {
                    job.state.received = 0;
                }
                result =
                    service.fetch_archive(artifact, &destination, &cancel, snapshot, |_| Ok(()));
                if !matches!(
                    result,
                    Err(Error::Http(_) | Error::Timeout(_) | Error::Tool(_))
                ) {
                    break;
                }
                if let Ok(host) = https_host(&artifact.url) {
                    log::warn!("无法从 {host} 获取与插件匹配的源码");
                }
            }
            let mut jobs = service.downloads.lock().unwrap();
            if let Some(job) = jobs.get_mut(digest) {
                job.state.state = match result {
                    Ok(()) => "completed",
                    Err(Error::Cancelled) => "cancelled",
                    Err(error) => {
                        log::warn!("源码下载失败，已尝试插件提供的可用地址");
                        job.state.message = Some(match error {
                            Error::Http(_) | Error::Timeout(_) => {
                                "无法下载源码，请检查网络后重试。"
                            }
                            Error::Tool(_) => "源码包与插件声明不符，请检查插件更新。",
                            _ => "无法保存源码，请检查磁盘空间和目录权限。",
                        });
                        "failed"
                    }
                };
            }
        });
        Ok(())
    }

    pub(crate) fn cancel(&self, digest: &str) {
        if let Some(job) = self.downloads.lock().unwrap().get(digest) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn fetch_archive(
        &self,
        artifact: &Artifact,
        destination: &Path,
        cancel: &AtomicBool,
        snapshot: bool,
        validate: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let parent = destination.parent().expect("source store parent");
        fs::create_dir_all(parent)?;
        let tree = destination.join("tree");
        for path in [
            &self.root,
            parent,
            destination,
            &tree,
            &destination.join(".pudding-source"),
        ] {
            if fs::symlink_metadata(path).is_ok_and(|meta| crate::data_directory::is_link(&meta)) {
                return Err(Error::Config("下载目录不能是链接。".into()));
            }
        }
        let marked = fs::read_to_string(destination.join(".pudding-source"))
            .is_ok_and(|digest| digest == artifact.sha256);
        if marked && tree.is_dir() {
            return validate(&tree);
        }
        // 仅修复签名标记仍在而 tree 缺失的情况。保留无法确认归属的目录。
        let repair = marked && !tree.try_exists()?;
        if !repair && destination.try_exists()? {
            return Err(Error::Conflict("下载目录已有未识别的内容。".into()));
        }
        let staging = parent.join(format!(".{}", artifact.sha256));
        if staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        fs::create_dir(&staging)?;
        let result = (|| {
            let http = if snapshot {
                source_client()?
            } else {
                client()?
            };
            let mut response = http.get(&artifact.url).send()?.error_for_status()?;
            if response
                .content_length()
                .is_some_and(|len| len != artifact.bytes)
            {
                return Err(Error::Tool("下载大小与插件声明不符。".into()));
            }
            let archive = staging.join("download");
            let mut file = File::create(&archive)?;
            let mut hash = Sha256::new();
            let mut total = 0;
            let mut buffer = [0; 64 * 1024];
            loop {
                check_cancel(cancel)?;
                let count = response
                    .read(&mut buffer)
                    .map_err(|_| Error::Http("源码下载中断。".into()))?;
                if count == 0 {
                    break;
                }
                total += count as u64;
                if total > artifact.bytes {
                    return Err(Error::Tool("下载大小超过目录声明。".into()));
                }
                file.write_all(&buffer[..count])?;
                hash.update(&buffer[..count]);
                if let Some(job) = self.downloads.lock().unwrap().get_mut(&artifact.sha256) {
                    job.state.received = total;
                }
            }
            if total != artifact.bytes || format!("{:x}", hash.finalize()) != artifact.sha256 {
                return Err(Error::Tool("下载文件校验失败。".into()));
            }
            file.sync_all()?;
            drop(file);
            let tree = staging.join("tree");
            fs::create_dir(&tree)?;
            unpack(File::open(&archive)?, &tree, cancel, snapshot)?;
            validate(&tree)?;
            fs::remove_file(&archive)?;
            fs::write(staging.join(".pudding-source"), &artifact.sha256)?;
            check_cancel(cancel)?;
            if repair {
                fs::rename(staging.join("tree"), destination.join("tree"))?;
                fs::remove_dir_all(&staging)?;
            } else {
                fs::rename(&staging, destination)?;
            }
            Ok(())
        })();
        if result.is_err() && staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        result
    }
}

/// 激活缓存的摘要必须仍被已验签目录承认为与本产品兼容的连接组件，且包内清单的
/// 软件标识、版本与目录条目一致。
fn installed_connection(
    root: &Path,
    app: &str,
    releases: &AppReleases,
    pudding: &semver::Version,
) -> Option<PathBuf> {
    let index = root.join("connections").join(format!("{app}.json"));
    let digest: String = serde_json::from_reader(File::open(index).ok()?).ok()?;
    if !hex_digest(&digest, 64) {
        return None;
    }
    let release = releases.connections.iter().find(|release| {
        release.artifact.sha256 == digest
            && release.platform == "windows-x64"
            && cfg!(all(windows, target_arch = "x86_64"))
            && semver::VersionReq::parse(&release.pudding_compatibility)
                .is_ok_and(|rule| rule.matches(pudding))
    })?;
    let path = root.join("connections").join(digest).join("tree");
    let manifest: Value = read_manifest(&path).ok()??;
    (manifest["id"] == app && manifest["version"] == release.connection_version).then_some(path)
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn read_limited(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_CATALOG as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CATALOG {
        return Err(Error::Tool("分发目录过大。".into()));
    }
    Ok(bytes)
}

fn trust_root() -> Result<(&'static str, Vec<u8>)> {
    let url = option_env!("PUDDING_SUPPORT_CATALOG_URL").filter(|value| !value.is_empty());
    let key = option_env!("PUDDING_SUPPORT_PUBLIC_KEY")
        .and_then(|value| STANDARD.decode(value).ok())
        .filter(|key| key.len() == 32);
    url.zip(key)
        .ok_or_else(|| Error::Tool("请从插件详情选择源码版本。".into()))
}

fn https_host(raw: &str) -> Result<String> {
    let url = url::Url::parse(raw).map_err(|_| Error::Tool("无效的制品地址。".into()))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Tool("无效的制品地址。".into()));
    }
    url.host_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Tool("无效的制品地址。".into()))
}

fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

fn decode_catalog(bytes: &[u8]) -> Result<(Catalog, Envelope)> {
    let (_, key) = trust_root()?;
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    let invalid = || Error::Tool("版本目录未通过签名校验。".into());
    let payload = STANDARD.decode(&envelope.payload).map_err(|_| invalid())?;
    let signature = STANDARD
        .decode(&envelope.signature)
        .map_err(|_| invalid())?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&payload, &signature)
        .map_err(|_| invalid())?;
    let mut catalog: Catalog = serde_json::from_slice(&payload)?;
    if catalog.schema_version != 1 || catalog.sequence == 0 {
        return Err(invalid());
    }
    catalog
        .apps
        .retain(|app, _| Support::validate_app(app).is_ok());
    for releases in catalog.apps.values() {
        for release in &releases.sources {
            let artifact = &release.artifact;
            https_host(&artifact.url)?;
            if release.source_format != 1
                || release.attachment_revision == 0
                || release.build_identity.is_empty()
                || release.display_version.is_empty()
                || !hex_digest(&release.source_revision, 40)
                || !valid_date(&release.published_at)
                || semver::VersionReq::parse(&release.compatible_connections).is_err()
                || artifact.bytes == 0
                || artifact.bytes > MAX_ARCHIVE
                || !hex_digest(&artifact.sha256, 64)
            {
                return Err(Error::Tool("版本目录中的源码信息无效。".into()));
            }
        }
        for release in &releases.connections {
            https_host(&release.artifact.url)?;
            if release.artifact.bytes == 0
                || release.artifact.bytes > MAX_ARCHIVE
                || !hex_digest(&release.artifact.sha256, 64)
                || semver::Version::parse(&release.connection_version).is_err()
                || semver::VersionReq::parse(&release.pudding_compatibility).is_err()
            {
                return Err(Error::Tool("分发目录包含无效的连接组件。".into()));
            }
        }
    }
    Ok((catalog, envelope))
}

fn hex_digest(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn reserved_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|rest| {
                matches!(rest, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
        })
}

fn valid_date(value: &str) -> bool {
    let [year, month, day]: [&str; 3] = match value.split('-').collect::<Vec<_>>().try_into() {
        Ok(date) => date,
        Err(_) => return false,
    };
    if year.len() != 4
        || month.len() != 2
        || day.len() != 2
        || ![year, month, day]
            .iter()
            .all(|part| part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    let Ok(month) = time::Month::try_from(month.parse::<u8>().unwrap_or(0)) else {
        return false;
    };
    time::Date::from_calendar_date(year.parse().unwrap_or(0), month, day.parse().unwrap_or(0))
        .is_ok()
}

fn unpack(file: File, root: &Path, cancel: &AtomicBool, snapshot: bool) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut bytes = 0;
    let mut files = 0;
    for (index, entry) in archive.entries()?.enumerate() {
        check_cancel(cancel)?;
        let mut entry = entry?;
        bytes += entry.size();
        if index >= 100_000 || bytes > MAX_TREE {
            return Err(Error::Tool("源码压缩包超过解包限制。".into()));
        }
        let path = entry.path()?;
        if snapshot {
            // 插件源码归档约定统一带一层根目录。仅落盘普通文本，不恢复权限或链接。
            if !entry.header().entry_type().is_file() || entry.size() > 8 * 1024 * 1024 {
                continue;
            }
            let mut parts = path.components();
            if !matches!(parts.next(), Some(Component::Normal(_)))
                || parts.as_path().as_os_str().is_empty()
                || !safe_relative(parts.as_path())
            {
                return Err(Error::Tool("源码压缩包包含无效路径。".into()));
            }
            let output = root.join(parts.as_path());
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            if data.contains(&0) || std::str::from_utf8(&data).is_err() {
                continue;
            }
            fs::create_dir_all(output.parent().expect("scoped source file"))?;
            File::create_new(output)?.write_all(&data)?;
            files += 1;
            continue;
        }
        if !safe_relative(&path)
            || !(entry.header().entry_type().is_file() || entry.header().entry_type().is_dir())
        {
            return Err(Error::Tool("源码压缩包包含不受支持的路径或链接。".into()));
        }
        if entry.header().entry_type().is_file() {
            files += 1;
        }
        if !entry.unpack_in(root)? {
            return Err(Error::Tool("源码压缩包路径超出目录。".into()));
        }
    }
    if files == 0 {
        return Err(Error::Tool("源码压缩包没有文件。".into()));
    }
    Ok(())
}

pub(crate) fn safe_relative(path: &Path) -> bool {
    path.components().all(|part| match part {
        Component::CurDir => true,
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            let prefix = name.split('.').next().unwrap_or("").to_ascii_uppercase();
            !name.ends_with([' ', '.'])
                && !name.contains(['\\', ':', '<', '>', '|', '?', '*', '"'])
                && !name.chars().any(char::is_control)
                && !matches!(prefix.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !((prefix.starts_with("COM") || prefix.starts_with("LPT"))
                    && prefix[3..].chars().count() == 1
                    && prefix[3..]
                        .chars()
                        .all(|c| matches!(c, '1'..='9' | '¹' | '²' | '³')))
        }
        _ => false,
    })
}
