use qrcode::{Color, QrCode};

pub fn qr_png(text: &str) -> Result<Vec<u8>, String> {
    let code = QrCode::new(text.as_bytes()).map_err(|e| format!("qr error: {e}"))?;
    let w = code.width();
    let scale = 6usize;
    let margin = 2usize;
    let dim = (w + margin * 2) * scale;
    let mut buf = vec![255u8; dim * dim];

    for y in 0..w {
        for x in 0..w {
            if code[(x, y)] == Color::Dark {
                let px0 = (x + margin) * scale;
                let py0 = (y + margin) * scale;
                for dy in 0..scale {
                    let row = (py0 + dy) * dim;
                    for dx in 0..scale {
                        buf[row + px0 + dx] = 0;
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, dim as u32, dim as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&buf).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

pub fn qr_ansi(text: &str) -> String {
    let Ok(code) = QrCode::new(text.as_bytes()) else {
        return String::new();
    };
    let w = code.width();
    let margin = 2isize;
    let total = (w as isize) + margin * 2;
    let dark = |x: isize, y: isize| -> bool {
        if x < margin || y < margin || x >= margin + w as isize || y >= margin + w as isize {
            false
        } else {
            code[((x - margin) as usize, (y - margin) as usize)] == Color::Dark
        }
    };

    let mut s = String::new();
    let mut y = 0isize;
    while y < total {
        for x in 0..total {
            let top = dark(x, y);
            let bot = y + 1 < total && dark(x, y + 1);
            // White background in terminal QR needs inverted blocks
            s.push(match (top, bot) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            });
        }
        s.push('\n');
        y += 2;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_png_and_ansi_qr() {
        let png = qr_png("http://192.168.1.10:8765/pair?t=testtoken").unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let ansi = qr_ansi("http://192.168.1.10:8765/pair?t=testtoken");
        assert!(ansi.contains('█'));
    }
}
