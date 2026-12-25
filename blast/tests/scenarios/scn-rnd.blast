# RNDc: a saw through a low-pass whose cutoff is re-rolled every beat (one of
# 150, 300, 600 or 4000 Hz). The seed is fixed, so the rolls repeat: the
# level moves on the beat (beat 2 is the darkest, beat 5 the brightest) and
# is steady inside each beat. `equals golden` was blessed with this build.
# scn: length 6b, seed 0, assets saw110
# expect: peak <= 0dbfs
# expect: rms 0.1b..0.9b <= -11.5dbfs
# expect: rms 1.1b..1.9b >= -11.5dbfs
# expect: rms 2.1b..2.9b <= -13dbfs
# expect: rms 3.1b..3.9b >= -11.5dbfs
# expect: rms 5.1b..5.9b >= -11.2dbfs
# expect: equals golden
voice bass from "saw110" loop=forward
bass { filter lo type=lp cutoff=2000 }
bass.lo cutoff=(pick(150, 300, 600, 4000) every 1b)
start bass
