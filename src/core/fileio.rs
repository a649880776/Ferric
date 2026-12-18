//! File I/O primitives for 铁墨: robust decoding/encoding, atomic writes and
//! safe data URLs for Markdown images.

use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

pub const MAX_LOCAL_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_PLACEHOLDER_URL_CHARS: usize = 88;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Eol {
    Lf,
    Crlf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub bom: bool,
    pub eol: Eol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedDocument {
    pub text: String,
    pub disk_hash: u64,
    pub bom: bool,
    pub eol: Eol,
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDocument {
    pub disk_hash: u64,
    pub bom: bool,
    pub eol: Eol,
}

/// FNV-1a 64-bit hash, used only to detect whether the disk version changed.
/// This is not a cryptographic integrity mechanism.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn read_disk_hash(path: &Path) -> io::Result<u64> {
    let bytes = fs::read(path)?;
    Ok(hash_bytes(&bytes))
}

fn normalise_newlines(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

fn detect_eol(text: &str) -> Eol {
    let crlf = text.matches("\r\n").count();
    let lone_lf = text.matches('\n').count().saturating_sub(crlf);
    let lone_cr = text.matches('\r').count().saturating_sub(crlf);
    if crlf > lone_lf + lone_cr {
        Eol::Crlf
    } else {
        Eol::Lf
    }
}

/// Decode Markdown bytes as UTF-8, preserving BOM state and normalising line
/// endings to LF for the editor buffer.
pub fn decode_markdown(raw: &[u8]) -> Result<DecodedText, String> {
    let (bom, body) = match raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let decoded = std::str::from_utf8(body).map_err(|_| {
        "这个文件不是有效的 UTF-8 文本，铁墨不会打开它，也不会覆盖它。".to_owned()
    })?;
    let eol = detect_eol(decoded);
    Ok(DecodedText {
        text: normalise_newlines(decoded),
        bom,
        eol,
    })
}

/// Encode an editor buffer back into the file's original BOM/EOL style.
pub fn encode_markdown(text: &str, bom: bool, eol: Eol) -> Vec<u8> {
    let normalised = normalise_newlines(text);
    let body = match eol {
        Eol::Lf => normalised,
        Eol::Crlf => normalised.replace('\n', "\r\n"),
    };
    let mut out = Vec::with_capacity(body.len() + if bom { 3 } else { 0 });
    if bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(body.as_bytes());
    out
}

pub fn read_document(path: &Path) -> Result<LoadedDocument, String> {
    let bytes = fs::read(path).map_err(|err| format!("无法读取文件：{err}"))?;
    let decoded = decode_markdown(&bytes)?;
    let read_only = fs::metadata(path)
        .map_err(|err| format!("无法读取文件属性：{err}"))?
        .permissions()
        .readonly();
    Ok(LoadedDocument {
        text: decoded.text,
        disk_hash: hash_bytes(&bytes),
        bom: decoded.bom,
        eol: decoded.eol,
        read_only,
    })
}

fn temp_candidate(parent: &Path) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".tiemo-save-{}-{}.tmp",
        std::process::id(),
        n
    ))
}

fn sync_parent_best_effort(parent: &Path) {
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
}

fn atomic_write_inner(
    path: &Path,
    bytes: &[u8],
    preserve_existing_permissions: bool,
    private_mode: Option<u32>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let existing_permissions = if preserve_existing_permissions {
        fs::metadata(path).ok().map(|m| m.permissions())
    } else {
        None
    };

    let mode = private_mode.unwrap_or(0o644);
    let mut last_error = None;
    let mut file = None;
    let mut temp_path = None;
    for _ in 0..32 {
        let candidate = temp_candidate(parent);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&candidate)
        {
            Ok(opened) => {
                temp_path = Some(candidate);
                file = Some(opened);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                last_error = Some(err);
            }
            Err(err) => {
                return Err(format!("无法创建临时文件：{err}"));
            }
        }
    }
    let (temp_path, mut file) = match (temp_path, file) {
        (Some(p), Some(f)) => (p, f),
        _ => {
            return Err(format!(
                "无法创建临时文件：{}",
                last_error
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "重试次数已用尽".to_owned())
            ));
        }
    };

    let cleanup = |temp: &Path| {
        let _ = fs::remove_file(temp);
    };

    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        cleanup(&temp_path);
        return Err(format!("写入文件失败：{err}"));
    }
    drop(file);

    if let Some(perms) = existing_permissions {
        if let Err(err) = fs::set_permissions(&temp_path, perms) {
            cleanup(&temp_path);
            return Err(format!("无法保留文件权限：{err}"));
        }
    }

    if let Err(err) = fs::rename(&temp_path, path) {
        cleanup(&temp_path);
        return Err(format!("替换目标文件失败：{err}"));
    }

    sync_parent_best_effort(parent);
    Ok(())
}

/// Atomically replace `path` with `bytes`, preserving permissions of an
/// existing target. A failed write never leaves a partial target.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_write_inner(path, bytes, true, None)
}

/// Atomically write a 0600 file (settings, drafts). Parent directories are
/// created if absent; callers should keep the directory private.
pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("无法创建目录：{err}"))?;
    }
    atomic_write_inner(path, bytes, false, Some(0o600))
}

pub fn save_document(
    path: &Path,
    text: &str,
    bom: bool,
    eol: Eol,
) -> Result<SavedDocument, String> {
    let bytes = encode_markdown(text, bom, eol);
    atomic_write(path, &bytes)?;
    Ok(SavedDocument {
        disk_hash: hash_bytes(&bytes),
        bom,
        eol,
    })
}

pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|err| format!("无法创建应用数据目录：{err}"))?;
    let mut perms = fs::metadata(dir)
        .map_err(|err| format!("无法读取应用数据目录属性：{err}"))?
        .permissions();
    if perms.mode() & 0o077 != 0 {
        perms.set_mode(0o700);
        let _ = fs::set_permissions(dir, perms);
    }
    Ok(())
}

fn extension_mime(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        "tif" | "tiff" => Some("image/tiff"),
        _ => None,
    }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn truncate_for_placeholder(input: &str) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in input.chars() {
        if count >= MAX_PLACEHOLDER_URL_CHARS {
            out.push('…');
            break;
        }
        out.push(ch);
        count += 1;
    }
    if input.chars().count() <= MAX_PLACEHOLDER_URL_CHARS {
        // Ensure the full string is represented when it is short enough.
        return input.to_owned();
    }
    out
}

fn placeholder_data_url(message: &str) -> String {
    let label = xml_escape(&truncate_for_placeholder(message));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="44" viewBox="0 0 560 44"><rect width="560" height="44" rx="7" fill="#eef0f3"/><text x="14" y="27" font-family="-apple-system,BlinkMacSystemFont,Helvetica,Arial,sans-serif" font-size="12.5" fill="#59636e">{label}</text></svg>"##
    );
    let mut encoded = String::from("data:image/svg+xml;base64,");
    encoded.push_str(&BASE64.encode(svg.as_bytes()));
    encoded
}

fn scheme_of(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    for (idx, &b) in bytes.iter().enumerate().skip(1) {
        if b == b':' {
            return Some(&value[..idx]);
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.') {
            return None;
        }
    }
    None
}

fn is_remote_http(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_remote_images_disabled_placeholder(url: &str) -> String {
    placeholder_data_url(&format!("远程图片未加载（已在设置中关闭）：{url}"))
}

fn local_image_data_url(base_dir: &Path, src: &str) -> String {
    let raw_path = src.split(['#', '?']).next().unwrap_or(src);
    let decoded = match percent_decode_str(raw_path).decode_utf8() {
        Ok(v) => v,
        Err(_) => return placeholder_data_url(&format!("图片路径无效：{src}")),
    };
    if decoded.is_empty() || decoded.starts_with('/') || decoded.starts_with('\\') {
        return placeholder_data_url(&format!("无法加载本地图片：{src}"));
    }
    let joined = base_dir.join(decoded.as_ref());
    let metadata = match fs::metadata(&joined) {
        Ok(m) => m,
        Err(_) => return placeholder_data_url(&format!("图片未找到：{src}")),
    };
    if !metadata.is_file() {
        return placeholder_data_url(&format!("图片未找到：{src}"));
    }
    if metadata.len() > MAX_LOCAL_IMAGE_BYTES {
        return placeholder_data_url(&format!("图片过大，未加载：{src}"));
    }
    let mime = match extension_mime(&joined) {
        Some(m) => m,
        None => return placeholder_data_url(&format!("不支持的图片格式：{src}")),
    };
    match fs::read(&joined) {
        Ok(bytes) => format!("data:{mime};base64,{}", BASE64.encode(bytes)),
        Err(_) => placeholder_data_url(&format!("图片无法读取：{src}")),
    }
}

/// Decide the final `src` for an `<img>` in sanitised output. Remote images
/// may be disabled; local relative images are embedded as data URLs so the
/// preview never needs filesystem access.
fn filter_image_src<'u>(value: &'u str, base_dir: Option<&Path>, remote_images: bool) -> Cow<'u, str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Cow::Owned(placeholder_data_url("图片地址为空"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:image/") {
        return Cow::Borrowed(value);
    }
    if is_remote_http(trimmed) {
        if remote_images {
            return Cow::Borrowed(value);
        }
        return Cow::Owned(is_remote_images_disabled_placeholder(trimmed));
    }
    if trimmed.starts_with("//") {
        if remote_images {
            return Cow::Owned(format!("https:{trimmed}"));
        }
        return Cow::Owned(is_remote_images_disabled_placeholder(trimmed));
    }
    if scheme_of(trimmed).is_some() {
        return Cow::Owned(placeholder_data_url(&format!(
            "不支持此图片地址：{trimmed}"
        )));
    }
    match base_dir {
        Some(dir) => Cow::Owned(local_image_data_url(dir, trimmed)),
        None => Cow::Owned(placeholder_data_url("文档尚未保存，无法解析相对图片路径")),
    }
}

fn is_safe_link_href(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('#') {
        return true;
    }
    if trimmed.starts_with("//") {
        return true;
    }
    match scheme_of(trimmed) {
        Some(scheme) => matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto"
        ),
        None => true,
    }
}

fn filter_attribute<'u>(
    element: &str,
    attribute: &str,
    value: &'u str,
    base_dir: Option<&Path>,
    remote_images: bool,
) -> Option<Cow<'u, str>> {
    match (element, attribute) {
        ("img", "src") => Some(filter_image_src(value, base_dir, remote_images)),
        ("a", "href") => {
            if is_safe_link_href(value) {
                Some(Cow::Borrowed(value))
            } else {
                None
            }
        }
        // Task lists are display-only. Force every surviving input to be a
        // checkbox; raw HTML cannot introduce file pickers or submit buttons.
        ("input", "type") => Some(Cow::Borrowed("checkbox")),
        _ => Some(Cow::Borrowed(value)),
    }
}

fn is_supported_code_class(class: &str) -> bool {
    // Markdown fences usually produce one of these. Unknown languages keep
    // their text (highlight.js will skip them) and lose only the class.
    const PREFIX: &str = "language-";
    let Some(lang) = class.strip_prefix(PREFIX) else {
        return false;
    };
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "rust" | "rs" | "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx"
            | "python" | "py" | "json" | "yaml" | "yml" | "toml" | "bash" | "sh"
            | "shell" | "zsh" | "html" | "xml" | "css" | "scss" | "markdown" | "md"
            | "go" | "golang" | "java" | "c" | "h" | "cpp" | "c++" | "cc" | "cxx"
            | "csharp" | "cs" | "sql" | "swift" | "kotlin" | "kt" | "ruby" | "rb"
            | "php" | "lua" | "diff" | "dockerfile" | "docker" | "makefile" | "make"
            | "ini" | "http" | "objectivec" | "objc" | "mermaid"
    )
}

fn clean_code_classes(class_value: &str) -> Option<String> {
    let kept: Vec<&str> = class_value
        .split_whitespace()
        .filter(|c| is_supported_code_class(c))
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" "))
    }
}

fn prepare_sanitizer(base_dir: Option<PathBuf>, remote_images: bool) -> ammonia::Builder<'static> {
    use std::collections::HashSet;

    let mut builder = ammonia::Builder::default();
    builder.add_tags(&["input"]);
    builder.add_tag_attributes("input", &["type", "checked", "disabled"]);
    // Keep the stable, unique heading IDs generated by comrak so in-document
    // `#anchor` links work. Raw HTML may also carry an id; ids are inert.
    for tag in ["h1", "h2", "h3", "h4", "h5", "h6"] {
        builder.add_tag_attributes(tag, &["id"]);
    }
    // Preserve only known language classes on code blocks. ammonia's
    // `allowed_classes` is itself the allowlist for the class attribute.
    builder.add_allowed_classes(
        "code",
        &[
            "language-rust",
            "language-rs",
            "language-javascript",
            "language-js",
            "language-jsx",
            "language-typescript",
            "language-ts",
            "language-tsx",
            "language-python",
            "language-py",
            "language-json",
            "language-yaml",
            "language-yml",
            "language-toml",
            "language-bash",
            "language-sh",
            "language-shell",
            "language-zsh",
            "language-html",
            "language-xml",
            "language-css",
            "language-scss",
            "language-markdown",
            "language-md",
            "language-go",
            "language-golang",
            "language-java",
            "language-c",
            "language-h",
            "language-cpp",
            "language-c++",
            "language-cc",
            "language-cxx",
            "language-csharp",
            "language-cs",
            "language-sql",
            "language-swift",
            "language-kotlin",
            "language-kt",
            "language-ruby",
            "language-rb",
            "language-php",
            "language-lua",
            "language-diff",
            "language-dockerfile",
            "language-docker",
            "language-makefile",
            "language-make",
            "language-ini",
            "language-http",
            "language-objectivec",
            "language-objc",
            "language-mermaid",
        ],
    );
    builder.url_schemes(HashSet::from(["http", "https", "mailto", "data"]));
    builder.attribute_filter(move |element, attribute, value| {
        if (element == "code") && attribute == "class" {
            return clean_code_classes(value).map(Cow::Owned);
        }
        if attribute == "class" {
            // Raw HTML classes are not needed for Markdown rendering and
            // could collide with preview/app CSS. Drop them.
            return None;
        }
        filter_attribute(element, attribute, value, base_dir.as_deref(), remote_images)
    });
    builder.link_rel(Some("noopener noreferrer"));
    builder
}

/// Render Markdown (CommonMark + GFM tables/task lists/strikethrough/autolinks)
/// and sanitise the result for insertion into the preview.
pub fn render_markdown(markdown: &str, base_dir: Option<&Path>, remote_images: bool) -> String {
    let mut options = comrak::Options::default();
    options.extension.table = true;
    options.extension.tasklist = true;
    options.extension.strikethrough = true;
    options.extension.autolink = true;
    // Stable, unique ids for headings (empty prefix). `header_id_prefix_in_href`
    // is intentionally left off: comrak emits anchors that already match.
    options.extension.header_id_prefix = Some(String::new());
    // Allow raw HTML through the parser; the sanitizer below is the boundary.
    options.render.r#unsafe = true;
    let html = comrak::markdown_to_html(markdown, &options);
    let builder = prepare_sanitizer(base_dir.map(Path::to_path_buf), remote_images);
    builder.clean(&html).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn decode_data_url(url: &str) -> String {
        let encoded = url.split_once(',').map(|(_, b)| b).unwrap_or(url);
        String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap()
    }

    fn first_img_src(html: &str) -> String {
        let start = html.find("src=\"").expect("img src") + 5;
        let end = html[start..].find('"').expect("closing quote") + start;
        html[start..end].to_owned()
    }

    fn unique_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tiemo-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decode_and_encode_roundtrip_lf_crlf_bom() {
        let lf = b"one\ntwo\n";
        let decoded = decode_markdown(lf).unwrap();
        assert_eq!(decoded.text, "one\ntwo\n");
        assert_eq!(decoded.eol, Eol::Lf);
        assert!(!decoded.bom);
        assert_eq!(encode_markdown(&decoded.text, decoded.bom, decoded.eol), lf);

        let crlf = b"one\r\ntwo\r\n";
        let decoded = decode_markdown(crlf).unwrap();
        assert_eq!(decoded.text, "one\ntwo\n");
        assert_eq!(decoded.eol, Eol::Crlf);
        assert_eq!(
            encode_markdown(&decoded.text, decoded.bom, decoded.eol),
            crlf
        );

        let bom = b"\xEF\xBB\xBFhello\n";
        let decoded = decode_markdown(bom).unwrap();
        assert!(decoded.bom);
        assert_eq!(decoded.text, "hello\n");
        assert_eq!(
            encode_markdown(&decoded.text, decoded.bom, decoded.eol),
            bom
        );
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let err = decode_markdown(&[0xFF, 0xFE, 0x00]).unwrap_err();
        assert!(err.contains("UTF-8"));
    }

    #[test]
    fn atomic_save_preserves_permissions_and_bytes() {
        let dir = unique_dir("save");
        let path = dir.join("note.md");
        fs::write(&path, b"old").unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o640);
        fs::set_permissions(&path, perms).unwrap();

        let saved = save_document(&path, "new\nline\n", false, Eol::Crlf).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new\r\nline\r\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(saved.disk_hash, hash_bytes(b"new\r\nline\r\n"));
        // No temp files left behind.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn atomic_write_failure_keeps_original() {
        let dir = unique_dir("failure");
        let path = dir.join("note.md");
        fs::write(&path, b"old").unwrap();
        // A directory at the target makes rename fail; original target stays.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(save_document(&path, "new", false, Eol::Lf).is_err());
        assert!(path.is_dir());
        // No temp files left behind after the failed rename.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn markdown_renders_core_gfm() {
        let html = render_markdown(
            "# Hello\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n- [ ] todo\n\n~~old~~\n",
            None,
            true,
        );
        assert!(html.contains("id=\"hello\""));
        assert!(html.contains(">Hello"));
        assert!(html.contains("<table>"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("checked"));
        assert!(html.contains("<del>old</del>"));
    }

    #[test]
    fn raw_html_is_sanitised() {
        let md = r#"<script>alert(1)</script>
<div class="evil" onclick="alert(2)"><b>bold</b><a href="javascript:alert(3)">bad</a></div>
<iframe src="https://example.com"></iframe>
<img src="x.png" onerror="alert(4)">
"#;
        let html = render_markdown(md, None, true);
        let lower = html.to_ascii_lowercase();
        assert!(!lower.contains("<script"));
        assert!(!lower.contains("onclick"));
        assert!(!lower.contains("onerror"));
        assert!(!lower.contains("javascript:"));
        assert!(!lower.contains("<iframe"));
        assert!(!lower.contains("class=\"evil\""));
        assert!(html.contains("<b>bold</b>"));
        // Local images in an unsaved document are replaced with a placeholder.
        assert!(lower.contains("data:image/svg+xml;base64,"));
    }

    #[test]
    fn unsafe_links_are_removed_but_http_and_anchor_survive() {
        let md = "[ok](https://example.com) [mail](mailto:a@b.example) [bad](data:text/html,hi) [x](javascript:alert(1)) [here](#sec)";
        let html = render_markdown(md, None, true);
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("href=\"mailto:a@b.example\""));
        assert!(html.contains("href=\"#sec\""));
        assert!(!html.contains("data:text/html"));
        assert!(!html.contains("javascript:"));
    }

    #[test]
    fn remote_image_toggle_works() {
        let md = "![alt](https://example.com/pic.png)";
        let allowed = render_markdown(md, None, true);
        assert!(allowed.contains("src=\"https://example.com/pic.png\""));
        let blocked = render_markdown(md, None, false);
        assert!(!blocked.contains("https://example.com/pic.png\""));
        let src = first_img_src(&blocked);
        assert!(src.starts_with("data:image/svg+xml;base64,"));
        let svg = decode_data_url(&src);
        assert!(svg.contains("远程图片未加载"));
        assert!(svg.contains("https://example.com/pic.png"));
    }

    #[test]
    fn local_image_is_embedded_and_missing_gets_placeholder() {
        let dir = unique_dir("images");
        // Not a real PNG, but MIME detection is extension based and preview
        // will fail gracefully on a corrupt image; only the URL matters here.
        fs::write(dir.join("pic.png"), b"not-a-real-png").unwrap();
        let html = render_markdown("![x](pic.png)", Some(&dir), true);
        assert!(html.contains("src=\"data:image/png;base64,"));
        let missing = render_markdown("![x](missing.png)", Some(&dir), true);
        let src = first_img_src(&missing);
        assert!(src.starts_with("data:image/svg+xml;base64,"));
        let svg = decode_data_url(&src);
        assert!(svg.contains("图片未找到"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn headings_get_stable_unique_ids_for_anchors() {
        let html = render_markdown(
            "# 标题 One\n\n[跳到标题](#标题-one)\n\n## 标题 One\n",
            None,
            true,
        );
        assert!(html.contains("id=\"标题-one\""), "{html}");
        assert!(html.contains("id=\"标题-one-1\""), "{html}");
        assert!(html.contains("href=\"#标题-one\""), "{html}");
        assert!(!html.contains("<script"), "{html}");
    }

    #[test]
    fn code_fences_keep_known_language_classes_only() {
        let html = render_markdown(
            "```rust\nfn main() {}\n```\n\n```mermaid\ngraph TD; A-->B;\n```\n",
            None,
            true,
        );
        assert!(html.contains("class=\"language-rust\""));
        assert!(html.contains("class=\"language-mermaid\""));
        // Raw HTML class attributes are not preserved.
        let raw = render_markdown("<div class=\"toolbar\">x</div>", None, true);
        assert!(!raw.contains("toolbar"));
    }
}
