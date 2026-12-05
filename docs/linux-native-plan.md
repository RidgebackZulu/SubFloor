# SubFloor for Linux: a native rewrite

A plan for replacing the current Linux port with a native Linux application. The current port is the
Swift engine with a web page for its window. The replacement is written from the ground up in Rust,
draws everything on the GPU, and exposes every control on the RSP and the receiver that matters in
practice. The Mac app is not affected.

## Status

- **Decisions:** Rust; SDRplay only for now. The target is a MacBook Pro with a Radeon Pro 5500M
  (4 GB) driving a 3072×1920 Retina display at 60 Hz, at 2× scaling.
- **M0 is built** (`linux/`, see [linux/README.md](../linux/README.md)): the GPU display, a
  realistic front panel, the demo band, the theme and the performance overlay.
- **M1 is built:** the SDRplay API loaded at run time, on the RSP's own thread. It has per-model
  controls, IQ blocks tagged with the frequency they were taken at, overload and gain events,
  hot-plug, and a demo fallback with a banner. It is tested against a mock library.
- **M2 is built:** the receiver chain is ported from the Mac app, with SAM, a noise blanker, an
  auto-notch and FM de-emphasis added. Audio goes out through PipeWire's PulseAudio interface,
  loaded at run time. The receiver section sits under the display.
- **M3 is built:**
  - A band plan strip: ITU region from the time zone, sub-bands when zoomed in, click to go there,
    editable in TOML.
  - Bookmark flags and a bookmarks list, reading and writing the Mac's bookmarks.json format.
  - UTC time marks on the waterfall.
  - An eased zoom.
  - A 10-bit swapchain when Hyprland shows 10 bits, with dithering at the depth in use.
  - Waterfall history was already stored at full FFT resolution, so zooming into it is lossless.
- **M4 is built:**
  - Audio and IQ recording from a pre-roll (5–120 s) and auto-record on the squelch, ported from
    the Mac's AutoRecordTrigger.
  - Audio as FLAC (SubFloor's own encoder, checked against the reference decoder) or WAV; IQ as
    WAV with an auxi chunk, or SigMF.
  - A recordings browser with in-app audio playback, and IQ files as a source with pause, seek,
    loop and speed.
- **M5 is built:**
  - FT8 (ft8_lib plus the Mac's coherent demodulator), WSPR, CW and PSK31 (BPSK and QPSK), each
    ported from the Mac app with its tests.
  - A modem channel independent of the speakers, UTC slot decoding, and per-signal streaming
    decoders.
  - A decoder panel, labels on the waterfall and spectrum, and a decode log.
  - RTTY stays identify-only, as in the Mac app.
- **M6 is built:**
  - A `rigctld`-compatible server (Hamlib's network protocol, port 4532), checked against Hamlib's
    own `rigctl` client.
  - A second audio output for digital-mode programs, into a "SubFloor Cable" null sink made while
    it plays, or any sound device.
  - A squelch-stop scanner over bookmark groups or a range, with listen, hang, dwell, hold, skip
    and lockouts.
  - A tabbed side panel holding the bookmarks, recordings, decoder and scanner.
  - A PKGBUILD (`makepkg -si` from the checkout) and an AUR `subfloor-git` package. The binary is
    now `subfloor`.
  - The Swift web port (`Sources/SubFloorLinux`, its CPulse shim, its tests and `scripts/linux`) is
    retired. The Accelerate and simd shims stay, so the shared Swift modules still build and test
    on Linux as the reference for the Rust ports.
- **Next:** auto-ID (porting the Mac's SignalClassifier) and RTTY, then M7.

## 1. Why rewrite, and what "done" looks like

The current Linux port works, but its window is a browser page. Canvas 2D drawing, base64 spectrum
frames over HTTP and CSS widgets cap how sharp, smooth and dense the display can be. It also exposes
only a small part of what the RSP can do.

Done means:

- **Native and GPU-drawn.** A native Wayland window on Omarchy/Hyprland (X11 also works). Every
  pixel is drawn by the GPU through Vulkan, at the display's full physical resolution: 4K and
  fractional scaling are crisp, with no browser.
- **Smooth.** The display runs at the monitor's refresh rate (60–240 Hz) with no dropped frames. It
  sustains 10 MS/s from the radio without dropping samples.
- **Every practical knob.** Each RSP setting the SDRplay API offers is a control, along with a full
  receiver chain (section 5).
- **Feature parity.** Everything the current Linux port does: demodulation, decoders, recording with
  pre-roll, auto-record, bookmarks, IQ playback and the Omarchy theme. Then the Mac-only features, in
  order of usefulness.
- **Easy to install.** `makepkg -si` (a PKGBUILD) on Omarchy, with an AUR-ready package. The binary
  runs without the SDRplay API installed and finds it when it is there, so one build serves everyone.

## 2. Technology choices

| Part | Choice | Why |
|---|---|---|
| Language | **Rust** (stable) | As fast as C/C++, with no garbage collector, so real-time audio and DSP are safe. Memory and thread safety matter in a program with a radio callback thread, a DSP thread, an audio thread and a render thread. Cargo makes the Arch packaging simple. |
| GPU | **wgpu** (Vulkan backend; OpenGL fallback) | Modern, explicit GPU API with WGSL shaders. Works on AMD, Intel and NVIDIA. Compute shaders for the waterfall's level-of-detail. |
| Window | **winit** | Native Wayland: fractional scaling, `app_id` = `subfloor` for Hyprland rules, IME, and high-refresh frame pacing. |
| Controls | **egui**, restyled | Immediate-mode, so hundreds of live controls are cheap to build and always in sync with the radio. It renders into the same wgpu frame as the spectrum, with no second toolkit. SubFloor's own widgets (knobs, dB sliders, segmented buttons, the frequency readout) are painted on top of it so it does not look like stock egui. |
| FFT | **rustfft** | Pure Rust, with AVX/AVX2/NEON chosen at run time. A 65,536-point FFT takes well under a millisecond. |
| Radio | **SDRplay API 3.x**, bound with bindgen and loaded with **libloading** at run time | No build-time dependency, which fixes today's "rebuild after installing the API" trap. Every RSP model (1A, 1B, 2, duo, dx, dxR2) comes for free. |
| Audio | **PipeWire** (`pipewire` crate); ALSA through `cpal` as a fallback | A native, named stream ("SubFloor"), so it shows up in Omarchy's mixer and can be routed straight into WSJT-X or fldigi. |
| Threads | `rtrb` (lock-free SPSC rings), `triple_buffer`, `crossbeam` | No locks on the radio, DSP or audio paths. |
| FT8 | Reuse the vendored **ft8_lib** C code (`cc` crate) | Already in the repository, proven, and fast. |
| FLAC | `libflac-sys` (libFLAC) | The reference encoder. No more shelling out to `flac`. |
| Settings | `serde` + TOML in `~/.config/subfloor/` | Imports the current `settings.json` and `bookmarks.json` once. |

**Alternatives considered:**

- **C++ with Dear ImGui and OpenGL** (SDR++'s stack): as fast, but more work to keep thread-safe, and
  a dated look without heavy restyling.
- **Qt/QML**: beautiful, but heavy, and custom GPU drawing inside it is awkward.
- **iced or Slint**: prettier defaults, but slower to build a very dense control surface in.
- **Zig**: too young an ecosystem for wgpu, PipeWire and FFT work.

## 3. Architecture

```
SDRplay API callback ─┐            ┌─► Spectrum thread: windowed FFTs (Welch), averaging, peak/min hold
IQ file / demo source ─┼─► IQ ring ─┤        └─► triple buffer ─► render thread (GPU upload, ~1 ms)
                       │ (lock-free)└─► DSP thread: NCO shift → polyphase decimation → channel filter
                       │                 → noise blanker → demod → AGC → squelch → NR → notch → audio
                       │                      ├─► audio ring ─► PipeWire callback
                       │                      ├─► recorder (pre-roll ring, audio and IQ, its own thread)
                       │                      └─► modem workers (CW, PSK31, RTTY, FT8, WSPR; a thread pool)
UI thread (winit + egui): input, layout, state ─► commands to the threads (lock-free queue)
```

- **One-way data flow.** The UI never touches the DSP state directly. It sends commands, such as
  "set bandwidth 2.4 kHz", through a queue, and reads snapshots back. The DSP thread never waits for
  the UI.
- **Frame pacing.** The render thread draws the latest spectrum at vsync, and the spectrum thread
  runs at its own rate. A slow frame never stalls the radio, and a burst from the radio never stalls a
  frame.
- **Health is visible.** Dropped samples, ring fill, DSP load per stage, GPU frame time and audio
  underruns appear in a status strip, with a detailed overlay on F12. Most "it stutters" reports can
  then be diagnosed from a screenshot.

**Workspace layout.** A new `linux/` folder in this repository, so the Swift sources stay the
reference.

```
linux/
  Cargo.toml                 workspace
  crates/sf-dsp              NCO, FIR/polyphase, resamplers, demodulators, AGC, NB, NR, notch, analyzer
  crates/sf-radio            Source trait; sdrplay (run-time loaded), iq-file, demo; later SoapySDR
  crates/sf-modems           CW, PSK31, RTTY, WSPR (ported), FT8 (ft8_lib)
  crates/sf-record           WAV, FLAC, SigMF, pre-roll ring, auto-record
  crates/sf-signalid         Signal ID (ported last)
  crates/sf-gfx              wgpu renderers and WGSL shaders: spectrum, waterfall, persistence, overlays
  crates/sf-app              the binary: window, UI, settings, theme, keys, rigctld server
  packaging/                 PKGBUILD, .desktop, icon, Hyprland snippet
```

## 4. The display: GPU design

The display is what the rewrite is for, so it gets the most engineering.

**Waterfall: lossless, zoomable history.**

- **Full-resolution history.** Each FFT row is stored at full resolution, as f16 values, in a GPU
  ring buffer. For example, 65,536 bins × 1,024 rows is 128 MB. The depth adapts to the GPU's memory.
- **A max pyramid per row.** When a row arrives, a compute shader builds its max pyramid (the bin
  maxima at ½, ¼, … resolution).
- **Per-pixel lookup.** The fragment shader picks the pyramid level that matches each pixel's span of
  bins, so a narrow signal never vanishes when zoomed out.
- **Zooming re-renders the past.** Zooming into the waterfall shows old rows at the new resolution
  rather than a stretched bitmap. Most SDR programs cannot do this.
- **No texture-size limit.** Storage buffers sidestep GPU texture limits of 8,192–16,384 pixels, so
  FFTs up to 262,144 points fit.

**Colour.**

- **Colour maps.** Perceptual maps (SubFloor, Turbo-like, Viridis, Magma, Inferno, greyscale) plus
  one derived from the Omarchy theme. They are stored as 1,024-entry RGBA16F lookups, so gradients
  are smooth.
- **No banding.** Blue-noise dithering, and a 10-bit swapchain where the display supports it.
- **Levels.** Automatic levels follow the noise floor (as now), with manual floor and range.

**Spectrum trace.**

- Drawn as an anti-aliased polyline in the shader: analytic coverage, so it is smooth at any width
  and has no stair-steps.
- A gradient fill below it, and optional glow.
- Live, averaged, peak-hold (with decay) and min-hold traces, each with its own colour.

**Persistence mode.** A real-time-spectrum-analyser view. Every FFT is accumulated into a density
texture on the GPU with exponential decay, so intermittent and bursty signals stand out. It is drawn
with the colour map.

**Overlays.**

- **Tuning.** The passband, shaded with the filter's real shape. Drag its edges to change the
  bandwidth and drag the middle to tune.
- **Grid and scale.** A frequency grid with tick spacing that adapts to the zoom, and a dBFS or
  calibrated dBm/S-unit scale.
- **Labels.** A band-plan strip (ITU region selectable), bookmark flags, and decoded callsigns and
  messages anchored to their frequency on the waterfall. Optional UTC time marks down the waterfall.

**Motion and text.**

- **Animated zoom and pan.** Time-based, with easing and inertia, at the monitor's refresh rate.
- **Crisp text.** Glyphs are rasterised at the exact physical size: the Omarchy desktop font by
  default (found through fontconfig), plus a numeric font for the frequency readout.

**Performance budget (4K at 144 Hz).**

- GPU frame time under 3 ms on an Intel Xe or AMD 680M iGPU.
- CPU render work under 1 ms per frame.
- Uploading one new waterfall row costs about 130 KB at 65,536 bins.

## 5. Controls

The controls are grouped as the panels will be. Controls a model doesn't have are hidden, read from
the device's hardware version.

**Radio (RSP hardware)**

- **Device.** Device picker (by serial number, with hot-plug), plus the API service's status and how
  to restart it.
- **Rates and IF.** Sample rate (2–10 MS/s) and decimation (1–32), with the resulting bandwidth
  shown. IF bandwidth (200 kHz – 8 MHz) and IF mode (zero-IF / low-IF).
- **Gain.** LNA state, with the actual attenuation in dB for the current band from SDRplay's tables.
  IF gain reduction (20–59 dB). Hardware AGC (off / 5 / 50 / 100 Hz) with its set point. The total
  system gain is shown live from the API's gain callback.
- **Overload.** The API's power-overload event is shown on screen and acknowledged automatically, as
  the API requires.
- **Front end.** FM broadcast notch, DAB notch, Bias-T, antenna port (RSP2, RSPduo, RSPdx), HDR mode
  (RSPdx) and PPM correction.
- **Corrections.** DC offset and IQ imbalance correction.
- **Upconverter.** Offset for a HamItUp (+125 MHz) or any converter.

**Tuning**

- **Entry.** Type frequencies as `7.074`, `14074k` or `144.8M`. Tuning step from 1 Hz to 1 MHz, with
  snap-to-step.
- **Pointer and keys.** Click, drag, scroll and keyboard tuning, plus fine and coarse modifiers.
- **VFO and centre.** The VFO moves inside the span, and the centre follows when the VFO nears an
  edge (or is locked). A centre/VFO lock and a frequency lock.
- **History.** Back and forward through tuning history (like a browser), and A/B memories.

**Receiver**

- **Modes.** AM; synchronous AM (with sideband choice); NFM; WFM (mono, then stereo); USB, LSB, CW
  (upper or lower); DSB; raw IQ to the audio output.
- **Filter.** Bandwidth, or separate low and high cuts for SSB, adjustable by dragging on the
  display. Filter shape (soft, normal, sharp) and passband shift.
- **Mode settings.** CW pitch and a CW peak filter. FM de-emphasis (50 µs, 75 µs or off). AM carrier
  tracking.
- **AGC.** Off, fast, medium, slow or custom (attack, decay, hang, threshold). Manual gain when AGC is
  off.
- **Squelch.** By level or by SNR, with automatic threshold tracking.
- **Noise.** An impulse noise blanker (threshold, width), which on HF often matters more than noise
  reduction. Spectral noise reduction with a strength setting. A LMS auto-notch for carriers, and
  manual notches.
- **Audio.** An audio filter (low and high cut), volume, mute, output device, and a second output to
  route to a digital-mode program.
- **Meters.** An S-meter in dBm (calibrated from the gain chain, with a user offset), SNR and the
  noise floor.

**Display**

- **FFT.** FFT size (1K – 256K) and window (Blackman-Harris, Nuttall, Hann, flat-top, Kaiser β).
  Averaging mode: Welch over all samples (most sensitive) or a frame-rate snapshot, with the
  averaging time.
- **Waterfall.** Speed (rows per second, independent of the display's frame rate), colour map,
  floor, range and automatic levels.
- **Layout.** Spectrum/waterfall split (drag the divider), persistence mode, and peak/min hold with
  clear.
- **Zoom.** Span presets, plus zoom to the passband or to a band.
- **Overlays.** Toggles for the grid, band plan, bookmarks, decode labels and time marks.

**Recording and playback**

- **Formats.** Audio as FLAC (16/24-bit) or WAV; IQ as WAV (16-bit / float), SigMF or raw.
- **Capture.** Pre-roll of 5–120 s. Auto-record on squelch (minimum length, hang time). Folder and
  file naming.
- **IQ playback.** Plays an IQ file as the source, with seek, loop, speed and a position bar on the
  waterfall.
- **Browser.** A recordings browser with a player.

**Decoders**

- CW, PSK31, RTTY, FT8 and WSPR. Auto-ID, and settings per mode (CW speed range, FT8 decode depth,
  WSPR band).
- A decode list with filters, labels on the waterfall, and a log file.

**Bookmarks, band plan and scanning**

- **Bookmarks.** Groups and notes, imported from the current `bookmarks.json` and from CSV.
- **Band plan.** An editable band plan.
- **Scanner.** A bookmark and range scanner (squelch-stop, dwell and skip), which comes late in the
  plan.

**Integration**

- **Remote control.** A `rigctld`-compatible TCP server (port 4532), so WSJT-X, fldigi and logging
  programs can read and set the frequency and mode.
- **Desktop.** Omarchy theme following (live), a Hyprland `app_id`, a `.desktop` entry and a
  single-instance launch (a second launch focuses the window).
- **Keys.** Keyboard-first, keeping today's keys, with a key overview on `?`.

## 6. Porting the DSP without losing what is already proven

The Swift code has about 900 tests and years of tuning, for example the noise reducer, the CW decoder
and Signal ID. A rewrite should keep that behaviour, not rediscover it.

1. **A Swift oracle.** The Swift package now builds on Linux. A small `DSPOracle` command runs fixed
   IQ inputs through the Swift receiver, modems and recorder, and writes the outputs as test vectors.
2. **Rust tests against those vectors**, within tolerances: the same demodulated audio within −60 dB
   error, the same decodes, the same auto-record decisions.
3. **Port the existing Swift tests** case by case, as the specification of each module.
4. **Benchmarks** (criterion) for the full chain at 10 MS/s, with a budget: the DSP thread uses under
   25% of one core on a 2020-era laptop CPU.

**Porting order:** DSPCore, then Recording, then Modems (with ft8_lib reused as is), then Signal ID
(about 10,600 lines, the largest piece).

## 7. Milestones

Each milestone ends with a build you can install and run on your machine. The first one is
deliberately about the visuals.

| # | Milestone | What you can see and use | Size |
|---|---|---|---|
| M0 | **Window and display** | The workspace, a native Wayland window, the Omarchy theme, the demo source. GPU spectrum and waterfall with zoom, pan, colour maps, persistence mode and the performance overlay. | M |
| M1 | **The radio** | The SDRplay API loaded at run time, every hardware control from section 5, the overload and gain readouts, hot-plug and service-down handling. IQ file source. | M |
| M2 | **Listening** | The full receiver chain: all modes, filters with drag-to-resize passband, AGC, squelch, noise blanker, noise reduction, notch. PipeWire audio, S-meter. Settings import. | L |
| M3 | **Display polish** | Lossless zoomable history, band plan and bookmark overlays, time marks, animated zoom, 10-bit and dithering, final widget styling. | M |
| M4 | **Recording** | Audio and IQ recording, pre-roll, auto-record, SigMF, the recordings browser and IQ playback controls. | M |
| M5 | **Decoders** | CW, PSK31, RTTY, FT8 and WSPR with labels on the waterfall and a decode list; auto-ID. | L |
| M6 | **Integration** | The rigctld server, a second audio output, the scanner, the PKGBUILD and AUR package. The Swift web port (`Sources/SubFloorLinux`, `Sources/LinuxShims`) is retired. | M |
| M7 | **Later** | Signal ID, SoapySDR sources (RTL-SDR, Airspy, HackRF), multiple VFOs, transcripts, the MCP server, the SubFloor Dial. | L |

The current Linux port stays installable until M2, when the native version can do everything a
listener needs.

## 8. Testing without your desk

This container has no GPU and no RSP, so:

- **Rendering.** Tested headless on Mesa's software Vulkan (lavapipe). Screenshot tests catch
  regressions in layout and colour, and I can review each screen before handing it over. Real
  frame-rate numbers come from the performance overlay on your machine.
- **The radio.** Tested against a mock of the SDRplay API with the same callback timing. A **"Save
  30 s of IQ"** button gives me recordings of your real antenna to tune the DSP and display against.
- **Your machine.** A short hardware checklist per milestone (overload, gain steps, hot-plug, service
  restart) that you run on the RSP.

## 9. Risks

| Risk | Mitigation |
|---|---|
| egui looks like egui | SubFloor's own painted widgets and spacing. Most of the screen is the custom-drawn display anyway. |
| GPU driver differences (NVIDIA on Wayland, older iGPUs) | wgpu's Vulkan backend with a GL fallback. Memory budgets adapt to the adapter. The performance overlay shows the backend in use. |
| SDRplay API quirks (a stuck service, closed source) | The API runs on its own thread with timeouts. A clear banner with the restart command. Mock-API tests for the failure paths. |
| Scope (about 33,000 lines of Swift behind the app) | Milestones each ship something usable. Signal ID and the extras come last. The oracle keeps the ports honest. |
| Behaviour drifting from the Mac app | Shared test vectors from the Swift oracle, and the same settings and file formats. |

## 10. Decisions for you

1. **Rust** (recommended) or **C++**?
2. **SDRplay only**, or SoapySDR for other radios too? SoapySDR is planned as M7 and doesn't change
   the design.
3. **Your hardware**: GPU (Intel / AMD / NVIDIA) and display (resolution, refresh rate). These set
   the budgets in section 4 and which driver paths need care.
4. **What "not great" looked like**: blur, layout, colours, frame rate, or missing controls. That
   decides what M0 shows you first.
