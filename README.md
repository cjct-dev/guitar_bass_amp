# guitar_bass_amp

A low-latency guitar & bass amp that runs in your terminal. Plug a guitar into
a USB interface (developed with the **Rocksmith USB Guitar Adapter**), put on
wired headphones, and play through a chain of 14 effects with an accurate
built-in tuner.

```
 ♪ GUITAR/BASS AMP   Preset: Classic Rock   48.0 kHz · 128 frames (2.7 ms) · latency 6.7 ms · DSP 3% · xruns 0
╭ Signal chain ──────────────────╮╭ Amp [ON] ──────────────────────────────────────────────────────╮
│  IN  Input           +6.0 dB   ││  Model       Clean [Crunch] Lead  Metal  Bass                  │
│  ●  1 Noise Gate       open    ││▶ Gain       ██████████████████████████              6.5        │
│  ○  2 Compressor               ││  Bass       ██████████████████████                  5.5        │
│  ●  5 Drive Pedal              ││  Mid        ██████████████████████████              6.5        │
│▶ ●  6 Amp                      ││  ...                                                           │
```

## Features

- **~6.7 ms round-trip latency** (128-frame buffer at 48 kHz through PipeWire's
  JACK API; `--buffer 64` gives ~4 ms if your interface keeps up). The DSP is entirely zero-latency IIR filtering. Even the 4x
  oversampling around distortion uses low-delay IIR filters instead of
  linear-phase FIR.
- **Real-time safe audio thread**: no allocations, locks or syscalls. The UI
  talks to it via atomics; a test enforces "no allocations" on the audio path.
- **14 effects**, all re-orderable: noise gate, compressor, auto-wah, octaver,
  drive pedal (overdrive / distortion / fuzz), amp (Clean, Crunch, Lead,
  Metal, Bass models with full tone stack + power amp), parametric EQ,
  cabinet (6 speaker models + your own IR), chorus, flanger, phaser, tremolo
  / auto-pan, delay (ping-pong, tape wobble, tap tempo) and reverb.
- **Tuner** for guitar and bass (down to a 5-string low B, 31 Hz), with
  alternate tunings and adjustable A4. Measured error is under 0.1 cent on test signals.
- **Genre presets** (level-matched so switching never blasts your ears):
  Clean Studio, Classic Rock, Punk Rock, Pop Rock, Funk Rhythm, Blues, Hard
  Rock Lead, Metal, Grunge, Surf, Country Twang, 80s Chorus Clean, Ambient
  Swells, Jet Flanger, Brown Phase, plus bass presets: Clean, Rock Grit, Punk
  Pick, Funk Slap, Envelope Funk, Octave Dub. Save your own with `s`.
- Safety limiter on the output, click-free effect switching, and your last
  sound restored on start-up.

## Requirements

- Linux with **PipeWire + `pipewire-jack`** (or a JACK2 server).
  Arch: `sudo pacman -S pipewire-jack`
- Rust 1.85+ (`rustup`), and `pactl` (optional, for default-output detection
  and the muted-input check).
- **Wired** headphones. Bluetooth adds 100–200 ms of latency and is unusable
  for playing.

## Run

```sh
cargo run --release
# or install it:
cargo install --path . && guitar_bass_amp
```

Useful options:

```
guitar_bass_amp --preset "Punk Rock"    # start with a preset
guitar_bass_amp --buffer 64             # lower latency (may crackle on USB 1.1 interfaces)
guitar_bass_amp --buffer 256            # bigger buffer if you still hear crackles
guitar_bass_amp --list-ports            # see inputs/outputs
guitar_bass_amp --input rocksmith --output "Analog Stereo"
guitar_bass_amp --ir ~/irs/v30.wav      # load a cab IR, pick "User IR" in Cabinet
guitar_bass_amp --headless 5            # no UI, muted: print latency/levels/tuner/xruns
guitar_bass_amp --mute                  # start muted
```

## Keys

| Key | Action |
| --- | --- |
| `↑/↓` `j/k` | select effect / parameter |
| `Tab`, `Enter`, `Esc` | switch between chain and parameter panes |
| `←/→` `h/l` | adjust (Shift or `H`/`L` = fine, Ctrl or PgUp/PgDn = coarse) |
| `space` | effect on/off |
| `J` / `K` (or Shift+↑/↓) | move effect later / earlier in the chain |
| `r` / `R` | reset parameter / whole effect |
| `T` | tap tempo for the delay |
| `[` / `]` | previous / next preset |
| `s` / `D` | save as user preset / delete user preset |
| `+` / `-` | master volume |
| `m` / `b` | mute / bypass everything |
| `t` | tuner (`←/→` tuning, `↑/↓` A4 reference) |
| `U` | unmute the input in the system mixer |
| `?` | help |
| `q` | quit (settings saved) |

## Getting a good sound

1. **Input level**: play hard and watch the `IN` meter. It should peak around
   -12 to -6 dB. If **CLIP** lights up, lower the guitar's volume knob or the
   Input gain (top row of the chain). The Rocksmith adapter clips easily with
   hot humbuckers.
2. **Always keep a Cabinet after a distorted amp**: that's what turns raw
   distortion into a guitar-amp sound.
3. Start from a preset close to what you want and tweak from there.

## Latency tuning & troubleshooting

- **Hear nothing / IN meter flat**: the input may be muted in the system
  mixer (PipeWire remembers mute per device). The app detects this and shows
  `INPUT MUTED`; press `U`, or run
  `pactl set-source-mute alsa_input.usb-Hercules_Rocksmith_USB_Guitar_Adapter-00.mono-fallback 0`.
- **Crackles / rising xrun count**: an xrun is a missed audio deadline and
  sounds like a click. The default 128-frame buffer is glitch-free with the
  Rocksmith adapter. At 64 frames it misses a deadline every ~8 s, because
  it is a USB 1.1 device delivering audio in 1 ms (48-sample) packets that
  don't line up with 64-frame cycles. If you still get clicks, try
  `--buffer 256`, and make sure `rtkit` is running so the audio thread gets
  real-time priority (`systemctl status rtkit-daemon`). `pw-top` shows
  per-device error (ERR) counts.
- **Latency higher than expected**: the header shows the real round-trip
  latency reported by the audio server. Another app may be forcing a large
  quantum; check with `pw-top`.
- The app asks PipeWire for the buffer via `PIPEWIRE_LATENCY`; you can also
  set it yourself, e.g. `PIPEWIRE_LATENCY=128/48000 guitar_bass_amp`.

Settings live in `~/.config/guitar_bass_amp/` (`session.json` = last sound,
`presets.json` = your presets; both are plain JSON).

## Development

```sh
cargo test                  # DSP, tuner accuracy, real-time safety, UI tests
cargo test --release --test engine benchmark -- --nocapture   # CPU usage
```

Layout:

- `src/engine.rs`: the real-time chain (crossfaded toggles, limiter)
- `src/effects/`: one file per effect, each with a static parameter table
- `src/dsp/`: biquads, delay lines, low-latency oversampler
- `src/tuner/`: McLeod pitch method on a separate thread
- `src/audio.rs`: JACK/PipeWire client and auto-connection
- `src/ui/`: ratatui TUI
- `src/presets.rs`: factory presets, user presets, session persistence

## License

MIT; see [LICENSE](LICENSE).
