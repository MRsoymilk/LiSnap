use lisnap_core::{CaptureError, PixelSize};

use super::annotation::RectI;

const PIN_GLOW_RADIUS: i32 = 12;
const GLOW_COLOR: [u8; 3] = [80, 190, 255];

#[derive(Debug, Clone, Copy)]
pub(crate) struct PinGlowGeometry {
    pub(crate) size: PixelSize,
    offset: (i32, i32),
}

impl PinGlowGeometry {
    pub(crate) fn bounds(self, frame: RectI) -> Option<RectI> {
        let x = frame.x.checked_add(self.offset.0)?;
        let y = frame.y.checked_add(self.offset.1)?;
        let width = i32::try_from(self.size.width).ok()?;
        let height = i32::try_from(self.size.height).ok()?;
        x.checked_add(width)?;
        y.checked_add(height)?;
        Some(RectI { x, y, width, height })
    }
}

#[derive(Debug)]
pub(crate) struct PinGlowPatch {
    pub(crate) geometry: PinGlowGeometry,
    /// Premultiplied Wayland ARGB8888, matching the other native UI layers.
    pub(crate) pixels: Vec<u8>,
}

/// Four disjoint outside strips cover the sides and rounded glow corners.
/// Storage and rendering cost scale with perimeter, not the full image area.
pub(crate) fn render_pin_glow(frame: PixelSize) -> Result<[PinGlowPatch; 4], CaptureError> {
    let invalid = || CaptureError::InvalidFrame("pin glow dimensions exceed protocol range".into());
    let width = i32::try_from(frame.width).map_err(|_| invalid())?;
    let height = i32::try_from(frame.height).map_err(|_| invalid())?;
    if width <= 0 || height <= 0 {
        return Err(invalid());
    }
    let radius = PIN_GLOW_RADIUS;
    let outer_width = width.checked_add(radius * 2).ok_or_else(invalid)?;
    let geometries = [
        PinGlowGeometry {
            size: PixelSize { width: outer_width as u32, height: radius as u32 },
            offset: (-radius, -radius),
        },
        PinGlowGeometry {
            size: PixelSize { width: outer_width as u32, height: radius as u32 },
            offset: (-radius, height),
        },
        PinGlowGeometry { size: PixelSize { width: radius as u32, height: frame.height }, offset: (-radius, 0) },
        PinGlowGeometry { size: PixelSize { width: radius as u32, height: frame.height }, offset: (width, 0) },
    ];
    let mut total_bytes = 0_usize;
    for geometry in &geometries {
        let bytes = (geometry.size.width as usize)
            .checked_mul(geometry.size.height as usize)
            .and_then(|area| area.checked_mul(4))
            .ok_or_else(invalid)?;
        total_bytes = total_bytes.checked_add(bytes).ok_or_else(invalid)?;
    }
    i32::try_from(total_bytes).map_err(|_| invalid())?;
    Ok(geometries.map(|geometry| {
        let mut pixels = vec![0; geometry.size.width as usize * geometry.size.height as usize * 4];
        for y in 0..geometry.size.height {
            for x in 0..geometry.size.width {
                let px = f64::from(geometry.offset.0) + f64::from(x) + 0.5;
                let py = f64::from(geometry.offset.1) + f64::from(y) + 0.5;
                let dx = (-px).max(px - f64::from(width)).max(0.0);
                let dy = (-py).max(py - f64::from(height)).max(0.0);
                let distance = dx.hypot(dy);
                if distance >= f64::from(radius) {
                    continue;
                }
                let alpha = (220.0 * (-0.5 * (distance / 3.2).powi(2)).exp()).round() as u8;
                let premul = |channel: u8| ((u16::from(channel) * u16::from(alpha) + 127) / 255) as u8;
                let offset = (y as usize * geometry.size.width as usize + x as usize) * 4;
                pixels[offset..offset + 4].copy_from_slice(&[
                    premul(GLOW_COLOR[2]),
                    premul(GLOW_COLOR[1]),
                    premul(GLOW_COLOR[0]),
                    alpha,
                ]);
            }
        }
        PinGlowPatch { geometry, pixels }
    }))
}

#[cfg(test)]
mod tests {
    use super::super::pin::{PinInteraction, clip_surface, intersect, pin_layout};
    use super::*;

    fn pixel(patch: &PinGlowPatch, x: u32, y: u32) -> [u8; 4] {
        let offset = (y as usize * patch.geometry.size.width as usize + x as usize) * 4;
        patch.pixels[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn strips_cover_only_the_outer_frame_without_overlaps_or_gaps() {
        for size in [PixelSize { width: 40, height: 30 }, PixelSize { width: 1, height: 1 }] {
            let frame = RectI { x: -25, y: -10, width: size.width as i32, height: size.height as i32 };
            let patches = render_pin_glow(size).unwrap();
            let strips = patches.each_ref().map(|patch| patch.geometry.bounds(frame).unwrap());
            for (index, strip) in strips.iter().enumerate() {
                assert!(intersect(*strip, frame).is_none());
                for other in strips.iter().skip(index + 1) {
                    assert!(intersect(*strip, *other).is_none());
                }
            }
            let radius = PIN_GLOW_RADIUS;
            let area: i32 = strips.iter().map(|strip| strip.width * strip.height).sum();
            assert_eq!(area, (frame.width + radius * 2) * (frame.height + radius * 2) - frame.width * frame.height);
            let bytes: usize = patches.iter().map(|patch| patch.pixels.len()).sum();
            assert_eq!(bytes, area as usize * 4);
        }
    }

    #[test]
    fn blue_glow_is_premultiplied_symmetric_and_fades_to_transparent() {
        let [top, bottom, left, right] = render_pin_glow(PixelSize { width: 40, height: 30 }).unwrap();
        let radius = PIN_GLOW_RADIUS as u32;
        let mut previous_alpha = 0;
        for y in 0..radius {
            let p = pixel(&top, radius + 20, y);
            assert!(p[3] >= previous_alpha);
            previous_alpha = p[3];
        }
        assert_eq!(pixel(&top, radius + 20, 0)[3], 0);
        assert!(previous_alpha > 200);
        assert_eq!(pixel(&top, 0, 0), [0; 4]);
        for y in 0..top.geometry.size.height {
            for x in 0..top.geometry.size.width {
                assert_eq!(pixel(&top, x, y), pixel(&bottom, x, radius - y - 1));
                assert_eq!(pixel(&top, x, y), pixel(&top, top.geometry.size.width - x - 1, y));
            }
        }
        for y in 0..left.geometry.size.height {
            for x in 0..radius {
                assert_eq!(pixel(&left, x, y), pixel(&right, radius - x - 1, y));
                // The strips meet without a change in intensity at the corners.
                assert_eq!(pixel(&left, x, y), pixel(&top, radius + 20, x));
            }
        }
        for patch in [&top, &bottom, &left, &right] {
            for p in patch.pixels.chunks_exact(4) {
                assert!(p[0] >= p[1] && p[1] >= p[2]);
                for (actual, color) in p[..3].iter().zip(GLOW_COLOR.into_iter().rev()) {
                    assert_eq!(*actual, ((u16::from(color) * u16::from(p[3]) + 127) / 255) as u8);
                }
            }
        }
    }

    #[test]
    fn glow_clips_share_source_edges_across_horizontal_and_vertical_outputs() {
        let frame = RectI { x: -20, y: -20, width: 40, height: 40 };
        for patch in render_pin_glow(PixelSize { width: 40, height: 40 }).unwrap() {
            let bounds = patch.geometry.bounds(frame).unwrap();
            for (a, b, axis) in [
                (
                    RectI { x: -100, y: -100, width: 100, height: 200 },
                    RectI { x: 0, y: -100, width: 100, height: 200 },
                    0,
                ),
                (
                    RectI { x: -100, y: -100, width: 200, height: 100 },
                    RectI { x: -100, y: 0, width: 200, height: 100 },
                    1,
                ),
            ] {
                let a = clip_surface(bounds, a, patch.geometry.size);
                let b = clip_surface(bounds, b, patch.geometry.size);
                let area = |clip: Option<super::super::pin::PinSurfaceClip>| {
                    clip.map_or(0, |clip| clip.destination.width * clip.destination.height)
                };
                assert_eq!(area(a) + area(b), bounds.width * bounds.height);
                if let (Some(a), Some(b)) = (a, b) {
                    if axis == 0 {
                        assert_eq!(a.source.0 + a.source.2, b.source.0);
                    } else {
                        assert_eq!(a.source.1 + a.source.3, b.source.1);
                    }
                }
            }
        }
    }

    #[test]
    fn glow_can_be_visible_on_neighboring_output_without_extending_input_bounds() {
        let screen = PixelSize { width: 1000, height: 600 };
        let layout = pin_layout(RectI { x: 0, y: 100, width: 100, height: 100 }, screen).unwrap();
        let neighbor = RectI { x: -800, y: 0, width: 800, height: 600 };
        assert!(intersect(layout.bounds, neighbor).is_none());
        let patches =
            render_pin_glow(PixelSize { width: layout.bounds.width as u32, height: layout.bounds.height as u32 })
                .unwrap();
        let left = &patches[2];
        let bounds = left.geometry.bounds(layout.bounds).unwrap();
        assert!(clip_surface(bounds, neighbor, left.geometry.size).is_some());
        let mut pin = PinInteraction::new(layout, screen);
        pin.motion((-1.0, 150.0));
        assert!(!pin.contains_pointer());
        assert!(!pin.press());
        assert!(!pin.is_dragging());
        pin.motion((10.0, 150.0));
        pin.press();
        assert!(pin.is_dragging());
        pin.release();
        let close = layout.close_button();
        pin.motion((f64::from(close.x) + 0.5, f64::from(close.y) + 0.5));
        assert!(pin.press());
    }

    #[test]
    fn invalid_dimensions_and_overflow_are_rejected() {
        for size in [
            PixelSize { width: 0, height: 1 },
            PixelSize { width: 1, height: 0 },
            PixelSize { width: u32::MAX, height: 1 },
            PixelSize { width: i32::MAX as u32, height: 1 },
            PixelSize { width: 1, height: i32::MAX as u32 },
        ] {
            assert!(render_pin_glow(size).is_err());
        }
        let patches = render_pin_glow(PixelSize { width: 40, height: 30 }).unwrap();
        for frame in [
            RectI { x: i32::MIN, y: 0, width: 40, height: 30 },
            RectI { x: 0, y: i32::MIN, width: 40, height: 30 },
            RectI { x: i32::MAX - 40, y: 0, width: 40, height: 30 },
        ] {
            assert!(patches.iter().any(|patch| patch.geometry.bounds(frame).is_none()));
        }
    }
}
