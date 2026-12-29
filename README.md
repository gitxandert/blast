# Descant

A live-coding audio engine and language for the terminal, written in Rust.
You type statements about named things (voices, rhythms, effects, clocks),
and the sound changes while it plays.

```dsc
clock main 120b

# a bass line on a synth voice
voice bass gain=0.5 {
  wave osc shape=saw freq=a1
  filter lo type=lp cutoff=400
  env amp decay=300ms sustain=0
  seq line 1 2 2.5 4 in 4 | melo bass 60 63 67 72
}

# a hi-hat made of noise, 70% likely on each step
voice hat gain=0.2 {
  wave n shape=noise
  env amp decay=40ms sustain=0
  seq pat 1..4 in 4 chance=70 | trig
}

start bass hat
bass.lo cutoff=3000 over 16b        # open the filter over 16 beats
```

This example needs no audio files: paste it at the prompt, then change any
line and enter it again.

## Features

- **Samples and synthesis**: play audio files, oscillators, FM and wavetables, with pitch and speed independent of each other
- **Rhythm**: step sequencers with chance and jitter, and several clocks at different tempos at once
- **Movement**: glides on most settings, LFOs, envelopes, and random values that `reroll` draws again
- **Effects**: filters, drive, crush, delay, reverb (also from a recorded space), sends, loudness EQ and a compressor with a sidechain
- **Groups**: a voice or group can be in several groups, and each plays its own copy, with its own effects and tempo
- **Recording**: record any part of the mix into a buffer and play it back, or render a script to a WAV file faster than real time
- **Visuals**: pictures in the terminal that morph on the beat
- **Other ways in**: a web UI, and a JSON mode for driving Descant from another program

## Install

You need Linux with ALSA and its development files
(`sudo apt install libasound2-dev pkg-config` on Debian and Ubuntu), and
Rust 1.88 or later.

```sh
git clone https://github.com/gitxandert/descant.git
cd descant
cargo build --release
```

The command is `dsc`, in `target/release/`. Put that folder on your `PATH`, or
write `target/release/dsc` where the examples below say `dsc`.

## Usage

```sh
dsc                               # start without samples
dsc ~/samples                     # load a folder of audio files
dsc --script song.dsc             # run a script, then give you the prompt
dsc --export song.dsc mix.wav     # render a script to a file
dsc server                        # serve the web UI on 127.0.0.1:8800
```

At the prompt, `help` lists everything and `help voice` explains one kind.
Tab completes, and Ctrl-C twice quits. `dsc --help` lists every option.

## Documentation

- [Command reference](docs/COMMANDS.md): the whole language, with examples
- [Phrasebook](docs/PHRASEBOOK.md): techniques by name (reese, sidechain pump, build-up), each in a few lines
- [Web UI](descant_server/README.md)
- [Visuals](docs/COMMANDS.md#visuals), and [`dsc vis`](descant_vis/README.md), which shows pictures without a session
- [Driving Descant from a program](docs/AGENT.md): the `--agent` JSON protocol
- [Architecture](docs/ARCHITECTURE.md): a map of the source

## Development

`tools/check.sh` checks the formatting and runs clippy and the tests (it
needs [ripgrep](https://github.com/BurntSushi/ripgrep)).

## License

[MIT](LICENSE). The band-limited oscillators use a port of Signalsmith Audio's
elliptic-blep, also MIT ([notice](descant/src/audio_processing/engine/LICENSE-elliptic-blep)).
The sample pictures are in the public domain ([credits](descant_vis/samples/CREDITS.md)).
The recorded spaces for `reverb` are by others, under CC BY 4.0 ([credits](CREDITS.md)).
