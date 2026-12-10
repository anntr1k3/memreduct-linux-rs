// 3x5 Bitmap Font for Digits 0-9
// Each digit is represented as 15 bits (3 columns x 5 rows)
pub const DIGITS: [u16; 10] = [
    0b111_101_101_101_111, // 0
    0b010_110_010_010_111, // 1
    0b111_001_111_100_111, // 2
    0b111_001_111_001_111, // 3
    0b101_101_111_001_001, // 4
    0b111_100_111_001_111, // 5
    0b111_100_111_101_111, // 6
    0b111_001_001_010_010, // 7
    0b111_101_111_101_111, // 8
    0b111_101_111_001_111, // 9
];

pub fn generate_icon_pixels(pct: u32) -> Vec<u8> {
    const WIDTH: usize = 24;
    const HEIGHT: usize = 24;
    let mut pixels = vec![0u8; WIDTH * HEIGHT * 4];

    let pct = pct.min(99);

    // Monochrome crisp gauge bar at the bottom
    let (gauge_r, gauge_g, gauge_b) = (225, 228, 235);

    // Dark rounded background
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let idx = (y * WIDTH + x) * 4;
            let is_corner = (x <= 1 && y <= 1)
                || (x >= WIDTH - 2 && y <= 1)
                || (x <= 1 && y >= HEIGHT - 2)
                || (x >= WIDTH - 2 && y >= HEIGHT - 2);

            if !is_corner {
                pixels[idx] = 255; // Alpha
                pixels[idx + 1] = 26; // R
                pixels[idx + 2] = 28; // G
                pixels[idx + 3] = 32; // B
            }
        }
    }

    // Dynamic horizontal gauge at the bottom (y = 20..22)
    let bar_width = ((pct as f64 / 100.0) * (WIDTH - 4) as f64).round() as usize;
    for y in 20..22 {
        for x in 2..(2 + bar_width) {
            if x < WIDTH - 2 {
                let idx = (y * WIDTH + x) * 4;
                pixels[idx] = 255;
                pixels[idx + 1] = gauge_r;
                pixels[idx + 2] = gauge_g;
                pixels[idx + 3] = gauge_b;
            }
        }
    }

    // Render 2-digit percentage
    let tens = (pct / 10) as usize;
    let ones = (pct % 10) as usize;

    let d1 = DIGITS[tens];
    let d2 = DIGITS[ones];

    // Left digit at x=5, y=6 (scales 2x -> 6x10 pixels)
    draw_digit(&mut pixels, WIDTH, 5, 6, d1, [255, 255, 255]);
    // Right digit at x=13, y=6
    draw_digit(&mut pixels, WIDTH, 13, 6, d2, [255, 255, 255]);

    pixels
}

fn draw_digit(
    pixels: &mut [u8],
    width: usize,
    start_x: usize,
    start_y: usize,
    glyph: u16,
    color: [u8; 3],
) {
    for row in 0..5 {
        for col in 0..3 {
            let bit_idx = (4 - row) * 3 + (2 - col);
            if (glyph & (1 << bit_idx)) != 0 {
                let px = start_x + col * 2;
                let py = start_y + row * 2;

                for dy in 0..2 {
                    for dx in 0..2 {
                        let idx = ((py + dy) * width + (px + dx)) * 4;
                        if idx + 3 < pixels.len() {
                            pixels[idx] = 255;
                            pixels[idx + 1] = color[0];
                            pixels[idx + 2] = color[1];
                            pixels[idx + 3] = color[2];
                        }
                    }
                }
            }
        }
    }
}
