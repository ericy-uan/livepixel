//! One encrypted file per conversation. Only the signed-in Windows user can
//! decrypt it through DPAPI. Names and the index contain no question text.
use super::{shown, Exchange};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
#[path = "user_data.rs"]
mod user_data;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const EXT: &str = "lpchat";

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub updated: u64,
    pub turns: Vec<Exchange>,
}
#[derive(Serialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: u64,
    pub count: usize,
}

pub fn new_id() -> String {
    // No model output, filenames or prompt text in the key.
    windows::core::GUID::new().map(|g| format!("{:032x}", g.to_u128())).unwrap_or_default()
}
fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

#[derive(Clone)]
pub struct Store(PathBuf);
impl Store {
    pub fn local() -> io::Result<Self> {
        let home = std::env::var_os("LOCALAPPDATA").ok_or_else(invalid)?;
        let dir = PathBuf::from(home).join(r"LivePixel\Conversations");
        if !dir.is_absolute() {
            return Err(invalid());
        }
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
    fn file(&self, id: &str) -> io::Result<PathBuf> {
        if !valid(id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(self.0.join(format!("{id}.{EXT}")))
    }
    fn writer(&self) -> io::Result<File> {
        let f = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(self.0.join("write.lock"))?;
        f.lock()?;
        Ok(f)
    }
    pub fn read(&self, id: &str) -> io::Result<Conversation> {
        let path = self.file(id)?;
        let data = fs::symlink_metadata(&path)?;
        if !data.is_file() || data.len() > (MAX_BYTES + 8192) as u64 {
            return Err(invalid());
        }
        let plain = user_data::crypt(&fs::read(&path)?, false)?;
        let chat: Conversation = serde_json::from_slice(&plain).map_err(|_| invalid())?;
        if chat.id != id || chat.turns.is_empty() {
            return Err(invalid());
        }
        Ok(chat)
    }
    pub fn append(&self, id: &str, turn: &Exchange, first: bool) -> io::Result<()> {
        let path = self.file(id)?;
        let _exclusive = self.writer()?;
        let mut chat = match self.read(id) {
            Ok(chat) => chat,
            Err(e) if first && e.kind() == io::ErrorKind::NotFound => Conversation { id: id.into(), ..Default::default() },
            Err(e) => return Err(e),
        };
        let mut turn = turn.clone();
        turn.answer = shown(&turn.answer);
        if turn.answer.is_empty() || turn.question.trim().is_empty() || turn.failed.is_some() {
            return Err(invalid());
        }
        chat.turns.push(turn);
        chat.updated = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let bytes = serde_json::to_vec(&chat).map_err(|_| invalid())?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        user_data::replace(&path, &user_data::crypt(&bytes, true)?)
    }
    pub fn list(&self) -> io::Result<Vec<Summary>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            if path.extension() != Some(std::ffi::OsStr::new(EXT)) {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            // An unrelated, unreadable or damaged file must not hide other chats.
            let Ok(chat) = self.read(id) else { continue };
            let title = chat.turns[0].question.split_whitespace().collect::<Vec<_>>().join(" ");
            entries.push(Summary {
                id: chat.id,
                updated: chat.updated,
                title: title.chars().take(110).collect(),
                count: chat.turns.len(),
            });
        }
        entries.sort_by_key(|item| std::cmp::Reverse(item.updated));
        Ok(entries)
    }
    pub fn delete(&self, id: &str) -> io::Result<()> {
        let path = self.file(id)?;
        let _exclusive = self.writer()?;
        if !path.starts_with(&self.0) || !fs::symlink_metadata(&path)?.is_file() {
            return Err(invalid());
        }
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_conversation_survives_reopen_and_delete() {
        let id = new_id();
        assert!(valid(&id));
        let path = std::env::temp_dir().join(format!("LivePixel-chat-test-{id}"));
        fs::create_dir(&path).unwrap();
        let store = Store(path.clone());
        let turn = Exchange { question: "Unique private test question".into(), answer: "<think>discard</think>巴黎".into(), ..Default::default() };
        store.append(&id, &turn, true).unwrap();
        let raw = fs::read(store.file(&id).unwrap()).unwrap();
        assert!(!raw.windows(turn.question.len()).any(|s| s == turn.question.as_bytes()));
        let reopened = Store(path.clone());
        assert_eq!(reopened.read(&id).unwrap().turns[0].answer, "巴黎");
        reopened.append(&id, &Exchange {question: "And in English?".into(),answer: "Paris".into(), ..Default::default()}, false).unwrap();
        assert_eq!(store.list().unwrap()[0].count, 2);
        assert!(store.read("../bad").is_err() && store.delete("../bad").is_err());
        let broken = store.file(&new_id()).unwrap();
        fs::write(&broken, b"not a conversation").unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        reopened.delete(&id).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(store.append(&id, &turn, false).is_err(), "do not restore a deleted chat");
        fs::remove_file(&broken).unwrap();
        fs::remove_file(path.join("write.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }
}
