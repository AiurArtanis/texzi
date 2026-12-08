//! Native icon art from the pinned Origami Icon catalog.

use crate::origami::current_color;
use nsh_core::{
    element::{ImageSrc, Svg, dark, reduce_motion, svg, tokens},
    prelude::*,
};

#[path = "../assets/origami-icons/catalog.rs"]
mod catalog;

fn assets(id: &str) -> (&'static str, &'static str) {
    let index = catalog::ASSETS
        .binary_search_by_key(&id, |(name, _, _)| *name)
        .unwrap_or_else(|_| panic!("unknown Origami icon: {id}"));
    let (_, outline, duotone) = catalog::ASSETS[index];
    (outline, duotone)
}

fn presentation(source: impl IntoReactive<ImageSrc>, size: f32) -> Svg {
    svg(source)
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .accessible(false)
        .app_class(move || {
            (!reduce_motion()).then(|| {
                SharedString::from("transition-transform duration-150 ease-out hover:scale-105")
            })
        })
}

pub(crate) fn glyph(id: &str, size: f32) -> Svg {
    presentation(ImageSrc::svg_markup(assets(id).0), size)
}

pub(crate) fn duotone_glyph(id: &str, size: f32) -> Svg {
    let (outline, duotone) = assets(id);
    presentation(
        move || {
            if tokens().number("workbench-high-contrast") == Some(1.0) {
                return ImageSrc::svg_markup(outline);
            }
            let svg = duotone
                .replace("#010203", &current_color("iris").to_hex())
                .replace("#010204", &current_color("iris-soft").to_hex())
                .replace("#010205", &current_color("paper").to_hex());
            ImageSrc::svg_markup(&svg)
        },
        size,
    )
}

pub(crate) fn theme_switch_glyph(size: f32) -> Svg {
    presentation(
        move || {
            ImageSrc::svg_markup(
                assets(if dark() {
                    "moon-dark"
                } else {
                    "theme-mode-toggle"
                })
                .0,
            )
        },
        size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, MountItem,
        element::{Environment, Root},
    };
    use std::time::Instant;

    #[component]
    fn ThemeSwitchFixture() -> impl IntoElement {
        theme_switch_glyph(16.0)
    }

    #[test]
    fn all_origami_assets_draw_with_the_native_svg_renderer() {
        assert_eq!(catalog::ASSETS.len(), 94);
        assert!(catalog::ASSETS.windows(2).all(|ids| ids[0].0 < ids[1].0));
        for (name, outline, duotone) in catalog::ASSETS {
            for asset in [outline, duotone] {
                nsh_core::svg::drawing(asset)
                    .unwrap_or_else(|error| panic!("vector {name}: {error}"));
                let bitmap = nsh_core::svg::rasterize(asset.as_bytes(), 24)
                    .unwrap_or_else(|error| panic!("raster {name}: {error}"));
                assert_eq!((bitmap.width, bitmap.height), (24, 24), "{name}");
                assert!(bitmap.pixels.chunks_exact(4).any(|p| p[3] != 0), "{name}");
            }
        }
    }

    #[test]
    fn theme_switch_uses_distinct_renderable_day_and_night_shapes() {
        let render = |id| nsh_core::svg::rasterize(assets(id).0.as_bytes(), 24).unwrap();
        assert_ne!(
            render("theme-mode-toggle").pixels,
            render("moon-dark").pixels
        );

        let size = Size::new(px(120.0), px(60.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut environment = Environment {
            window: size,
            ..Default::default()
        };
        core.set_environment(environment);
        core.mount_root(&Root::new::<ThemeSwitchFixture>(|| ()));
        let drawing = |core: &mut Core<ApproxTextEngine>| {
            core.run_frame(Instant::now());
            core.commit()
                .unwrap()
                .items
                .into_iter()
                .find_map(|item| match item {
                    MountItem::Canvas { id, drawing } => Some((id, drawing)),
                    _ => None,
                })
                .expect("theme icon drawing")
        };
        let day = drawing(&mut core);
        environment.dark = true;
        core.set_environment(environment);
        let night = drawing(&mut core);
        assert_eq!(day.0, night.0);
        assert_ne!(day.1, night.1);
        environment.dark = false;
        core.set_environment(environment);
        assert_eq!(day, drawing(&mut core));
    }
}
