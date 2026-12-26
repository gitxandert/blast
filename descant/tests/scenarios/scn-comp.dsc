# A pad keyed by a short click (COMP). The kick is a one-frame click on every
# beat (120b: one every 500 ms); the comp, with a 0.1 ms attack, takes about
# 2 dB off the pad at each one and lets go over its release (100 ms). `rms`
# can't pick a channel, so the click is in the mix: the windows start after
# it. The pad alone is -15.05 dBFS.
# scn: length 4b, seed 0, assets click sine440
# expect: peak <= 0dbfs
# just before a click: open
# expect: rms 480ms..500ms >= -15.5dbfs
# just after it: dipped
# expect: rms 505ms..525ms <= -16.4dbfs
# a release after it: back within 1 dB
# expect: rms 600ms..620ms >= -16dbfs
voice pad from "sine440" loop=forward gain=0.5
voice kick from "click"
kick { seq s 1 2 3 4 in 4 | trig }
pad { comp c thresh=-15db ratio=4 knee=0 attack=0.1ms release=100ms sidechain=kick }
start pad kick
