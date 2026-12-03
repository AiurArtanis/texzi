//! Straight RGBA frames from the five approved 64 px theme icons.
use crate::origami::PaletteId;
use nsh_core::element::ImageSrc;
use std::sync::LazyLock;

const SIZE: u32 = 64;

static BADGES: LazyLock<[ImageSrc; 5]> = LazyLock::new(|| {
    [
        include_bytes!("../assets/theme-badges/soft-ribbon.rgba"),
        include_bytes!("../assets/theme-badges/indigo-sea.rgba"),
        include_bytes!("../assets/theme-badges/autumn-glow.rgba"),
        include_bytes!("../assets/theme-badges/burgundy-amber.rgba"),
        include_bytes!("../assets/theme-badges/mist-white.rgba"),
    ]
    .map(|pixels| ImageSrc::rgba(SIZE, SIZE, pixels))
});

pub(super) fn badge(palette: PaletteId) -> ImageSrc {
    BADGES[match palette {
        PaletteId::SoftRibbon => 0,
        PaletteId::IndigoSea => 1,
        PaletteId::AutumnGlow => 2,
        PaletteId::BurgundyAmber => 3,
        PaletteId::MistWhite => 4,
    }]
    .clone()
}
