#!/bin/sh
set -eu
export LC_ALL=C

if [ "$#" -eq 0 ]; then
    echo "Usage: $0 SHIM_PID [SHIM_PID ...]" >&2
    exit 2
fi

for pid do
    case "$pid" in
        ''|0*|*[!0-9]*) echo "Expected a positive shim PID" >&2; exit 2 ;;
    esac
    if ! ps -p "$pid" -o pid=,lstart=,stat=,comm= | awk -v pid="$pid" '
        $1 == pid && $7 !~ /^[ZX]/ && $NF ~ /(^|\/)myrlet-shim$/ {
            print "shim", $1, "started", $2, $3, $4, $5, $6
            found = 1
        }
        END { exit !found }
    '; then
        echo "No live myrlet-shim at PID $pid" >&2
        exit 1
    fi
done

myrlet --version
myrlet doctor
myrlet stats
