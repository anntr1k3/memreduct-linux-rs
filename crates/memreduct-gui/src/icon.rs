use std::sync::Arc;

/// Generates a 32x32 icon for the Mem Reduct window representing a RAM module with LED indicators.
pub fn generate_app_icon() -> Arc<egui::IconData> {
    const W: usize = 32;
    const H: usize = 32;
    let mut rgba = vec![0u8; W * H * 4];

    for y in 0..H {
        for x in 0..W {
            let idx = (y * W + x) * 4;

            // Outer rounded rect for RAM module (x: 2..30, y: 6..26)
            if (2..30).contains(&x) && (6..26).contains(&y) {
                // Background dark slate body
                rgba[idx] = 30;
                rgba[idx + 1] = 41;
                rgba[idx + 2] = 59;
                rgba[idx + 3] = 255;

                // Silver/titanium connector pins at bottom (y: 23..26) with periodic notches
                if y >= 23 {
                    if (x % 3 != 0) && !(14..=17).contains(&x) {
                        rgba[idx] = 210; // Silver R
                        rgba[idx + 1] = 215; // Silver G
                        rgba[idx + 2] = 225; // Silver B
                        rgba[idx + 3] = 255;
                    } else {
                        rgba[idx] = 15;
                        rgba[idx + 1] = 23;
                        rgba[idx + 2] = 42;
                        rgba[idx + 3] = 255;
                    }
                }

                // Memory chips on the PCB (x: 5..10, 12..17, 19..24, 26..28; y: 9..18)
                let is_chip =
                    ((5..=9).contains(&x) || (12..=16).contains(&x) || (19..=23).contains(&x))
                        && (10..=19).contains(&y);

                if is_chip {
                    rgba[idx] = 15;
                    rgba[idx + 1] = 23;
                    rgba[idx + 2] = 42;
                    rgba[idx + 3] = 255;
                }

                // Activity LED on top left (x: 4..6, y: 7..8) - crisp white
                if (4..=6).contains(&x) && (7..=8).contains(&y) {
                    rgba[idx] = 245;
                    rgba[idx + 1] = 248;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                }
            }

            // Top clean/sparkle accent (x: 24..28, y: 2..6) - crisp white
            if (x == 26 && (2..=5).contains(&y)) || (y == 3 && (24..=28).contains(&x)) {
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            }
        }
    }

    Arc::new(egui::IconData {
        rgba,
        width: W as u32,
        height: H as u32,
    })
}
