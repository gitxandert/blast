# blast_vis

Pictures drawn in the terminal as half-block pixels or ASCII, changing from
one to the next on the beats of a clock. `blast-vis` runs on its own clock. In
blast, `vis` and `morph` do the same on a session's clocks (Ctrl-V, see
`docs/COMMANDS.md`).

```sh
cargo run --release -p blast_vis -- blast_vis/samples/space
blast-vis pics/ --every 2b --over 1b --preset wipe --curve log
blast-vis pics/ --in 8 --every 1 --over 0.5 --pattern iris --scatter 0.4 --scramble 0.6
```

`samples/` holds public-domain pictures to try it on (credits in
[`samples/CREDITS.md`](samples/CREDITS.md)).

**When** follows blast. A change comes on each multiple of `every` and takes
`over`. A bare number counts periods (`in`, 4 beats by default) and `2b`
counts beats. `over` is capped at `every`, and `over 0` is instant.

**How** is a curve, a pattern and four disorders, all independent:

| Setting | Values |
|---|---|
| `curve` | `linear`, `ease`, `log` (most of the way at once, then settling), `exp` (creeping, then rushing in) |
| `pattern` | `fade`, `wipe`, `iris`, `clock`, `blinds`, `dissolve`, `pixelate` |
| `scatter` 0–1 | cells change at different times: blotches, then speckle |
| `stutter` 0–1 | progress jumps on 32nds; at 1 a coin flip between the pictures |
| `glitch` 0–1 | torn rows, stray cells, grain, worst halfway |
| `scramble` 0–1 | changing cells show random glyphs (ASCII) or block shapes (half-block) |

Presets set them (and `over 0` for `instant`): instant, gradual, smooth,
log, exp, wipe, dissolve, stutter, glitch, scramble. Everything stays
editable. While it plays, `,` and `.` pick a setting. `=` opens an entry on
the status line: type any value the setting takes (`2b`, `0.35`, `clock`)
and Enter sets it. A value the setting refuses gets the reason and stays
open to fix, and Esc gives up. `-` and `+` step the setting, and 1-9 and 0
pick a preset. `blast-vis --help` lists every option and key. The status
line shows the clock (play/pause, stop, bpm, tap tempo, nudging the beat by
a 16th to line up with music by ear) and every setting.

## Design

A frame is a function of a beat position, with no state carried between
frames. Every random-looking effect is stateless noise seeded by the morph
and the 16th note, so the same beat always draws the same frame.

- `picture`: PNG/JPEG to 8-bit RGB (`png`, `zune-jpeg`), alpha over black.
- `pixels`: a picture fitted to the half-block grid (one pixel per column,
  two per row, so about square), letterboxed. Shrinking averages, enlarging
  is bilinear.
- `morph`: `Morph { curve, pattern, disorder }` and `Morph::blend`. A
  pattern gives each cell a start time within the morph; scatter mixes noise
  into it. Stutter warps progress, glitch damages pixels, and scramble marks
  cells for the renderer. Every disorder is 0 at a morph's ends.
- `preset`: the named morphs.
- `render`: pixels to text. Half-block (`▀`, truecolor foreground and
  background) or an ASCII brightness ramp, optionally colored, plus
  scramble glyphs. Rows are
  placed with absolute cursor moves, so a frame can go anywhere on the
  screen.
- `show`: `Dur` (periods or beats), `Timing` (`in`, `every`, `over`), and
  `Show::at(beat)`, which says what to draw.
- `stage`: pictures fitted once per screen size; `Stage::draw(show, beat,
  area, out)` appends a frame to a `String`.
- `clock`: the standalone clock (blast's verbs: start, stop, pause, resume,
  tempo changes without a jump) and tap tempo.
