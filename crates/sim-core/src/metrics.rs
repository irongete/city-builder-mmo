//! Puntos de medida de la simulación (solo en builds que no son de producción).
//!
//! Con la feature `metricas` cada bloque de la simulación apunta cuánto tarda en un
//! histograma; sin ella todo esto desaparece al compilar (las guardas son de tamaño cero
//! y las funciones están vacías), así que la build de producción no paga nada.
//!
//! Uso:
//! ```ignore
//! let _m = metrics::medir(Medida::CiudadRutas);
//! // ... trabajo ...
//! // al salir del bloque se apunta el tiempo
//! ```
//!
//! Cada hilo apunta en su propia tabla (sin bloqueos ni atómicos en el camino caliente) y
//! la vuelca a la tabla global con [`volcar`] al terminar cada orden. El servidor la
//! expone en formato Prometheus con [`prometheus`].
//!
//! Los tiempos son inclusivos: el de un bloque incluye el de sus hijos. Cada medida dice
//! quién es su padre para poder bajar de nivel en Grafana.

/// Activas en esta build.
pub const ACTIVAS: bool = cfg!(feature = "metricas");

macro_rules! medidas {
    ($($v:ident => ($nombre:literal, $padre:literal, $ayuda:literal),)*) => {
        /// Bloques medidos. El nombre usa puntos para la jerarquía; `padre` es el bloque
        /// que lo contiene (vacío si es un bloque principal).
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Medida { $($v,)* }
        pub const NUM_MEDIDAS: usize = [$(Medida::$v),*].len();
        pub const TODAS: [Medida; NUM_MEDIDAS] = [$(Medida::$v),*];
        impl Medida {
            pub const fn nombre(self) -> &'static str {
                match self { $(Medida::$v => $nombre,)* }
            }
            pub const fn padre(self) -> &'static str {
                match self { $(Medida::$v => $padre,)* }
            }
            pub const fn ayuda(self) -> &'static str {
                match self { $(Medida::$v => $ayuda,)* }
            }
        }
    };
}

medidas! {
    // --- Servidor (hilo de simulación) ---
    ServidorCiclo => ("servidor.ciclo", "", "Un ciclo del hilo de simulación del servidor, sin la espera"),
    ServidorPlanos => ("servidor.planos", "servidor.ciclo", "Planos de ciudad que han cambiado: calcular y mandar el delta"),
    ServidorViajes => ("servidor.viajes", "servidor.ciclo", "Viajes nuevos: agrupar y mandar a los clientes"),
    ServidorEstadisticas => ("servidor.estadisticas", "servidor.ciclo", "Informe de ciudades y envío de estadísticas"),
    ServidorAbandonos => ("servidor.abandonos", "servidor.ciclo", "Ciudades abandonadas y destruidas"),
    ServidorGuardar => ("servidor.guardar", "servidor.ciclo", "Guardar el mundo en disco"),
    ServidorOrden => ("servidor.orden", "", "Atender una orden de un jugador"),
    // --- Mundo (coordinador de workers) ---
    MundoPaso => ("mundo.paso", "servidor.ciclo", "Un paso del mundo completo"),
    MundoReparto => ("mundo.paso.reparto", "mundo.paso", "Repartir traspasos y mensajes entre workers"),
    MundoRecoger => ("mundo.paso.recoger", "mundo.paso", "Recoger los traspasos que salen y apuntar el paso"),
    MundoEsperarWorkers => ("mundo.paso.workers", "mundo.paso", "Mandar el paso a los workers y esperar a todos"),
    MundoMercadoTrabajo => ("mundo.mercado_trabajo", "mundo.paso", "Mercado de trabajo entre ciudades (cada hora)"),
    MundoDestruirVacias => ("mundo.destruir_vacias", "mundo.paso", "Destruir ciudades abandonadas vacías (cada hora)"),
    MundoRebalanceo => ("mundo.rebalanceo", "mundo.paso", "Repartir ciudades entre workers por carga"),
    MundoMigrar => ("mundo.migrar", "mundo.rebalanceo", "Mover una ciudad de worker"),
    MundoInforme => ("mundo.informe", "", "Informe de todas las ciudades"),
    MundoPlano => ("mundo.plano", "", "Pedir el plano de una ciudad"),
    MundoGuardar => ("mundo.guardar", "", "Serializar el mundo"),
    // --- Worker ---
    WorkerPaso => ("worker.paso", "", "Un paso de un worker (todas sus ciudades)"),
    WorkerMercado => ("worker.mercado", "", "Ofertas de trabajo de las ciudades del worker"),
    WorkerInforme => ("worker.informe", "", "Informe de las ciudades del worker"),
    WorkerPlano => ("worker.plano", "", "Plano de una ciudad"),
    WorkerOrden => ("worker.orden", "", "Aplicar una orden de construcción"),
    WorkerSoltar => ("worker.soltar", "", "Serializar una ciudad para moverla"),
    WorkerAdoptar => ("worker.adoptar", "", "Cargar una ciudad que llega de otro worker"),
    WorkerGuardar => ("worker.guardar", "", "Serializar las ciudades del worker"),
    // --- Ciudad ---
    CiudadPaso => ("ciudad.paso", "worker.paso", "Un paso de una ciudad"),
    CiudadEntregar => ("ciudad.entregar", "ciudad.paso", "Recibir viajeros y mensajes de otras ciudades"),
    CiudadSimular => ("ciudad.simular", "ciudad.paso", "Simular la ciudad hasta el final del paso"),
    CiudadRueda => ("ciudad.rueda", "ciudad.simular", "Sacar y ordenar las citas de cada segundo"),
    CiudadEventos => ("ciudad.eventos", "ciudad.simular", "Atender las citas de los ciudadanos"),
    CiudadCongestion => ("ciudad.congestion", "ciudad.simular", "Refrescar la congestión (curva BPR + CCH)"),
    CiudadCierres => ("ciudad.cierres", "ciudad.simular", "Terminar cierres de edificios"),
    CiudadDiaImpuestoEmpresas => ("ciudad.dia.impuesto_empresas", "ciudad.simular", "Impuesto a empresas (diario)"),
    CiudadDiaCierre => ("ciudad.dia.cierre", "ciudad.simular", "Cerrar el día del presupuesto y de los productos"),
    CiudadDiaSalarios => ("ciudad.dia.salarios", "ciudad.simular", "Revisar sueldos (diario)"),
    CiudadDiaAbandono => ("ciudad.dia.abandono", "ciudad.simular", "Abandono de ciudad (diario)"),
    CiudadDiaVida => ("ciudad.dia.vida", "ciudad.simular", "Ciclo de vida: nacimientos, parejas, independizarse (diario)"),
    CiudadDiaMudanzas => ("ciudad.dia.mudanzas_trabajo", "ciudad.simular", "Mudarse a la ciudad del trabajo (diario)"),
    CiudadHoraServicios => ("ciudad.hora.servicios", "ciudad.simular", "Pagar servicios (cada hora)"),
    CiudadHoraMantenimiento => ("ciudad.hora.mantenimiento", "ciudad.simular", "Mantenimiento de calles y edificios (cada hora)"),
    CiudadHoraIncendios => ("ciudad.hora.incendios", "ciudad.simular", "Empezar incendios (cada hora)"),
    CiudadHoraDelitos => ("ciudad.hora.delitos", "ciudad.simular", "Robos y policía (cada hora)"),
    CiudadHoraProduccion => ("ciudad.hora.produccion", "ciudad.simular", "Producción de las fábricas (cada hora)"),
    CiudadHoraReponer => ("ciudad.hora.reponer_tiendas", "ciudad.simular", "Pedidos de las tiendas y camiones (cada hora)"),
    CiudadMinutoEntregas => ("ciudad.minuto.entregas", "ciudad.simular", "Camiones que llegan (cada minuto)"),
    CiudadMinutoIncendios => ("ciudad.minuto.incendios", "ciudad.simular", "Incendios que terminan (cada minuto)"),
    CiudadMinutoObras => ("ciudad.minuto.obras", "ciudad.simular", "Obras que terminan (cada minuto)"),
    CiudadCrecimiento => ("ciudad.crecimiento", "ciudad.simular", "Inmigración y ocupación de casas nuevas"),
    // --- Eventos de ciudadanos (uno por acción) ---
    EvDespertarse => ("ciudad.evento.despertarse", "ciudad.eventos", "Despertarse"),
    EvSalirTrabajo => ("ciudad.evento.salir_trabajo", "ciudad.eventos", "Salir al trabajo o colegio"),
    EvLlegarTrabajo => ("ciudad.evento.llegar_trabajo", "ciudad.eventos", "Llegar al trabajo o colegio"),
    EvTerminarJornada => ("ciudad.evento.terminar_jornada", "ciudad.eventos", "Terminar la jornada (sueldo)"),
    EvLlegarOcio => ("ciudad.evento.llegar_ocio", "ciudad.eventos", "Llegar a una tienda o parque"),
    EvTerminarOcio => ("ciudad.evento.terminar_ocio", "ciudad.eventos", "Terminar el ocio"),
    EvLlegarCasa => ("ciudad.evento.llegar_casa", "ciudad.eventos", "Llegar a casa"),
    EvDormir => ("ciudad.evento.dormir", "ciudad.eventos", "Irse a dormir (incluye la vida nocturna)"),
    EvTiempoLibre => ("ciudad.evento.tiempo_libre", "ciudad.eventos", "Tiempo libre"),
    EvSalirCiudad => ("ciudad.evento.salir_ciudad", "ciudad.eventos", "Salir de la ciudad"),
    EvEntrarCiudad => ("ciudad.evento.entrar_ciudad", "ciudad.eventos", "Entrar en la ciudad"),
    EvLlegarMedico => ("ciudad.evento.llegar_medico", "ciudad.eventos", "Llegar al centro de salud"),
    EvTerminarMedico => ("ciudad.evento.terminar_medico", "ciudad.eventos", "Salir del centro de salud"),
    // --- Trabajo que se hace dentro de los eventos (cruza varias acciones) ---
    CiudadRutas => ("ciudad.rutas", "ciudad.eventos:dentro", "Calcular una ruta (CCH) y sumar su tráfico"),
    CiudadDecidirOcio => ("ciudad.decidir_ocio", "ciudad.eventos:dentro", "Elegir qué hacer en el tiempo libre (incluye su ruta)"),
    CiudadBuscarTienda => ("ciudad.buscar_tienda", "ciudad.eventos:dentro", "Buscar una tienda cercana"),
    CiudadVidaNoche => ("ciudad.vida_noche", "ciudad.eventos:dentro", "Salud y muerte al dormir"),
    CiudadInstalarse => ("ciudad.instalarse", "ciudad.eventos:dentro", "Un recién llegado busca casa y trabajo"),
}

impl Medida {
    /// Medida del evento de un ciudadano por su acción (`sim::Action as u8`).
    pub const fn evento(action: u8) -> Medida {
        match action {
            0 => Medida::EvDespertarse,
            1 => Medida::EvSalirTrabajo,
            2 => Medida::EvLlegarTrabajo,
            3 => Medida::EvTerminarJornada,
            4 => Medida::EvLlegarOcio,
            5 => Medida::EvTerminarOcio,
            6 => Medida::EvLlegarCasa,
            7 => Medida::EvDormir,
            8 => Medida::EvTiempoLibre,
            9 => Medida::EvSalirCiudad,
            10 => Medida::EvEntrarCiudad,
            11 => Medida::EvLlegarMedico,
            _ => Medida::EvTerminarMedico,
        }
    }
}

/// Límites de los cubos del histograma: 1 µs × 4^k, de 1 µs a ~4,2 s, y luego +Inf.
pub const NUM_CUBOS: usize = 13;

#[inline(always)]
pub fn cubo(ns: u64) -> usize {
    let us = ns.saturating_sub(1) / 1000;
    let bits = 64 - us.leading_zeros() as usize;
    ((bits + 1) / 2).min(NUM_CUBOS - 1)
}

pub fn limite_cubo(k: usize) -> f64 {
    1e-6 * 4f64.powi(k as i32)
}

#[derive(Clone, Copy)]
pub struct Acumulado {
    pub veces: u64,
    pub ns: u64,
    pub cubos: [u64; NUM_CUBOS],
}

impl Acumulado {
    pub const CERO: Acumulado = Acumulado {
        veces: 0,
        ns: 0,
        cubos: [0; NUM_CUBOS],
    };
    #[cfg(feature = "metricas")]
    fn sumar(&mut self, o: &Acumulado) {
        self.veces += o.veces;
        self.ns += o.ns;
        for (a, b) in self.cubos.iter_mut().zip(o.cubos.iter()) {
            *a += b;
        }
    }
}

/// Tipo de una métrica con etiquetas libres (ciudad, worker...).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tipo {
    Contador,
    Indicador,
}

#[cfg(feature = "metricas")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    thread_local! {
        static LOCAL: RefCell<[Acumulado; NUM_MEDIDAS]> =
            const { RefCell::new([Acumulado::CERO; NUM_MEDIDAS]) };
    }
    static GLOBAL: Mutex<[Acumulado; NUM_MEDIDAS]> = Mutex::new([Acumulado::CERO; NUM_MEDIDAS]);

    type Serie = (&'static str, Tipo, BTreeMap<String, f64>);
    static LIBRES: Mutex<BTreeMap<&'static str, Serie>> = Mutex::new(BTreeMap::new());

    /// Guarda de una medida: apunta el tiempo al salir del bloque.
    pub struct Guarda {
        m: Medida,
        t0: Instant,
    }

    impl Drop for Guarda {
        #[inline(always)]
        fn drop(&mut self) {
            apuntar(self.m, self.t0.elapsed());
        }
    }

    #[inline(always)]
    pub fn medir(m: Medida) -> Guarda {
        Guarda {
            m,
            t0: Instant::now(),
        }
    }

    #[inline(always)]
    pub fn apuntar(m: Medida, d: Duration) {
        let ns = d.as_nanos() as u64;
        LOCAL.with(|l| {
            let a = &mut l.borrow_mut()[m as usize];
            a.veces += 1;
            a.ns += ns;
            a.cubos[cubo(ns)] += 1;
        });
    }

    pub fn volcar() {
        LOCAL.with(|l| {
            let mut l = l.borrow_mut();
            let mut g = GLOBAL.lock().unwrap();
            for (g, l) in g.iter_mut().zip(l.iter_mut()) {
                if l.veces > 0 {
                    g.sumar(l);
                    *l = Acumulado::CERO;
                }
            }
        });
    }

    pub fn foto() -> Vec<Acumulado> {
        GLOBAL.lock().unwrap().to_vec()
    }

    fn libre(
        nombre: &'static str,
        ayuda: &'static str,
        tipo: Tipo,
        etiquetas: String,
        f: impl FnOnce(&mut f64),
    ) {
        let mut s = LIBRES.lock().unwrap();
        let e = s
            .entry(nombre)
            .or_insert_with(|| (ayuda, tipo, BTreeMap::new()));
        f(e.2.entry(etiquetas).or_insert(0.0));
    }

    pub fn fijar(nombre: &'static str, ayuda: &'static str, etiquetas: String, v: f64) {
        libre(nombre, ayuda, Tipo::Indicador, etiquetas, |x| *x = v);
    }

    pub fn sumar(nombre: &'static str, ayuda: &'static str, etiquetas: String, v: f64) {
        libre(nombre, ayuda, Tipo::Contador, etiquetas, |x| *x += v);
    }

    /// Contador que ya lleva la cuenta otro (por ejemplo, las estadísticas de una ciudad).
    pub fn contador(nombre: &'static str, ayuda: &'static str, etiquetas: String, v: f64) {
        libre(nombre, ayuda, Tipo::Contador, etiquetas, |x| *x = v);
    }

    pub fn prometheus() -> String {
        use std::fmt::Write;
        let mut o = String::with_capacity(64 * 1024);
        o.push_str("# HELP sim_build_info Build con puntos de medida activos.\n");
        o.push_str("# TYPE sim_build_info gauge\nsim_build_info{metricas=\"1\"} 1\n");
        o.push_str("# HELP sim_medida_segundos Tiempo de cada bloque de la simulación (inclusivo: incluye a sus hijos).\n");
        o.push_str("# TYPE sim_medida_segundos histogram\n");
        let g = foto();
        for m in TODAS {
            let a = &g[m as usize];
            let lab = format!("medida=\"{}\",padre=\"{}\"", m.nombre(), m.padre());
            let mut acc = 0u64;
            for k in 0..NUM_CUBOS - 1 {
                acc += a.cubos[k];
                let _ = writeln!(
                    o,
                    "sim_medida_segundos_bucket{{{lab},le=\"{:e}\"}} {acc}",
                    limite_cubo(k)
                );
            }
            let _ = writeln!(
                o,
                "sim_medida_segundos_bucket{{{lab},le=\"+Inf\"}} {}",
                a.veces
            );
            let _ = writeln!(o, "sim_medida_segundos_sum{{{lab}}} {}", a.ns as f64 * 1e-9);
            let _ = writeln!(o, "sim_medida_segundos_count{{{lab}}} {}", a.veces);
        }
        o.push_str("# HELP sim_medida_info Descripción de cada bloque medido.\n# TYPE sim_medida_info gauge\n");
        for m in TODAS {
            let _ = writeln!(
                o,
                "sim_medida_info{{medida=\"{}\",padre=\"{}\",descripcion=\"{}\"}} 1",
                m.nombre(),
                m.padre(),
                m.ayuda().replace('"', "'")
            );
        }
        for (nombre, (ayuda, tipo, series)) in LIBRES.lock().unwrap().iter() {
            let t = match tipo {
                Tipo::Contador => "counter",
                Tipo::Indicador => "gauge",
            };
            let _ = writeln!(o, "# HELP {nombre} {ayuda}\n# TYPE {nombre} {t}");
            for (lab, v) in series {
                if lab.is_empty() {
                    let _ = writeln!(o, "{nombre} {v}");
                } else {
                    let _ = writeln!(o, "{nombre}{{{lab}}} {v}");
                }
            }
        }
        o
    }
}

#[cfg(not(feature = "metricas"))]
mod imp {
    use super::*;
    use std::time::Duration;

    /// Sin métricas: no ocupa nada y no hace nada.
    pub struct Guarda;

    #[inline(always)]
    pub fn medir(_: Medida) -> Guarda {
        Guarda
    }
    #[inline(always)]
    pub fn apuntar(_: Medida, _: Duration) {}
    #[inline(always)]
    pub fn volcar() {}
    pub fn foto() -> Vec<Acumulado> {
        Vec::new()
    }
    #[inline(always)]
    pub fn fijar(_: &'static str, _: &'static str, _: String, _: f64) {}
    #[inline(always)]
    pub fn sumar(_: &'static str, _: &'static str, _: String, _: f64) {}
    #[inline(always)]
    pub fn contador(_: &'static str, _: &'static str, _: String, _: f64) {}
    pub fn prometheus() -> String {
        String::new()
    }
}

pub use imp::{apuntar, contador, fijar, foto, medir, prometheus, sumar, volcar, Guarda};

/// Valor de etiqueta con comillas y barras escapadas.
pub fn etiqueta(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

/// Tabla legible de las medidas acumuladas (para el benchmark). Vacía sin métricas.
pub fn tabla() -> String {
    use std::fmt::Write;
    let g = foto();
    if g.is_empty() {
        return String::new();
    }
    let mut o = String::new();
    let _ = writeln!(
        o,
        "| Bloque | Padre | Llamadas | Total (s) | Media (µs) |\n|---|---|---:|---:|---:|"
    );
    let mut v: Vec<_> = TODAS.iter().filter(|m| g[**m as usize].veces > 0).collect();
    v.sort_by_key(|m| std::cmp::Reverse(g[**m as usize].ns));
    for m in v {
        let a = &g[*m as usize];
        let _ = writeln!(
            o,
            "| {} | {} | {} | {:.3} | {:.2} |",
            m.nombre(),
            m.padre(),
            a.veces,
            a.ns as f64 * 1e-9,
            a.ns as f64 / a.veces as f64 / 1e3
        );
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubos() {
        assert_eq!(cubo(0), 0);
        assert_eq!(cubo(1000), 0);
        assert_eq!(cubo(1001), 1);
        assert_eq!(cubo(4000), 1);
        assert_eq!(cubo(4001), 2);
        assert_eq!(cubo(16_000), 2);
        assert_eq!(cubo(16_001), 3);
        assert_eq!(cubo(u64::MAX), NUM_CUBOS - 1);
        for k in 0..NUM_CUBOS - 1 {
            let lim = (limite_cubo(k) * 1e9).round() as u64;
            assert_eq!(cubo(lim), k);
            assert_eq!(cubo(lim + 1), k + 1);
        }
    }

    #[test]
    fn padres_existen() {
        for m in TODAS {
            let p = m.padre();
            if p.is_empty() || p.ends_with(":dentro") {
                continue;
            }
            assert!(TODAS.iter().any(|o| o.nombre() == p), "{} no existe", p);
        }
    }

    #[cfg(feature = "metricas")]
    #[test]
    fn apunta_y_exporta() {
        {
            let _m = medir(Medida::CiudadRueda);
        }
        volcar();
        let t = prometheus();
        assert!(t.contains("medida=\"ciudad.rueda\""));
        assert!(foto()[Medida::CiudadRueda as usize].veces >= 1);
    }
}
