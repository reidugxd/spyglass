# Theme and glass (M8 step 3.5)

Source of truth: `crates/tracer-gui/src/theme.rs` (data + tests). System backdrop FFI: `crates/tracer-gui/src/backdrop.rs`
(small unsafe module, `// SAFETY:` on every call, read-only registry and power queries).

## Materials
- **L0** the window behind everything: the Windows 11 system backdrop (Mica by default; Acrylic works too) through a transparent
  eframe viewport (`with_transparent` + `DWMWA_SYSTEMBACKDROP_TYPE`, dark title bar via `DWMWA_USE_IMMERSIVE_DARK_MODE`,
  `DwmExtendFrameIntoClientArea(-1)`); DWM is asked back for the material and must report it, otherwise the solid theme is kept.
- **L1** panels: navy `#111A2E` at alpha 214 (84 %). **L2** floating layers (windows, menus, toasts): alpha 230 + soft shadow.
  The **table backing** is alpha 244: near-opaque, rows stay crisp. The **thermal strip** is untouched: it is the light behind the glass.
- Every flush glass panel gets a faint specular sheen, a 1 px light rim on top and a darker 1 px line below (`gloss`); floating layers
  get a rim stroke instead. Solid fallback (glass off) = the old flat navy, same radii and pills.
- Glass text colours: `dim()` (#B4BFD4) and `alarm()` (#FFA0A3) replace the secondary and failure text colours while glass is on.

## Why those alphas (tests, not opinions)
`glass_text_passes_aa_over_the_worst_backdrop` composites every glass surface over pure white AND pure black and requires WCAG AA
(4.5:1) for each text colour used on it. With the palette's original secondary text, L1 needed 92 % opacity (barely glass); brighter
glass-only text colours let it drop to 84 %. Change an alpha or a colour and the test says whether it still passes.

## Shapes and motion
Radii: window content 12, panels 10, buttons 8, toggles/chips/segmented controls fully round (255). Focus ring 2 px accent.
Transitions are 150 ms, started only by input (hover, open/close); `animation_time` is 0 when Windows' "Show animations" is off, and
nothing animates on its own, so an idle window stays at 0 % CPU (measured, BENCHMARKS 31).

## When glass is off
Settings (Tools > Glass: Auto / On / Off, applied at the next start). **Auto** follows Windows: off when "Transparency effects" is off
(`HKCU\...\Themes\Personalize\EnableTransparency`, read only) or battery saver is on. An unsupported build (Windows 10) answers
E_INVALIDARG: the solid theme is used and one line is printed to stderr, no error dialog. CLI-less test aids: `--backdrop none|mica|acrylic`,
`--faux-bg dark|bright|busy` (a test wallpaper behind translucent panels, for screenshots), `--open details|feed|...`.

## Design notes (what makes this kind of look work; our own choices, nothing copied)
- One hue family for every surface (navy), three clear depth steps instead of many shades.
- Depth from a rim light and a soft shadow, not from heavy borders.
- Radii that shrink as elements get smaller, so nesting looks intentional.
- Pills for state (toggles, segmented Simple/Advanced), rectangles-with-soft-corners for actions.
- Color is reserved for meaning: the heat ramp and kind colours; surfaces stay quiet.
- Type stays plain and readable (Atkinson Hyperlegible Next + Iosevka); no decorative fonts.
