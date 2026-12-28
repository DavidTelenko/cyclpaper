//! Indexed PNG (`PLTE` + optional `tRNS`) decoding and encoding.

use std::io::Cursor;

use png::{BitDepth, ColorType, Transformations};

use crate::{Error, Result};

/// One palette entry, `[r, g, b, a]`.
pub type Rgba = [u8; 4];

/// Maximum palette size of an indexed PNG.
pub const MAX_COLORS: usize = 256;

/// Dimensions and palette of an indexed PNG, read without decoding pixel data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageHeader {
    pub width: u32,
    pub height: u32,
    pub palette: Vec<Rgba>,
}

/// A decoded indexed image with one byte per pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedImage {
    pub width: u32,
    pub height: u32,
    /// `PLTE` entries with `tRNS` alpha applied (1..=256 entries).
    pub palette: Vec<Rgba>,
    /// Row-major palette indices, `width * height` bytes.
    pub pixels: Vec<u8>,
}

fn image_err(path: &str, message: impl std::fmt::Display) -> Error {
    Error::Image {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

fn open_reader<'a>(path: &str, bytes: &'a [u8]) -> Result<png::Reader<Cursor<&'a [u8]>>> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(Transformations::IDENTITY);
    let reader = decoder
        .read_info()
        .map_err(|e| image_err(path, format!("invalid PNG: {e}")))?;
    let info = reader.info();
    if info.color_type != ColorType::Indexed {
        return Err(image_err(
            path,
            format!(
                "PNG must be indexed (PLTE), found {:?}; convert it with `cycl transform`",
                info.color_type
            ),
        ));
    }
    Ok(reader)
}

fn palette_from_info(path: &str, info: &png::Info<'_>) -> Result<Vec<Rgba>> {
    let plte = info
        .palette
        .as_deref()
        .ok_or_else(|| image_err(path, "indexed PNG is missing its PLTE chunk"))?;
    let trns = info.trns.as_deref().unwrap_or(&[]);
    Ok(plte
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .map(|(i, &[r, g, b])| [r, g, b, trns.get(i).copied().unwrap_or(u8::MAX)])
        .collect())
}

impl ImageHeader {
    /// Reads `IHDR`/`PLTE`/`tRNS` only; pixel data is not inflated.
    pub fn read(path: &str, bytes: &[u8]) -> Result<Self> {
        let reader = open_reader(path, bytes)?;
        let info = reader.info();
        Ok(Self {
            width: info.width,
            height: info.height,
            palette: palette_from_info(path, info)?,
        })
    }
}

impl IndexedImage {
    /// Builds an image, checking that the buffer matches the dimensions.
    pub fn new(width: u32, height: u32, palette: Vec<Rgba>, pixels: Vec<u8>) -> Result<Self> {
        let expected = width as usize * height as usize;
        if pixels.len() != expected || palette.is_empty() || palette.len() > MAX_COLORS {
            return Err(image_err(
                "<memory>",
                format!(
                    "inconsistent image: {width}x{height} needs {expected} pixels (got {}), palette must hold 1..=256 colors (got {})",
                    pixels.len(),
                    palette.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            palette,
            pixels,
        })
    }

    /// Decodes an indexed PNG. 1/2/4-bit images are unpacked to one index per byte.
    pub fn decode(path: &str, bytes: &[u8]) -> Result<Self> {
        let mut reader = open_reader(path, bytes)?;
        let palette = palette_from_info(path, reader.info())?;
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| image_err(path, "image too large"))?;
        let mut buf = vec![0; size];
        let out = reader
            .next_frame(&mut buf)
            .map_err(|e| image_err(path, format!("invalid PNG data: {e}")))?;
        let (w, h) = (out.width as usize, out.height as usize);
        let bits = match out.bit_depth {
            BitDepth::One => 1,
            BitDepth::Two => 2,
            BitDepth::Four => 4,
            BitDepth::Eight => 8,
            BitDepth::Sixteen => return Err(image_err(path, "16-bit indexed PNG is invalid")),
        };
        let pixels = if bits == 8 && out.line_size == w {
            buf.truncate(w * h);
            buf
        } else {
            let per_byte = 8 / bits;
            let mask = (1u8 << bits) - 1;
            let mut pixels = Vec::with_capacity(w * h);
            for row in buf.chunks(out.line_size).take(h) {
                pixels.extend((0..w).map(|x| {
                    let shift = 8 - bits * (x % per_byte + 1);
                    (row[x / per_byte] >> shift) & mask
                }));
            }
            pixels
        };
        Ok(Self {
            width: out.width,
            height: out.height,
            palette,
            pixels,
        })
    }

    /// Encodes as an 8-bit indexed PNG; `tRNS` is written only when some alpha is not opaque.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let err = |e: png::EncodingError| image_err("<encode>", e);
        {
            let mut enc = png::Encoder::new(&mut out, self.width, self.height);
            enc.set_color(ColorType::Indexed);
            enc.set_depth(BitDepth::Eight);
            enc.set_compression(png::Compression::High);
            let plte: Vec<u8> = self
                .palette
                .iter()
                .flat_map(|c| [c[0], c[1], c[2]])
                .collect();
            enc.set_palette(plte);
            if let Some(last) = self.palette.iter().rposition(|c| c[3] != u8::MAX) {
                let trns: Vec<u8> = self.palette[..=last].iter().map(|c| c[3]).collect();
                enc.set_trns(trns);
            }
            let mut writer = enc.write_header().map_err(err)?;
            writer.write_image_data(&self.pixels).map_err(err)?;
            writer.finish().map_err(err)?;
        }
        Ok(out)
    }

    /// Histogram of palette index usage.
    pub fn index_usage(&self) -> [bool; MAX_COLORS] {
        let mut used = [false; MAX_COLORS];
        for &p in &self.pixels {
            used[usize::from(p)] = true;
        }
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> IndexedImage {
        let palette = vec![
            [0, 0, 0, 255],
            [255, 0, 0, 128],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
        ];
        let pixels = (0..12).map(|i| (i % 4) as u8).collect();
        IndexedImage::new(4, 3, palette, pixels).unwrap()
    }

    #[test]
    fn roundtrip_preserves_indices_palette_and_trns() {
        let img = sample();
        let bytes = img.encode().unwrap();
        let back = IndexedImage::decode("t.png", &bytes).unwrap();
        assert_eq!(back, img);
        let header = ImageHeader::read("t.png", &bytes).unwrap();
        assert_eq!((header.width, header.height), (4, 3));
        assert_eq!(header.palette, img.palette);
    }

    #[test]
    fn unpacks_low_bit_depth() {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 5, 2);
            enc.set_color(ColorType::Indexed);
            enc.set_depth(BitDepth::Two);
            enc.set_palette(vec![0u8; 12]);
            let mut w = enc.write_header().unwrap();
            // rows: indices 0,1,2,3,1 | 3,2,1,0,2 packed 4 per byte, padded.
            w.write_image_data(&[0b00_01_10_11, 0b01_00_00_00, 0b11_10_01_00, 0b10_00_00_00])
                .unwrap();
        }
        let img = IndexedImage::decode("t.png", &out).unwrap();
        assert_eq!(img.pixels, vec![0, 1, 2, 3, 1, 3, 2, 1, 0, 2]);
        assert_eq!(img.palette.len(), 4);
    }

    #[test]
    fn rejects_truecolor() {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 1, 1);
            enc.set_color(ColorType::Rgb);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[1, 2, 3]).unwrap();
        }
        let e = IndexedImage::decode("t.png", &out).unwrap_err();
        assert!(e.to_string().contains("must be indexed"), "{e}");
    }

    #[test]
    fn new_checks_dimensions() {
        assert!(IndexedImage::new(2, 2, vec![[0; 4]], vec![0; 3]).is_err());
        assert!(IndexedImage::new(1, 1, vec![], vec![0]).is_err());
    }
}
