//! Chat bridge for the offline LivePixel WebView. Messages cross the existing
//! window event loop. Neither model output nor prompts are evaluated as HTML.
use crate::{answers::{history::Store, Cancel, Chat, Part}, EVENT};
use serde_json::{json, Value};
use std::sync::mpsc;
use windows::Win32::{Foundation::{HWND, LPARAM, WPARAM}, UI::WindowsAndMessaging::PostMessageW};

pub struct Bridge {
    running: Option<(String, Cancel)>,
    tx: mpsc::Sender<Value>,
    rx: mpsc::Receiver<Value>,
}

impl Default for Bridge {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { running: None, tx, rx }
    }
}

impl Bridge {
    pub fn take(&mut self) -> Vec<Value> {
        let mut events = Vec::new();
        for event in self.rx.try_iter() {
            if event["event"] == "models" {
                events.push(event);
                continue;
            }
            if self.running.as_ref().is_some_and(|(id, _)| event["run"] == *id) {
                if event["done"] == true {
                    self.running.take();
                }
                events.push(event);
            }
        }
        events
    }

    pub fn handle(&mut self, h: HWND, req: &Value) -> Result<Value, String> {
        if req["action"] == "source" {
            let url = req["url"].as_str().unwrap_or_default();
            if !crate::answers::context::safe_link(url) || !livepixel_platform::util::open(url) {
                return Err("Could not open this source.".into());
            }
            return Ok(Value::Null);
        }
        if req["action"] == "models" {
            let tx = self.tx.clone();
            let window = h.0 as isize;
            std::thread::Builder::new().name("LivePixel models".into()).spawn(move || {
                let event = match crate::answers::installed_models() {
                    Ok(models) => json!({"event":"models","tasks":crate::answers::for_tasks(&models),"models":models}),
                    Err(e) => json!({"event":"models","error":e}),
                };
                if tx.send(event).is_ok() {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(window as *mut _)), EVENT, WPARAM(2), LPARAM(0));
                    }
                }
            }).map_err(|_| "Could not list local models.")?;
            return Ok(Value::Null);
        }
        let store = Store::local().map_err(|_| "The conversations folder is unavailable.")?;
        let id = req["thread"].as_str().unwrap_or_default();
        match req["action"].as_str().unwrap_or_default() {
            "list" => Ok(json!(store.list().map_err(|_| "Could not read saved conversations.")?)),
            "read" => Ok(json!(store.read(id).map_err(|_| "Conversation unavailable. Refresh the list.")?)),
            "delete" => {
                if self.running.is_some() {
                    return Err("Wait for the answer to finish, or stop it before deleting a conversation.".into());
                }
                store.delete(id).map_err(|_| "Could not delete this conversation.")?;
                Ok(Value::Null)
            }
            "stop" => {
                if let Some((_, cancel)) = self.running.take() {
                    cancel.stop();
                }
                Ok(Value::Null)
            }
            "send" => {
                if self.running.is_some() {
                    return Err("An answer is already in progress.".into());
                }
                let prefs = livepixel::Prefs::load();
                if !prefs.ask_ai {
                    return Err("Enable local answers in Start menu settings first.".into());
                }
                let q = req["question"].as_str().unwrap_or_default().trim();
                if q.is_empty() || q.chars().count() > 6000 {
                    return Err("Enter a question of up to 6,000 characters.".into());
                }
                let mut chat = Chat::default();
                if !id.is_empty() {
                    let saved = store.read(id).map_err(|_| "Conversation unavailable. Refresh the list.")?;
                    chat.id = saved.id;
                    chat.exchanges = saved.turns;
                }
                let (n, messages) = chat.ask(q);
                let job = chat.generation(prefs.ai_model, messages, prefs.ai_web);
                let thread = chat.id;
                let run = n.to_string();
                let response = json!({"thread":thread,"run":run});
                let tx = self.tx.clone();
                let window = h.0 as isize;
                let token = run.clone();
                std::thread::Builder::new().name("LivePixel answer".into()).spawn(move || {
                    job.run(|part| {
                        let mut message = json!({"event":"answer","thread":thread,"run":token});
                        match part {
                            Part::Loading(percent) => message["loading"] = json!(percent),
                            Part::Plan(_) => return,
                            Part::Model(name) => message["model"] = json!(name),
                            Part::References(r) => message["references"] = json!(r),
                            Part::Text(s) => message["text"] = json!(s),
                            Part::Measured(m) => message["timing"] = json!(m),
                            Part::Done => message["done"] = json!(true),
                            Part::Failed(s) => {
                                message["error"] = json!(s);
                                message["done"] = json!(true);
                            }
                        }
                        if tx.send(message).is_ok() {
                            unsafe {
                                let _ = PostMessageW(Some(HWND(window as *mut _)), EVENT, WPARAM(2), LPARAM(0));
                            }
                        }
                    });
                }).map_err(|_| "Could not start the answer worker.")?;
                self.running = Some((run, chat.cancel));
                Ok(response)
            }
            _ => Err("Unknown conversation action.".into()),
        }
    }
}
