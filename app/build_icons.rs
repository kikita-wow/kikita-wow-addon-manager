// Значки только из оригиналов владельца, без перерисовки:
// окно — assets/Kikita-logo.svg (меняется лишь цвет и равные поля), файл EXE — assets/app-icon.png.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use resvg::{tiny_skia, usvg};

const LIGHT: &str = "#ffffff";
const DARK: &str = "#000000";
/// Точные размеры под масштаб экрана: 16 и 24 логических пикселя при 100–300 %.
const RUNTIME: [u32; 14] = [16, 20, 24, 28, 30, 32, 36, 40, 42, 48, 56, 60, 64, 72];
const EXE: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

/// Знак прямо из SVG: без лишних полей, цвет задан явно.
fn mark(logo: &str, size: u32, color: &str) -> tiny_skia::Pixmap {
    let svg = logo
        .replace("viewBox=\"0 0 24 24\"", "viewBox=\"1.4 1.4 21.2 21.2\"")
        .replace("currentColor", color);
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("SVG значка");
    let mut map = tiny_skia::Pixmap::new(size, size).expect("размер значка");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut map.as_mut(),
    );
    map
}

/// Уменьшение усреднением по площади: тонкие линии не рвутся.
fn shrink(source: &tiny_skia::Pixmap, size: u32) -> tiny_skia::Pixmap {
    let mut out = tiny_skia::Pixmap::new(size, size).expect("размер значка");
    let step = f64::from(source.width()) / f64::from(size);
    let (width, data) = (source.width() as usize, source.data());
    for (i, pixel) in out.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % size, i as u32 / size);
        let (x0, y0) = (f64::from(x) * step, f64::from(y) * step);
        let (x1, y1) = (x0 + step, y0 + step);
        let mut sum = [0.0f64; 4];
        for sy in y0 as usize..(y1.ceil() as usize).min(source.height() as usize) {
            for sx in x0 as usize..(x1.ceil() as usize).min(width) {
                let part = (x1.min(sx as f64 + 1.0) - x0.max(sx as f64))
                    * (y1.min(sy as f64 + 1.0) - y0.max(sy as f64));
                let at = (sy * width + sx) * 4;
                for c in 0..4 {
                    sum[c] += f64::from(data[at + c]) * part;
                }
            }
        }
        for c in 0..4 {
            pixel[c] = (sum[c] / (step * step)).round() as u8;
        }
    }
    out
}

fn straight(map: &tiny_skia::Pixmap) -> Vec<u8> {
    map.pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn ico(images: &[tiny_skia::Pixmap]) -> Vec<u8> {
    let payloads: Vec<Vec<u8>> = images
        .iter()
        .map(|map| {
            let size = map.width();
            if size >= 256 {
                return map.encode_png().expect("PNG");
            }
            let mut data = Vec::new();
            for v in [40, size, size * 2] {
                data.extend(v.to_le_bytes());
            }
            data.extend(1u16.to_le_bytes());
            data.extend(32u16.to_le_bytes());
            data.extend([0u8; 24]);
            for row in straight(map).chunks_exact(size as usize * 4).rev() {
                data.extend(
                    row.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0], p[3]]),
                );
            }
            data.extend(vec![0u8; (size.div_ceil(32) * 4 * size) as usize]);
            data
        })
        .collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (map, data) in images.iter().zip(&payloads) {
        let side = (map.width() % 256) as u8;
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    out.extend(payloads.concat());
    out
}

/// Лист сравнения: оригинал рядом с 16/20/24/32/48 на тёмной и светлой панели, ниже значок EXE.
fn sheet(logo: &str, file: &tiny_skia::Pixmap) -> tiny_skia::Pixmap {
    let mut out = tiny_skia::Pixmap::new(1360, 900).expect("лист");
    let paint = tiny_skia::PixmapPaint {
        quality: tiny_skia::FilterQuality::Nearest,
        ..Default::default()
    };
    for (row, (ground, color)) in [(32u8, LIGHT), (243, DARK)].into_iter().enumerate() {
        let top = row as i32 * 450;
        let mut fill = tiny_skia::Paint::default();
        fill.set_color_rgba8(ground, ground, ground, 255);
        let rect = tiny_skia::Rect::from_xywh(0.0, top as f32, 1360.0, 450.0).expect("фон");
        out.fill_rect(rect, &fill, tiny_skia::Transform::identity(), None);
        let mut put = |map: &tiny_skia::Pixmap, x: i32, y: i32, zoom: f32| {
            out.draw_pixmap(
                0,
                0,
                map.as_ref(),
                &paint,
                tiny_skia::Transform::from_row(zoom, 0.0, 0.0, zoom, x as f32, (top + y) as f32),
                None,
            );
        };
        put(&mark(logo, 240, color), 20, 20, 1.0);
        let mut x = 300;
        for size in [16u32, 20, 24, 32, 48] {
            put(&mark(logo, size, color), x, 20, 1.0);
            put(&mark(logo, size, color), x, 90, 5.0);
            x += size as i32 * 5 + 30;
        }
        let mut x = 20;
        for size in [16u32, 24, 32, 48, 128] {
            put(&shrink(file, size), x, 300, 1.0);
            x += size as i32 + 24;
        }
    }
    out
}

pub fn generate(out: &Path) {
    let logo = fs::read_to_string("assets/Kikita-logo.svg").expect("логотип");
    let file =
        tiny_skia::Pixmap::decode_png(&fs::read("assets/app-icon.png").expect("значок файла"))
            .expect("PNG значка файла");
    let mut code = String::new();
    for (name, color) in [("LIGHT_MARK", LIGHT), ("DARK_MARK", DARK)] {
        let _ = writeln!(
            code,
            "pub static {name}: [(u32, &[u8]); {}] = [",
            RUNTIME.len()
        );
        for size in RUNTIME {
            let file = format!("{name}-{size}.rgba");
            fs::write(out.join(&file), straight(&mark(&logo, size, color))).expect("значок");
            let _ = writeln!(
                code,
                "    ({size}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\"))),"
            );
        }
        code.push_str("];\n");
    }
    fs::write(out.join("icons.rs"), code).expect("icons.rs");
    let images: Vec<_> = EXE.into_iter().map(|size| shrink(&file, size)).collect();
    fs::write(out.join("app.ico"), ico(&images)).expect("app.ico");
    sheet(&logo, &file)
        .save_png(out.join("icon-compare.png"))
        .expect("лист сравнения");
}
