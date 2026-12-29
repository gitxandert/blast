# A click through a delay of one beat (SPACEa). mix=1: only the echoes are
# heard, on beats 1, 2 and 3, each half the one before. `cut` at 3.5b takes the
# rest, so beat 4 and after are silent.
# scn: length 8b, seed 0, assets click
# expect: peak <= 0dbfs
# expect: onsets at 1b 2b 3b within 64f
# expect: silent after 3.6b
voice k from "click"
k { delay d time=1b fb=0.5 tone=20000 mix=1 }
start k
wait 3.5
cut
