# Phrasebook

Techniques you already know by name, written in Descant. Use it to turn a
request ("a dubby reese under a half-time beat") into lines: pick the
techniques, paste their blocks, then change the settings named under *Turn*.
[COMMANDS.md](COMMANDS.md) has every setting; `dsc --card` is the short version.

**Conventions**

- Every block runs as it is, unless it has a *Needs* line (voices made by an
  earlier entry) or a *Samples* line (audio files of your own; use your names).
- Melodic voices have their waves at `c4`, so `melo` numbers are ordinary MIDI
  notes: 36 is C2, 60 is C4. They reach 48 semitones either way (12 to 108).
  A wave with `ratio=` sits at A3 instead, so its notes sound 3 semitones
  lower than their numbers.
- Beats count from 1, and a cycle is 4 beats unless `in` says otherwise.
- A voice is silent until `start`. Actions and settings take several names at
  once: `start kick bass`, `kick bass gain=0 over 4b`. `v1..v8` is eight names.
- **Group what moves together**: `group drums { kick; snare; hat }`. Then one
  line does it all: `start drums`, `drums gain=0 over 4b`, `stop drums`, and an
  effect in the group's block works on the whole mix. A voice in a group sounds
  only while the group plays. A voice can be in several groups: each plays its own,
  at its own tempo and through its own effects. `stab` is then all of them, `dub.stab` one.
  A group can hold groups: `group song { drums; bass; harmony }`, then `start song`,
  `song gain=0 over 4b`. A group can be in several too: `group verse on 124b { drums }`,
  `group chorus on 140b { drums }`; `drums` is then both, `chorus.drums` one.
- A rhythm keeps to the bars of its clock wherever you start it. Start on a bar
  and it's where you expect; a phrase longer than a bar may need `rot=` to
  begin with your section ([where a seq comes in](COMMANDS.md#controlling-a-seq)).
- Voices add up. With five or more playing, keep each around `gain=0.2` to
  `0.5`; a kick can be louder.
- To change something that's playing, restate only that setting
  (`reese.lo cutoff=900 over 8b`). The *Turn* lines leave the voice's name out:
  under Synth kick, `amp decay=700ms` means `kick.amp decay=700ms`.

**Contents:** [Drum sounds](#drum-sounds) · [Drum patterns](#drum-patterns) ·
[Bass](#bass) · [Harmony](#harmony) · [Tone](#tone) · [Movement](#movement) ·
[Space](#space) · [Samples](#samples) · [Form](#form) · [Not possible yet](#not-possible-yet)

---

## Drum sounds

### Synth kick

A sine that falls quickly in pitch: a thump with a click at the front.

```dsc
voice kick gain=0.8 {
  wave body shape=sine freq=50
  env amp attack=1ms decay=350ms sustain=0
  env drop to=pitch depth=30 decay=60ms sustain=0
  seq pat 1 2 3 4 | trig
}
start kick
```

*Turn:* longer and boomier, `amp decay=700ms`; clickier, `drop depth=45`;
softer, `drop depth=15`; harder, add `drive hard amount=12 gain=0.6`.

### Noise snare

A short noise burst over a small drum tone.

```dsc
voice snare gain=0.5 {
  wave body shape=tri freq=185
  wave rattle shape=noise gain=0.5
  filter hi type=hp cutoff=150
  env amp attack=1ms decay=220ms sustain=0
  env thud to=body.gain decay=90ms sustain=0
  seq pat 2 4 | trig
}
start snare
```

*Turn:* tighter, `amp decay=120ms`; more crack, `rattle gain=0.8`; fatter,
`body freq=150`; thin and electronic, `hi cutoff=600`.

### Hats, closed and open

High noise. The two differ only in how long they ring.

```dsc
voice hat gain=0.2 {
  wave n shape=noise
  filter hi type=hp cutoff=8000
  env amp decay=50ms sustain=0
  seq pat 1..16 grid=16 | trig
}
voice openhat gain=0.18 {
  wave n shape=noise
  filter hi type=hp cutoff=7000
  env amp decay=350ms sustain=0
  seq pat 4.5 | trig
}
start hat openhat
```

*Turn:* darker, lower `hi cutoff`; more like metal, `hi q=4`; alive, make the
length random: `hat.amp decay=(roll(25ms, 90ms) every note)`.

### Clap

Three quick bursts, then a tail. The bursts are steps a few milliseconds apart.

```dsc
voice clap gain=0.6 {
  wave n shape=noise
  filter mid type=bp cutoff=1400 q=1.2
  env amp decay=180ms sustain=0
  seq pat 2 2.025 2.05 4 4.025 4.05 | trig
}
start clap
```

*Turn:* looser, spread the steps (`2 2.04 2.08`); roomier, `amp decay=350ms`;
brighter, `mid cutoff=2200`.

---

## Drum patterns

These set the rhythm of the voices under [Drum sounds](#drum-sounds), whose seq
is called `pat`; restating it replaces its steps without a restart. With your
own samples, make the voice first: `voice kick from "kick" { seq pat 1 | trig }`.

### Four on the floor

A kick on every beat, hats between. House, techno, disco, trance.

*Needs:* kick, hat

```dsc
clock main 124b
kick.pat 1 2 3 4
hat.pat 1.5 2.5 3.5 4.5 grid=4
start kick hat
```

*Turn:* 118 to 126 for house, 128 to 140 for techno and trance; add the clap or
snare on 2 and 4; drop the last kick now and then with `4%80`.

### Backbeat

Kick on 1 and 3, snare on 2 and 4. Rock, pop, funk, boom-bap.

*Needs:* kick, snare, hat

```dsc
clock main 92b
kick.pat 1 2.75 3
snare.pat 2 4
hat.pat 1 1.5 2 2.5 3 3.5 4 4.5 grid=4
start kick snare hat
```

*Turn:* busier, add kicks just before a beat (`2.75`, `4.75`); lazier, see
[Loose or rushing feel](#loose-or-rushing-feel).

### Half-time

The snare lands only on 3, so a fast tempo feels slow and heavy. Dubstep, trap.

*Needs:* kick, snare, hat

```dsc
clock main 140b
kick.pat 1 2.75%60
snare.pat 3
hat.pat 1 1.5 2 2.5 3 3.5 4 4.5 grid=4
start kick snare hat
```

*Turn:* emptier, take hats out; busier, add [hat rolls](#hat-rolls-and-ratchets).

### Broken beat, two-step

The second kick moves off the beat, so the bar skips. Drum and bass, garage.

*Needs:* kick, snare, hat

```dsc
clock main 172b
kick.pat 1 3.5
snare.pat 2 4
hat.pat 1 1.5 2 2.5 3 3.5 4 4.5 grid=4
start kick snare hat
```

*Turn:* 130 to 134 with [swing](#swing-and-shuffle) for garage; 160 to 175 for
jungle and drum and bass, with [ghost notes](#ghost-notes).

### Tresillo

Three notes, long-long-short (3+3+2). Reggaeton, dancehall, much of house.

*Needs:* kick, snare

```dsc
clock main 96b
kick.pat 1 2 3 4
snare.pat 1.75 2.5 3.75 4.5
start kick snare
```

*Turn:* the plain figure is `1 1.75 2.5` in a cycle of 2 beats, or `1 2.5 4` in a
cycle of 4. Give it to a bass or a chord as well as a drum.

### Euclidean pattern

A number of notes spread as evenly as they fit. Good for percussion that never
quite lines up.

```dsc
voice perc gain=0.4 {
  wave p shape=tri freq=420
  env amp decay=70ms sustain=0
  env drop to=pitch depth=7 decay=25ms sustain=0
  seq pat steps=5 grid=16 | trig
}
start perc
```

*Turn:* more or fewer notes, `steps=7`; another starting point, `rot=2`; drift
against the bar, an odd cycle: `perc.pat grid=12 in 3`.

### Ghost notes

Very quiet extra snares around the loud ones: the bar keeps rolling.

*Needs:* kick, snare

```dsc
clock main 165b
kick.pat 1 3.5
snare.pat 2 4
voice ghost gain=0.12 pan=0.1 {
  wave rattle shape=noise
  filter mid type=bp cutoff=1800 q=0.8
  env amp decay=60ms sustain=0
  seq pat 1.75%70 2.5%50 3.25 4.5%60 4.75%70 | trig
}
start kick snare ghost
```

*Turn:* with samples, a second voice on the same snare at `gain=0.2 rate=1.1`;
more alive, `ghost gain=(roll(0.05, 0.15) every note)`.

### Hat rolls and ratchets

Bursts of fast notes, evenly split. Trap, footwork.

*Needs:* kick, snare, hat

```dsc
clock main 142b
kick.pat 1 2.75
snare.pat 3
hat.pat 1 1.5 2 2.5 3 3.5 4 4.5 grid=4
hat { seq roll 17..24%60 grid=32 | trig }
hat { seq trip 43 44 45 46 47 48 grid=48 in 8 | trig }
start kick snare hat
```

*Turn:* the grid sets the speed: over 4 beats, 32 slots are 32nds and 24 are
sixteenth triplets. For a roll that rises, move the filter
(`hat.hi cutoff=12000 over 1b`): noise has no pitch to raise.

### Fill every few bars

A second seq with a long cycle, silent until its last beat.

*Needs:* kick, snare

```dsc
clock main 126b
kick.pat 1 2 3 4
snare.pat 2 4
snare { seq fill 15.5 15.75 16.25 16.5 16.75 in 16 | trig }
start kick snare
```

*Turn:* rarer, `in 32` with steps from 31.5; not every time, `chance=60` on
`snare.fill`.

### Swing and shuffle

The off-beats come late. There is no swing setting, so write them late: 0.5 is
straight, 0.58 a light swing, 0.67 full triplets.

*Needs:* kick, snare, hat

```dsc
clock main 118b
kick.pat 1 2 3 4
snare.pat 2 4
hat.pat 1..4 1.62..4.62 grid=4
start kick snare hat
```

*Turn:* for sixteenths, move the second and fourth of each beat: 1.25 to 1.29
and 1.75 to 1.79. Swing the other drums and the bass by the same amount.

### Loose or rushing feel

Each note lands a little off, by a different amount each time.

*Needs:* kick, snare, hat

```dsc
clock main 88b
kick.pat 1 2.75 3
snare.pat 2 4 late=25ms
hat.pat 1 1.5 2 2.5 3 3.5 4 4.5 grid=4 jitter=8ms chance=92
start kick snare hat
```

*Turn:* dragging, `late=40ms` on the snare; pushing, `early=15ms` on the hats;
always late by the same amount, write the step late (`2.04`).

### Layered drums

Two sounds on one rhythm: one gives the weight, the other the attack.

*Needs:* kick

```dsc
voice click gain=0.25 {
  wave n shape=noise
  filter hi type=hp cutoff=3000
  env amp decay=12ms sustain=0
}
kick.pat 1 2 3 4 | trig, trig click
start kick
```

*Turn:* add as many receivers as you like: `| trig, trig click, trig clap`.

### Pitched-down drums

The same sample slower: lower, longer, heavier.

*Samples:* `"snare"`

```dsc
voice low from "snare" rate=0.6 gain=0.7 {
  seq pat 2 4 | trig
}
start low
```

*Turn:* `rate=0.8` is a hint, `0.4` a different drum. `pitch=-7st` lowers it and
keeps its length. Falling over a bar: `low rate=0.4 over 4b`.

### Chopped break

A drum loop cut into equal slices and played in a new order. Slices are equal
parts, not cut where the drums fall, so trim the loop to whole bars first.

*Samples:* `"break"`, one bar of 4 beats

```dsc
clock main 160b
group chop gain=0.8 {
  voice c1 from "break" slices=8 slice=1 { seq pat 1 3.5 | trig }
  voice c3 from "break" slices=8 slice=3 { seq pat 2 4 | trig }
  voice c4 from "break" slices=8 slice=4 { seq pat 2.5 4.5%60 | trig }
  voice c6 from "break" slices=8 slice=6 { seq pat 1.5 3%70 | trig }
}
start chop
```

*Turn:* tighter, `rate=1.1` on each (higher and shorter); more pieces,
`slices=16`; a stutter, several quick steps of one slice (`4 4.25 4.5 4.75`).

---

## Bass

### Sub

A plain sine, very low: felt more than heard.

```dsc
voice sub gain=0.6 {
  wave s shape=sine freq=c4
  env amp attack=10ms sustain=1 hold=1.5b release=80ms
  seq line 1 3 | melo sub 33 36
}
start sub
```

*Turn:* keep notes between 28 and 40. Phone and laptop speakers play almost
nothing this low, however loud it is: for a line people should hear, use
[Dub bass](#dub-bass), or put this under another bass. A `drive` adds overtones,
but it comes after the voice's gain, so a quiet voice needs a bigger `amount`.

### Dub bass

Round and heavy, with enough overtones that a small speaker still plays the
line. The sub carries the weight; the quieter saw an octave up is what a phone
lets you hear. Reggae, dub, jungle, dub techno.

```dsc
clock main 140b
voice dub gain=0.4 {
  wave s shape=sine freq=c4
  wave t shape=saw freq=c5 gain=0.5
  drive warm amount=8 gain=0.7
  filter lo type=lp cutoff=700 q=1
  env amp attack=6ms decay=400ms sustain=0.75 hold=0.7b release=160ms
  env scoop to=pitch depth=-2 decay=55ms sustain=0
  seq line 1 2.5 3.5 5 7.5 8.5 in 8 | melo dub 33 33 40 36 31 33
}
start dub
```

*Turn:* leave holes, they matter as much as the notes; darker, `lo cutoff=350`;
more audible on small speakers, `t gain=0.8`; deeper, `t gain=0.2`; under a busy
mix, let the kick through: `comp duck sidechain=kick thresh=-24db ratio=2`.

### 808

A kick-like bass that rings for beats and carries the tune.

```dsc
clock main 140b
voice bass gain=0.6 {
  wave s shape=sine freq=c4
  drive warm amount=10 gain=0.7
  env amp attack=2ms decay=4b sustain=0
  env punch to=pitch depth=12 decay=40ms sustain=0
  seq line 1 2.75 4.5 in 8 | melo bass 33 33 36
}
start bass
```

*Turn:* longer, `amp decay=6b`; dirtier, `warm amount=20`; more knock,
`punch depth=24`.

### Plucked bass

A saw with a quick filter: short, round, funky.

```dsc
clock main 112b
voice bass gain=0.5 {
  wave a shape=saw freq=c4
  filter lo type=lp cutoff=250 q=1.5
  env amp attack=2ms decay=300ms sustain=0
  env snap to=lo.cutoff depth=2.5 decay=120ms sustain=0
  seq line 1 1.75 2.5 3 4.25 | melo bass 33 33 45 36 31
}
start bass
```

*Turn:* rounder, `snap depth=1`; brighter, `lo cutoff=500`; more rubbery,
`lo q=4`.

### Rolling and offbeat bass

Even notes in the gaps left by the kick. Trance, hard dance, psytrance.

*Needs:* kick

```dsc
clock main 138b
kick.pat 1 2 3 4
voice bass gain=0.45 {
  wave a shape=saw freq=c4
  filter lo type=lp cutoff=500 q=1
  env amp attack=2ms decay=110ms sustain=0
  seq line 2 3 4 6 7 8 10 11 12 14 15 16 grid=16 | melo bass 33
}
start kick bass
```

*Turn:* only the offbeats, `bass.line 1.5 2.5 3.5 4.5 grid=4` with a longer
`amp decay=250ms`; straight eighths, `1 1.5 2 2.5 3 3.5 4 4.5`.

### Reese

Two saws slightly apart, beating against each other through a slow filter.
Drum and bass, dubstep, techno.

```dsc
voice reese gain=0.4 {
  wave a shape=saw freq=55
  wave b shape=saw freq=55.6
  filter lo type=lp cutoff=400
  lfo drift to=lo.cutoff depth=1 freq=8b
}
start reese
```

*Turn:* more growl, move `b` further from `a` (56.5); darker, lower the cutoff;
wider, a third saw at 54.5 and `drive dirt amount=8`; for a tune, use `freq=c4`
and `freq=262.9`, and `melo`.

### Wobble

A filter that opens and closes in time. Change its speed as you play.

```dsc
clock main 140b
voice wob gain=0.4 {
  wave a shape=saw freq=55
  wave b shape=square freq=55.3 gain=0.6
  filter lo type=lp cutoff=500 q=3
  lfo w to=lo.cutoff depth=2 freq=0.5b
}
start wob
wait 4b then wob.w freq=1b
wait 8b then wob.w freq=0.333b
```

*Turn:* a new speed each cycle, `w freq=(pick(0.25b, 0.5b, 1b) every note)`; choppier,
`shape=square`; deeper, `depth=3`.

### Growl

FM: one wave shakes another's phase, and moving the amount makes it snarl.

```dsc
clock main 140b
voice growl gain=0.35 {
  wave m ratio=1/2 out=no
  wave c ratio=1/4 fm=m index=4
  filter lo type=lp cutoff=2500
  lfo talk to=c.index depth=3 freq=1b
  seq line 1 2.5 4 | melo growl 60 60 63
}
start growl
```

*Turn:* nastier, `c index=7`; hollow or metallic, `m ratio=3/4`; faster mouth,
`talk freq=0.5b`; rougher still, `drive dirt amount=12 gain=0.6`.

### Acid line

A saw through a resonant filter that each note opens. Vary the cutoff and leave
the notes alone.

```dsc
clock main 130b
voice acid gain=0.3 {
  wave a shape=saw freq=c4
  filter lo type=lp cutoff=350 q=10
  env amp attack=2ms decay=180ms sustain=0
  env sq to=lo.cutoff depth=2.5 decay=140ms sustain=0
  drive dirt amount=10 gain=0.6
  seq line 1..16%85 grid=16 | melo acid 33 33 45 33 36 33 43 45
}
start acid
acid.lo cutoff=1400 over 16b
```

*Turn:* squelchier, `lo q=16`; softer, `sq depth=1`; accents,
`acid gain=(pick(0.2, 0.2, 0.35) every note)`. Notes can't slide into each other yet.

---

## Harmony

### Drone

One chord that never stops and never quite repeats.

```dsc
voice drone gain=0.25 {
  wave a shape=saw freq=a1
  wave b shape=saw freq=110.4 gain=0.6
  wave c shape=tri freq=e3 gain=0.5
  filter lo type=lp cutoff=500
  lfo m1 to=lo.cutoff depth=1 freq=23s
  lfo m2 to=c.gain depth=0.3 freq=17s
}
start drone
```

*Turn:* calmer, only sines and triangles; darker, `lo cutoff=250`; fade it in,
start at `gain=0` and `drone gain=0.25 over 16b`.

### Stacked chord

One voice, one wave per note. The whole chord moves together with `melo`.

```dsc
voice pad gain=0.15 {
  wave n1 shape=saw freq=a3
  wave n2 shape=saw freq=c4
  wave n3 shape=saw freq=e4
  wave n4 shape=saw freq=g4
  filter lo type=lp cutoff=1200
  env amp attack=1b sustain=1 hold=2b release=1b
  seq s 1 5 in 8 | melo pad 60 57
}
start pad
```

*Turn:* major, raise the second note by a semitone; softer, `shape=tri` and a
longer attack. `melo` 60 plays the chord as written, 57 three semitones down.

### Chord progression

Chords of any shape: one voice per note, and one seq that feeds them all.

```dsc
clock main 100b
group keys gain=0.2 {
  voice k1 { wave w shape=tri freq=c4; env amp attack=20ms decay=3b sustain=0.2 }
  voice k2 { wave w shape=tri freq=c4; env amp attack=20ms decay=3b sustain=0.2 }
  voice k3 { wave w shape=tri freq=c4; env amp attack=20ms decay=3b sustain=0.2 }
}
seq prog 1 5 9 13 in 16 | melo k1 57 53 60 55, melo k2 60 57 64 59, melo k3 64 60 67 62
start keys prog
```

*Turn:* that's Am, F, C, G: each column is one chord. A fourth voice adds
sevenths. Keep each voice's notes close together and the chords flow.

### Chord stab

A short, filtered chord off the beat. House, dub techno, rave.

```dsc
clock main 124b
voice stab gain=0.25 {
  wave n1 shape=saw freq=a3
  wave n2 shape=saw freq=c4
  wave n3 shape=saw freq=e4
  filter lo type=lp cutoff=700 q=1.5
  env amp attack=2ms decay=220ms sustain=0
  env snap to=lo.cutoff depth=2 decay=150ms sustain=0
  seq s 1.5 2.75 4.5%60 | trig
}
start stab
```

*Turn:* duller and deeper, `lo cutoff=400`; ravey, `snap depth=4` and
`drive dirt amount=10 gain=0.6`; moving, `| melo stab 60 60 63`.

### Arpeggio

A chord one note at a time.

```dsc
clock main 122b
voice arp gain=0.3 {
  wave a shape=square freq=c4 pw=0.3
  filter lo type=lp cutoff=1800
  env amp attack=2ms decay=180ms sustain=0
  seq run 1..16 grid=16 | melo arp 57 60 64 69 72 69 64 60
}
start arp
```

*Turn:* unpredictable, `order=random` or `order=walk` after the notes; gaps,
`chance=75` on `arp.run`; against the beat, a list of 3, 5 or 7 notes.

### Pedal note

One low note that stays while the chords change above it.

*Needs:* keys

```dsc
voice pedal gain=0.3 {
  wave s shape=sine freq=a1
  wave t shape=tri freq=a2 gain=0.3
}
start pedal
```

*Turn:* pulsing instead of held, add `env amp decay=1b sustain=0.2` and
`seq p 1 2 3 4 | trig`.

### Other tunings

Notes outside the piano's twelve. `melo` then counts scale degrees from 0.

```dsc
clock main 90b
tuning just ratios="9/8 5/4 4/3 3/2 5/3 15/8"
voice lead gain=0.3 tuning=just {
  wave a shape=tri freq=c4
  env amp attack=5ms decay=1b sustain=0
  seq run 1 1.5 2 2.5 3 4 | melo lead 0 2 4 7 4 1 5
}
start lead
```

*Turn:* equal steps, `just edo=19`; no octaves, `just edo=13 period=3`; bend the
whole scale while it plays, `just edo=24 over 16b`.

---

## Tone

### Detuned unison

Many copies of one saw, slightly apart: big and shimmering. Trance, future bass.

```dsc
voice super gain=0.12 choir=6 choirmode=sim intonation=0.8 {
  wave a shape=saw freq=c4
  wave b shape=saw freq=263.4
  filter lo type=lp cutoff=5000
  env amp attack=10ms sustain=1 hold=1.5b release=300ms
  seq s 1 3 | melo super 57 60
}
start super
```

*Turn:* wilder, `intonation=0.5`; tighter, `0.95`; thicker, more waves a hertz
or so apart.

### Hollow square, moving pulse width

A square whose width drifts, so it seems like two players.

```dsc
voice hollow gain=0.25 {
  wave a shape=square freq=c4
  filter lo type=lp cutoff=2200
  lfo width to=a.pw depth=0.35 freq=3s
  env amp attack=20ms sustain=1 hold=0.8b release=150ms
  seq s 1 2 3 4 | melo hollow 57 64 60 67
}
start hollow
```

*Turn:* plain and hollow, remove the lfo; thin and reedy, `a pw=0.1`; livelier,
`width freq=0.7s`.

### FM bell

A modulator at an uneven ratio gives the clang; it dies faster than the note.

```dsc
clock main 80b
voice bell gain=0.3 {
  wave m ratio=3.5 out=no
  wave c ratio=2 fm=m index=0
  env clang to=c.index depth=5 decay=1.2s sustain=0
  env amp attack=1ms decay=3s sustain=0
  seq s 1 2.5 4 in 8 | melo bell 60 67 63
}
start bell
```

*Turn:* harsher, `clang depth=9`; glassy, `m ratio=7`; gong, `m ratio=1.4` and
`c ratio=1/2`.

### FM electric piano

A soft tone with a small metal tine at the front of each note.

```dsc
clock main 84b
voice ep gain=0.3 {
  wave body ratio=1 out=no
  wave tine ratio=14 out=no gain=0.25
  wave c ratio=1 fm=body+tine index=0.4
  env ping to=c.index depth=1.2 decay=500ms sustain=0
  env amp attack=2ms decay=2.5s sustain=0
  lfo trem to=pan depth=0.4 freq=4hz
  seq s 1 1.75 2.5 4 | melo ep 60 67 63 70
}
start ep
```

*Turn:* barkier, `ping depth=2.5`; softer, `tine gain=0.1`; for chords, one
voice per note as in [Chord progression](#chord-progression).

### Organ

Sines at whole multiples of the note, like drawbars.

```dsc
clock main 100b
voice organ gain=0.2 {
  wave d1 ratio=1/2 shape=sine
  wave d2 ratio=1 shape=sine
  wave d3 ratio=3/2 shape=sine gain=0.6
  wave d4 ratio=2 shape=sine gain=0.5
  wave d5 ratio=4 shape=sine gain=0.25
  lfo spin to=pitch depth=15c freq=6hz
  env amp attack=5ms sustain=1 hold=0.9b release=30ms
  seq s 1 2 3 4 | melo organ 60 63 67 65
}
start organ
```

*Turn:* brighter, raise `d5`; jazzier, only `d1 d2 d3`; dirtier, `drive tube
amount=10 gain=0.7`; slow speaker, `spin freq=1hz`.

### Pluck

Bright at the front, then dark and gone, like a string.

```dsc
clock main 110b
voice pluck gain=0.35 {
  wave a shape=saw freq=c4
  wave b shape=square freq=c4 gain=0.4
  filter lo type=lp cutoff=300 q=1
  env amp attack=1ms decay=450ms sustain=0
  env snap to=lo.cutoff depth=4 decay=200ms sustain=0
  seq s 1 1.75 2.5 3.25 4 | melo pluck 57 64 60 67 69
}
start pluck
```

*Turn:* muted, `amp decay=150ms`; harp-like, `amp decay=1.5s`; no two alike,
`snap depth=(roll(2.5, 4.5) every note)`.

### Wavetable pad

Single cycles cut from any recording, blended slowly from one to the next.

*Samples:* `"pad"`, a few seconds of a sound that changes

```dsc
voice glass gain=0.25 {
  wave t shape=table from="pad" slices=256 freq=a2
  wave u shape=table from="pad" slices=256 freq=110.5
  filter lo type=lp cutoff=3000
  lfo scan to=t.pos depth=0.5 offset=0.5 freq=16b
}
start glass
```

*Turn:* each slice is squeezed into one cycle, so its length sets the tone: about
20 ms (6 s in 256) is full and warm, much longer turns thin and noisy, and the
filter may then remove nearly all of it. Restless, `scan freq=2b`; rougher,
`lo cutoff=9000`.

### Vowel

Two narrow bands, placed where a mouth would put them. An approximation: the
bands sit on two voices, since effects on one voice run one after the other.

```dsc
clock main 100b
group vox gain=0.6 {
  voice f1 { wave a shape=saw freq=a2; filter b type=bp cutoff=700 q=8 }
  voice f2 gain=0.7 { wave a shape=saw freq=a2; filter b type=bp cutoff=1100 q=10 }
}
start vox
wait 2b then vox.f1.b cutoff=300 over 1b and vox.f2.b cutoff=2300 over 1b
wait 5b then vox.f1.b cutoff=300 over 1b and vox.f2.b cutoff=870 over 1b
```

*Turn:* ah 700 and 1100, ee 300 and 2300, oh 500 and 850, oo 300 and 870.
Narrower, raise `q`.

### Bit-crushed lo-fi

Fewer bits and a lower sample rate: gritty, small, old.

```dsc
clock main 85b
voice keys8 gain=0.35 {
  wave a shape=tri freq=c4
  env amp attack=2ms decay=700ms sustain=0
  crush bit bits=5 down=8 mix=0.8
  filter lo type=lp cutoff=3500
  seq s 1 2.5 3 4.5 | melo keys8 57 60 64 67
}
start keys8
```

*Turn:* subtler, `bits=10 down=3`; wrecked, `bits=3 down=20`; on a whole group,
put the `crush` in the group's block.

### Tape-like drive

Gentle saturation, dulled highs and a pitch that wanders a little.

```dsc
clock main 85b
voice tape gain=0.35 {
  wave a shape=tri freq=a2
  wave b shape=saw freq=e3 gain=0.3
  drive warm amount=9 gain=0.6
  filter lo type=lp cutoff=2800
  lfo wow to=pitch depth=12c freq=1.7s
  lfo flutter to=pitch depth=4c freq=7hz
  env amp attack=10ms decay=2b sustain=0.3
  seq s 1 3 | trig
}
start tape
```

*Turn:* worn out, `wow depth=40c`; just warmer, keep only the drive and filter.

### Noise bed and crackle

Hiss that breathes, and the ticks of a dusty record.

```dsc
voice hiss gain=0.03 {
  wave n shape=noise
  filter lo type=lp cutoff=5000
  lfo air to=gain depth=0.01 freq=9s
}
voice crackle gain=(roll(0.02, 0.25) every note) pan=(roll(-0.7, 0.7) every note) {
  wave n shape=noise
  filter hi type=hp cutoff=2500
  env amp decay=3ms sustain=0
  seq dust 1..64%18 grid=64 jitter=0.05 | trig
}
start hiss crackle
```

*Turn:* dustier, `%35`; rain, `crackle.amp decay=12ms` and `%60`; sea,
`hiss.air depth=0.03`.

---

## Movement

### Filter sweep

The filter opens over many bars.

*Needs:* stab

```dsc
stab.lo cutoff=250
start stab
stab.lo cutoff=5000 over 16b exp
```

*Turn:* `log` moves early and `exp` late; back and forth without end, an lfo:
`stab { lfo sweep to=lo.cutoff depth=2 freq=16b }`.

### Tremolo

The level rises and falls quickly.

```dsc
voice trem gain=0.2 {
  wave a shape=tri freq=a3
  wave b shape=tri freq=e4 gain=0.7
  lfo t to=gain depth=0.12 freq=5hz
}
start trem
```

*Turn:* the depth counts in the gain's own units, so keep it at or under the
voice's gain; in time with the beat, `freq=0.25b`; choppy, `shape=square`.

### Vibrato

The pitch wavers.

```dsc
voice lead gain=0.25 {
  wave a shape=saw freq=c4
  filter lo type=lp cutoff=2000
  lfo vib to=pitch depth=35c freq=5.5hz
  env amp attack=40ms sustain=1 hold=1.7b release=200ms
  seq s 1 3 | melo lead 64 67
}
start lead
```

*Turn:* shy, `depth=12c`; dramatic, `depth=80c`; slowly arriving,
`vib depth=0` and then `lead.vib depth=50c over 4b`.

### Auto-pan

The sound walks from side to side.

*Needs:* arp

```dsc
arp { lfo walk to=pan depth=0.8 freq=2b }
start arp
```

*Turn:* slower, `freq=8b`; jumping, `shape=square`; a new place for every note,
no lfo but `arp pan=(roll(-0.8, 0.8) every note)`.

### Slow drift

Several slow lfos with lengths that don't divide into each other, so the sound
never comes back to the same place.

*Needs:* pad

```dsc
pad {
  lfo d1 to=lo.cutoff depth=1.2 freq=13b
  lfo d2 to=pan depth=0.4 freq=9b
  lfo d3 to=pitch depth=8c freq=7b
}
start pad
```

*Turn:* unpredictable instead of circling, a random value that slides:
`pad.lo cutoff=(roll(400, 2500) every 4b over 4b)`.

### Random per note

Every note is slightly different, within limits you choose.

*Needs:* pluck

```dsc
pluck gain=(roll(0.2, 0.4) every note) pan=(roll(-0.5, 0.5) every note)
pluck.lo cutoff=(roll(200, 700) every note)
pluck.amp decay=(roll(200ms, 700ms) every note)
start pluck
```

*Turn:* a few fixed choices, `(pick(200ms, 700ms) every note)`; let it get wilder over time,
`pluck.lo cutoff=(roll(200, 4000) every note) over 32b`.

### Sidechain pump

Everything but the kick dips on each kick and swells back. House, trance.

*Needs:* kick, pad

```dsc
clock main 124b
kick.pat 1 2 3 4
pad { comp pump sidechain=kick thresh=-30db ratio=8 attack=2ms release=180ms }
start kick pad
```

*Turn:* deeper, a lower `thresh`; slower swell, `release=300ms`; put it on a
group to pump everything in it; for a pump without a heard kick, key it from a
voice at `gain=0` with `tap=pre`.

### Ducking under a voice

Music steps back while someone speaks or sings, then returns.

*Needs:* pad
*Samples:* `"vocal"`

```dsc
voice vocal from "vocal" gain=0.8
pad { comp duck sidechain=vocal thresh=-35db ratio=3 attack=30ms release=600ms }
start pad
start vocal at 4
```

*Turn:* gentler, `ratio=2`; quicker return, `release=250ms`.

### Trance gate

A held chord chopped into a rhythm.

```dsc
clock main 136b
voice gate gain=0.15 {
  wave n1 shape=saw freq=a3
  wave n2 shape=saw freq=c4
  wave n3 shape=saw freq=e4
  wave n4 shape=saw freq=441.5
  filter lo type=lp cutoff=3000
  env chop attack=3ms sustain=1 hold=0.15b release=20ms
  seq g 1 2 4 5 7 8 10 11 13 14 16 grid=16 | trig
}
start gate
```

*Turn:* longer pieces, `chop hold=0.22b`; even chopping of anything, a square
lfo on `gain`; soften the edges with `release=80ms`.

---

## Space

Echoes and reverb. They ring out after `stop`; `cut` silences them at once.

### Dub echo

Echoes that feed on themselves, each one duller than the last.

*Needs:* stab

```dsc
stab { delay echo time=0.75b fb=0.6 tone=2500 mix=0.4 }
start stab
wait 8b then stab.echo fb=0.88 over 4b then stab.echo fb=0.5 over 2b
```

*Turn:* tighter, `echo time=0.5b`; darker, `echo tone=1200`; endless, `echo fb=0.95`
(not for long: it piles up). The last line is the hand on the feedback knob: up
to let it build, then down again.

### Ping-pong echo

Echoes that jump from left to right.

*Needs:* arp

```dsc
arp { delay pp time=0.75b fb=0.5 pingpong=yes mix=0.35 }
start arp
```

*Turn:* quicker, `pp time=0.25b`; only a hint, `pp mix=0.15`. It needs a stereo
output; in mono it is a plain echo.

### Slapback

One quick repeat: a sound against a wall.

*Needs:* snare

```dsc
snare { delay slap time=95ms fb=0 mix=0.35 }
start snare
```

*Turn:* a doubled sound, `slap time=35ms`; a bigger wall, `slap time=140ms`;
rattling, `slap fb=0.4`.

### Small room

The sound stays close and stops being dry.

*Needs:* snare

```dsc
snare { reverb room size=0.15 decay=400ms wobble=0 pre=0 mix=0.25 }
start snare
```

*Turn:* tiled, `room tone=14000`; a big 80s snare, `room size=0.6 decay=1.5s mix=0.45`.
For a whole kit, put it in the block of the kit's group.

### Ambient wash

A few notes that turn into a cloud.

```dsc
clock main 70b
voice swell gain=0.5 {
  wave a shape=tri freq=c4 gain=0.5
  wave b shape=saw freq=c4 gain=0.15
  filter lo type=lp cutoff=1500
  env amp attack=0.5b decay=2b sustain=0
  seq s 1 3 6 in 8 | melo swell 57 64 71
  reverb wash size=0.9 decay=12s mix=0.6
}
start swell
```

*Turn:* let it bloom, `wash decay=30s over 16b`; only the cloud, `wash mix=1`;
thicker, `wash wobble=0.8`; brighter, `wash tone=12000`.

### Recorded hall

A real concert hall, from a recording that comes with Descant.

*Needs:* ep

```dsc
ep { reverb hall from "hall" mix=0.35 }
start ep
```

*Turn:* closer, `hall mix=0.15`; shorter, `hall decay=800ms`; a gap that keeps the
notes clear, `hall pre=40ms`. `from` also takes any sound in your samples folder,
such as a clap you recorded in a stairwell.

### Shared space

One echo and reverb for several voices, so they sound as if they're in one
place. A `send` sets how much of each goes there.

*Needs:* snare, stab

```dsc
group dub { delay echo time=0.75b fb=0.5 mix=1; reverb r size=0.8 decay=3s mix=0.4 }
snare { send aux to=dub level=-14db }
stab { send aux to=dub level=-6db }
start snare stab
```

*Turn:* further away, `stab.aux level=0db`; and moving there, `stab.aux level=0db over 16b`;
one place, no echo, a group with only `reverb r mix=1`. Leave kick and bass out of it.
A send takes the voice alone: its own group's gain and effects don't count, so a voice turned
down by its group still sends at full level. Turn the voice or the send down instead, or put
the reverb in that group's block.
An echo's or reverb's `mix=1` belongs in such a group: the voices are heard already.

### Throw

One note goes into the echo, and the rest stay dry.

*Needs:* snare

```dsc
group dub { delay echo time=0.75b fb=0.65 tone=3000 mix=1 }
snare { send aux to=dub level=0 }
start snare
wait 6.75b then snare.aux level=1 then wait 0.5b then snare.aux level=0
```

*Turn:* open it just before the note and close it just after. By chance, about one
note in four: `snare.aux level=(pick(0, 0, 0, 1) every note)`.

### Chorus

A copy that drifts a little against the sound: wider and softer.

*Needs:* pad

```dsc
pad {
  delay cho time=15ms fb=0 mix=0.5
  lfo drift to=cho.time depth=4ms freq=3s
}
start pad
```

*Turn:* deeper, `drift depth=8`; seasick, `drift freq=0.8s`; lighter, `cho mix=0.3`.

### Flanger

The same with a very short time and feedback: a jet passing over.

*Needs:* reese

```dsc
reese {
  delay jet time=3ms fb=0.7 tone=20000 mix=0.5
  lfo pass to=jet.time depth=2ms freq=8b
}
start reese
```

*Turn:* more metal, `jet fb=0.9`; slower, `pass freq=32b`; gentle, `jet fb=0.3`.

---

## Samples

Each of these starts from a file of your own.

### Reverse

*Samples:* `"snare"`

```dsc
clock main 120b
voice back from "snare" rate=-1 {
  seq pat 3.5 in 8 | trig
}
start back
```

*Turn:* it swells into the beat it ends on, so start it early by its own length:
a sample of 0.75 s is 1.5 beats at 120, so from 3.5 it lands on 5.

### Time-stretch

The same pitch, another speed. Extreme settings are an effect of their own.

*Samples:* `"loop"`

```dsc
voice slow from "loop" stretch=0.5 loop=forward gain=0.6
start slow
```

*Turn:* to fit a loop to the tempo, `stretch` is the new tempo divided by the
old; jungle-style grain, `stretch=0.2`; frozen, `stretch=0.0625`.

### Half speed

Slower and an octave down at once, like a record at the wrong speed.

*Samples:* `"loop"`

```dsc
voice half from "loop" rate=0.5 loop=forward gain=0.6 {
  filter lo type=lp cutoff=4000
}
start half
```

*Turn:* `rate=0.75` is a milder drop; double speed, `rate=2`; drift down while
it plays, `half rate=0.4 over 8b`.

### Stutter

A tiny piece of a sound, repeated like a stuck record.

*Samples:* `"loop"`

```dsc
clock main 120b
voice stut from "loop" loop=forward loopstart=0 loopend=1 gain=0.6
start stut
wait 4b then stut loopstart=0.25 loopend=0.28
wait 6b then stut loopstart=0 loopend=1
```

*Turn:* shorter, `loopend=0.26`; wandering, `loopstart` and `loopend` with
`over`; a rhythmic version, quick steps on one `slice`.

### One-shot as a melody

Any short sound, played as an instrument.

*Samples:* `"rim"`

```dsc
clock main 104b
voice mel from "rim" gain=0.7 {
  seq s 1 1.75 2.5 3 4.25 | melo mel 60 63 67 72 70
}
start mel
```

*Turn:* 60 is the sound as recorded. Far from 60 the sound gets grainy; pick a
sample near the notes you want.

### Resample what's playing

Record the mix, then play the recording back changed.

*Needs:* kick, arp

```dsc
clock main 120b
start kick arp
buffer take from=out length=4b on main
start take
wait 4b then stop kick arp
voice again from take rate=0.5 loop=forward { filter lo type=lp cutoff=1800 }
wait 4b then start again
```

*Turn:* record one voice instead, `from=arp`; backwards, `rate=-1`; chop it with
`slices=8` and one voice per slice.

---

## Form

How a piece moves. These entries work on this small tune, or on your own
`drums`, `bass` and `chords`:

```dsc
clock main 126b
group drums {
  voice bd gain=0.8 { wave b shape=sine freq=50; env amp attack=1ms decay=300ms sustain=0; env drop to=pitch depth=30 decay=60ms sustain=0; seq pat 1 2 3 4 | trig }
  voice sd gain=0.35 { wave n shape=noise; filter mid type=bp cutoff=1600 q=0.8; env amp decay=160ms sustain=0; seq pat 2 4 | trig }
  voice hh gain=0.15 { wave n shape=noise; filter hi type=hp cutoff=8000; env amp decay=50ms sustain=0; seq pat 1.5 2.5 3.5 4.5 | trig }
}
voice bass gain=0.4 { wave a shape=saw freq=c4; filter lo type=lp cutoff=500 q=1; env amp attack=2ms decay=250ms sustain=0; seq line 1.5 2.5 3.5 4.5 | melo bass 33 33 36 31 }
group chords gain=0.6 {
  voice ch { wave n1 shape=saw freq=a3 gain=0.2; wave n2 shape=saw freq=c4 gain=0.2; wave n3 shape=saw freq=e4 gain=0.2; filter lo type=lp cutoff=900; env amp attack=5ms decay=2b sustain=0.2; seq s 1 3.5 in 8 | trig }
}
start drums bass chords
```

### Build-up

A riser, a faster and faster roll, and a filter that opens, all ending
together.

*Needs:* the small tune

```dsc
voice riser gain=0 {
  wave n shape=noise
  filter up type=bp cutoff=400 q=2
}
voice roll gain=0.3 {
  wave n shape=noise
  filter mid type=bp cutoff=1800 q=1
  env amp decay=70ms sustain=0
  seq r 1 2 3 4 5 5.5 6 6.5 7 7.25 7.5 7.75 8 8.125 8.25 8.375 8.5 8.625 8.75 8.875 in 8 | trig
}
start riser roll
riser gain=0.4 over 8b exp and riser.up cutoff=9000 over 8b and ch.lo cutoff=6000 over 8b exp then stop riser roll
```

*Turn:* longer, double every `8`; take the kick out for the last bar
(`wait 4b then stop bd`); more tension, a pitch that rises: `ch pitch=2st over 8b`.

### Drop

Everything lands on the first beat after a gap.

*Needs:* the small tune

```dsc
wait 7b then pause drums bass chords
wait 8b then start drums bass chords and ch.lo cutoff=3000 and bass gain=0.55
```

*Turn:* a longer gap, pause at `6b`; a bigger landing, quieter before it:
`drums gain=0.6` first, then `drums gain=1` in the second line.

### Breakdown

Drums and bass leave, the chords open up, and the floor waits.

*Needs:* the small tune

```dsc
wait 4b then drums gain=0 over 4b and bass gain=0 over 4b and ch.lo cutoff=3000 over 8b and ch.amp sustain=0.8
wait 12b then drums gain=1 and bass gain=0.4 and ch.lo cutoff=900 and ch.amp sustain=0.2
```

*Turn:* sudden instead of faded, `stop drums bass`; emptier, thin the chords
with `chords { filter thin type=hp cutoff=400 }`.

### Drop-out bar

One beat or bar without the drums, just before a change.

*Needs:* the small tune

```dsc
wait 7b then drums gain=0
wait 8b then drums gain=1
```

*Turn:* leave one drum in, name voices instead (`bd gain=0`); a regular one,
write the hole into the seqs with `in 32`.

### Crossfade between sections

One group fades while the other comes in.

*Needs:* the small tune

```dsc
group next gain=0 {
  voice nx { wave a shape=tri freq=c4; env amp attack=2ms decay=300ms sustain=0; seq s 1..16 grid=16 | melo nx 57 64 69 72 76 72 69 64 }
}
start next
chords gain=0 over 8b and bass gain=0 over 8b and next gain=0.4 over 8b then stop chords bass
```

*Turn:* swap the basses at one moment and don't fade them, since two together get
muddy; for a DJ-style blend, a `filter` with `type=hp` on the group that leaves.

### Long, evolving change

Many small glides of different lengths. No one of them is noticed.

*Needs:* the small tune

```dsc
ch.lo cutoff=4000 over 64b smooth
bass.lo cutoff=1200 over 48b smooth
bass.amp decay=600ms over 40b
hh.amp decay=(roll(40ms, 250ms) every note) over 56b
sd.pat chance=60 over 32b
```

*Turn:* longer times for ambient and techno (`over 256b`); chain the next move
with `then`.

### A piece that never repeats

Write every value that may vary as a `roll` or `pick`, and let it all drift
somewhere else every few minutes. One variable keeps settings that belong
together in step.

*Needs:* the small tune

```dsc
let dark = roll(1, 4)
bass.lo cutoff=($dark * 300)
ch.lo cutoff=($dark * 2000)
hh.amp decay=roll(40ms, 250ms)
sd.pat chance=roll(40, 90)
reroll every 2m over 30s smooth
```

*Turn:* shorter times for a restless piece; `reroll dark every 16b over 4b` moves
the tone only. `reroll stop` keeps what you have.

### Eight voices from one line

`v1..v8` makes eight voices, each with its own clock and its own rolls, and one
line draws the whole piece again: key, tempos, rhythms, notes and tone.

```dsc
let len = roll(0.2b, 1.6b)
let edge = roll(0, 5)
tuning key cents=pick("0 200 300 500 700 800 1000", "0 200 400 600 700 900 1100") root=roll(-7st, 7st, 1st)
clock c1..c8 roll(35b, 130b)
voice v1..v8 on c1..c8 tuning=key gain=roll(0.06, 0.13) pan=roll(-0.8, 0.8) {
  wave m ratio=pick(0.5, 1, 2, 3.5) out=no retrig=no
  wave s fm=m index=$edge retrig=no
  env amp attack=roll(5ms, 200ms) decay=$len sustain=0
  seq line 1%roll(30, 100) roll(2, 5, 0.5) roll(6, 9, 0.5)%70 in roll(9, 16, 1) | melo roll(-3, 10, 1) roll(-3, 10, 1) roll(-3, 10, 1)
}
start c1..c8 v1..v8
reroll every 2m over 20s smooth
```

*Turn:* `reroll v1..v4` changes half of it. `retrig=no` keeps a note that starts
on a ringing one from clicking.

### Tempo change

*Needs:* the small tune

```dsc
clock main 96b over 16b smooth
```

*Turn:* at once on the next bar, `clock main 96b at 4`; halfway into another
style, change the pattern at the same moment.

### Two tempos against each other

Each voice can have its own clock.

*Needs:* kick, arp

```dsc
clock main 120b
kick.pat 1 2 3 4
arp on 90b
start kick arp
```

*Turn:* 120 against 90 meets every 4 beats of the first; 120 against 121
drifts apart and takes a minute to come round. To bring it home: `arp on main`.

### Tape stop

The sound slows to a halt, like a hand on the record.

*Needs:* the small tune

```dsc
wait 6b then stop bass drums and ch rate=0.01 over 2b exp then stop chords
```

*Turn:* `rate` works on samples and waves alike, but each voice needs its own
glide. Slow the clock too, and new notes come later: `clock main 30b over 2b`.

---

## Not possible yet

Don't try to fake these; say so, and offer what's near. (Echoes, reverb and chorus
are possible: see [Space](#space).)

| Technique | Nearest today |
|---|---|
| Notes that slide into each other | a scoop into every note: `env slide to=pitch depth=-3 decay=80ms sustain=0` |
| Phaser | a [flanger](#flanger) with little feedback |
| Cutting a break where its drums fall | equal `slices` |
| Recording from a microphone or line input | record elsewhere, load the file |
