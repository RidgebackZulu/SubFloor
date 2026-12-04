<p align="center">
  <img src="docs/images/banner.png" alt="SubFloor: a fast, native macOS receiver for the SDRplay RSP1B" width="100%">
</p>

<p align="center">
  <a href="https://github.com/RidgebackZulu/SubFloor/releases/latest"><img alt="Download SubFloor for macOS" src="https://img.shields.io/badge/Download-macOS%20·%20Apple%20Silicon-5CD6FF?style=for-the-badge&logo=apple&logoColor=white"></a>
</p>

<p align="center">
  <img alt="Latest release" src="https://img.shields.io/github/v/release/RidgebackZulu/SubFloor?style=flat-square&color=4DDB78">
  <img alt="macOS 15 or later" src="https://img.shields.io/badge/macOS-15%2B-0B1020?style=flat-square&logo=apple">
  <img alt="Swift 6.2" src="https://img.shields.io/badge/Swift-6.2-FF6B35?style=flat-square&logo=swift&logoColor=white">
  <img alt="SDRplay API 3.15" src="https://img.shields.io/badge/SDRplay%20API-3.15-FFB847?style=flat-square">
</p>

<h3 align="center">Plug in your RSP1B, hit Space, and watch the band light up.</h3>

SubFloor is a native macOS receiver for the SDRplay RSP1B. It's built for Apple Silicon, with a Metal
waterfall that keeps up with the radio. It decodes every digital signal in your passband at once, and it
records lossless audio and IQ that start *before* you press the button.

## ✨ What it does

- 🌊 **A waterfall that keeps up.** Metal rendering at up to 120 fps, FFTs up to 65,536 points, and
  pinch, zoom and pan that never retune the radio.
- 📡 **Decodes the whole passband at once.** Every CW, PSK31, FT8 and WSPR signal in the receiver's
  passband gets its own decoder. Right-click one and the bench shows its waveform, its spectrum within
  ±100 Hz and its IQ.
- 🔍 **Knows what it's hearing.** Rest the pointer on a signal and SubFloor says what it is: RTTY, FT8,
  WSPR, SSB voice, DMR and more. Right-click for the full card. It names a signal only when it's sure, and
  otherwise tells you what it measured. [More below](#signal-id).
- ⏪ **Records the past.** A rolling pre-roll keeps the last 5 to 120 seconds in memory, so a recording
  starts before your click. FLAC, WAV, Apple Lossless or SigMF, and all of it lossless.
- 🔴 **Records while you're away.** Auto records every transmission the squelch lets through, and the
  Recordings window lays the day out in lanes, one per frequency, with a player you can scrub from the
  Dial. [More below](#auto-record).
- 🗣️ **Finds the voices for you.** Each recording is transcribed by Whisper, marked green when someone
  is talking, and searchable by what was said. [Set it up](#-transcripts-in-three-steps).
- 🎧 **Every voice mode.** AM, NFM, WFM, USB, LSB and CW, with AGC, squelch and drag-to-resize
  passbands.
- ⬆️ **HamItUp in one click.** Upconverter mode tunes the radio 125 MHz above what you see, so HF and
  LF work through a HamItUp.
- 🎛️ **A real tuning knob.** The SubFloor Dial (an M5Stack Dial) tunes from 1 Hz to 1 MHz a step,
  switches AM/LSB/USB with a tap, and connects over Bluetooth or USB. [More below](#subfloor-dial).
- 🔖 **Bookmarks on the spectrum.** Flags float above the signals; click one to tune, right-click to edit.
  Groups, notes, and a manager window (⌥⌘B) for the whole list.
- 🤖 **AI agents can drive it.** Claude Code, Hermes, Codex and other agents tune, listen, record, decode
  and log bookmarks through SubFloor's MCP server, on this Mac only. [Set it up](#-ai-agents-mcp).
- 🛟 **Calm when the radio isn't.** No RSP or a stuck SDRplay service? SubFloor falls back to a built-in
  demo signal and tells you how to fix it.

## 📡 Every FT8 signal on 20 m, live

<p align="center"><img src="docs/images/ft8.jpg" alt="SubFloor decoding 23 FT8 messages in one slot on 20 m, with the bench showing the strongest signal's waveform, micro spectrum and IQ" width="100%"></p>

That's a real capture from an RSP1B through a HamItUp: 23 FT8 messages decoded in one 15-second slot,
from across North America and Europe. The amber row is locked on the strongest signal, and the bench
above the list takes it apart.

## ⏪ Missed the start? You didn't.

<p align="center"><img src="docs/images/recording.jpg" alt="SubFloor recording audio and IQ on the 19 m shortwave broadcast band, started 20 seconds before the click" width="100%"></p>

The 19 m shortwave broadcast band, two megahertz wide. Both recordings started 20 seconds before the
click, because the save buffer never stops running. Press **Audio**, **IQ** or **Both** (⌘⇧A, ⌘⇧I,
⌘⇧R) and SubFloor writes what it has already heard, then keeps going.

## 🎛 Lossless, your way

<p align="center"><img src="docs/images/recording-settings.png" alt="SubFloor's recording settings: pre-roll length, audio and IQ formats, sample formats, memory limit and folder" width="100%"></p>

## 🚀 Install

<p align="center"><img src="docs/images/install.png" alt="The SubFloor disk image: drag SubFloor to Applications" width="560"></p>

1. **Install the [SDRplay API 3.15](https://www.sdrplay.com/api/).** SubFloor links against it and
   won't open without it.
2. **Download `SubFloor-x.y.z.dmg`** from the [latest release](https://github.com/RidgebackZulu/SubFloor/releases/latest),
   open it, and drag SubFloor to Applications.
3. **Open it.** SubFloor is signed with a Developer ID and notarized by Apple, so it opens like any
   other app.

You need an Apple Silicon Mac with macOS 15 or later. No radio yet? SubFloor runs a built-in demo
signal around 14.1 MHz, so you can explore everything first.

## 🐧 Linux and Omarchy

SubFloor also runs on Linux, made for [Omarchy](https://omarchy.org) (Arch + Hyprland) and fine on
any Arch-based system. It is the same receiver engine as the Mac app: the same demodulators, AGC,
noise reduction, CW/PSK31/FT8/WSPR decoders and lossless recorder. Its window is a local page that
opens as an Omarchy web app, and it wears your Omarchy theme, changing when you switch themes.

```bash
git clone https://github.com/RidgebackZulu/SubFloor && cd SubFloor
scripts/linux/install.sh --with-sdrplay
```

The script installs what it needs with pacman: Swift (`swift-bin` from the AUR if pacman has no
Swift), plus flac, ffmpeg and libpulse. `--with-sdrplay` runs SDRplay's own API installer, which asks
you to accept its licence, and then enables the `sdrplay` service. The script builds a release binary
and installs it into `~/.local`, with a launcher entry, so SubFloor shows up under Super + Space. Leave
out `--with-sdrplay` to try it on the demo signal first. Run it again, with the flag, once you have a
radio. `scripts/linux/uninstall.sh` removes it.

- **The window.** `subfloor` opens it with `omarchy-launch-webapp`, or a Chromium-family browser in
  app mode. Closing the window quits SubFloor. `subfloor --no-window` keeps it running in the
  background, for example to auto-record overnight; open http://127.0.0.1:7355/ to see it. Running
  `subfloor` again brings the window back.
- **Keys.** Space starts and stops the radio. F types a frequency (`7.074`, `14074k` and `14074000`
  all work). ←/→ tune and ↑/↓ tune ten times as far. M changes the mode and `[` `]` the bandwidth.
  Q is squelch, N noise reduction, −/= volume, R/I record audio or IQ, A auto-record, B adds a
  bookmark, D picks the digital mode and Z/X/0 zoom. Click the spectrum to tune; scroll to nudge, and
  Ctrl+scroll or drag to zoom and pan.
- **Files.** Settings are in `~/.config/subfloor/settings.json` and bookmarks in
  `bookmarks.json` beside it. Recordings go to `~/Music/SubFloor`, or your XDG music folder. Audio is
  saved as FLAC, WAV or Apple Lossless, and IQ as WAV or SigMF. `subfloor --iq FILE.wav` plays back an
  IQ recording.
- **The RSP.** If SubFloor shows "No SDRplay radio", start the service with
  `sudo systemctl enable --now sdrplay` and choose SDRplay RSP → Use in Settings.
- **Only on the Mac, for now.** Transcripts, the MCP server, the SubFloor Dial, the Recordings
  window's lanes and Signal ID's hover cards.

The UI is served on 127.0.0.1 only. It refuses requests that name any other host, and commands from
other web pages.

## 🗣️ Transcripts in three steps

Transcripts are optional. They need an [OpenRouter](https://openrouter.ai) key; Whisper costs about
3 cents per hour of audio.

1. **Get a key.** Sign in at [openrouter.ai/keys](https://openrouter.ai/keys), create a key and add a
   little credit. The key starts with `sk-or-`.
2. **Put it in a `.env` file.** A plain-text file named `.env` holding one line:
   ```
   OPENROUTER=sk-or-v1-your-key-here
   ```
   `OPENROUTER_API_KEY=` works too. In TextEdit, choose Format → Make Plain Text first, and say
   *Use "."* when it asks about the name.
3. **Import it.** In SubFloor, open Settings (⌘,) → Transcription → **Import from .env…** and pick the
   file. In the file picker, ⌘⇧. shows hidden files like `.env`. It says **Key saved ✓** when it's in.

The key is kept in the macOS Keychain, so you can delete the `.env` file afterwards. Pasting the key
into the key field and pressing **Save** does the same thing. From then on every new recording is
transcribed once it closes; *Transcribe older recordings* in the same panel sends the ones you
already have, and shows the cost first. [What you get](#transcripts).

## 🤖 AI agents (MCP)

SubFloor has an MCP server, so an AI agent can work the radio for you: you ask, it researches, tunes,
listens, records and logs. It's off until you switch it on, it answers only this Mac, and only agents
holding its token.

1. **Switch it on.** Click the **MCP** button in the top bar (or Radio › MCP Server…) and tick **Enable the
   MCP server**. The button glows while an agent is connected and pulses with every request.
2. **Pick your agent.** The Setup tab has a ready snippet for Claude Code, Hermes, Codex, Gemini CLI, Cursor,
   VS Code, Claude Desktop and more, with the address and token filled in.
3. **Paste it, or click Add.** For Claude Code and Gemini CLI, **Add** does it for you. For Claude Code and
   Hermes, the SubFloor plugin also brings a skill that teaches the agent to work the radio well:
   ```
   /plugin marketplace add RidgebackZulu/SubFloor
   /plugin install subfloor@subfloor
   ```
   (one line at a time in Claude Code), or `hermes plugins install RidgebackZulu/SubFloor/plugins/subfloor --enable`.
   [More in the plugin's README](plugins/subfloor/README.md).

Then ask, for example:

- "What type of signal is my cursor on?"
- "Research a broadcast, then at its time tune, record, and set the squelch above the noise floor."
- "Generate a map of the FT8 talkers."
- "Look up the callsign…"
- "Research pirate stations, hunt the band for audio, and record only real pirates, not noise."
- "Research propaganda stations and their schedules."
- "Scan 4–7 MHz, identify what's there and log the digital signals as bookmarks."

The **Event log** tab shows every call an agent makes. Agents never transmit, never delete a recording or
your bookmarks, and every recording they start stops by itself. They can ask what a signal is, too: a scan
steps the radio across a band and puts it back, but never while you're recording. A scan wider than the capture
reads each step for only about 3 s and names from tone numbers only, so slow signals such as FT8 and WSPR come back
unnamed until the agent tunes to one and asks again, or scans with a longer `dwell_seconds` (up to 30 s a step). Not built yet: recording at a
set time with no agent present, and a measured noise floor. Agents work around them for now.

## Build from source
You need macOS 15 or later on Apple Silicon, Xcode 26 (Swift 6.2), and the
[SDRplay API 3.15](https://www.sdrplay.com/api/) installed at `/usr/local/lib/libsdrplay_api.dylib`.
```bash
swift run -c release SubFloor        # run from source
scripts/bundle.sh                    # build build/SubFloor.app (with its icon)
VERSION=0.1.0 SIGN_IDENTITY="Developer ID Application: …" scripts/make_dmg.sh   # signed release DMG
python3 scripts/make_icon.py Sources/SubFloor/Resources/AppIcon.png   # redraw the icon (needs Pillow, NumPy)
swift test                           # unit tests
SUBFLOOR_SIGNALID_MATRIX=1 swift test --filter SignalIDTests   # also Signal ID's full accuracy matrix, scenes and sweeps
SUBFLOOR_HW=1 swift test             # also run the RSP1B hardware smoke test
```

On Linux the same package builds the `subfloor` product instead of the Mac app. Apple's Accelerate
and simd are replaced by small C and Swift stand-ins in `Sources/LinuxShims`, which match vDSP's
conventions. SDRplay support is built when `/usr/local/include/sdrplay_api.h` is present.
```bash
swift run subfloor --demo            # run from source on the demo signal
swift test                           # unit tests, including SubFloorLinuxTests
```

### When the RSP won't connect
The SDRplay API service must be running, or the RSP can't be opened: SubFloor then falls back to the
demo signal (use Retry once it is up). If the service stops answering (a client that died inside the
API can leave its lock held), SubFloor shows "Connecting…", then runs the demo signal with a banner.
Restart the service with `sudo launchctl kickstart -k system/com.sdrplay.service` (the banner copies
it) and reopen SubFloor. Ctrl-C, `kill` and closing the terminal quit SubFloor normally, so the RSP is
always released.

## Using it
| Action | How |
| --- | --- |
| Tune | Click anywhere on the spectrum · scroll a readout digit · click readout and type `14.074`, `7074k`, `144.39m` |
| Quick tune | ⌘L or `/` — frequency or bookmark name (`ft8 20`) |
| Run / Stop | Space or ⌘R |
| Open IQ recording | ⌘O (stereo I/Q WAV) |
| Record | Top-bar `Audio` / `IQ` / `Both` (⌘⇧A / ⌘⇧I / ⌘⇧R); red with the elapsed time while recording. See Recording |
| Auto-record | Top-bar `Auto` (⌘⇧T): records whenever the squelch opens. See Auto-record |
| Recordings | Top-bar `Recordings` (⌘⇧L), with a red badge counting unheard recordings |
| Noise reduction | Top-bar NR (⌘⇧N); its pop-up sets Light to Strong. Also in the Recordings player |
| Transcripts | Optional speech-to-text for recordings: Settings → Transcription, Radio → Transcribe Recordings, or the `Transcribe` chip in the Recordings header. See Transcripts |
| Reset zoom | ⌘0 |
| Step VFO | ← / → (⇧ ×10); with a modem mode on they move the modem cursor instead |
| Mode | Top bar, or `[` / `]` |
| Zoom / pan | Pinch or ⌥-scroll / two-finger scroll or drag — never retunes the radio |
| Bandwidth | Drag a passband edge (in SSB, the far one; the near one is the tuning line) |
| Bookmarks | ⌘D add · ⌘B show on spectrum · sidebar list · ⌥⌘B the bookmark manager |
| HamItUp | Top-bar button (green when on) or ⌘U (LO set in Settings, default 125 MHz) |
| Tune a bookmark | Click its flag above the spectrum: frequency, mode, passband width and HamItUp, at the current zoom |
| Edit a bookmark | Right-click (or ⌃-click) its flag: name, frequency, mode, bandwidth, group (pick one or type a new one), HamItUp, notes; Use Current Tuning, Tune or Delete |
| Manage bookmarks | Radio › Bookmarks… (⌥⌘B): every bookmark in a sortable table, filtered by group or search (notes too). Double-click tunes, ⌫ deletes, drag rows onto a group or select several to move them together. Bookmarks an AI agent saved are marked **MCP** |
| AI agents | Top-bar **MCP** button or Radio › MCP Server…: switch the server on, copy a snippet for your agent, watch the event log. See [AI agents](#-ai-agents-mcp) |

### Signal ID
Rest the pointer on a signal for half a second and a line appears on the spectrum: `RTTY · 45.45 Bd · 170 Hz
shift · 91%`. Right-click (or ⌃-click) for the card, which has the name and how sure SubFloor is, what it
measured (bandwidth, SNR, symbol rate, shift, tones), the other things it could be and why, and buttons to
**Tune** to it (in the mode and width that suit it), **Bookmark** it (into an **Identified** group) or **Copy**
it. A very slow or narrow signal, like WSPR, takes a few seconds longer; the line says it's still measuring.

At a wide zoom one point covers several signals, and the answer says what's there: `FT8 · 9 signals ·
14.0731–14.0755 MHz` for a group of FT8 stations, `Several signals: FT8 ×6, unknown ×2` for a mix. The card lists
each one with its frequency, its name and its own **Tune**. A station SubFloor didn't measure itself, only found
beside measured FT8 ones with the same slots and width, reads `likely FT8 · not measured`. A line of an interference
comb across the capture says `Interference comb · 19.3 kHz spacing`; it can be copied but not bookmarked. Empty
spectrum says `No signal`: before saying so it looks back up to 16 s, since FT8 stations often send only every other
slot.

The card's evidence now includes what it saw of the signal itself, such as "transmissions start on 15 s UTC
boundaries" and "the two tones take turns", and, where SubFloor could decode it, what was heard: the card tries a
decode of its own on the IQ it holds (an FT8's latest complete slot, a likely RTTY or PSK31), privately, without
touching the decoder panel or its history. A checked FT8 message names the signal for certain. The hover line never
decodes; the card does, and so do agents' `identify_signal` and their scans inside the view or with a dwell (their
`get_cursor` doesn't). The IQ ring reaches back
as far as the IQ pre-roll, 30 s by default, so an FT8 station you click while it's transmitting may not be confirmed;
the card says so.

**Tested on real signals:** FT8, FT4 and one 2-FSK signal, from the owner's recordings. Every other mode is
tested on generated signals only. The figures below come from those real recordings, from parts held out from all
tuning, on the 1 MS/s recordings themselves (and, in brackets, on the small clips cut from them for the tests):

| Test | Result |
| --- | --- |
| FT8, hover (no decode) | named FT8 in 48% of windows (78/163; clips 83/163) |
| FT8, card with its trial decode | 51% (83/163), the same as its first answer: 13 of all 196 FT8 windows (both parts) got a message checked against the decoded truth, none another station's |
| FT4, hover | 8/12 |
| FT8 group at the owner's zoom | 72% (118/163; clips 117/163) |
| The 2-FSK (one emitter, split by time) | 6/8 (clips 7/8) |
| Interference comb lines | 14/14 labelled comb or No signal, never a mode |
| Empty spectrum read as `No signal` | 35/36 |
| Wrong names | 0 |

The targets were 80% for FT8, FT4, the FT8 group and the 2-FSK, and 95% for empty spectrum; FT8, FT4 and the FT8
group miss theirs, and so does the 2-FSK on the recording, by one window in eight. The 2-FSK is a single emitter, its recording
split by time into the tuning and held-out parts, so its figure says less than the count suggests.

It names SSB and AM voice, CW, RTTY, PSK31, FT8, WSPR and other HF data modes, and VHF and up ones such as
NFM, WFM, DMR, P25, APRS, POCSAG and AIS. **It never guesses.** A name needs 70%
confidence; below that you get the family and its numbers (`2-FSK · 50 Bd · 850 Hz shift`), with the
alternatives on the card. A point with nothing there says `No signal`, and a faint one says `Too weak to
identify (SNR 4 dB)`. If a decoder you're running has already decoded the same signal in the last minute, the card
says "confirmed by decode".

The decoder panel's **Auto-detect** is separate: it has its own, narrower classifier, which looks only at the
signals in the passband and the modes the decoders handle, to pick a decoder for each, and recognises RTTY
(45.45, 50 and 75 Bd; 170, 425 and 850 Hz shift). Signal ID never starts the panel's decoders: its trial decodes
are its own.

## Recording
The save buffer is always running: each stream keeps its last 5–120 s (Settings, default 30 s) in
memory while the radio runs, and a recording starts that far *before* the click, so a signal that has
already begun is not lost. Idle, the buttons' faint red fill shows how much pre-roll is primed.

- **Audio** is the receiver's output after AGC and squelch and before the volume knob, 48 kHz mono:
  FLAC 24-bit by default, or WAV (16/24-bit, 32-bit float) or Apple Lossless. While Auto is on it is
  taken before the squelch instead, so pauses are kept as heard on air (see Auto-record).
- **IQ** is the capture at the source rate as stereo I/Q: WAV 16-bit by default (lossless for the
  RSP1B's 14-bit ADC; the name is SDR#-style, so ⌘O reads it back), 32-bit float, or SigMF
  (`.sigmf-data` + `.sigmf-meta` with rate, centre and UTC time). A retune starts a new IQ file; WAV
  files roll just under 4 GiB.
- Files go to `~/Music/SubFloor` (Settings: folder, formats, pre-roll, and the memory the IQ pre-roll
  may use, 2 GB by default; at high rates that limit shortens the IQ pre-roll and Settings says by how much).
- Names: `SubFloor_20261022_143000Z_14074000Hz_USB.flac`, `SubFloor_20261022_143000Z_14100000Hz_IQ.wav`;
  the time is the first sample's. Stopping the radio finalises any open recording.

## Auto-record
Turn the squelch on, set it just above the noise, and press **Auto** (⌘⇧T). SubFloor then records every
transmission on its own, so you can leave it on a quiet frequency all day and come back to what it
caught. The button shows a faint red ring while it listens and turns solid red with the elapsed time
while it records.

- **Starts** once the squelch has been open for *Auto-record starts after* (Settings, default 2 s, so a lone noise
  pop doesn't make a file), and the file begins half a second before the signal did.
- **Keeps the gaps.** Inside a recording, pauses up to *Keep gaps up to* (default 8 s) are recorded as
  heard on air, squelch open, so the next words aren't clipped. Longer pauses keep 2 s after the last
  word and half a second before the next, and are silent between.
- **Stops** once the squelch has stayed shut for *and stops after* (default 30 s), and the file ends 2 s after the signal.
- Pressing **Audio** during an auto recording takes it over as a manual one. Auto never records the
  demo source, and while it is on it keeps the Mac awake (the display may sleep).

### Recordings window
**Recordings** (⌘⇧L) shows one UTC day at a time: a lane per frequency, a glowing marker per recording
(brighter with a dot until you've played it), and a faint row of the squelch pops Auto ignored. Pick a
marker to load it into the player underneath: a waveform, the playhead's UTC time to the tenth of a
second, and jump chips from 0.1 s to 5 min.

| In the Recordings window | Does |
| --- | --- |
| Click or drag the waveform | Move the playhead |
| Space | Play / pause |
| Skip silence | Jump silent stretches while playing (on by default) |
| ← / → | Jump back / forward by the chosen jump |
| ⇧← / ⇧→ | Previous / next recording that day |
| ⌘F | Search transcripts (see Transcripts) |
| Clear | Mark every recording heard |

Noise reduction acts only on what you hear, never on what is recorded or decoded.

The live radio is silent while the window is open and comes back when you close it.

### Transcripts
When transcription is on, every finished audio recording is sent to Whisper Large V3 on OpenRouter and
comes back as a transcript. Nothing is ever deleted. On the Recordings timeline a recording with clear
words gets a small green dot on its marker, one with no usable speech gets a grey ring ("possible
noise"), and one that failed gets an orange dot.

- **Read along.** Select a recording and its words appear under the waveform, each at the time it was
  spoken. Click a word to jump there.
- **Search.** ⌘F in the Recordings header. Recordings without the text fade, "N matches" counts across
  all days, and ◀ ▶ (or Return) step through the matches across days. Clear the field or press Esc to
  restore everything; Esc in an empty field hands the keys back to the player.
- **Set up.** See [Transcripts in three steps](#-transcripts-in-three-steps). The key lives in the
  macOS Keychain. A copy you build yourself (ad-hoc signed) asks once per build for Keychain access:
  choose *Always Allow*.
- **Cost.** About 3 cents per hour of audio ($0.000008 per second). *Transcribe older recordings* in
  Settings shows the count and estimated cost before you start, sends failed recordings again, and can
  be stopped.
- **Privacy.** Recordings are sent to OpenRouter and the model's provider for transcription. Turn
  transcription off before recording digital modes if you don't want them sent.

## SubFloor Dial
<p align="center"><img src="docs/images/dial.png" alt="The SubFloor Dial tuning SubFloor" width="100%"></p>

An [M5Stack Dial](https://docs.m5stack.com/en/core/M5Dial) becomes a tuning knob for SubFloor, over
Bluetooth LE or USB (USB wins when both are up). The top-bar chip glows "Dial Connected", the readout
underlines the digit the knob tunes, and a HUD shows the knob, step and mode while you turn it.

| On the dial | Does |
| --- | --- |
| Turn | Tune by the step (the amber digit): the tuning line stays put and the spectrum and waterfall slide under it |
| Press | Next coarser step, 1 Hz → 1 MHz, then back to 1 Hz |
| Hold and turn | Pick the step |
| Long-press | Settings: Bluetooth, acceleration, direction, brightness, sounds |
| Tap AM / LSB / USB | Switch mode |
| Tap a digit · swipe | Tune that digit · coarser / finer step |
| Tap ◀ / ▶ on the step chip | Finer / coarser step (narrower / wider in bandwidth mode) |
| Tap the BW line | The knob sets the bandwidth; press to go back to tuning |

**Scrubbing recordings** (firmware 1.1.0 or later): while the Recordings window is in front with a
recording picked, the Dial turns pink and scrubs it. Turn to jump the playhead, tap the screen to play
or pause, and tap ◀ / ▶ on the jump chip (or press, swipe, or hold and turn) to change the jump. The
screen shows the playhead's UTC time and a progress ring. It goes back to tuning when the window
closes or loses focus.

**Firmware:** a new Dial takes the full image from the release:
`esptool.py --chip esp32s3 write_flash 0 SubFloorDial-1.1.0.bin`. To update a Dial that already runs
SubFloor firmware and keep its settings and Bluetooth pairing, write just the app:
`esptool.py --chip esp32s3 write_flash 0x10000 SubFloorDial-1.1.0-app.bin`.
**Pairing:** on the dial, long-press › Bluetooth › Pair new Mac; in SubFloor, click the Dial chip ›
Pair New Dial (or Settings › SubFloor Dial). Over USB, just plug it in. Code: `Sources/SubFloor/Dial/`.

## Modem panel
Pick a mode (CW, PSK31, FT8, WSPR) in the panel under the spectrum. The modem decodes what the receiver
is tuned to: its window is the receiver's passband (on USB, 300 Hz up to the passband's top edge, at
most 3300 Hz above the dial, which is the VFO), so you hear what is decoded, and the receiver's audio
keeps playing. Tune with the VFO as usual and widen or narrow the passband by dragging its edges; the
panel shows the band being decoded. Changing mode starts afresh: nothing of the old mode carries over.

| Action | How |
| --- | --- |
| Analyse a signal | Right-click (or ⌃-click) it inside the passband: the amber cursor snaps to the nearest tracked signal and follows it; the bench shows its waveform, ±100 Hz spectrum and IQ. A plain click anywhere, inside the passband too, tunes the VFO |
| Analyse a decode | Click a row in the decode list (FT8/WSPR messages included): the cursor goes to that signal and the bench shows it; the row turns amber |
| Unlock the cursor | Esc, click the cursor again, or click its (amber) row |
| Next / previous signal | ← / → while a mode is on (instead of stepping the VFO) |
| Signal history | A CW/PSK31 row's chevron shows its full history |
| Pause new rows | Hover the list; "N new ↓" shows them |

The decode list is always shown: the cursor's row first, then FT8/WSPR messages (newest slot first),
then the other CW/PSK31 signals. FT8 and WSPR need a live radio (RSP1B or Demo): they are off for IQ
files. Slot timing is UTC from the system clock, and the panel warns when the clock is more than 1 s
off. After each slot the strip shows its outcome: "WSPR 14:32 · 2 decodes", "· no decodes", or
"· skipped (audio gap)" when some of the slot's audio was lost. FT8 and WSPR search the whole decode
band, so a HamItUp oscillator a few hundred hertz off (2 ppm at 125 MHz is 250 Hz) still decodes; the
decoded audio frequencies then show the error, which Settings' HamItUp LO corrects. If the passband can't be decoded (narrower than 50 Hz above 300 Hz), the panel says so.

The Auto-detect button classifies every signal in the passband and decodes each in its own mode, with the
picked mode as the cursor's fallback. It recognises RTTY (45.45, 50 or 75 Bd; 170, 425 or 850 Hz shift) and
shows it as "RTTY 45 · 170", but only identifies it: there is no RTTY decoder in the catalog, so the row
reads "RTTY (identified, no decoder)". `RTTYModem` and the engine's support for it are kept and covered by
the tests.

## Manual hardware checklist
Run through this with an RSP1B attached before a release:
- [ ] Tune: click, type a frequency, scroll a digit, pick a bookmark
- [ ] Gain: change LNA state and IF gain reduction; level responds
- [ ] Overload banner: strong signal shows the banner, "Reduce gain" clears it
- [ ] Unplug the RSP, see the banner, replug, press Retry
- [ ] Change the sample rate while running
- [ ] Quit, then relaunch: no "device busy" error
- [ ] Switch the audio output device while running; audio continues

## Adding a modem
Modems decode the box's 12 kHz real USB audio on the modem thread (`ModemEngine`).
1. Add a case to `ModeID` (`Sources/Modems/Framework/ModemTypes.swift`) with its label, listen filter
   width and lock range (the compiler points to the other switches over modes).
2. Create `Sources/Modems/<Name>/` with either
   - a `StreamingModem` (continuous modes, one decoder per tracked signal): `id` and
     `makeDecoder(frequencyHz:sampleRate:)` returning a `SignalDecoder` (`process(_:)` returns new
     text; `frequencyHz` follows the signal; `submode`; `constellation()` for the bench; `reset()`), or
   - a `SlotModem` (fixed UTC slots): `id`, `slotSeconds` and
     `decode(samples:sampleRate:slotStart:audioBand:)` returning `[SlotDecode]`, run off the modem
     thread on each complete slot.
3. Add one line: the type to `ModemCatalog.streaming` or `ModemCatalog.slot` in the same file, and
   the mode to `ModemControl.offeredModes` (`Sources/SubFloor/App/ModemControl.swift`) for the panel.
4. Add tests in `Tests/ModemsTests` (see `Tests/ModemsTests/Support/ModemTestSignals.swift`).
