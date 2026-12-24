#!/usr/bin/env bash
# Cold-start benchmark for the installed Hocket app on a device or emulator.
#
#   scripts/android-perf.sh [-s serial] [-p package] [-n runs] [-m none|profile|speed] [-l label]
#
# Each run force-stops the app, launches MainActivity with `am start -W`, waits for it to settle and
# records: TTID (am start TotalTime), TTFD (reportFullyDrawn), the HocketPerf milestones
# (core_created, core_started, first_screen, splash_gone, splash_removed), CPU time the process used
# in its first 8 s and over the next 20 s idle, PSS, RSS and thread count. Prints one line per run and
# the median of each column. Compilation mode (-m) is set once up front:
#   none     verify only (a fresh sideload before any profile is applied)
#   profile  the APK's baseline profile, as a Play install applies it (default)
#   speed    everything AOT-compiled (an upper bound)
# The app must already be signed in so a launch lands on the home screen.
set -euo pipefail
SERIAL="${ANDROID_SERIAL:-}"; PKG=app.hocket; RUNS=10; MODE=profile; LABEL=run; SETTLE=8; IDLE=20
while getopts "s:p:n:m:l:i:" o; do
  case $o in s) SERIAL=$OPTARG ;; p) PKG=$OPTARG ;; n) RUNS=$OPTARG ;; m) MODE=$OPTARG ;; l) LABEL=$OPTARG ;; i) IDLE=$OPTARG ;; *) exit 2 ;; esac
done
A=(adb); [ -n "$SERIAL" ] && A+=(-s "$SERIAL")
sh() { "${A[@]}" shell "$@"; }
ACT="$PKG/app.hocket.MainActivity"

case $MODE in
  none) sh cmd package compile -f -m verify "$PKG" >/dev/null ;;
  profile)
    sh am force-stop "$PKG"
    sh am broadcast -a androidx.profileinstaller.action.INSTALL_PROFILE "$PKG/androidx.profileinstaller.ProfileInstallReceiver" >/dev/null
    sleep 2
    sh cmd package compile -f -m speed-profile "$PKG" >/dev/null ;;
  speed) sh cmd package compile -f -m speed "$PKG" >/dev/null ;;
esac

ticks() { sh "cat /proc/$1/stat" 2>/dev/null | awk '{print $14+$15}'; }
echo "# $LABEL mode=$MODE runs=$RUNS ($(date -Is))"
HDR="ttid ttfd core_created core_started first_screen splash_gone splash_removed cpu_start_ms cpu_idle_ms pss_kb rss_kb threads"
echo "run $HDR"
OUT=$(mktemp)
# One warm-up launch so the first measured run doesn't pay for page cache misses alone.
sh am force-stop "$PKG"; sh am start -W -n "$ACT" >/dev/null; sleep "$SETTLE"
for i in $(seq 1 "$RUNS"); do
  sh am force-stop "$PKG"
  sleep 1
  sh logcat -c
  ttid=$(sh am start -W -n "$ACT" | awk '/TotalTime/{print $2}')
  sleep "$SETTLE"
  pid=$(sh pidof "$PKG" | awk '{print $1}')
  t1=$(ticks "$pid")
  log=$(sh logcat -d -s HocketPerf:I ActivityTaskManager:I)
  ttfd=$(echo "$log" | sed -n "s/.*Fully drawn [^ ]*: +\(.*\)$/\1/p" | head -1 |
    awk '{ s=$0; ms=0; if (match(s,/[0-9]+s/)) { ms+=substr(s,RSTART,RLENGTH-1)*1000; s=substr(s,RSTART+RLENGTH) } if (match(s,/[0-9]+ms/)) ms+=substr(s,RSTART,RLENGTH-2); print ms }')
  mark() { echo "$log" | awk -v n="$1" '$0 ~ "HocketPerf" && $(NF-1)==n {v=$NF; exit} END {print (v==""?"NA":v)}'; }
  sleep "$IDLE"
  t2=$(ticks "$pid")
  mem=$(sh dumpsys meminfo "$PKG" | awk '/TOTAL PSS:/{print $3, $6; exit}')
  thr=$(sh "grep Threads /proc/$pid/status" | awk '{print $2}')
  row="${ttid:-NA} ${ttfd:-NA} $(mark core_created) $(mark core_started) $(mark first_screen) $(mark splash_gone) $(mark splash_removed) $((t1*10)) $(((t2-t1)*10)) ${mem:-NA NA} $thr"
  echo "$i $row"; echo "$row" >> "$OUT"
done
python3 - "$OUT" "$HDR" <<'PY'
import statistics, sys
cols = sys.argv[2].split()
rows = [l.split() for l in open(sys.argv[1]) if l.strip()]
out = []
for i, c in enumerate(cols):
    v = [float(r[i]) for r in rows if i < len(r) and r[i] != "NA"]
    out.append(f"{c}={statistics.median(v):.0f}" if v else f"{c}=NA")
print("median", " ".join(out))
PY
rm -f "$OUT"
