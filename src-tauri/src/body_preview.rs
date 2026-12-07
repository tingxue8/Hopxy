use std::{
    borrow::Cow,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};

pub const LIMIT: usize = 64 * 1024;
const MAX_ENCODINGS: usize = 4;

pub struct Decoded<'a> {
    pub bytes: Cow<'a, [u8]>,
    pub truncated: bool,
}

pub fn decode<'a>(
    prefix: &'a [u8],
    headers: &[(String, String)],
    truncated: bool,
    complete: bool,
) -> Result<Decoded<'a>, String> {
    let mut decoded = Decoded {
        bytes: Cow::Borrowed(prefix),
        truncated,
    };
    if prefix.is_empty() {
        return Ok(decoded);
    }
    for encoding in encodings(headers)?.into_iter().rev() {
        let reader = decoder(decoded.bytes.as_ref(), encoding)?;
        let mut bytes = Vec::new();
        let result = reader.take((LIMIT + 1) as u64).read_to_end(&mut bytes);
        if result.is_err() {
            if !decoded.truncated && complete {
                return Err(decode_error(encoding));
            }
            if bytes.is_empty() {
                return Err(format!("压缩正文不完整，暂时无法预览（{encoding}）"));
            }
        }
        decoded.truncated |= bytes.len() > LIMIT;
        bytes.truncate(LIMIT);
        decoded.bytes = Cow::Owned(bytes);
    }
    Ok(decoded)
}

fn encodings(headers: &[(String, String)]) -> Result<Vec<&str>, String> {
    let encodings: Vec<_> = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
        .flat_map(|(_, value)| value.split(','))
        .map(str::trim)
        .filter(|encoding| !encoding.is_empty() && !encoding.eq_ignore_ascii_case("identity"))
        .take(MAX_ENCODINGS + 1)
        .collect();
    if encodings.len() > MAX_ENCODINGS {
        return Err("正文压缩层数过多，无法预览。".into());
    }
    Ok(encodings)
}

fn decoder<'a>(mut input: impl BufRead + 'a, encoding: &str) -> Result<Box<dyn Read + 'a>, String> {
    Ok(match encoding.to_ascii_lowercase().as_str() {
        "gzip" | "x-gzip" => Box::new(MultiGzDecoder::new(input)),
        "br" => Box::new(brotli::Decompressor::new(input, 4096)),
        "deflate" if has_zlib_header(input.fill_buf().map_err(|_| decode_error(encoding))?) => {
            Box::new(ZlibDecoder::new(input))
        }
        "deflate" => Box::new(DeflateDecoder::new(input)),
        "zstd" => Box::new(zstd_reader(input).map_err(|_| decode_error(encoding))?),
        _ => return Err(format!("暂不支持此正文编码（{encoding}）")),
    })
}

pub fn expand_file(
    input: &File,
    headers: &[(String, String)],
    complete: bool,
) -> Result<Option<File>, String> {
    let mut expanded = None;
    for encoding in encodings(headers)?.into_iter().rev() {
        let mut next =
            tempfile::tempfile().map_err(|error| format!("无法暂存解压后的正文：{error}"))?;
        let mut reader = decoder(BufReader::new(expanded.as_ref().unwrap_or(input)), encoding)?;
        if let Err(error) = io::copy(&mut reader, &mut next) {
            let has_partial = next.metadata().is_ok_and(|data| data.len() > 0);
            if error.kind() != io::ErrorKind::UnexpectedEof || complete || !has_partial {
                return Err(format!("{}：{error}", decode_error(encoding)));
            }
        }
        drop(reader);
        next.seek(SeekFrom::Start(0))
            .map_err(|error| format!("无法读取解压后的正文：{error}"))?;
        expanded = Some(next);
    }
    Ok(expanded)
}

fn has_zlib_header(input: &[u8]) -> bool {
    let [first, second, ..] = input else {
        return false;
    };
    first & 0x0f == 8 && first >> 4 <= 7 && u16::from_be_bytes([*first, *second]).is_multiple_of(31)
}

fn zstd_reader<R: BufRead>(input: R) -> io::Result<impl Read> {
    let mut reader = zstd::stream::read::Decoder::with_buffer(input)?;
    reader.window_log_max(23)?;
    Ok(reader)
}

fn decode_error(encoding: &str) -> String {
    format!("无法解压响应正文（{encoding}）")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{
        write::{DeflateEncoder, GzEncoder, ZlibEncoder},
        Compression,
    };
    use std::io::Write;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decodes_modern_http_content_encodings_and_stacked_codings() {
        let data = br#"{"ready":true}"#;
        let mut br = brotli::CompressorWriter::new(Vec::new(), 4096, 4, 20);
        br.write_all(data).unwrap();
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(data).unwrap();
        let mut raw_deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        raw_deflate.write_all(data).unwrap();
        let frames = [
            ("gzip", gzip(data)),
            ("br", br.into_inner()),
            ("deflate", zlib.finish().unwrap()),
            ("deflate", raw_deflate.finish().unwrap()),
            ("zstd", zstd::stream::encode_all(&data[..], 1).unwrap()),
            (
                "GZIP, zstd",
                zstd::stream::encode_all(gzip(data).as_slice(), 1).unwrap(),
            ),
        ];
        for (encoding, bytes) in frames {
            let result = decode(
                &bytes,
                &[("content-encoding".into(), encoding.into())],
                false,
                true,
            )
            .unwrap();
            assert_eq!(result.bytes.as_ref(), data, "{encoding}");
            assert!(!result.truncated);
        }
    }

    #[test]
    fn caps_expanded_bodies_and_reports_invalid_or_missing_content() {
        let headers = [("content-encoding".into(), "gzip".into())];
        let compressed = gzip(&vec![b'x'; LIMIT * 4]);
        let decoded = decode(&compressed, &headers, false, true).unwrap();
        assert!(decoded.truncated);
        assert_eq!(decoded.bytes.len(), LIMIT);

        let mut damaged = gzip(b"corrupted gzip");
        let checksum_offset = damaged.len() - 8;
        damaged[checksum_offset] ^= 0xff;
        assert!(decode(&damaged, &headers, false, true).is_err());
        let empty = decode(&[], &headers, false, true).unwrap();
        assert!(empty.bytes.is_empty());
        assert!(!empty.truncated);
    }
}
