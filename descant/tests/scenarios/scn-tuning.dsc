# TUNa: a just-intonation lead (a3, degrees 0 1 2 3 of 9/8 5/4 3/2: 220,
# 247.5, 275, 330 Hz) over four beats, then a 19-EDO bass that holds degree 7
# of a2 (142.0 Hz) while its tuning glides to 24-EDO over eight beats (the
# held note follows: 134.6 Hz at the end, halfway between on the way). Each
# note sits within 2 cents of the table, and the glide makes no click.
# scn: length 14b, seed 0, assets click
# expect: peak <= 0dbfs
# expect: no clicks
# expect: pitch 0.05b..0.3b 220hz within 2c
# expect: pitch 1.05b..1.3b 247.5hz within 2c
# expect: pitch 2.05b..2.3b 275hz within 2c
# expect: pitch 3.05b..3.3b 330hz within 2c
# expect: pitch 4.2b..4.9b 142.0hz within 2c
# expect: pitch 8.95b..9.05b 138.3hz within 5c
# expect: pitch 13.2b..13.9b 134.6hz within 2c
tuning t19 edo=19
tuning ji ratios="9/8 5/4 3/2"
voice lead gain=0.5 tuning=ji {
  wave s shape=sine freq=a3
  env amp attack=2ms decay=450ms sustain=0
  seq notes 1 2 3 4 in 16 | melo lead 0 1 2 3
}
voice bass gain=0.5 tuning=t19 {
  wave b shape=sine freq=a2
  env amp attack=30ms decay=100ms sustain=1
  seq h 5 in 16 | melo bass 7
}
start lead
wait 4
start bass
wait 1
t19 edo=24 over 8b
end after 9
