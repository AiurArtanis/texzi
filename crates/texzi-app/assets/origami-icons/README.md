# Origami Icon

The 99 outline and 99 duotone SVGs are derived from
[Origami Icon 50e3bf0](https://github.com/AiurArtanis/origami-icon/tree/50e3bf0809521872fad64849b5cb118d798cf0da).
The upstream MIT license is in this directory.

The native SVG exports carry CSS presentation rules as attributes. Outline
and duotone primary strokes use the control's current color. The entries for
accent, wash, and paper in the duotone resources are replaced at render time
with the active palette. Geometry and mask references are preserved, and the
extra closing group in the two upstream theme toggle exports is removed.
The ampersands in the two `settings-files` titles and accessibility labels
are escaped for native XML parsing.

The original browser animation assets stay in the upstream project. Texzi
applies the icon's hover treatment with the native renderer and its system
reduced-motion preference.
