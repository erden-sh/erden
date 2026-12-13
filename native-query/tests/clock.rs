//! `NOW()` has the WebAssembly build's precision: whole milliseconds through a double.

use std::str::FromStr;

use oxsdatatypes::{DateTime, DayTimeDuration, Decimal};
use serde_json::Value;

/// The milliseconds a `NOW()` value was computed from, and whether the WebAssembly formula gives it back exactly.
fn round_trips(value: &str) -> bool {
    let epoch = DateTime::from_str("1970-01-01T00:00:00Z").unwrap();
    let instant = DateTime::from_str(value).unwrap();
    let seconds: Decimal = instant.checked_sub(epoch).unwrap().as_seconds();
    let milliseconds = (seconds.to_string().parse::<f64>().unwrap() * 1000.0).round() as u64;
    let rebuilt = epoch
        .checked_add_day_time_duration(
            DayTimeDuration::try_from(erden_query::clock::wasm_seconds(milliseconds)).unwrap(),
        )
        .unwrap();
    rebuilt.to_string() == value
}

fn now_value(json: &str) -> String {
    let value: Value = serde_json::from_str(json).unwrap();
    value["results"]["bindings"][0]["now"]["value"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn the_node_cli_now_follows_the_formula() {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/goldens/now.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let value = now_value(golden["text"].as_str().unwrap());
    assert!(round_trips(&value), "{value}");
}

#[test]
fn native_now_follows_the_formula() {
    let query = erden_query::Query {
        text: "SELECT (NOW() AS ?now) WHERE {}".into(),
        default_graph: vec![],
        named_graphs: vec![],
        format: erden_query::Format::Json,
    };
    // Several samples: a nanosecond clock would round-trip only by chance.
    for _ in 0..5 {
        let outcomes =
            erden_query::engine::run_in_process("", std::slice::from_ref(&query), 8 << 20);
        let erden_query::Outcome::Complete { text, .. } = &outcomes[0] else {
            panic!("{outcomes:?}")
        };
        let value = now_value(text);
        assert!(round_trips(&value), "{value}");
    }
}
