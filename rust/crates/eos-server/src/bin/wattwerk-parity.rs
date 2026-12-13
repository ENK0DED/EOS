//! Isolated loopback fixture server for the parity replay client.
fn main() {
    std::process::exit(eos_server::launch::main(true));
}
