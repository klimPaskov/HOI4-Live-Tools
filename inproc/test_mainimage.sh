#!/bin/zsh
# test_mainimage.sh [MODULE]: the module finds the game's image by its header (MH_EXECUTE), not by dyld index 0.
# dyld4 lists an inserted library ahead of a main executable built for macOS 13 or later: the 1.20.3.0 open beta
# (minos 13.0) has the module as image 0 and the game as image 1; 1.20.2.0 and earlier (minos 10.14) keep the game at 0.
# Two stand-in hosts (not the game), x86_64 like the game under Rosetta, at .../Contents/MacOS/hoi4, one per minos;
# the module is inserted through DYLD_INSERT_LIBRARIES and must write its "loaded" row naming the host in both.
# MODULE defaults to build/libhoi4live_inproc.dylib (run build.sh first). No game, no game files.
set -u
cd "${0:A:h}"
M=${1:-$PWD/build/libhoi4live_inproc.dylib}; M=${M:A}
[ -f "$M" ] || { echo "no module: $M (run build.sh)"; exit 2; }
T=$(mktemp -d "${TMPDIR:-/tmp}/inproc-mainimage.XXXXXX"); T=${T:A} # real path (/var is /private/var): dyld names images by it
trap "rm -rf $T" EXIT
cat > $T/host.c <<'EOF'
#include <unistd.h>
int main(void) { usleep(200000); return 0; } /* the module's constructor runs before main */
EOF
fail=0
for minos in 10.14 13.0; do
  H=$T/m$minos/hoi4.app/Contents/MacOS/hoi4; mkdir -p ${H:h}
  xcrun clang -arch x86_64 -mmacosx-version-min=$minos -o $H $T/host.c 2>/dev/null || { echo "FAIL minos $minos: host did not build"; fail=1; continue; }
  L=$T/m$minos.log
  HOI4_INPROC_LOG=$L HOI4_INPROC_DELAY_S=3600 DYLD_INSERT_LIBRARIES=$M $H >/dev/null 2>&1
  if grep -q "\"event\":\"loaded\".*\"exe\":\"$H\"" $L 2>/dev/null; then echo "ok   minos $minos: loaded row names the host"
  else echo "FAIL minos $minos: no loaded row naming the host (the module took another image for the game)"; fail=1; fi
done
[ $fail = 0 ] && echo "MAINIMAGE ALL PASS" || { echo "MAINIMAGE FAILED"; exit 1; }
