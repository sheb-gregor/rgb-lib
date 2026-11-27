#!/bin/bash
# Start a Speculos Nano X with the stock Ledger Bitcoin *testnet* app, for the ledger_speculos
# tests. Usage: tests/ledger/run_speculos.sh <path to app.elf> | stop
# The seed is the well-known test mnemonic, so the master fingerprint is always 73c5da0a.
set -e

NAME=speculos-ledger-test
APDU_PORT=${LEDGER_APDU_PORT:-9999}
API_PORT=${LEDGER_API_PORT:-5001} # not 5000: macOS AirPlay listens there
SEED="abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"

if [ "$1" = "stop" ]; then
    docker rm -f "$NAME"
    exit 0
fi
ELF=${1:?usage: $0 <path to app.elf> | stop}
[ -f "$ELF" ] || { echo "ERR: $ELF not found" >&2; exit 1; }
ELF_DIR=$(cd "$(dirname "$ELF")" && pwd)

docker rm -f "$NAME" >/dev/null 2>&1 || true
docker run -d --name "$NAME" \
    -p "$APDU_PORT:$APDU_PORT" -p "$API_PORT:$API_PORT" \
    -v "$ELF_DIR:/app:ro" \
    ghcr.io/ledgerhq/speculos \
    --model nanox --display headless \
    --apdu-port "$APDU_PORT" --api-port "$API_PORT" \
    --seed "$SEED" "/app/$(basename "$ELF")"
echo "Speculos up: APDU on $APDU_PORT, API on $API_PORT (stop with: $0 stop)"
