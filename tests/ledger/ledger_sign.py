#!/usr/bin/env python3
"""Sign PSBTs on a Ledger Bitcoin app running in Speculos (used by the ledger_speculos tests).

usage:
  ledger_sign.py info
      print {"fp": <master fingerprint>, "xpub": <xpub of m/86'/1'/0'>} as JSON
  ledger_sign.py xpub <path> <screens_log>
      print {"xpub": ...} for the path, or {"error": ...} if the app refuses to export it (the
      user is asked to confirm on the device)
  ledger_sign.py sign <psbt_in> <psbt_out> <screens_log>
      read a base64 PSBT from <psbt_in>, sign it with the stock `tr(@0/**)` policy (no policy
      registration), write the signed (not finalized) PSBT to <psbt_out> and append every screen
      the device shows to <screens_log>. A background thread presses the buttons: right until
      the "Sign transaction" screen, then both buttons to approve.
  ledger_sign.py ms-sign <descriptor_file> <psbt_in> <sigs_out> <screens_log>
      register on the device the wallet policy matching an rgb-lib multisig descriptor
      (`tr(<NUMS>/0/*,multi_a(<k>,<key>/<keychain>/*,...))`, the Ledger being one of the keys), sign the
      PSBT with it and write the Ledger's Taproot script signatures to <sigs_out> as JSON:
      [{"input", "pubkey", "leaf", "sig"}]. The PSBT is not touched, the caller merges them.

environment (defaults match tests/ledger/run_speculos.sh):
  LEDGER_HOST (127.0.0.1), LEDGER_APDU_PORT (9999), LEDGER_API_PORT (5001)
"""
import json
import os
import re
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
APPROVE = {
    "Approve",
    "Accept",
    "Sign transaction",
    "Confirm",
    "Accept and send",
    "Register account",
    "Approve public key",
}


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


def with_buttons(screens_log, action):
    """Run action() while the buttons are pressed, logging the screens to screens_log."""
    stop = threading.Event()
    with open(screens_log, "a") as log:
        log.write("=== start\n")
        thread = threading.Thread(target=press_buttons, args=(stop, log), daemon=True)
        thread.start()
        try:
            return action()
        finally:
            stop.set()
            thread.join(2)
            log.write("=== end\n")


def multisig_policy(descriptor, name="rgb-ms-test"):
    """The BIP-388 wallet policy of an rgb-lib multisig descriptor.

    The descriptor is `tr(<NUMS>/0/*,multi_a(<k>,<key>/<keychain>/*,...))`. A policy needs a
    `<M;N>/*` pair for each key, and its first branch is the descriptor: each key gets
    `<keychain;keychain+1>`, so the Ledger key on keychain 1 is `<1;2>`.
    """
    match = re.fullmatch(r"tr\((\w+)/0/\*,multi_a\((\d+),(.*)\)\)", descriptor.strip())
    if not match:
        raise ValueError(f"not an rgb-lib multisig descriptor: {descriptor}")
    nums, threshold, keys = match.groups()
    infos, placeholders = [nums], []
    for index, key in enumerate(keys.split(","), start=1):
        key_info, keychain = re.fullmatch(r"(.*)/(\d+)/\*", key).groups()
        infos.append(key_info)
        placeholders.append(f"@{index}/<{keychain};{int(keychain) + 1}>/*")
    template = f"tr(@0/<0;1>/*,multi_a({threshold},{','.join(placeholders)}))"
    return WalletPolicy(name, template, infos)


def main():
    client = createClient(TransportClient("tcp", server=HOST, port=APDU_PORT), chain=Chain.TEST)
    command = sys.argv[1]
    fingerprint = client.get_master_fingerprint().hex()

    if command == "info":
        xpub = client.get_extended_pubkey(ACCOUNT_PATH)
        print(json.dumps({"fp": fingerprint, "xpub": xpub}))
    elif command == "xpub":
        _, path, screens_log = sys.argv[1:4]

        def export():
            try:
                return {"xpub": client.get_extended_pubkey(path, display=True)}
            except Exception as error:
                return {"error": repr(error)}

        print(json.dumps(with_buttons(screens_log, export)))
    elif command == "sign":
        _, psbt_in, psbt_out, screens_log = sys.argv[1:5]
        xpub = client.get_extended_pubkey(ACCOUNT_PATH)
        psbt = PSBT()
        psbt.deserialize(open(psbt_in).read().strip())
        policy = WalletPolicy("", "tr(@0/**)", [f"[{fingerprint}{ACCOUNT_PATH[1:]}]{xpub}"])
        signatures = with_buttons(screens_log, lambda: client.sign_psbt(psbt, policy, None))
        for index, partial in signatures:
            psbt.inputs[index].tap_key_sig = partial.signature
        open(psbt_out, "w").write(psbt.serialize())
        print(len(signatures))
    elif command == "ms-sign":
        _, descriptor_file, psbt_in, sigs_out, screens_log = sys.argv[1:6]
        policy = multisig_policy(open(descriptor_file).read())
        psbt = PSBT()
        psbt.deserialize(open(psbt_in).read().strip())

        def register_and_sign():
            _, hmac = client.register_wallet(policy)
            return client.sign_psbt(psbt, policy, hmac)

        signatures = with_buttons(screens_log, register_and_sign)
        sigs = [
            {
                "input": index,
                "pubkey": partial.pubkey.hex(),
                "leaf": partial.tapleaf_hash.hex(),
                "sig": partial.signature.hex(),
            }
            for index, partial in signatures
        ]
        open(sigs_out, "w").write(json.dumps(sigs))
        print(len(sigs))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
