//! `std/time/native`: the Rust part of `std/time` *(see `time.lks` and
//! `ideas/stdlib/time.md`)*. The current time is always here, and dates and
//! zones come with the `dates` feature *(see `dates.rs`)*.

use super::{Args, Exports};
use crate::value::Value;

pub fn register(m: &mut Exports) {
    m.function("now", |_, values| {
        Args::new("time::now", values, 0, 0)?;
        let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        Ok(Value::Int(millis))
    });
    // Milliseconds, with a fraction, on a clock that only moves forward, from the first time it's read
    m.function("clock", |_, values| {
        Args::new("time::clock", values, 0, 0)?;
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(std::time::Instant::now);
        Ok(Value::Float(start.elapsed().as_secs_f64() * 1000.0))
    });
    #[cfg(feature = "dates")]
    super::dates::register(m);
}
