//! GPUI rounds the item height to device pixels. A difference of even a
//! fraction of a logical pixel accumulates over thousands of rows.
use gpui::UniformListScrollHandle;

#[derive(Debug, Clone, Copy)]
pub(super) struct RowMetrics {
    pub(super) first: usize,
    pub(super) step: usize,
    pub(super) height: f32,
}

impl RowMetrics {
    pub(super) fn from_size(
        rows: usize,
        content: f32,
        viewport: f32,
        offset: f32,
        fallback: f32,
    ) -> Self {
        let pitch = content / rows.max(1) as f32;
        // Immediately after a filter, resize or view change, the last extent
        // can belong to an entirely different layout. Only tolerate pixel rounding.
        let height =
            if rows > 0 && pitch.is_finite() && pitch >= 1.0 && (pitch - fallback).abs() <= 1.0 {
                pitch
            } else {
                fallback.max(1.)
            };
        // The first readable line is the one whose centre is still visible.
        // Near a boundary the measured f32 extent can be a fraction of a pixel short.
        let first = (f64::from((-offset).max(0.)) / f64::from(height)).round() as usize;
        let visible = (viewport.max(0.) / height).floor() as usize;
        Self {
            height,
            first: first.min(rows.saturating_sub(1)),
            step: visible.saturating_sub(1).max(1),
        }
    }
    pub(super) fn measure(handle: &UniformListScrollHandle, rows: usize, fallback: f32) -> Self {
        let state = handle.0.borrow();
        let content = state
            .last_item_size
            .map_or(0., |s| f32::from(s.contents.height));
        let viewport = f32::from(state.base_handle.bounds().size.height);
        Self::from_size(
            rows,
            content,
            viewport,
            f32::from(state.base_handle.offset().y),
            fallback,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::RowMetrics;
    #[test]
    fn measured_pitch_prevents_line_number_drift_at_fractional_dpi() {
        let n = 23002;
        for h in [25.6, 26., 26.4, 31.2, 32.] {
            let m = RowMetrics::from_size(n, h * n as f32, 450., -h * 19996., h.round());
            assert_eq!(m.first, 19996);
            assert!((m.height - h).abs() < 0.00001);
            for error in [-0.3, 0.3] {
                assert_eq!(
                    RowMetrics::from_size(n, h * n as f32, 450., -h * 19996. + error, h.round())
                        .first,
                    19996
                );
            }
            assert!(m.step > 10 && m.step < 18);
        }
        assert_eq!(RowMetrics::from_size(10, 3600., 400., 0., 32.).height, 32.);
        let empty = RowMetrics::from_size(0, 0., 0., -200., 26.);
        assert_eq!((empty.first, empty.step, empty.height), (0, 1, 26.));
    }
}
