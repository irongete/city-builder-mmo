//! Cliente web (Rust → wasm). Réplica de solo lectura de la ciudad que se mira:
//! recibe el plano y los viajes del servidor y anima a los ciudadanos interpolando su
//! ruta, sin que el servidor tenga que enviar posiciones fotograma a fotograma.
//!
//! Dibujo con Canvas 2D por ahora; el diseño prevé wgpu más adelante.

use protocol::{decode, encode, kind, CityInfo, CityStats, ClientMsg, Edge, Lot, ServerMsg, Trip};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    BinaryType, CanvasRenderingContext2d, HtmlCanvasElement, HtmlElement, MessageEvent, MouseEvent,
    WebSocket, WheelEvent,
};

const KIND_COLORS: [&str; 4] = ["#3f8f5a", "#3b82c4", "#7d8590", "#d4a72c"];
const KIND_NAMES: [&str; 4] = ["Viviendas", "Comercio", "Oficinas e industria", "Colegios"];
const DOT_COLORS: [&str; 6] = [
    "#ffd166", "#ef476f", "#f8f9fa", "#06d6a0", "#ff9f1c", "#c77dff",
];

struct Layout {
    size: f32,
    gateway: u32,
    nodes: Vec<[f32; 2]>,
    edges: Vec<Edge>,
    lots: Vec<Lot>,
    version: u32,
}

fn set_at<T: Clone>(v: &mut Vec<T>, i: u32, x: T) {
    let i = i as usize;
    if i >= v.len() {
        v.resize(i + 1, x.clone());
    }
    v[i] = x;
}

struct App {
    ws: WebSocket,
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    hud: HtmlElement,
    cities_el: HtmlElement,
    cities: Vec<CityInfo>,
    layouts: HashMap<u32, Layout>,
    watching: Option<u32>,
    trips: Vec<Trip>,
    server_time: f64,
    clock_at_ms: f64,
    speed: f64,
    stats: Vec<CityStats>,
    cam_x: f64,
    cam_y: f64,
    scale: f64,
    drag: Option<(f64, f64)>,
    last_hud_ms: f64,
    fitted: bool,
}

fn window() -> web_sys::Window {
    web_sys::window().expect("window")
}

fn now_ms() -> f64 {
    window().performance().map(|p| p.now()).unwrap_or(0.0)
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0) as u64;
    let s = t % 86_400;
    format!(
        "Día {} · {:02}:{:02}",
        t / 86_400 + 1,
        s / 3600,
        (s % 3600) / 60
    )
}

fn thousands(v: i64) -> String {
    let s = v.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    if v < 0 {
        format!("-{out}")
    } else {
        out
    }
}

impl App {
    fn game_time(&self) -> f64 {
        let ahead = (now_ms() - self.clock_at_ms) / 1000.0 * self.speed;
        // No adelantarse más de un paso y medio al último reloj del servidor.
        self.server_time + ahead.clamp(0.0, 90.0)
    }

    fn send(&self, m: &ClientMsg) {
        let _ = self.ws.send_with_u8_array(&encode(m));
    }

    fn watch(&mut self, hex: u32) {
        self.watching = Some(hex);
        self.trips.clear();
        self.fitted = false;
        self.send(&ClientMsg::Watch { hex });
        self.render_city_buttons();
    }

    fn render_city_buttons(&self) {
        let mut html = String::new();
        for c in &self.cities {
            let cls = if Some(c.hex) == self.watching {
                "city on"
            } else {
                "city"
            };
            html.push_str(&format!(
                "<button class='{}' data-hex='{}'>{}<small>{} hab.</small></button>",
                cls,
                c.hex,
                c.name.replace('<', "&lt;"),
                thousands(c.population as i64)
            ));
        }
        self.cities_el.set_inner_html(&html);
    }

    fn on_message(&mut self, m: ServerMsg) {
        match m {
            ServerMsg::Hello {
                cities,
                speed,
                time,
                ..
            } => {
                self.cities = cities;
                self.speed = speed as f64;
                self.server_time = time as f64;
                self.clock_at_ms = now_ms();
                let first = self.cities.first().map(|c| c.hex);
                if let Some(h) = self.watching.or(first) {
                    self.watch(h);
                }
            }
            ServerMsg::Layout {
                hex,
                size,
                gateway,
                nodes,
                edges,
                lots,
                version,
                ..
            } => {
                self.layouts.insert(
                    hex,
                    Layout {
                        size,
                        gateway,
                        nodes,
                        edges,
                        lots,
                        version,
                    },
                );
            }
            ServerMsg::LayoutDelta {
                hex,
                base,
                version,
                nodes,
                edges,
                lots,
            } => match self.layouts.get_mut(&hex) {
                Some(l) if l.version == base => {
                    for (i, p) in nodes {
                        set_at(&mut l.nodes, i, p);
                    }
                    for (i, e) in edges {
                        set_at(&mut l.edges, i, e);
                    }
                    for (i, x) in lots {
                        set_at(&mut l.lots, i, x);
                    }
                    l.version = version;
                }
                _ => self.send(&ClientMsg::Watch { hex }),
            },
            ServerMsg::Trips { hex, mut trips } => {
                if Some(hex) == self.watching {
                    self.trips.append(&mut trips);
                }
            }
            ServerMsg::Clock { time } => {
                self.server_time = time as f64;
                self.clock_at_ms = now_ms();
            }
            ServerMsg::Stats { cities } => self.stats = cities,
            // La vista 2D solo mira: no usa cuentas.
            ServerMsg::OrderResult { .. }
            | ServerMsg::Account { .. }
            | ServerMsg::LoginFailed { .. }
            | ServerMsg::CityOwner { .. } => {}
            ServerMsg::CityFounded { city } => {
                self.cities.push(city);
                self.render_city_buttons();
            }
            ServerMsg::CityGone { hex } => {
                self.cities.retain(|c| c.hex != hex);
                self.render_city_buttons();
            }
        }
    }

    fn fit(&mut self, l: &Layout) {
        let (cw, ch) = (self.canvas.width() as f64, self.canvas.height() as f64);
        // Encuadre: lo construido (cruces) con margen, o todo el terreno si no hay nada.
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in &l.nodes {
            x0 = x0.min(p[0] as f64);
            y0 = y0.min(p[1] as f64);
            x1 = x1.max(p[0] as f64);
            y1 = y1.max(p[1] as f64);
        }
        if l.nodes.len() < 2 {
            (x0, y0, x1, y1) = (0.0, 0.0, l.size as f64, l.size as f64);
        }
        let m = 150.0;
        let (x0, y0, x1, y1) = (x0 - m, y0 - m, x1 + m, y1 + m);
        // `scale` = píxeles por metro.
        self.scale = (cw / (x1 - x0)).min(ch / (y1 - y0)) * 0.92;
        self.cam_x = (cw - (x1 + x0) * self.scale) / 2.0;
        self.cam_y = (ch - (y1 + y0) * self.scale) / 2.0;
        self.fitted = true;
    }

    fn frame(&mut self) {
        // Ajustar el lienzo a la ventana.
        let win = window();
        let dpr = win.device_pixel_ratio();
        let w = (win.inner_width().unwrap().as_f64().unwrap() * dpr) as u32;
        let h = (win.inner_height().unwrap().as_f64().unwrap() * dpr) as u32;
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
            self.fitted = false;
        }
        let ctx = self.ctx.clone();
        ctx.set_fill_style_str("#0d1117");
        ctx.fill_rect(0.0, 0.0, w as f64, h as f64);

        let t = self.game_time();
        let Some(hex) = self.watching else { return };
        let Some(l) = self.layouts.remove(&hex) else {
            self.hud(t, 0);
            return;
        };
        if !self.fitted {
            self.fit(&l);
        }
        let s = self.scale;
        let (ox, oy) = (self.cam_x, self.cam_y);
        let pm = |p: [f32; 2]| -> (f64, f64) { (ox + p[0] as f64 * s, oy + p[1] as f64 * s) };
        let px = |n: u32| -> (f64, f64) { pm(l.nodes[n as usize]) };

        // Terreno de la ciudad.
        ctx.set_fill_style_str("#111821");
        ctx.fill_rect(ox, oy, l.size as f64 * s, l.size as f64 * s);
        ctx.set_stroke_style_str("#2a3440");
        ctx.set_line_width(1.0);
        ctx.stroke_rect(ox, oy, l.size as f64 * s, l.size as f64 * s);

        // Calles: curvas Bézier cuadráticas.
        for pass in 0..2u8 {
            ctx.set_stroke_style_str(if pass == 1 { "#5b6472" } else { "#38404b" });
            ctx.set_line_width(if pass == 1 { 16.0 * s } else { 10.0 * s }.max(1.0));
            ctx.begin_path();
            for e in l.edges.iter().filter(|e| e.kind == pass) {
                let (ax, ay) = px(e.a);
                let (bx, by) = px(e.b);
                let (cx, cy) = pm(e.ctrl);
                ctx.move_to(ax, ay);
                ctx.quadratic_curve_to(cx, cy, bx, by);
            }
            ctx.stroke();
        }

        // Solares y edificios, girados hacia su calle.
        let half = 8.0 * s;
        for lot in &l.lots {
            let k = lot.kind & !kind::FLAGS;
            if k == kind::VOID || k == kind::GATEWAY {
                continue;
            }
            let (x, y) = pm(lot.pos);
            ctx.save();
            let _ = ctx.translate(x, y);
            let _ = ctx.rotate(lot.rot as f64);
            if k == kind::EMPTY {
                ctx.set_stroke_style_str("#26303b");
                ctx.set_line_width(1.0);
                ctx.stroke_rect(-half, -half, 2.0 * half, 2.0 * half);
            } else if lot.kind & (kind::UNDER_CONSTRUCTION | kind::CLOSING) != 0 {
                ctx.set_stroke_style_str(KIND_COLORS.get(k as usize).copied().unwrap_or("#4f9a3f"));
                ctx.set_line_width((2.0 * s).max(1.0));
                ctx.stroke_rect(-half, -half, 2.0 * half, 2.0 * half);
            } else {
                ctx.set_fill_style_str(KIND_COLORS.get(k as usize).copied().unwrap_or("#4f9a3f"));
                ctx.fill_rect(-half, -half, 2.0 * half, 2.0 * half);
            }
            ctx.restore();
        }

        // Punto de paso hacia otras ciudades.
        let (gx, gy) = pm(l.lots[l.gateway as usize].pos);
        ctx.set_stroke_style_str("#ff5ccf");
        ctx.set_line_width(2.0 * dpr);
        ctx.begin_path();
        let r = (30.0 * s).max(8.0 * dpr);
        let _ = ctx.arc(gx, gy, r, 0.0, std::f64::consts::TAU);
        ctx.stroke();
        ctx.set_fill_style_str("#ff5ccf");
        ctx.set_font(&format!("{}px system-ui, sans-serif", (12.0 * dpr) as u32));
        let _ = ctx.fill_text(
            "salida a otras ciudades",
            gx + r + 4.0 * dpr,
            gy + 4.0 * dpr,
        );

        // Ciudadanos en movimiento: posición interpolada sobre su ruta.
        self.trips.retain(|tr| (tr.arrive as f64) > t);
        let dot = (6.0 * s).clamp(1.5 * dpr, 5.0 * dpr);
        let mut moving = 0;
        let mut buckets: [Vec<(f64, f64)>; 6] = Default::default();
        for tr in &self.trips {
            let (d, a) = (tr.depart as f64, tr.arrive as f64);
            if t < d || tr.path.len() < 2 {
                continue;
            }
            let p = ((t - d) / (a - d)).clamp(0.0, 1.0);
            let f = p * (tr.path.len() - 1) as f64;
            let i = (f.floor() as usize).min(tr.path.len() - 2);
            let r = f - i as f64;
            let (x0, y0) = px(tr.path[i]);
            let (x1, y1) = px(tr.path[i + 1]);
            buckets[(tr.gid % 6) as usize].push((x0 + (x1 - x0) * r, y0 + (y1 - y0) * r));
            moving += 1;
        }
        for (c, pts) in buckets.iter().enumerate() {
            ctx.set_fill_style_str(DOT_COLORS[c]);
            for &(x, y) in pts {
                ctx.fill_rect(x - dot / 2.0, y - dot / 2.0, dot, dot);
            }
        }
        self.layouts.insert(hex, l);
        self.hud(t, moving);
    }

    fn hud(&mut self, t: f64, moving: usize) {
        let now = now_ms();
        if now - self.last_hud_ms < 250.0 {
            return;
        }
        self.last_hud_ms = now;
        let mut html = format!("<div class='time'>{}</div>", fmt_time(t));
        html.push_str(&format!(
            "<div class='speed'>×{} tiempo real</div>",
            self.speed
        ));
        if let Some(st) = self.stats.iter().find(|c| Some(c.hex) == self.watching) {
            html.push_str(&format!(
                "<table>\
                 <tr><td>Habitantes</td><td>{}</td></tr>\
                 <tr><td>Viviendas libres</td><td>{}</td></tr>\
                 <tr><td>Puestos de trabajo libres</td><td>{}</td></tr>\
                 <tr><td>Plazas de colegio libres</td><td>{}</td></tr>\
                 <tr><td>Inmigrantes llegados</td><td>{}</td></tr>\
                 <tr><td>En la ciudad ahora</td><td>{}</td></tr>\
                 <tr><td>Visitantes de otras ciudades</td><td>{}</td></tr>\
                 <tr><td>Vecinos fuera (trabajo, turismo)</td><td>{}</td></tr>\
                 <tr><td>Moviéndose en pantalla</td><td>{}</td></tr>\
                 <tr><td>Tesorería</td><td>{} €</td></tr>\
                 <tr><td>Ventas en comercios</td><td>{} €</td></tr>\
                 <tr><td>Simulada en el worker</td><td>{}</td></tr>\
                 </table>",
                thousands(st.residents as i64),
                thousands(st.free_homes as i64),
                thousands(st.free_jobs as i64),
                thousands(st.free_school_seats as i64),
                thousands(st.immigrants as i64),
                thousands(st.present as i64),
                thousands(st.visitors as i64),
                thousands(st.away as i64),
                thousands(moving as i64),
                thousands(st.treasury_cents / 100),
                thousands(st.sales_cents / 100),
                st.worker
            ));
        }
        html.push_str("<div class='legend'>");
        for k in 0..4 {
            html.push_str(&format!(
                "<span><i style='background:{}'></i>{}</span>",
                KIND_COLORS[k], KIND_NAMES[k]
            ));
        }
        html.push_str("</div>");
        self.hud.set_inner_html(&html);
    }
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let doc = window().document().unwrap();
    let canvas: HtmlCanvasElement = doc.get_element_by_id("map").unwrap().dyn_into()?;
    let ctx: CanvasRenderingContext2d = canvas.get_context("2d")?.unwrap().dyn_into()?;
    let hud: HtmlElement = doc.get_element_by_id("hud").unwrap().dyn_into()?;
    let cities_el: HtmlElement = doc.get_element_by_id("cities").unwrap().dyn_into()?;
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

    let app = Rc::new(RefCell::new(App {
        ws: ws.clone(),
        canvas: canvas.clone(),
        ctx,
        hud,
        cities_el: cities_el.clone(),
        cities: Vec::new(),
        layouts: HashMap::new(),
        watching: None,
        trips: Vec::new(),
        server_time: 0.0,
        clock_at_ms: now_ms(),
        speed: 1.0,
        stats: Vec::new(),
        cam_x: 0.0,
        cam_y: 0.0,
        scale: 0.5,
        drag: None,
        last_hud_ms: 0.0,
        fitted: false,
    }));

    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            if let Ok(buf) = e.data().dyn_into::<js_sys::ArrayBuffer>() {
                let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                if let Some(m) = decode::<ServerMsg>(&bytes) {
                    app.borrow_mut().on_message(m);
                }
            }
        });
        ws.set_onmessage(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    {
        let hud = app.borrow().hud.clone();
        let cb = Closure::<dyn FnMut()>::new(move || {
            hud.set_inner_html("<div class='time'>Conexión perdida con el servidor</div>");
        });
        ws.set_onclose(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    // Botones de ciudad (delegación de eventos).
    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            let mut el: Option<web_sys::Element> = e.target().and_then(|t| t.dyn_into().ok());
            while let Some(x) = el {
                if let Some(h) = x.get_attribute("data-hex") {
                    if let Ok(hex) = h.parse() {
                        app.borrow_mut().watch(hex);
                    }
                    return;
                }
                el = x.parent_element();
            }
        });
        cities_el.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    // Arrastrar para mover, rueda para hacer zoom.
    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            app.borrow_mut().drag = Some((e.client_x() as f64, e.client_y() as f64));
        });
        canvas.add_event_listener_with_callback("mousedown", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |e: MouseEvent| {
            let mut a = app.borrow_mut();
            if let Some((x, y)) = a.drag {
                let dpr = window().device_pixel_ratio();
                let (nx, ny) = (e.client_x() as f64, e.client_y() as f64);
                a.cam_x += (nx - x) * dpr;
                a.cam_y += (ny - y) * dpr;
                a.drag = Some((nx, ny));
            }
        });
        window().add_event_listener_with_callback("mousemove", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_e: MouseEvent| {
            app.borrow_mut().drag = None;
        });
        window().add_event_listener_with_callback("mouseup", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    {
        let app = app.clone();
        let cb = Closure::<dyn FnMut(WheelEvent)>::new(move |e: WheelEvent| {
            e.prevent_default();
            let mut a = app.borrow_mut();
            let dpr = window().device_pixel_ratio();
            let (mx, my) = (e.client_x() as f64 * dpr, e.client_y() as f64 * dpr);
            let k = if e.delta_y() < 0.0 { 1.15 } else { 1.0 / 1.15 };
            let ns = (a.scale * k).clamp(0.01, 5.0);
            let k = ns / a.scale;
            a.cam_x = mx - (mx - a.cam_x) * k;
            a.cam_y = my - (my - a.cam_y) * k;
            a.scale = ns;
        });
        canvas.add_event_listener_with_callback("wheel", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }

    // Bucle de dibujo.
    let f: Rc<RefCell<Option<Closure<dyn FnMut()>>>> = Rc::new(RefCell::new(None));
    let g = f.clone();
    *g.borrow_mut() = Some(Closure::new(move || {
        app.borrow_mut().frame();
        let _ =
            window().request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }));
    window().request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref())?;
    Ok(())
}
