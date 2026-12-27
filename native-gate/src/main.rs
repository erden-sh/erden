use erden_gate::{cli, gate};

fn main() {
    gate::ph("main");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = cli::run(&args);
    std::process::exit(cli::write(&output));
}
