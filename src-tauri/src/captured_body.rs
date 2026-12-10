use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use base64::{engine::general_purpose::STANDARD, Engine};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::body_preview;

const PAGE_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Request,
    Response,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyPage {
    offset: u64,
    next: u64,
    total: u64,
    data: String,
    binary: bool,
    note: String,
}

impl BodyPage {
    pub fn from_bytes(bytes: &[u8], offset: u64, limit: usize, note: String, binary: bool) -> Self {
        let start = offset.min(bytes.len() as u64) as usize;
        let end = start.saturating_add(limit).min(bytes.len());
        Self::render(
            &bytes[start..end],
            start as u64,
            bytes.len() as u64,
            note,
            binary,
        )
    }

    fn render(bytes: &[u8], offset: u64, total: u64, note: String, binary: bool) -> Self {
        let text = if binary || bytes.contains(&0) {
            None
        } else {
            match std::str::from_utf8(bytes) {
                Ok(text) => Some(text),
                Err(error)
                    if error.error_len().is_none()
                        && error.valid_up_to() > 0
                        && (bytes.len() as u64) < total - offset =>
                {
                    std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
                }
                Err(_) => None,
            }
        };
        Self {
            offset,
            next: offset + text.map_or(bytes.len(), str::len) as u64,
            total,
            data: text
                .map(str::to_owned)
                .unwrap_or_else(|| STANDARD.encode(bytes)),
            binary: text.is_none(),
            note,
        }
    }
}

struct StoredBody {
    file: File,
    headers: Vec<(String, String)>,
    complete: bool,
    decoded: bool,
    decoding_note: String,
}

impl StoredBody {
    fn prepare(&mut self) -> io::Result<()> {
        if self.decoded {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(0))?;
        match body_preview::expand_file(&self.file, &self.headers, self.complete) {
            Ok(Some(decoded)) => self.file = decoded,
            Ok(None) => {}
            Err(error) => self.decoding_note = error,
        }
        self.decoded = true;
        Ok(())
    }

    fn page(&mut self, offset: u64, limit: usize) -> io::Result<BodyPage> {
        self.prepare()?;
        let total = self.file.metadata()?.len();
        let offset = offset.min(total);
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(limit as u64)
            .read_to_end(&mut bytes)?;
        let note = if !self.decoding_note.is_empty() {
            self.decoding_note.clone()
        } else if !self.complete {
            "正文传输不完整".into()
        } else {
            String::new()
        };
        Ok(BodyPage::render(
            &bytes,
            offset,
            total,
            note,
            !self.decoding_note.is_empty(),
        ))
    }

    fn contains_text(&mut self, pattern: &Regex, overlap: usize) -> io::Result<bool> {
        let mut offset = 0;
        let mut text = String::new();
        loop {
            let page = self.page(offset, PAGE_BYTES)?;
            if page.binary {
                return Ok(false);
            }
            text.push_str(&page.data);
            if pattern.is_match(&text) {
                return Ok(true);
            }
            if page.next >= page.total {
                return Ok(false);
            }
            offset = page.next;
            let mut tail = text.len().saturating_sub(overlap);
            while !text.is_char_boundary(tail) {
                tail -= 1;
            }
            text.drain(..tail);
        }
    }
}

type BodyIndex = HashMap<(u64, Section), (u64, Arc<Mutex<StoredBody>>)>;

#[derive(Default)]
pub struct CapturedBodies {
    bodies: Mutex<BodyIndex>,
}

impl CapturedBodies {
    pub fn insert(
        &self,
        id: u64,
        section: Section,
        generation: u64,
        current: &AtomicU64,
        file: File,
        headers: &[(String, String)],
        complete: bool,
    ) -> bool {
        let mut bodies = self.bodies.lock().expect("captured bodies lock");
        if current.load(Ordering::Acquire) != generation {
            return false;
        }
        let body = StoredBody {
            file,
            headers: headers.to_vec(),
            complete,
            decoded: false,
            decoding_note: String::new(),
        };
        bodies.insert((id, section), (generation, Arc::new(Mutex::new(body))));
        true
    }

    pub fn page(&self, id: u64, section: Section, offset: u64) -> Result<BodyPage, String> {
        self.page_with_limit(id, section, offset, PAGE_BYTES)
    }

    pub fn page_with_limit(
        &self,
        id: u64,
        section: Section,
        offset: u64,
        limit: usize,
    ) -> Result<BodyPage, String> {
        let body = self
            .bodies
            .lock()
            .expect("captured bodies lock")
            .get(&(id, section))
            .map(|(_, body)| Arc::clone(body))
            .ok_or_else(|| "此请求的正文已从会话中移除。".to_owned())?;
        let result = body.lock().expect("captured body lock").page(offset, limit);
        result.map_err(|error| format!("无法读取正文：{error}"))
    }

    pub fn matching_responses(&self, ids: &[u64], keyword: &str) -> Result<Vec<u64>, String> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = RegexBuilder::new(&regex::escape(keyword))
            .case_insensitive(true)
            .build()
            .map_err(|error| format!("无法搜索响应正文：{error}"))?;
        // A case-insensitive match can use up to four UTF-8 bytes per character.
        let overlap = keyword.chars().count().saturating_mul(4);
        let responses: Vec<_> = {
            let bodies = self.bodies.lock().expect("captured bodies lock");
            ids.iter()
                .filter_map(|&id| {
                    bodies
                        .get(&(id, Section::Response))
                        .map(|(_, body)| (id, Arc::clone(body)))
                })
                .collect()
        };
        let mut matches = Vec::new();
        for (id, body) in responses {
            if body
                .lock()
                .expect("captured body lock")
                .contains_text(&pattern, overlap)
                .map_err(|error| format!("无法读取响应正文：{error}"))?
            {
                matches.push(id);
            }
        }
        Ok(matches)
    }

    pub fn discard_many(&self, ids: &[u64]) {
        let mut bodies = self.bodies.lock().expect("captured bodies lock");
        for id in ids {
            bodies.remove(&(*id, Section::Response));
            bodies.remove(&(*id, Section::Request));
        }
    }

    pub fn retain_generation(&self, generation: u64) {
        self.bodies
            .lock()
            .expect("captured bodies lock")
            .retain(|_, (saved, _)| *saved >= generation);
    }
}

pub fn store_prefix(bytes: &[u8]) -> io::Result<File> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};

    #[test]
    fn searches_response_text_across_pages_after_decompression() {
        let bodies = CapturedBodies::default();
        let generation = AtomicU64::new(0);
        let suffix = "跨界 response.*READY";
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&vec![b'a'; PAGE_BYTES - 4]).unwrap();
        gzip.write_all(suffix.as_bytes()).unwrap();
        let compressed = gzip.finish().unwrap();
        for (id, section, bytes, headers) in [
            (
                1,
                Section::Response,
                compressed.as_slice(),
                vec![("content-encoding".into(), "gzip".into())],
            ),
            (2, Section::Request, suffix.as_bytes(), vec![]),
            (3, Section::Response, b"\0\xff response.*READY", vec![]),
        ] {
            assert!(bodies.insert(
                id,
                section,
                0,
                &generation,
                store_prefix(bytes).unwrap(),
                &headers,
                true
            ));
        }

        let ids = [1, 2, 3, 4];
        assert_eq!(
            bodies
                .matching_responses(&ids, "跨界 RESPONSE.*ready")
                .unwrap(),
            [1]
        );
        assert_eq!(
            bodies.matching_responses(&ids, "response.*ready").unwrap(),
            [1]
        );
        assert!(bodies
            .matching_responses(&ids, "response.ready")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn byte_pages_preserve_utf8_boundaries_and_binary_bytes() {
        let bytes = "a你好".as_bytes();
        let first = BodyPage::from_bytes(bytes, 0, 2, String::new(), false);
        assert_eq!(
            (first.next, first.data.as_str(), first.binary),
            (1, "a", false)
        );
        let second = BodyPage::from_bytes(bytes, first.next, 3, String::new(), false);
        assert_eq!(
            (second.next, second.data.as_str(), second.binary),
            (4, "你", false)
        );
        let small = BodyPage::from_bytes(bytes, first.next, 1, String::new(), false);
        assert_eq!(small.next, 2);
        assert!(small.binary);
        assert_eq!(STANDARD.decode(small.data).unwrap(), [bytes[1]]);
        let binary = BodyPage::from_bytes(&[0, 255, 1], 1, 2, String::new(), true);
        assert_eq!(binary.next, 3);
        assert!(binary.binary);
        assert_eq!(STANDARD.decode(binary.data).unwrap(), [255, 1]);
    }
}
