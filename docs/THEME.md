# Theme and glass (M8 step 3.5)

Source of truth: `crates/tracer-gui/src/theme.rs` (data + tests). System backdrop FFI: `crates/tracer-gui/src/backdrop.rs`
(small unsafe module, `// SAFETY:` on every call, read-only registry and power queries).

## Materials (revised 2026-12-21 after the owner's feedback: the first version was nearly opaque)
- **Diagnosis of the first version.** The DWM backdrop WAS applied (read back from DWM) and the clear colour WAS transparent; the fault was
  the panel fills (84-98 % opaque, a rule that required AA over theoretical pure white) and flush full-width panels that left no window
  showing between them. Also, the documented materials (Mica, Acrylic) are drawn FLAT gray by Windows whenever the window is not the
  active one (measured: Acrylic = constant 84,84,84 behind an inactive window).
- **L0** the window itself: the frosted desktop. Default **Strong**: acrylic blur with our own low tint (navy at 34 %) through
  `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`. It is UNDOCUMENTED (see Risks). Documented alternatives: Acrylic
  (`DWMSBT_TRANSIENTWINDOW`), Mica (`DWMSBT_MAINWINDOW`), Off (solid navy). No body text sits directly on L0.
- **L1** bands (toolbar, strip, filters, table, drawer, status): `CARD_TINT` navy at alpha 160 (table backing 150). Bands span the
  full window width, flush with both edges (no gutters, no rounding) and are separated by a 1 px white hairline (~8 %) with a faint
  sheen below it. The frost shows through the translucent bands. (A first card-style attempt with 8 px gutters read as misaligned.)
  Left/right padding is identical: the table's scrollbar now floats instead of reserving a column; a test checks every band's left and
  right inset and content padding (+-1 px) at 5 widths and 4 scales. Note: a Windows 11 window has an invisible 8 px border on the
  left, right and bottom, which is why a picture of the window rectangle shows 8 px at each side.
- **L2** floating layers (windows, menus, toasts, the empty-state card): navy at alpha 230, 12 px radius, hairline, soft shadow; only these stay rounded and inset.
- The thermal strip stays vivid (it is the light behind the glass). Toggles and the active segmented control get a soft accent glow
  (a wide faint ring plus a tight bright one).
- With glass off the same layout is the old flat navy (no gaps, no rounding).

## Readability: measured on real pixels
`bench/glass-rig.ps1` opens an opaque test wallpaper window (ours) and, on top of it, Spyglass with the backdrop under test, and copies the
rectangle of the Spyglass window to a PNG (only our own windows are involved). `bench/glass-contrast.py` removes the text with a
minimum filter, takes the 99th-percentile brightness of what is left behind the text in each region, and computes WCAG contrast of the
theme's text colours against it. Both a bright and a busy wallpaper, Strong and Acrylic: every region passes 4.5:1 (lowest: secondary
text on the toolbar card over the bright wallpaper, ~5). A unit test (`card_text_passes_aa_on_a_tinted_blurred_backdrop`) keeps the same
model in CI using the measured L0 colour of the bright case (142,146,153).

## Risks of Strong
`SetWindowCompositionAttribute` is not documented by Microsoft: a Windows update can change or remove it. It is looked up with
`GetProcAddress` (never linked); a missing export or a refusal becomes an error and the window falls back to the documented Acrylic (one
line on stderr). It is a setting, not the only path: Frosted glass = Off / Mica / Acrylic / Strong (Settings, Tools menu, last tour step;
applies immediately). Known downside of the acrylic accent on some builds: window dragging can feel heavier; cost measured in
BENCHMARKS section 32.

## Shapes and motion
Radii: window content 12, panels 10, buttons 8, toggles/chips/segmented controls fully round (255). Focus ring 2 px accent.
Transitions are 150 ms, started only by input (hover, open/close); `animation_time` is 0 when Windows' "Show animations" is off, and
nothing animates on its own, so an idle window stays at 0 % CPU (measured, BENCHMARKS 31).

## When glass is off
Settings (Tools > Frosted glass: Off / Mica / Acrylic / Strong). Every choice but Off follows Windows: solid when "Transparency effects" is off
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
