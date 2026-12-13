//! The release query parser against the TypeScript parser's goldens (scripts/capture-release-query.mjs): every
//! expanded corpus case must give the same rejection reason, or the same form, canonical text, engine text, digest,
//! projection and variables.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use erden_query::release_query::{
    ParsedReleaseQuery, REJECTION_REASONS, Rejection, decode_release_query_bytes,
    parse_release_query, parse_release_query_utf16, registry_refusal,
};
use serde_json::{Value, json};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read_text(path: &str) -> Vec<u16> {
    let bytes =
        std::fs::read(repository().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"));
    // `readFileSync(path, 'utf8')`: the corpus files are valid UTF-8.
    String::from_utf8(bytes)
        .expect("UTF-8 corpus file")
        .encode_utf16()
        .collect()
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// mulberry32 of corpus.test.ts, in 32-bit wrapping arithmetic as `Math.imul` and `>>> 0` compute it.
struct Mulberry32(u32);

impl Mulberry32 {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut value = self.0;
        value = (value ^ (value >> 15)).wrapping_mul(value | 1);
        value ^= value.wrapping_add((value ^ (value >> 7)).wrapping_mul(value | 61));
        f64::from(value ^ (value >> 14)) / 4_294_967_296.0
    }
}

/// `Math.floor(random() * n)` for a non-negative n.
fn pick(random: &mut Mulberry32, n: usize) -> usize {
    (random.next() * n as f64).floor() as usize
}

/// `text.slice(start, end)` with JavaScript's clamping.
fn slice(text: &[u16], start: usize, end: usize) -> &[u16] {
    let end = end.min(text.len());
    let start = start.min(end);
    &text[start..end]
}

fn mutate(base: &[u16], random: &mut Mulberry32, fragments: &[Vec<u16>]) -> Vec<u16> {
    let mut text = base.to_vec();
    let edits = 1 + pick(random, 3);
    for _ in 0..edits {
        let at = pick(random, text.len() + 1);
        let choice = random.next();
        let mut next = slice(&text, 0, at).to_vec();
        if choice < 0.35 {
            let length = 1 + pick(random, 6);
            next.extend_from_slice(slice(&text, at + length, usize::MAX));
        } else if choice < 0.8 {
            let fragment = &fragments[pick(random, fragments.len())];
            next.extend_from_slice(fragment);
            next.extend_from_slice(slice(&text, at, usize::MAX));
        } else {
            let length = 1 + pick(random, 12);
            let repeated = slice(&text, at, at + length);
            next.extend_from_slice(repeated);
            next.extend_from_slice(repeated);
            next.extend_from_slice(slice(&text, at + length, usize::MAX));
        }
        text = next;
    }
    text
}

fn part(spec: &Value, index: u64, output: &mut Vec<u16>) {
    if let Some(text) = spec.as_str() {
        output.extend(text.encode_utf16());
    } else if let Some(unit) = spec.get("unit") {
        output.push(u16::try_from(unit.as_u64().expect("unit")).expect("UTF-16 unit"));
    } else if let Some(offset) = spec.get("index") {
        output.extend(
            (index + offset.as_u64().expect("index offset"))
                .to_string()
                .encode_utf16(),
        );
    } else if let Some(parts) = spec.get("concat") {
        for item in parts.as_array().expect("concat parts") {
            part(item, index, output);
        }
    } else if let Some(parts) = spec.get("repeat") {
        let times = spec["times"].as_u64().expect("repeat times");
        let separator = utf16(spec.get("separator").and_then(Value::as_str).unwrap_or(""));
        for round in 0..times {
            if round > 0 {
                output.extend_from_slice(&separator);
            }
            for item in parts.as_array().expect("repeat parts") {
                part(item, round, output);
            }
        }
    } else {
        panic!("unknown corpus part {spec}");
    }
}

/// A query text in UTF-16 code units, or a transport body that `decodeReleaseQueryBytes` decodes first.
enum Case {
    Text(Vec<u16>),
    Bytes(Vec<u8>),
}

fn expand(spec: &Value, output: &mut Vec<Case>) {
    if let Some(items) = spec.get("bytes") {
        let mut bytes = Vec::new();
        for item in items.as_array().expect("bytes items") {
            if let Some(byte) = item.as_u64() {
                bytes.push(u8::try_from(byte).expect("a byte"));
            } else {
                let mut text = Vec::new();
                part(item, 0, &mut text);
                bytes.extend(
                    String::from_utf16(&text)
                        .expect("well-formed bytes part")
                        .into_bytes(),
                );
            }
        }
        output.push(Case::Bytes(bytes));
    } else if let Some(file) = spec.get("file") {
        output.push(Case::Text(read_text(file.as_str().expect("file path"))));
    } else if let Some(mutants) = spec.get("mutants") {
        let manifest_path = mutants["manifest"].as_str().expect("manifest path");
        let manifest: Value = serde_json::from_slice(
            &std::fs::read(repository().join(manifest_path)).expect("manifest"),
        )
        .unwrap();
        let directory = Path::new(manifest_path)
            .parent()
            .expect("manifest directory");
        let bases: Vec<Vec<u16>> = manifest["accepted"]
            .as_array()
            .expect("accepted fixtures")
            .iter()
            .map(|name| {
                read_text(
                    directory
                        .join("accepted")
                        .join(name.as_str().unwrap())
                        .to_str()
                        .unwrap(),
                )
            })
            .collect();
        let fragments: Vec<Vec<u16>> = mutants["fragments"]
            .as_array()
            .expect("fragments")
            .iter()
            .map(|item| utf16(item.as_str().unwrap()))
            .collect();
        let mut random = Mulberry32(
            u32::try_from(mutants["seed"].as_u64().expect("seed")).expect("32-bit seed"),
        );
        for index in 0..mutants["count"].as_u64().expect("count") as usize {
            output.push(Case::Text(mutate(
                &bases[index % bases.len()],
                &mut random,
                &fragments,
            )));
        }
    } else {
        let mut text = Vec::new();
        part(spec, 0, &mut text);
        output.push(Case::Text(text));
    }
}

fn outcome(parsed: &Result<ParsedReleaseQuery, Rejection>) -> Value {
    match parsed {
        Err(rejection) => json!({ "reason": rejection.reason }),
        Ok(parsed) => json!({
            "form": parsed.form.as_str(),
            "canonical": parsed.canonical,
            "engineQuery": parsed.engine_query,
            "querySha256": parsed.query_sha256,
            "projection": parsed.projection,
            "variables": parsed.variables,
        }),
    }
}

fn preview(case: &Case) -> String {
    match case {
        Case::Text(text) => {
            let shown: String = char::decode_utf16(text.iter().copied().take(100))
                .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
            format!("{shown:?}{}", if text.len() > 100 { "..." } else { "" })
        }
        Case::Bytes(bytes) => format!(
            "bytes {:?}",
            String::from_utf8_lossy(&bytes[..bytes.len().min(100)])
        ),
    }
}

fn run() {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/release-query.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let golden: Value = serde_json::from_slice(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/release-query.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let mut texts = Vec::new();
    for spec in corpus["cases"].as_array().expect("corpus cases") {
        expand(spec, &mut texts);
    }
    let expected = golden["cases"].as_array().expect("golden cases");
    assert_eq!(
        texts.len(),
        expected.len(),
        "corpus and goldens differ in size: recapture the goldens"
    );

    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    let mut mismatches = Vec::new();
    for (index, (case, expected)) in texts.iter().zip(expected).enumerate() {
        let parsed = match case {
            Case::Text(text) => parse_release_query_utf16(text),
            Case::Bytes(bytes) => decode_release_query_bytes(bytes).and_then(parse_release_query),
        };
        let actual = outcome(&parsed);
        if let Err(rejection) = &parsed {
            assert!(REJECTION_REASONS.contains(&rejection.reason));
        }
        // The `&str` entry point and registryRefusal agree with the code-unit one wherever the text is a Rust string.
        if let Case::Text(text) = case
            && let Ok(string) = String::from_utf16(text)
        {
            assert_eq!(
                outcome(&parse_release_query(&string)),
                actual,
                "case {index}: &str and UTF-16 differ"
            );
            assert_eq!(
                registry_refusal(&string).as_deref(),
                parsed.as_ref().err().map(|rejection| rejection.reason)
            );
        }
        *tally
            .entry(
                actual
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("accepted")
                    .to_owned(),
            )
            .or_default() += 1;
        if &actual != expected {
            mismatches.push(format!(
                "case {index} {}\n  expected {expected}\n  actual   {actual}",
                preview(case)
            ));
        }
    }
    println!(
        "release query corpus: {} cases, {} mismatches",
        texts.len(),
        mismatches.len()
    );
    for (key, count) in &tally {
        println!("  {key}: {count}");
    }
    for mismatch in mismatches.iter().take(40) {
        println!("{mismatch}");
    }
    let unseen: Vec<&str> = REJECTION_REASONS
        .iter()
        .copied()
        .filter(|reason| !tally.contains_key(*reason))
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} of {} cases differ from the goldens",
        mismatches.len(),
        texts.len()
    );
    assert!(unseen.is_empty(), "the corpus never hits {unseen:?}");
}

#[test]
fn release_query_matches_the_typescript_parser() {
    run();
}
