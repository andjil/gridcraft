//! xrm host extension (the xrm fork, `andjil/gridcraft` branch `xrm-host`; not upstream). The
//! protocol is documented in the xrm repository (rxrmserver, `docs/craft-host-protocol.md`).
//!
//! The xrm platform frames the editor in a panel that is sandboxed without `allow-same-origin`,
//! so the editor's document and its parent both have an opaque origin. `craft-web-host`'s `Host`
//! admits only a same-origin parent, so for `?host=parent` this module brings its own transport
//! ([`Frame`]): the same messages (`ready`, `open`, `save`, `dirty`, `failed`, and `host` /
//! `saved` for the crate's contract), addressed to `"*"` when the origin is opaque and heard only
//! from the parent window itself, plus the xrm additions:
//!
//! - `gridcraft:ready` also carries `protocol` ([`PROTOCOL`]); its `version` is the app's own
//!   release, as before the crate (`appVersion` too).
//! - `gridcraft:command` (from the parent): `{ id, command, params }` runs one of the app's own
//!   commands or a bridge command (`host.save`, `host.state`); the answer is
//!   `gridcraft:result` `{ id, ok, result }` or `{ id, ok: false, error }`.
//! - `gridcraft:saved` / `gridcraft:save-failed` (from the parent): `{ name }` / `{ name, error }`.
//!
//! A same-origin parent gets the same transport with upstream's origin checks. `data-host="page"`
//! stays the crate's `Host`, without the xrm additions.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft_web_host::web::{FileData, Host, Message};
use craft_web_host::{Mode, file_name, message_type};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};

/// The protocol version announced in `ready`.
pub const PROTOCOL: u32 = 1;

/// A message from the parent that the frame handles (the app lives on the UI thread).
pub enum Inbound {
    /// `<app>:command` `{ id, command, params }`: run a command, answer with `<app>:result`.
    Command { id: JsValue, command: String, params: serde_json::Value },
    /// `<app>:saved` `{ name }`: the parent stored the file it was handed.
    Saved { name: String },
    /// `<app>:save-failed` `{ name, error }`: the parent couldn't store it.
    SaveFailed { name: String, error: String },
}

/// The connection to the hosting page: the xrm frame transport for `?host=parent`, the crate's
/// `Host` for `data-host="page"`. It has the `Host` methods the bridge calls.
pub enum Link {
    Crate(Host),
    Frame(Frame),
}

impl Link {
    /// The link for `app` running on `canvas`, or `None` when the app is not hosted (no
    /// `?host=parent` and no `data-host="page"`, no framing parent, or a parent on another origin
    /// while this document's own origin is not opaque).
    pub fn connect(app: &'static str, canvas: &web_sys::Element) -> Option<Self> {
        let window = web_sys::window()?;
        let query = window.location().search().unwrap_or_default();
        match Mode::detect(&query, canvas.get_attribute("data-host").as_deref())? {
            Mode::Parent => Frame::connect(app, window).map(Self::Frame),
            Mode::Page => Host::connect(app, canvas).map(Self::Crate),
        }
    }

    pub fn mode(&self) -> Mode {
        match self {
            Self::Crate(host) => host.mode(),
            Self::Frame(_) => Mode::Parent,
        }
    }

    /// Hear the host's messages (the crate's kinds); the xrm ones queue for [`Link::take_inbound`].
    pub fn listen(&self, handler: impl FnMut(Message) + 'static) {
        match self {
            Self::Crate(host) => host.listen(handler),
            Self::Frame(frame) => frame.listen(handler),
        }
    }

    pub fn post_ready(&self, app_version: &str, reads_files: bool) -> Result<(), String> {
        match self {
            Self::Crate(host) => host.post_ready(app_version, reads_files),
            Self::Frame(frame) => frame.post(
                "ready",
                &[("version", app_version.into()), ("appVersion", app_version.into()), ("file", reads_files.into()), ("protocol", PROTOCOL.into())],
                None,
            ),
        }
    }

    pub fn post_dirty(&self, dirty: bool) {
        match self {
            Self::Crate(host) => host.post_dirty(dirty),
            Self::Frame(frame) => {
                if frame.dirty.get() != Some(dirty) {
                    frame.dirty.set(Some(dirty));
                    if frame.post("dirty", &[("dirty", dirty.into())], None).is_err() {
                        frame.dirty.set(None);
                    }
                }
            }
        }
    }

    // GridCraft posts its saves through its own `SaveTarget` (it adds `export`).
    #[allow(dead_code)]
    pub fn post_save(&self, name: &str, bytes: &[u8], id: Option<&str>, save_as: bool) -> Result<(), String> {
        match self {
            Self::Crate(host) => host.post_save(name, bytes, id, save_as),
            Self::Frame(frame) => {
                let buffer = js_sys::Uint8Array::from(bytes).buffer();
                let mut fields =
                    vec![("name", JsValue::from(file_name(Some(name), "document"))), ("bytes", buffer.clone().into()), ("saveAs", save_as.into())];
                if let Some(id) = id {
                    fields.push(("id", id.into()));
                }
                frame.post("save", &fields, Some(&buffer))
            }
        }
    }

    pub fn post_failed(&self, error: &str, id: Option<&str>) -> Result<(), String> {
        match self {
            Self::Crate(host) => host.post_failed(error, id),
            Self::Frame(frame) => {
                let mut fields = vec![("error", JsValue::from(error))];
                if let Some(id) = id {
                    fields.push(("id", id.into()));
                }
                frame.post("failed", &fields, None)
            }
        }
    }

    /// The parent's commands and save confirmations since the last call.
    pub fn take_inbound(&self) -> Vec<Inbound> {
        match self {
            Self::Crate(_) => Vec::new(),
            Self::Frame(frame) => std::mem::take(&mut *frame.inbound.borrow_mut()),
        }
    }

    /// Called when an xrm message arrives, so the frame that handles it runs.
    pub fn set_wake(&self, wake: impl Fn() + 'static) {
        if let Self::Frame(frame) = self {
            *frame.wake.borrow_mut() = Some(Rc::new(wake));
        }
    }

    /// Answer a `command` with `<app>:result`.
    pub fn post_result(&self, id: &JsValue, result: Result<serde_json::Value, String>) {
        let Self::Frame(frame) = self else { return };
        let fields: Vec<(&str, JsValue)> = match result {
            Ok(value) => vec![("id", id.clone()), ("ok", true.into()), ("result", to_js(&value))],
            Err(error) => vec![("id", id.clone()), ("ok", false.into()), ("error", error.as_str().into())],
        };
        if let Err(e) = frame.post("result", &fields, None) {
            log::error!("couldn't answer the page's command: {e}");
        }
    }
}

/// The `postMessage` target for this document's parent: `"*"` when this document's origin is
/// opaque (a sandboxed frame without `allow-same-origin`; a message to an opaque window must be
/// addressed to `"*"`, and the listener then knows the parent only as the window it is), else the
/// document's own origin. `None` for an opaque `location` origin that isn't a sandbox (`file://`).
pub fn target_origin(window: &web_sys::Window) -> Option<String> {
    if window.origin() == "null" {
        return Some("*".to_string());
    }
    let origin = window.location().origin().ok()?;
    (origin != "null").then_some(origin)
}

/// The wake an xrm message calls, shared with the listener.
type Wake = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// `?host=parent`: the framing parent window, same-origin or (sandboxed) opaque.
pub struct Frame {
    app: &'static str,
    window: web_sys::Window,
    parent: web_sys::Window,
    /// `"*"` for an opaque origin, else this document's origin.
    origin: String,
    dirty: Cell<Option<bool>>,
    inbound: Rc<RefCell<Vec<Inbound>>>,
    wake: Wake,
}

impl Frame {
    fn connect(app: &'static str, window: web_sys::Window) -> Option<Self> {
        let parent = window.parent().ok().flatten()?;
        if js_sys::Object::is(&parent, &window) {
            return None;
        }
        let origin = target_origin(&window)?;
        // A same-origin frame keeps upstream's check; reading another origin's location throws.
        if origin != "*" && parent.location().origin().ok()? != origin {
            return None;
        }
        Some(Self { app, window, parent, origin, dirty: Cell::new(None), inbound: Rc::default(), wake: Rc::default() })
    }

    fn listen(&self, mut handler: impl FnMut(Message) + 'static) {
        let (app, parent, origin) = (self.app, self.parent.clone(), self.origin.clone());
        let (inbound, wake) = (self.inbound.clone(), self.wake.clone());
        let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
            if (origin != "*" && event.origin() != origin) || !event.source().is_some_and(|s| js_sys::Object::is(&s, &parent)) {
                return;
            }
            let data = event.data();
            let Some(kind) = string(&data, "type").and_then(|t| t.strip_prefix(app).and_then(|k| k.strip_prefix(':')).map(str::to_string)) else {
                return;
            };
            let xrm = match kind.as_str() {
                "open" => {
                    if let Some(file) = file_data(&data) {
                        handler(Message::Open { name: file_name(string(&data, "name").as_deref(), "document"), data: file });
                    }
                    None
                }
                "host" => {
                    handler(Message::Host {
                        version: string(&data, "version").unwrap_or_else(|| craft_web_host::VERSION.to_string()),
                        handoff: get(&data, "handoff").as_bool() == Some(true),
                    });
                    None
                }
                "saved" => {
                    if let Some(id) = string(&data, "id") {
                        handler(Message::Saved { id });
                    }
                    Some(Inbound::Saved { name: string(&data, "name").unwrap_or_default() })
                }
                "save-failed" => {
                    Some(Inbound::SaveFailed { name: string(&data, "name").unwrap_or_default(), error: string(&data, "error").unwrap_or_default() })
                }
                "command" => string(&data, "command").map(|command| Inbound::Command {
                    id: get(&data, "id"),
                    command,
                    params: json_field(&data, "params").unwrap_or_else(|| serde_json::json!({})),
                }),
                _ => None,
            };
            if let Some(message) = xrm {
                inbound.borrow_mut().push(message);
                let wake = wake.borrow().clone();
                if let Some(wake) = wake {
                    wake();
                }
            }
        });
        if self.window.add_event_listener_with_callback("message", on_message.as_ref().unchecked_ref()).is_ok() {
            // The listener lives as long as the page.
            on_message.forget();
        }
    }

    fn post(&self, kind: &str, fields: &[(&str, JsValue)], transfer: Option<&js_sys::ArrayBuffer>) -> Result<(), String> {
        let message = js_sys::Object::new();
        let kind = message_type(self.app, kind);
        for (key, value) in std::iter::once(("type", JsValue::from(kind.as_str()))).chain(fields.iter().cloned()) {
            js_sys::Reflect::set(&message, &JsValue::from_str(key), &value).map_err(|_| "couldn't build the message".to_string())?;
        }
        match transfer {
            Some(buffer) => self.parent.post_message_with_transfer(&message, &self.origin, &js_sys::Array::of1(buffer)),
            None => self.parent.post_message(&message, &self.origin),
        }
        .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))
    }
}

/// `file` (a `Blob`) or `bytes` (an `ArrayBuffer` or `Uint8Array`), not copied.
fn file_data(data: &JsValue) -> Option<FileData> {
    let file = get(data, "file");
    if let Some(blob) = file.dyn_ref::<web_sys::Blob>() {
        return Some(FileData::Blob(blob.clone()));
    }
    let bytes = get(data, "bytes");
    if let Some(array) = bytes.dyn_ref::<js_sys::Uint8Array>() {
        Some(FileData::Bytes(array.clone()))
    } else if bytes.is_instance_of::<js_sys::ArrayBuffer>() {
        Some(FileData::Bytes(js_sys::Uint8Array::new(&bytes)))
    } else {
        None
    }
}

fn get(data: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(data, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn string(data: &JsValue, key: &str) -> Option<String> {
    get(data, key).as_string()
}

/// A JSON field of a message as serde JSON (through `JSON.stringify`; absent or null → `None`).
fn json_field(data: &JsValue, key: &str) -> Option<serde_json::Value> {
    let value = get(data, key);
    if value.is_undefined() || value.is_null() {
        return None;
    }
    let text: String = js_sys::JSON::stringify(&value).ok()?.into();
    serde_json::from_str(&text).ok()
}

/// serde JSON as a JavaScript value (`null` when it can't be converted).
fn to_js(value: &serde_json::Value) -> JsValue {
    js_sys::JSON::parse(&value.to_string()).unwrap_or(JsValue::NULL)
}
