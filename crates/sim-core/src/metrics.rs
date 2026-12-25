//! Measuring points of the simulation (only in non-production builds).
//!
//! With the `metrics` feature each block of the simulation records how long it takes in a
//! histogram; without it all this disappears at compile time (the guards are zero-sized
//! and the functions are empty), so the production build pays nothing.
//!
//! Usage:
//! ```ignore
//! let _m = metrics::measure(Metric::CityRoutes);
//! // ... work ...
//! // on leaving the block the time is recorded
//! ```
//!
//! Each thread records in its own table (no locks or atomics on the hot path) and
//! flushes it to the global table with [`flush`] after each command. The server
//! exposes it in Prometheus format with [`prometheus`].
//!
//! Times are inclusive: a block's time includes that of its children. Each metric says
//! who its parent is, so you can drill down in Grafana.

/// Enabled in this build.
pub const ENABLED: bool = cfg!(feature = "metrics");

macro_rules! metrics {
    ($($v:ident => ($name:literal, $parent:literal, $help:literal),)*) => {
        /// Measured blocks. The name uses dots for the hierarchy; `parent` is the block
        /// that contains it (empty if it is a top-level block).
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Metric { $($v,)* }
        pub const NUM_METRICS: usize = [$(Metric::$v),*].len();
        pub const ALL: [Metric; NUM_METRICS] = [$(Metric::$v),*];
        impl Metric {
            pub const fn name(self) -> &'static str {
                match self { $(Metric::$v => $name,)* }
            }
            pub const fn parent(self) -> &'static str {
                match self { $(Metric::$v => $parent,)* }
            }
            pub const fn help(self) -> &'static str {
                match self { $(Metric::$v => $help,)* }
            }
        }
    };
}

metrics! {
    // --- Server (simulation thread) ---
    ServerCycle => ("server.cycle", "", "One cycle of the server's simulation thread, without the wait"),
    ServerLayouts => ("server.layouts", "server.cycle", "City layouts that changed: compute and send the delta"),
    ServerTrips => ("server.trips", "server.cycle", "New trips: group them and send them to the clients"),
    ServerStats => ("server.stats", "server.cycle", "Report on the cities and sending of statistics"),
    ServerAbandonments => ("server.abandonments", "server.cycle", "Abandoned and destroyed cities"),
    ServerSave => ("server.save", "server.cycle", "Save the world to disk"),
    ServerCommand => ("server.command", "", "Handle a player's order"),
    // --- World (worker coordinator) ---
    WorldStep => ("world.step", "server.cycle", "One step of the whole world"),
    WorldDispatch => ("world.step.dispatch", "world.step", "Hand out transfers and messages to the workers"),
    WorldCollect => ("world.step.collect", "world.step", "Collect outgoing transfers and record the step"),
    WorldWaitWorkers => ("world.step.workers", "world.step", "Send the step to the workers and wait for all of them"),
    WorldJobMarket => ("world.job_market", "world.step", "Intercity job market (every hour)"),
    WorldDestroyEmpty => ("world.destroy_empty", "world.step", "Destroy empty abandoned cities (every hour)"),
    WorldRebalance => ("world.rebalance", "world.step", "Spread cities over workers by load"),
    WorldMigrate => ("world.migrate", "world.rebalance", "Move a city to another worker"),
    WorldReport => ("world.report", "", "Report on all the cities"),
    WorldLayout => ("world.layout", "", "Request the layout of a city"),
    WorldSave => ("world.save", "", "Serialize the world"),
    // --- Worker ---
    WorkerStep => ("worker.step", "", "One step of a worker (all its cities)"),
    WorkerMarket => ("worker.market", "", "Job offers of the worker's cities"),
    WorkerReport => ("worker.report", "", "Report on the worker's cities"),
    WorkerLayout => ("worker.layout", "", "Layout of a city"),
    WorkerCommand => ("worker.command", "", "Apply a building order"),
    WorkerRelease => ("worker.release", "", "Serialize a city to move it"),
    WorkerAdopt => ("worker.adopt", "", "Load a city arriving from another worker"),
    WorkerSave => ("worker.save", "", "Serialize the worker's cities"),
    // --- City ---
    CityStep => ("city.step", "worker.step", "One step of a city"),
    CityDeliver => ("city.deliver", "city.step", "Receive travelers and messages from other cities"),
    CitySimulate => ("city.simulate", "city.step", "Simulate the city until the end of the step"),
    CityWheel => ("city.wheel", "city.simulate", "Take out and sort the appointments of each second"),
    CityEvents => ("city.events", "city.simulate", "Handle the citizens' appointments"),
    CityCongestion => ("city.congestion", "city.simulate", "Refresh congestion (BPR curve + CCH)"),
    CityClosures => ("city.closures", "city.simulate", "Finish building closures"),
    CityDayBusinessTax => ("city.day.business_tax", "city.simulate", "Business tax (daily)"),
    CityDayClose => ("city.day.close", "city.simulate", "Close the day for the budget and the products"),
    CityDayWages => ("city.day.wages", "city.simulate", "Review wages (daily)"),
    CityDayAbandon => ("city.day.abandon", "city.simulate", "City abandonment (daily)"),
    CityDayLife => ("city.day.life", "city.simulate", "Life cycle: births, couples, moving out (daily)"),
    CityDayJobMoves => ("city.day.job_moves", "city.simulate", "Move to the city where people work (daily)"),
    CityHourServices => ("city.hour.services", "city.simulate", "Pay for services (every hour)"),
    CityHourUpkeep => ("city.hour.upkeep", "city.simulate", "Street and building maintenance (every hour)"),
    CityHourFires => ("city.hour.fires", "city.simulate", "Start fires (every hour)"),
    CityHourCrime => ("city.hour.crime", "city.simulate", "Robberies and police (every hour)"),
    CityHourProduction => ("city.hour.production", "city.simulate", "Factory production (every hour)"),
    CityHourRestock => ("city.hour.restock_shops", "city.simulate", "Shop orders and trucks (every hour)"),
    CityMinuteDeliveries => ("city.minute.deliveries", "city.simulate", "Arriving trucks (every minute)"),
    CityMinuteFires => ("city.minute.fires", "city.simulate", "Fires that end (every minute)"),
    CityMinuteConstruction => ("city.minute.construction", "city.simulate", "Constructions that finish (every minute)"),
    CityGrowth => ("city.growth", "city.simulate", "Immigration and occupation of new homes"),
    // --- Citizen events (one per action) ---
    EvWakeUp => ("city.event.wake_up", "city.events", "Wake up"),
    EvLeaveForWork => ("city.event.leave_for_work", "city.events", "Leave for work or school"),
    EvArriveWork => ("city.event.arrive_work", "city.events", "Arrive at work or school"),
    EvFinishWork => ("city.event.finish_work", "city.events", "Finish the working day (wage)"),
    EvArriveLeisure => ("city.event.arrive_leisure", "city.events", "Arrive at a shop or park"),
    EvFinishLeisure => ("city.event.finish_leisure", "city.events", "Finish leisure"),
    EvArriveHome => ("city.event.arrive_home", "city.events", "Arrive home"),
    EvSleep => ("city.event.sleep", "city.events", "Go to bed (includes nightly life)"),
    EvFreeTime => ("city.event.free_time", "city.events", "Free time"),
    EvLeaveCity => ("city.event.leave_city", "city.events", "Leave the city"),
    EvEnterCity => ("city.event.enter_city", "city.events", "Enter the city"),
    EvArriveDoctor => ("city.event.arrive_doctor", "city.events", "Arrive at the clinic"),
    EvFinishDoctor => ("city.event.finish_doctor", "city.events", "Leave the clinic"),
    // --- Work done inside the events (spans several actions) ---
    CityRoutes => ("city.routes", "city.events:inside", "Compute a route (CCH) and add its traffic"),
    CityChooseLeisure => ("city.choose_leisure", "city.events:inside", "Choose what to do in free time (includes its route)"),
    CityFindShop => ("city.find_shop", "city.events:inside", "Find a nearby shop"),
    CityNightLife => ("city.nightly_life", "city.events:inside", "Health and death at bedtime"),
    CitySettleIn => ("city.settle_in", "city.events:inside", "A newcomer looks for a home and a job"),
}

impl Metric {
    /// Metric of a citizen's event by its action (`sim::Action as u8`).
    pub const fn event(action: u8) -> Metric {
        match action {
            0 => Metric::EvWakeUp,
            1 => Metric::EvLeaveForWork,
            2 => Metric::EvArriveWork,
            3 => Metric::EvFinishWork,
            4 => Metric::EvArriveLeisure,
            5 => Metric::EvFinishLeisure,
            6 => Metric::EvArriveHome,
            7 => Metric::EvSleep,
            8 => Metric::EvFreeTime,
            9 => Metric::EvLeaveCity,
            10 => Metric::EvEnterCity,
            11 => Metric::EvArriveDoctor,
            _ => Metric::EvFinishDoctor,
        }
    }
}

/// Histogram bucket limits: 1 µs × 4^k, from 1 µs to ~4.2 s, and then +Inf.
pub const NUM_BUCKETS: usize = 13;

#[inline(always)]
pub fn bucket(ns: u64) -> usize {
    let us = ns.saturating_sub(1) / 1000;
    let bits = 64 - us.leading_zeros() as usize;
    ((bits + 1) / 2).min(NUM_BUCKETS - 1)
}

pub fn bucket_limit(k: usize) -> f64 {
    1e-6 * 4f64.powi(k as i32)
}

#[derive(Clone, Copy)]
pub struct Totals {
    pub count: u64,
    pub ns: u64,
    pub buckets: [u64; NUM_BUCKETS],
}

impl Totals {
    pub const ZERO: Totals = Totals {
        count: 0,
        ns: 0,
        buckets: [0; NUM_BUCKETS],
    };
    #[cfg(feature = "metrics")]
    fn add(&mut self, o: &Totals) {
        self.count += o.count;
        self.ns += o.ns;
        for (a, b) in self.buckets.iter_mut().zip(o.buckets.iter()) {
            *a += b;
        }
    }
}

/// Type of a metric with free labels (city, worker...).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Counter,
    Gauge,
}

#[cfg(feature = "metrics")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    thread_local! {
        static LOCAL: RefCell<[Totals; NUM_METRICS]> =
            const { RefCell::new([Totals::ZERO; NUM_METRICS]) };
    }
    static GLOBAL: Mutex<[Totals; NUM_METRICS]> = Mutex::new([Totals::ZERO; NUM_METRICS]);

    type Series = (&'static str, Kind, BTreeMap<String, f64>);
    static FREE: Mutex<BTreeMap<&'static str, Series>> = Mutex::new(BTreeMap::new());

    /// Guard of a measurement: records the time on leaving the block.
    pub struct Guard {
        m: Metric,
        t0: Instant,
    }

    impl Drop for Guard {
        #[inline(always)]
        fn drop(&mut self) {
            record(self.m, self.t0.elapsed());
        }
    }

    #[inline(always)]
    pub fn measure(m: Metric) -> Guard {
        Guard {
            m,
            t0: Instant::now(),
        }
    }

    #[inline(always)]
    pub fn record(m: Metric, d: Duration) {
        let ns = d.as_nanos() as u64;
        LOCAL.with(|l| {
            let a = &mut l.borrow_mut()[m as usize];
            a.count += 1;
            a.ns += ns;
            a.buckets[bucket(ns)] += 1;
        });
    }

    pub fn flush() {
        LOCAL.with(|l| {
            let mut l = l.borrow_mut();
            let mut g = GLOBAL.lock().unwrap();
            for (g, l) in g.iter_mut().zip(l.iter_mut()) {
                if l.count > 0 {
                    g.add(l);
                    *l = Totals::ZERO;
                }
            }
        });
    }

    pub fn snapshot() -> Vec<Totals> {
        GLOBAL.lock().unwrap().to_vec()
    }

    fn free(
        name: &'static str,
        help: &'static str,
        kind: Kind,
        labels: String,
        f: impl FnOnce(&mut f64),
    ) {
        let mut s = FREE.lock().unwrap();
        let e = s
            .entry(name)
            .or_insert_with(|| (help, kind, BTreeMap::new()));
        f(e.2.entry(labels).or_insert(0.0));
    }

    pub fn set(name: &'static str, help: &'static str, labels: String, v: f64) {
        free(name, help, Kind::Gauge, labels, |x| *x = v);
    }

    pub fn add(name: &'static str, help: &'static str, labels: String, v: f64) {
        free(name, help, Kind::Counter, labels, |x| *x += v);
    }

    /// Counter already kept by someone else (for example, a city's statistics).
    pub fn counter(name: &'static str, help: &'static str, labels: String, v: f64) {
        free(name, help, Kind::Counter, labels, |x| *x = v);
    }

    pub fn prometheus() -> String {
        use std::fmt::Write;
        let mut o = String::with_capacity(64 * 1024);
        o.push_str("# HELP sim_build_info Build with measuring points enabled.\n");
        o.push_str("# TYPE sim_build_info gauge\nsim_build_info{metrics=\"1\"} 1\n");
        o.push_str("# HELP sim_block_seconds Time of each block of the simulation (inclusive: includes its children).\n");
        o.push_str("# TYPE sim_block_seconds histogram\n");
        let g = snapshot();
        for m in ALL {
            let a = &g[m as usize];
            let lab = format!("block=\"{}\",parent=\"{}\"", m.name(), m.parent());
            let mut acc = 0u64;
            for k in 0..NUM_BUCKETS - 1 {
                acc += a.buckets[k];
                let _ = writeln!(
                    o,
                    "sim_block_seconds_bucket{{{lab},le=\"{:e}\"}} {acc}",
                    bucket_limit(k)
                );
            }
            let _ = writeln!(
                o,
                "sim_block_seconds_bucket{{{lab},le=\"+Inf\"}} {}",
                a.count
            );
            let _ = writeln!(o, "sim_block_seconds_sum{{{lab}}} {}", a.ns as f64 * 1e-9);
            let _ = writeln!(o, "sim_block_seconds_count{{{lab}}} {}", a.count);
        }
        o.push_str("# HELP sim_block_info Description of each measured block.\n# TYPE sim_block_info gauge\n");
        for m in ALL {
            let _ = writeln!(
                o,
                "sim_block_info{{block=\"{}\",parent=\"{}\",description=\"{}\"}} 1",
                m.name(),
                m.parent(),
                m.help().replace('"', "'")
            );
        }
        for (name, (help, kind, series)) in FREE.lock().unwrap().iter() {
            let t = match kind {
                Kind::Counter => "counter",
                Kind::Gauge => "gauge",
            };
            let _ = writeln!(o, "# HELP {name} {help}\n# TYPE {name} {t}");
            for (lab, v) in series {
                if lab.is_empty() {
                    let _ = writeln!(o, "{name} {v}");
                } else {
                    let _ = writeln!(o, "{name}{{{lab}}} {v}");
                }
            }
        }
        o
    }
}

#[cfg(not(feature = "metrics"))]
mod imp {
    use super::*;
    use std::time::Duration;

    /// Without metrics: takes no space and does nothing.
    pub struct Guard;

    #[inline(always)]
    pub fn measure(_: Metric) -> Guard {
        Guard
    }
    #[inline(always)]
    pub fn record(_: Metric, _: Duration) {}
    #[inline(always)]
    pub fn flush() {}
    pub fn snapshot() -> Vec<Totals> {
        Vec::new()
    }
    #[inline(always)]
    pub fn set(_: &'static str, _: &'static str, _: String, _: f64) {}
    #[inline(always)]
    pub fn add(_: &'static str, _: &'static str, _: String, _: f64) {}
    #[inline(always)]
    pub fn counter(_: &'static str, _: &'static str, _: String, _: f64) {}
    pub fn prometheus() -> String {
        String::new()
    }
}

pub use imp::{add, counter, flush, measure, prometheus, record, set, snapshot, Guard};

/// Label value with quotes and backslashes escaped.
pub fn label(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

/// Readable table of the accumulated timings (for the benchmark). Empty without metrics.
pub fn table() -> String {
    use std::fmt::Write;
    let g = snapshot();
    if g.is_empty() {
        return String::new();
    }
    let mut o = String::new();
    let _ = writeln!(
        o,
        "| Block | Parent | Calls | Total (s) | Mean (µs) |\n|---|---|---:|---:|---:|"
    );
    let mut v: Vec<_> = ALL.iter().filter(|m| g[**m as usize].count > 0).collect();
    v.sort_by_key(|m| std::cmp::Reverse(g[**m as usize].ns));
    for m in v {
        let a = &g[*m as usize];
        let _ = writeln!(
            o,
            "| {} | {} | {} | {:.3} | {:.2} |",
            m.name(),
            m.parent(),
            a.count,
            a.ns as f64 * 1e-9,
            a.ns as f64 / a.count as f64 / 1e3
        );
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(1000), 0);
        assert_eq!(bucket(1001), 1);
        assert_eq!(bucket(4000), 1);
        assert_eq!(bucket(4001), 2);
        assert_eq!(bucket(16_000), 2);
        assert_eq!(bucket(16_001), 3);
        assert_eq!(bucket(u64::MAX), NUM_BUCKETS - 1);
        for k in 0..NUM_BUCKETS - 1 {
            let lim = (bucket_limit(k) * 1e9).round() as u64;
            assert_eq!(bucket(lim), k);
            assert_eq!(bucket(lim + 1), k + 1);
        }
    }

    #[test]
    fn parents_exist() {
        for m in ALL {
            let p = m.parent();
            if p.is_empty() || p.ends_with(":inside") {
                continue;
            }
            assert!(ALL.iter().any(|o| o.name() == p), "{} does not exist", p);
        }
    }

    #[cfg(feature = "metrics")]
    #[test]
    fn records_and_exports() {
        {
            let _m = measure(Metric::CityWheel);
        }
        flush();
        let t = prometheus();
        assert!(t.contains("block=\"city.wheel\""));
        assert!(snapshot()[Metric::CityWheel as usize].count >= 1);
    }
}
