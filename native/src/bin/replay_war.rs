//! Replays a recorded war through this build's units lane, open loop (see
//! `exec_units::replay_cli` for the arguments).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(hoi4_live_native::exec_units::replay_cli::main(&args));
}
