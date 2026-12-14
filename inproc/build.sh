#!/bin/zsh
# build.sh: build the in-process module (stage 0 reads, stage 1 one command) (x86_64: the macOS game runs as x86_64 under Rosetta on Apple
# silicon) and the offline scanner. Apple clang only; no Rust target or other install needed. Output: build/.
set -e
cd "${0:A:h}"
mkdir -p build
CF=(-arch x86_64 -mmacosx-version-min=11.0 -O2 -Wall -Wextra -Wno-missing-field-initializers -std=c11) # spec rows leave trailing fields zero on purpose
# Seat sources and tests (CONVENTIONS.md, anchors): each seat adds ONLY directly under its own anchor line.
SEATS=()
# ---- seat T
SEATS+=(core/raids.c core/typed.c)
# ---- seat T3
SEATS+=(core/landspec.c)
# ---- seat T2
SEATS+=(core/navair.c)
# ---- command rows
SEATS+=(core/gcmds.c)
# ---- test-bed save load
SEATS+=(core/testload.c)
# ---- order readiness
SEATS+=(core/oready.c)
SEATS+=(core/clock.c) # the pause toggle and the update-in-progress byte
SEATS+=(core/decisions.c) # the decisions read without the view
# ---- end of the seat sources
xcrun clang $CF -o build/scan_file tools/scan_file.c core/scan.c core/caps.c core/bindings.c core/bindings_gen.c core/cmd.c core/cmd2.c core/orders.c core/armies.c core/mio.c $SEATS
xcrun clang $CF -dynamiclib -fvisibility=hidden -install_name @rpath/libhoi4live_inproc.dylib \
  -o build/libhoi4live_inproc.dylib macos/module.c core/scan.c core/caps.c core/bindings.c core/bindings_gen.c core/cmd.c core/cmd2.c core/orders.c core/armies.c core/mio.c $SEATS core/ipc.c core/mainjob.c core/policy.c core/focus.c core/capture.c
xcrun clang $CF -o build/orders_test tools/orders_test.c core/orders.c core/scan.c core/cmd.c
xcrun clang $CF -o build/mio_test tools/mio_test.c core/mio.c
xcrun clang $CF -o build/focus_test tools/focus_test.c core/focus.c # bridge c9 slice 2
xcrun clang $CF -o build/armies_test tools/armies_test.c core/armies.c core/orders.c core/scan.c core/cmd.c # bridge c9 slice 4
xcrun clang $CF -o build/capture_test tools/capture_test.c core/capture.c # c10 seat H: the coherent image capture
xcrun clang $CF -o build/fake_host tools/fake_host.c
xcrun clang $CF -o build/ipc_selftest tools/ipc_selftest.c core/ipc.c core/mainjob.c
xcrun clang $CF -o build/mainjob_test tools/mainjob_test.c core/mainjob.c # the hourly reads in one main-thread job
xcrun clang $CF -o build/gate_test tools/gate_test.c core/policy.c core/ipc.c core/mainjob.c core/scan.c core/caps.c core/bindings.c core/bindings_gen.c core/cmd.c core/cmd2.c core/orders.c core/armies.c core/mio.c $SEATS
# ---- command rows: the command-row argument rules
xcrun clang $CF -o build/gcmd_test tools/gcmd_test.c core/scan.c core/caps.c core/bindings.c core/bindings_gen.c core/cmd.c core/cmd2.c core/orders.c core/armies.c core/mio.c $SEATS
# Seat test programs: each seat adds ONLY directly under its own anchor line.
# ---- seat T
xcrun clang $CF -o build/raids_test tools/raids_test.c core/raids.c core/mio.c core/scan.c core/cmd.c # seat T, 10 Dec
xcrun clang $CF -o build/typed_test tools/typed_test.c core/typed.c core/scan.c core/cmd.c # seat T, 10 Dec
# ---- seat T3
xcrun clang $CF -o build/landspec_test tools/landspec_test.c core/landspec.c core/scan.c core/cmd.c # seat T3
# ---- seat T2
xcrun clang $CF -o build/navair_test tools/navair_test.c core/navair.c core/scan.c core/cmd.c # seat T2, 10 Dec
# ---- test-bed save load
xcrun clang $CF -o build/testload_test tools/testload_test.c core/testload.c core/scan.c core/cmd.c
# ---- order readiness
xcrun clang $CF -o build/oready_test tools/oready_test.c core/oready.c core/scan.c core/cmd.c
# ---- end of the seat tests
xcrun clang -arch x86_64 -mmacosx-version-min=11.0 -O2 -fobjc-arc -framework AppKit -o build/pump_host tools/pump_host.m
codesign --force --sign - build/libhoi4live_inproc.dylib 2>/dev/null
file build/libhoi4live_inproc.dylib build/scan_file
shasum -a 256 build/libhoi4live_inproc.dylib
