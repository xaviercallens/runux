#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Watchdog of a RunuX TPU session (docs/TPU_SESSION.md). run_session.sh gives
# this file to the TPU VM as its startup-script, so it starts with the VM,
# before anything from the host, and keeps running if the host dies.
#
# At the deadline it deletes the TPU node through the Cloud TPU REST API with
# the VM's own service-account token (the VM is created with the
# cloud-platform scope), retrying every minute; if the node still exists ten
# minutes after the deadline it also powers the VM off.
#
# Instance metadata it reads (set by run_session.sh at creation):
#   runux-deadline  Unix time (UTC) at which the node must be gone
#   runux-node      the TPU node's name
#   runux-zone      its zone
#   runux-project   its project
#
# Usage (as root, which is how a startup-script runs):
#   watchdog.sh            install: copy to /var/lib/runux/ and start the
#                          loop detached (systemd-run, else setsid nohup)
#   watchdog.sh --run      the loop itself
#   watchdog.sh --check    print the deadline, whether the loop runs, and the
#                          HTTP status of a read-only GET of the node (200
#                          means the token may read it; deletion needs the
#                          tpu.nodes.delete permission too, which a GET cannot
#                          show)
set -uo pipefail
MD=http://metadata.google.internal/computeMetadata/v1
LOG=/var/log/runux-watchdog.log

md() { curl -sf -H "Metadata-Flavor: Google" "$MD/$1"; }
attr() { md "instance/attributes/$1"; }
token() { md "instance/service-accounts/default/token" | python3 -c 'import json,sys; print(json.load(sys.stdin)["access_token"])'; }
node_url() { echo "https://tpu.googleapis.com/v2/projects/$(attr runux-project)/locations/$(attr runux-zone)/nodes/$(attr runux-node)"; }
log() { echo "$(date -u +%FT%TZ) $*" | tee -a "$LOG"; }

case "${1:-}" in
    --run)
        DEADLINE="$(attr runux-deadline)"
        case "$DEADLINE" in ''|*[!0-9]*) log "no valid runux-deadline in the metadata; powering off in 60 s"; sleep 60; poweroff; exit 1 ;; esac
        log "watchdog: node $(attr runux-node) deleted at $(date -u -d "@$DEADLINE" +%FT%TZ)"
        while [ "$(date +%s)" -lt "$DEADLINE" ]; do sleep 30; done
        for attempt in $(seq 1 30); do
            code="$(curl -s -o /dev/null -w '%{http_code}' -X DELETE -H "Authorization: Bearer $(token)" "$(node_url)")"
            log "watchdog: DELETE attempt $attempt: HTTP $code"
            if [ "$attempt" -ge 10 ]; then log "watchdog: node still here 10 min after the deadline; powering off"; poweroff; fi
            sleep 60
        done
        ;;
    --check)
        echo "deadline=$(attr runux-deadline) now=$(date +%s) node=$(attr runux-node)"
        if systemctl is-active --quiet runux-watchdog 2>/dev/null || pgrep -f "runux/watchdog.sh --run" > /dev/null; then
            echo "loop=running"
        else
            echo "loop=absent"
        fi
        echo "get_http=$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $(token)" "$(node_url)")"
        ;;
    "")
        mkdir -p /var/lib/runux
        install -m 0755 "$0" /var/lib/runux/watchdog.sh
        if command -v systemd-run > /dev/null && systemd-run --unit=runux-watchdog --collect /var/lib/runux/watchdog.sh --run; then
            log "watchdog: started as systemd unit runux-watchdog"
        else
            setsid nohup /var/lib/runux/watchdog.sh --run >> "$LOG" 2>&1 < /dev/null &
            log "watchdog: started detached, pid $!"
        fi
        ;;
    *) echo "usage: watchdog.sh [--run|--check]" >&2; exit 2 ;;
esac
