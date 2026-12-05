# SubFloor for Linux

The Linux version of SubFloor: Rust, drawn entirely on the GPU (Vulkan through wgpu), as a native
Wayland window made for Omarchy. The plan and its milestones are in
[docs/linux-native-plan.md](../docs/linux-native-plan.md).

**Milestones M0–M6 are done:** the display, the front panel, the RSP, listening, the display's
overlays (band plan, bookmarks, time marks), recording, the digital-mode decoders, and links to
other programs (rigctl, a second audio output), the scanner and packaging. Without an RSP, a
built-in demo band stands in: a realistic slice of 9–19 MHz HF, generated as IQ.

## Install on Omarchy

As a pacman package (`subfloor`), built from this checkout:

```bash
cd linux/packaging
makepkg -si
```

It needs `base-devel` and Rust (`sudo pacman -S --needed base-devel rust`). `pacman -R subfloor`
removes it. `linux/packaging/aur/` holds `subfloor-git`, the same package for the AUR, which fetches
the source from GitHub.

Or into your home folder, without pacman:

```bash
linux/install.sh
```

The script installs Rust and the Vulkan loader with pacman (plus a Vulkan driver if none is
installed), builds a release binary, and installs `~/.local/bin/subfloor` with a **SubFloor**
launcher entry. `linux/uninstall.sh` removes it.

Either way, the earlier Linux version (the one in a web page) is replaced: `linux/install.sh`
removes it, and after `makepkg -si`, `linux/uninstall.sh` removes its leftovers in `~/.local`. Your
bookmarks carry over.

To run from the source tree instead:

```bash
cd linux && cargo run --release
```

**Hyprland.** The window's class is `subfloor`. For example, to always open it on workspace 3
(Hyprland 0.48 or later; check the class with `hyprctl clients`):

```
windowrule = workspace 3, class:^(subfloor)$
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

## The RSP

SubFloor loads the SDRplay API 3.15 when it starts. One build therefore runs with or without the
API installed. Install the API from [sdrplay.com](https://www.sdrplay.com/api/) (or the AUR's
`libsdrplay`), then enable its service: `sudo systemctl enable --now sdrplay`.

- **Source.** **RSP** (the default) streams from the RSP. While the RSP is unavailable, the demo
  band stands in, and a banner says why and what to do. **DEMO** always shows the demo band.
- **Models.** RSP1, RSP1A, RSP1B, RSP2, RSPduo (as a single tuner) and RSPdx/dx-R2. The RF FRONT
  END section shows each model's own switches: Bias-T, the FM and DAB notches, HDR (RSPdx) and the
  antenna input (RSP2, RSPduo, RSPdx).
- **Readouts.** The S-meter shows the front end's gain as the RSP reports it. With the hardware AGC
  on, the IF gain knob follows the gain reduction the RSP chooses.
- **Hot-plug.** An unplugged RSP is noticed and the demo takes over. Plug it back in and it is picked
  up within a few seconds. The same goes for a stopped service.
- **Diagnosis.** `subfloor --probe-rsp` reports what the API sees (service, version and
  devices) without opening a window.

### Checklist for a first run with the RSP

1. Run `subfloor --probe-rsp`. It should list the RSP and its serial number.
2. **Start.** The source lamp turns green with the model name, and the status strip shows the
   model and serial number.
3. **Tune.** Click, use the dial, or turn a frequency digit. The waterfall moves at once and never
   smears across a retune.
4. **Gain.** Turn LNA ATT and IF GAIN RED. The noise floor and the S-meter's GAIN readout follow.
5. **AGC.** Set HW AGC to 50 Hz. The IF gain knob now follows the RSP.
6. **Overload.** Set LNA ATT to 0 and IF gain reduction to 20 on a strong band (FM broadcast). The
   OVERLOAD lamp lights.
7. **Sample rates.** Try 6, 8 and 10 MS/s and some decimations. The span changes, and the stats
   (**I**) show nothing dropped.
8. **Unplug and replug.** Pull the RSP: a banner appears and the demo takes over. Plug it back in:
   the RSP returns within a few seconds.
9. **Stop the service.** Run `sudo systemctl stop sdrplay`: a banner appears. Run
   `sudo systemctl start sdrplay`: the RSP comes back.

Bias-T puts DC on the antenna socket. Turn it on only for an antenna or preamp that needs it.

## Listening

Audio comes from the receiver chain, a port of the Mac app's with additions:

- **The chain:** noise blanker → frequency shift → decimating filters → channel filter →
  demodulator → audio filter → 48 kHz → notch → noise reduction → AGC → squelch.
- **Modes:** AM, synchronous AM (SAM, which holds up under selective fading), NFM, WFM (with 50 or
  75 µs de-emphasis), USB, LSB and CW (at the CW pitch).
- **Noise:** an impulse blanker on the IQ, the Mac app's spectral noise reduction (MMSE-LSA), and an
  automatic notch for carriers and heterodynes.

The **receiver section** under the display has these controls:

- **AUDIO:** AF gain and mute.
- **SQUELCH:** the threshold level, an on/off switch and an open lamp.
- **AGC:** off, fast, medium or slow.
- **NOISE:** the blanker and noise-reduction levels, and the notch.
- **MODE:** CW pitch and FM de-emphasis.

The S-meter reads the channel power.

Audio plays through PipeWire (its PulseAudio interface, loaded when SubFloor starts) as a stream
named **SubFloor**. Find it in the mixer to route it, for example into WSJT-X. The OUT lamp and the
status strip show whether audio is playing and how much is buffered.

## The side panel

The panel right of the display has six tabs. A lamp on a tab shows it has something going on.

| Tab | What it holds | Key |
| --- | --- | --- |
| **RADIO** | The RSP's front end (LNA, IF gain, hardware AGC, PPM, Bias-T, notches, antenna), sampling, a DEVICE readout of input rate, gain and overload, and CONNECT (rigctl, DIGI OUT). Its lamp lights red on overload. | |
| **DISPLAY** | FFT size, window, colours, speed, averaging, levels, the trackpad, and the overlays: band plan, flags, time marks, ITU region and colour depth. | |
| **LIST** | The bookmarks, by group. | K |
| **SCAN** | The scanner: bookmarks or a range, its timing, and lockouts. Its lamp is blue while scanning, green on a signal. | S starts |
| **REC** | Recording, its formats and timing, and the recordings. Its lamp is red while recording, yellow while AUTO waits. | O |
| **DECODE** | The digital-mode decoder and what it has decoded. Its lamp is green while it runs. | D |

Pressing K, O or D again goes back to the tab you were on. The open tab is remembered.

## The view bar

The bar between the display and the receiver section is always there:

- **The span** shows what the display covers, and the zoom (×1 is the whole span).
- **FULL** shows the whole span (also **0**, or a double-click on the display).
- **−** and **+** halve and double the zoom (also **X** and **Z**).
- **The fader** zooms from ×1 to ×4096. Drag it or turn the wheel over it; double-click it for the
  whole span.
- **CENTRE** (**C**) puts the VFO in the middle of the span and of the view.

Zooming keeps the VFO where it is on the screen while it is in view.

**Trackpad.** Two fingers up and down on the display zoom in and out round the pointer, and
sideways pan. Each swipe sticks to the direction it started in. On the DISPLAY tab, **INVERT**
swaps the zoom's direction, and **SWIPE ZOOMS** off makes two fingers tune instead, like a mouse
wheel. A mouse wheel always tunes (Ctrl+wheel zooms).

## The display's overlays

Three switches at the top right of the spectrum turn them on and off: **BANDS**, **FLAGS** and
**UTC**. The DISPLAY tab has the same switches, with the band plan's region and the colour depth.

- **The band plan** runs along the bottom of the spectrum:
  - It covers amateur bands, shortwave and FM broadcast, aviation, marine, CB and more.
  - Zoom in on an amateur band to see its CW · DATA and PHONE parts.
  - Click a band to go there. SubFloor zooms to it and, if you were elsewhere, tunes its middle in
    its usual mode.
  - The ITU region comes from your time zone. Choose it yourself under REGION on the DISPLAY tab.
  - To edit the plan, copy it out and change it there; your copy then replaces the built-in plan:

    ```bash
    subfloor --print-bandplan > ~/.config/subfloor/bandplan.toml
    ```

- **Bookmarks** are flags on the spectrum. Click a flag to tune it; hover over it to see its notes.
  - **B** bookmarks the frequency you're tuned to and opens it, so you can rename it.
  - The **LIST** tab (**K**) shows them by group. Search them, click one to tune it, double-click or
    **EDIT** to change its name, group and notes, or delete it. Click a group's heading to fold it.
  - They're kept in `~/.config/subfloor/bookmarks.json`, the same file and format the earlier Linux
    port and the Mac app use, so existing bookmarks appear as they are.
- **UTC time marks** run down the left of the waterfall. Hovering over the waterfall shows when that
  line arrived.
- **Zooming** eases into place. Panning stays instant.
- **10-bit colour.** If Hyprland shows your monitor in 10 bits (`bitdepth, 10` on its `monitor =`
  line), SubFloor draws in 10 bits too, and STATS says so. Gradients are dithered at whichever depth
  is in use. Choose 8 or 10 bits yourself under DEPTH on the DISPLAY tab; it applies at the next start.

## Recording

The **RECORD** group under the display, and CAPTURE on the **REC** tab, have these buttons:
- **● REC** records the audio.
- **IQ REC** records the IQ.
- **AUTO** records the audio whenever the squelch opens.
- **SAVE IQ** (REC tab only) writes the IQ pre-roll straight to a file.

Recordings start **up to the pre-roll back**, 30 s by default. SubFloor always keeps that much
history, so a recording can begin before you pressed the button.

- **Files** go to `~/Music/SubFloor` (your XDG Music folder), named like
  `SubFloor_20261204_201500Z_14074000Hz_USB.flac`, with the UTC start, the frequency and the mode.
  SDR# and HDSDR use the same pattern.
- **Audio** is recorded as FLAC (16- or 24-bit, with tags and an MD5) or WAV, before the volume and
  mute.
- **IQ** is recorded as WAV (16-bit or float), with the `auxi` chunk SDR software reads the centre
  frequency from, or as SigMF. Retuning starts a new IQ file. WAVs continue in a new part before
  4 GB.
- **AUTO**:
  - It starts recording once the squelch has been open for the "starts" time.
  - Silent gaps longer than "keep gaps" are silenced in the file, with half a second kept before
    the next signal and two seconds after the last.
  - It stops after the squelch has been shut for the "stops" time.
  - Retuning or changing the mode ends the recording.
- **The REC tab** (**O**):
  - It lists every recording, newest first.
  - **▶** plays an audio recording through the speakers, holding the radio's audio meanwhile, with
    a position bar you can click.
  - **▶** on an IQ recording plays it as the source. The display and receiver tune into it, a
    transport bar offers pause, seek, loop and speed, and **■** goes back to the radio as it was.
  - It also changes and opens the folder, and deletes files, with a confirmation.
  - SETUP holds the formats, the IQ memory, the pre-roll, and the auto timing on knobs.
- **IQ files from elsewhere play too:** WAV (8-bit unsigned, 16, 24 or float), with the frequency
  read from an `auxi` chunk or an `…_14074000Hz_…` name, and SigMF (`ci16_le`, `cf32_le`, `ci8`,
  `cu8`).

## Decoders: FT8, WSPR, CW, PSK31

Open the **DECODE** tab (**D**) and pick a mode. It shows the dial, a countdown and a bar through
the slot for FT8 and WSPR, or the signals in the box for CW and PSK31. Under DECODES, filter the
list, **CLEAR** it, or open the **LOG**.

**What the decoder hears:**
- It reads its own 12 kHz USB channel covering 300–3300 Hz above the VFO. In CW mode that's above
  the VFO less the CW pitch.
- That channel is taken from the IQ independently, so what you listen to doesn't matter.
- The box shows as a tinted band on the spectrum.

**The modes:**
- **FT8:** tune USB to 14.074 MHz, or any FT8 frequency. Every UTC 15-second slot is decoded when
  it ends.
  - SubFloor's decoder is ported from the Mac app, with ft8_lib for the error correction. It
    decodes down to about −20 dB.
  - Messages appear beside their signals on the waterfall when you're zoomed in (CQs in green), and
    in the panel with SNR, time offset and audio frequency, plus a filter.
- **WSPR:** tune USB to the WSPR dial (14.0956, 7.0386 MHz…). The two-minute slots on even
  minutes are decoded to about −26 dB, with up to three subtraction passes.
- **CW and PSK31:** every signal found in the box (up to 8) gets its own decoder with its own AFC.
  - The newest text shows beside the signal on the spectrum; the panel shows the full text.
  - CW handles 5–40 WPM and works down to about −8 dB.
  - PSK31 detects BPSK and QPSK by itself, in either phase sense, and works down to about −10 dB.

Every decode is appended to `~/.local/share/subfloor/decodes.log`. The demo band sends real FT8
and WSPR messages in UTC-aligned slots, and a CW beacon at 14.030 MHz, so you can try the decoders
without a radio. RTTY is not decoded yet, as in the Mac app, and auto-ID (naming a signal's mode by
itself) comes next.

## Scanning

The **SCAN** tab (**S** starts and stops it) steps through channels and stops where the squelch
opens.

- **What it scans.** **BOOKMARKS** scans your bookmarks in their own modes and bandwidths; click a
  group to pass it over. **RANGE** scans from one frequency to another by a step (1 kHz to
  100 kHz), in the current mode. **FROM VIEW** takes the range the display shows.
- **Timing.**
  - **LISTEN** is how long each channel is heard (250 ms by default; longer where the radio has to
    retune).
  - **HANG** is how long it waits for a reply after a signal ends.
  - **DWELL** limits the stay on one signal (∞: as long as it lasts).
  - **SQUELCH** is the receiver's squelch level, which decides what stops the scan. Starting a scan
    turns the squelch on.
- **While scanning.** **HOLD** stays on the channel. **SKIP** (Shift+S) moves on. **LOCKOUT**
  passes the channel over from then on; the LOCKOUTS list takes it back. Tuning by hand stops the
  scan.
- **Readout.** The tab shows the channel, how long a signal has been open, the channels a second,
  and where the scan is in the list. The display shows a SCAN badge while it runs.

## Connecting other programs

The **CONNECT** section of the RADIO tab links SubFloor to WSJT-X, fldigi, JS8Call and loggers.

- **RIGCTL** runs a server that speaks Hamlib's `rigctld` protocol on `127.0.0.1:4532`.
  - In the other program choose the rig **Hamlib NET rigctl**, the network server
    `127.0.0.1:4532`, and PTT **None** (SubFloor only receives).
  - It reads and sets the frequency and the mode (WSJT-X's PKTUSB is USB), reads the S-meter, and
    sets the volume.
  - The status shows how many programs are connected. `rigctl_port` and `rigctl_any = true` (to
    listen on every interface, not only this computer) are in native.toml.
- **DIGI OUT** is a second audio output: the receiver's audio before the mute, at its own
  **LEVEL**, so you can silence the speakers and still feed a decoder.
  - **SubFloor Cable (virtual)**, the default, makes a sink of that name while it plays. In WSJT-X
    or fldigi choose the input **Monitor of SubFloor Cable**.
  - **‹ ›** choose another output instead: the default one, or any sound device.

## Using it

| | |
|---|---|
| Click the spectrum or waterfall | tune |
| Wheel | tune by the step; **Ctrl+wheel** zooms |
| Two fingers on a trackpad | up/down zoom, sideways pan |
| Drag | pan (at full span, drags the band like a dial) |
| Drag a passband edge | set the bandwidth |
| Drag the scale strip | resize spectrum and waterfall |
| Double-click | whole span |
| Click the band plan strip | go to that band |
| Click a bookmark flag | tune it |
| Knobs | drag up/down (Shift: fine), wheel, double-click to reset |
| Frequency digits | wheel or drag a digit; click to type (`14.074`, `7074k`, `+5k`) |
| Keys | Space run/stop · ←/→ step · ↑/↓ ten steps · , and . half a span · F frequency · M mode · [ ] bandwidth · −/= volume · U mute · Q squelch · N noise reduction · Z/X/0 zoom · C centre · P peak · V persistence · A auto levels · B bookmark · K LIST tab · S scan · Shift+S skip · L band plan · T time marks · R record audio · Shift+R record IQ · O REC tab · D DECODE tab · I stats · ? keys |
| Status strip | click **STATS** or **KEYS** (no function keys needed on a MacBook) |

Settings are saved in `~/.config/subfloor/native.toml`.

### Environment variables

- `SUBFLOOR_GPU=low` uses the integrated GPU instead of the discrete one.
- `SUBFLOOR_THEME_DIR` points to a theme folder other than Omarchy's current one.
- `SUBFLOOR_MUTE=1` runs without audio.
- `SUBFLOOR_AUDIO_WAV=file.wav` also writes the audio to a file.
- `SUBFLOOR_AUDIO_MS` sets the sound server buffer (default 100 ms). Lower is snappier when tuning.
  Some output devices, a MacBook's T2 speakers among them, only start with 100 ms or more.

## Development

```bash
cargo test --release          # unit tests
cargo clippy --release        # lints (kept clean)
# Render without a window, with scripted input (for checking the UI on machines without a display):
cargo run --release -- --screenshot shot.png --seconds 6 --event 2:click:640,330 --event 3:zoom:640,330,4
```

The crates:

- `sf-dsp`: the demo band, the RSP's tables, the spectrum analyzer and the receiver (`rx/`).
- `sf-modem`: the decoders, ported from the Mac app:
  - FT8, with the vendored ft8_lib in `Sources/CFT8` built by `cc`;
  - WSPR (codec, Fano decoder, demodulator);
  - CW (Viterbi keying segmentation);
  - PSK31 (BPSK and QPSK);
  - the modem channel and the slot and streaming engine.
- `sf-record`: the recorders (pre-roll ring, writer thread, auto trigger), WAV, FLAC (its own
  encoder) and SigMF writers, and the readers for playback.
- `sf-audio`: audio out through libpulse-simple, loaded when SubFloor starts, with a jitter
  buffer.
- `sf-sdrplay`: the SDRplay API, loaded when the app starts, and the RSP's own thread. Its
  declarations are checked against the installed header, and it is tested end to end against a
  mock library (`tests/mock_sdrplay.c`). `SUBFLOOR_SDRPLAY_LIB` points SubFloor at another copy of
  the library.
- `sf-gfx`: the WGSL shaders and renderers for the display and the front panel.
- `sf-app`: the window, the layout, input, theme and settings.
