//! The core's questions answered in the panel itself rather than in a dialog: a confirmation, a line of text (a monthly
//! fee, a Key, an address) or one of two choices shows under the row that asked, and the action waits for the answer.
//! With the panel closed (an action from the star's menu) the caller falls back to a system dialog; closing the panel
//! cancels whatever is still waiting.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use crate::panel;

fn waiting() -> &'static Mutex<HashMap<u64, Sender<Value>>> {
    static WAITING: OnceLock<Mutex<HashMap<u64, Sender<Value>>>> = OnceLock::new();
    WAITING.get_or_init(|| Mutex::new(HashMap::new()))
}
/// The questions open that are typed into (a line of text, a form): only these keep the panel open while the user is in
/// another app copying what to type. A yes or no (断开自建 Hub？) is answered in the panel, and a click elsewhere puts the
/// panel away as ever (UX-20).
fn typing() -> &'static Mutex<HashSet<u64>> {
    static TYPING: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    TYPING.get_or_init(|| Mutex::new(HashSet::new()))
}
static NEXT: AtomicU64 = AtomicU64::new(1);
static SWIFTBAR_ASKING: AtomicBool = AtomicBool::new(false);

/// Whether a question is typed into, so the panel stays while the user copies from another app.
pub fn typed_into(question: &Value) -> bool {
    matches!(question.get("kind").and_then(Value::as_str), Some("text" | "form"))
}

/// True while the user has an inline question/form to type into open in the panel (standalone or SwiftBar mode).
/// While true, switching to another app to copy a URL, token, or password does not auto-close the panel.
pub fn active() -> bool {
    SWIFTBAR_ASKING.load(Ordering::SeqCst) || !typing().lock().expect("the question lock").is_empty()
}

pub fn set_swiftbar_asking(app: &AppHandle, asking: bool) {
    SWIFTBAR_ASKING.store(asking, Ordering::SeqCst);
    panel::sync_asking(app, active());
}

/// Asks the panel and waits for the answer: Some(answer) (null when cancelled), or None when the panel can't ask
/// (closed), so the caller shows its own dialog. Waits at most a quarter of an hour.
pub fn ask(app: &AppHandle, question: Value) -> Option<Value> {
    if !panel::visible(app) {
        return None;
    }
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let (send, receive) = channel();
    waiting().lock().expect("the question lock").insert(id, send);
    if typed_into(&question) {
        typing().lock().expect("the question lock").insert(id);
    }
    panel::sync_asking(app, active());
    let mut payload = question;
    payload["id"] = json!(id);
    if app.emit("panel-ask", payload).is_err() {
        waiting().lock().expect("the question lock").remove(&id);
        typing().lock().expect("the question lock").remove(&id);
        panel::sync_asking(app, active());
        return None;
    }
    let answer = receive.recv_timeout(Duration::from_secs(900)).unwrap_or(Value::Null);
    waiting().lock().expect("the question lock").remove(&id);
    typing().lock().expect("the question lock").remove(&id);
    panel::sync_asking(app, active());
    Some(answer)
}

/// A notice (what went wrong, what to fill in instead) shown under the row; nothing waits for it.
pub fn tell(app: &AppHandle, title: &str, detail: &str) -> bool {
    panel::visible(app)
        && app.emit("panel-ask", json!({"kind": "notice", "title": title, "detail": detail, "id": 0})).is_ok()
}

/// Every question still open is answered as cancelled (the panel closed under it).
pub fn cancel_all() {
    SWIFTBAR_ASKING.store(false, Ordering::SeqCst);
    typing().lock().expect("the question lock").clear();
    for (_, waiting) in waiting().lock().expect("the question lock").drain() {
        let _ = waiting.send(Value::Null);
    }
}

/// The panel's answer: to the action waiting here (a number), or to the SwiftBar plugin's (a string, through a file).
#[tauri::command]
pub fn answer_question(app: AppHandle, id: Value, answer: Value) {
    if let Some(id) = id.as_u64() {
        if let Some(waiting) = waiting().lock().expect("the question lock").remove(&id) {
            let _ = waiting.send(answer);
        }
    } else if let (Some(id), Some(data)) = (id.as_str(), tauri::Manager::try_state::<crate::data::Data>(&app))
        && let crate::data::Data::SwiftBar(files) = &*data
    {
        files.answer(&app, id, answer);
    }
}
