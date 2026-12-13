//! Start Wattwerk with the local installation and its configured services.
fn main() {
    std::process::exit(eos_server::launch::main(false));
}
