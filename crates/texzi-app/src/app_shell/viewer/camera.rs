//! The image and pointer are in logical points, independent of the backing pixel ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    natural: [f32; 2],
    bounds: [f32; 2],
    pub zoom: f32,
    pub origin: [f32; 2],
}

impl Camera {
    pub fn new(natural: [f32; 2]) -> Self {
        Self {
            natural,
            bounds: [1.; 2],
            zoom: 1.,
            origin: [0.; 2],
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
        self.zoom = self.fit_scale();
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
