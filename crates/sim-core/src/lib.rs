//! Simulation core of a city (one hexagon) for the worker prototype.
//!
//! Principles (see the design document):
//! - Real citizens with a specific home, job or school and money.
//! - Event-based simulation: each citizen has exactly one pending appointment.
//! - Data in columns (SoA) for fast iteration and serialization.
//! - Closed ledger: money only changes accounts.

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
