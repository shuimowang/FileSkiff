//! Windows can center a small icon in a much larger transparent surface
//! outlined with a faint square. Scaling the surface would scale that
//! outline and shrink the actual icon a second time.

const BODY_ALPHA: u8 = 96;

/// Restrict trimming to a square Shell icon with a large empty gutter.
/// Keep every interior pixel, including the soft shadow and isolated badges.
/// Never stretch the artwork or modify a normally proportioned icon.
pub(super) fn fit(pixels: &mut Vec<u8>, width: i32, height: i32) -> (i32, i32) {
    let original = (width, height);
    if width != height || !(32..=1024).contains(&width) {
        return original;
    }
    let side = width as usize;
    if pixels.len() != side * side * 4 {
        return original;
    }
    // The Shell's decorative outline scales with the requested size.
    // A solid mark anywhere along that rim belongs to the real artwork.
    let rim = side.div_ceil(16);
    let (mut left, mut top, mut right, mut bottom) = (side, side, 0, 0);
    let mut solids = 0;
    for (y, row) in pixels.chunks_exact(side * 4).enumerate() {
        for (x, rgba) in row.as_chunks::<4>().0.iter().enumerate() {
            let alpha = rgba[3];
            if alpha == 0 {
                continue;
            }
            if x < rim || y < rim || x >= side - rim || y >= side - rim {
                if alpha >= BODY_ALPHA {
                    return original;
                }
                continue;
            }
            solids += usize::from(alpha >= BODY_ALPHA);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if solids < 8 {
        return original;
    }
    let (w, h) = (right - left, bottom - top);
    let edge = w.max(h);
    // Ignore tiny noise, ordinary optical padding and shapes that reach
    // the rim. At least one clear band must separate the art and the frame.
    if edge < 8
        || edge * 5 >= side * 4
        || left <= rim
        || top <= rim
        || right >= side - rim
        || bottom >= side - rim
    {
        return original;
    }
    // Center both axes in the same square. Do not reintroduce the frame
    // on the short axis, even for an off-centre or non-square glyph.
    let start = |pos: usize, length: usize| {
        pos.saturating_sub((edge - length) / 2)
            .clamp(rim, side - rim - edge)
    };
    let (x, y) = (start(left, w), start(top, h));
    let stride = edge * 4;
    for row in 0..edge {
        let src = ((row + y) * side + x) * 4;
        pixels.copy_within(src..src + stride, row * stride);
    }
    pixels.truncate(stride * edge);
    (edge as i32, edge as i32)
}

#[cfg(test)]
mod tests {
    use super::fit;

    fn picture(side: usize, fill: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(side * side * 4);
        for y in 0..side {
            for x in 0..side {
                pixels.extend([x as u8, y as u8, 200, fill(x, y)]);
            }
        }
        pixels
    }

    #[test]
    fn framed_shell_icon_and_native_size_have_the_same_artwork() {
        for (side, body) in [(128, 60), (128, 48), (128, 32), (64, 32), (256, 96)] {
            let offset = (side - body) / 2;
            let middle = offset..offset + body;
            let mut image = picture(side, |x, y| {
                if middle.contains(&x) && middle.contains(&y) {
                    if x == offset { 2 } else { 255 }
                } else if x.min(y).min(side - 1 - x).min(side - 1 - y) < side / 32 {
                    65
                } else {
                    0
                }
            });
            let expected: Vec<u8> = middle
                .clone()
                .flat_map(|y| {
                    let i = (y * side + offset) * 4;
                    image[i..i + body * 4].iter().copied()
                })
                .collect();
            assert_eq!(
                fit(&mut image, side as i32, side as i32),
                (body as i32, body as i32)
            );
            assert_eq!(image, expected);
        }
    }

    #[test]
    fn preserves_aspect_ratio_and_translucent_edges() {
        let mut pixels = picture(128, |x, y| {
            if (25..85).contains(&x) && (42..72).contains(&y) {
                if x == 25 { 3 } else { 255 }
            } else {
                0
            }
        });
        assert_eq!(fit(&mut pixels, 128, 128), (60, 60));
        assert_eq!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] != 0)
                .count(),
            60 * 30
        );
        assert_eq!(pixels[(15 * 60) * 4 + 3], 3);
        assert_eq!(pixels[(44 * 60 + 59) * 4 + 3], 255);
        assert_eq!(pixels[(45 * 60) * 4 + 3], 0);
    }

    #[test]
    fn keeps_normal_icons_edge_badges_and_degenerate_input_intact() {
        for mut pixels in [
            picture(128, |_, _| 255),
            picture(128, |_, _| 0),
            picture(128, |x, y| {
                if (10..118).contains(&x) && (10..118).contains(&y) {
                    255
                } else {
                    0
                }
            }),
            picture(128, |x, y| if x == 60 && y == 62 { 255 } else { 0 }),
            picture(128, |x, y| {
                if (x < 5 && y > 116) || ((32..96).contains(&x) && (32..96).contains(&y)) {
                    255
                } else {
                    0
                }
            }),
            picture(128, |x, y| {
                if (32..96).contains(&x) && (32..96).contains(&y) {
                    80
                } else {
                    0
                }
            }),
        ] {
            let original = pixels.clone();
            assert_eq!(fit(&mut pixels, 128, 128), (128, 128));
            assert_eq!(pixels, original);
        }
        let mut small = vec![0; 10];
        assert_eq!(fit(&mut small, 128, 128), (128, 128));
        assert_eq!(fit(&mut small, 128, 64), (128, 64));
    }
}
