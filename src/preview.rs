use crate::{browser::Entry, guard, work::Progress};
use anyhow::{Context, Result, ensure};
use image::{ImageReader, Limits};
use pulse_ui::egui::ColorImage;
use std::{
    fmt::Write,
    fs,
    io::{Cursor, Read},
};

const TEXT_LIMIT: usize = 64 * 1024;
const IMAGE_LIMIT: u64 = 32 * 1024 * 1024;
const PIXEL_LIMIT: u64 = 16 * 1024 * 1024;

pub enum Preview {
    Sample {
        kind: &'static str,
        text: String,
        limited: bool,
    },
    Picture {
        width: u32,
        height: u32,
        pixels: ColorImage,
    },
    Folder {
        files: usize,
        dirs: usize,
        bytes: u64,
        names: Vec<String>,
        limited: bool,
    },
}

fn picture(data: Vec<u8>) -> Result<Preview> {
    let reader = || -> Result<_> {
        let mut reader = ImageReader::new(Cursor::new(data.as_slice())).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(192 * 1024 * 1024);
        reader.limits(limits);
        Ok(reader)
    };
    let (width, height) = reader()?.into_dimensions().context("Invalid image")?;
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && u64::from(width) * u64::from(height) <= PIXEL_LIMIT,
        "Image exceeds 8,192 px per side or 16 megapixels"
    );
    let image = reader()?.decode()?;
    let rgba = if width > 1600 || height > 1600 {
        image.thumbnail(1600, 1600).to_rgba8()
    } else {
        image.into_rgba8()
    };
    let pixels =
        ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba);
    Ok(Preview::Picture {
        width,
        height,
        pixels,
    })
}

fn text(bytes: &[u8], limited: bool) -> Option<(&'static str, String)> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| {
                if little {
                    u16::from_le_bytes(*v)
                } else {
                    u16::from_be_bytes(*v)
                }
            })
            .collect::<Vec<_>>();
        let kind = if little { "UTF-16 LE" } else { "UTF-16 BE" };
        return Some((kind, String::from_utf16_lossy(&units)));
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if bytes
        .iter()
        .any(|b| *b < 32 && !matches!(b, b'\n' | b'\r' | b'\t'))
    {
        return None;
    }
    let value = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) if limited && e.error_len().is_none() => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    Some(("UTF-8", value.to_owned()))
}

fn sample(data: &[u8]) -> Preview {
    let limited = data.len() > TEXT_LIMIT;
    let bytes = &data[..data.len().min(TEXT_LIMIT)];
    if let Some((kind, text)) = text(bytes, limited) {
        return Preview::Sample {
            kind,
            text,
            limited,
        };
    }
    let mut text = String::new();
    for (row, slice) in bytes[..bytes.len().min(4096)].chunks(16).enumerate() {
        let _ = write!(text, "{:08X}  ", row * 16);
        for b in slice {
            let _ = write!(text, "{b:02X} ");
        }
        text.push_str(&"   ".repeat(16 - slice.len()));
        text.push(' ');
        text.extend(
            slice
                .iter()
                .map(|&c| if c.is_ascii_graphic() { c as char } else { '.' }),
        );
        text.push('\n');
    }
    Preview::Sample {
        kind: "Hex · raw bytes",
        text,
        limited: data.len() > 4096,
    }
}

pub fn read(entry: &Entry, progress: &Progress) -> Result<Preview> {
    progress.at("Previewing", &entry.path)?;
    let _pins = guard::tree(
        entry
            .path
            .parent()
            .context("Select a file or folder inside the drive")?,
    )?;
    entry.check()?;
    if entry.dir {
        let _pin = guard::pin(&entry.path)?;
        let (mut files, mut dirs, mut bytes, mut limited) = (0, 0, 0u64, false);
        let mut names = vec![];
        for (i, item) in fs::read_dir(&entry.path)?.enumerate() {
            progress.check()?;
            if i == 20_000 {
                limited = true;
                break;
            }
            let item = item?;
            let meta = item.metadata()?;
            if meta.is_dir() {
                dirs += 1;
            } else {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
            }
            if names.len() < 40 {
                names.push(item.file_name().to_string_lossy().into_owned());
            }
        }
        Ok(Preview::Folder {
            files,
            dirs,
            bytes,
            names,
            limited,
        })
    } else {
        let file = guard::open(&entry.path, false, false)?;
        let image = matches!(
            entry.extension.as_str(),
            "png" | "jpeg" | "jpg" | "bmp" | "gif" | "webp"
        );
        let mut bytes = vec![];
        if image {
            ensure!(
                file.metadata()?.len() <= IMAGE_LIMIT,
                "Image preview is limited to 32 MiB"
            );
            file.take(IMAGE_LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= IMAGE_LIMIT,
                "Image grew while reading"
            );
            progress.check()?;
            picture(bytes)
        } else {
            file.take(TEXT_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
            Ok(sample(&bytes))
        }
    }
}
