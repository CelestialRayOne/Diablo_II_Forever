#!/bin/bash
# The show-case character (tests/esr_package.rs show_character_for_the_client) in the client: tools/esr-show.sh <hand script> [seconds…]
export ESR_SAVE="E:/diablo 2 forever/run/esr-client/show.d2s" ESR_NAME=Showy ESR_WARP="${ESR_WARP-2}" ESR_WARP_S=4
D='1 {"op":"stat","stat":945,"param":0,"set":200};0 {"op":"stat","stat":1021,"param":0,"set":100}'; export ESR_DEBUG="${ESR_DEBUG-$D}"
exec bash "/e/diablo 2 forever${LANE:+/lanes/$LANE}/tools/esr-look.sh" "$@"
