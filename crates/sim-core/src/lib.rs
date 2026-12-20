//! Núcleo de simulación de una ciudad (un hexágono) para el prototipo del worker.
//!
//! Principios (ver documento de diseño):
//! - Ciudadanos reales con casa, trabajo o colegio y dinero concretos.
//! - Simulación por eventos: cada ciudadano tiene exactamente una cita pendiente.
//! - Datos en columnas (SoA) para recorrer y serializar rápido.
//! - Libro contable cerrado: el dinero solo cambia de cuenta.

pub mod abandon;
pub mod build;
pub mod cch;
pub mod city;
pub mod goods;
pub mod life;
pub mod metrics;
pub mod needs;
pub mod rng;
pub mod roads;
pub mod save;
pub mod sim;
pub mod snapshot;
pub mod time;
pub mod wheel;
pub mod world;

pub use city::{City, CityParams};
pub use sim::{Sim, SimStats};
