# The equal-loudness effect on noise. `loud` keeps the level of pink noise (an
# automatic make-up); white noise measures -17.0 dBFS here, where the dry
# source would be about -17 (0.25 peak, uniform), so the level stays within
# 1.5 dB. The third-octave levels against C(f) are pinned by the unit tests
# (the scenario checks have no bands).
# scn: length 4b, seed 0, assets noise
# expect: peak <= 0dbfs
# expect: rms 1b..4b >= -18.5dbfs
# expect: rms 1b..4b <= -15.5dbfs
# expect: no clicks
voice n from "noise" loop=forward gain=0.5
n { loud ear phon=60 }
start n
