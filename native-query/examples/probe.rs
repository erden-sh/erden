fn main() {
    let text = std::env::args().nth(1).unwrap();
    let query = erden_query::Query {
        text,
        default_graph: vec![],
        named_graphs: vec![],
        format: erden_query::Format::Json,
    };
    for outcome in erden_query::engine::run_in_process("", &[query], 64 << 20) {
        println!("{outcome:?}");
    }
}
