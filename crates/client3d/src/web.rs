//! Puente con el navegador: WebSocket con el servidor y la interfaz en HTML.
//!
//! La interfaz (barra de herramientas, panel, avisos) es HTML + CSS (`web/theme.css`),
//! así que su aspecto se cambia sin tocar código. Bevy solo dibuja el mundo 3D.

use protocol::{decode, encode, ClientMsg, ServerMsg};
use std::cell::RefCell;
use std::collections::VecDeque;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, HtmlElement, MessageEvent, MouseEvent, WebSocket};

thread_local! {
    static WS: RefCell<Option<WebSocket>> = const { RefCell::new(None) };
    static INBOX: RefCell<VecDeque<ServerMsg>> = const { RefCell::new(VecDeque::new()) };
    /// Clics en la interfaz HTML: ("tool", nombre) o ("city", hex).
    static UI_EVENTS: RefCell<VecDeque<(String, String)>> = const { RefCell::new(VecDeque::new()) };
    static CATALOG_TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    static CONNECTED: RefCell<bool> = const { RefCell::new(false) };
}

fn window() -> web_sys::Window {
    web_sys::window().expect("window")
}

pub fn now_ms() -> f64 {
    window().performance().map(|p| p.now()).unwrap_or(0.0)
}

/// Lo que va tras `#` en la dirección (sin la almohadilla).
pub fn location_hash() -> String {
    window()
        .location()
        .hash()
        .unwrap_or_default()
        .trim_start_matches('#')
        .to_string()
}

pub fn el(id: &str) -> Option<HtmlElement> {
    window()
        .document()?
        .get_element_by_id(id)?
        .dyn_into::<HtmlElement>()
        .ok()
}

pub fn set_html(id: &str, html: &str) {
    if let Some(e) = el(id) {
        e.set_inner_html(html);
    }
}

pub fn set_style(id: &str, prop: &str, value: &str) {
    if let Some(e) = el(id) {
        let _ = e.style().set_property(prop, value);
    }
}

pub fn set_visible(id: &str, on: bool) {
    if let Some(e) = el(id) {
        let _ = e
            .style()
            .set_property("display", if on { "" } else { "none" });
    }
}

/// Coloca un elemento (por ejemplo el globo con el coste) junto al ratón.
pub fn place(id: &str, x: f32, y: f32) {
    if let Some(e) = el(id) {
        let _ = e.style().set_property("left", &format!("{}px", x + 16.0));
        let _ = e.style().set_property("top", &format!("{}px", y + 16.0));
    }
}

/// Pone o quita una clase en `<body>` (la hoja de estilos decide qué cambia).
pub fn body_class(name: &str, on: bool) {
    if let Some(b) = window().document().and_then(|d| d.body()) {
        let _ = b.class_list().toggle_with_force(name, on);
    }
}

/// Texto escrito en un `<input>`.
pub fn input_value(id: &str) -> String {
    window()
        .document()
        .and_then(|d| d.get_element_by_id(id))
        .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|i| i.value())
        .unwrap_or_default()
}

/// Almacenamiento del navegador (sobrevive a recargar la página).
pub fn stored(key: &str) -> Option<String> {
    window().local_storage().ok()??.get_item(key).ok()?
}

pub fn store(key: &str, value: Option<&str>) {
    if let Ok(Some(s)) = window().local_storage() {
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}

pub fn send(m: &ClientMsg) {
    WS.with(|w| {
        if let Some(ws) = &*w.borrow() {
            let _ = ws.send_with_u8_array(&encode(m));
        }
    });
}

pub fn take_messages() -> Vec<ServerMsg> {
    INBOX.with(|q| q.borrow_mut().drain(..).collect())
}

pub fn take_ui_events() -> Vec<(String, String)> {
    UI_EVENTS.with(|q| q.borrow_mut().drain(..).collect())
}

pub fn take_catalog() -> Option<String> {
    CATALOG_TEXT.with(|c| c.borrow_mut().take())
}

pub fn connected() -> bool {
    CONNECTED.with(|c| *c.borrow())
}

/// Marca el botón activo de un grupo (`data-tool` o `data-hex`).
pub fn mark_active(container: &str, attr: &str, value: &str) {
    let Some(c) = el(container) else { return };
    let Ok(list) = c.query_selector_all(&format!("[{attr}]")) else {
        return;
    };
    for i in 0..list.length() {
        if let Some(e) = list
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        {
            let on = e.get_attribute(attr).as_deref() == Some(value);
            let _ = e.class_list().toggle_with_force("on", on);
        }
    }
}

pub fn start() -> Result<(), JsValue> {
    let loc = window().location();
    let proto = if loc.protocol()? == "https:" {
        "wss"
    } else {
        "ws"
    };
    // Relativo a la página, para poder publicar el juego bajo una subruta.
    let path = loc.pathname()?;
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    let ws = WebSocket::new(&format!("{}://{}{}/ws", proto, loc.host()?, dir))?;
    ws.set_binary_type(BinaryType::Arraybuffer);
    {
        let cb = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            if let Ok(buf) = e.data().dyn_into::<js_sys::ArrayBuffer>() {
                let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                if let Some(m) = decode::<ServerMsg>(&bytes) {
                    INBOX.with(|q| q.borrow_mut().push_back(m));
                }
            }
        });
        ws.set_onmessage(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    {
        let cb = Closure::<dyn FnMut()>::new(move || CONNECTED.with(|c| *c.borrow_mut() = true));
        ws.set_onopen(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    {
        let cb = Closure::<dyn FnMut()>::new(move || {
            CONNECTED.with(|c| *c.borrow_mut() = false);
            set_html("status", "Conexión perdida con el servidor");
        });
        ws.set_onclose(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    WS.with(|w| *w.borrow_mut() = Some(ws));

    // Clics en botones con data-tool o data-hex (delegación de eventos).
    let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
        let mut node: Option<web_sys::Element> = e.target().and_then(|t| t.dyn_into().ok());
        while let Some(x) = node {
            for attr in ["data-tool", "data-hex", "data-act"] {
                if let Some(v) = x.get_attribute(attr) {
                    let kind = match attr {
                        "data-tool" => "tool",
                        "data-hex" => "city",
                        _ => "act",
                    };
                    UI_EVENTS.with(|q| q.borrow_mut().push_back((kind.into(), v)));
                    // Devolver el teclado al juego (si no, el botón se queda el foco y
                    // dejan de funcionar los atajos).
                    if let Some(c) = el("game") {
                        let _ = c.focus();
                    }
                    return;
                }
            }
            node = x.parent_element();
        }
    });
    window()
        .document()
        .unwrap()
        .add_event_listener_with_callback("click", cb.as_ref().unchecked_ref())?;
    cb.forget();

    // Catálogo de arte: se lee del servidor para poder cambiarlo sin recompilar.
    wasm_bindgen_futures::spawn_local(async {
        let text = async {
            let resp = wasm_bindgen_futures::JsFuture::from(
                window().fetch_with_str("assets/catalog.json"),
            )
            .await
            .ok()?;
            let resp: web_sys::Response = resp.dyn_into().ok()?;
            if !resp.ok() {
                return None;
            }
            let t = wasm_bindgen_futures::JsFuture::from(resp.text().ok()?)
                .await
                .ok()?;
            t.as_string()
        }
        .await;
        let text = text.unwrap_or_else(|| crate::catalog::DEFAULT.to_string());
        CATALOG_TEXT.with(|c| *c.borrow_mut() = Some(text));
    });
    Ok(())
}
