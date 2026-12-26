//! What a mod asks of this client, as `mod:game.request` asks the running game.
//!
//! A mod dispatches `mod:client.request` with a JSON object: `op`, the fields of that operation and an `id` of its
//! choice. The window works the requests off once a frame and answers with the hook `client.reply` (`to`, `id`, `op`
//! and `result` or `error`). Mods that hook `client.sounds` hear the names of the window's sounds before they play and
//! may change the list.
//!
//! Operations: `state` (window, pointer, gamepad, open panels), `text` (the words of a string `key` in the player's
//! language), `sound` (plays a `name` of sounds.txt), `print` (a line of `text` in the message log) and `copy` (`text`
//! to the clipboard). What the clipboard holds is the player's own business and cannot be asked for.

use std::sync::{Mutex, PoisonError};

use d2_mod::{HookFlow, HookRegistry, Phase, SerializedHookOutcome};
use serde_json::{Map, Value, json};

pub const REQUEST_HOOK: &str = "mod:client.request";
pub const REPLY_HOOK: &str = "client.reply";
pub const SOUNDS_HOOK: &str = "client.sounds";
const HOST: &str = "d2r-client.services";
/// Requests one frame takes; later ones are refused at once.
const MAX_REQUESTS: usize = 1024;
const MAX_SOUNDS: usize = 64;
const MAX_TEXT: usize = 4096;

type Request = (Option<String>, Map<String, Value>);
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

/// What the window knows this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now {
    pub size: [u32; 2],
    pub pointer: [f32; 2],
    pub focused: bool,
    pub gamepad: bool,
    pub panel_open: bool,
}

/// What the answers do to the window.
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub sounds: Vec<String>,
    pub lines: Vec<String>,
}

pub fn offer(hooks: &HookRegistry) {
    if hooks.has_hooks(REQUEST_HOOK) {
        return;
    }
    hooks.register_serialized(REQUEST_HOOK, HOST, Phase::Replace, 0, |bytes| {
        let Ok(Value::Object(body)) = serde_json::from_slice(bytes) else { return Err("a request is a JSON object".into()) };
        let from = d2_mod::hooks::current_dispatch_caller().map(|id| id.as_str().to_owned());
        let mut requests = REQUESTS.lock().unwrap_or_else(PoisonError::into_inner);
        if requests.len() >= MAX_REQUESTS {
            return Err(format!("more than {MAX_REQUESTS} requests in one frame"));
        }
        requests.push((from, body));
        Ok(SerializedHookOutcome::Unchanged(HookFlow::Continue))
    });
}

fn answer(body: &Map<String, Value>, now: &Now, text: &dyn Fn(&str) -> Option<String>, copy: &dyn Fn(&str) -> Result<(), String>, done: &mut Done) -> Result<Value, String> {
    let word = |key: &str| {
        let word = body.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} is a text"))?;
        if word.len() > MAX_TEXT { Err(format!("{key} is longer than {MAX_TEXT} bytes")) } else { Ok(word) }
    };
    match body.get("op").and_then(Value::as_str) {
        Some("state") => Ok(json!({
            "width": now.size[0], "height": now.size[1], "pointer": now.pointer, "focused": now.focused, "gamepad": now.gamepad, "panel_open": now.panel_open,
        })),
        Some("text") => text(word("key")?).map(Value::from).ok_or_else(|| "no such string".into()),
        Some("sound") => {
            if done.sounds.len() >= MAX_SOUNDS {
                return Err(format!("more than {MAX_SOUNDS} sounds in one frame"));
            }
            done.sounds.push(word("name")?.to_owned());
            Ok(Value::Null)
        }
        Some("print") => {
            done.lines.push(word("text")?.chars().filter(|c| !c.is_control()).collect());
            Ok(Value::Null)
        }
        Some("copy") => copy(word("text")?).map(|()| Value::Null),
        op => Err(format!("no operation {}", op.unwrap_or("without a name"))),
    }
}

/// Works off what the mods asked for since the last frame and tells each what came of it.
pub fn frame(hooks: &HookRegistry, now: &Now, text: impl Fn(&str) -> Option<String>, copy: impl Fn(&str) -> Result<(), String>) -> Done {
    let mut done = Done::default();
    // Asking again in the answer waits for the next frame.
    let requests = std::mem::take(&mut *REQUESTS.lock().unwrap_or_else(PoisonError::into_inner));
    for (from, body) in requests {
        let mut reply = json!({ "to": from, "id": body.get("id"), "op": body.get("op") });
        match answer(&body, now, &text, &copy, &mut done) {
            Ok(result) => reply["result"] = result,
            Err(error) => reply["error"] = Value::from(error),
        }
        log(hooks, REPLY_HOOK, &mut reply);
    }
    done
}

/// Lets the mods hear and change the sounds of this frame.
pub fn sounds(hooks: &HookRegistry, names: &mut Vec<String>) {
    if names.is_empty() || !hooks.has_hooks(SOUNDS_HOOK) {
        return;
    }
    let mut said = json!({ "names": names });
    let cancelled = log(hooks, SOUNDS_HOOK, &mut said);
    if cancelled {
        names.clear();
    } else if let Some(list) = said["names"].as_array() {
        *names = list.iter().filter_map(Value::as_str).take(MAX_SOUNDS).map(str::to_owned).collect();
    }
}

fn log(hooks: &HookRegistry, hook: &str, payload: &mut Value) -> bool {
    let report = hooks.dispatch_json(hook, payload);
    for error in &report.errors {
        eprintln!("mod hook error in {hook}: {error:?}");
    }
    report.cancelled
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_mod_asks_and_is_answered_once_a_frame() {
        let hooks = Arc::new(HookRegistry::new());
        offer(&hooks);
        offer(&hooks);
        let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
        let to = Arc::clone(&heard);
        hooks.register_serialized(REPLY_HOOK, "asker", Phase::After, 0, move |bytes| {
            to.lock().unwrap().push(serde_json::from_slice(bytes).unwrap());
            Ok(SerializedHookOutcome::Unchanged(HookFlow::Continue))
        });
        for ask in [
            json!({"id": 1, "op": "state"}), json!({"id": 2, "op": "text", "key": "Yes"}), json!({"id": 3, "op": "text", "key": "?"}),
            json!({"id": 4, "op": "sound", "name": "cursor_button_click"}), json!({"id": 5, "op": "print", "text": "a\nb"}), json!({"id": 6, "op": "paste"}),
        ] {
            assert!(hooks.dispatch_json(REQUEST_HOOK, &mut ask.clone()).errors.is_empty());
        }
        let now = Now { size: [1920, 1080], focused: true, ..Now::default() };
        let text = |key: &str| (key == "Yes").then(|| "Ja".to_owned());
        let done = frame(&hooks, &now, text, |_| Ok(()));
        assert_eq!(done, Done { sounds: vec!["cursor_button_click".into()], lines: vec!["ab".into()] });
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(heard.iter().map(|r| r["id"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
        assert_eq!((&heard[0]["result"]["width"], &heard[1]["result"]), (&json!(1920), &json!("Ja")));
        assert!(heard[2]["error"].is_string() && heard[5]["error"].is_string());
        assert_eq!(frame(&hooks, &now, text, |_| Ok(())), Done::default());

        hooks.register_serialized(SOUNDS_HOOK, "changer", Phase::Before, 0, |bytes| {
            assert!(bytes.windows(4).any(|w| w == b"loud"));
            Ok(SerializedHookOutcome::Mutated { payload_json: br#"{"names":["soft"]}"#.to_vec(), flow: HookFlow::Continue })
        });
        let mut names = vec!["loud".to_owned()];
        sounds(&hooks, &mut names);
        assert_eq!(names, ["soft"]);
    }
}
