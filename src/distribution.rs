use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
mod sources;
pub use sources::Route as UpdateRoute;

const SERVICE: &str = "https://sleepy-doll.restless-nh3.com";
const DOWNLOAD_HOST: &str = "sleepy-doll-download.restless-nh3.com";
const MAX_INSTALLER: u64 = 256 * 1024 * 1024;
/// 统计出口注册前允许积压的事件数上限；超出丢最旧的。
const MAX_PENDING_EVENTS: usize = 32;

/// 统计事件出口：把白名单负载交给宿主（桌面壳转发给界面里的 Google tag）。
/// 只在锁外调用，实现里不得再拿 Distribution 的锁。
pub type EventSink = Arc<dyn Fn(&Value) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Release {
    pub version: String,
    pub channel: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
    pub published_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preferences {
    client_id: String,
    analytics_enabled: bool,
    channel: String,
    pending_version: Option<String>,
    #[serde(default)]
    route: UpdateRoute,
    #[serde(default = "automatic_updates")]
    automatic_updates: bool,
    #[serde(default)]
    ready_release: Option<Release>,
    #[serde(default)]
    last_checked: Option<String>,
}
const fn automatic_updates() -> bool {
    true
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    phase: &'static str,
    received: u64,
    total: u64,
    source: Option<sources::Source>,
    error: Option<String>,
}

#[derive(Default)]
struct Background {
    started: AtomicBool,
    stopped: AtomicBool,
    wake: Mutex<bool>,
    changed: Condvar,
}

pub struct Distribution {
    root: PathBuf,
    preferences: Mutex<Preferences>,
    release: Mutex<Option<Release>>,
    downloaded: Mutex<Option<PathBuf>>,
    operation: Mutex<()>,
    session_id: u64,
    delivery: Mutex<EventDelivery>,
    progress: Mutex<UpdateProgress>,
    background: Arc<Background>,
    preference_revision: AtomicU64,
}

/// 出口与积压队列共用一把锁：注册时的 drain 与新事件的入队/直发原子完成，
/// 事件不会在「取到 None 出口」与「入队」之间被注册流程漏掉。
struct EventDelivery {
    sink: Option<EventSink>,
    pending: VecDeque<Value>,
}

fn version_parts(version: &str) -> Result<semver::Version> {
    if version.len() > 128 {
        return Err(Error::Config("版本号超过长度限制".into()));
    }
    semver::Version::parse(version).map_err(|_| Error::Config("版本号必须符合 SemVer".into()))
}

/// 与 BGI Semver 3 的 CompareSortOrderTo 一致，同优先级时逐段按 ASCII 比较构建标识。
pub fn compare_versions(left: &str, right: &str) -> Result<std::cmp::Ordering> {
    let left = version_parts(left)?;
    let right = version_parts(right)?;
    Ok(left.cmp_precedence(&right).then_with(|| {
        left.build
            .as_str()
            .split('.')
            .cmp(right.build.as_str().split('.'))
    }))
}

fn validate_channel(version: &str, channel: &str) -> Result<()> {
    let version = version_parts(version)?;
    if !matches!(channel, "stable" | "test") || (channel == "stable" && !version.pre.is_empty()) {
        return Err(Error::Config("测试版本不能进入正式通道".into()));
    }
    Ok(())
}

fn build_channel() -> Result<String> {
    let channel = env!("PUDDING_RELEASE_CHANNEL");
    validate_channel(env!("CARGO_PKG_VERSION"), channel)?;
    Ok(channel.into())
}

// 白名单事件字段：不含对话内容、模型 key、文件路径。
fn event_payload(
    enabled: bool,
    client_id: &str,
    name: &str,
    target_version: Option<&str>,
    channel: &str,
    session_id: u64,
) -> Option<Value> {
    if !enabled {
        return None;
    }
    Some(
        json!({"clientId":client_id,"event":name,"version":env!("CARGO_PKG_VERSION"),
        "targetVersion":target_version,"channel":channel,"platform":"windows","sessionId":session_id}),
    )
}

fn validate_release(release: &Release, channel: &str) -> Result<()> {
    validate_channel(&release.version, channel)?;
    let url =
        url::Url::parse(&release.url).map_err(|_| Error::Config("更新地址格式不正确".into()))?;
    let installer_paths = ["Pudding", "Sleepy-Doll"].map(|product| {
        format!(
            "/releases/{}/{product}-{}-setup.exe",
            release.version, release.version
        )
    });
    if release.channel != channel
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.host_str() == Some(DOWNLOAD_HOST)
            && installer_paths.iter().any(|path| url.path() == path)
            || url.host_str() == Some("github.com")
                && url.path()
                    == format!(
                        "/{}/releases/download/v{}/Pudding-{}-setup.exe",
                        sources::GITHUB_REPO,
                        release.version,
                        release.version
                    )
            || url.host_str() == Some("cnb.cool")
                && url.path()
                    == format!(
                        "/{}/-/releases/download/v{}/Pudding-{}-setup.exe",
                        sources::CNB_REPO,
                        release.version,
                        release.version
                    ))
        || release.size == 0
        || release.size > MAX_INSTALLER
        || release.sha256.len() != 64
        || !release.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Config("更新清单未通过来源和文件校验".into()));
    }
    Ok(())
}

impl Distribution {
    pub fn load(user_directory: &Path) -> Result<Self> {
        let root = crate::data_directory::path(user_directory).join("updates");
        fs::create_dir_all(&root)?;
        let path = root.join("preferences.json");
        let preferences = if path.exists() {
            serde_json::from_slice(&fs::read(&path)?)?
        } else {
            Preferences {
                client_id: uuid::Uuid::new_v4().to_string(),
                analytics_enabled: crate::setup::initial_analytics_enabled().unwrap_or(true),
                channel: build_channel()?,
                pending_version: None,
                route: UpdateRoute::Auto,
                automatic_updates: true,
                ready_release: None,
                last_checked: None,
            }
        };
        let service = Self {
            root,
            preferences: Mutex::new(preferences),
            release: Mutex::new(None),
            downloaded: Mutex::new(None),
            operation: Mutex::new(()),
            delivery: Mutex::new(EventDelivery {
                sink: None,
                pending: VecDeque::new(),
            }),
            session_id: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            progress: Mutex::new(UpdateProgress {
                phase: "idle",
                ..Default::default()
            }),
            background: Arc::new(Background::default()),
            preference_revision: AtomicU64::new(0),
        };
        service.restore_download();
        service.save()?;
        Ok(service)
    }

    /// 待更新清单与包都留在用户数据中，下一次启动不依赖网络恢复已校验的更新。
    fn restore_download(&self) {
        let (release, channel) = {
            let preferences = self.preferences.lock().unwrap();
            (
                preferences.ready_release.clone(),
                preferences.channel.clone(),
            )
        };
        let Some(release) = release else { return };
        let path = self
            .root
            .join(format!("Pudding-{}-setup.exe", release.version));
        if validate_release(&release, &channel).is_ok()
            && compare_versions(&release.version, env!("CARGO_PKG_VERSION"))
                .is_ok_and(|order| order.is_gt())
            && verified_package(&path, &release)
        {
            *self.progress.lock().unwrap() = UpdateProgress {
                phase: "ready",
                received: release.size,
                total: release.size,
                ..Default::default()
            };
            *self.release.lock().unwrap() = Some(release);
            *self.downloaded.lock().unwrap() = Some(path);
        } else {
            self.preferences.lock().unwrap().ready_release = None;
        }
    }

    fn save(&self) -> Result<()> {
        crate::config::atomic_write(
            &self.root.join("preferences.json"),
            &serde_json::to_value(&*self.preferences.lock().unwrap())?,
        )
    }

    pub fn state(&self) -> Value {
        let preferences = self.preferences.lock().unwrap();
        json!({"currentVersion":env!("CARGO_PKG_VERSION"), "currentChannel":build_channel().unwrap_or_else(|_| "test".into()), "channel":preferences.channel,
            "analyticsEnabled":preferences.analytics_enabled,"release":*self.release.lock().unwrap(),
            "downloaded":self.downloaded.lock().unwrap().is_some(),"route":preferences.route,"automaticUpdates":preferences.automatic_updates,"lastChecked":preferences.last_checked,"update":*self.progress.lock().unwrap()})
    }

    pub fn configure(&self, enabled: bool, channel: &str) -> Result<Value> {
        if !matches!(channel, "test" | "stable") {
            return Err(Error::Config("更新通道必须是 test 或 stable".into()));
        }
        let _operation = self.operation.lock().unwrap();
        {
            let mut preferences = self.preferences.lock().unwrap();
            preferences.analytics_enabled = enabled;
            preferences.channel = channel.into();
            preferences.ready_release = None;
        }
        *self.release.lock().unwrap() = None;
        *self.downloaded.lock().unwrap() = None;
        self.preference_revision.fetch_add(1, Ordering::AcqRel);
        *self.progress.lock().unwrap() = UpdateProgress {
            phase: "idle",
            ..Default::default()
        };
        self.save()?;
        *self.background.wake.lock().unwrap() = true;
        self.background.changed.notify_all();
        // 开关变化立即通知界面：关闭时前端可以马上停用 Google tag。
        self.emit(json!({"analyticsEnabled": enabled}));
        Ok(self.state())
    }

    /// 注册统计事件出口。只注册一次；在锁内原子完成注册与积压转交，锁外按序调用出口。
    pub fn set_sink(&self, sink: EventSink) {
        let queued = {
            let mut delivery = self.delivery.lock().unwrap();
            if delivery.sink.is_some() {
                return;
            }
            delivery.sink = Some(sink.clone());
            std::mem::take(&mut delivery.pending)
        };
        for payload in queued {
            sink(&payload);
        }
    }

    /// 事件交给出口；出口尚未注册时进有界启动队列。锁外调用出口。
    fn emit(&self, payload: Value) {
        let sink = {
            let mut delivery = self.delivery.lock().unwrap();
            match &delivery.sink {
                Some(sink) => sink.clone(),
                None => {
                    if delivery.pending.len() >= MAX_PENDING_EVENTS {
                        delivery.pending.pop_front();
                    }
                    delivery.pending.push_back(payload);
                    return;
                }
            }
        };
        sink(&payload);
    }

    fn client(&self, seconds: u64) -> Result<reqwest::blocking::Client> {
        sources::client(seconds)
    }

    pub fn configure_updates(
        &self,
        route: UpdateRoute,
        automatic: bool,
        channel: Option<&str>,
    ) -> Result<Value> {
        if channel.is_some_and(|channel| !matches!(channel, "stable" | "test")) {
            return Err(Error::Config("更新通道必须是 test 或 stable".into()));
        }
        let _operation = self
            .operation
            .try_lock()
            .map_err(|_| Error::Conflict("正在检查或下载更新，请完成后再修改更新设置".into()))?;
        let (route_changed, channel_changed) = {
            let preferences = self.preferences.lock().unwrap();
            (
                preferences.route != route,
                channel.is_some_and(|channel| channel != preferences.channel),
            )
        };
        {
            let mut saved = self.preferences.lock().unwrap();
            let mut preferences = saved.clone();
            preferences.route = route;
            preferences.automatic_updates = automatic;
            if let Some(channel) = channel {
                preferences.channel = channel.into();
            }
            if channel_changed {
                preferences.ready_release = None;
            }
            if channel_changed || route_changed {
                preferences.last_checked = None;
            }
            crate::config::atomic_write(
                &self.root.join("preferences.json"),
                &serde_json::to_value(&preferences)?,
            )?;
            *saved = preferences;
        }
        self.preference_revision.fetch_add(1, Ordering::AcqRel);
        if channel_changed || route_changed && self.downloaded.lock().unwrap().is_none() {
            *self.release.lock().unwrap() = None;
            *self.downloaded.lock().unwrap() = None;
            *self.progress.lock().unwrap() = UpdateProgress {
                phase: "idle",
                ..Default::default()
            };
        }
        *self.background.wake.lock().unwrap() = true;
        self.background.changed.notify_all();
        Ok(self.state())
    }

    /// 只由桌面宿主启动。下载完成后只保留包，应用更新由完全退出或手动重启触发。
    pub fn start_background(self: &Arc<Self>) {
        if self.background.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak = Arc::downgrade(self);
        let control = self.background.clone();
        std::thread::spawn(move || {
            let mut delay = Duration::from_secs(5);
            loop {
                let wake = control.wake.lock().unwrap();
                let (mut wake, _) = control
                    .changed
                    .wait_timeout_while(wake, delay, |wake| {
                        !*wake && !control.stopped.load(Ordering::Acquire)
                    })
                    .unwrap();
                *wake = false;
                drop(wake);
                if control.stopped.load(Ordering::Acquire) {
                    break;
                }
                let Some(service) = weak.upgrade() else {
                    break;
                };
                let enabled = service.preferences.lock().unwrap().automatic_updates;
                let ready = service.downloaded.lock().unwrap().is_some();
                if enabled && !ready {
                    let revision = service.preference_revision.load(Ordering::Acquire);
                    let outcome = service.check().and_then(|state| {
                        if state["release"].is_object()
                            && service.preferences.lock().unwrap().automatic_updates
                            && revision == service.preference_revision.load(Ordering::Acquire)
                        {
                            service.download()
                        } else {
                            Ok(state)
                        }
                    });
                    if let Err(error) = outcome {
                        if revision != service.preference_revision.load(Ordering::Acquire) {
                            continue;
                        }
                        let mut progress = service.progress.lock().unwrap();
                        progress.phase = "idle";
                        progress.error = Some(error.user_message());
                    }
                }
                delay = Duration::from_secs(3600);
            }
        });
    }

    pub fn stop_background(&self) {
        self.background.stopped.store(true, Ordering::Release);
        *self.background.wake.lock().unwrap() = true;
        self.background.changed.notify_all();
    }

    pub fn record(&self, name: &str, target_version: Option<&str>) {
        let (client_id, channel, enabled) = {
            let preferences = self.preferences.lock().unwrap();
            (
                preferences.client_id.clone(),
                preferences.channel.clone(),
                preferences.analytics_enabled,
            )
        };
        let Some(payload) = event_payload(
            enabled,
            &client_id,
            name,
            target_version,
            &channel,
            self.session_id,
        ) else {
            return;
        };
        self.emit(payload);
    }

    pub fn startup(&self) {
        self.record("app_start", None);
        let pending = self.preferences.lock().unwrap().pending_version.clone();
        if pending.as_deref() == Some(env!("CARGO_PKG_VERSION")) {
            self.record("update_success", pending.as_deref());
            self.preferences.lock().unwrap().pending_version = None;
            let _ = self.save();
        }
    }

    pub fn check(&self) -> Result<Value> {
        let _operation = self.operation.lock().unwrap();
        if self.downloaded.lock().unwrap().is_some() {
            return Ok(self.state());
        }
        let (channel, route) = {
            let preferences = self.preferences.lock().unwrap();
            (preferences.channel.clone(), preferences.route)
        };
        {
            let mut progress = self.progress.lock().unwrap();
            progress.phase = "checking";
            progress.error = None;
        }
        let found = match sources::discover(route, &channel) {
            Ok(found) => found,
            Err(error) => {
                let mut progress = self.progress.lock().unwrap();
                progress.phase = "idle";
                progress.error = Some(error.user_message());
                return Err(error);
            }
        };
        let found = found.filter(|(_, release)| {
            compare_versions(&release.version, env!("CARGO_PKG_VERSION"))
                .is_ok_and(|order| order.is_gt())
        });
        let mut cached = None;
        if let Some((_, release)) = &found {
            let path = self
                .root
                .join(format!("Pudding-{}-setup.exe", release.version));
            if verified_package(&path, release) {
                cached = Some(path);
            }
        }
        {
            let mut progress = self.progress.lock().unwrap();
            progress.phase = if cached.is_some() { "ready" } else { "idle" };
            progress.source = found.as_ref().map(|(source, _)| *source);
            progress.total = found.as_ref().map_or(0, |(_, release)| release.size);
            progress.received = if cached.is_some() { progress.total } else { 0 };
        }
        let release = found.map(|(_, release)| release);
        {
            let mut preferences = self.preferences.lock().unwrap();
            preferences.last_checked = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .ok();
            preferences.ready_release = if cached.is_some() {
                release.clone()
            } else {
                None
            };
        }
        *self.release.lock().unwrap() = release;
        *self.downloaded.lock().unwrap() = cached;
        self.save()?;
        Ok(self.state())
    }

    pub fn download(&self) -> Result<Value> {
        let _operation = self.operation.lock().unwrap();
        let release = self
            .release
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::Conflict("请先检查更新".into()))?;
        validate_release(&release, &self.preferences.lock().unwrap().channel)?;
        let ready = self.downloaded.lock().unwrap().is_some();
        if ready {
            return Ok(self.state());
        }
        let path = self
            .root
            .join(format!("Pudding-{}-setup.exe", release.version));
        let partial = path.with_extension("partial");
        {
            let mut progress = self.progress.lock().unwrap();
            progress.phase = "downloading";
            progress.received = 0;
            progress.total = release.size;
            progress.error = None;
        }
        let mut urls = vec![release.url.clone()];
        if self.preferences.lock().unwrap().route == UpdateRoute::Auto {
            for url in sources::package_urls(&release.version) {
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
        }
        let mut failure = None;
        for url in urls {
            let outcome = (|| -> Result<()> {
                let mut response = self.client(180)?.get(&url).send()?.error_for_status()?;
                if response
                    .content_length()
                    .is_some_and(|length| length != release.size)
                {
                    return Err(Error::Config("安装包大小与更新清单不一致".into()));
                }
                let mut file = fs::File::create(&partial)?;
                let mut hash = Sha256::new();
                let mut total = 0_u64;
                let mut buffer = [0_u8; 64 * 1024];
                loop {
                    if self.background.stopped.load(Ordering::Acquire) {
                        return Err(Error::Conflict("更新下载已停止".into()));
                    }
                    let count = response.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    total += count as u64;
                    self.progress.lock().unwrap().received = total;
                    if total > release.size {
                        return Err(Error::Config("安装包超过声明大小".into()));
                    }
                    hash.update(&buffer[..count]);
                    file.write_all(&buffer[..count])?;
                }
                file.sync_all()?;
                drop(file);
                if total != release.size
                    || format!("{:x}", hash.finalize()) != release.sha256.to_lowercase()
                {
                    return Err(Error::Config("安装包 SHA-256 校验失败，请重新下载".into()));
                }
                if path.exists() {
                    fs::remove_file(&path)?;
                }
                fs::rename(&partial, &path)?;
                self.preferences.lock().unwrap().ready_release = Some(release.clone());
                self.save()?;
                *self.downloaded.lock().unwrap() = Some(path.clone());
                Ok(())
            })();
            if outcome.is_err() {
                let _ = fs::remove_file(&partial);
            }
            match outcome {
                Ok(()) => {
                    self.progress.lock().unwrap().phase = "ready";
                    return Ok(self.state());
                }
                Err(error) => failure = Some(error),
            }
            if self.background.stopped.load(Ordering::Acquire) {
                break;
            }
        }
        let error = failure.unwrap_or_else(|| Error::Config("更新下载失败".into()));
        {
            let mut progress = self.progress.lock().unwrap();
            progress.phase = "idle";
            progress.error = Some(error.user_message());
        }
        Err(error)
    }

    pub fn installer(&self) -> Result<PathBuf> {
        let _operation = self.operation.lock().unwrap();
        let path = self
            .downloaded
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::Conflict("请先下载并校验更新".into()))?;
        let release = self
            .release
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::Conflict("更新清单已失效".into()))?;
        validate_release(&release, &self.preferences.lock().unwrap().channel)?;
        if !verified_package(&path, &release) {
            return Err(Error::Config("已下载的安装包校验失败".into()));
        }
        self.preferences.lock().unwrap().pending_version = Some(release.version);
        self.save()?;
        Ok(path)
    }

    /// 上次尝试未成功时保留旧版启动和手动重试，避免每次打开都陷入安装循环。
    pub fn automatic_installer(&self) -> Result<Option<PathBuf>> {
        {
            let preferences = self.preferences.lock().unwrap();
            if !preferences.automatic_updates
                || preferences.ready_release.as_ref().is_none_or(|release| {
                    preferences.pending_version.as_deref() == Some(release.version.as_str())
                })
            {
                return Ok(None);
            }
        }
        self.installer().map(Some)
    }
}

fn verified_package(path: &Path, release: &Release) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() == release.size)
        && fs::read(path).is_ok_and(|bytes| {
            format!("{:x}", Sha256::digest(&bytes)) == release.sha256.to_lowercase()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_compare_numerically() {
        assert!(version_parts("0.1.10").unwrap() > version_parts("0.1.9").unwrap());
        assert!(version_parts("0.0.1-test").is_ok());
        for version in ["0.01.0", "0.1.0-alpha.01", "v0.1.0", "0.1.0/evil"] {
            assert!(version_parts(version).is_err(), "{version}");
        }
    }

    #[test]
    fn release_prereleases_sort_before_the_final_version() {
        let versions = [
            "0.2.0-alpha.2",
            "0.2.0-alpha.10",
            "0.2.0-beta.1",
            "0.2.0-rc.1",
            "0.2.0",
        ];
        for pair in versions.windows(2) {
            assert!(
                version_parts(pair[0])
                    .unwrap()
                    .cmp_precedence(&version_parts(pair[1]).unwrap())
                    .is_lt()
            );
        }
        assert!(compare_versions("0.2.0+one", "0.2.0+two").unwrap().is_lt());
    }

    #[test]
    fn release_channels_are_explicit_and_do_not_depend_on_major_version() {
        assert!(validate_channel("0.1.0", "test").is_ok());
        assert!(validate_channel("0.1.0", "stable").is_ok());
        assert!(validate_channel("1.0.0-alpha.1", "stable").is_err());
        assert!(validate_channel("1.0.0-alpha.1", "test").is_ok());
        assert!(validate_channel("1.0.0", "unknown").is_err());
        assert_eq!(build_channel().unwrap(), serde_json::from_str::<Value>(include_str!("../release-channel.json")).unwrap()["channel"].as_str().unwrap());
    }
    #[test]
    fn update_manifest_rejects_untrusted_hosts_and_channels() {
        let mut release = Release {
            version: "0.1.0".into(),
            channel: "stable".into(),
            url: format!("https://{DOWNLOAD_HOST}/releases/0.1.0/Pudding-0.1.0-setup.exe"),
            size: 7_000_000,
            sha256: "a".repeat(64),
            notes: String::new(),
            published_at: String::new(),
        };
        assert!(validate_release(&release, "stable").is_ok());
        assert!(validate_release(&release, "test").is_err());
        release.url = format!("https://{DOWNLOAD_HOST}/releases/0.1.0/Sleepy-Doll-0.1.0-setup.exe");
        assert!(validate_release(&release, "stable").is_ok());
        release.url = format!("https://{DOWNLOAD_HOST}/releases/0.1.0/Sleepy-Doll-0.2.0-setup.exe");
        assert!(validate_release(&release, "stable").is_err());
        release.url = "https://example.com/installer.exe".into();
        assert!(validate_release(&release, "stable").is_err());
    }

    #[test]
    fn release_manifest_accepts_test_versions_only_in_test_channel() {
        let mut release = Release {
            version: "0.2.0-alpha.10".into(),
            channel: "test".into(),
            url: format!(
                "https://{DOWNLOAD_HOST}/releases/0.2.0-alpha.10/Pudding-0.2.0-alpha.10-setup.exe"
            ),
            size: 7_000_000,
            sha256: "a".repeat(64),
            notes: String::new(),
            published_at: String::new(),
        };
        assert!(validate_release(&release, "test").is_ok());
        release.channel = "stable".into();
        assert!(validate_release(&release, "stable").is_err());
        release.channel = "test".into();
        release.url.push_str("?anything=1");
        assert!(validate_release(&release, "test").is_err());
    }

    #[test]
    fn analytics_disabled_produces_no_payload() {
        assert!(event_payload(false, "client", "app_start", None, "stable", 1).is_none());
    }

    #[test]
    fn analytics_enabled_payload_contains_only_whitelisted_fields() {
        let payload = event_payload(true, "client", "app_start", None, "stable", 1).unwrap();
        let mut keys: Vec<&str> = payload
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "channel",
                "clientId",
                "event",
                "platform",
                "sessionId",
                "targetVersion",
                "version"
            ]
        );
    }

    /// 每个用例独立的用户目录，都在 target 下，不碰系统临时目录。
    /// 复位只靠覆写固定偏好内容，不删除目录（删除统一走 Remove-Directory.ps1，由 Root 执行）。
    fn test_service(tag: &str) -> Distribution {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(".tmp")
            .join("ga-direct")
            .join(tag);
        // 幂等复位：覆写固定偏好内容（默认关闭），不删除目录。
        let preferences = crate::data_directory::path(&root).join("updates");
        std::fs::create_dir_all(&preferences).unwrap();
        std::fs::write(
            preferences.join("preferences.json"),
            r#"{"clientId":"00000000-0000-0000-0000-000000000000","analyticsEnabled":false,"channel":"test","pendingVersion":null}"#,
        )
        .unwrap();
        Distribution::load(&root).unwrap()
    }

    /// 并发交接：多线程 emit 与 set_sink 注册交错时，除 32 上限淘汰外事件不丢、不重复。
    #[test]
    fn concurrent_emit_and_sink_registration_lose_no_events() {
        let service = Arc::new(test_service("concurrent-handover"));
        service.configure(true, "test").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        // 总数低于队列上限（1 条控制 + 20 条事件），任何一条都不允许丢或重复；
        // 注册与多线程 emit 交错进行，验证 drain 与入队原子交接。
        let writers: Vec<_> = (0..4_u64)
            .map(|writer| {
                let service = service.clone();
                std::thread::spawn(move || {
                    for index in 0..5_u64 {
                        service.emit(json!({"writer":writer, "index":index}));
                    }
                })
            })
            .collect();
        service.set_sink(Arc::new(move |payload| {
            recorder.lock().unwrap().push(payload.clone());
        }));
        for writer in writers {
            writer.join().unwrap();
        }
        let events = events.lock().unwrap();
        let mut seen: Vec<(u64, u64)> = events
            .iter()
            // configure(true) 的 analyticsEnabled 控制消息不是业务事件，先过滤再解构。
            .filter(|item| item.get("writer").is_some())
            .map(|item| {
                (
                    item["writer"].as_u64().unwrap(),
                    item["index"].as_u64().unwrap(),
                )
            })
            .collect();
        seen.sort_unstable();
        let expected: Vec<(u64, u64)> = (0..4_u64)
            .flat_map(|writer| (0..5_u64).map(move |index| (writer, index)))
            .collect();
        assert_eq!(seen, expected);
    }

    fn delivered(tag: &str) -> (Distribution, Arc<Mutex<Vec<Value>>>) {
        let service = test_service(tag);
        service.configure(true, "test").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        service.set_sink(Arc::new(move |payload| {
            recorder.lock().unwrap().push(payload.clone());
        }));
        (service, events)
    }

    #[test]
    fn configure_emits_enable_and_disable_controls() {
        let (service, events) = delivered("configure-controls");
        service.configure(false, "test").unwrap();
        let events = events.lock().unwrap();
        let last = events.last().unwrap();
        assert_eq!(last["analyticsEnabled"], json!(false));
        assert!(
            events
                .iter()
                .any(|item| item["analyticsEnabled"] == json!(true))
        );
    }

    #[test]
    fn startup_events_hand_over_to_sink_in_order() {
        let service = test_service("startup-handover");
        service.configure(true, "test").unwrap();
        service.record("app_start", None);
        service.record("update_success", Some("0.0.2"));
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        service.set_sink(Arc::new(move |payload| {
            recorder.lock().unwrap().push(payload.clone());
        }));
        let events = events.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|item| item["event"] == json!("app_start"))
        );
        // 控制消息先于两个启动事件，顺序保持。
        assert_eq!(events[0]["analyticsEnabled"], json!(true));
        assert_eq!(events[1]["event"], json!("app_start"));
        assert_eq!(events[2]["event"], json!("update_success"));
    }

    #[test]
    fn pending_queue_is_bounded_at_32() {
        let service = test_service("bounded-queue");
        service.configure(true, "test").unwrap();
        for index in 0..40 {
            service.record("app_start", None);
            assert_eq!(
                service.delivery.lock().unwrap().pending.len(),
                (index + 2).min(MAX_PENDING_EVENTS)
            );
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorder = events.clone();
        service.set_sink(Arc::new(move |payload| {
            recorder.lock().unwrap().push(payload.clone());
        }));
        assert_eq!(events.lock().unwrap().len(), MAX_PENDING_EVENTS);
    }

    #[test]
    fn only_first_sink_registration_wins() {
        let (service, events) = delivered("first-sink");
        let second = Arc::new(Mutex::new(Vec::new()));
        let recorder = second.clone();
        service.set_sink(Arc::new(move |payload| {
            recorder.lock().unwrap().push(payload.clone());
        }));
        service.record("app_start", None);
        assert_eq!(second.lock().unwrap().len(), 0);
        assert_eq!(
            events.lock().unwrap().last().unwrap()["event"],
            json!("app_start")
        );
    }
}
