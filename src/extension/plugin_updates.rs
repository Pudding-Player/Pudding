use std::{collections::HashSet, time::Duration};

use futures_util::{StreamExt, stream};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, timeout_at};

use super::plugins::PluginStatus;
use crate::{
    distribution::compare_versions,
    error::{Error, Result},
};

const MAX_METADATA_BYTES: usize = 64 * 1024;

pub(crate) struct PluginVersionSource {
    id: String,
    name: String,
    installed_version: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginRelease {
    id: String,
    version: String,
    release_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginVersionResult {
    id: String,
    name: String,
    installed_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    available_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub(crate) fn sources(plugins: &[PluginStatus]) -> Vec<PluginVersionSource> {
    let mut seen = HashSet::new();
    plugins
        .iter()
        .filter_map(|plugin| {
            let manifest = &plugin.manifest;
            if !seen.insert(&manifest.id) {
                return None;
            }
            Some(PluginVersionSource {
                id: manifest.id.clone(),
                name: manifest.name.clone(),
                installed_version: manifest.version.clone(),
                url: manifest.version_url.clone()?,
            })
        })
        .collect()
}

pub(crate) async fn check_versions(
    sources: Vec<PluginVersionSource>,
) -> Result<Vec<PluginVersionResult>> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let client = Client::builder().timeout(Duration::from_secs(8)).build()?;
    let deadline = Instant::now() + Duration::from_secs(100);
    Ok(stream::iter(sources)
        .map(|source| {
            let client = &client;
            async move {
                let outcome = timeout_at(deadline, check_release(client, &source))
                    .await
                    .unwrap_or_else(|_| Err(Error::Timeout("插件版本检查超时。".into())));
                let mut result = PluginVersionResult {
                    id: source.id,
                    name: source.name,
                    installed_version: source.installed_version,
                    available_version: None,
                    release_url: None,
                    error: None,
                };
                match outcome {
                    Ok(Some(release)) => {
                        result.available_version = Some(release.version);
                        result.release_url = Some(release.release_url);
                    }
                    Ok(None) => {}
                    Err(error) => result.error = Some(error.user_message()),
                }
                result
            }
        })
        .buffered(4)
        .collect()
        .await)
}

async fn check_release(
    client: &Client,
    source: &PluginVersionSource,
) -> Result<Option<PluginRelease>> {
    let url = public_url(&source.url, "插件版本源地址无效。")?;
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(Error::Tool(format!(
            "插件版本源返回 HTTP {}。",
            response.status().as_u16()
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_METADATA_BYTES - bytes.len() {
            return Err(Error::Tool("插件版本信息超过 64 KB。".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut release: PluginRelease = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Tool("插件版本信息缺少 id、version 或 releaseUrl。".into()))?;
    if release.id != source.id {
        return Err(Error::Tool(
            "版本源返回的插件 ID 与已安装插件不一致。".into(),
        ));
    }
    let newer = compare_versions(&release.version, &source.installed_version)?.is_gt();
    if newer {
        release.release_url = public_url(&release.release_url, "插件发布页地址无效。")?.to_string();
    }
    Ok(newer.then_some(release))
}

fn public_url(value: &str, error: &str) -> Result<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| Error::Config(error.into()))
}
