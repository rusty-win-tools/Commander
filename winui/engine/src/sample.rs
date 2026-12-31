use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use rusty_commander_engine::{browser::Entry, guard, support};
use serde_json::{Value, json};
use std::{
    fmt::Write,
    fs,
    io::{Cursor, Read},
};

fn picture(data: Vec<u8>) -> Result<Value> {
    let reader = || -> Result<_> {
        let mut input = ImageReader::new(Cursor::new(&data)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(192 * 1024 * 1024);
        input.limits(limits);
        Ok(input)
    };
    let (w, h) = reader()?.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192 && w * h <= 16 * 1024 * 1024,
        "Image exceeds 8,192 pixels per side or 16 megapixels"
    );
    let mut image = reader()?.decode()?;
    if w > 1600 || h > 1600 {
        image = image.thumbnail(1600, 1600);
    }
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png)?;
    Ok(
        json!({"kind":format!("{w} × {h} pixels"), "png":STANDARD.encode(output.into_inner()),"limited":false}),
    )
}

fn sample(data: &[u8]) -> Value {
    const MAX: usize = 64 * 1024;
    let bytes = &data[..data.len().min(MAX)];
    let limited = data.len() > MAX;
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let units: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if bytes[0] == 0xff {
                    u16::from_le_bytes(*pair)
                } else {
                    u16::from_be_bytes(*pair)
                }
            })
            .collect();
        return json!({"kind":"UTF-16", "text":String::from_utf16_lossy(&units), "limited":limited});
    }
    let utf8 = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let text = match std::str::from_utf8(utf8) {
        Ok(text) => Some(text),
        Err(e) if limited && e.error_len().is_none() => {
            std::str::from_utf8(&utf8[..e.valid_up_to()]).ok()
        }
        _ => None,
    };
    if let Some(text) = text
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return json!({"kind":"UTF-8","text":text,"limited":limited});
    }
    let mut hex = String::new();
    for (i, line) in bytes[..bytes.len().min(4096)].chunks(16).enumerate() {
        let _ = write!(hex, "{:08X}   ", i * 16);
        for b in line {
            let _ = write!(hex, "{b:02X} ");
        }
        hex.push_str(&"   ".repeat(16 - line.len()));
        hex.push(' ');
        hex.extend(line.iter().map(|b| {
            if b.is_ascii_graphic() {
                *b as char
            } else {
                '.'
            }
        }));
        hex.push('\n');
    }
    json!({"kind":"Hex", "text":hex,"limited":data.len()>4096})
}

pub fn read(entry: &Entry) -> Result<Value> {
    let _pins = guard::tree(entry.path.parent().context("Choose a file or folder")?)?;
    entry.check()?;
    if entry.dir {
        let _pin = guard::pin(&entry.path)?;
        let (mut files, mut folders, mut bytes, mut limited) = (0, 0, 0u64, false);
        let mut names = vec![];
        for (i, child) in fs::read_dir(&entry.path)?.enumerate() {
            if i == 20_000 {
                limited = true;
                break;
            }
            let child = child?;
            let meta = child.metadata()?;
            if meta.is_dir() {
                folders += 1;
            } else {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
            }
            if names.len() < 40 {
                names.push(child.file_name().to_string_lossy().into_owned());
            }
        }
        let details = format!(
            "{folders} folders · {files} files · {}",
            support::bytes(bytes)
        );
        return Ok(
            json!({"kind":details,"text":names.join("\n"),"limited":limited || folders + files > 40}),
        );
    }
    let file = guard::open(&entry.path, false, false)?;
    let mut data = vec![];
    if matches!(
        entry.extension.as_str(),
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp"
    ) {
        const MAX: u64 = 32 * 1024 * 1024;
        ensure!(
            file.metadata()?.len() <= MAX,
            "Image preview is limited to 32 MiB"
        );
        file.take(MAX + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= MAX, "Image grew while reading");
        picture(data)
    } else {
        file.take(64 * 1024 + 1).read_to_end(&mut data)?;
        Ok(sample(&data))
    }
}
