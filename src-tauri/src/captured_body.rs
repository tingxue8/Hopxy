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

    fn page(&mut self, offset: u64) -> io::Result<BodyPage> {
        self.prepare()?;
        let total = self.file.metadata()?.len();
        let offset = offset.min(total);
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(PAGE_BYTES as u64)
            .read_to_end(&mut bytes)?;
        let mut length = bytes.len();
        let text = if !self.decoding_note.is_empty() || bytes.contains(&0) {
            None
        } else {
            match std::str::from_utf8(&bytes) {
                Ok(text) => Some(text),
                Err(error) if error.error_len().is_none() && length < (total - offset) as usize => {
                    length = error.valid_up_to();
                    std::str::from_utf8(&bytes[..length]).ok()
                }
                Err(_) => None,
            }
        };
        let note = if !self.decoding_note.is_empty() {
            self.decoding_note.clone()
        } else if !self.complete {
            "正文传输不完整".into()
        } else {
            String::new()
        };
        Ok(BodyPage {
            offset,
            next: offset + length as u64,
            total,
            data: text
                .map(str::to_owned)
                .unwrap_or_else(|| STANDARD.encode(&bytes)),
            binary: text.is_none(),
            note,
        })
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
        let body = self
            .bodies
            .lock()
            .expect("captured bodies lock")
            .get(&(id, section))
            .map(|(_, body)| Arc::clone(body))
            .ok_or_else(|| "此请求的正文已从会话中移除。".to_owned())?;
        let result = body.lock().expect("captured body lock").page(offset);
        result.map_err(|error| format!("无法读取正文：{error}"))
    }

    pub fn discard(&self, id: u64) {
        self.discard_many(&[id]);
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
