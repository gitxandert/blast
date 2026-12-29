# Descant command reference

Everything you can type at the Descant prompt (or put in a script), with
examples. Every example was checked against the current build.

Examples that name your own files (`~/samples/bass.wav`, `loop.raw`) need
those files to exist; the examples use the voices `kick`, `hat`, `snare`,
`rim`, `bass` and so on as if you had created them.

You can get much of this from inside Descant too:

- `help` lists every kind, action and script word.
- `help voice` (or any kind or action) prints its full schema: every setting, its range, default and short form.
- `dsc --card` prints a one-page summary and exits.

## Contents

1. [Starting Descant](#1-starting-descant)
2. [The prompt: keys, history, completion](#2-the-prompt-keys-history-completion)
3. [How statements work](#3-how-statements-work)
4. [Values: numbers, decibels, pitches, durations](#4-values-numbers-decibels-pitches-durations)
5. [Clocks and tempo](#5-clocks-and-tempo)
6. [Tracks](#6-tracks)
7. [Voices](#7-voices)
8. [Groups](#8-groups)
9. [Seqs: rhythm](#9-seqs-rhythm)
10. [Pipes: `trig` and `melo`](#10-pipes-trig-and-melo)
11. [Packets](#11-packets)
12. [Glides: `over`](#12-glides-over)
13. [Actions: start, stop, cut, mute, pause, resume, remove, ungroup, rescan](#13-actions)
14. [Scheduling: `at`, `after`, `by`, `and`, `then`, `thenif`, `wait`](#14-scheduling-at-after-by-and-then-thenif-wait)
15. [LFOs](#15-lfos)
16. [Envelopes](#16-envelopes)
17. [Effects: filter, drive, crush, loud, comp, delay, reverb, send](#17-effects-filter-drive-crush-loud-comp-delay-reverb-send)
18. [Waves: oscillators](#18-waves-oscillators)
19. [Buffers: recording and resampling](#19-buffers-recording-and-resampling)
20. [Variables: `let`](#20-variables-let)
21. [Scripts: `source`, `check`, `--script`](#21-scripts-source-check---script)
22. [Queries: `state`, `help`, `clear`, `quit`](#22-queries-state-help-clear-quit)
23. [History](#23-history)
24. [Errors and warnings](#24-errors-and-warnings)
25. [Quick reference](#25-quick-reference)

Tunings have their own section, [Tunings](#tunings), after buffers, and so do
pictures, [Visuals](#visuals), after that.

---

## 1. Starting Descant

```
dsc [OPTIONS] [ASSETS_DIR]
dsc server [COMMAND] [OPTIONS]      # the web UI
dsc vis [OPTIONS] PICTURE|DIR...    # pictures without a session
```

| Option | What it does |
|---|---|
| `ASSETS_DIR` | Folder of audio files to load as tracks (default: the crate's `assets/`). Subfolders become track paths: `drums/kick.wav` is the track `"drums/kick"`. If it is missing or has no audio, Descant starts without tracks, at 48 kHz stereo. |
| `--audio <DIR>` | The same folder, by name. |
| `--images <DIR>` | Folder of images for `vis` (see [Visuals](#visuals)). |
| `--device <NAME>` | Output device: an id or a name from `--list-devices`. |
| `--list-devices` | Print the output devices and exit. |
| `--script <NAME>` | Run a script before the prompt appears. It looks in the working directory first, then in the sources folder. The whole script is checked first; if anything is wrong, none of it runs. |
| `--sources <DIR>` | Folder that `source NAME` reads from and `state to NAME` writes to (default: the crate's `sources/`). |
| `--card` | Print the one-page language card and exit. |
| `--agent` | No terminal UI. Reads JSON requests on stdin, one per line, and answers on stdout. See [Driving Descant from a program](AGENT.md). |
| `--export <NAME> [OUT.wav]` | Render a script to a WAV file without a device or a prompt (see below). |
| `--length 64b\|90s\|N`, `--bits 16\|24\|32`, `--rate HZ` | Export only: fixed length (bare number = beats of `main`), sample format, sample rate. |
| `--seed N` | Seed for `chance`, `jitter`, random choices and dither (export default 0; a live session accepts it but ignores it for now). |
| `-h`, `--help` | Print usage. |

```sh
dsc                                   # default assets, default device
dsc ~/samples                         # your own sample folder
dsc --list-devices
dsc --device alsa:pipewire ~/samples
dsc --script groove ~/samples         # runs sources/groove.dsc first
dsc --sources ~/sets --script live    # runs ~/sets/live.dsc first
```

`--list-devices` ends a direct device's summary with `, direct`. Use the
sound server (`alsa:default`, `alsa:pipewire`, `alsa:pulse`, `alsa:jack`)
and pick a USB interface as its sink: a direct ALSA device takes the card
exclusively, and on snd-usb-audio a direct 128- or 256-frame two-period
ring can run about 25% slow with no xrun (workaround: `options snd_usb_audio lowlatency=0`,
which is machine-wide and needs root; dsc-server also has
`period_frames = 512`).

At startup Descant prints the tracks it loaded and the output device line
(rate, channels, buffer size). Supported files: WAV, AIFF/AIFC, FLAC, MP3
(and MP1/MP2), AAC (MP4/ADTS), ALAC, ADPCM, Sun `.au`/`.snd`, and raw PCM.
Every file is resampled and remixed to the output format when it loads.

### Rendering a script to a file: `--export`

```sh
dsc [ASSETS_DIR] --export finished.dsc [out.wav] [--length 64b|90s|N] [--bits 16|24|32] [--rate HZ] [--seed N]
```

`dsc --export finished.dsc` plays the script without a device or a
prompt, as fast as it can compute, and writes `finished.wav` in the working
directory (an existing file is overwritten). The script is found like
`--script`. Name an output with a second argument ending in `.wav`.

The render lasts until the script ends: its last `wait`, or a written `end`
(including `end after 8b`), plus any glide still running then, so
`kick gain=0 over 4b then end` is exactly 4 beats long. The implicit end
stops nothing, so whatever is still sounding is cut at that frame.
If any voice or group then holds a [`delay`](#delay-echoes) or a
[`reverb`](#reverb-a-big-space), everything stops playing at that frame and the
render goes on until they are quiet, 30 s at most (`quit` still ends it at once).
`--length` overrides all of this (cut exactly there).

| Flag | Meaning |
|---|---|
| `--length 64b` | Exactly 64 beats of `main` (at its tempo when the render starts). A bare number is beats. |
| `--length 90s` | Exactly 90 seconds. |
| `--bits 16` / `24` | Integers with TPDF dither. Default: 32-bit float, kept as rendered (not clamped). |
| `--rate HZ` | Sample rate (default: the assets' preferred rate). Channels: the assets' preferred count. |
| `--seed N` | Default 0. The same script, assets and seed always give the same bytes. |

The last line says how loud the result is:

```
export: peak -1.5 dBFS, loudness -16.3 LUFS
```

Music on streaming services sits around -14 LUFS. A peak over 0 dBFS clips
when it is played, and a warning says by how much to turn things down.

A script that ends at frame 0 is refused (E207), and so is one where a
`reroll ... every` goes on for ever, without `--length`. Buffers with `to=` are
written as in a live session; a take still running at the end is stopped
and written. Progress goes to stderr once a second; the exit code is 0 on
success and 1 on error. `--export` can't be combined with `--agent`,
`--device`, `--list-devices` or `--card`. A script that never ends (a wait
on a stopped clock) renders until you stop it (Ctrl-C).

---

## 2. The prompt: keys, history, completion

| Key | Action |
|---|---|
| Enter | Run the line. |
| Up / Down | Step back and forward through history. A multi-line entry comes back on one line. |
| Ctrl-V | Show the visuals, or go back to the REPL (see [Visuals](#visuals)). |
| Ctrl-R | Search history backwards. Type to narrow it; press Ctrl-R again for an older match. Enter runs the match; any editing key keeps it on the line; Esc, Ctrl-G or Ctrl-C cancels. |
| Tab | Complete a kind, name, setting or value. If several match, the first Tab lists them and each further Tab cycles through them. |
| Left / Right | Move one character. |
| Ctrl-Left / Ctrl-Right, Alt-B / Alt-F | Move one word. |
| Home / Ctrl-A, End / Ctrl-E | Start or end of the line. |
| Backspace / Delete | Delete a character. |
| Ctrl-W | Delete the word before the cursor. |
| Ctrl-K / Ctrl-U | Delete to the end / to the start of the line. |
| Ctrl-C | Clear the line, or abandon an unfinished block. On an empty prompt, press it twice to quit. |
| Esc / Ctrl-G | Cancel a Ctrl-R search. |

**Multi-line input.** A line continues on the next one (the prompt changes)
while a `{` is open, when the line ends with `|`, `,`, `and`, `then` or `thenif`, or when it
ends with `\`. The whole block runs when it closes, and it becomes a single
history entry.

```dsc
kick {
  seq pat 1 2 3 4 in 4
  filter lo cutoff=800
}
```

---

## 3. How statements work

A statement is about a **named thing**. If the name is new, the statement
creates it; if it exists, the statement updates it.

```
[kind] name [from "track"] [on clock] [in N] [setting=value ...] [{ ... }] [| receiver, ...] [at N | after N [by clock]]
```

```dsc
voice kick from "kick" gain=0.8     # create (kind word + new name)
kick gain=0.5                       # update (no kind word needed)
voice kick gain=0.5                 # also an update
```

The rules:

- **A typo never creates anything.** A statement without a kind word is
  always an update, so an unknown name is an error, with a suggestion
  (`unknown name 'kcik' (did you mean 'kick'?)`).
- **Quoted strings are things from outside**, such as tracks and files:
  `"kick"`. Bare words are your own objects: `kick`. So the track `"kick"`
  and the voice `kick` never clash.
- **Names** start with a lowercase letter, then lowercase letters, digits
  and `_`. They can't be reserved words, and they can't look like a clock
  rate (`b93`).
- **One namespace.** Clocks, voices, groups, buffers, vis objects and top-level
  seqs/packets all share one namespace. Anything an object owns (seqs,
  LFOs, envelopes, effects) is scoped to that owner, so `kick.pat` and
  `snare.pat` can both exist.
- **Blocks `{ }` mean "belongs to".** `kick { seq pat 1 2 3 4 }` makes
  `kick.pat`. `group drums { kick; hat }` puts `kick` and `hat` in `drums`.
  Blocks only add things; use `ungroup` or `remove` to take them out.
- **Only what you write changes.** Settings you leave out keep their
  values. A list you write again (steps, receivers, notes) replaces the old
  one.
- **All or nothing.** A statement, its block included, applies completely
  or not at all. Statements joined with `and` apply in the same audio
  instant, or none of them do.
- A **newline** or `;` ends a statement. `#` starts a comment that runs to
  the end of the line.
- **Short forms.** Every setting has a one-letter form: `kick r=1.5` is
  `kick rate=1.5`. `help <kind>` shows them in brackets.

```dsc
voice snare from "snare"; snare { seq back 2 4 }   # two statements, one line
kick g=0.5 p=-0.3 r=0.9                             # gain, pan, rate
```

---

## 4. Values: numbers, decibels, pitches, durations

| Form | Example | Meaning |
|---|---|---|
| Number | `0.5`, `-1`, `12` | Write `0.5`, not `.5`. |
| Decibels | `-6db`, `6db` | Accepted by every `gain` and by filter `base`. Stored as a linear value. |
| Pitch | `1`, `0.5`, `1.5x`, `7st`, `50c` | A ratio (a bare number or `x`; 1 is normal, 0.5 an octave down, 2 an octave up), semitones (`st`) or cents (`c`) (`pitch` only). |
| Clock rate | `120b`, `500ms`, `24000f` | `120b` is 120 beats a minute; `500ms` and `24000f` set the time between beats. |
| Duration, bare | `0.5`, `2` | A fraction or multiple of the object's **period** (`in N`, 4 beats by default). |
| Duration, beats | `2b` | Beats of the object's clock. |
| Duration, time | `1.5s`, `5m`, `250ms`, `10us`, `200ns` | Clock time. `m` is minutes. |
| Duration, frames | `480f` | Frames at the output sample rate. |
| Frequency | `5hz` | LFO `freq` only. |
| Word | `pingpong`, `yes`, `no` | Enumerated values. |
| String | `"kick"`, `"take.wav"` | Tracks, files and paths. `\"` and `\\` escape. |
| Variable / expression | `$bpm`, `($bpm * 2)` | See [Variables](#20-variables-let). |

**Periods.** Every voice, group and seq has a period: a number of beats
of its clock, set with `in N` (default 4). Bare durations count periods,
so with `in 4`, `over 1` means 4 beats and `decay=0.25` means one beat.

```dsc
kick in 8          # kick's period is now 8 beats
kick gain=0 over 1 # fades over 8 beats
```

### Random values

| You write | You get |
|---|---|
| `roll(200, 400)` | a number from 200 to 400, drawn once when the line is read; it stays |
| `roll(8, 32, 8)` | 8, 16, 24 or 32, once: the third number is a step from the lower end |
| `pick(saw, tri)` | one from the list, once |
| `(roll(200, 400) every note)` | a new number on every note |
| `(pick(-0.5, 0.5) every note)` | one from the list on every note |
| `(roll(200, 400) every 4b over 1b)` | a new number every 4 beats, sliding there over a beat |

The ends of a `roll` may come either way round, every value is equally likely,
and the upper end is drawn only if it falls on the step (above 0). `pick` takes
2 to 16 values; write one twice to make it likelier. A `roll` that draws once is
rounded to 4 digits (2.694), more if its range is narrow; a step is exact. Without a step, `db` is even
in loudness as a plain number and a `pitch` is even in semitones. (`rand(...)`
is the old word; it is now E201.)

**`roll` and `pick` alone draw once.** They go wherever a value goes:

```dsc
voice lead from "pad" gain=roll(0.1, 0.3) pan=pick(-0.5, 0.5)
lead { filter lo type=pick(lp, hp) cutoff=roll(400, 2000) }
w { wave s shape=pick(saw, tri) }
clock c roll(80b, 130b)
seq h 1..8%roll(20, 60) in roll(8, 32, 8)      # one chance for all eight steps
lead.s | melo lead 0 roll(1, 7, 1) pick(7, 12)
lead gain=roll(0.1, 0.4) over roll(1b, 4b)     # glides to the drawn value
let x = roll(1, 4)                             # then $x, or ($x * 500)
```

- **Typing the line again draws again**, and only the settings in that line
  change. A line that waits (`at`, `after`, `then`) draws when it is read.
- `a b gain=roll(0.1, 0.3)` draws once for `a` and once for `b`. To give them the
  same value, draw it into a variable first.
- **Errors never depend on luck.** Both ends of a `roll` and every value of a
  `pick` are tried first: `gain=roll(0.1, 50)` is always E403, and `seq s 1
  roll(1, 4, 1)` always E402, because step 1 could come twice.
- Where a whole number is needed (`in`, `choir`, steps), give a whole step:
  `in roll(8, 32, 8)`.
- The values of one `roll` are of one kind: beats with `ms` is E402 (`pick` may
  mix them).
- A `roll` can't be part of a sum or inside another one (E208): `let x = roll(1,
  4)`, then `($x * 2)`.

**`state` shows the value and how it was made**, as `VALUE = RECIPE`:

```dsc
let x = 2.7 = roll(1, 4)
voice lead from "pad" gain=0.24 = roll(0.1, 0.3)
lead { filter lo cutoff=1350 = ($x * 500) }
```

This is also how a value made from a rolled variable is printed. Read back, such
a line draws nothing: the value is the one before the second `=`. Setting the
value plainly (`lead gain=0.5`) ends its recipe. A recipe you write yourself
isn't checked against the value.

`reroll` draws such values again: see [below](#reroll-roll-everything-again).

**With `every`, in parentheses, the value is drawn again and again.** Three kinds
of setting take that:

- **Env settings**: `attack`, `decay`, `sustain`, `hold` (a duration, not
  `retrigger`), `release` and `depth`. `every note` is every trigger of the env.
- **Parameters** that glide: a voice's `gain pan rate pitch stretch start end
  loopstart loopend`, a group's `gain`, and every effect and wave parameter
  that has `glides` in `help` (not a wave's `ratio`). The value is the
  parameter's **base**: lfos, envs and mods still act on top of it.
- **LFO settings**: `depth`, `freq` and `offset`. `every note` is the start of
  every cycle (section 15).

Env and lfo settings take only `every note`, not a time. Anywhere else `every` is
E208: leave it out and the value is drawn once. The values are what the setting
takes: durations on an env stage (a bare number is a period), plain numbers on
`sustain` and `depth` (`7st` and `50c` on a pitch depth), `db` on a gain and `st`
or `c` on `pitch`. A bare number and a value with a unit can't be mixed.

```dsc
lead { env amp attack=5ms decay=(roll(50ms, 300ms) every note) sustain=(pick(0.3, 0.6) every note) release=200ms }
lead.amp hold=(roll(0.25b, 2b, 0.25b) every note) seed=3   # steps of 0.25b; repeatable
```

**A random parameter** with `every note` draws on each note of its owner (a
voice's start, seq step, `trig` or `melo` note; for a group, a note of any
member); with a time it draws on a clock. `every`, `by` and `over` come in that
order:

```dsc
lead.lo cutoff=(roll(500, 4000, 100) every note)      # each note of lead
lead.lo cutoff=(roll(500, 4000) every note over 1b)   # each note, sliding there
lead.lo cutoff=(roll(500, 4000) every 4b)             # every 4 beats of lead's clock
lead.lo cutoff=(roll(500, 4000) every 4b over 1b)     # and slides there over a beat
lead pan=(pick(-0.5, 0, 0.5) every 1b by main)        # counted on main's clock
```

- `every DUR`: a roll on each multiple of `DUR` on the owner's clock (a bare
  number is periods of the owner; `b` beats; time works too). A paused or
  stopped clock doesn't roll, and a resumed owner rolls once at its next
  multiple, not once for each one it missed.
- `by CLOCK`: count `every` on another clock: one made with `clock NAME`, or
  `main`. A voice, group, seq or anything else is E402 (leave `by` off to count
  on the owner's clock). It needs an `every` with a time.
- A `step` is written in the parameter's own units: on `gain` a stepped `roll`
  is in plain numbers (`roll(0.25, 1, 0.25)`, not db), on `pitch` in `st` or
  `c` (`roll(-12st, 12st, 1st)`; a ratio step is E402).
- `over DUR [CURVE]` inside the parentheses: glide from the current value to
  each new one in a straight line, or along a curve (section 12). Without it
  the value jumps. `over` after the value instead glides the range (below).
- The first value is drawn when the line runs, so the parameter changes at
  once, even if its owner is stopped. Later draws aren't shown by `state`,
  which prints the setting as written.
- A plain value on the parameter (`lead.lo cutoff=800`, a `roll` without
  `every`, or a plain `over` glide) ends the random one; so does removing its owner, or the effect or
  wave it sets. Ending or replacing one can't wait: `kick pan=0 after 2 by c`
  is E410 ("kick pan has a random value: end it or replace it with a line
  that doesn't wait"), and one a waiting line hasn't made yet is E411. A
  clock it counts on `by` can't be removed while it does (E407, naming the
  random value). Restating it with
  new text replaces it (or retargets it, with `over`). It has no name, so
  it isn't listed and can't be paused or removed by name: pause or stop its
  owner and it stops with it.

### `reroll`: roll everything again

`reroll` draws again what a `roll` or `pick` made, without typing the lines again:

```dsc
reroll                          # everything that was rolled
reroll x                        # the variable x, and everything made from $x
reroll lead drums key c         # voices, groups with their members, tunings, clocks
reroll lead.lo lead.amp         # one effect, env, lfo, wave or seq
reroll lead over 30s smooth     # glides to the new values
reroll every 5m over 1m         # now, and again every 5 minutes
reroll x every 8b by c          # counted on clock c (else on main)
reroll stop                     # ends all that repeat; `reroll stop x` ends that one
let x = (roll(1, 4) every 8b over 2b)   # a variable that rolls itself
```

- Nothing restarts: a playing voice plays on, and a seq keeps its place. All of it
  changes in the same instant. What you set plainly, or never rolled, stays.
- **Variables:** `reroll lead` with `cutoff=($x * 500)` draws `x` as well, and then
  everything made from `$x` follows, wherever it is. Each variable is drawn once.
- A name is the object of that name if there is one, else the variable (`$x` is always
  the variable). E402 if nothing of it was rolled.
- A value with `every 4b` is drawn now, too. One with `every note` is left alone,
  as it draws by itself; only its ends change, if they use a drawn variable.
- **`over D`** glides what can glide. Words, steps, notes, cycle lengths and `on` change
  in one go when the glide ends. Something you set plainly during the glide stays as you set it.
- A new value that would be an error (`($x * 500)` out of range) is left out: the
  setting keeps its value, and W114 says why.
- `every` and `over` count beats of `main`, or of the clock after `by`; a bare number is
  beats. They come in either order, and `at` and `after` come after them.

**Repeating.** `every` takes at least 1 s. Each round is drawn half a second before it
sounds, from the lines as they are then. The same names again replace the old one, and 16
can run side by side. `every` and `over` can use a rolled variable: with `let t = roll(4b, 16b,
4b)`, `reroll every $t` draws a new wait each time.

A repeating `reroll` ends with `reroll stop`, or by itself (it says so) when nothing it
draws is left. One that a script started also ends with the script's written `end`, `end
NAME` or `source NAME stop`. `state` lists them in a comment on its last line. An
`--export` that nothing ends needs `--length` (E207).

A **variable that rolls itself** takes `every D [by CLOCK]` and `over D` in the
parentheses. `let` again ends it, and so does `reroll stop x`.

### Range glides

`over D [CURVE]` after a `(roll(...) every ...)` glides the **range**: the setting stays
random during the glide and after it, and every draw (a note, an env trigger, an
lfo cycle, an `every` roll) takes the ends where they are at that moment. It
works on parameters, env settings and lfo settings, not after
`(pick(...) every ...)` (E402). After a `roll` or `pick` without `every`, `over`
glides to the one value that was drawn.

```dsc
lead.lo cutoff=(roll(800, 3000) every note) over 300s log     # the range glides
lead gain=(roll(0.2, 0.4) every note) over 120s               # draws on each note
lead.amp decay=(roll(100ms, 400ms) every note) over 64b       # env: read at each trigger
lead.vib depth=(roll(0.1, 0.3) every note) over 60s smooth    # lfo: read at each cycle
lead pan=(roll(-1, 1) every 4b over 1b) over 60s # rolls slide over a beat
```

- **Where it starts.** From a `roll`, its ends and step as they are now (in the
  middle of a glide too). From a `pick`, its lowest and highest values. From a
  fixed value `v`, the range (v, v), so the spread opens out; a glide on that
  value stops where it is. An env `hold=retrigger` has no length to start
  from (E402: set a hold length first).
- **The line itself draws nothing** while the owner plays: the value stays
  until the next draw, so nothing jumps mid-note. An owner that isn't playing
  gets the new range at once, and a parameter draws its first value, so the
  first note after `start` is in the new range. A new env or lfo, or one that
  is stopped or paused, takes the range at once.
- **Steps.** No step means the finest there is. The same step in both ranges
  stays, and draws stay on its grid throughout. A change of step (1 to 0.5, 1
  to none, none to 1) glides like the ends, so meanwhile draws fall off the
  beat or the semitone (halfway from 1b to 0.5b it is 0.75b). The grid is the
  new range's: `lo + k*step` for any whole `k`. If no grid value lies inside
  the current ends, the draw is the one nearest their middle. Env times are
  whole frames.
- `every`, `by` and the `over` inside the parentheses change at once; only the
  range glides.
- Restating the same text changes nothing. A range without `over`, or a plain
  value, ends a range glide as it did before (a plain value with `over` glides
  from the current value). `state` prints the new range.
- A line that waits (`at`, `after`, `then`) can't retarget a random parameter
  (E410), so range glides of parameters don't chain with `then`. `then` waits
  for a range glide, and `thenif` counts it as cut short only when that setting
  is set again, never because a value was drawn.
- `freq` can't glide between a rate and a cycle length (E402). A range of
  times glides in Hz, the unit it is drawn in. A new owner period lands the
  range glide of a `freq` written in periods.

---

## 5. Clocks and tempo

Clocks are objects. The session starts with one clock, **`main`, at 120
bpm**. Anything with no `on` follows its parent's clock: a voice in a
group follows the group, a seq follows its owner, and anything at the
session level follows `main`.

### Setting the tempo

```dsc
clock main 124b       # main at 124 bpm
clock main 500ms      # one beat every 500 ms (= 120 bpm)
clock main 24000f     # one beat every 24000 frames (= 0.5 s at 48 kHz)
```

The new tempo applies without a jump: everything on the clock keeps its
place in the bar.

### Changing tempo gradually (accelerando / ritardando)

```dsc
clock main 140b over 8      # glide to 140 bpm over 8 periods (32 beats)
clock main 140b over 16b    # ... over 16 beats
clock main 90b over 10s     # ... over 10 seconds
```

A bare `over` number counts periods of 4 beats. A `b` clock glides
in bpm, in a straight line or along a curve (`clock main 140b over 16b smooth`;
see section 12). You can't glide a clock that is stopped, which includes a
named clock you just created and haven't started (E409: "start it first,
or change the rate without over").

### Changing tempo on a beat

```dsc
clock main 120b at 4             # on the next multiple of 4 beats (next bar in 4/4)
clock main 100b after 2          # 2 beats from now
clock main 128b at 16 by slow    # count the wait on another (running) clock
```

See [Scheduling](#14-scheduling-at-after-by-and-).

### More clocks: polytempo

 A **new named clock starts stopped**: `start slow` sets it running. `main`
runs from startup. A private clock (`on 93b`) starts by itself when its
owner is playing.

```dsc
clock slow 80b                # a named clock anyone can share
start slow                    # new named clocks are stopped until started
voice snare from "snare" on slow
hat on 93b                    # hat gets a private 93 bpm clock
hat on kick                   # hat follows whatever clock kick hears
hat on main                   # back onto main
hat on kick                   # whatever clock kick hears
```

When an object moves to another clock, everything that follows
it moves too (its seqs, LFOs and so on).

### Its own clock or its group's: `follow=`

`on` gives a voice or a group its own clock: a private one (`on 80b`), which goes when
its owner goes, or one that is there (`on slow`). `follow=` picks the clock it plays at,
and never changes its own:

| | plays at |
|---|---|
| `follow=own` (the default) | its own clock, else its group's, else `main` |
| `follow=group` | its group's, else its own, else `main` |
| `follow=NAME` | whatever that voice, group or clock plays at |

```dsc
group drums on 124b { kick; hat }   # neither has an `on`: both at 124
hat on 80b                          # 80
hat follow=group                    # 124
hat on 90b                          # still 124; 90 is kept (W115 says so)
hat follow=own                      # 90
```

"Its group's" is the tempo that the group around it plays at. If that group has none, the
next one out counts. Taken out of a group, a voice without a clock of its own goes to the
next group's tempo or to `main`. Something can't follow itself, also not by way of others
(E402), and what is followed can't be removed (E407). Seqs and lfos have no `follow=`: without
`on` they go with their voice.

### Starting, stopping and removing clocks

```dsc
stop main       # stop and rewind everything on main
start main      # play everything on main from the top
pause main      # hold everything on main in place
resume main     # continue
remove slow     # delete a clock (only once nothing uses it; main can't be removed)
```

---

## 6. Tracks

A **track** is decoded audio. Every file in the audio folder becomes a
track at startup, named by its path without the extension
(`assets/drums/kick.wav` becomes `"drums/kick"`). Track names are always
quoted.

```dsc
track "snare2" from "snare.wav"           # import (a relative path starts in the audio folder)
track "bass" from "~/samples/bass.wav"    # absolute or ~ paths work too
track "snare2" from "kick.wav"            # re-import: every voice playing "snare2" swaps samples
track "raw" from "loop.raw" format=s16le rate=44100 channels=2   # headerless PCM
rescan                                    # import files that are new in the audio folder
audio from "~/samples"                    # another audio folder: imports its files
remove "snare2"                           # delete a track (only while no voice uses it)
```

`audio from "DIR"` keeps the tracks there are, also one whose name a file in the
new folder has. From then on `rescan` and relative paths go by the new folder.
A relative `DIR` starts in the working directory. It can't wait (E410).

| Setting | Short | Values | Notes |
|---|---|---|---|
| `format` | `f` | `s8 u8 s16le s16be s24le s24be s32le s32be f32le f32be f64le f64be` | Raw PCM only. |
| `rate` | `r` | 1..768000 | Raw PCM only. |
| `channels` | `c` | 1..64 | Raw PCM only. |

A raw file can also carry its format in its name, e.g.
`kick.s16le.48000.2.raw`.

---

## 7. Voices

A **voice** plays a track (or a [buffer](#19-buffers-recording-and-resampling)), [waves](#18-waves-oscillators), or both. Its `from` is optional when its block holds a wave.

```dsc
voice kick from "kick"                    # create
voice hat from "shaker" gain=0.4 pan=0.3  # create with settings
voice pad from "pad" on slow in 8         # on a clock, with an 8-beat period
kick from "snare"                         # swap the track under an existing voice
start kick                                # play it once from its start point
```

### Voice settings

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `gain` | `g` | 0..8, or dB | 1 | yes | Level. `gain=-6db` works. |
| `pan` | `p` | -1..1 | 0 | yes | -1 left, 1 right. |
| `rate` | `r` | -16..16 | 1 | yes | Playback speed (pitch and speed together). Negative plays backwards. |
| `pitch` | `t` | ratio 0.0625..16 (-48..48 semitones) | 1 | yes | Pitch only. A bare number is a ratio: `1` is normal, `0.5` an octave down, `2` an octave up. Also `1.5x` (the same, explicit), `7st` (semitones) and `50c` (cents). The ratio must be above 0. Any value other than normal uses the granular engine, so the speed is unchanged. |
| `stretch` | `x` | 0.0625..16 | 1 | yes | Speed only, pitch unchanged (2 = twice as fast). |
| `resample` | `z` | `iir` `cubic` | iir | no | How a plain playback head reads the source; see below. |
| `start` | `s` | 0..1 | 0 | yes | Start point, as a fraction of the track. |
| `end` | `e` | 0..1 | 1 | yes | End point. |
| `loop` | `l` | `off` `forward` `pingpong` | off | no | Loop mode. |
| `loopstart` | `a` | 0..1 | 0 | yes | Loop start. |
| `loopend` | `b` | 0..1 | 1 | yes | Loop end. |
| `slices` | `n` | 0..1024 | 0 | no | Cut the track into N equal slices (0 = off). |
| `slice` | `c` | 1..1024 | 1 | no | Which slice plays, counting from 1. |
| `choir` | `h` | 1..8 | 1 | no | Number of instances of the voice. |
| `choirmode` | `m` | `seq` `sim` (or `sequential`, `simultaneous`) | seq | no | `seq`: each step uses the next instance (a round). `sim`: each step starts all of them. |
| `intonation` | `i` | 0..1 | 1 | no | 1 keeps the instances identical; lower values detune, spread, soften and delay each one. |
| `tuning` | `y` | a tuning's name, or `none` | none | no | The [tuning](#tunings) `melo` plays degrees of. `none` takes it away. A voice without one uses its group's. |
| `follow` | `f` | `own`, `group`, or the name of a voice, a group or a clock | own | no | Whose clock it plays at: see [follow](#its-own-clock-or-its-groups-follow). |

```dsc
kick rate=-1                       # backwards
kick pitch=1.5                     # up by a 3:2 ratio (a fifth), same speed
kick pitch=7st                     # up seven semitones (a fifth)
kick pitch=0.5                     # an octave down
kick pitch=50c                     # up a quarter tone
kick stretch=2                     # twice as fast, same pitch
kick start=0.1 end=0.9 loop=pingpong loopstart=0.2 loopend=0.6
kick loop=off slices=4 slice=2     # play only the second quarter
kick choir=4 choirmode=sim intonation=0.8   # four detuned copies at once
kick g=-6db p=-0.5                 # short forms
```

`resample` sets how a plain playback head reads the source. `iir` (the
default) is band-limited at any rate: fast playback (`rate=2`, a `rate` glide,
choir detune above 1) doesn't fold high frequencies back as aliasing, and 1×
playback stays flat to about 15 kHz (within 0.25 dB). It is aligned with
`cubic`, grains and spectral voices below about 10 kHz: the filter's 55 us
delay is cancelled by reading the source ahead, so layered voices don't comb.
Above about 10 kHz the filter's own phase remains. Only a note that starts
from silence is onset-aligned with `cubic`; a retrigger of a sounding note
carries the output across instead (its onset sits about 2.8 frames later,
inaudibly). After a large instant drop of speed the output runs a little
ahead until the lead is used up. `cubic` is the older 4-point Hermite read:
cheaper, but content above the new Nyquist aliases. A note that is sounding
keeps its method until the next note or stop. `resample` applies to the plain
head of a track or buffer voice; `pitch`/`stretch` (grains, spectral) read
the source themselves. `state` prints `resample=cubic` when it isn't the
default.

```dsc
voice shaker from "shaker" loop=forward rate=3 resample=cubic
shaker resample=iir                # band-limited from the next note
```

To fade, glide the gain (see [Glides](#12-glides-over)):
`kick gain=0 over 2`.

A parameter that glides can be random (see
[Random values](#random-values)): `kick pan=(pick(-0.5, 0.5) every note)` re-rolls on each
note, `kick gain=(roll(0.5, 1) every 1b over 0.25b)` on the beat.

---

## 8. Groups

A **group** holds voices that start, stop and share a clock together. A
group can own seqs, LFOs, envelopes and effects, and has its own `gain`. One without members can
hold effects that voices [send](#send-share-a-space) to.

```dsc
group drums { kick; hat }               # put existing voices in a group
group drums {                           # or declare voices inside it
  voice snare from "snare"
  voice rim from "rim1" gain=0.5
}
group drums { kick; hat; seq extra 1 3 } # a group seq retriggers every member
start drums                             # start all members
drums gain=0.5 over 2                   # fade the whole group
drums gain=-12db
drums gain=(roll(0.5, 1) every 1b)      # a random gain, rolled on the beat
drums on slow                           # move the group (and members following it) to clock slow
drums in 8                              # set the group's period
```

| Setting | Short | Values | Default | Glides |
|---|---|---|---|---|
| `gain` | `g` | 0..8, or dB | 1 | yes |
| `tuning` | `y` | a tuning's name, or `none` | none | no |
| `follow` | `f` | `own`, `group`, or the name of a voice, a group or a clock | own | no |

A group's `tuning` reaches the members that have no `tuning` of their own
(a member's own wins); `drums tuning=none` takes it back. See
[Tunings](#tunings).

### Editing membership

```dsc
group drums { hat }    # add a voice; one that is in another group is then in both
ungroup drums.hat      # take one member out (without an `on` of its own it goes to main)
ungroup drums          # dissolve the group; the members stay
```

What rings in the group's own `delay` or `reverb` when it dissolves fades out in 5 ms.

`remove drums` deletes the group **and** its members; use `ungroup drums`
first if you want to keep the voices.

If several lines that wait (section 14) take the same voice in and out of groups, they
count in the order they run, not the order you typed them. A `remove drums`
that waits takes the voices that are in the group when it runs.

Members keep their own names: `hat` still works, and so does `drums.hat`.

### A voice in several groups

```dsc
voice stab from "snare" { filter lo cutoff=2000; seq s 2 4 }
group drums on 124b { stab }
group dub on 93b { stab; delay d time=0.75b }   # stab again, at 93, with an echo
start drums dub

stab gain=0.3              # in both
dub.stab gain=0.1          # only the one in dub
dub.stab.lo cutoff=600
stop stab                  # both stop
stop dub                   # drums plays on
```

Each group plays its own `stab`. The one you put in a second group starts as a copy of
the first as it is then, with its seqs, lfos, envs and effects. After that they are
two voices with one name: each has its own place in the pattern, its own effects, and
takes as much computer power as any voice.

- **The copy** has the values that glides are on their way to: one made during a fade-in
  starts at full level. A line that waits copies the voice as it is when you type the line. A seq that
  you stopped or paused is off in the copy too, until you start it (`start dub.stab.s`).
- **Tempo:** each follows its own group. A voice with a clock of its own
  (`stab on 100b`) keeps it in every group.
- **`stab` is all of them, `dub.stab` the one in `dub`.** `stab.lo` is the filter of each
  that has one called `lo`. For a line that waits this is settled when you type it.
- **Rolls:** `stab gain=roll(0.1, 0.4)` draws one value for all of them, and so does
  `reroll stab`. A step with a chance, and `(roll(0.1, 0.4) every note)`, are drawn by each for itself.
- **Taking it out:** `ungroup dub.stab` and `remove dub.stab` end the one in `dub`;
  `remove stab` removes them all, `ungroup stab` leaves one, in no group. `ungroup dub` ends
  the ones that another group has too. The last one stays when it is ungrouped.
- `group dub { voice stab gain=0.2 }` puts `stab` in `dub` and changes it only there. With a
  source (`voice stab from "rim1"`) it is a voice of dub's own that shares the name.
- **Loudness:** started together at one tempo, two groups play `stab` on the same instant
  and it is louder.
- Where only one can be meant (`sidechain=stab`, `buffer b from=stab`, `hat on stab`)
  it asks: `E304 'stab' is in drums and dub: say drums.stab or dub.stab`.
- `state` writes each one out in its group.

### Groups in groups

```dsc
group stabs on 93b { s1; s2 }
group harmony { pads; stabs }           # a group is put in like a voice
group song {                            # or declared inside
  bass
  harmony
  group drums { kick; hat }
}
start song                              # everything
harmony gain=0 over 4b                  # pads, s1 and s2 fade
stop stabs                              # the rest plays on
song { reverb r mix=0.2 }               # on the whole mix
ungroup song.harmony                    # harmony is on its own again, with all in it
```

A group in another is mixed first, with its own effects and gain, and that mix goes
into the one around it.

- **In several groups:** each plays its own ([below](#a-group-in-several-groups)). To move one
  instead, take it out first: `ungroup song.harmony and set2 { harmony }`. A group is never
  in itself (E402).
- **Names:** `stabs` is enough everywhere. The groups around it may be written in front:
  `harmony.stabs gain=0.5`, `song.harmony.stabs.s1 gain=0.2`.
- **Playing:** `start`, `stop`, `cut`, `trig` and `reroll` reach everything inside.
  `pause` and `mute` hold or silence it all, and what was paused, stopped or muted inside
  still is after `resume` and `unmute`. A voice sounds only while every group around it plays.
- **Tempo and tuning:** a group with a clock of its own (`on 93b`) keeps it, any other plays at
  the tempo of the group around it. `stabs follow=group` puts `stabs` on that tempo too, with
  what follows it, and `follow=own` puts it back ([follow](#its-own-clock-or-its-groups-follow)). A voice without a `tuning` has that of the nearest group that has one.
- An lfo, an env and `(roll(…) every note)` in a group's block act on every voice inside.
- **Taking out:** `ungroup harmony.stabs` puts `stabs` in the next group out, or in none, and
  `ungroup stabs.s1` does the same with the voice. `ungroup harmony` does it with all it
  holds. If there is a voice by that name there, that one stays and the other goes.
  `remove harmony` deletes all that is inside.
- `state` writes a group inside the one it is in; `state harmony` prints it with all it holds.

### A group in several groups

```dsc
group drums { kick; hat }
group verse on 124b { drums; bass }
group chorus on 140b { drums; pad }     # drums again, at 140

drums gain=0.5                          # both
chorus.drums gain=0.3                   # one
kick gain=0.2                           # every kick
chorus.drums.kick gain=0.1              # one
```

As with a voice, each group plays its own `drums`. The one you put in a second group starts as
[a copy](#a-voice-in-several-groups) of the first as it is then: the same voices, seqs, effects
and settings. After that they are two groups with one name.

- **Tempo:** without an `on` of its own, `drums` plays at 124 in `verse` and at 140 in `chorus`.
  With `group drums on 93b` it keeps 93 in both, until `drums follow=group` (both) or
  `chorus.drums follow=group` (one).
- **What is connected inside stays inside:** if `hat` ducks under `kick`, the `hat` in `chorus`
  ducks under the `kick` in `chorus`. A send to a group outside `drums` goes there from both.
- **Taking it out:** `ungroup chorus.drums` and `remove chorus.drums` end the one in `chorus`;
  the last one stays when it is ungrouped, and is then in no group. (If `chorus` is itself in a
  group, `ungroup` puts it there instead, unless there is one.) `remove drums` removes them
  all. `ungroup drums` dissolves them all: `kick` and `hat` are then in `verse` and in `chorus`.
- **In a block:** in the block of `chorus`, `drums` or `group drums gain=0.3` is a copy (the
  second one with its own gain). With a block of its own, `group drums { snare }`, it isn't
  one: it is a group of chorus's own that shares the name, with only what you write in it.
- Where only one can be meant (`sidechain=drums`, `send s to=drums`, `hat on drums`) it asks:
  `E304 'drums' is in verse and chorus: say verse.drums or chorus.drums`.
- **Playing:** put in a group that plays, it plays at once if the one it is a copy of does.
- **Rolls:** `drums gain=roll(0.1, 0.4)` and `reroll drums` draw one value for all of them.
- Each counts towards the 256 voices and 64 groups, and takes its own computer power.

**Group or `send`?** A group plays the voice: all of it, at the group's tempo. A
[send](#send-share-a-space) gives a group some of the sound of a voice that still plays once.

---

## 9. Seqs: rhythm

A **seq** is a list of positions on a clock. Each position sends a "bang".
By itself a seq makes no sound: its owner, or its [pipe](#10-pipes-trig-and-melo),
decides what each bang plays.

```dsc
kick { seq pat 1 2 3 4 in 4 }          # kick.pat: four on the floor, cycle of 4 beats
kick { seq pat 1 2 3 4 in 4 | trig }   # the same, with an explicit pipe
snare { seq back 2 4 }                  # `in` defaults to the owner's period (4)
hat { seq off 1.5 2.5 3.5 4.5 in 4 }    # offbeats
seq pulse 1 3 | trig kick               # top-level seq: needs a pipe, follows main, runs at once
```

A seq inside a voice's block with no pipe retriggers that voice. Inside a
group's block, it retriggers every member. A top-level seq has no owner,
so it must have a pipe (E502).

### Steps

Steps count **from 1**, in beats: with `in 4`, the positions are 1 up to
(but not including) 5. Fractions are fine.

| Step | Meaning |
|---|---|
| `3` | Beat 3. |
| `2.5` | Halfway between 2 and 3. |
| `1..4` | 1, 2, 3, 4 (inclusive, step 1). |
| `4%50` | Plays 50% of the time. |
| `2~0.05` | Lands up to 0.05 beat early or late. |
| `1..16%70~0.02` | Marks on a range apply to every step in it. |

```dsc
shk { seq s 1..16%70~0.02 in 16 }   # 16 steps, each 70% likely, a little loose
```

Steps outside the cycle are refused: `step 5 is outside the cycle of 4`,
`step 0: counting starts at 1`.

**Grid and rotation.** With `grid=G`, the step numbers count slots of a
G-slot grid over the cycle instead of beats: slot k sits at beat
`1 + (k-1) * period / G`. With `rot=N`, every step moves N slots later,
wrapping within the cycle (a negative N moves earlier). Without `grid=`, a slot
is a beat, so `rot=1` moves every step one beat later. A step must be inside
the grid: `step 17 is outside the grid of 16`.

```dsc
hat { seq e 1 5 9 13 grid=16 in 4 }          # beats 1, 2, 3 and 4 (sixteenth slots)
hat { seq off 3 7 11 15 grid=16 in 4 }       # the "and" of every beat
hat.e rot=2                                   # every step two slots later
hat { seq r 1 2 rot=-1 in 4 }                 # beats 4 and 1: rot without a grid is in beats
```

Ranges (`1..16`) count slots too. The marks stay in beats: `%` chance is a
percentage, and `~` jitter, `jitter=`, `late=` and `early=` are beats (or a
duration), whatever the grid. Restating `grid=`, `rot=` or `in` on a seq
with written steps moves the steps again from the numbers you wrote;
restating the step list keeps its `grid=` and `rot=`. `state` prints the
steps as written, with `grid=` and `rot=` when they are set.

### Seq settings

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `seed` | `s` | whole number | random | no | Makes chance and jitter repeat exactly. |
| `chance` | `c` | 0..100 | 100 | yes | Percent chance for every step. A step's own `%n` overrides it. |
| `jitter` | `j` | beats or duration | 0 | yes | Each step lands early or late by up to this. A step's own `~n` overrides it. |
| `late` | `l` | beats or duration | 0 | yes | Each step lands up to this late. |
| `early` | `e` | beats or duration | 0 | yes | Each step lands up to this early. |
| `steps` | `n` | 1..1024 | none | no | Generate N steps per cycle, spread evenly over the grid (Euclidean). Replaces written steps. |
| `grid` | `g` | 1..1024 | the cycle's beats | no | Slots per cycle: `steps=` spreads over them, and written steps count them instead of beats (`grid=16 in 4`: step 5 is beat 2). |
| `rot` | `r` | -1024..1024 | 0 | no | Moves every step (generated or written) this many slots later, wrapping within the cycle. Without `grid=`, a slot is a beat. |

Use either `jitter`, or `late`/`early`, not both. For seq settings, a bare
number counts **beats**; `10ms` or `480f` count time.

```dsc
kick.pat seed=7 chance=70        # the same 70% pattern every cycle
snare { seq back 2 4~0.05 late=0.03 in 4 | trig }   # lazy backbeat
kick.pat late=10ms
kick.pat chance=100 over 4       # bring every step back gradually
```

### Euclidean rhythms

```dsc
rim { seq euc steps=3 grid=8 in 8 | trig }   # 3 steps spread over 8 slots (tresillo)
rim.euc steps=5 rot=2                        # 5 over 8, rotated two slots later
```

### Editing a seq in place

Restating a seq changes it without restarting it:

```dsc
kick.pat 1 3          # new steps (replaces the old list)
kick.pat 1..4
kick.pat in 8         # new cycle length
kick.pat on slow      # move just this seq to another clock
```

### Controlling a seq

```dsc
pause kick.pat     # stop firing (the voice rings out), keep the position
resume kick.pat    # carry on from where it paused
stop kick.pat      # stop firing and rewind
start kick.pat     # fire again, in its place in the cycle
remove kick.pat    # delete it
```

**Where a seq comes in.** A seq keeps to the cycle of its clock, counted from
the clock's own start, whenever you start it. It comes in at the next step of
that cycle, a step on that very beat included. So with `seq s 1 in 8` on
`main`, `start x` on beat 5 plays first on beat 9. To make a long phrase begin
with a section that starts elsewhere, turn it with `rot=` (`rot=4` here), or
give the voice a clock of its own (`x on 120b`), which starts from the top with
it. Starting the clock (`start main`) also takes everything on it to the top.

A `start` of the voice doesn't bring back a seq you paused or stopped by name:
after `pause kick.pat`, `start kick` plays one note; use `start kick.pat`.

A top-level seq has no owner to wait for: it runs from the moment you make it,
and its `melo` lists move on even while the voices it feeds are stopped.
`pause` it until you need it, or put the seq in a voice's block.

---

## 10. Pipes: `trig` and `melo`

A pipe `|` says what a seq's (or packet's) bangs do. Separate several
receivers with commas.

| Receiver | Meaning |
|---|---|
| `trig` | Restart the owner from its start point. |
| `trig VOICE_OR_GROUP` | Restart that voice, or every member of that group, if it has been started. |
| `melo VOICE n n n ...` | On each bang, set the voice's pitch to the next note in the list (MIDI note numbers, 60 = no shift) and play it, if the voice has been started. The list wraps around. Values run from -1024 to 1024, fractions too. On a voice with a [tuning](#tunings) the numbers are scale degrees instead: 0 is the root, negative goes below it, `3.5` is halfway between degrees 3 and 4. |

```dsc
kick { seq pat 1 2 3 4 in 4 | trig }       # restart kick
kick.pat | trig snare                      # restating only the pipe replaces it
kick.pat | trig, melo bass 36 36 43 41     # fan-out: kick plays, AND bass plays a riff
seq pulse 1 3 | trig drums                  # restart every member of drums
```

Several seqs may pipe into the same voice (fan-in).

### `melo` settings

Two settings follow the notes, inside the receiver. Restate the pipe to
change them (as for the notes), which also starts the riff over.

| Setting | Short | Values | Default | Meaning |
|---|---|---|---|---|
| `order` | `o` | `seq random urn walk` | seq | How the next note is chosen. `seq`: the list in order, wrapping. `random`: a uniform draw on each bang (repeats allowed). `urn`: draws without replacement, so each note plays once per pass and the urn then refills. `walk`: one place up or down the list on each bang, equally likely; at an end it moves inward. The first bang after a start plays the first note. |
| `rand` | `r` | 0..1 | 0 | The chance that a note drawn uniformly from the whole list plays in place of the one `order` chose. The order still advances as if the chosen note had played, so `order=seq rand=0.2` keeps the riff's place in time. |

The draws come from the seq's own random generator, so `seed=` on the seq
(and `--seed` on export) makes them repeat. The defaults draw nothing.
Settings go after the notes: `melo bass 36 43 order=urn`, not before.

On an untuned voice a note is `note - 60` semitones, and the voice's pitch range
(+-48 semitones) clamps it: `melo bass 0` plays at -48, and `melo bass 200` at
+48.

```dsc
lead { seq s 1..16%70 in 16 | melo lead 71 73 74 76 78 order=random }
lead.s | melo lead 71 73 74 76 78 order=urn          # each note once per pass, then refill
lead.s | melo lead 71 73 74 76 78 order=walk         # a step up or down the list
lead.s | melo lead 59 62 66 64 order=seq rand=0.2    # the riff, 20% stray notes
lead.s seed=7                                         # the seq's seed covers its melo too
```

---

## 11. Packets

A **packet** bundles seqs that share one pipe. `on` and `in` on the packet
become the defaults for its seqs. Actions on the packet act on all of its
seqs.

```dsc
packet fills {
  seq a 4 4.5 in 4
  seq b 2.75 4.25 in 8
} | trig snare

pause fills       # pause both seqs
resume fills
remove fills
```

A packet can also live in a voice's or group's block, like a seq.

---

## 12. Glides: `over`

`over D` after a setting moves it to the new value gradually instead of
at once. Each setting can have its own `over`. A bare number counts
periods; `b` counts beats; you can also use time.

```dsc
kick gain=0 over 2                        # fade out over 2 periods
kick gain=1 over 1b                       # fade in over one beat
kick rate=2 over 1                        # speed up over a period
kick pitch=7st over 2b gain=0.5 over 3b   # two glides, different lengths
snare pan=1 over 500ms
drums gain=0.5 over 4                     # group gain
kick.pat chance=50 over 8                # seq feel
kick.wob depth=0.3 over 4                 # lfo depth
kick.lo cutoff=4000 over 4                # effect parameter
clock main 140b over 8                    # tempo
kick gain=0 over 8b exp                   # a curve after the duration
kick pitch=7st over 2b out(2)             # a curve with a strength
t19 edo=24 over 30s smooth                # a tuning, on a curve
```

- A random value slides to each new draw with `over` inside its parentheses:
  `kick pan=(roll(-1, 1) every 1b over 0.5b)`. A curve goes there too:
  `(roll(-1, 1) every 1b over 0.5b sine)`. `over` after the parentheses glides
  the range itself ([Range glides](#range-glides)).
- A new change during a glide starts from the current value, so nothing
  jumps.
- The glide's length is fixed when the line runs, so retiming the clock
  partway through doesn't stretch it.
- Pitch glides in semitones (which sounds even) however it is written; a `b` clock glides in bpm.
  Every value glides in the unit it is stored in (gain as linear amplitude,
  cutoff in Hz), and the curve shapes the glide in that unit.
- Only settings marked "glides" in `help <kind>` accept `over`. For
  example, `loop`, `slices`, `slice`, `seed` and `type` can't (E402). Env
  settings glide too: each trigger reads the value as it is then.

### Curves

A word after the duration shapes the glide: `over 8b exp`, `over 2 out(2)`.
Without one the glide is a straight line (`lin`). Every curve starts at the
old value, ends exactly on the new one and never turns back, so a glide is
the same length whatever its curve, and `then` and `thenif` wait just as long.
A strength goes in parentheses, right against the word (`out(2)`, `s(12)`).

| Curve | Strength (default, range) | Feel |
|---|---|---|
| `lin` | none | a straight line (the default) |
| `exp` | 4, 0.1 to 20 | slow start, fast end |
| `log` | 4, 0.1 to 20 | fast start, slow end (the opposite of `exp`) |
| `in` | 3, 1 to 8 | slow start (`t` to the power of the strength) |
| `out` | 3, 1 to 8 | slow end |
| `inout` | 3, 1 to 8 | slow at both ends |
| `sine` | none | gentle at both ends |
| `smooth` | none | smoothstep: gentle at both ends |
| `smoother` | none | smootherstep: gentler still |
| `s` | 8, 1 to 40 | an S that gets steeper with the strength |

A strength on a curve that has none, a strength out of range, or a word that
is not a curve is E402, and the hint lists the curves. `in` after a duration
is the curve unless a number follows it (`over 8 in 4` is the curve-less
glide and then the seq's `in 4`). With parentheses the space decides:
`over 8 in(4)` is the curve with a strength of 4, `over 8 in (4)` is the
seq's period. `help over` lists them too.

---

## 13. Actions

Actions take one or more names separated by spaces, or `all`.

| Action | Takes | Does |
|---|---|---|
| `start` | voices, groups, clocks, seqs, packets, buffers, LFOs, envs, effects, vis objects, `all` | Play from the top. On a clock: everything on it. On a buffer: start a recording. |
| `stop` | the same | Stop and rewind. |
| `cut` | voices, groups, `all`, or nothing (`all`) | Stop with no tail: echoes go too, and what was sounding fades out in 5 ms. `cut` alone stops what `stop all` stops. Running scripts and waiting lines go on. |
| `pause` | the same | Hold in place. |
| `resume` | the same | Continue after `pause`. |
| `mute` | voices, groups, `all` | Silent, but everything goes on: seqs, glides, effects. Fades in 5 ms; a note on that very beat isn't heard. `mute all` mutes every voice and group that is in no group. |
| `unmute` | voices, groups, `all` | Heard again. `unmute all` also unmutes what is in a group. |
| `remove` | any object, quoted tracks, `all` | Delete it. A group goes with everything in it; a track only while no voice uses it; `remove all` deletes everything except `main`. |
| `ungroup` | a group, or `group.member`, `all` | A member goes to the next group out, or to none; a whole group dissolves and keeps its members. `ungroup all` leaves no groups. |
| `rescan` | nothing | Import files that are new in the audio folder. |

```dsc
start kick hat           # several at once
stop all
start drums
cut snare drums          # no echoes left behind
cut and start snare      # silence, and snare from the top
mute hat                 # the pattern goes on unheard
unmute hat               # and is right where it would have been
pause main               # everything on the clock
resume main
ungroup drums.hat
remove kick.pat
remove bass              # the voice...
remove "bass"            # ...then its track (quoted)
rescan
remove all               # clean slate (main survives)
```

A voice in a group sounds only while its group plays. Starting one whose group
is stopped or paused says so: `W113 'hat' is silent until its group plays: start
drums` (in a script, only if the group doesn't start later either). One that is in several
groups is heard if any of them plays. With groups in groups it names the outermost one
that isn't playing.

**Muted** is a state of its own: it lasts through `stop`, `start` and `ungroup`,
until `unmute`. What a muted voice, or a member of a muted group, [sends](#send-share-a-space)
is silent too; what it sent before rings on. A muted voice still drives a `comp`
that listens to it with `tap=pre`. `state` prints `mute hat`.

What `stop`/`pause`/`start` mean for processes and effects:

| Object | `pause` | `stop` | `start` |
|---|---|---|---|
| seq / packet | stops firing, keeps its place in a `melo` list | stops firing, rewinds its `melo` lists | fires again, from the first note, at the next step of its clock's cycle ([where a seq comes in](#controlling-a-seq)) |
| lfo | holds its current value | removes its effect | runs again from `phase` |
| env | holds its level | removes its effect | waits for the next trigger |
| effect | bypassed, memory kept | bypassed, memory cleared | back in, from a clean state |
| buffer | pauses the recording | ends the take | records a new take |
| vis | holds the picture | off the screen | on the screen, above the others |

---

## 14. Scheduling: `at`, `after`, `by`, `and`, `then`, `thenif`, `wait`

By default a line takes effect immediately. To land it on a beat, end
the line with:

| Ending | When it applies |
|---|---|
| `at N` | On the next multiple of N beats. |
| `after N` | N beats from now. |
| `... by CLOCK` | Count the beats on another clock. |

The beats are counted on the clock of the line's first target (for a
`clock` statement, on that clock itself).

```dsc
start kick at 4                       # on the next bar (in 4)
start rim after 2 by main
start lead at 16 by main              # on main's next 16-beat boundary
clock main 120b at 4                  # change tempo on the bar
kick gain=0.2 and hat pan=-1 at 4     # both changes on the same beat
start pulse and stop hat at 4 by main
```

- **Settings take several names**: `kick snare hat gain=0 over 4b` means `kick
  gain=0 over 4b and snare gain=0 over 4b and hat gain=0 over 4b`. Names can be paths
  (`a.lo b.lo cutoff=500`), and `on` and `in` work too. Each name draws its own
  `roll` or `pick`. A block (`{ }`) belongs to one name, or one range of names:
- **`v1..v8` is eight names**: one word with a number at both ends (`v8..v1` goes
  down, `v01..v12` keeps its zeros). The statement happens once for each name, all in
  the same instant or not at all, and each has its own `roll`s and `pick`s; a
  `$variable` is the same for all.

  ```dsc
  clock c1..c8 roll(35b, 130b)
  voice v1..v8 on c1..c8 gain=roll(0.04, 0.09) {   # v1 on c1, v2 on c2 …
    wave s shape=pick(sine, tri) freq=c4
    env amp decay=roll(200ms, 2s) sustain=0
    seq line 1%60 roll(2, 4, 0.5) in 5 | melo 60 roll(62, 72, 1)
  }
  start c1..c8 v1..v8
  v1..v8.s shape=saw             # one wave of each
  v1..v4 gain=0 over 4b
  reroll v5..v8
  ```

  Ranges go after a kind word, before settings, after actions, `reroll`, `trig` and
  `melo`, and in a group's block (`group g { v1..v8 }`). In a block, `trig` and `melo`
  without a name mean the voice they are in. `on c1..c8` and `tuning=t1..t8` pair up
  in order; there must be as many as names (E402), or just one for all. At most 64
  names at once (E601). `let`, `state` and other settings take single names.
- **`and` joins statements** so they apply in the same audio instant, or
  not at all. `at`/`after` go at the **end of the whole line** and apply
  to all of it (they delay its first part; the rest of the chain follows
  from there). `&` was the old spelling; it is now error E105.
- **`then` runs the right side once the left side is done**: when the
  longest glide (`over`) the left side started is over, whatever
  happened to it (a retarget does not stop it). With no glides it runs
  in the same instant, in order. `and` binds tighter than `then`:
  `a gain=0 over 2b and b gain=0 over 3b then c gain=1` sets `c` after 3 beats.
- **`thenif` runs the right side only if the left side succeeded.** If a
  glide it started was retargeted (another `over`, or a plain set) before it
  ended (each env, lfo and seq setting counts on its own), everything to the
  right of the `thenif` is dropped and warning W105 says which glide
  ("thenif: the glide on kick.gain was cut short; the rest of the line was
  dropped"). The same happens, with or without glides, if an object the left
  side names is gone before the right side runs, so also when one of its
  statements was dropped (W105 "thenif: hat is gone"; a removal you type says
  so with W103 instead). A clock counts if the left side acts on it
  (makes, sets, starts or stops it) or puts something that already exists on it
  (`hat on d`), not because an object there reads it,
  and an object's own clock never does: moving `kick` off it isn't a failure.
  Nor does what the left side removes itself
  (`remove hat thenif start lead` runs `lead`), or setting a parameter that
  had a random value again. A left side whose voices were not playing jumped,
  so it is never cut short.
  `then` and `thenif` have the same precedence and group from the left:
  `a then b thenif c`.
- **`wait D [by CLOCK]`** is a part that does nothing and is done after D.
  A bare number and `b` are beats of the clock (`main` unless `by`); time
  units (`500ms`, `2s`) are clock time, so a paused clock holds the wait.
  `wait 4b then start lead` works at the prompt. A `wait` needs a `then`
  and something to run after it (a lone `wait` is E201 until timed
  scripts); `wait D and x` is read as `wait D then x` (W106). `wait D thenif
  x` always runs `x`; `a thenif wait D then x` runs `x` D after `a` is done,
  and only if `a` succeeded.
- `at`/`after`/`then`/`thenif`/`wait` can't be used inside a block
  (E204).
- **Creating and removing can wait** after a `then`/`thenif`, after
  `wait D then`, and in a script after a `wait`: voices, groups (made,
  dissolved with `ungroup`, removed, members joined or left), clocks, seqs,
  lfos, envs, effect inserts and waves. A plain `at`/`after` line, and the first part
  of a line that ends in `at`/`after`, still can't (E410). Removing an effect or a wave,
  buffers, tracks and moving onto a clock of its own can't wait yet (E410).

      drums gain=0 over 8 thenif remove drums   # the group goes when the fade ends
      wait 4 then voice x from "t" on main and start x

- `state` shows what plays: a change that waits is in it once its line has run,
  and never if the line is dropped. When several lines set the same thing, it
  shows the one that ran last. A line typed now goes by what plays now, so
  `kick gain=0.3` is sent even if a waiting line will set the same, and a clock
  or track that only a waiting line would use can be removed (that line is then
  dropped, W103). A line that waits goes by what the waiting lines typed before
  it will leave: after `wait 4 then kick on d`, a waiting `kick { seq s 1 3 }`
  puts the seq on `d`. A clock that a waiting line starts counts as running for
  a glide (E409), unless that line is dropped. (Settings of a buffer are the
  exception: a change that waits is in `state` at once.)
- Until its line runs, a **new object** isn't in `state`, and a line typed now
  can't name it (E411 "'x' doesn't exist yet (a waiting line creates it)"); a
  line that waits can. The same goes for what would move along: while a waiting
  line still has to make a seq, lfo, env or voice that follows `kick`'s clock,
  `kick on c` and grouping `kick` onto another clock are E411 too.
- An object of any kind **whose removal waits stays there under its name** for
  every line typed now, until the removal runs: `state` shows it, `kick gain=1`
  works, `remove kick` removes it at once (the waiting line is dropped, W103).
  A set on the glide a `thenif` watches cuts the line short (W105): the removal
  is dropped and kick stays. Creating the same name with its kind word
  (`voice kick from "x"`, `clock q 100b`, `kick { seq beat … }`) is E302 while
  the removal waits; `kick.beat 1 4` edits as usual. A clock it uses can't be
  removed by a later line, which might run first (E407); put both on one line:
  `kick gain=0 over 4 thenif remove kick thenif remove d`.
- For a line that waits (and later script lines) the object is already gone and
  its name is free: a later part may create a new `kick` (it gets a new ID; the
  old ID stays taken until the removal runs, and the limits count it). If the
  removal is dropped instead, the old one stays and is called `kick_` when the
  new `kick` exists. A waiting group removal keeps its members in the group
  until it runs.
- When a waiting line is dropped, what it would have made is forgotten and what
  it would have removed stays (W103 "the waiting line '…' did not run: z was not
  created, kick stays"). A pipe or buffer source that a removal clears on
  another object is not put back.
- If something a waiting line refers to gets removed before it fires,
  that part of the line is dropped with warning W103 (after a `then`,
  only the statement that names it; the rest of the chain still runs).
- A line with `then`s counts every waiting piece against the table (E601).

```dsc
clock main 128b and hat on main                    # retime and move hat in one instant
snare gain=0 over 2b then stop snare               # fade, then stop
kick gain=0 over 4b thenif start lead              # lead only if the fade ran its course
wait 4b then start lead                            # four beats of main from now
snare gain=0 over 1b then wait 2b then snare gain=1
```

---

## 15. LFOs

An **lfo** is owned by a voice or group. It adds a wave to one parameter
(the parameter's base value doesn't change).

```dsc
kick { lfo wob to=pan depth=0.8 freq=2 }               # pan swings ±0.8, one cycle per 2 periods
kick { lfo vib to=pitch depth=0.5 freq=5hz }           # vibrato: ±0.5 semitone at 5 Hz
drums { lfo swell to=gain depth=0.5 offset=0.5 freq=8b }  # group gain moves 0..1 over 8 beats
kick { lfo sweep to=lo.cutoff depth=2 freq=8b }        # an effect parameter: ±2 octaves
```

### LFO settings

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `to` | `t` | a parameter name | **required** | no | What it modulates. Voice: `gain pan rate pitch stretch start end loopstart loopend slice intonation`. Effect: `FX.PARAM`, e.g. `lo.cutoff`. |
| `depth` | `d` | -1000..1000 | **required** | yes | Peak deviation in the target's own units (a cutoff: octaves; pitch: semitones, written `7`, `7st` or `50c`; a ratio is not allowed here). Random: `(roll(…) every note)`, or `pick`, once per cycle. |
| `freq` | `f` | see below | 1 | yes | Speed. Random: `(pick(1b, 2b, 4b) every note)`, once per cycle. |
| `shape` | `s` | `sine tri square saw sh` | sine | no | `saw` rises; `sh` is sample-and-hold, a random value each cycle. |
| `offset` | `o` | -1000..1000 | 0 | yes | Added to the wave (`depth=0.5 offset=0.5` swings 0..1). Random: `(roll(…) every note)`, or `pick`, once per cycle. |
| `phase` | `p` | 0..1 | 0 | no | Where in the cycle it starts (0.25 = a quarter in). |
| `seed` | `r` | whole number | random | no | Makes `sh` and the random settings repeat. |

**`freq`:** `5hz` means cycles per second (0.001..200 Hz). Any other value is
**the length of one cycle**: a bare number in periods of the owner (`0.5`
means two cycles per period), `4b` in beats, or `250ms`, `2s`, `4800f`. An
LFO doesn't take `in` or `on`; it follows its owner's clock.

**Random settings.** `depth`, `freq` and `offset` take `(roll(lo, hi[, step])
every note)` or `(pick(a, b, ...) every note)` (section 4). Each is **drawn once
per cycle**, at the start of the cycle (where `sh` draws its value), from the
lfo's own random stream, so `seed=` repeats it. A drawn value applies at once;
it never glides, so a random setting takes no `every` with a time and no `over`
inside it (E208 or E402). `over` after the parentheses glides its range
([Range glides](#range-glides)). A new `freq` takes effect from the cycle it was drawn in, and the
phase carries on from where it was, so cycles don't tear. All the values of a
random `freq` are the same kind: all rates (`roll(0.5hz, 2hz)`) or all cycle
lengths (pick(1b, 2b, 4b)`, bare numbers are periods); a mix is E402, and a
stepped `roll` on a time (`ms`, `s`, `f`) is too. With `every note`, a `roll` between two times draws uniformly in **rate** (Hz), not in cycle length, so `freq=(roll(250ms, 1s) every note)` favours the shorter cycles; for exact lengths use `pick` or a stepped `roll` in `b` (`roll(1b, 4b, 1b)`). Restating a setting as a
plain value (`kick.wob depth=0.5 over 2b`) makes it fixed again and glides from
the value it has now; a random value that replaces a plain one starts at the
next cycle. `state` prints the setting as written.

```dsc
kick.wob depth=0.3 over 4       # glide the depth
kick.wob freq=5hz shape=tri
kick.wob freq=4b shape=square phase=0.25
kick.wob shape=sh seed=3        # repeatable random steps
kick { lfo hop to=pan depth=(roll(0.2, 0.8) every note) freq=(pick(1b, 2b, 4b) every note) }  # new depth and length each cycle
kick.hop offset=(roll(-0.2, 0.2, 0.1) every note) seed=4
kick.hop depth=0.5 over 2b      # back to fixed: glides from the current value
pause kick.wob                  # hold the current value
resume kick.wob
stop kick.wob                   # take the modulation away
start kick.wob                  # run again from phase
remove kick.wob
```

---

## 16. Envelopes

An **env** is owned by a voice or group. It fires every time its owner is triggered
(a `start`, a seq step, a `trig`, a `melo` note) and shapes one parameter.
On `gain` it multiplies; on any other target it adds `depth × level`.

```dsc
kick { env amp attack=5ms decay=200ms sustain=0 }              # a percussive gain envelope
kick { env pe to=pitch depth=12 decay=50ms sustain=0 }          # pitch drop: +12 st falling to 0
snare { env gate decay=0.25 sustain=0.3 hold=0.5 release=100ms } # ADSR with a timed hold
kick { env fenv to=lo.cutoff depth=3 decay=100ms sustain=0 }   # filter envelope: +3 octaves
```

### Envelope settings

| Setting | Short | Values | Default | Meaning |
|---|---|---|---|---|
| `attack` | `a` | duration, random | 0 | Rise from the current level to 1 (always linear). |
| `decay` | `d` | duration, random | 0 | Fall from 1 to `sustain`. |
| `sustain` | `s` | 0..1, random | 1 | Level held after the decay. |
| `hold` | `h` | duration (random) or `retrigger` | retrigger | How long the sustain lasts before the release. `retrigger` means until the next trigger; there is no note-off. |
| `release` | `r` | duration, random | 0 | Fall from sustain to 0 after the hold. |
| `to` | `t` | a parameter name | gain | `gain`, or anything an LFO can target (`pitch`, `lo.cutoff`, ...). |
| `depth` | `p` | -1000..1000, random | 1 | On gain, 0..1 (1 means silence between envelopes). Elsewhere, the amount added at full level (cutoff: octaves; pitch: semitones, so `12`, `12st` or `50c`). |
| `curve` | `c` | `lin` `exp` | exp | Shape of decay and release. `exp` reaches -60 dB at the end of the stage. |
| `seed` | `e` | whole number | random | Makes the random settings repeat (under `--export`, `--seed` does it for every unseeded env). |

Durations: a bare number is a fraction of the owner's period; also `2b`,
`5ms`, `480f`. Changes take effect from the next trigger (a plain `depth` at
once). `attack`, `decay`, `sustain`, `hold`, `release` and `depth` take
`over`, for plain values too: each trigger reads the value as it is then (a
`depth` with `over` applies from the next trigger).

**Random settings.** The settings marked *random* take `(roll(...) every note)`
and `(pick(...) every note)` ([Random values](#random-values)). Each trigger
draws every random setting once, and the running envelope keeps what it drew; an edit takes
effect from the next trigger. A random `hold` gives random note lengths.

```dsc
lead { env amp attack=5ms decay=50ms sustain=0.6 hold=(pick(0.5b, 1b, 2b) every note) release=200ms }
lead.amp decay=(roll(50ms, 300ms, 50ms) every note) seed=3
```

```dsc
kick.amp decay=400ms curve=lin
snare.gate hold=retrigger
pause kick.amp     # hold the current level
stop kick.amp      # take the envelope's effect away
start kick.amp     # wait for the next trigger
remove kick.amp
```

---

## 17. Effects: filter, drive, crush, loud, comp, delay, reverb, send

Effects belong to a voice or group and run **in the order you write
them**. Each one is named, so you can edit it later as `owner.NAME`. An effect
that a waiting line makes goes after the ones that are there when the line runs.

```dsc
kick { filter lo type=lp cutoff=800 q=2 }
kick { drive dirt amount=24 mix=0.5 }
kick { crush bit bits=6 down=4 mix=0.7 }
pads { loud ear phon=40 }                   # equal-loudness EQ
pads { comp pump sidechain=kick }           # a compressor keyed by the kick
drums { filter dark cutoff=1200 }           # on a group's mix

kick.lo cutoff=4000 over 4                  # glide a parameter
kick.lo cutoff=(roll(500, 4000) every 1b)   # a random one, re-rolled on the beat
kick.lo type=hp                             # change type (restarts the filter)
kick.bit bits=4
drums.dark cutoff=600 over 2
```

### `filter`: a biquad

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `type` | `t` | `lp hp bp notch` | lp | no | Lowpass, highpass, bandpass, notch. |
| `cutoff` | `c` | 20..20000 Hz | 1000 | yes | Corner or centre frequency. |
| `q` | `q` | 0.1..24 | 0.707 | yes | Resonance. |
| `base` | `b` | 0..1, or dB | 0 | yes | How loud the filtered-out part stays. 1 = the filter does nothing. A `base` makes shelves and bells: `type=lp base=-12db` is a high shelf cut. |
| `mix` | `m` | 0..1 | 1 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level, applied last. |

### `drive`: tanh saturation

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `amount` | `a` | 0..48 dB | 12 | yes | Gain into the shaper. |
| `mix` | `m` | 0..1 | 1 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level. |

### `crush`: bit and sample-rate reduction

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `bits` | `b` | 1..24 (fractions allowed) | 8 | yes | Bit depth. |
| `down` | `n` | 1..64 | 1 | no | Hold each sample this many frames. |
| `mix` | `m` | 0..1 | 1 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level. |

### `loud`: an equal-loudness EQ

The inverse of the ISO 226:2003 equal-loudness contour at `phon`, so every
part of the spectrum sounds about as loud: it cuts where the ear is most
sensitive (about 2-5 kHz) and boosts where it is least (the lows, and around
8-12 kHz). The boost is capped at `max`; cuts are never limited. It keeps the
level of pink noise (an automatic make-up), so 1 kHz is not exactly 0 dB;
`gain` trims after it. Lower `phon` means a stronger correction: it is the
level you listen at, not an output level.

```dsc
pads { loud ear }                            # 60 phon, boosts capped at +6 dB
pads { loud ear phon=40 max=18db }           # quieter listening: more bass
pads.ear amount=0.5 over 8                   # half the correction, gliding in
pads { loud ear amount=2 max=18db }          # twice the correction
pads { lfo w to=ear.phon depth=10 freq=1/8 }
```

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `phon` | `p` | 20..90 | 60 | yes | The listening level the correction is for. |
| `amount` | `a` | 0..4 | 1 | yes | How much of the correction is applied: 0 none, 1 all, above 1 more (sensitive regions cut deeper, insensitive ones lifted more; boosts still stop at `max`). |
| `max` | `x` | 1..16, or dB | 6db | yes | The most it may boost. |
| `mix` | `m` | 0..1 | 1 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level, applied last. |

Above 12.5 kHz (the end of the standard's table) the 12.5 kHz value holds, so
the top is lifted too; `max` limits it.

Above `amount=1` the bank follows the scaled curve less closely (within about
4 dB at 2, 8 dB at 4, against 3 dB at 1), and while a setting glides it
refits every 256 frames instead of 32.

### `comp`: a compressor with a sidechain

A feed-forward compressor. By itself it listens to its own input; with
`sidechain=` it listens to another voice or group, so a kick can make a pad
pump. It lowers the level of everything it is on (all channels together)
whenever the key is above `thresh`.

```dsc
group pads { comp c thresh=-24db ratio=4 attack=5ms release=200ms sidechain=kick }
voice bass { comp c thresh=-18db ratio=3 }        # compresses itself
pads.c sidechain=none                              # back to its own input
voice ghost from "kick" gain=0                     # silent, still a key
group pads { comp c sidechain=ghost tap=pre }      # pumps on a kick you don't hear
pads.c sidechain=drums.kick                        # a grouped voice, by path
pads.c sidechain=drums                             # or a whole group
```

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `sidechain` | `s` | a voice, a group (`drums.kick`), or `none` | none | no | What it listens to; `none` is its own input. |
| `tap` | `p` | `post pre` | post | no | Where the sidechain is read (below). |
| `thresh` | `t` | 0.001..1, or dB | 0.1259 (-18db) | yes | The level above which it compresses. Write it in decibels: `-24db`. A bare `thresh=-18` is out of range (the error says `-18db`). |
| `ratio` | `r` | 1..20 | 4 | yes | The level above `thresh` is divided by this; 20 is close to a limiter. |
| `attack` | `a` | 0.1..200 ms | 10ms | yes | How fast it clamps down (the time to reach 63 % of the change). A bare number is milliseconds. |
| `release` | `e` | 5..2000 ms | 120ms | yes | How fast it lets go (63 %). A bare number is milliseconds. |
| `knee` | `k` | 0..24 | 6 | yes | The width of the soft knee around `thresh`, in decibels as a plain number (`knee=6`, not `6db`). |
| `schp` | `h` | 20..500 Hz | 20 | yes | A highpass on the key (what it listens to, not what it compresses), in Hz as a plain number. 20 is off-ish; raise it so a kick's low end doesn't pump a pad. |
| `mix` | `m` | 0..1 | 1 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Make-up gain, applied last (up to +18 dB; a hard limit such as `thresh=-60db ratio=20` may need more). |

`sidechain` and `tap` are not numbers: they don't glide, and an lfo or env
can't target them. Everything else glides and can be modulated.

- **One detector.** The key (its own input or the sidechain) is the mean of
  its channels, through the `schp` highpass, in decibels, with a soft knee;
  `attack` and `release` smooth the gain reduction. The reduction follows the
  instantaneous level, so a sine settles about 1 dB short of its peak's
  reduction (a square reads its peak). A signed mean cancels anti-phase
  stereo, so a very wide pad keyed by itself reads low.
- **`tap=post`** (the default) reads what the group or the output hears: a
  voice after its effects, pan and gain, a group's bus after its effects and
  gain. **`tap=pre`** reads the source before its gain: a voice before its
  gain, pan and effects (a choir's per-instance gains included), a group's
  bus before its effects and gain. So a voice at `gain=0` is silent, and with
  `tap=pre` still keys the comp. An env or lfo on the source's `gain` doesn't
  reach a `pre` key (an env-shaped wave on `gain` reads as a steady key). A
  mono source's `pre` key is its sample; its `post` key is lower by the pan
  law (-3 dB at the centre of a stereo output). With `sidechain=none` the
  `tap` is kept and does nothing; `state` prints it only when it is `pre`.
- **The key is the source's previous frame** (about 21 us at 48 kHz:
  inaudible), so any voice can key any other regardless of render order.
- A stopped voice or group is silence: the comp opens. If the source is
  removed the comp goes back to its own input and says so (W110). A comp
  that names its own voice or group listens to itself; one keyed by the group
  it sits in (or its voice's group) is a one-frame feedback compressor: stable,
  since it only lowers the gain.
- `state` prints a keyed comp as its own line, `pads.c sidechain=kick`, after
  the voices, so the script it makes plays back.

### `delay`: echoes

```dsc
stab { delay d time=0.75b fb=0.5 mix=0.35 }
stab.d fb=0.8 over 4b
lead { delay pp time=0.5b fb=0.45 pingpong=yes }
pad { delay ch time=15ms fb=0 mix=0.5; lfo w to=ch.time depth=4ms freq=3s }   # a chorus
```

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `time` | `t` | `0.75b`, `90ms`, `0.2s`; bare = ms. 1ms..60s, or beats above 0 | 0.75b | yes | Between echoes. In beats it follows the owner's clock, tempo changes included. |
| `fb` | `f` | 0..0.98 | 0.4 | yes | How loud each echo is beside the one before. |
| `tone` | `o` | 200..20000 (Hz, plain number) | 4000 | yes | Lowpass in the feedback: later echoes are duller. 20000 is off. |
| `pingpong` | `p` | `yes no` | no | no | Echoes alternate left and right. |
| `length` | `l` | 50ms..60s; bare = ms | 4s | no | The memory: the longest `time` heard. Changing it clears the echoes. |
| `mix` | `m` | 0..1 | 0.35 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level. |

- The first echo is the sound as it was; each later one passes the lowpass and
  is `fb` times as loud.
- `pingpong` puts the mean of a left and right pair in on the left: echo 1 is
  left, echo 2 right, and so on. A mono output echoes plainly.
- A changed `time` is followed in about 20 ms (the pitch bends). Between beats
  and ms it changes only at once (no `over`), and one `(roll(...) every ...)`, or `pick`, draws in
  one unit.
- A `time` longer than `length` is accepted with W104 and heard at `length`.
- LFOs and envelopes reach `time`, `fb`, `tone`, `mix` and `gain`. A `depth` on
  `time` is milliseconds (`depth=4ms` or `depth=4`).

**Echoes ring out.** After `stop` or `pause` of a voice or group, a delay plays
its echoes until they are under -90 dB, through the effects, group and buffers
the voice went to. Ringing isn't playing: `state` shows it stopped. `start` and
`resume` keep the echoes under the new notes. `cut` silences them;
`remove` of the voice or group fades them out in 5 ms.

### `reverb`: a big space

```dsc
pads { reverb r size=0.8 decay=6s mix=0.4 }
pads.r decay=20s over 8b                    # let it bloom
pads.r size=0.2 and pads.r decay=1s over 4b # shrink it again
snare { reverb r size=0.2 decay=500ms wobble=0 }
```

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `size` | `s` | 0..1 | 0.7 | yes | How big the space is, from a cupboard to a hall. |
| `decay` | `d` | 100ms..60s; bare = ms | 4s | yes | The time to fade by 60 dB, whatever the size. |
| `tone` | `o` | 200..20000 (Hz, plain number) | 6000 | yes | Highs above it die four times as fast. 20000 is off. |
| `wobble` | `w` | 0..1 | 0.3 | yes | The space drifts slowly: 0 is still, 1 is a thick chorus. |
| `pre` | `p` | 0..250ms; bare = ms | 10ms | yes | The gap before the reverb. |
| `mix` | `m` | 0..1 | 0.3 | yes | Dry/wet. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Output level. |

- It is a made-up space, big and lush. For a copy of a real one, see
  [the next section](#reverb--from-a-recorded-space).
- `size` moves smoothly: a sudden change from the smallest to the biggest space
  settles over about 5 seconds, and a glide may land that much late. While it
  moves, what already rings slides in pitch, down as the space grows and up as it
  shrinks, by octaves for a big change. Notes that come once it has settled are in tune.
- Changing `decay` changes how what already rings fades, too.
- LFOs and envelopes reach every setting. A `depth` on `decay` or `pre` is a
  plain number of milliseconds.
- It rings out, and `start`, `cut` and `remove` treat it, as a delay's echoes
  (above).

### `reverb ... from`: a recorded space

```dsc
snare { reverb r from "hall" mix=0.3 }
keys { reverb r from "my-stairwell" decay=900ms }   # any sound in your samples folder
keys.r from "hall"                                  # crossfades to another space
```

With `from`, the reverb is a recording of how a real space (or a plate, or a
spring) answers one click, and everything you play sounds as if it were in there.
These come with Descant:

| Name | What it is |
|---|---|
| `hall` | a concert hall, 2.1 s |

Any sound in your samples folder works too, and one of yours wins over one of
these with the same name. Who made them is in [CREDITS.md](../CREDITS.md).

| Setting | Default with `from` | Glides | Meaning |
|---|---|---|---|
| `decay` | the recording's own | no | Shortens it: 100ms at least. More than its own is E403, which tells you what that is. |
| `tone` | 20000 (off) | yes | Highs above it are softer. |
| `pre` | 0ms | yes | A gap before it. |
| `mix`, `gain` | 0.3, 1 | yes | As above. |

- A recording has a fixed size: there is no `size` or `wobble` (E402), and nothing
  moves `decay` (no `over`, `every`, lfo or env).
- Another `from` or `decay` crossfades in 50 ms, also while it rings. A `decay` you
  gave stays, unless the new recording is shorter than that.
- An artificial reverb can't become a recorded one, or the other way round (E407):
  remove it first.
- Silence at the start of the file is left out, and so is what comes after 10 seconds.
  Every recording is made about as loud as the artificial reverb.
- A stereo recording takes left to left and right to right.
- A reverb keeps the recording it has when you `rescan`; name it again for the new
  one. A sound that a reverb uses can't be removed (E407).
- It rings out as the other reverb does.

### `send`: share a space

A send gives a group a copy of a voice, so that several voices share one echo
or reverb, each as much as you like. The voice itself plays on as before.

```dsc
group dub { delay d time=0.75b fb=0.6 mix=1; reverb r decay=3s mix=0.4 }
snare { send aux to=dub level=0 }
stab { send aux to=dub level=-9db }
snare.aux level=1 then wait 0.25b then snare.aux level=0    # throw one note into the echo
stab.aux level=0.8 over 8b                                # further and further away
```

| Setting | Short | Values | Default | Glides | Notes |
|---|---|---|---|---|---|
| `to` | `t` | a group, or `none` | none | no | Where it goes. A new send needs it (E405). |
| `pre` | `p` | `no yes` | no | no | `yes` takes the voice before its effects (after its gain and pan). |
| `level` | `l` | 0..8, or dB | 0.5012 (-6 dB) | yes | A sudden change up is heard at once, one down takes 5 ms or until the next note. |

- A send takes the voice after **all** its effects, wherever you write it; with
  `pre=yes` before all of them. It follows the voice's gain: `gain=0` sends nothing.
- Give the shared effects `mix=1`: the voice is heard already, and the group
  adds only the echoes.
- A group with nothing in it that something is sent to is a **return**. The first
  send starts it, so there is nothing to forget. `stop all`, `pause all` and
  `cut` leave it running (its echoes ring out, or are cut), so the next voice
  you start is heard in it again. `stop dub` by name does stop it, until `start dub`, and
  a return that is in another group stops with that one.
- A return's own lfos run while it does. One on its `gain` moves the return itself
  (on a group with members it moves theirs).
- A send may also go to a group with members; it hears it while it plays.
- What a grouped voice sends skips its own group's gain and effects.
- Up to 4 sends in a voice (E601). Sends belong to voices: groups can't send yet.
- `stop snare.aux` sends nothing until `start snare.aux`; `remove snare.aux` deletes it.
- If the group is removed or ungrouped, the send stays with `to=none` and says
  so (W110): `snare.aux to=other` points it elsewhere.

### Modulating effects

LFOs and envelopes reach effect parameters as `FX.PARAM`:

```dsc
kick { lfo sweep to=lo.cutoff depth=2 freq=8b }
kick { env fenv to=lo.cutoff depth=3 decay=100ms sustain=0 }
pad { lfo wobble to=ch.time depth=4ms freq=3s }   # a delay's time: depth in ms
```

If you remove an effect, the LFOs and envelopes that target it are
removed too (warning W102).

### Bypassing

```dsc
stop kick.dirt      # bypass and clear its memory
start kick.dirt     # back in, from a clean state
pause kick.bit      # bypass, keep its memory
resume kick.bit
remove kick.bit
```

For a `delay` or a `reverb`, `stop` and `remove` take what rings with them at
once; `pause` keeps it for `resume`.

---

## 18. Waves: oscillators

A voice can make sound as well as play it. `wave` adds an oscillator to a
voice's block (up to 8 per voice). A voice that holds only waves needs no
`from`: it is a synth. Everything a voice has applies to its waves: `gain`,
`pan`, `pitch`, `rate`, effects, lfos, envs, seqs, `trig`, `melo`, `choir`,
groups, buffers that record it, `--export`.

```dsc
voice organ {
  wave s1 shape=sine freq=220
  wave s2 shape=sine freq=a4          # a note name: 440 Hz
  wave s3 shape=saw freq=110 gain=-6db
}
start organ
organ.s2 freq=660 over 2                # glide it
organ { wave s4 shape=square pw=0.25 }  # add one later
wave organ.s5 shape=noise gain=0.2      # or by path
organ.s3 shape=tri                      # restating edits in place
organ.s2 freq=(pick(220hz, 330hz, 440hz) every 1b)   # a random frequency
```

A voice with a track and waves plays both, summed.

### Wave settings

| Setting | Short | Values | Default | Glides | Meaning |
|---|---|---|---|---|---|
| `shape` | `s` | `sine tri saw square noise` | sine | no | The waveform. Saw, square and tri are band-limited (Elliptic BLEP, after Signalsmith Audio); noise is white. Every shape but noise is silent at or above half the sample rate. |
| `freq` | `f` | 0.01..20000 Hz, `220hz`, or a note (`a3`, `c#4`, `eb2`) | 220 | yes | Pitch. Notes are 12-tone equal tempered with A4 = 440 Hz and are stored as Hz. |
| `gain` | `g` | 0..8, or dB | 1 | yes | Level. |
| `phase` | `p` | 0..1 | 0 | no | Where in the cycle a retriggered wave starts (1 is the same as 0). |
| `pw` | `w` | 0.01..0.99 | 0.5 | yes | A square's pulse width. A narrow one stays centred on 0, so it reaches further to one side: up to 2 instead of 1. |
| `retrig` | `r` | `yes no` | yes | no | `yes`: every trigger (a start, a seq step, a `trig`, a `melo` note) restarts the phase. `no`: the wave runs free. |
| `fm` | `m` | a wave of the same voice, several joined by `+` (`a+b`), or `none` | none | no | The wave(s) that phase-modulate this one (see [FM](#fm)). A noise wave ignores it. |
| `index` | `i` | 0..32 | 1 | yes | FM depth in radians: the modulator's output (its gain included) times this. `0` is the plain carrier. |
| `fb` | `b` | 0..4 | 0 | yes | Feedback: the wave modulates itself, in radians (see [FM](#fm)). |
| `ratio` | `a` | 0.01..64, or `none` | none | yes | The frequency as a multiple of the voice's note instead of an absolute `freq`; a fraction such as `3/2` is kept as typed. `none` goes back to `freq`. |
| `out` | `u` | `yes no` | yes | no | `no`: the wave is not heard (a modulator only). |

The voice's `pitch` (a ratio, `st` or `c`) and `rate` multiply every wave's
frequency: `pitch=2` or `pitch=12st` is an octave up. `melo` sets the pitch,
so a melody plays on a synth voice with no new syntax (60 is the note as
written; 72 is an octave up):

```dsc
voice bass gain=0.5 {
  wave b shape=saw freq=a1
  filter lo type=lp cutoff=500
  env amp attack=3ms decay=300ms sustain=0
  seq line 1 2 3 4 in 4 | melo bass 60 63 67 72
}
```

A wave sounds while its voice runs and keeps sounding after a track's region
ends: shape it with an `env` (a wave never stops by itself; `stop` does).
With `choir`, each instance plays every wave with its own phase and the
choir's detune.

### Modulating waves

LFOs and envelopes reach a wave's `freq`, `gain`, `pw`, `index` and `ratio`
as `NAME.PARAM`. `freq` and `ratio` move in octaves (an lfo `depth=1` is one
octave); `index` adds; an env on `gain` multiplies, as on a voice.

```dsc
organ { lfo wob to=s3.freq depth=0.05 freq=5hz }
organ { env pluck to=s1.gain decay=300ms sustain=0 }
```

If you remove a wave, the LFOs and envelopes that target it are removed too
(W102).

### FM

One wave can phase-modulate another. `fm=NAME` makes the wave NAME (of the
same voice, made earlier) the modulator of this one, the carrier; `index` is
the depth in radians. A wave used only as a modulator is not heard: `out=no`.

```dsc
voice bell { wave m ratio=3.5 out=no; wave c fm=m index=4 }
bell.c index=0 over 2        # the bell's brightness dies away
bell.c fm=none               # the carrier plays plain again
```

`ratio` puts a wave's frequency at a multiple of the voice's note, which is
220 Hz times the voice's `pitch` (so a `melo` note moves it): `ratio=1` is
`freq=220`, and `ratio=2` is an octave above whatever the voice plays. `freq`
and `ratio` are one or the other: setting one switches to it, and both in one
statement is E402 ("freq or ratio, not both"). `ratio=none` goes back to
`freq`. An lfo or env on `freq` still multiplies a ratio wave.

`ratio` is an ordinary number, so `ratio=3/2` and `ratio=(7/4)` work, and
`state` prints them as typed (`ratio=3/2`). A value that uses a plain `$variable`
is printed as its number, because the variable may not exist where the state is
replayed. `ratio=none` and `freq=` forget the text.

**Several modulators.** `fm=a+b` (no spaces around the `+`) lets two or more
waves modulate one carrier: its phase is pushed by the sum of their outputs
times its `index`, and each modulator's own `gain` sets its share.
`fm=a+b` replaces the whole set, `fm=none` clears it, and a name twice is
E402. Any wave in the set that would loop back is E412.

```dsc
voice ep { wave a ratio=1 out=no; wave b ratio=14 out=no gain=0.3; wave c fm=a+b index=2 fb=0.5 }
```

**Feedback.** `fb=` (0..4, radians, glides) makes a wave modulate itself:
its own last two samples, averaged, push its phase (as on a DX7). It is
computed before the wave's `gain`, so it doesn't change with the level. `fb=0`
is the plain wave; a sine with `fb` grows saw-like harmonics. A noise wave
ignores it. `fm=` naming the wave itself is E412: use `fb=` for feedback.
lfos and envs can target `w.fb`.

A wave can modulate several waves; chains work (`c` modulates `b` modulates
`a`). Modulators are computed before the waves they modulate. A loop (`a.fm=b`
while `b` follows `a`) is E412; `fm=` of a wave the voice doesn't have is E405.
**Removing a modulator is fine**: it drops out of its carriers' sets, and a
carrier left with none plays plain. The one exception is a wave that a
waiting line (`at`, `after`) will name in an `fm=`: removing it is E407 ("pad.c is
named by a waiting fm= line") until that line has run, or you remove the
carrier first. Changing a carrier's modulators while it sounds doesn't click:
the phase stays where it is and only the frequency's motion changes. `stop` on a modulator is fine too. With
`choir`, each instance's carrier reads its own instance of the modulator.
`state` prints a voice's waves modulators first, so it replays.

Modulation is a change of the carrier's phase by the modulator's output
(one sample late), so saw, square and tri carriers are band-limited as they
are without FM. Deep, fast modulation past the sample rate's half aliases by
nature.

### Starting, stopping, removing

```dsc
stop organ.s1      # silence it and put its phase back
start organ.s1
pause organ.s2     # silence it, keep its phase
resume organ.s2
remove organ.s3
```

In waiting lines a wave behaves like an effect: a waiting line that names a
wave is dropped (W103) if the wave is removed, and `thenif` watches wave
glides. A wave can't be added in the first part of an `at`/`after` line, and
can't be removed in a part that waits (E410), as for effects.

A voice with no track or buffer keeps at least one wave: `remove organ.s1` on
its last wave is E407; remove the voice instead, or add another wave first.

### Table waves

`wave t shape=table from "pad" slices=8 pos=0.3` plays single cycles cut from
a track (`from "name"`, or `from="name"`) or a buffer (`from name`, or
`from=name`). The source is averaged to mono and cut into `slices` equal parts
(default 1; 1..256). Each part is resampled to one cycle of `frames` samples
(a power of two, 256..4096, default 2048), has its DC removed, and is
band-limited into mip levels by FFT: level 0 keeps harmonics 1..frames/2-1 and
each level halves that. The reader picks the level for the pitch it plays
(fading into the next over the top tenth of each level's range), so no
partial passes 90 % of Nyquist.

```dsc
voice pad gain=0.35 {
  wave t shape=table from="pad" slices=8 freq=110 pos=0
}
start pad
pad.t pos=1 over 8b                     # morph through the 8 cycles
pad.t freq=880 over 4b pos=0 over 4b    # each setting has its own over
```

`pos` (`o`, 0..1, glides) moves among the cycles: 0 is the first, 1 the last,
between two it crossfades. An lfo or env can target `t.pos` (added linearly).
`freq`, `gain`, `phase`, `retrig`, `pitch`/`rate` and the voice's effects work
as on any wave. A table wave with no table, or whose pitch is at or past
Nyquist, is silent.

The table is built when the wave is made, and again when `from` is restated
(`voice.t from=BUF` re-reads a buffer as it is then), or `slices` or `frames`
change. Moving `pos`, `freq` and so on does not rebuild it. A buffer being
recorded is read as it is at that moment (what has been heard so far); a
table doesn't follow the take. A script is checked whole before it runs, so a
table can't be cut from a buffer that the same script records. Removing the
source track or buffer leaves the table playing (it owns its data); `state`
then prints comments where `from` was, and for lines that depended on that
wave.

A table cut from a buffer with nothing recorded is allowed: the wave is made
with no table and stays silent, with W109 (`b is empty: t stays silent until
from=b is restated`). Restate `voice.t from=b` after recording to build it.
This is also how a `state` that holds a buffer table replays into a new
session. A track with no frames is E402.

The tables are built with a scalar FFT, so the same script renders to the
same bits on every machine.

**Level-0 images.** Tables are read with 4-point Hermite interpolation. A
table dominated by one high harmonic, played below about 21 Hz (where level
0, with every harmonic up to frames/2-1, is in use), shows interpolation
images about 30 dB under that partial; for example a table that is a
harmonic-440 sine, read at 4 Hz, has an image at (2048-440)·4 = 6432 Hz. Rich
tables (a saw, noise, a pulse) are unaffected: measured non-harmonic floors
are -87 to -93 dB.

Errors: `from`, `slices` or `frames` on a wave that isn't `shape=table` is
E402; `shape=table` without `from` is E405; `frames` that isn't a power of two
from 256 to 4096, or `slices` outside 1..256, is E403; a table over 16 M
samples (`slices × levels × frames`) would be E403 "table too large: fewer
slices or frames" (the language's own ranges stay under it).

### Settings that need a recording

`start`, `end`, `loopstart`, `loopend`, `slices`, `slice`, `stretch`, `loop`,
`bounce`, `shift`, `window` and `resample` mean nothing to a voice of waves only. They
are accepted and kept, with W108 (`organ plays waves only: start does
nothing`). Giving the voice a `from` later (`voice organ from "x"`) makes it
play the track as well as its waves.

## 19. Buffers: recording and resampling

A **buffer** is memory that records audio. Voices can play a buffer, even
while it is still recording. Optionally, each finished take can be written
to a WAV file or turned into a track.

```dsc
buffer take from=out length=4b on main      # 4 beats of main's output
start take at 4                             # record on the next bar
voice re from take                          # a voice that plays the buffer
re { seq b 1 3 in 4 | trig }
```

### Buffer settings

| Setting | Short | Values | Default | Meaning |
|---|---|---|---|---|
| `from` | `f` | `out`, a voice, or a group | out | What gets recorded. `out` is the whole mix (before the output clamp); a voice is recorded after its effects, pan and gain; a group is its mix after effects and gain. |
| `length` | `l` | duration | 30s | Size: `30s`, `500ms`, `48000f`. `4b` (or a bare `4`) counts beats of the `on` clock, so it needs `on CLOCK`. |
| `loop` | `o` | yes/no | no | `yes`: when full, keep recording from the beginning until `stop` or `loop=no`. |
| `live` | `v` | yes/no | no | `no`: voices hear the new take only once it ends (uses twice the memory). `yes`: voices hear each frame as soon as it is written. |
| `bits` | `b` | 8, 16, 24, 32 | 32 | Stored precision; lower values are quantised with dither while recording. |
| `to` | `t` | string | none | What happens to each take when it stops. `"name.wav"` (anything with an extension or a `/`) writes a WAV file, overwriting it; a path is relative to the working directory, `~/` works, and the folder must already exist (E708). `"name"` creates or replaces a track. `""` turns output off. |

`on CLOCK` (a clock name) sets the clock that `b` lengths count on.

```dsc
buffer loopy from=kick length=2s loop=yes live=yes bits=16   # a live looping sampler of kick
start loopy
voice re2 from loopy rate=0.5 loop=forward                   # half-speed playback of it

buffer saved from=drums length=8b on main to="drums.wav"   # save each take to a file
buffer grab length=1s to="captured"                        # each take becomes track "captured"
start grab                                                 # once it ends: voice c from "captured"

pause loopy     # pause recording
resume loopy
stop loopy      # end the take (a take with to= is written now)
remove loopy
```

- A restated `length`, `live` or `bits` takes effect at the next `start`,
  which allocates fresh memory and moves the voices playing the buffer to
  it.
- When a file or track is written, a `buf` notice is printed (for example
  `buf take: wrote take.wav (0:42, 8.1 MB)`).
- Takes that are still running when you quit are written out first.
- Descant only opens an output stream, so there is no microphone or line
  input.

---

## Tunings

A **tuning** is a named set of pitches that repeat every period, with a
root. Give one to a voice (or a group) with `tuning=NAME`, and `melo` plays
its **scale degrees** instead of MIDI notes. Several tunings can sound at
once, and a tuning can glide into another, carrying the notes sounding on it.

```dsc
tuning t19 edo=19                               # 19 equal steps of the octave
tuning ji ratios="9/8 5/4 4/3 3/2 5/3 15/8"     # just intonation
tuning bp edo=13 period=3                       # Bohlen-Pierce: 13 steps of 3/1
tuning c cents="204 386 498 702 884 1088"       # the same kind of list, in cents
voice bass from "bass" tuning=t19 { seq s 1 2 3 4 in 4 | melo bass 0 3 6 -2 }
voice lead from "lead" tuning=ji
group keys tuning=ji { lead }                   # members without their own tuning use it
t19 edo=24 over 8b                              # glide: sounding notes move with it
bass tuning=none                                # back to MIDI notes (a sounding note keeps its pitch)
remove t19                                      # voices and groups that used it become untuned
```

| Setting | Short | Values | Meaning |
|---|---|---|---|
| `edo` | `e` | 1..311 | Equal steps of the period. |
| `ratios` | `q` | quoted list | One period's pitches above the root, in the order written. A bare number is a ratio (`9/8`, `1.5`); `1.5x`, `701.955c`, `7st` and `330hz` work too. |
| `cents` | `c` | quoted list | The same, where a bare number is cents. A ratio needs its `x`. |
| `period` | `p` | a pitch | The interval that repeats. Default `2` (an octave). A bare number is a ratio; `1200c`, `12st` work. |
| `root` | `r` | a pitch | Degree 0's pitch as an offset of the voice: `1` (the default) is no shift; `7st`, `3/2`, a note (`a3`) or Hz (`220hz`). A note or Hz is measured from C4: a voice that plays C4 plays degree 0 at that pitch. |

A tuning has exactly one of `edo`, `ratios` or `cents`. A first value equal to
the root (`1`, `0c`) and a last value equal to the period are dropped, since
the root is implied and the period is where the next one starts; at most 311
values. Degrees count from 0; a fractional degree is linear in cents between
its neighbours. Hz values are a ratio to the root's frequency, so a list in
Hz needs `root=220hz` or `root=a3`.

Restating a tuning with other values replaces its pitches; with `over D` it
glides. `D` counts beats of `main` (a tuning has no clock): `8b` or a bare `8`;
`500ms` and `2s` are time. A curve may follow (`t19 edo=24 over 30s smooth`,
section 12). `then` waits for it. Settings without a source
change keep the pitches (`t19 root=a2`). A voice whose tuning changes keeps
its sounding pitch until its next `melo` note. `wave freq=` notes and `comb
freq=` stay 12-EDO; a wave on a tuned voice follows the voice's pitch.

---

## Visuals

A **vis** is a picture on the screen. It is made from the images folder, as a
voice is made from a track, and takes the same actions.

```dsc
images from "~/pics"              # the images folder (or: dsc --images ~/pics)
images                            # list what is in it
vis logo from "logo"              # ~/pics/logo.png: a standalone image
vis sky from "space" on c in 8    # ~/pics/space/: a collection
start sky                         # Ctrl-V shows it
start kick sky                    # with a voice
wait 4 then stop sky
remove sky
```

- **Images** are PNG or JPEG files. One directly in the folder is standalone,
  named without its extension. A folder in it that holds images is a
  collection, named by its path (`"space/nebulae"`), in name order. If both
  have the same name, the collection is used (W112).
- There is no images folder until you name one. A relative path starts in the
  working directory. Naming another leaves the vis objects there are alone.
- **Ctrl-V** gives the window to the visuals, all but the last row, which stays
  the prompt. What is printed meanwhile is there when you go back with Ctrl-V.
  Errors and warnings show above the prompt for 4 seconds.
- If several are on, the one started last is seen. When it stops, the one before
  it is. With none the screen is black.
- Without a [morph](#morph) a vis is a still picture, the first of its
  collection, so `pause` and `resume` make no visible difference.
- `NAME from "other"`, `NAME on c`, `NAME mode=ascii` change one in place.
- Everything can wait (`then`, `at`, scripts) but `images from` (E410).
- `--agent`, the web UI and `--export` take the same lines and draw nothing.

| Setting | Short | Values | Default | Notes |
|---|---|---|---|---|
| `mode` | `m` | `half`, `ascii` | `half` | Half blocks (two pixels a character) or characters. |
| `color` | `c` | `yes`, `no` | `yes` | ASCII only: characters in the picture's colors. |

### Morph

`morph` makes the images of a collection turn into each other, in order and
round again, on the beats of the clock the vis is on.

```dsc
morph sky                                       # a change every period that takes 1b
morph sky every=2b over=1b                      # a change every 2 beats that takes 1
morph sky every=2b over=1b pattern=wipe glitch=0.3
morph sky glitch=0.8                            # changes only that
remove sky.morph                                # stays on the image that shows
```

- `every` is when a change comes, `over` how long it takes, in beats (`2b`) or
  periods of the vis (`1`, by its `in`). `over` is at most `every` (E403); a
  shorter `every` or `in` shortens it. They are settings, unlike in a random value:
  `every 2b` is E201, and so is a glide (`glitch=1 over 4b`).
- Changes come on multiples of `every`, so on the beat, whenever the vis was
  started. `start` begins with the first image, which stays until the next
  multiple.
- `pause` holds the picture, also halfway through a change. `resume` finishes
  that change, then goes on with the next multiple of `every`.
- A new `every`, `in` or clock goes on from the image that shows. Pausing the
  clock holds the picture; stopping and starting it begins again.
- A vis under another one goes on, unseen.
- A standalone image has nothing to turn into (E402).

| Setting | Short | Values | Default | Notes |
|---|---|---|---|---|
| `every` | `e` | beats or periods, above 0 | `1` | A change on each multiple of it. |
| `over` | `o` | beats or periods, up to `every` | `1b` | How long a change takes; 0 is instant. |
| `preset` | `p` | `instant`, `gradual`, `smooth`, `log`, `exp`, `wipe`, `dissolve`, `stutter`, `glitch`, `scramble` | `smooth` | Sets the ones below at once (`instant`: `over=0` too). What else the line names goes on top. |
| `curve` | `c` | `linear`, `ease`, `log`, `exp` | `ease` | How a change moves through its length. |
| `pattern` | `t` | `fade`, `wipe`, `iris`, `clock`, `blinds`, `dissolve`, `pixelate` | `fade` | Where in the picture it comes first. |
| `scatter` | `s` | 0 to 1 | 0 | Parts of the picture change at different times. |
| `stutter` | `u` | 0 to 1 | 0 | The change goes in jerks, on parts of the beat. |
| `glitch` | `g` | 0 to 1 | 0 | Blocks and colors slip during a change. |
| `scramble` | `r` | 0 to 1 | 0 | Random characters during a change. |

---

## 20. Variables: `let`

```dsc
let bpm = 96
let tempo = 96b
let half = ($bpm / 2)
let fade = 250ms
clock main $tempo
clock main ($bpm * 2)b
kick gain=($half / 100)
kick gain=0 over $fade
```

- A value can be a number, a clock rate, a duration, a pitch (`3st`), a word
  (`let s = saw`, then `shape=$s`) or a text (`let t = "0 200 400"`, then
  `cents=$t`). Use it as `$name`; numbers also go in an expression `( )` with
  `+ - * /`. A word or text where a number is needed is E402.
- `let x = roll(1, 4)` or `let s = pick(saw, tri)` draws once
  ([Random values](#random-values)). Everything set from `$x` gets the same value.
- Variables are replaced when a line is read, so objects store plain
  numbers, and `state` shows those numbers. For a rolled variable it also shows
  the recipe (`cutoff=1350 = ($x * 500)`) and the `let` line.
- Variables last for the whole session. `let` again changes one for the lines
  after it; what was set from it before stays as it is.
- Write `$tempo` with the unit inside the variable, or `($bpm)b`. The old
  `b$bpm` form doesn't work.

---

## 21. Scripts: `source`, `check`, `--script`

A script is a text file of statements, saved as `NAME.dsc` in the
sources folder (default `sources/`, or set it with `--sources`). Older
scripts named `NAME.blast` (Descant was called BLAST) still work; if both
exist, `NAME.dsc` runs.

```dsc
# sources/groove.dsc
clock main 124b
voice kick from "kick"
kick { seq pat 1 2 3 4 in 4 | trig }
voice hat from "shaker" gain=0.4
hat { seq off 1.5 2.5 3.5 4.5%40 in 4 | trig }
group drums { kick; hat }
```

| Command | Does |
|---|---|
| `source groove` | Run `sources/groove.dsc`. |
| `source "path/to/file.dsc"` | Run a file by path (quoted). |
| `source groove read` | Print the file without running it. |
| `source groove history` | Add the file's statements to your history (Up arrow) without running them, so you can step through and fire them one at a time. Prints `history: 6 statements from groove.dsc`. |
| `source groove stop` | Cancel a running timed script: its unsent lines and waiting entries go; nothing is stopped. |
| `end groove` | End a running timed script as its own `end` would (stops what it started). |
| `check groove` | Check the whole file against the current session; nothing changes. Prints `ok` or every error. |
| `dsc --script groove` | Run it at startup, before the prompt. |

How a script runs:

1. **The whole script is checked first**, against a copy of the session.
   Every error is reported, with the file, line and column, and if there
   is any error nothing is applied.
2. Then the lines apply in order, each as its own batch. So a script can
   use `at` / `after` to schedule things.
3. Scripts can `source` other scripts, up to 16 deep. Cycles are refused
   (E702).

### Timed scripts: `wait` and `end`

A line of a script that is just `wait D [by CLOCK]` is a **lone wait**. In a
script a newline is not `then`: the lines run together until the next wait,
and the lines after it run D later. Waits add up (the script has a cursor).
A bare number is beats of `main`, `by CLOCK` counts another clock, and
`500ms`, `2s` are clock time at that clock's rate.

```dsc
# sources/build.dsc
start kick
wait 16
start hat
wait 16 by main
drums gain=0 over 8 then end
```

- A script with a lone `wait` or an `end` **runs in the background**: the first
  segment runs at once and the prompt comes back. Each later segment is counted
  from the frame the previous one actually fired, so waits add up without drift;
  a paused clock delays everything after it.
- The runner sends at most two segments beyond the one that sounds. A wait
  shorter than the command thread's round trip (a few ms) arrives late and fires
  at once.
- **`end`** stops everything the script started with `start` (that still
  exists) and cancels its remaining lines; the session stays open. Lines after a
  written `end` never run. `end` can close a chain (`... then end`).
  `end after D` (a line of its own) means `wait D`, then `end`.
- Without a written `end`, a script **ends implicitly** when its last segment
  fires: it leaves the list and stops nothing.
- At the prompt, `end` alone is E206; `end NAME` and `source NAME stop` are
  prompt-only (E201 in a script). `end` is a reserved word.
- A line of a later segment that no longer works when its turn comes (it names
  something you removed) is skipped with W107; the rest of the segment runs. If
  the clock a wait counts on is removed, the script is cancelled.
- Up to 8 scripts run at once (E601 beyond). After a cancel, `state` shows the
  changes of the lines that ran.
- `state` and `state to NAME` after a `wait` answer when their turn comes, with
  what the lines before them did. A name that won't exist by then is an error
  before the script starts, and a line that is cancelled writes nothing.
- Lines after a `wait` may create and remove objects (see §14); a later line
  of the same script may name them. `source NAME stop` drops what has not run
  yet: what it would have created is forgotten, what it would have removed stays.
- A script with no lone wait and no `end` runs exactly as described above.

```text
src/broken.dsc:1:16: E301 unknown track 'nope'
```

### Saving the session as a script

```dsc
state to snapshot      # writes sources/snapshot.dsc
source snapshot        # rebuilds it later (on a fresh session)
```

---

## 22. Queries: `state`, `help`, `clear`, `quit`

| Command | Does |
|---|---|
| `state` | Print the whole session as a script. |
| `state kick` / `state drums` / `state take` | Print one object (with what it owns). |
| `state to NAME` | Write the session to `sources/NAME.dsc`. |
| `help` | List the kinds, actions and script words. |
| `help KIND` / `help ACTION` / `help WORD` | One page: `help voice`, `help seq`, `help lfo`, `help start`, `help source`. `help gain` tells you which kinds have that setting. |
| `clear` | Clear the terminal window. |
| `quit` | Leave Descant. Ctrl-C twice on an empty prompt does the same. |

While timed scripts run, `state` ends with a comment line, `# scripts: demo  line 12, next wait 4 by main; ...`.

`state` output is valid input. It leaves out defaults and any `on` that
just follows the parent. The order is: clocks, buffers, groups with everything
in them, ungrouped voices, then each owner's processes and effects.

```text
> state
clock main 124b
group drums {
  voice kick from "kick"
  voice hat from "shaker" gain=0.4
}
kick { seq pat 1 2 3 4 }
hat { seq off 1.5 2.5 3.5 4.5%40 }
```

---

## 23. History

- Every line you run is saved, and survives restarts. A multi-line block
  is saved as one entry. Empty lines and immediate repeats aren't saved.
- The history file is `$XDG_STATE_HOME/descant/history`, or
  `~/.local/state/descant/history` if `XDG_STATE_HOME` isn't set. It keeps
  the last 1000 entries, one per line (multi-line entries are stored with
  `\n` escapes). To see your full history outside Descant:

  ```sh
  cat ~/.local/state/descant/history
  tail -n 50 ~/.local/state/descant/history
  ```

- Inside Descant, press **Up/Down** to browse, and **Ctrl-R** to search (see
  [the prompt](#2-the-prompt-keys-history-completion)).
- `source NAME history` loads a script's statements into history without
  running them, which is handy for a prepared set you want to play line
  by line.
- `--agent` mode has no history.

Descant has no command that prints the history inside the session; use Ctrl-R
or the file above.

---

## 24. Errors and warnings

Errors are reported as `[file:]line:col: CODE message (suggestion)`.

| Code | Meaning |
|---|---|
| E101 | Unclosed string |
| E102 | Bad number |
| E104 | Unexpected character (e.g. `$` not followed by a name) |
| E105 | `&` is now `and`; `&&` is now `then` |
| E201 | Unexpected token |
| E202 | Block never closed / file ends mid-statement |
| E203 | `\|` without a receiver |
| E204 | `at`/`after`/`then`/`thenif`/`wait` inside a block |
| E205 | `=` without a value |
| E206 | `end`: no script is running, or name the script (`end demo`) |
| E207 | export: the script ends at once (add a wait, `end after`, or `--length`), or a `reroll` repeats for ever (add an `end`, or `--length`) |
| E208 | A random value can't be drawn here, or not like this: `every` on a setting that draws only once (leave it out), a time after `every` on an env or lfo setting (write `every note`), or a `roll`/`pick` in an expression, inside another one, or after `every`, `at`, `after` or `wait` (`let x = roll(1, 4)` first, then `$x`) |
| E301 | Unknown name (with a "did you mean"); also "no script 'NAME' is running" |
| E302 | Name already used by another kind; also "'kick' is still in use: a waiting line removes it" |
| E303 | Reserved word used as a name (including `and`, `then`, `thenif`, `wait`, `end`, `vis`, `morph`, `audio`, `images`, `delay`, `reverb`, `send`, `cut`, `mute`, `unmute`) |
| E304 | Ambiguous: the name is in several groups, and only one can be meant here: write `drums.stab` (for a group `verse.drums`) |
| E401 | Unknown setting (lists what the kind takes) |
| E402 | Wrong type, or a combination that isn't allowed (e.g. `over` on a setting that can't glide, `jitter` together with `late`; `roll` with other than 2 or 3 values, `pick` with other than 2 to 16; `over` or `by` in a random value without `every`; `over` after `(pick(...) every ...)` (only the range of a `roll` glides); a group in two groups or in itself; `over` on `hold=retrigger`, or from it; an lfo `freq=(pick(1b, 2hz) every note)` mixing rates and cycle lengths) |
| E403 | Out of range (also division by zero) |
| E404 | Not built yet (names the task) |
| E405 | Missing item (e.g. a voice with no track, buffer or wave: `from` on create) |
| E406 | Step outside the cycle |
| E407 | In use (e.g. removing a track a voice plays or a reverb is made from, giving an artificial reverb a `from`, the last wave of a voice with no track or buffer, or a wave that a waiting `fm=` line names) |
| E408 | Import failed |
| E409 | Clock is stopped or new; it can't glide |
| E410 | Creating or removing can't wait for a beat (`at`/`after`); or "that can't wait yet: buffers, tracks, removing an effect or a wave and moving onto a clock of its own are not staged" |
| E411 | 'x' doesn't exist yet (a waiting line creates it) |
| E412 | A wave's `fm=` would make a loop of modulators (`a.fm=b would make a loop: b already follows a`) |
| E501 | Unknown clock |
| E502 | Nothing to trigger (a top-level seq without a pipe) |
| E503 | `main` can't be removed |
| E504 | Bad receiver target |
| E601 | Limit reached |
| E602 | Command queue full |
| E701 | Source not found |
| E702 | Source cycle |
| E703 | Sources nested too deep (over 16) |
| E704 | Couldn't write a file (`state to`) |
| E708 | `to=` folder doesn't exist |
| E709 | Not enough memory for a buffer |
| W101 | The statement changes nothing ("already as stated") |
| W102 | LFOs or envelopes removed along with the effect they targeted |
| W103 | A waiting (`at`/`after`/`then`) line, or one statement of it, was dropped because what it names was removed, or would have made something follow itself or be in itself by now |
| W105 | `thenif`: a glide on the left was cut short (or an object is gone), so the rest of the line was dropped; a removal typed meanwhile says W103 instead |
| W106 | `wait D and x` does nothing joined with `and`; read as `wait D then x` |
| W107 | A timed script's line was skipped when its turn came (`script NAME line N skipped: WHY`) |
| W108 | A voice of waves only was given a setting that needs a recording (`organ plays waves only: start does nothing`) |
| W109 | A table wave was cut from a buffer with nothing recorded: it has no table (silent) until `from=BUFFER` is restated |
| W110 | A voice or group a `comp` listened to (`sidechain=`) was removed: the comp listens to its own input (`pads.c: kick is gone; it listens to its own input`). Or a group that a `send` went to: it goes nowhere until you give it another `to=` |
| W111 | A `vis` in a session without a terminal (`--agent`, the web UI): everything works but nothing is drawn. Said once |
| W112 | An image and a collection have the same name: the collection is used |
| W113 | A voice or a group was started while a group around it isn't playing, so it is silent |
| W114 | `reroll` left a value as it was, because the new one would be an error |
| W115 | `on` for a voice or group that follows another clock: its own is kept, and counts with `follow=own` |
| W116 | A voice or group put in a second group lacks something there: it can't be made again (a table wave whose track was removed) |

Examples:

```text
kick gian=0.5      -> E401 voice has no setting 'gian' (did you mean 'gain'?)
kcik gain=0.5      -> E301 unknown name 'kcik' (did you mean 'kick'?)
kick { seq x 0 1 } -> E406 step 0: counting starts at 1
seq lonely 1 3     -> E502 nothing to trigger ... (seq x 1 3 | trig kick)
remove main        -> E503 main is the session's clock and can't be removed
```

---

## 25. Quick reference

```text
STATEMENT  [kind] name [from "track"] [on clock] [in N] [k=v [over D] ...] [{ ... }] [| recv, ...] [at N | after N [by clock]]
JOIN       a and b            same instant      ;  or newline ends   # comment   \ continues
           a then b           b after a's longest glide is over, whatever happened
           a thenif b         like then; dropped if a glide of a was cut short (W105) or what a names is gone
           wait D [by clock] then b     b after D (beats of main; 500ms is clock time)

KINDS      clock   NAME RATE                     clock main 124b
           track   "NAME" from "file"            track "bass" from "~/bass.wav"
           voice   NAME from "track"|buffer      voice kick from "kick" gain=0.8
             [on CLOCK] [follow=own|group|NAME]  hat on 80b   hat follow=group   (groups too)
           group   NAME { members }              group drums { kick; hat }
           seq     NAME steps [in N]             kick { seq pat 1 2 3 4 in 4 }
           packet  NAME { seqs } | pipe          packet f { seq a 4; seq b 3 } | trig snare
           lfo     NAME to= depth= [freq=]       kick { lfo wob to=pan depth=0.5 freq=2 }
           env     NAME [attack= decay= ...]     kick { env amp decay=200ms sustain=0 }
           filter  NAME [type= cutoff= q=]       kick { filter lo cutoff=800 }
           drive   NAME [amount=]                kick { drive dirt amount=24 }
           crush   NAME [bits= down=]            kick { crush bit bits=6 }
           loud    NAME [phon= amount= max=]     pads { loud ear phon=40 }
           comp    NAME [thresh= ratio= sidechain= ...] pads { comp c sidechain=kick }
           delay   NAME [time= fb= mix= ...]     stab { delay d time=0.75b fb=0.5 }
           reverb  NAME [size= decay= mix= ...]  pads { reverb r size=0.8 decay=6s }
           reverb  NAME from "SOUND" [decay= mix= ...]   snare { reverb r from "hall" }
           send    NAME to=GROUP [level= pre=]   snare { send aux to=dub level=-9db }
           wave    NAME [shape= freq= gain= pw= fm= index= fb= ratio= out=] voice organ { wave s1 shape=saw freq=a2 }
           buffer  NAME [from= length= to=]      buffer take length=4b on main
           tuning  NAME edo=|ratios=|cents=      tuning t19 edo=19   (voice bass tuning=t19)
           vis     NAME from "image" [on CLOCK] [in N] [mode= color=]   vis sky from "space"

           morph   VIS [every= over= preset= curve= pattern= …]   morph sky every=2b over=1b
FOLDERS    audio from "DIR"   images from "DIR"   images (lists them)

PIPES      | trig [target]     | melo voice 36 43 ...

ACTIONS    start stop pause resume mute unmute   NAME... | all     cut [NAME... | all]
           remove NAME... | "track" | all        ungroup group[.member] | all     rescan

TIME       124b 500ms 24000f (clocks)   0.5 2b 1.5s 5ms 480f (durations)   5hz (lfo)
STEPS      3  2.5  1..4  4%50  2~0.05

RANDOM     roll(1, 4[, step])   pick(a, b)   (roll(1, 4) every note)   (pick(a, b) every 4b over 1b)
           reroll [NAMES] [every 5m] [over 1m]   reroll stop [NAMES]
SCRIPT     let x = 3   $x   ($x * 2)   source NAME [read|history|stop]   check NAME
           wait D [by clock]   (a line of its own: the script's cursor)   end   end after D   end NAME
QUERIES    state [path] [to NAME]   help [word]   clear   quit
KEYS       Up/Down history   Ctrl-R search   Tab complete   Ctrl-V visuals   Ctrl-C x2 quit
```
