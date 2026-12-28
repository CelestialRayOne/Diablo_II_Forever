#!/bin/bash
# Play ESR in the client with scripted input and put the shots on one picture, run/esr-client/look.png.
# usage: [ESR_SAVE=… ESR_NAME=… CLASS=1] tools/esr-look.sh <D2R_HAND script> [seconds before each shot…]
cd "/e/diablo 2 forever"; hand="$1"; shift; O="run/esr-client${LANE:+-$LANE}"; mkdir -p "$O"; class="${CLASS:-1}"
{ echo "town 600 AwaitLevel ${ESR_WARP:-1}"; n=0; for s in "${@:-6}"; do n=$((n+1)); echo "s$n ${s}000 Shot"; done; echo "leave 300 Leave"; } > $O/look.steps
D2R_HAND="$hand" QUEUE=client python tools/build-slot.py "$(cygpath -m "$(command -v timeout)")" ${LOOK_S:-400} python "/e/diablo 2 forever${LANE:+/lanes/$LANE}/tools/esr-client.py" "$class" $O/look.steps > $O/look.txt 2>&1
grep -E "was ended|did not end|^stale|not placed" $O/look.txt; tail -1 $O/look.txt | cut -c1-200
python - "$class" "$O" <<'P'
import glob,sys
from PIL import Image
f=sorted(glob.glob(f"{sys.argv[2]}/{sys.argv[1]}/frames/*-ui.png")); ims=[Image.open(x).convert("RGB") for x in f]
if not ims: sys.exit("no shots, see look.txt and client.log")
w,h=ims[0].size; cols=1 if len(ims)==1 else 2
o=Image.new("RGB",(w*cols,h*((len(ims)+cols-1)//cols)))
for i,m in enumerate(ims): o.paste(m,(w*(i%cols),h*(i//cols)))
o.save(sys.argv[2]+"/look.png"); print(len(ims),"shots")
P
