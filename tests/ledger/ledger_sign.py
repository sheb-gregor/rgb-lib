#!/usr/bin/env python3
"""Sign PSBTs on a Ledger Bitcoin app running in Speculos (used by the ledger_speculos tests).

usage:
  ledger_sign.py info
      print {"fp": <master fingerprint>, "xpub": <xpub of m/86'/1'/0'>} as JSON
  ledger_sign.py sign <psbt_in> <psbt_out> <screens_log>
      read a base64 PSBT from <psbt_in>, sign it with the stock `tr(@0/**)` policy (no policy
      registration), write the signed (not finalized) PSBT to <psbt_out> and append every screen
      the device shows to <screens_log>. A background thread presses the buttons: right until
      the "Sign transaction" screen, then both buttons to approve.

environment (defaults match tests/ledger/run_speculos.sh):
  LEDGER_HOST (127.0.0.1), LEDGER_APDU_PORT (9999), LEDGER_API_PORT (5001)
"""
import json
import os
import sys
import threading
import time
import urllib.request

from ledger_bitcoin import Chain, TransportClient, WalletPolicy, createClient
from ledger_bitcoin.psbt import PSBT

HOST = os.environ.get("LEDGER_HOST", "127.0.0.1")
APDU_PORT = int(os.environ.get("LEDGER_APDU_PORT", "9999"))
API = f"http://{HOST}:{os.environ.get('LEDGER_API_PORT', '5001')}"
# the account holding both sides of the wallet (coin type 1' = testnet/regtest app)
ACCOUNT_PATH = "m/86'/1'/0'"
# screens where the user approves the transaction
APPROVE = {"Approve", "Accept", "Sign transaction", "Confirm", "Accept and send"}


def post(path, body):
    req = urllib.request.Request(
        API + path, json.dumps(body).encode(), {"Content-Type": "application/json"}
    )
    urllib.request.urlopen(req, timeout=5).read()


def press_buttons(stop, log):
    """Walk through the transaction review and approve it, logging each distinct screen."""
    last = None
    while not stop.is_set():
        try:
            url = API + "/events?currentscreenonly=true"
            events = json.loads(urllib.request.urlopen(url, timeout=5).read())["events"]
        except Exception:
            time.sleep(0.2)
            continue
        texts = [e["text"] for e in events]
        if texts and texts != last:
            log.write(" | ".join(texts) + "\n")
            log.flush()
            last = texts
        if APPROVE & set(texts):
            post("/button/both", {"action": "press-and-release"})
            time.sleep(0.4)
            last = None
        elif texts:
            post("/button/right", {"action": "press-and-release"})
            time.sleep(0.25)
        else:
            time.sleep(0.2)


def main():
    client = createClient(TransportClient("tcp", server=HOST, port=APDU_PORT), chain=Chain.TEST)
    fingerprint = client.get_master_fingerprint().hex()
    xpub = client.get_extended_pubkey(ACCOUNT_PATH)
    if sys.argv[1] == "info":
        print(json.dumps({"fp": fingerprint, "xpub": xpub}))
        return

    _, psbt_in, psbt_out, screens_log = sys.argv[1:5]
    psbt = PSBT()
    psbt.deserialize(open(psbt_in).read().strip())
    policy = WalletPolicy("", "tr(@0/**)", [f"[{fingerprint}{ACCOUNT_PATH[1:]}]{xpub}"])
    stop = threading.Event()
    with open(screens_log, "a") as log:
        log.write("=== sign start\n")
        thread = threading.Thread(target=press_buttons, args=(stop, log), daemon=True)
        thread.start()
        try:
            signatures = client.sign_psbt(psbt, policy, None)
        finally:
            stop.set()
            thread.join(2)
        log.write(f"=== signed {len(signatures)} input(s)\n")
    for index, partial in signatures:
        psbt.inputs[index].tap_key_sig = partial.signature
    open(psbt_out, "w").write(psbt.serialize())
    print(len(signatures))


if __name__ == "__main__":
    main()
