#[cfg(windows)]
fn main() {
    if let Err(e) = gx_native_host::compat::run(std::env::args().skip(1)) {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}
