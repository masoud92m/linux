fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(err) = pm3::cli::run_cli(args) {
        eprintln!("[PM3][ERROR] {err}");
        std::process::exit(1);
    }
}
