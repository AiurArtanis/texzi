# Origami Icon

The 94 outline and 94 duotone SVGs are derived from
[Origami Icon 61b05c0](https://github.com/AiurArtanis/origami-icon/tree/61b05c05a4a34b73154a16b614909d631522cc49).
The upstream MIT license is in this directory.

The native SVG exports carry CSS presentation rules as attributes. Outline
and duotone primary strokes use the control's current color. The entries for
accent, wash, and paper in the duotone resources are replaced at render time
with the active palette. Geometry and mask references are preserved, and the
extra closing group in the two upstream theme toggle exports is removed.

The original browser animation assets stay in the upstream project. Texzi
applies the icon's hover treatment with the native renderer and its system
reduced-motion preference.
