#!/usr/bin/env bash
# Imports a RunuX UEFI disk (from build_uefi_disk.sh) as a Compute Engine
# custom image, boots it on a small VM, reads the serial console, and checks
# for the RunuX banner. All resources it creates are deleted on exit.
#
# Usage: scripts/gce/gce_boot_test.sh <runux-disk.tar.gz> [--project P] [--zone Z]
#
# Defaults: zone us-central1-a, machine e2-micro (no external IP).
# Resources are named with a random suffix so repeated runs do not collide.
set -uo pipefail

TARBALL="${1:?usage: gce_boot_test.sh <runux-disk.tar.gz> [--project P] [--zone Z]}"
shift
PROJECT="$(gcloud config get-value project 2>/dev/null)"
ZONE="us-central1-a"
REGION="us-central1"
MACHINE="e2-micro"
while [ $# -gt 0 ]; do
    case "$1" in
        --project) PROJECT="$2"; shift 2 ;;
        --zone) ZONE="$2"; REGION="${ZONE%-*}"; shift 2 ;;
        *) echo "unknown arg: $1" >&2; exit 2 ;;
    esac
done
SUFFIX="$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')"
BUCKET="runux-gce-test-${SUFFIX}"
IMAGE="runux-x86-64-uefi-${SUFFIX}"
VM="runux-boot-${SUFFIX}"
OBJECT="gs://${BUCKET}/runux-disk.tar.gz"
LOG="$(mktemp)"

cleanup() {
    echo "== cleanup"
    gcloud compute instances delete "$VM" --zone "$ZONE" --project "$PROJECT" --quiet >/dev/null 2>&1 \
        && echo "deleted instance $VM" || echo "instance $VM not present"
    gcloud compute images delete "$IMAGE" --project "$PROJECT" --quiet >/dev/null 2>&1 \
        && echo "deleted image $IMAGE" || echo "image $IMAGE not present"
    gcloud storage rm -r "gs://${BUCKET}" --project "$PROJECT" --quiet >/dev/null 2>&1 \
        && echo "deleted bucket $BUCKET" || echo "bucket $BUCKET not present"
    rm -f "$LOG"
}
trap cleanup EXIT

echo "== project=$PROJECT zone=$ZONE machine=$MACHINE suffix=$SUFFIX"

echo "== create bucket gs://$BUCKET ($REGION)"
gcloud storage buckets create "gs://${BUCKET}" --location "$REGION" --project "$PROJECT" --uniform-bucket-level-access || exit 1

echo "== upload tarball"
gcloud storage cp "$TARBALL" "$OBJECT" --project "$PROJECT" || exit 1

echo "== import custom image $IMAGE (UEFI)"
gcloud compute images create "$IMAGE" --project "$PROJECT" \
    --source-uri "$OBJECT" --architecture X86_64 \
    --guest-os-features UEFI_COMPATIBLE || exit 1

echo "== create VM $VM ($MACHINE, no external IP, serial console on)"
gcloud compute instances create "$VM" --project "$PROJECT" --zone "$ZONE" \
    --machine-type "$MACHINE" --image "$IMAGE" --no-address \
    --no-shielded-secure-boot \
    --metadata serial-port-enable=TRUE || exit 1

echo "== waiting for RunuX banner on serial port 1"
PASS=0
for i in $(seq 1 30); do
    sleep 10
    gcloud compute instances get-serial-port-output "$VM" --zone "$ZONE" --project "$PROJECT" > "$LOG" 2>/dev/null
    if grep -qF "RunuX x86_64 booted successfully inside QEMU" "$LOG" || grep -qF "[SUCCESS] RunuX" "$LOG"; then
        PASS=1
        break
    fi
done

echo "== serial output (tail)"
tail -60 "$LOG"

if [ "$PASS" -eq 1 ]; then
    echo "PASS: RunuX booted on Compute Engine (UEFI, serial banner observed)"
    exit 0
fi
echo "FAIL: no RunuX banner on the serial console after 5 minutes" >&2
exit 1
