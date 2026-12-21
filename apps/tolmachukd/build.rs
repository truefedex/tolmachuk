//! With `sherpa` (shared linking) the sherpa-onnx and ONNX Runtime libraries are
//! copied next to the binary by `sherpa-onnx-sys`. A dependency's linker flags
//! do not reach the final binary, so the runtime search path that lets
//! `tolmachukd` find those libraries beside itself is set here.
fn main() {
    if std::env::var_os("CARGO_FEATURE_SHERPA").is_none() {
        return;
    }
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"),
        Ok("macos") => println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@loader_path"),
        _ => {}
    }
}
