//! The image and pointer are in logical points, independent of the backing pixel ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    natural: [f32; 2],
    bounds: [f32; 2],
    fit_limit: f32,
    pub zoom: f32,
    pub origin: [f32; 2],
}

impl Camera {
    pub fn new(natural: [f32; 2]) -> Self {
        Self {
            natural,
            bounds: [1.; 2],
            fit_limit: f32::INFINITY,
            zoom: 1.,
            origin: [0.; 2],
        }
    }
    pub fn inline_diagram(natural: [f32; 2]) -> Self {
        Self {
            fit_limit: 1.25,
            ..Self::new(natural)
        }
    }
    pub fn resize(&mut self, width: f32, height: f32) {
        if width > 0. && height > 0. && self.bounds != [width, height] {
            self.bounds = [width, height];
            self.fit();
        }
    }
    fn fit_scale(self) -> f32 {
        (self.bounds[0] / self.natural[0]).min(self.bounds[1] / self.natural[1])
    }
    pub fn fit(&mut self) {
        // Limit only automatic fitting. Manual zoom keeps the natural fit range.
        self.zoom = self.fit_scale().min(self.fit_limit);
        self.origin = std::array::from_fn(|i| (self.bounds[i] - self.size(i)) / 2.);
    }
    pub fn size(self, axis: usize) -> f32 {
        self.natural[axis] * self.zoom
    }
    pub fn pan(&mut self, delta: [f32; 2]) {
        for (i, d) in delta.into_iter().enumerate() {
            // Keep a handle on at least a sliver of the image even on an extreme drag.
            let grip = 24_f32.min(self.size(i) / 2.).min(self.bounds[i] / 2.);
            self.origin[i] = (self.origin[i] + d).clamp(grip - self.size(i), self.bounds[i] - grip);
        }
    }
    pub fn zoom_at(&mut self, at: Option<[f32; 2]>, factor: f32) {
        let at = at.unwrap_or_else(|| self.bounds.map(|v| v / 2.));
        let old = self.zoom;
        let fit = self.fit_scale();
        self.zoom = (old * factor).clamp(fit.min(1.) / 4., (fit * 16.).max(8.));
        self.origin = std::array::from_fn(|i| at[i] - (at[i] - self.origin[i]) * (self.zoom / old));
        self.pan([0., 0.]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_diagram_fits_at_125_percent_but_manual_zoom_is_unrestricted_by_fit() {
        let mut c = Camera::inline_diagram([160., 80.]);
        c.resize(640., 320.);
        assert_eq!((c.zoom, c.origin), (1.25, [220., 110.]));
        let fitted = c;
        c.zoom_at(None, 8.);
        assert_eq!(c.zoom, 10.);
        c.pan([10000., -10000.]);
        assert_eq!(c.origin, [616., 24. - 800.]);
        c.resize(640., 320.);
        assert_eq!(c.zoom, 10.);
        c.fit();
        assert_eq!(c, fitted);
        c.resize(120., 320.);
        assert_eq!((c.zoom, c.origin), (0.75, [0., 130.]));
        let mut image = Camera::new([160., 80.]);
        image.resize(640., 320.);
        assert_eq!((image.zoom, image.origin), (4., [0., 0.]));
    }

    #[test]
    fn long_diagrams_fit_both_axes_and_keep_the_pointer_anchor() {
        for natural in [[8192., 128.], [128., 8192.]] {
            let mut c = Camera::inline_diagram(natural);
            c.resize(512., 320.);
            assert!(c.size(0) <= 512. && c.size(1) <= 320.);
            assert!(c.size(0) == 512. || c.size(1) == 320.);
            let anchor = [0, 1].map(|i| c.origin[i] + c.size(i) * 0.25);
            c.zoom_at(Some(anchor), 2.);
            for (i, p) in anchor.into_iter().enumerate() {
                assert_eq!((p - c.origin[i]) / c.size(i), 0.25);
            }
        }
    }
    #[test]
    fn cursor_keeps_the_same_pixel_at_different_display_scales() {
        for scale in [1., 1.25, 1.5, 2.] {
            let mut c = Camera::new([2400., 1200.]);
            c.resize(1200. / scale, 900. / scale);
            let cursor = [300. / scale, 240. / scale];
            let pixel =
                |camera: Camera| [0, 1].map(|i| (cursor[i] - camera.origin[i]) / camera.zoom);
            let before = pixel(c);
            c.zoom_at(Some(cursor), 2.);
            assert_eq!(pixel(c), before);
            c.pan([30., -15.]);
            c.fit();
            assert_eq!(pixel(c), before);
        }
    }
    #[test]
    fn long_strip_can_be_enlarged_panned_to_end_then_refit() {
        let mut c = Camera::new([80., 20000.]);
        c.resize(640., 400.);
        c.zoom_at(None, 50.);
        assert_eq!(c.size(0), 80.);
        c.pan([0., -9800.]);
        assert_eq!(c.origin[1] + c.size(1), 400.);
        c.resize(400., 800.);
        assert_eq!(c.origin[1], 0.);
        assert_eq!(c.size(1), 800.);
    }
}
