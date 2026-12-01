use super::{Release, SERVICE, compare_versions, validate_release};
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    time::{Duration, Instant},
};

pub(super) const GITHUB_REPO: &str = "Pudding-Player/Pudding";
pub(super) const CNB_REPO: &str = "pudding-player/Pudding";

pub(super) fn package_urls(version: &str) -> Vec<String> {
    vec![
        format!(
            "https://github.com/{GITHUB_REPO}/releases/download/v{version}/Pudding-{version}-setup.exe"
        ),
        format!(
            "https://cnb.cool/{CNB_REPO}/-/releases/download/v{version}/Pudding-{version}-setup.exe"
        ),
        format!(
            "https://sleepy-doll-download.restless-nh3.com/releases/{version}/Pudding-{version}-setup.exe"
        ),
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    #[default]
    Auto,
    Github,
    Cnb,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Github,
    Cnb,
    Legacy,
}

pub(super) fn client(seconds: u64) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent(concat!("Pudding/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(seconds))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let host = attempt.url().host_str().unwrap_or_default();
            if attempt.previous().len() >= 6
                || attempt.url().scheme() != "https"
                || !(host == "github.com"
                    || host == "cnb.cool"
                    || host.ends_with(".githubusercontent.com")
                    || host.ends_with(".cnb.cool")
                    || host.ends_with(".myqcloud.com")
                    || host == "sleepy-doll-download.restless-nh3.com"
                    || host == "sleepy-doll.restless-nh3.com")
            {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()?)
}

fn manifest(source: Source, channel: &str) -> Result<Option<Release>> {
    let url = match source {
        Source::Github => format!(
            "https://raw.githubusercontent.com/{GITHUB_REPO}/main/.github/updates/{channel}.json"
        ),
        Source::Cnb => {
            format!("https://cnb.cool/{CNB_REPO}/-/git/raw/main/.github/updates/{channel}.json")
        }
        Source::Legacy => format!("{SERVICE}/api/releases/{channel}"),
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let response = client(15)?
        .get(format!("{url}?check={nonce}"))
        .header("Cache-Control", "no-cache")
        .send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    response
        .error_for_status()?
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 128 * 1024 {
        return Err(Error::Config("更新清单超过大小限制".into()));
    }
    let mut release: Release = serde_json::from_slice(&bytes)?;
    // 镜像共享同一份清单，下载地址按用户选择的平台生成，不绕回另一平台。
    release.url = match source {
        Source::Github => format!(
            "https://github.com/{GITHUB_REPO}/releases/download/v{}/Pudding-{}-setup.exe",
            release.version, release.version
        ),
        Source::Cnb => format!(
            "https://cnb.cool/{CNB_REPO}/-/releases/download/v{}/Pudding-{}-setup.exe",
            release.version, release.version
        ),
        Source::Legacy => release.url,
    };
    validate_release(&release, channel)?;
    Ok(Some(release))
}

/// 从实际安装包读取有限样本，包含建立连接的开销，比较用户此次下载的实际吞吐。
fn throughput(release: &Release) -> u64 {
    let measure = || -> Result<u64> {
        let start = Instant::now();
        let mut bytes = Vec::new();
        client(8)?
            .get(&release.url)
            .header("Range", "bytes=0-393215")
            .send()?
            .error_for_status()?
            .take(384 * 1024)
            .read_to_end(&mut bytes)?;
        Ok((bytes.len() as f64 / start.elapsed().as_secs_f64().max(0.001)) as u64)
    };
    measure().unwrap_or(0)
}

/// 清单并行读取；较旧的镜像不掩盖新版本，同版本的不同内容不混用。
pub(super) fn discover(route: Route, channel: &str) -> Result<Option<(Source, Release)>> {
    let sources: &[Source] = match route {
        Route::Auto => &[Source::Github, Source::Cnb, Source::Legacy],
        Route::Github => &[Source::Github],
        Route::Cnb => &[Source::Cnb],
    };
    let results = std::thread::scope(|scope| {
        let tasks: Vec<_> = sources
            .iter()
            .map(|source| scope.spawn(move || (*source, manifest(*source, channel))))
            .collect();
        tasks
            .into_iter()
            .filter_map(|task| task.join().ok())
            .collect::<Vec<_>>()
    });
    let mut candidates = Vec::new();
    let mut reached = false;
    for (source, result) in results {
        match result {
            Ok(release) => {
                reached = true;
                if let Some(release) = release {
                    candidates.push((source, release));
                }
            }
            Err(error) => log::debug!("更新源 {source:?} 本次不可用：{error}"),
        }
    }
    if !reached {
        return Err(Error::Config(
            "更新源暂时无法连接，请稍后重试或切换线路".into(),
        ));
    }
    let newest = candidates
        .iter()
        .map(|(_, release)| release.version.clone())
        .max_by(|left, right| compare_versions(left, right).unwrap_or(std::cmp::Ordering::Equal));
    candidates.retain(|(_, release)| Some(&release.version) == newest.as_ref());
    if newest.as_deref().is_some_and(|version| {
        compare_versions(version, env!("CARGO_PKG_VERSION")).is_ok_and(|order| !order.is_gt())
    }) {
        return Ok(candidates.into_iter().next());
    }
    if candidates.len() <= 1 {
        return Ok(candidates.into_iter().next());
    }
    let reference = candidates[0].1.sha256.clone();
    let size = candidates[0].1.size;
    if candidates
        .iter()
        .any(|(_, release)| release.sha256 != reference || release.size != size)
    {
        return Err(Error::Config(
            "更新源对同一版本的文件校验不一致，已停止自动下载".into(),
        ));
    }
    let measured = std::thread::scope(|scope| {
        let tasks: Vec<_> = candidates
            .into_iter()
            .map(|candidate| scope.spawn(move || (throughput(&candidate.1), candidate)))
            .collect();
        tasks
            .into_iter()
            .filter_map(|task| task.join().ok())
            .collect::<Vec<_>>()
    });
    Ok(measured
        .into_iter()
        .max_by_key(|(speed, _)| *speed)
        .map(|(_, candidate)| candidate))
}
