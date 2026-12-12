use std::time::Duration;

use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};

use super::plugins::PluginStatus;
use crate::{
    distribution::compare_versions,
    error::{Error, Result},
};

const MAX_METADATA_BYTES: usize = 64 * 1024;

pub(crate) struct PluginVersionSource {
    id: String,
    installed_version: String,
    url: Url,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginRelease {
    id: String,
    version: String,
    release_url: String,
}

/// 只在本机清单中查指定插件，网络请求期间不占用扩展读锁。
pub(crate) fn source_for(plugins: &[PluginStatus], id: &str) -> Option<PluginVersionSource> {
    let manifest = &plugins.iter().find(|p| p.manifest.id == id)?.manifest;
    Some(PluginVersionSource {
        id: manifest.id.clone(),
        installed_version: manifest.version.clone(),
        url: public_url(manifest.version_url.as_deref()?)?,
    })
}

pub(crate) fn has_source(url: Option<&str>) -> bool {
    url.and_then(public_url).is_some()
}

pub(crate) async fn check_version(source: PluginVersionSource) -> Result<Option<PluginRelease>> {
    let client = Client::builder().timeout(Duration::from_secs(8)).build()?;
    let mut response = client
        .get(source.url)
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
        release.release_url = public_url(&release.release_url)
            .ok_or_else(|| Error::Tool("插件发布页地址无效。".into()))?
            .to_string();
    }
    Ok(newer.then_some(release))
}

fn public_url(value: &str) -> Option<Url> {
    Url::parse(value).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}
