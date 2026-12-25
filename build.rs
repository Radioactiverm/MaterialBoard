use std::{env, fs, path::PathBuf};

use resvg::{tiny_skia, usvg};

const LOGO: &str = "assets/io.github.radioactiverm.MaterialBoard.svg";

fn main() {
    slint_build::compile("ui/app.slint").expect("the interface should compile");
    println!("cargo:rerun-if-changed={LOGO}");
    let svg = fs::read(LOGO).expect("the logo exists");
    let logo = usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("a valid SVG");
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => windows_details(&logo),
        _ => tray_icons(&logo),
    }
}

fn out(name: &str) -> PathBuf {
    PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo")).join(name)
}

fn draw(logo: &usvg::Tree, size: u32) -> Vec<tiny_skia::ColorU8> {
    let mut canvas = tiny_skia::Pixmap::new(size, size).expect("not empty");
    let scale = size as f32 / logo.size().width();
    let fit = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(logo, fit, &mut canvas.as_mut());
    canvas.pixels().iter().map(|p| p.demultiply()).collect()
}

/// Draws the logo as raw ARGB for the tray. Sending pixels means the panel never has to
/// find the icon by name, which can leave a blank gap right after installing.
fn tray_icons(logo: &usvg::Tree) {
    for size in [22, 44, 64] {
        let argb: Vec<u8> = draw(logo, size)
            .iter()
            .flat_map(|p| [p.alpha(), p.red(), p.green(), p.blue()])
            .collect();
        fs::write(out(&format!("tray-{size}.argb")), argb).expect("writable");
    }
}

/// The icon, name and version that Windows shows for the program.
fn windows_details(logo: &usvg::Tree) {
    let icon = out("logo.ico");
    fs::write(&icon, ico(logo, &[16, 20, 24, 32, 40, 48, 64, 256])).expect("writable");
    winresource::WindowsResource::new()
        .set_icon_with_id(icon.to_str().expect("a readable path"), "1")
        .set("ProductName", "MaterialBoard")
        .set("FileDescription", "MaterialBoard")
        .set("LegalCopyright", "GNU GPL, version 3 or later")
        .compile()
        .expect("the resource compiler (rc or llvm-rc) should be installed");
}

/// An icon file with uncompressed pictures, which every version of Windows reads.
fn ico(logo: &usvg::Tree, sizes: &[u32]) -> Vec<u8> {
    let mut head = [0u16, 1, sizes.len() as u16].map(u16::to_le_bytes).concat();
    let mut pictures = vec![];
    for &size in sizes {
        let start = pictures.len();
        // The height counts double, for a mask that is empty because the colours have alpha.
        for n in [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            pictures.extend(n.to_le_bytes());
        }
        for row in draw(logo, size).chunks(size as usize).rev() {
            pictures.extend(
                row.iter()
                    .flat_map(|p| [p.blue(), p.green(), p.red(), p.alpha()]),
            );
        }
        let mask = size.div_ceil(32) * 4 * size;
        pictures.extend(vec![0; mask as usize]);
        let side = size as u8; // 256 is written as 0
        head.extend([side, side, 0, 0, 1, 0, 32, 0]);
        head.extend(((pictures.len() - start) as u32).to_le_bytes());
        head.extend((6 + 16 * sizes.len() as u32 + start as u32).to_le_bytes());
    }
    [head, pictures].concat()
}
