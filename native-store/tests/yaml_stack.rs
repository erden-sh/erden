//! The YAML port must not overflow an ordinary thread's stack however deep the document nests: parsing, `toJS` and
//! dropping the document all run here on a 2 MiB thread (the default for spawned threads), in debug builds too.

use erden_store::yaml::{parse_document, to_js};

fn deep_inputs() -> Vec<(String, String)> {
    let mut inputs = Vec::new();
    for depth in [500, 1500, 3000, 20_000] {
        inputs.push((
            format!("compact-seq-dedent-{depth}"),
            format!("{}v\n- w\n", "- ".repeat(depth)),
        ));
        inputs.push((
            format!("compact-seq-{depth}"),
            format!("{}v\n", "- ".repeat(depth)),
        ));
        inputs.push((
            format!("flow-seq-{depth}"),
            format!("{}a{}", "[".repeat(depth), "]".repeat(depth)),
        ));
        inputs.push((format!("flow-seq-open-{depth}"), "[".repeat(depth)));
        inputs.push((
            format!("flow-map-{depth}"),
            format!("{}b{}", "{a: ".repeat(depth), "}".repeat(depth)),
        ));
        inputs.push((
            format!("explicit-key-{depth}"),
            format!("{}a\n: b\n", "? ".repeat(depth)),
        ));
        inputs.push((
            format!("mixed-{depth}"),
            format!("{}x\ntop: 1\n", "- [".repeat(depth)),
        ));
    }
    for depth in [200, 1000, 1600] {
        let staircase: Vec<String> = (0..depth)
            .map(|i| format!("{}k{i}:", " ".repeat(i)))
            .collect();
        inputs.push((
            format!("block-map-dedent-{depth}"),
            format!("{} v\ntop: x\n", staircase.join("\n")),
        ));
        let seqs: Vec<String> = (0..depth).map(|i| format!("{}-", "  ".repeat(i))).collect();
        inputs.push((
            format!("block-seq-dedent-{depth}"),
            format!("{} v\n- w\n", seqs.join("\n")),
        ));
    }
    inputs
}

#[test]
fn deep_documents_fit_an_ordinary_thread_stack() {
    for (label, text) in deep_inputs() {
        let outcome = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let document = parse_document(&text);
                let resource_exhausted = document
                    .errors
                    .iter()
                    .any(|e| e.code == "RESOURCE_EXHAUSTION");
                let converted = to_js(&document, 100).is_ok();
                drop(document);
                (resource_exhausted, converted)
            })
            .expect("spawn")
            .join();
        assert!(outcome.is_ok(), "{label} panicked");
    }
}
