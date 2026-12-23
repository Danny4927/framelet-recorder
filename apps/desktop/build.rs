#![forbid(unsafe_code)]

//! Build script that compiles the Framelet Slint user interface.

fn main() -> Result<(), slint_build::CompileError> {
    slint_build::compile("ui/main.slint")
}
