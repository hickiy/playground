pub fn rgba_icon(size: u32, connected: bool) -> Vec<u8> {
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let corner = s * 0.22;
    let (c0, c1) = if connected {
        ([16.0, 185.0, 129.0], [5.0, 120.0, 90.0])
    } else {
        ([37.0, 99.0, 235.0], [8.0, 145.0, 178.0])
    };

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let alpha = rounded_rect_alpha(px, py, s, corner);
            let t = ((px + py) / (2.0 * s)).clamp(0.0, 1.0);
            let mut color = [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
            ];

            if inside_bolt(px / s, py / s) {
                color = [248.0, 250.0, 252.0];
            }

            let idx = ((y * size + x) * 4) as usize;
            pixels[idx] = color[0] as u8;
            pixels[idx + 1] = color[1] as u8;
            pixels[idx + 2] = color[2] as u8;
            pixels[idx + 3] = (alpha * 255.0) as u8;
        }
    }

    pixels
}

fn rounded_rect_alpha(x: f32, y: f32, size: f32, radius: f32) -> f32 {
    let inner_min = radius;
    let inner_max = size - radius;
    let dx = if x < inner_min {
        inner_min - x
    } else if x > inner_max {
        x - inner_max
    } else {
        0.0
    };
    let dy = if y < inner_min {
        inner_min - y
    } else if y > inner_max {
        y - inner_max
    } else {
        0.0
    };
    let distance = (dx * dx + dy * dy).sqrt();
    if distance <= radius {
        1.0
    } else if distance <= radius + 1.0 {
        (radius + 1.0 - distance).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn inside_bolt(x: f32, y: f32) -> bool {
    // Coordinates are normalized to [0, 1]. A compact lightning bolt reads well at 16px.
    let polygon = [
        (0.58, 0.14),
        (0.28, 0.54),
        (0.47, 0.54),
        (0.40, 0.86),
        (0.73, 0.43),
        (0.53, 0.43),
    ];
    point_in_polygon(x, y, &polygon)
}

fn point_in_polygon(x: f32, y: f32, polygon: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[j];
        let intersects = ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn egui_icon() -> eframe::egui::IconData {
    let size = 64;
    eframe::egui::IconData {
        width: size,
        height: size,
        rgba: rgba_icon(size, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_expected_size_and_transparent_corners() {
        let pixels = rgba_icon(32, false);
        assert_eq!(pixels.len(), 32 * 32 * 4);
        assert_eq!(pixels[3], 0);
        let center = ((16 * 32 + 16) * 4) as usize;
        assert_eq!(pixels[center + 3], 255);
    }

    #[test]
    fn connected_icon_uses_different_color() {
        let idle = rgba_icon(32, false);
        let connected = rgba_icon(32, true);
        assert_ne!(idle, connected);
    }
}
