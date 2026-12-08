//! Visual memory: pictures an agent saves on purpose, such as a level sketch,
//! a UI mockup or a game screenshot, so that a later session looks at the same
//! picture instead of re-imagining it from a text summary.
//!
//! A visual is a memory of kind `visual` under a name such as `arena-layout`,
//! with one row per saved version in `csm_visuals`. Saving under a name that
//! exists adds a version and makes it the current one; earlier versions stay
//! until the visual is deleted, and briefings list only the current one. The
//! picture is copied into a folder beside the database when it is saved, so
//! the memory does not change when the original file does. Exact numbers go
//! in the notes: a model reads positions, counts and small text off a picture
//! only roughly.
//!
//! Nothing here captures a screen. A picture is stored only when
//! `csm_save_visual` or `csm visual save` is given its file.

use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use rusqlite::{params, Params, Row};
use serde::Serialize;

use crate::redact::redact;
use crate::store::{content_hash, normalize_tags, Store};
use crate::text::{one_line, truncate};
use crate::time::{iso, now_ms};
use crate::{Error, Result};

/// The memory kind of a visual.
pub const VISUAL: &str = "visual";
/// The long side of a stored picture. Claude scales a longer one down to
/// this before it looks, so more pixels would only cost bytes.
pub const MAX_EDGE: u32 = 1568;
/// A stored picture is at most this big; a bigger one is scaled down further,
/// or an opaque PNG stored as JPEG. Every picture returned costs context.
pub const MAX_STORED_BYTES: usize = 1_000_000;
/// The largest file read at all.
pub const MAX_SOURCE_BYTES: u64 = 50_000_000;
/// The most pixels decoded: a picture of 10,000 by 10,000.
const MAX_SOURCE_PIXELS: u64 = 100_000_000;
/// Scaling down to fit [`MAX_STORED_BYTES`] stops here.
const MIN_EDGE: u32 = 512;
const JPEG_QUALITY: u8 = 85;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_CAPTION_BYTES: usize = 300;
pub const MAX_NOTES_BYTES: usize = 4_000;
/// Visuals one checkpoint can attach.
pub const MAX_ATTACHED: usize = 3;
/// Visuals named in a briefing; `csm_visual` lists them all.
pub const MAX_SHOWN: usize = 5;
/// Pictures `csm_brief` returns as images, most important first.
pub const MAX_BRIEF_IMAGES: usize = 2;
/// A visual less important than this is listed in a briefing but its picture
/// is not returned by `csm_brief`.
pub const MIN_BRIEF_IMPORTANCE: i64 = 3;
/// Earlier versions named one by one in a description.
const MAX_VERSIONS_SHOWN: usize = 10;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The kinds of picture csm stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    fn sniff(bytes: &[u8]) -> Option<Format> {
        if bytes.starts_with(PNG_SIGNATURE) {
            Some(Format::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Format::Jpeg)
        } else {
            None
        }
    }

    fn from_mime(mime: &str) -> Option<Format> {
        match mime {
            "image/png" => Some(Format::Png),
            "image/jpeg" => Some(Format::Jpeg),
            _ => None,
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }

    fn image_format(self) -> ImageFormat {
        match self {
            Format::Png => ImageFormat::Png,
            Format::Jpeg => ImageFormat::Jpeg,
        }
    }
}

/// A picture ready to store: PNG or JPEG, upright, at most [`MAX_EDGE`]
/// pixels on its long side and [`MAX_STORED_BYTES`] in size, and without the
/// metadata cameras and editors leave in a file (Exif with any GPS position,
/// XMP, text comments).
#[derive(Debug, Clone)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub format: Format,
    pub width: u32,
    pub height: u32,
    /// The picture it was made from, upright, before any scaling.
    pub source_width: u32,
    pub source_height: u32,
}

impl Picture {
    /// Reads the file at `path` and makes it fit to store.
    pub fn from_file(path: &Path) -> Result<Picture> {
        let shown = path.display();
        let unreadable = |e: io::Error| Error::Invalid(format!("cannot read {shown}: {e}"));
        let meta = fs::metadata(path).map_err(unreadable)?;
        if !meta.is_file() {
            return Err(Error::Invalid(format!("{shown} is not a file")));
        }
        if meta.len() > MAX_SOURCE_BYTES {
            return Err(Error::Invalid(format!(
                "{shown} is {}; csm reads pictures of up to {}",
                size(meta.len()),
                size(MAX_SOURCE_BYTES)
            )));
        }
        let bytes = fs::read(path).map_err(unreadable)?;
        Picture::from_bytes(bytes, &shown.to_string())
    }

    /// `bytes` made fit to store. A picture that already fits keeps its bytes
    /// apart from metadata; any other is decoded, turned upright, scaled and
    /// encoded afresh. `what` names it in errors.
    pub fn from_bytes(bytes: Vec<u8>, what: &str) -> Result<Picture> {
        let format = Format::sniff(&bytes).ok_or_else(|| {
            Error::Invalid(format!("{what} is not a PNG or JPEG file; csm stores pictures in those two formats"))
        })?;
        let unreadable =
            |e: image::ImageError| Error::Invalid(format!("{what} could not be read as a {}: {e}", format.name()));
        let reader = || ImageReader::with_format(Cursor::new(bytes.as_slice()), format.image_format());
        let (width, height) = reader().into_dimensions().map_err(unreadable)?;
        if u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
            return Err(Error::Invalid(format!(
                "{what} is {width}x{height} pixels; csm reads pictures of up to 100 megapixels"
            )));
        }
        // Decoded in full even when the bytes are kept: a file that does not
        // decode is refused now, not found broken by a later session.
        let mut decoder = reader().into_decoder().map_err(unreadable)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let mut image = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
        let fits = width.max(height) <= MAX_EDGE && bytes.len() <= MAX_STORED_BYTES;
        if fits && orientation == Orientation::NoTransforms {
            if let Some(bytes) = strip_metadata(&bytes, format) {
                return Ok(Picture { bytes, format, width, height, source_width: width, source_height: height });
            }
        }
        image.apply_orientation(orientation);
        fit(&image, format, what)
    }
}

/// `image` encoded to store: scaled to [`MAX_EDGE`] on its long side, then
/// smaller until it fits in [`MAX_STORED_BYTES`]. A PNG stays a PNG unless it
/// is opaque and only fits as a JPEG.
fn fit(image: &DynamicImage, source: Format, what: &str) -> Result<Picture> {
    fit_in(image, source, what, MAX_STORED_BYTES)
}

fn fit_in(image: &DynamicImage, source: Format, what: &str, max_bytes: usize) -> Result<Picture> {
    let (source_width, source_height) = (image.width(), image.height());
    let long = source_width.max(source_height);
    let mut edge = long.min(MAX_EDGE);
    loop {
        let scaled;
        let shown = if long > edge {
            scaled = image.resize(edge, edge, FilterType::Lanczos3);
            &scaled
        } else {
            image
        };
        let formats: &[Format] = match source {
            Format::Jpeg => &[Format::Jpeg],
            Format::Png if is_opaque(shown) => &[Format::Png, Format::Jpeg],
            Format::Png => &[Format::Png],
        };
        for &format in formats {
            let bytes = encode(shown, format)
                .map_err(|e| Error::Invalid(format!("{what} could not be stored as a {}: {e}", format.name())))?;
            if bytes.len() <= max_bytes {
                let (width, height) = (shown.width(), shown.height());
                return Ok(Picture { bytes, format, width, height, source_width, source_height });
            }
        }
        if edge <= MIN_EDGE {
            return Err(Error::Invalid(format!(
                "{what} does not fit in {} even at {edge} pixels across",
                size(max_bytes as u64)
            )));
        }
        edge = (edge * 3 / 4).max(MIN_EDGE);
    }
}

fn encode(image: &DynamicImage, format: Format) -> image::ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    match format {
        Format::Png => {
            // Eight bits a channel is plenty to look at, and half the size.
            let eight = match image.color() {
                ColorType::L8 | ColorType::La8 | ColorType::Rgb8 | ColorType::Rgba8 => None,
                ColorType::L16 => Some(DynamicImage::ImageLuma8(image.to_luma8())),
                ColorType::La16 => Some(DynamicImage::ImageLumaA8(image.to_luma_alpha8())),
                color if color.has_alpha() => Some(DynamicImage::ImageRgba8(image.to_rgba8())),
                _ => Some(DynamicImage::ImageRgb8(image.to_rgb8())),
            };
            let encoder = PngEncoder::new_with_quality(&mut out, CompressionType::Best, PngFilter::Adaptive);
            eight.as_ref().unwrap_or(image).write_with_encoder(encoder)?;
        }
        Format::Jpeg => {
            let encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            DynamicImage::ImageRgb8(image.to_rgb8()).write_with_encoder(encoder)?;
        }
    }
    Ok(out)
}

/// Whether every pixel is fully opaque, so leaving out the alpha channel
/// changes nothing.
fn is_opaque(image: &DynamicImage) -> bool {
    match image {
        DynamicImage::ImageLumaA8(b) => b.pixels().all(|p| p[1] == u8::MAX),
        DynamicImage::ImageRgba8(b) => b.pixels().all(|p| p[3] == u8::MAX),
        DynamicImage::ImageLumaA16(b) => b.pixels().all(|p| p[1] == u16::MAX),
        DynamicImage::ImageRgba16(b) => b.pixels().all(|p| p[3] == u16::MAX),
        DynamicImage::ImageRgba32F(b) => b.pixels().all(|p| p[3] >= 1.0),
        _ => !image.color().has_alpha(),
    }
}

/// The file without what cameras and editors put in it that says nothing
/// about the pixels: Exif (with any GPS position), XMP, text and comments,
/// timestamps. `None` when its layout is not as expected; the picture is then
/// encoded afresh, which leaves all of that out as well.
fn strip_metadata(bytes: &[u8], format: Format) -> Option<Vec<u8>> {
    match format {
        Format::Png => strip_png(bytes),
        Format::Jpeg => strip_jpeg(bytes),
    }
}

fn strip_png(bytes: &[u8]) -> Option<Vec<u8>> {
    const DROPPED: [&[u8]; 5] = [b"tEXt", b"zTXt", b"iTXt", b"eXIf", b"tIME"];
    let mut out = bytes.get(..PNG_SIGNATURE.len())?.to_vec();
    let mut at = out.len();
    loop {
        let length = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        // Length, type and CRC around the data.
        let end = at.checked_add(length)?.checked_add(12)?;
        let chunk = bytes.get(at..end)?;
        let kind = &chunk[4..8];
        if !DROPPED.contains(&kind) {
            out.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        at = end;
    }
}

fn strip_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    const APP1: u8 = 0xE1; // Exif and XMP
    const APP13: u8 = 0xED; // Photoshop's IPTC
    const COM: u8 = 0xFE; // comments
    const SOS: u8 = 0xDA; // start of scan: the image data follows
    let mut out = bytes.get(..2)?.to_vec();
    let mut at = 2;
    loop {
        // A marker is 0xFF and a code, possibly after more 0xFF as filling.
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        while *bytes.get(at + 1)? == 0xFF {
            at += 1;
        }
        let marker = *bytes.get(at + 1)?;
        // Before the image data every marker has a length but these.
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD9) {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([*bytes.get(at + 2)?, *bytes.get(at + 3)?]));
        if length < 2 {
            return None;
        }
        if marker == SOS {
            out.extend_from_slice(&bytes[at..]);
            return Some(out);
        }
        let end = at + 2 + length;
        let segment = bytes.get(at..end)?;
        if !matches!(marker, APP1 | APP13 | COM) {
            out.extend_from_slice(segment);
        }
        at = end;
    }
}

/// Standard base64 with padding, the way MCP image content carries a picture.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A visual's name as stored: lower case, with spaces as dashes, so "Arena
/// Layout" is `arena-layout`. Letters, digits, '-', '_' and '.', starting and
/// ending with a letter or digit, at most [`MAX_NAME_BYTES`].
pub fn clean_name(name: &str) -> Result<String> {
    let cleaned = name.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase();
    let fits = !cleaned.is_empty()
        && cleaned.len() <= MAX_NAME_BYTES
        && cleaned.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && cleaned.starts_with(|c: char| c.is_ascii_alphanumeric())
        && cleaned.ends_with(|c: char| c.is_ascii_alphanumeric());
    if fits {
        Ok(cleaned)
    } else {
        Err(Error::Invalid(format!(
            "a visual's name is 1 to {MAX_NAME_BYTES} letters, digits, '-', '_' or '.', starting and ending with \
             a letter or digit, e.g. \"arena-layout\"; {:?} is not one",
            truncate(name, 80)
        )))
    }
}

/// One saved version of a visual, with what its memory says now.
#[derive(Debug, Clone, Serialize)]
pub struct Visual {
    /// This version's own id.
    pub id: i64,
    /// The visual's memory, which `csm_search`, `csm_list` and `csm_delete`
    /// know it by.
    pub memory_id: i64,
    pub project: String,
    pub name: String,
    pub version: i64,
    pub caption: String,
    pub notes: String,
    /// The stored copy of the picture.
    pub file: PathBuf,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    /// The picture it was made from, before any scaling.
    pub source_width: u32,
    pub source_height: u32,
    /// The file it was copied from.
    pub source: Option<String>,
    pub hash: String,
    pub tags: Vec<String>,
    pub importance: i64,
    /// The model the session that saved this version was running as, when known.
    pub model: Option<String>,
    pub saved_at: String,
    #[serde(skip)]
    pub ts: i64,
}

impl Visual {
    fn format_name(&self) -> &'static str {
        Format::from_mime(&self.mime).map_or("picture", Format::name)
    }

    fn date(&self) -> &str {
        self.saved_at.get(..10).unwrap_or(&self.saved_at)
    }

    fn scaled(&self) -> String {
        if (self.width, self.height) == (self.source_width, self.source_height) {
            String::new()
        } else {
            format!(", scaled down from {}x{}", self.source_width, self.source_height)
        }
    }

    /// `1568x882 PNG, with notes, saved 2026-12-05`.
    pub fn facts(&self) -> String {
        let notes = if self.notes.is_empty() { "" } else { ", with notes" };
        format!("{}x{} {}{notes}, saved {}", self.width, self.height, self.format_name(), self.date())
    }

    /// One line for a list: `"arena-layout" v3 (1568x882 PNG, saved
    /// 2026-12-05, importance 4): caption File: ...`.
    pub fn line(&self) -> String {
        format!(
            "\"{}\" v{} ({}, importance {}): {} File: {}",
            self.name,
            self.version,
            self.facts(),
            self.importance,
            self.caption,
            self.file.display()
        )
    }

    /// What goes with the picture wherever it is returned: what it shows, its
    /// notes (up to `max_notes` bytes of them) and its file, so an agent that
    /// cannot see images has the words and a file to open.
    pub fn label(&self, max_notes: usize) -> String {
        let mut out = format!(
            "Picture \"{}\" (visual #{}, version {}, {}x{} {}, saved {}): {}",
            self.name,
            self.memory_id,
            self.version,
            self.width,
            self.height,
            self.format_name(),
            self.date(),
            self.caption
        );
        if self.notes.len() > max_notes {
            let notes = truncate(&self.notes, max_notes);
            out.push_str(&format!("\nNotes (shortened; csm_visual has all of them):\n{notes}"));
        } else if !self.notes.is_empty() {
            out.push_str(&format!("\nNotes:\n{}", self.notes));
        }
        out.push_str(&format!("\nFile: {}", self.file.display()));
        out
    }

    /// Everything about this version, for `csm_visual` and `csm visual show`.
    /// `versions` are all of the visual's versions, newest first.
    pub fn describe(&self, versions: &[Visual]) -> String {
        let newest = versions.first().map_or(self.version, |v| v.version);
        let which = if self.version == newest {
            format!("version {} of {}, the current one", self.version, versions.len().max(1))
        } else {
            format!("version {} of {}; the current one is version {newest}", self.version, versions.len())
        };
        let via = self.model.as_deref().map(|m| format!(" via {m}")).unwrap_or_default();
        let mut lines = vec![
            format!("Visual \"{}\", {which} (memory #{}), saved {}{via}.", self.name, self.memory_id, self.saved_at),
            format!("Caption: {}", self.caption),
        ];
        if !self.notes.is_empty() {
            lines.push(format!("Notes:\n{}", self.notes));
        }
        lines.push(format!(
            "File: {} ({}, {}x{} pixels, {}{})",
            self.file.display(),
            self.format_name(),
            self.width,
            self.height,
            size(self.bytes),
            self.scaled()
        ));
        if let Some(source) = &self.source {
            lines.push(format!("Copied from: {source}"));
        }
        let tags = if self.tags.is_empty() { String::new() } else { format!("; tags: {}", self.tags.join(", ")) };
        lines.push(format!("Importance {}{tags}.", self.importance));
        let others: Vec<String> = versions
            .iter()
            .filter(|v| v.id != self.id)
            .take(MAX_VERSIONS_SHOWN)
            .map(|v| format!("{} ({})", v.version, v.date()))
            .collect();
        if !others.is_empty() {
            let more = versions.len().saturating_sub(MAX_VERSIONS_SHOWN + 1);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            lines.push(format!("Other versions: {}{more}.", others.join(", ")));
        }
        lines.join("\n")
    }

    /// The stored picture, and a note when it cannot be had or no longer
    /// holds what was saved.
    pub fn load(&self) -> (Option<Vec<u8>>, Option<String>) {
        match fs::read(&self.file) {
            Err(e) => (None, Some(format!("The stored file cannot be read ({e}), so the picture is not included."))),
            Ok(bytes) if fingerprint(&bytes) == self.hash => (Some(bytes), None),
            Ok(bytes) if Format::sniff(&bytes).map(Format::mime) == Some(self.mime.as_str()) => {
                (Some(bytes), Some("The stored file has changed since it was saved; this is what it holds now.".into()))
            }
            Ok(_) => (None, Some("The stored file has changed since it was saved and is no longer this kind of picture, so it is not included.".into())),
        }
    }
}

/// What [`Store::save_visual`] stores.
pub struct NewVisual {
    pub project: String,
    pub name: String,
    /// What the picture shows, in a sentence.
    pub caption: String,
    /// Exact numbers and pointers that go with this picture.
    pub notes: Option<String>,
    /// Left out, the current version's tags stay.
    pub tags: Option<Vec<String>>,
    /// Left out, the current version's importance stays, or 3 for a new visual.
    pub importance: Option<i64>,
    /// The file the picture was read from.
    pub source: Option<String>,
    pub picture: Picture,
    pub model: Option<String>,
}

#[derive(Debug)]
pub struct SavedVisual {
    pub visual: Visual,
    /// The current version already has this picture, caption and notes.
    pub duplicate: bool,
    /// A duplicate whose tags or importance were changed.
    pub retagged: bool,
    /// The version this one took the place of as the current one.
    pub replaced: Option<i64>,
    pub redacted: usize,
}

impl SavedVisual {
    /// One line shared by the CLI and the MCP tool. "Saved #N" is what the
    /// hooks look for to stamp the record with the session's model.
    pub fn summary(&self) -> String {
        let v = &self.visual;
        let mut text = if self.duplicate {
            let changed = if self.retagged {
                format!("its tags and importance are now [{}] and {}", v.tags.join(", "), v.importance)
            } else {
                "nothing added".to_string()
            };
            format!(
                "Already saved as #{}: visual \"{}\" version {} has this picture, caption and notes; {changed}.",
                v.memory_id, v.name, v.version
            )
        } else {
            let replaced = match self.replaced {
                Some(old) => format!(", in place of version {old}, which is kept"),
                None => String::new(),
            };
            format!(
                "Saved #{} (visual \"{}\", version {}{replaced}). Stored a {}x{} {} of {}{} at {}.",
                v.memory_id,
                v.name,
                v.version,
                v.width,
                v.height,
                v.format_name(),
                size(v.bytes),
                v.scaled(),
                v.file.display()
            )
        };
        if self.redacted > 0 {
            text.push_str(&format!(
                " Redacted {} secret(s) from its text before saving; the picture itself is not checked.",
                self.redacted
            ));
        }
        text
    }
}

/// The text `csm_visual` and `csm visual list` give for a project's visuals.
pub fn list_text(visuals: &[Visual]) -> String {
    if visuals.is_empty() {
        return "No visuals saved for this project yet.".into();
    }
    let mut lines =
        vec!["Visuals in this project, current versions (csm_visual with a name returns the picture):".to_string()];
    lines.extend(visuals.iter().map(|v| format!("  {}", v.line())));
    lines.join("\n")
}

const VISUAL_COLUMNS: &str = "v.id, v.memory_id, v.project, v.name, v.version, v.caption, v.notes, v.file, v.mime, \
     v.width, v.height, v.bytes, v.source_width, v.source_height, v.source, v.hash, m.tags, m.importance, v.model, v.ts";
/// A version and its visual's memory. The kind guards against a memory
/// number handed out again after an older csm deleted a visual's memory but
/// not its versions.
const VISUAL_JOIN: &str = "csm_visuals v JOIN memories m ON m.id = v.memory_id AND m.kind = 'visual'";

fn row_to_visual(r: &Row, dir: Option<&Path>) -> rusqlite::Result<Visual> {
    let file: String = r.get(7)?;
    let tags: String = r.get(16)?;
    let ts: i64 = r.get(19)?;
    Ok(Visual {
        id: r.get(0)?,
        memory_id: r.get(1)?,
        project: r.get(2)?,
        name: r.get(3)?,
        version: r.get(4)?,
        caption: r.get(5)?,
        notes: r.get(6)?,
        file: dir.map_or_else(|| PathBuf::from(&file), |dir| stored_path(dir, &file)),
        mime: r.get(8)?,
        width: r.get(9)?,
        height: r.get(10)?,
        bytes: r.get::<_, i64>(11)?.max(0) as u64,
        source_width: r.get(12)?,
        source_height: r.get(13)?,
        source: r.get(14)?,
        hash: r.get(15)?,
        tags: tags.split(',').filter(|t| !t.is_empty()).map(str::to_string).collect(),
        importance: r.get(17)?,
        model: r.get(18)?,
        ts,
        saved_at: iso(ts),
    })
}

impl Store {
    /// Creates the visuals table, an extension next to the core schema like
    /// the decision board, so older csm binaries keep working on the same
    /// database. They see a visual as a memory of kind `visual`.
    pub(crate) fn init_visuals(&self) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'csm_visuals')",
            [],
            |r| r.get(0),
        )?;
        if exists {
            return Ok(());
        }
        let tx = self.immediate()?;
        tx.execute_batch(
            "
CREATE TABLE IF NOT EXISTS csm_visuals (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    memory_id     INTEGER NOT NULL,
    project       TEXT    NOT NULL,
    name          TEXT    NOT NULL,
    version       INTEGER NOT NULL,
    caption       TEXT    NOT NULL,
    notes         TEXT    NOT NULL DEFAULT '',
    file          TEXT    NOT NULL,
    mime          TEXT    NOT NULL,
    width         INTEGER NOT NULL,
    height        INTEGER NOT NULL,
    bytes         INTEGER NOT NULL,
    source_width  INTEGER NOT NULL,
    source_height INTEGER NOT NULL,
    source        TEXT,
    hash          TEXT    NOT NULL,
    model         TEXT,
    ts            INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS csm_visuals_name ON csm_visuals (project, name, id);
CREATE INDEX IF NOT EXISTS csm_visuals_memory ON csm_visuals (memory_id, id);
",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Saves a picture under its name: a new visual, or a new current version
    /// of the one already there. The picture is written into the visuals
    /// folder before the records are committed, and removed again if they
    /// are not.
    pub fn save_visual(&self, new: NewVisual) -> Result<SavedVisual> {
        let name = clean_name(&new.name)?;
        let caption = one_line(&new.caption);
        if caption.is_empty() {
            return Err(Error::Invalid("caption is empty: say in a sentence what the picture shows".into()));
        }
        if caption.len() > MAX_CAPTION_BYTES {
            return Err(Error::Invalid(format!(
                "caption is {} bytes, over the {MAX_CAPTION_BYTES}-byte limit; nothing was saved. Put the detail in notes",
                caption.len()
            )));
        }
        let notes = new.notes.as_deref().map(|n| n.replace("\r\n", "\n").trim().to_string()).unwrap_or_default();
        if notes.len() > MAX_NOTES_BYTES {
            return Err(Error::Invalid(format!(
                "notes are {} bytes, over the {MAX_NOTES_BYTES}-byte limit; nothing was saved",
                notes.len()
            )));
        }
        if new.importance.is_some_and(|i| !(1..=5).contains(&i)) {
            return Err(Error::Invalid("importance must be between 1 and 5".into()));
        }
        let dir = self
            .visuals_dir()
            .ok_or_else(|| {
                Error::Invalid("this database has no folder for pictures: it is not stored in a file".into())
            })?
            .to_path_buf();
        let caption = redact(&caption);
        let notes = redact(&notes);
        let source = new.source.as_deref().map(redact);
        let tags = new.tags.as_deref().map(|tags| redact(&normalize_tags(tags).join(",")));
        let redacted =
            caption.count + notes.count + source.as_ref().map_or(0, |s| s.count) + tags.as_ref().map_or(0, |t| t.count);
        let (caption, notes) = (caption.text, notes.text);
        let source = source.map(|s| s.text);
        let picture = &new.picture;
        let hash = fingerprint(&picture.bytes);

        let tx = self.immediate()?;
        let current = self.visual(&new.project, &name, None)?;
        let tags = tags.map(|t| t.text).or_else(|| current.as_ref().map(|c| c.tags.join(","))).unwrap_or_default();
        let importance = new.importance.or(current.as_ref().map(|c| c.importance)).unwrap_or(3);
        if let Some(same) = current.as_ref().filter(|c| c.hash == hash && c.caption == caption && c.notes == notes) {
            if same.tags.join(",") == tags && same.importance == importance {
                return Ok(SavedVisual {
                    visual: same.clone(),
                    duplicate: true,
                    retagged: false,
                    replaced: None,
                    redacted,
                });
            }
            tx.execute(
                "UPDATE memories SET tags = ?2, importance = ?3 WHERE id = ?1",
                params![same.memory_id, tags, importance],
            )?;
            let visual = self.visual_by_id(same.id)?.unwrap_or_else(|| same.clone());
            tx.commit()?;
            return Ok(SavedVisual { visual, duplicate: true, retagged: true, replaced: None, redacted });
        }
        let content = memory_content(&name, &caption, &notes);
        let model = new.model.as_deref().and_then(crate::model::clean);
        let now = now_ms();
        let mut stale = Vec::new();
        let memory_id = match &current {
            Some(c) => {
                tx.execute(
                    "UPDATE memories SET content = ?2, tags = ?3, importance = ?4, source = ?5, content_hash = ?6,
                                         created_at = ?7, model = ?8
                     WHERE id = ?1",
                    params![c.memory_id, content, tags, importance, source, content_hash(&content), now, model],
                )?;
                c.memory_id
            }
            None => {
                tx.execute(
                    "INSERT INTO memories
                         (project, kind, content, tags, importance, source, content_hash, created_at, model)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![new.project, VISUAL, content, tags, importance, source, content_hash(&content), now, model],
                )?;
                let id = tx.last_insert_rowid();
                // Versions an older csm left behind when it deleted a visual's
                // memory: under this name, or under the number just handed
                // out again.
                let orphans = "memory_id = ?1 OR (project = ?2 AND name = ?3)";
                stale = self.picture_files(orphans, params![id, new.project, name])?;
                tx.execute(&format!("DELETE FROM csm_visuals WHERE {orphans}"), params![id, new.project, name])?;
                id
            }
        };
        let version = current.as_ref().map_or(1, |c| c.version + 1);
        tx.execute(
            "INSERT INTO csm_visuals (memory_id, project, name, version, caption, notes, file, mime, width, height,
                                      bytes, source_width, source_height, source, hash, model, ts)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, '', ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                memory_id,
                new.project,
                name,
                version,
                caption,
                notes,
                picture.format.mime(),
                picture.width,
                picture.height,
                picture.bytes.len() as i64,
                picture.source_width,
                picture.source_height,
                source,
                hash,
                model,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        // The version's own id keeps the file name unique for good, even
        // after a visual is deleted and its name saved again.
        let file = format!("{}/{name}-{id}.{}", project_folder(&new.project), picture.format.extension());
        let path = stored_path(&dir, &file);
        write_whole(&path, &picture.bytes)?;
        let stored = (|| -> Result<Visual> {
            tx.execute("UPDATE csm_visuals SET file = ?2 WHERE id = ?1", params![id, file])?;
            let visual =
                self.visual_by_id(id)?.ok_or_else(|| Error::Invalid(format!("visual #{id} vanished after insert")))?;
            tx.commit()?;
            Ok(visual)
        })();
        match stored {
            Ok(visual) => {
                remove_pictures(&stale);
                let replaced = current.map(|c| c.version);
                Ok(SavedVisual { visual, duplicate: false, retagged: false, replaced, redacted })
            }
            Err(e) => {
                let _ = fs::remove_file(&path);
                Err(e)
            }
        }
    }

    fn query_visuals(&self, condition: &str, params: impl Params) -> Result<Vec<Visual>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {VISUAL_COLUMNS} FROM {VISUAL_JOIN} WHERE {condition}"))?;
        let dir = self.visuals_dir();
        let rows = stmt.query_map(params, |r| row_to_visual(r, dir))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The visual called `name` in `project`: its current version, or the
    /// version given.
    pub fn visual(&self, project: &str, name: &str, version: Option<i64>) -> Result<Option<Visual>> {
        let current = self
            .query_visuals("v.project = ?1 AND v.name = ?2 ORDER BY v.id DESC LIMIT 1", params![project, name])?
            .pop();
        match (current, version) {
            (Some(current), Some(version)) if current.version != version => Ok(self
                .query_visuals(
                    "v.memory_id = ?1 AND v.version = ?2 ORDER BY v.id DESC LIMIT 1",
                    params![current.memory_id, version],
                )?
                .pop()),
            (current, _) => Ok(current),
        }
    }

    /// One saved version by its own id, while its visual exists.
    pub fn visual_by_id(&self, id: i64) -> Result<Option<Visual>> {
        Ok(self.query_visuals("v.id = ?1", [id])?.pop())
    }

    /// The current version of every visual in `project`, the most important
    /// first, then the newest.
    pub fn visuals(&self, project: &str) -> Result<Vec<Visual>> {
        self.query_visuals(
            "v.project = ?1
               AND v.id = (SELECT MAX(w.id) FROM csm_visuals w JOIN memories n ON n.id = w.memory_id AND n.kind = 'visual'
                           WHERE w.project = v.project AND w.name = v.name)
             ORDER BY m.importance DESC, v.id DESC",
            [project],
        )
    }

    /// Every version of one visual, newest first.
    pub fn visual_versions(&self, project: &str, name: &str) -> Result<Vec<Visual>> {
        match self.visual(project, name, None)? {
            Some(current) => self.query_visuals("v.memory_id = ?1 ORDER BY v.id DESC", [current.memory_id]),
            None => Ok(Vec::new()),
        }
    }

    /// Every version of every visual, newest first, for export.
    pub fn visual_history(&self, project: Option<&str>) -> Result<Vec<Visual>> {
        self.query_visuals("(?1 IS NULL OR v.project = ?1) ORDER BY v.id DESC", [project])
    }

    /// The stored files of the versions `condition` picks, including any
    /// whose memory an older csm deleted.
    pub(crate) fn picture_files(&self, condition: &str, params: impl Params) -> Result<Vec<PathBuf>> {
        let Some(dir) = self.visuals_dir() else {
            return Ok(Vec::new());
        };
        let mut stmt =
            self.conn.prepare(&format!("SELECT file FROM csm_visuals WHERE file <> '' AND ({condition})"))?;
        let files: Vec<String> = stmt.query_map(params, |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(files.iter().map(|f| stored_path(dir, f)).collect())
    }

    /// The stored files of every version of every picture saved for `project`.
    pub fn stored_pictures(&self, project: &str) -> Result<Vec<PathBuf>> {
        self.picture_files("project = ?1", [project])
    }

    /// How many visuals `project` has, and how many versions between them.
    pub fn visual_counts(&self, project: &str) -> Result<(i64, i64)> {
        Ok(self.conn.query_row(
            &format!("SELECT COUNT(DISTINCT v.name), COUNT(*) FROM {VISUAL_JOIN} WHERE v.project = ?1"),
            [project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}

/// Removes stored pictures, and the project folders they leave empty.
/// Returns the ones that could not be removed, with why; one already gone
/// is not among them.
pub(crate) fn remove_pictures(files: &[PathBuf]) -> Vec<(PathBuf, io::Error)> {
    let mut left = Vec::new();
    for file in files {
        match fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => left.push((file.clone(), e)),
        }
        // Only succeeds once the folder is empty.
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = fs::remove_dir(dir);
        }
    }
    left
}

/// What a visual's memory says, which search and recall go by: its name,
/// caption and notes.
fn memory_content(name: &str, caption: &str, notes: &str) -> String {
    let mut content = format!("\"{name}\": {caption}");
    if !notes.is_empty() {
        content.push_str(&format!(" Notes: {}", one_line(notes)));
    }
    content
}

/// The folder a project's pictures go in, its folder's name and a hash of
/// its key: `arcade-1f3c9a2b`.
fn project_folder(project: &str) -> String {
    let last = project.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let slug: String = last
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .take(40)
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "project" } else { slug };
    format!("{slug}-{}", &fingerprint(project.as_bytes())[..8])
}

/// FNV-1a over a picture's bytes: tells the same picture saved again, and a
/// stored file changed since.
fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// A stored file name, kept with '/' between its parts, under `dir`. Parts
/// that could lead out of `dir` are left out.
fn stored_path(dir: &Path, file: &str) -> PathBuf {
    file.split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains(['\\', ':']))
        .fold(dir.to_path_buf(), |path, part| path.join(part))
}

/// Writes `bytes` to `path` whole or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let failed = |e: io::Error| Error::Invalid(format!("cannot store the picture at {}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    let part = path.with_extension("part");
    fs::write(&part, bytes).map_err(failed)?;
    fs::rename(&part, path).map_err(|e| {
        let _ = fs::remove_file(&part);
        failed(e)
    })
}

/// "820 bytes", "412 KB", "1.5 MB".
fn size(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} bytes"),
        1_000..=999_999 => format!("{} KB", (bytes + 500) / 1_000),
        _ if bytes.is_multiple_of(1_000_000) => format!("{} MB", bytes / 1_000_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::{Filter, NewMemory};
    use image::{ImageBuffer, Rgb, Rgba};

    const P: &str = "C:/work/game";

    /// A folder of its own under the temp dir, removed when dropped.
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new(label: &str) -> TempDir {
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("csm-visual-{label}-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A PNG with a gradient, so no two have to be alike.
    pub(crate) fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
        let image = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, seed.wrapping_add((x / 7 + y / 5) as u8)])
        });
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = ImageBuffer::from_fn(width, height, |x, y| Rgb([(x * 4 % 256) as u8, (y * 4 % 256) as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    /// Pixels no compression can shrink much; with `clear`, the first ten
    /// columns are see-through.
    fn noise(width: u32, height: u32, clear: bool) -> DynamicImage {
        let mut state: u32 = 0x1234_5678;
        let image = ImageBuffer::from_fn(width, height, |x, _| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = state.to_be_bytes();
            Rgba([r, g, b, if clear && x < 10 { 0 } else { 255 }])
        });
        DynamicImage::ImageRgba8(image)
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    /// `png` with a chunk added right after its header chunk.
    fn with_png_chunk(png: &[u8], kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let header_end = 8 + 12 + 13;
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(data);
        chunk.extend_from_slice(&crc32(&chunk[4..]).to_be_bytes());
        [&png[..header_end], &chunk, &png[header_end..]].concat()
    }

    /// `jpeg` with an APP1 Exif segment right after its start, saying how the
    /// camera was held.
    fn with_exif(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        exif.extend_from_slice(&[0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, orientation, 0x00, 0x00]);
        exif.extend_from_slice(&[0, 0, 0, 0]);
        exif.extend_from_slice(b"GPS 51.5007N 0.1246W");
        let mut segment = vec![0xFF, 0xE1];
        segment.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        segment.extend_from_slice(&exif);
        [&jpeg[..2], &segment, &jpeg[2..]].concat()
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    pub(crate) fn store(dir: &TempDir) -> Store {
        Store::open_in_memory().unwrap().with_visuals_dir(dir.0.join("csm-visuals"))
    }

    pub(crate) fn new_visual(name: &str, caption: &str, picture: Vec<u8>) -> NewVisual {
        NewVisual {
            project: P.into(),
            name: name.into(),
            caption: caption.into(),
            notes: None,
            tags: None,
            importance: None,
            source: Some(format!("C:/work/game/docs/{name}.png")),
            picture: Picture::from_bytes(picture, "the test picture").unwrap(),
            model: None,
        }
    }

    #[test]
    fn names_are_short_slugs() {
        assert_eq!(clean_name("  Arena Layout ").unwrap(), "arena-layout");
        assert_eq!(clean_name("hud_v2.final").unwrap(), "hud_v2.final");
        assert_eq!(clean_name(&"a".repeat(MAX_NAME_BYTES)).unwrap().len(), MAX_NAME_BYTES);
        for bad in ["", "   ", "-arena", "arena.", "a/b", "..", "café", &"a".repeat(MAX_NAME_BYTES + 1)] {
            let e = clean_name(bad).unwrap_err().to_string();
            assert!(e.contains("e.g. \"arena-layout\""), "{bad:?}: {e}");
        }
    }

    #[test]
    fn base64_is_the_standard_alphabet_with_padding() {
        for (raw, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(raw.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }

    #[test]
    fn a_small_png_keeps_its_pixels_and_loses_its_text() {
        let plain = png(40, 30, 1);
        let tagged = with_png_chunk(&plain, b"tEXt", b"Comment\0token=hunter2 taken at home");
        let picture = Picture::from_bytes(tagged.clone(), "sketch.png").unwrap();
        assert_eq!(picture.bytes, plain, "the same file, less its text chunk");
        assert_eq!((picture.format, picture.width, picture.height), (Format::Png, 40, 30));
        assert_eq!((picture.source_width, picture.source_height), (40, 30));
        assert!(contains(&tagged, b"hunter2") && !contains(&picture.bytes, b"hunter2"));
    }

    #[test]
    fn a_jpeg_loses_its_exif_and_a_turned_one_is_set_upright() {
        let plain = jpeg(40, 20);
        let upright = Picture::from_bytes(with_exif(&plain, 1), "photo.jpg").unwrap();
        assert_eq!(upright.bytes, plain, "only the Exif segment goes");
        assert_eq!((upright.format, upright.width, upright.height), (Format::Jpeg, 40, 20));

        // Held on its side: stored turned, without the Exif that said so.
        let turned = Picture::from_bytes(with_exif(&plain, 6), "photo.jpg").unwrap();
        assert_eq!((turned.format, turned.width, turned.height), (Format::Jpeg, 20, 40));
        assert!(!contains(&turned.bytes, b"GPS") && !contains(&turned.bytes, b"Exif"));
    }

    #[test]
    fn a_large_picture_is_scaled_down_to_fit() {
        let picture = Picture::from_bytes(png(3200, 100, 2), "wide.png").unwrap();
        assert_eq!((picture.format, picture.width, picture.height), (Format::Png, MAX_EDGE, 49));
        assert_eq!((picture.source_width, picture.source_height), (3200, 100));
        let stored = image::load_from_memory(&picture.bytes).unwrap();
        assert_eq!((stored.width(), stored.height()), (MAX_EDGE, 49));
    }

    #[test]
    fn a_picture_too_big_to_store_becomes_a_jpeg_or_smaller() {
        // Opaque: the same size as a JPEG when that fits and the PNG does not.
        let opaque = noise(120, 90, false);
        let png_bytes = encode(&opaque, Format::Png).unwrap().len();
        let jpeg_bytes = encode(&opaque, Format::Jpeg).unwrap().len();
        assert!(jpeg_bytes < png_bytes, "{jpeg_bytes} {png_bytes}");
        let picture = fit_in(&opaque, Format::Png, "noise.png", jpeg_bytes).unwrap();
        assert_eq!((picture.format, picture.width, picture.height), (Format::Jpeg, 120, 90));
        let e = fit_in(&opaque, Format::Png, "noise.png", 100).unwrap_err().to_string();
        assert_eq!(e, "noise.png does not fit in 100 bytes even at 120 pixels across");

        // With see-through parts: stays a PNG, scaled down instead.
        let clear = noise(700, 600, true);
        let full = encode(&clear, Format::Png).unwrap().len();
        let picture = fit_in(&clear, Format::Png, "clear.png", full * 3 / 4).unwrap();
        assert_eq!((picture.format, picture.width, picture.height), (Format::Png, 525, 450));
        assert_eq!((picture.source_width, picture.source_height), (700, 600));
        assert!(picture.bytes.len() <= full * 3 / 4);
        let stored = image::load_from_memory(&picture.bytes).unwrap();
        assert!(stored.color().has_alpha());
    }

    #[test]
    fn what_is_not_a_png_or_jpeg_is_refused() {
        let e = Picture::from_bytes(b"GIF89a\x01\x00\x01\x00".to_vec(), "anim.gif").unwrap_err().to_string();
        assert!(e.contains("anim.gif is not a PNG or JPEG file"), "{e}");
        let mut broken = png(40, 30, 3);
        broken.truncate(broken.len() / 2);
        let e = Picture::from_bytes(broken, "cut.png").unwrap_err().to_string();
        assert!(e.starts_with("cut.png could not be read as a PNG"), "{e}");
        let dir = TempDir::new("missing");
        let e = Picture::from_file(&dir.0.join("nope.png")).unwrap_err().to_string();
        assert!(e.starts_with("cannot read "), "{e}");
    }

    #[test]
    fn saving_under_a_name_again_makes_a_new_current_version() {
        let dir = TempDir::new("versions");
        let store = store(&dir);
        let mut first = new_visual("Arena Layout", "Top-down sketch of the arena", png(64, 48, 1));
        first.notes = Some("Spawn A at (-12, 0, 4)\r\nSpawn B at (12, 0, -4)".into());
        first.tags = Some(vec!["Level".into(), "arena".into()]);
        first.importance = Some(4);
        let one = store.save_visual(first).unwrap();
        assert!(!one.duplicate && one.replaced.is_none());
        let v1 = one.visual.clone();
        assert_eq!((v1.name.as_str(), v1.version, v1.importance), ("arena-layout", 1, 4));
        assert_eq!(v1.notes, "Spawn A at (-12, 0, 4)\nSpawn B at (12, 0, -4)");
        assert_eq!(v1.tags, ["level", "arena"]);
        assert_eq!(fs::read(&v1.file).unwrap(), png(64, 48, 1), "a copy of the picture");
        assert!(v1.file.starts_with(dir.0.join("csm-visuals")), "{}", v1.file.display());
        assert!(v1.file.to_string_lossy().contains("game-"), "{}", v1.file.display());
        assert!(one.summary().starts_with(&format!("Saved #{} (visual \"arena-layout\", version 1)", v1.memory_id)));

        let again = store.save_visual(new_visual("arena-layout", "Top-down sketch of the arena", png(64, 48, 1)));
        let again = again.unwrap();
        assert!(!again.duplicate, "the notes differ: this one has none");

        let same = store.save_visual(new_visual("arena-layout", "Top-down sketch of the arena", png(64, 48, 1)));
        let same = same.unwrap();
        assert!(same.duplicate && same.visual.version == 2, "{:?}", same.visual.version);
        assert!(same.summary().starts_with(&format!("Already saved as #{}", v1.memory_id)), "{}", same.summary());
        assert!(same.summary().ends_with("nothing added."), "{}", same.summary());

        // The same again with another importance changes only that.
        let mut bumped = new_visual("arena-layout", "Top-down sketch of the arena", png(64, 48, 1));
        bumped.importance = Some(5);
        let bumped = store.save_visual(bumped).unwrap();
        assert!(bumped.duplicate && bumped.retagged && bumped.visual.version == 2, "{}", bumped.summary());
        assert!(
            bumped.summary().ends_with("its tags and importance are now [level, arena] and 5."),
            "{}",
            bumped.summary()
        );

        let three =
            store.save_visual(new_visual("arena-layout", "Arena with the bridge moved east", png(64, 48, 9))).unwrap();
        assert_eq!((three.replaced, three.visual.version, three.visual.memory_id), (Some(2), 3, v1.memory_id));
        assert_eq!(three.visual.importance, 5, "importance carries over");
        assert_eq!(three.visual.tags, ["level", "arena"], "tags carry over");
        assert!(three.visual.notes.is_empty(), "notes belong to one picture");
        assert!(three.summary().contains("in place of version 2, which is kept"), "{}", three.summary());

        let current = store.visual(P, "arena-layout", None).unwrap().unwrap();
        assert_eq!((current.version, current.caption.as_str()), (3, "Arena with the bridge moved east"));
        let old = store.visual(P, "arena-layout", Some(1)).unwrap().unwrap();
        assert_eq!(fs::read(&old.file).unwrap(), png(64, 48, 1), "earlier versions keep their pictures");
        assert_ne!(old.file, current.file);
        let versions = store.visual_versions(P, "arena-layout").unwrap();
        assert_eq!(versions.iter().map(|v| v.version).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!(store.visuals(P).unwrap().len(), 1, "one current picture per name");
        assert_eq!(store.visual_counts(P).unwrap(), (1, 3));

        // One memory stands for the visual, saying what the current version does.
        let memories = store.list(Filter { project: Some(P), kind: Some(VISUAL), limit: 10 }).unwrap();
        assert_eq!(memories.len(), 1);
        assert_eq!(memories[0].content, "\"arena-layout\": Arena with the bridge moved east");
        let described = old.describe(&versions);
        assert!(described.contains("version 1 of 3; the current one is version 3"), "{described}");
        assert!(described.contains("Other versions: 3 ("), "{described}");
    }

    #[test]
    fn visuals_are_found_by_caption_tags_and_notes_but_saved_only_with_a_picture() {
        let dir = TempDir::new("search");
        let store = store(&dir);
        let mut hud = new_visual("hud-mockup", "Mockup of the HUD with the mana bar", png(32, 32, 4));
        hud.tags = Some(vec!["ui".into()]);
        hud.notes = Some("Scene: res://ui/hud.tscn".into());
        let id = store.save_visual(hud).unwrap().visual.memory_id;
        for query in ["mana bar", "ui", "hud.tscn"] {
            let hits = store.search(query, Filter { project: Some(P), kind: None, limit: 5 }).unwrap();
            assert_eq!(hits.first().map(|h| h.memory.id), Some(id), "{query}");
            assert_eq!(hits[0].memory.kind, VISUAL);
        }
        assert!(store.key_memories(P, 10).unwrap().is_empty(), "a briefing lists visuals on their own");

        let text = NewMemory {
            project: P.into(),
            kind: VISUAL.into(),
            content: "a picture of the HUD".into(),
            tags: vec![],
            importance: 3,
            source: None,
            model: None,
        };
        let e = store.save(text).unwrap_err().to_string();
        assert!(e.contains("csm_save_visual"), "{e}");

        let no_room = Store::open_in_memory().unwrap();
        let e = no_room.save_visual(new_visual("hud", "HUD", png(8, 8, 1))).unwrap_err().to_string();
        assert!(e.contains("no folder for pictures"), "{e}");
        let e = store.save_visual(new_visual("hud", " ", png(8, 8, 1))).unwrap_err().to_string();
        assert!(e.starts_with("caption is empty"), "{e}");
        let e = store.save_visual(new_visual("hud", &"c".repeat(301), png(8, 8, 1))).unwrap_err().to_string();
        assert!(e.contains("over the 300-byte limit"), "{e}");
    }

    #[test]
    fn deleting_a_visual_removes_every_version_and_its_files() {
        let dir = TempDir::new("delete");
        let store = store(&dir);
        let one = store.save_visual(new_visual("arena", "First arena", png(16, 16, 1))).unwrap().visual;
        let two = store.save_visual(new_visual("arena", "Second arena", png(16, 16, 2))).unwrap().visual;
        let keep = store.save_visual(new_visual("hud", "The HUD", png(16, 16, 3))).unwrap().visual;
        assert!(one.file.exists() && two.file.exists());
        assert!(!store.delete(one.memory_id, Some("C:/work/other")).unwrap(), "scoped to its project");
        assert!(store.delete(one.memory_id, Some(P)).unwrap());
        assert!(!one.file.exists() && !two.file.exists(), "both versions' pictures are gone");
        assert!(store.visual(P, "arena", None).unwrap().is_none());
        assert!(store.visual_by_id(one.id).unwrap().is_none());
        assert_eq!(store.visuals(P).unwrap().iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["hud"]);
        assert!(keep.file.exists());

        // The name can be saved again; its versions count afresh.
        let anew = store.save_visual(new_visual("arena", "Arena, redrawn", png(16, 16, 4))).unwrap().visual;
        assert_eq!(anew.version, 1);
        assert_ne!(anew.file, one.file);

        let forgotten = store.forget_project(P).unwrap();
        assert_eq!((forgotten.memories, forgotten.pictures), (2, 2));
        assert!(forgotten.pictures_left.is_empty());
        assert!(!keep.file.exists() && !anew.file.exists());
        assert!(!keep.file.parent().unwrap().exists(), "the project's folder goes once empty");
    }

    #[test]
    fn versions_an_older_csm_left_behind_do_not_come_back() {
        let dir = TempDir::new("orphans");
        let store = store(&dir);
        let old = store.save_visual(new_visual("arena", "Arena", png(16, 16, 1))).unwrap().visual;
        // An older csm deletes the memory and knows nothing of its versions.
        store.conn.execute("DELETE FROM memories WHERE id = ?1", [old.memory_id]).unwrap();
        assert!(store.visuals(P).unwrap().is_empty());
        let note = NewMemory {
            project: P.into(),
            kind: "note".into(),
            content: "a note".into(),
            tags: vec![],
            importance: 3,
            source: None,
            model: None,
        };
        let note = store.save(note).unwrap().memory;
        assert_eq!(note.id, old.memory_id, "SQLite hands out the freed number again");
        assert!(store.visuals(P).unwrap().is_empty(), "the note is not taken for the old visual");
        assert!(store.visual_by_id(old.id).unwrap().is_none());

        let anew = store.save_visual(new_visual("arena", "Arena again", png(16, 16, 2))).unwrap().visual;
        assert_eq!(anew.version, 1);
        assert!(!old.file.exists(), "the picture left behind is removed");
        assert_eq!(store.visual_versions(P, "arena").unwrap().len(), 1);
        assert!(store.get(note.id).unwrap().is_some(), "the note stays");
    }

    #[test]
    fn the_hook_stamps_a_saved_picture_with_the_model() {
        let dir = TempDir::new("stamp");
        let store = store(&dir);
        let saved = store.save_visual(new_visual("arena", "Arena", png(16, 16, 1))).unwrap();
        let reply = serde_json::json!({ "content": [{ "type": "text", "text": saved.summary() }] });
        assert_eq!(store.stamp_saved(P, &reply, "claude-opus-5-5").unwrap(), 2, "the memory and the version");
        let v = store.visual(P, "arena", None).unwrap().unwrap();
        assert_eq!(v.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(store.get(v.memory_id).unwrap().unwrap().model.as_deref(), Some("claude-opus-5-5"));
        let same = store.save_visual(new_visual("arena", "Arena", png(16, 16, 1))).unwrap();
        let reply = serde_json::json!({ "content": [{ "type": "text", "text": same.summary() }] });
        assert_eq!(store.stamp_saved(P, &reply, "claude-fable-5-2").unwrap(), 0, "nothing new was written");
    }

    #[test]
    fn a_stored_file_changed_afterwards_is_flagged() {
        let dir = TempDir::new("changed");
        let store = store(&dir);
        let v = store.save_visual(new_visual("arena", "Arena", png(16, 16, 1))).unwrap().visual;
        assert_eq!(v.load(), (Some(png(16, 16, 1)), None));
        fs::write(&v.file, png(16, 16, 2)).unwrap();
        let (bytes, note) = v.load();
        assert_eq!(bytes, Some(png(16, 16, 2)));
        assert!(note.unwrap().contains("changed since it was saved"));
        fs::write(&v.file, b"not a picture").unwrap();
        assert!(v.load().0.is_none());
        fs::remove_file(&v.file).unwrap();
        let (bytes, note) = v.load();
        assert!(bytes.is_none() && note.unwrap().starts_with("The stored file cannot be read"));
    }

    #[test]
    fn folders_and_sizes_read_well() {
        assert!(project_folder("C:/work/Arcade").starts_with("arcade-"));
        assert_ne!(project_folder("C:/a/Arcade"), project_folder("C:/b/Arcade"));
        assert!(project_folder("C:/").starts_with("c-"), "{}", project_folder("C:/"));
        assert!(project_folder("/").starts_with("project-"), "{}", project_folder("/"));
        let dir = Path::new("C:/csm/csm-visuals");
        assert_eq!(stored_path(dir, "game-1a/../../secret.png"), dir.join("game-1a").join("secret.png"));
        assert_eq!(size(820), "820 bytes");
        assert_eq!(size(412_300), "412 KB");
        assert_eq!(size(1_000_000), "1 MB");
        assert_eq!(size(1_500_000), "1.5 MB");
    }
}
