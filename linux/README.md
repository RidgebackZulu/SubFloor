# SubFloor for Linux, native (preview)

The ground-up Linux version of SubFloor: Rust, drawn entirely on the GPU (Vulkan through wgpu), as a
native Wayland window made for Omarchy. The plan and its milestones are in
[docs/linux-native-plan.md](../docs/linux-native-plan.md).

**This is milestone M0: the display and the front panel.** It runs on a built-in demo band (a
realistic slice of 9–19 MHz HF, generated as IQ), because the RSP connects in M1 and audio arrives in
M2.

## Install on Omarchy

```bash
linux/install.sh
```

The script:

- installs Rust and the Vulkan loader with pacman, plus a Vulkan driver if none is installed;
- builds a release binary;
- installs `~/.local/bin/subfloor-native` with a **SubFloor (native)** launcher entry.

It installs beside the current Linux version and doesn't replace it.

To run from the source tree instead:

```bash
cd linux && cargo run --release
```

## What's in M0

- **Display**
  - **Spectrum:** an anti-aliased trace with a glow and a fill, peak hold, and a persistence
    (density) mode.
  - **Waterfall:** keeps every row at full FFT resolution on the GPU, tagged with the frequency it
    was measured at. Retuning moves the history at once, and zooming in sharpens old rows rather than
    stretching them.
  - **Rendering:** drawn at the display's full resolution (3072×1920 on a Retina MacBook Pro) at its
    refresh rate. Colour maps include SubFloor, one built from your Omarchy theme, Turbo, Viridis,
    Magma, Inferno and grey, all dithered so there is no banding.
- **Front panel**
  - **Controls:** machined knobs with LED rings, rotary selectors with engraved positions,
    push buttons with indicator lamps, and console faders. Every control is drawn by a shader, so
    it stays sharp at any scale.
  - **Readouts:** a seven-segment frequency display (tune any digit with the wheel or by dragging),
    an analog S-meter and a tuning dial.
- **Controls wired to the demo band:**
  - **The RSP front end:** LNA state, IF gain reduction, hardware AGC with its set point, Bias-T,
    FM/DAB notches and PPM, plus sample rate, decimation and IF bandwidth. These model the real
    radio, gain and clipping included.
  - **Tuning and display:** mode and bandwidth, tuning step, FFT size (1K–256K), window, averaging,
    waterfall speed, floor and range (or automatic levels), and zoom.
- **Theme:** follows the Omarchy theme and changes with it, including light themes.
- **Performance:** **I** (or the STATS label in the status strip) shows the GPU, frame time, sample
  and FFT rates, and anything dropped.

## Using it

| | |
|---|---|
| Click the spectrum or waterfall | tune |
| Wheel | tune by the step; **Ctrl+wheel** zooms |
| Drag | pan (at full span, drags the band like a dial) |
| Drag a passband edge | set the bandwidth |
| Drag the scale strip | resize spectrum and waterfall |
| Double-click | whole span |
| Knobs | drag up/down (Shift: fine), wheel, double-click to reset |
| Frequency digits | wheel or drag a digit; click to type (`14.074`, `7074k`, `+5k`) |
| Keys | Space run/stop · ←/→ step · ↑/↓ ten steps · , and . half a span · F frequency · M mode · [ ] bandwidth · Z/X/0 zoom · P peak · V persistence · A auto levels · I stats · ? keys |
| Status strip | click **STATS** or **KEYS** (no function keys needed on a MacBook) |

Settings are saved in `~/.config/subfloor/native.toml`.

### Environment variables

- `SUBFLOOR_GPU=low` uses the integrated GPU instead of the discrete one.
- `SUBFLOOR_THEME_DIR` points to a theme folder other than Omarchy's current one.

## Development

```bash
cargo test --release          # unit tests
cargo clippy --release        # lints (kept clean)
# Render without a window, with scripted input (for checking the UI on machines without a display):
cargo run --release -- --screenshot shot.png --seconds 6 --event 2:click:640,330 --event 3:zoom:640,330,4
```

The crates:

- `sf-dsp`: the demo band, the RSP's tables and the spectrum analyzer.
- `sf-gfx`: the WGSL shaders and renderers for the display and the front panel.
- `sf-app`: the window, the layout, input, theme and settings.
