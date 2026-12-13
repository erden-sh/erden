//! The entailed regime from the entailment cache against the Node.js CLI's goldens (scripts/capture.mjs): with the
//! cache the Node.js CLI left after a cold run, native-query prepares the same dataset and labels; with an empty
//! cache it refuses, so the caller runs the Node.js CLI.

use std::fs;
use std::path::{Path, PathBuf};

use erden_query::dataset::entailment::{
    DEFAULT_REASONER_LIMITS, QueryOptions, ReasonerPin, Regime, prepare,
};
use erden_query::engine::seed_hex;
use erden_query::harness::scratch_project;
use serde_json::Value;

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    )
    .unwrap()
}

#[test]
fn the_entailment_cache_answers_as_the_node_cli() {
    let corpus = read_json(&crate_path("tests/corpus/corpus.json"));
    let goldens = crate_path("tests/goldens/entailment");
    let toolchain = read_json(&goldens.join("toolchain.json"));
    let reasoner = ReasonerPin {
        version: toolchain["reasoner"]["version"]
            .as_str()
            .unwrap()
            .to_owned(),
        sha256: toolchain["reasoner"]["sha256"].as_str().unwrap().to_owned(),
    };
    let scratch = std::env::temp_dir().join(format!(
        "erden-query-entailment-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&scratch);
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in corpus["entailment"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let golden = read_json(&goldens.join(format!("{name}.json")));
        let root = scratch_project(
            &crate_path("tests/corpus"),
            case["project"].as_str().unwrap(),
            &scratch.join(name),
        )
        .unwrap();
        let regime = match case["regime"].as_str().unwrap() {
            "asserted" => Some(Regime::Asserted),
            "entailed" => Some(Regime::Entailed),
            _ => None,
        };
        let cache = scratch.join(name).join("cache");
        fs::create_dir_all(&cache).unwrap();
        let options = QueryOptions {
            regime,
            reasoner: reasoner.clone(),
            limits: DEFAULT_REASONER_LIMITS,
            cache_directory: Some(cache.clone()),
            locator_alias: Some((
                root.to_str().unwrap().to_owned(),
                golden["root"].as_str().unwrap().to_owned(),
            )),
        };

        // Cold: no entry, so only the asserted regime is answered natively.
        let cold = prepare(&root, &options);
        match (regime, &cold) {
            (Some(Regime::Asserted), Ok(prepared)) if prepared.summary() == golden["cold"] => {}
            (Some(Regime::Asserted), _) => failures.push(format!("{name} cold: {cold:?}")),
            (_, Err(_)) => {}
            (_, Ok(prepared)) => failures.push(format!(
                "{name} cold: answered without an entry: {:?}",
                prepared.summary()
            )),
        }

        // Warm: the files the Node.js CLI's cold run wrote. A failure it does not keep (a machine failure, or a
        // refusal Erden's own code decides) leaves none, so the warm run reasons again: still the Node.js CLI's.
        let files = golden["cacheFiles"].as_object().unwrap();
        for (file, text) in files {
            fs::write(cache.join(file), text.as_str().unwrap()).unwrap();
        }
        if files.is_empty() && regime != Some(Regime::Asserted) {
            match prepare(&root, &options) {
                Err(_) => checked += 1,
                Ok(prepared) => failures.push(format!(
                    "{name} warm: answered without an entry: {:?}",
                    prepared.summary()
                )),
            }
            continue;
        }
        match prepare(&root, &options) {
            Err(refusal) => failures.push(format!("{name} warm: refused: {refusal:?}")),
            Ok(prepared) => {
                if prepared.summary() != golden["warm"] {
                    failures.push(format!(
                        "{name} warm:\n  expected {}\n  got      {}",
                        golden["warm"],
                        prepared.summary()
                    ));
                } else if seed_hex(&prepared.project.dataset.nquads)
                    != golden["warmNquadsSha256"].as_str().unwrap()
                {
                    failures.push(format!("{name} warm: the N-Quads differ"));
                } else {
                    checked += 1;
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&scratch);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(checked > 0);
}

/// An entry the Node.js CLI would not decode is a miss here too, so the Node.js CLI reasons.
#[test]
fn entries_the_node_cli_would_not_read_are_misses() {
    let goldens = crate_path("tests/goldens/entailment");
    let toolchain = read_json(&goldens.join("toolchain.json"));
    let reasoner = ReasonerPin {
        version: toolchain["reasoner"]["version"]
            .as_str()
            .unwrap()
            .to_owned(),
        sha256: toolchain["reasoner"]["sha256"].as_str().unwrap().to_owned(),
    };
    let scratch = std::env::temp_dir().join(format!(
        "erden-query-entailment-miss-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&scratch);
    let mut cases: Vec<(&str, &str, Box<dyn Fn(&mut Value)>)> = vec![
        (
            "pass-default",
            "ntriples digest",
            Box::new(|entry| entry["ntriplesSha256"] = "0".repeat(64).into()),
        ),
        (
            "pass-default",
            "schema",
            Box::new(|entry| entry["schema"] = "erden.entailment-cache/v1".into()),
        ),
        (
            "pass-default",
            "fractional count",
            Box::new(|entry| entry["statementCount"] = 1.5.into()),
        ),
        (
            "pass-default",
            "empty digest",
            Box::new(|entry| entry["inputDigest"] = "".into()),
        ),
        (
            "pass-default",
            "no profile",
            Box::new(|entry| entry["profile"] = Value::Null),
        ),
        (
            "pass-default",
            "other reasoner version",
            Box::new(|entry| entry["reasoner"]["version"] = "0.0.1".into()),
        ),
        (
            "pass-default",
            "other calculus digest",
            Box::new(|entry| {
                entry["reasoner"]["calculusDigest"] = format!("sha256:{}", "0".repeat(64)).into()
            }),
        ),
        (
            "pass-default",
            "other reasoner name",
            Box::new(|entry| entry["reasoner"]["name"] = "another".into()),
        ),
        (
            "pass-default",
            "other profile",
            Box::new(|entry| entry["profile"]["id"] = "another-profile".into()),
        ),
        (
            "pass-default",
            "other profile digest",
            Box::new(|entry| {
                entry["profile"]["digest"] = format!("sha256:{}", "0".repeat(64)).into()
            }),
        ),
        (
            "pass-default",
            "unqualified input digest",
            Box::new(|entry| entry["inputDigest"] = "forged".into()),
        ),
        (
            "pass-default",
            "unqualified certificate digest",
            Box::new(|entry| entry["certificateDigest"] = "forged".into()),
        ),
        (
            "inconsistent-default",
            "other limits",
            Box::new(|entry| entry["limits"]["maxInferences"] = 1.into()),
        ),
        (
            "inconsistent-default",
            "empty cause",
            Box::new(|entry| entry["cause"] = "".into()),
        ),
    ];
    for (index, (name, what, tamper)) in cases.drain(..).enumerate() {
        let golden = read_json(&goldens.join(format!("{name}.json")));
        let directory = scratch.join(index.to_string());
        let root = scratch_project(
            &crate_path("tests/corpus"),
            if name.starts_with("pass") {
                "pass"
            } else {
                "entail-inconsistent"
            },
            &directory,
        )
        .unwrap();
        let cache = directory.join("cache");
        fs::create_dir_all(&cache).unwrap();
        for (file, text) in golden["cacheFiles"].as_object().unwrap() {
            let mut entry: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
            tamper(&mut entry);
            fs::write(cache.join(file), serde_json::to_string(&entry).unwrap()).unwrap();
        }
        let options = QueryOptions {
            regime: None,
            reasoner: reasoner.clone(),
            limits: DEFAULT_REASONER_LIMITS,
            cache_directory: Some(cache),
            locator_alias: Some((
                root.to_str().unwrap().to_owned(),
                golden["root"].as_str().unwrap().to_owned(),
            )),
        };
        assert!(prepare(&root, &options).is_err(), "{name}: {what} was read");
    }
    let _ = fs::remove_dir_all(&scratch);
}

/// A cache entry the guarded reader will not read (through a symbolic link, a FIFO) is a refusal, never a hit and never
/// a wait: the Node.js CLI decides.
#[cfg(unix)]
#[test]
fn entries_through_a_link_or_a_fifo_are_refused() {
    let goldens = crate_path("tests/goldens/entailment");
    let toolchain = read_json(&goldens.join("toolchain.json"));
    let reasoner = ReasonerPin {
        version: toolchain["reasoner"]["version"]
            .as_str()
            .unwrap()
            .to_owned(),
        sha256: toolchain["reasoner"]["sha256"].as_str().unwrap().to_owned(),
    };
    let golden = read_json(&goldens.join("pass-default.json"));
    let scratch = std::env::temp_dir().join(format!(
        "erden-query-entailment-guarded-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&scratch);
    for kind in ["regular", "link", "fifo"] {
        let directory = scratch.join(kind);
        let root = scratch_project(&crate_path("tests/corpus"), "pass", &directory).unwrap();
        let cache = directory.join("cache");
        fs::create_dir_all(&cache).unwrap();
        for (file, text) in golden["cacheFiles"].as_object().unwrap() {
            let path = cache.join(file);
            match kind {
                "link" => {
                    let target = directory.join("entry.json");
                    fs::write(&target, text.as_str().unwrap()).unwrap();
                    std::os::unix::fs::symlink(&target, &path).unwrap();
                }
                "fifo" => {
                    let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
                    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                }
                _ => fs::write(&path, text.as_str().unwrap()).unwrap(),
            }
        }
        let options = QueryOptions {
            regime: None,
            reasoner: reasoner.clone(),
            limits: DEFAULT_REASONER_LIMITS,
            cache_directory: Some(cache),
            locator_alias: Some((
                root.to_str().unwrap().to_owned(),
                golden["root"].as_str().unwrap().to_owned(),
            )),
        };
        assert_eq!(
            prepare(&root, &options).is_ok(),
            kind == "regular",
            "{kind}"
        );
    }
    let _ = fs::remove_dir_all(&scratch);
}
