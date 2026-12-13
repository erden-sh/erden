//! `NOW()` as the WebAssembly build computes it.
//!
//! Oxigraph's `js` feature reads the clock as `js_sys::Date::now() / 1000.` (whole milliseconds since the epoch,
//! divided as a double) and converts that double to `xsd:decimal` (oxsdatatypes `since_unix_epoch`), so `NOW()`
//! prints the double's binary expansion: `…T12:00:12.18199999525421056Z`, never the nanoseconds the native clock
//! would give. The `custom-now` feature of oxsdatatypes calls this function instead of its native clock.

use oxsdatatypes::{DayTimeDuration, Decimal, Double, Duration};

/// The seconds since the epoch the WebAssembly build would compute at `milliseconds`.
pub fn wasm_seconds(milliseconds: u64) -> Duration {
    let seconds = Double::from(milliseconds as f64 / 1000.);
    DayTimeDuration::new(Decimal::try_from(seconds).expect("the current time is far in the future"))
        .into()
}

#[unsafe(no_mangle)]
fn custom_ox_now() -> Duration {
    let milliseconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        });
    wasm_seconds(milliseconds)
}
