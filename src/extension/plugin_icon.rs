//! 插件只提供包内路径，前端只收到已检查过类型和大小的图片数据。
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{fs, io::Read, path::Path};

const ICON_LIMIT: u64 = 1_000_000;
const FORMATS: &[&str] = &["png", "jpg", "jpeg", "ico", "icon", "webp", "avif", "gif"];

fn default_path(directory: &Path) -> Option<String> {
    let meta = directory.join(".pudding-plugin");
    if crate::data_directory::is_link(&fs::symlink_metadata(&meta).ok()?) {
        return None;
    }
    let (_, name) = fs::read_dir(meta)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (stem, ext) = name.split_once('.')?;
            if !stem.eq_ignore_ascii_case("icon") {
                return None;
            }
            let rank = FORMATS.iter().position(|f| f.eq_ignore_ascii_case(ext))?;
            Some((rank, name))
        })
        .min()?;
    Some(format!(".pudding-plugin/{name}"))
}

fn is_avif(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    let Some(brand_box) = bytes.get(8..size).filter(|b| b.len() >= 8) else {
        return false;
    };
    brand_box
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .any(|(i, brand)| i != 1 && matches!(brand, b"avif" | b"avis"))
}

fn media_type(ext: &str, bytes: &[u8]) -> Option<&'static str> {
    match ext {
        "png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        "jpg" | "jpeg" if bytes.starts_with(&[0xff, 0xd8, 0xff]) => Some("image/jpeg"),
        "ico" | "icon"
            if bytes.len() >= 22 && bytes.starts_with(&[0, 0, 1, 0]) && bytes[4..6] != [0, 0] =>
        {
            Some("image/x-icon")
        }
        "webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => {
            Some("image/webp")
        }
        "avif" if is_avif(bytes) => Some("image/avif"),
        "gif" if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") => Some("image/gif"),
        _ => None,
    }
}

pub(super) fn load(directory: &Path, declared: Option<&str>) -> Option<String> {
    let default;
    let raw = if let Some(value) = declared {
        value.strip_prefix("./").unwrap_or(value)
    } else {
        default = default_path(directory)?;
        &default
    };
    if raw.contains('\\') || !crate::software_support::safe_relative(Path::new(raw)) {
        return None;
    }
    let ext = Path::new(raw).extension()?.to_str()?.to_ascii_lowercase();
    if !FORMATS.contains(&ext.as_str()) {
        return None;
    }
    let mut path = directory.to_path_buf();
    for part in raw.split('/') {
        if matches!(part, "" | "." | "..")
            || part.eq_ignore_ascii_case(".git")
            || part.eq_ignore_ascii_case("node_modules")
        {
            return None;
        }
        path.push(part);
        if crate::data_directory::is_link(&fs::symlink_metadata(&path).ok()?) {
            return None;
        }
    }
    let path = super::plugin_entry::bundled_file(directory, Path::new(raw)).ok()?;
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > ICON_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(ICON_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > ICON_LIMIT {
        return None;
    }
    let mime = media_type(&ext, &bytes)?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}
