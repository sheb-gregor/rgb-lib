# Ledger (Speculos) tests

These tests check that a singlesig wallet holding **only the Ledger's public key** can have all
its transactions signed by the **stock Ledger Bitcoin app**, with no wallet policy registration:
creating UTXOs, plain BTC sends, and the RGB operations (BFA mint, send, receive, burn).

They run on [Speculos](https://github.com/LedgerHQ/speculos), Ledger's device simulator, and are
`#[ignore]`d, so a plain `cargo test` never runs them.

## Key layout under test

Both sides of the wallet live under the one standard BIP-86 account (`m/86'/<coin>'/0'`, the only
account the stock app signs for without registration), with the coin type of the Ledger app
network (`0` mainnet, `1` testnet/regtest):

| side     | keychain | `SinglesigKeys` field                 |
|----------|----------|---------------------------------------|
| vanilla  | 1        | `vanilla_keychain: Some(1)`           |
| colored  | 0        | `keychain_layout.colored_keychain: Some(0)` |

Both coin types are overridden to the standard one (`colored_coin_type`, `vanilla_coin_type`) and
both account xPubs are the Ledger's xPub of that account. The stock `tr(@0/**)` policy covers
keychains 0 and 1.

Vanilla goes on keychain 1 because the Ledger treats keychain 1 as change: the user's own vanilla
change is then not shown as an outgoing payment. With vanilla on keychain 0 a plain BTC send
shows `0.9999 TEST` going out to the user's own address. Colored change lives on keychain 0, so
the screen shows it as an outgoing amount of a few hundred sats; this is expected.

## Setup

Needs Docker, Python 3 and the usual rgb-lib test services (`tests/regtest.sh`).

1. **The app.** Build the stock Ledger Bitcoin app for the Nano X as the **testnet** variant (coin
   type `1'`), from <https://github.com/LedgerHQ/app-bitcoin-new>, for instance with Ledger's
   builder image (see the repository's README):

   ```sh
   git clone https://github.com/LedgerHQ/app-bitcoin-new && cd app-bitcoin-new
   docker run --rm -v "$PWD:/app" ghcr.io/ledgerhq/ledger-app-builder/ledger-app-builder-lite:latest \
       bash -c 'make BOLOS_SDK=$NANOX_SDK COIN=bitcoin_testnet'
   ```

   This gives `bin/app.elf`. The output was checked with an `app.elf` built locally from the
   `develop` branch (June 2026); the builder command above is the documented one and was not
   re-run for this README.

2. **The signer's Python environment:**

   ```sh
   python3 -m venv .venv-ledger
   .venv-ledger/bin/pip install -r tests/ledger/requirements.txt
   ```

3. **Speculos:**

   ```sh
   tests/ledger/run_speculos.sh /path/to/app-bitcoin-new/bin/app.elf
   # later: tests/ledger/run_speculos.sh stop
   ```

   It starts a Nano X with the well-known "abandon ... about" seed (master fingerprint
   `73c5da0a`), the APDU server on port 9999 and the HTTP API on port 5001 (not 5000: macOS
   AirPlay uses it).

4. **Test services.** The test harness starts them itself (`initialize()`), including `anvil`
   (EVM chain) for the bridge test.

   > **macOS (Docker Desktop / OrbStack):** `anvil` in `tests/compose.yaml` uses
   > `network_mode: host`, which is not reachable from the Mac, so every test going online
   > (both tests here) fails with `InvalidEvmRpcUrl`. For a local run replace `network_mode: host` of the `anvil`
   > service with
   >
   > ```yaml
   >     ports:
   >       - "8545:8545"
   >     environment:
   >       ANVIL_IP_ADDR: 0.0.0.0
   > ```
   >
   > and don't commit that change. Linux hosts need nothing.

## Run

```sh
LEDGER_PY=.venv-ledger/bin/python \
    cargo test --lib ledger_speculos -- --ignored --nocapture --test-threads=1
```

- `ledger_speculos_standard_policy`: create UTXOs, plain BTC send, RGB (NIA) send, with the
  Ledger signing each PSBT.
- `ledger_speculos_bridge`: the Ledger wallet issues a BFA (as the bridge wallet does), mints to a
  regular wallet after the ERC-20 lock on anvil, receives, sends and burns. Every PSBT is signed
  by the Ledger.

Both tests use the one device, so they never run at the same time (`#[serial(ledger)]`).

Optional environment: `LEDGER_PY` (default `python3`), `LEDGER_SIGNER` (default
`tests/ledger/ledger_sign.py`), `LEDGER_SCREENS` (where the screens the device showed are
appended, default `<temp dir>/rgb-lib-ledger-screens.log`), `LEDGER_HOST`, `LEDGER_APDU_PORT`,
`LEDGER_API_PORT`. `ledger_sign.py info` prints the fingerprint and xPub, to check the setup.

## What it does not cover

- A real device: only the Nano X app on Speculos was tried.
- The multisig wallets and the federated signer / enclave path used by the bridge services: this
  is the singlesig wallet only.
- Wallet policy registration and non-standard keychains (a keychain other than 0 and 1 needs a
  registered policy).
