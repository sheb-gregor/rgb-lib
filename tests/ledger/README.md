# Ledger (Speculos) tests

These tests check that wallets holding **only the Ledger's public key** can have their
transactions signed by the **stock Ledger Bitcoin app**:

- singlesig, with no wallet policy registration: creating UTXOs, plain BTC sends, and the RGB
  operations (BFA mint, send, receive, burn);
- multisig, both sides, through a registered wallet policy per side.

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
- `ledger_speculos_multisig_vanilla` and `ledger_speculos_multisig_colored`: a 2-of-3 multisig
  spend of each side, with the descriptors built by rgb-lib, co-signed by the Ledger through a
  registered policy and by a software cosigner, then finalized. The Ledger cosigner uses the
  keychain layout of the cosigner (below). They need neither the hub nor the test services.
- `ledger_speculos_multisig_colored_account_refused`: the app refuses to export the default
  colored account of a multisig wallet (see below).

The tests use the one device, so they never run at the same time (`#[serial(ledger)]`).

Optional environment: `LEDGER_PY` (default `python3`), `LEDGER_SIGNER` (default
`tests/ledger/ledger_sign.py`), `LEDGER_SCREENS` (where the screens the device showed are
appended, default `<temp dir>/rgb-lib-ledger-screens.log`), `LEDGER_HOST`, `LEDGER_APDU_PORT`,
`LEDGER_API_PORT`. `ledger_sign.py info` prints the fingerprint and xPub, to check the setup.

## Multisig

A multisig wallet is never signed by the stock app without a **registered wallet policy**: the
user approves the policy once on the device, the device returns an HMAC, and the host has to keep
it and pass it with every later request. A multisig wallet has two descriptors, colored and
vanilla, so the Ledger needs two policies.

**Layout of the Ledger cosigner.** By default the colored account of a cosigner is on coin type
827167' (827166' on mainnet), and the testnet app refuses to export that xPub (`0x6a82`), even
with the user confirming (the mainnet app was not tried; see
`ledger_speculos_multisig_colored_account_refused`). So the `Cosigner` of the Ledger overrides the
layout, like the singlesig keys do, to have both sides on the standard account
`m/86'/<coin>'/0'`, with the same xPub on both and distinct keychains:

| field                                       | value                              |
|---------------------------------------------|------------------------------------|
| `account_xpub_colored`, `account_xpub_vanilla` | the Ledger's xPub of that account |
| `keychain_layout.colored_coin_type`, `keychain_layout.vanilla_coin_type` | `0` mainnet, `1` testnet/regtest |
| `keychain_layout.colored_keychain`          | `0`                                |
| `vanilla_keychain`                          | `1`                                |

The other cosigners keep their default layout. The layout is part of the `Cosigner` (and of its
string form, which gets three more optional parts), so every party building the descriptors from
the cosigners must be given the Ledger cosigner **with** its layout, or it builds other
descriptors. The hub identifies a cosigner by its xPub and needs no change.

**The policy.** rgb-lib's multisig descriptor is
`tr(<NUMS>/0/*,multi_a(k,<key>/<keychain>/*,...))` with every key `[fp/86'/coin'/0']xpub`. The
matching BIP-388 policy gives each key a `/<n;n+1>/*` pair (the descriptor is its first branch)
and the NUMS xPub is the keyless `@0`: `tr(@0/<0;1>/*,multi_a(k,@1/<0;1>/*,@2/<1;2>/*,...))`.
`ledger_sign.py ms-sign` builds it from the descriptor. Checked on Speculos for both sides:

- the app accepts the policy, with the NUMS key (shown as "Dummy key");
- it derives the same scripts as rgb-lib (the addresses only differ in their prefix, `tb1p` for
  the testnet app and `bcrt1p` for regtest);
- it signs the Taproot script path of a spend, and the signatures satisfy the descriptor.

Known limits:

- The multisig change goes to the same keychain as the receives (the descriptors have one
  keychain per side), which the Ledger doesn't treat as change: the screen shows it as an
  outgoing amount.
- The multisig operations through the hub (`create_utxos_init`, `send_init`, ...) were not run
  with a Ledger cosigner. The hub tests don't pass on the macOS setup used here (401 "Missing or
  invalid credentials", also on `master`).

## What it does not cover

- A real device: only the Nano X app on Speculos was tried.
- The federated signer / enclave signing path used by the bridge services.
- Multisig operations through the hub (see above).
- Non-standard keychains of a singlesig wallet: a keychain other than 0 and 1 needs a registered
  policy.
