//! Usage: depth <worker executable> [paren|group|plus|optional] [ceiling]
//! Bisects the nesting depth at which the worker traps, per query shape (a measurement tool, not a test).
use erden_query::worker::{WORKER_ARGUMENT, WorkerCommand, run_batch};
use erden_query::{Format, Outcome, Query};

fn main() {
    let worker = WorkerCommand {
        program: std::env::args().nth(1).expect("worker executable").into(),
        args: vec![WORKER_ARGUMENT.into()],
    };
    let nquads = "<http://e/s> <http://e/p> <http://e/o> <urn:g> .\n";
    let shapes: [(&str, fn(usize) -> String); 4] = [
        ("paren", |n| {
            format!(
                "SELECT * WHERE {{ FILTER({}1{}) }}",
                "(".repeat(n),
                ")".repeat(n)
            )
        }),
        ("group", |n| {
            format!("SELECT * WHERE {}?s ?p ?o{}", "{".repeat(n), "}".repeat(n))
        }),
        ("plus", |n| {
            format!(
                "SELECT * WHERE {{ BIND({} AS ?x) }}",
                vec!["1"; n].join("+")
            )
        }),
        ("optional", |n| {
            format!(
                "SELECT * WHERE {{ ?s ?p ?o {}{} }}",
                "OPTIONAL { ?s ?p ?o ".repeat(n),
                "}".repeat(n)
            )
        }),
    ];
    let only = std::env::args().nth(2);
    let ceiling: usize = std::env::args()
        .nth(3)
        .map_or(400_000, |text| text.parse().expect("a ceiling"));
    for (name, shape) in shapes {
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let ok = |n: usize| {
            let query = Query {
                text: shape(n),
                default_graph: vec!["urn:g".into()],
                named_graphs: vec!["urn:g".into()],
                format: Format::Json,
            };
            !matches!(
                run_batch(&worker, nquads, &[query], 600_000)[0],
                Outcome::Unavailable(_)
            )
        };
        let (mut low, mut high) = (1usize, ceiling);
        if ok(high) {
            println!("{name}: no trap up to {high}");
            continue;
        }
        while high - low > 1 {
            let mid = (low + high) / 2;
            if ok(mid) { low = mid } else { high = mid }
        }
        println!("{name}: last answered {low}, first trap {high}");
    }
}
