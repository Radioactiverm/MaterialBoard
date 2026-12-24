use std::{env, fs, path::Path};

use resvg::{tiny_skia, usvg};

const LOGO: &str = "assets/io.github.radioactiverm.MaterialBoard.svg";

fn main() {
    slint_build::compile("ui/app.slint").expect("the interface should compile");
    tray_icons();
}

/// Draws the logo as raw ARGB for the tray. Sending pixels means the panel never has to
/// find the icon by name, which can leave a blank gap right after installing.
fn tray_icons() {
    println!("cargo:rerun-if-changed={LOGO}");
    let svg = fs::read(LOGO).expect("the logo exists");
    let logo = usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("a valid SVG");
    for size in [22u32, 44, 64] {
        let mut canvas = tiny_skia::Pixmap::new(size, size).expect("not empty");
        let scale = size as f32 / logo.size().width();
        let fit = tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&logo, fit, &mut canvas.as_mut());
        let argb: Vec<u8> = canvas
            .pixels()
            .iter()
            .map(|p| p.demultiply())
            .flat_map(|p| [p.alpha(), p.red(), p.green(), p.blue()])
            .collect();
        let out = env::var_os("OUT_DIR").expect("set by cargo");
        fs::write(Path::new(&out).join(format!("tray-{size}.argb")), argb).expect("writable");
    }
}
