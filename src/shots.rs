//! Screenshots pasted into a task.
//!
//! The details keep only a compact reference, `![截图](open-task:shot-….png)`;
//! the pixels live as files in the plugin's private directory (`fs::plugin_dir`,
//! API 1.3). That keeps a task's text small enough for storage and for the
//! board's snapshot, needs no `fs.*` or `project.write` grant, survives reloads
//! and app restarts, and ends up owner-only on disk.

use openidea_plugin::Error;
use openidea_plugin::host;

use crate::base64;

/// Every reference in a task's details starts with this.
pub const SCHEME: &str = "open-task:";
/// One screenshot, decoded. Larger pastes are refused rather than downscaled
/// here: the page already shrinks the bitmap before it sends it.
pub const MAX_BYTES: usize = 300 * 1024;
/// How many screenshots one task may hold.
pub const MAX_PER_TASK: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageReject {
    /// Not a `data:` URL of a PNG, JPEG, WebP or GIF, or not that format inside.
    NotImage,
    /// Bigger than [`MAX_BYTES`].
    TooLarge,
}

/// `(mime, extension, magic bytes)` of what a task may hold.
const TYPES: [(&str, &str, &[u8]); 4] = [
    ("image/png", "png", b"\x89PNG\r\n\x1a\n"),
    ("image/jpeg", "jpg", b"\xff\xd8\xff"),
    ("image/gif", "gif", b"GIF8"),
    ("image/webp", "webp", b"RIFF"),
];

/// The bytes of a `data:` URL, with the extension to store them under.
pub fn decode(data_url: &str) -> Result<(&'static str, Vec<u8>), ImageReject> {
    let trimmed = data_url.trim();
    let (extension, body) = TYPES
        .iter()
        .find_map(|(mime, extension, _)| {
            trimmed.strip_prefix(&format!("data:{mime};base64,")).map(|body| (*extension, body))
        })
        .ok_or(ImageReject::NotImage)?;
    let bytes = base64::decode(body).ok_or(ImageReject::NotImage)?;
    if bytes.len() > MAX_BYTES {
        return Err(ImageReject::TooLarge);
    }
    let magic = TYPES.iter().find(|(_, stored, _)| *stored == extension).map(|(_, _, magic)| *magic);
    if !magic.is_some_and(|magic| bytes.starts_with(magic)) {
        return Err(ImageReject::NotImage);
    }
    Ok((extension, bytes))
}

/// A stored file's name: our own names only, never a path.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// The reference a task's details hold for `name`.
pub fn reference(name: &str) -> String {
    format!("{SCHEME}{name}")
}

/// The name inside a reference.
pub fn name_of(reference: &str) -> Option<&str> {
    let name = reference.strip_prefix(SCHEME)?;
    valid_name(name).then_some(name)
}

fn data_url_of(extension: &str, bytes: &[u8]) -> String {
    let mime = TYPES.iter().find(|(_, stored, _)| *stored == extension).map(|(mime, _, _)| *mime).unwrap_or("image/png");
    format!("data:{mime};base64,{}", base64::encode(bytes))
}

/// Writes a decoded image into the private directory and returns the reference
/// the details should carry plus the `data:` URL the page can show at once.
///
/// `prefix` is the task's id, or `new` while the form has not been saved yet.
pub fn save(prefix: &str, extension: &str, bytes: &[u8], now: i64) -> Result<(String, String), Error> {
    let dir = host::fs::plugin_dir()?;
    // A millisecond normally separates two pastes; the counter covers the rest.
    for attempt in 0..50u32 {
        let suffix = if attempt == 0 { String::new() } else { format!("-{attempt}") };
        let name = format!("shot-{prefix}-{now}{suffix}.{extension}");
        let path = format!("{dir}/{name}");
        if host::fs::stat(&path).is_ok() {
            continue;
        }
        host::fs::write_bytes(&path, bytes)?;
        return Ok((reference(&name), data_url_of(extension, bytes)));
    }
    Err(Error::Invalid("no free name for the screenshot".into()))
}

/// The `data:` URL of a stored reference, for the dialog's preview.
pub fn data_url(reference: &str) -> Option<String> {
    let name = name_of(reference)?;
    let extension = name.rsplit_once('.').map(|(_, extension)| extension)?;
    let path = path_of(name)?;
    let bytes = host::fs::read_bytes(&path).ok()?;
    Some(data_url_of(extension, &bytes))
}

/// The absolute file of a stored reference (what the agent may be told about).
pub fn path_of_name(name: &str) -> Option<String> {
    path_of(name)
}

fn path_of(name: &str) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    host::fs::plugin_dir().ok().map(|dir| format!("{dir}/{name}"))
}

/// Every `![…](open-task:…)` reference in `details`, in order.
pub fn refs(details: &str) -> Vec<String> {
    let marker = format!("({SCHEME}");
    let mut references = Vec::new();
    let mut rest = details;
    while let Some(at) = rest.find(&marker) {
        let start = at + marker.len();
        let tail = &rest[start..];
        if let Some(end) = tail.find(')') {
            let name = &tail[..end];
            if valid_name(name) {
                references.push(reference(name));
            }
            rest = &tail[end..];
        } else {
            break;
        }
    }
    references
}

/// The details as the agent should read them: a screenshot becomes the path of
/// the file, so the agent can open it with its own tools instead of seeing a
/// reference it cannot resolve.
pub fn for_agent(details: &str) -> String {
    let marker = format!("]({SCHEME}");
    let mut out = String::with_capacity(details.len());
    let mut rest = details;
    loop {
        let Some(image) = rest.find("![") else {
            out.push_str(rest);
            break;
        };
        let after = &rest[image..];
        let Some(close) = after.find(&marker) else {
            out.push_str(rest);
            break;
        };
        let start = close + marker.len();
        let Some(end) = after[start..].find(')') else {
            out.push_str(rest);
            break;
        };
        let name = &after[start..start + end];
        let absolute = path_of_name(name);
        out.push_str(&rest[..image]);
        match absolute {
            Some(path) => out.push_str(&format!("[screenshot: {path}]")),
            None => out.push_str("[screenshot]"),
        }
        rest = &after[start + end + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest valid PNG header plus filler: enough for the magic check.
    fn png_data_url() -> String {
        let bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        format!("data:image/png;base64,{}", base64::encode(bytes))
    }

    #[test]
    fn a_reference_is_recognised_and_nothing_else_is() {
        assert_eq!(name_of("open-task:shot-1-60.png"), Some("shot-1-60.png"));
        assert_eq!(name_of("open-task:../secret"), None, "paths never travel");
        assert_eq!(name_of("https://example.com/x.png"), None);
        assert!(valid_name("shot-1-60.png"));
        assert!(!valid_name("shot/1.png"));
        assert!(!valid_name(".hidden"));

        let details = "见 ![截图](open-task:shot-1.png) 和 ![另一张](open-task:shot-2.webp)，还有 ![外链](https://x/y.png)";
        assert_eq!(refs(details), ["open-task:shot-1.png", "open-task:shot-2.webp"]);
        assert!(refs("没有图片").is_empty());
    }

    #[test]
    fn the_agent_text_points_at_the_files() {
        let details = "复现步骤\n\n![截图](open-task:shot-1.png)\n\n然后…";
        let text = for_agent(details);
        assert!(text.contains("[screenshot: "), "{text}");
        assert!(text.contains("shot-1.png"), "{text}");
        assert!(!text.contains("open-task:"), "{text}");
        // A reference whose file cannot be resolved still leaves readable text.
        assert_eq!(for_agent("![截图](open-task:../x.png)"), "[screenshot]");
        assert_eq!(for_agent("no images"), "no images");
    }

    #[test]
    fn only_real_images_are_accepted() {
        let (extension, bytes) = decode(&png_data_url()).unwrap();
        assert_eq!(extension, "png");
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");

        assert_eq!(decode("data:text/plain;base64,aGk="), Err(ImageReject::NotImage));
        assert_eq!(decode("data:image/png;base64,bm90IGFuIGltYWg="), Err(ImageReject::NotImage), "png magic missing");
        assert_eq!(decode("data:image/webp;base64,AAAA"), Err(ImageReject::NotImage), "webp magic missing");
        assert_eq!(decode("https://example.com/x.png"), Err(ImageReject::NotImage));

        let huge = format!("data:image/png;base64,{}", base64::encode(&{
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.resize(MAX_BYTES + 1, 0);
            bytes
        }));
        assert_eq!(decode(&huge), Err(ImageReject::TooLarge));
    }
}
