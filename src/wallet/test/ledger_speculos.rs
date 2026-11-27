//! Manual tests of wallets signing with a real Ledger Bitcoin app, run on Speculos (Ledger's
//! device simulator). They are `#[ignore]`d: they need the setup described in
//! `tests/ledger/README.md` and are run with `--ignored`.
//!
//! The wallet only has the Ledger's public key: both sides (colored and vanilla) live under the
//! one standard BIP-86 account, so the stock `tr(@0/**)` policy signs everything, with no
//! wallet policy registration. Vanilla uses keychain 1 (the one the Ledger treats as change) and
//! colored keychain 0.
//!
//! The multisig tests need a registered wallet policy per side, as the stock app signs no
//! multisig otherwise. The Ledger cosigner overrides the keychain layout of its `Cosigner` to
//! have both sides on the standard account (the default colored account, coin type 827167',
//! can't be exported by the app).
//!
//! Environment (all optional):
//! - `LEDGER_PY`: the Python interpreter with `tests/ledger/requirements.txt` installed
//!   (default: `python3`)
//! - `LEDGER_SIGNER`: the signer script (default: `tests/ledger/ledger_sign.py`)
//! - `LEDGER_SCREENS`: file where the screens the device showed while signing are appended
//!   (default: `<temp dir>/rgb-lib-ledger-screens.log`)
//! - `LEDGER_HOST`, `LEDGER_APDU_PORT`, `LEDGER_API_PORT`: where Speculos listens (default:
//!   127.0.0.1, 9999, 5001)

use super::*;
use std::process::Command;

fn run_signer(args: &[&str]) -> String {
    let python = std::env::var("LEDGER_PY").unwrap_or_else(|_| s!("python3"));
    let signer = std::env::var("LEDGER_SIGNER").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ledger/ledger_sign.py").to_string()
    });
    let out = Command::new(python)
        .arg(signer)
        .args(args)
        .output()
        .expect("could not run the signer (see tests/ledger/README.md)");
    assert!(
        out.status.success(),
        "signer failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

// a unique temporary file path
fn ledger_tmp(ext: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "rgb-lib-ledger-{}-{}.{ext}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ))
}

// the file where the screens shown by the device are logged
fn ledger_screens() -> String {
    std::env::var("LEDGER_SCREENS").unwrap_or_else(|_| {
        std::env::temp_dir()
            .join("rgb-lib-ledger-screens.log")
            .to_string_lossy()
            .to_string()
    })
}

// sign a PSBT on the Ledger, then finalize it with the wallet
fn ledger_sign(wallet: &Wallet, psbt: &str) -> String {
    let (psbt_in, psbt_out) = (ledger_tmp("in"), ledger_tmp("out"));
    fs::write(&psbt_in, psbt).unwrap();
    let signed_inputs = run_signer(&[
        "sign",
        &psbt_in.to_string_lossy(),
        &psbt_out.to_string_lossy(),
        &ledger_screens(),
    ]);
    println!("ledger signed {} input(s)", signed_inputs.trim());
    let signed = fs::read_to_string(&psbt_out).unwrap().trim().to_string();
    let _ = fs::remove_file(psbt_in);
    let _ = fs::remove_file(psbt_out);
    wallet.finalize_psbt(signed, None).unwrap()
}

#[cfg(feature = "electrum")]
fn ledger_keys() -> SinglesigKeys {
    let info: Value = serde_json::from_str(&run_signer(&["info"])).unwrap();
    let xpub = info["xpub"].as_str().unwrap().to_string();
    // vanilla keychain 1 (the Ledger's change keychain), colored keychain 0, one account
    SinglesigKeys {
        account_xpub_vanilla: xpub.clone(),
        account_xpub_colored: xpub,
        vanilla_keychain: Some(1),
        keychain_layout: KeychainLayoutOverrides {
            colored_keychain: Some(0),
            colored_coin_type: Some(1),
            vanilla_coin_type: Some(1),
        },
        master_fingerprint: info["fp"].as_str().unwrap().to_string(),
        mnemonic: None,
        witness_version: WitnessVersion::Taproot,
    }
}

#[cfg(feature = "electrum")]
#[test]
#[ignore = "needs a Ledger app on Speculos, see tests/ledger/README.md"]
#[parallel]
#[serial(ledger, evm)]
fn ledger_speculos_bridge() {
    initialize();

    // ERC-20 and bridge contract on anvil
    let token_contract = deploy_test_erc20("Bridged Token", "BRG", 18, 1_000_000);
    let bridge_contract = deploy_bridge(&token_contract.address);

    // the Ledger wallet is the BFA issuer and minter, as the bridge wallet is
    let mut wallet = get_test_wallet_raw(&ledger_keys(), None, BitcoinNetwork::Regtest);
    let online = wallet.go_online(test_go_online_options(None)).unwrap();
    fund_wallet(wallet.get_address().unwrap());
    let psbt = wallet
        .create_utxos_begin(online, false, None, None, FEE_RATE, false, false)
        .unwrap();
    wallet
        .create_utxos_end(online, ledger_sign(&wallet, &psbt))
        .unwrap();
    mine(false);
    let mut party = party!(wallet, online);
    let mut rcv_party = get_funded_party!();

    let asset = party.issue_asset_bfa(3, bridge_contract.address.clone(), None);
    println!("issued BFA {}", asset.asset_id);

    // MINT to a regular wallet: lock on the EVM chain, recipient accepts, Ledger signs mint_end
    let receive_data = rcv_party.blind_receive();
    let recipient = Recipient {
        assignment: Assignment::Fungible(AMOUNT),
        recipient_id: receive_data.recipient_id.clone(),
        witness_data: None,
        transport_endpoints: TRANSPORT_ENDPOINTS.clone(),
        public_key: Some(receive_data.public_key.clone()),
        expiration_timestamp: None,
        encryption: Encryption::Optional,
    };
    let res = party.mint_begin(online, &asset.asset_id, recipient);
    erc20_approve(&token_contract.address, &bridge_contract.address, AMOUNT);
    bridge_funds_in(&bridge_contract.address, AMOUNT, &mint_lock_id(&res));
    evm_mine(EVM_FINALITY_DEPTH);
    rcv_party.wait_for_refresh(None);
    let signed = ledger_sign(&party.wallet, &res.psbt);
    party.mint_end(online, signed);
    println!("mint broadcast");
    mine(false);
    rcv_party.refresh_all();
    party.refresh_all();
    assert_eq!(rcv_party.get_asset_balance(&asset.asset_id).settled, AMOUNT);
    println!("mint OK: receiver holds {AMOUNT}");

    // TRANSFER back to the Ledger wallet (it receives)
    let back = 40;
    let receive_data = party.blind_receive();
    let recipient_map = HashMap::from([(
        asset.asset_id.clone(),
        vec![Recipient {
            assignment: Assignment::Fungible(back),
            recipient_id: receive_data.recipient_id.clone(),
            public_key: Some(receive_data.public_key.clone()),
            expiration_timestamp: Some(receive_data.expiration_timestamp),
            encryption: Encryption::Optional,
            witness_data: None,
            transport_endpoints: TRANSPORT_ENDPOINTS.clone(),
        }],
    )]);
    rcv_party.send(recipient_map, FEE_RATE, None);
    party.refresh_all();
    rcv_party.refresh_all();
    mine(false);
    party.refresh_all();
    rcv_party.refresh_all();
    assert_eq!(party.get_asset_balance(&asset.asset_id).settled, back);
    println!("receive OK: Ledger wallet holds {back}");

    // TRANSFER from the Ledger wallet (send_begin / Ledger / send_end)
    let out = 15;
    let receive_data = rcv_party.blind_receive();
    let recipient_map = HashMap::from([(
        asset.asset_id.clone(),
        vec![Recipient {
            assignment: Assignment::Fungible(out),
            recipient_id: receive_data.recipient_id.clone(),
            public_key: Some(receive_data.public_key.clone()),
            expiration_timestamp: Some(receive_data.expiration_timestamp),
            encryption: Encryption::Optional,
            witness_data: None,
            transport_endpoints: TRANSPORT_ENDPOINTS.clone(),
        }],
    )]);
    let begin = party
        .wallet
        .send_begin(
            online,
            recipient_map,
            false,
            FEE_RATE,
            MIN_CONFIRMATIONS,
            default_send_expiration(),
            Some(PROXY_ENDPOINT.clone()),
            false,
        )
        .unwrap();
    let signed = ledger_sign(&party.wallet, &begin.psbt);
    party.wallet.send_end(online, signed).unwrap();
    rcv_party.refresh_all();
    party.refresh_all();
    mine(false);
    rcv_party.refresh_all();
    party.refresh_all();
    assert_eq!(party.get_asset_balance(&asset.asset_id).settled, back - out);
    println!("send OK: Ledger wallet holds {}", back - out);

    // BURN from the Ledger wallet (what the bridge sees as a redemption)
    let burn = 10;
    let begin = party
        .wallet
        .burn_begin(
            online,
            asset.asset_id.clone(),
            burn,
            Some(s!(
                "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12"
            )),
            FEE_RATE,
            MIN_CONFIRMATIONS,
            false,
        )
        .unwrap();
    let signed = ledger_sign(&party.wallet, &begin.psbt);
    party.wallet.burn_end(online, signed).unwrap();
    mine(false);
    party.refresh_all();
    let bal = party.get_asset_balance(&asset.asset_id);
    println!("burn done, Ledger wallet balance: {bal:?}");
    assert_eq!(bal.settled, back - out - burn);
}

#[cfg(feature = "electrum")]
#[test]
#[ignore = "needs a Ledger app on Speculos, see tests/ledger/README.md"]
#[parallel]
#[serial(ledger)]
fn ledger_speculos_standard_policy() {
    initialize();

    let keys = ledger_keys();
    let mut wallet = get_test_wallet_raw(&keys, None, BitcoinNetwork::Regtest);
    let online = wallet.go_online(test_go_online_options(None)).unwrap();
    println!("descriptors: {:?}", wallet.get_descriptors());

    // fund the vanilla side (keychain 1), then create colored UTXOs (keychain 0), Ledger signs
    fund_wallet(wallet.get_address().unwrap());
    let psbt = wallet
        .create_utxos_begin(online, false, None, None, FEE_RATE, false, false)
        .unwrap();
    let n = wallet
        .create_utxos_end(online, ledger_sign(&wallet, &psbt))
        .unwrap();
    println!("created {n} colored UTXOs");
    mine(false);

    // plain BTC send, Ledger signs
    let mut rcv_party = get_funded_party!();
    let psbt = wallet
        .send_btc_begin(
            online,
            rcv_party.get_address(),
            1000,
            FEE_RATE,
            false,
            false,
        )
        .unwrap();
    let txid = wallet
        .send_btc_end(online, ledger_sign(&wallet, &psbt))
        .unwrap();
    println!("BTC send txid {txid}");
    mine(false);

    // RGB send: spends a colored (keychain 1) input, Ledger signs
    let asset = wallet
        .issue_asset_nia(s!("LDG"), s!("Ledger"), 0, vec![1000])
        .unwrap();
    let receive_data = rcv_party.blind_receive();
    let recipient_map = HashMap::from([(
        asset.asset_id.clone(),
        vec![Recipient {
            assignment: Assignment::Fungible(66),
            recipient_id: receive_data.recipient_id.clone(),
            public_key: Some(receive_data.public_key.clone()),
            expiration_timestamp: Some(receive_data.expiration_timestamp),
            encryption: Encryption::Optional,
            witness_data: None,
            transport_endpoints: TRANSPORT_ENDPOINTS.clone(),
        }],
    )]);
    let begin = wallet
        .send_begin(
            online,
            recipient_map,
            false,
            FEE_RATE,
            MIN_CONFIRMATIONS,
            default_send_expiration(),
            Some(PROXY_ENDPOINT.clone()),
            false,
        )
        .unwrap();
    let res = wallet
        .send_end(online, ledger_sign(&wallet, &begin.psbt))
        .unwrap();
    println!("RGB send txid {}", res.txid);

    // settle
    rcv_party.refresh_all();
    wallet
        .refresh(online, Some(asset.asset_id.clone()), vec![], false)
        .unwrap();
    mine(false);
    rcv_party.refresh_all();
    wallet
        .refresh(online, Some(asset.asset_id.clone()), vec![], false)
        .unwrap();
    let rcv_balance = rcv_party.get_asset_balance(&asset.asset_id);
    println!("receiver balance: {rcv_balance:?}");
    assert_eq!(rcv_balance.settled, 66);
}

// A 2-of-3 multisig spend co-signed by the Ledger, for one side of the wallet. The multisig
// descriptors are the ones rgb-lib builds; the Ledger cosigner has the standard account for both
// sides (colored keychain 0, vanilla keychain 1) and signs through a registered wallet policy per
// side (the user approves each registration on the device), a software cosigner signs the second
// share, and the miniscript finalizer checks the signatures.
#[cfg(feature = "electrum")]
fn ledger_multisig_spend(colored: bool) {
    use bdk_wallet::bitcoin::{
        Amount as BtcAmount, TxIn, XOnlyPublicKey,
        absolute::LockTime,
        taproot::{Signature as TapSignature, TapLeafHash},
        transaction::Version,
    };

    let net = BitcoinNetwork::Regtest;
    let info: Value = serde_json::from_str(&run_signer(&["info"])).unwrap();
    let ledger_xpub = info["xpub"].as_str().unwrap().to_string();
    let k1 = generate_keys(net, WitnessVersion::Taproot);
    let k2 = generate_keys(net, WitnessVersion::Taproot);
    // the Ledger has the standard account only: both sides on it, on distinct keychains
    let ledger = Cosigner {
        account_xpub_vanilla: ledger_xpub.clone(),
        account_xpub_colored: ledger_xpub,
        vanilla_keychain: Some(1),
        keychain_layout: KeychainLayoutOverrides {
            colored_keychain: Some(0),
            colored_coin_type: Some(1),
            vanilla_coin_type: Some(1),
        },
        master_fingerprint: info["fp"].as_str().unwrap().to_string(),
    };
    let keys = MultisigKeys::new(
        vec![
            ledger,
            Cosigner::from_keys(&k1, None),
            Cosigner::from_keys(&k2, None),
        ],
        2,
        2,
    );
    let descriptors = keys.build_descriptors(net).unwrap();
    let (descriptor, funded, other) = if colored {
        (
            &descriptors.colored,
            KeychainKind::External,
            KeychainKind::Internal,
        )
    } else {
        (
            &descriptors.vanilla,
            KeychainKind::Internal,
            KeychainKind::External,
        )
    };
    println!("descriptor: {descriptor}");

    // an offline BDK wallet on the multisig descriptors, with a fabricated funding transaction
    let mut bdk_wallet =
        BdkWallet::create(descriptors.colored.clone(), descriptors.vanilla.clone())
            .network(BdkNetwork::from(net))
            .create_wallet_no_persist()
            .unwrap();
    let funded_addr = bdk_wallet.reveal_next_address(funded).address;
    let rcv_addr = bdk_wallet.reveal_next_address(other).address;
    let funding = bdk_wallet::bitcoin::Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: Txid::from_str(&"11".repeat(32)).unwrap(),
                vout: 0,
            },
            ..Default::default()
        }],
        output: vec![TxOut {
            value: BtcAmount::from_sat(100_000),
            script_pubkey: funded_addr.script_pubkey(),
        }],
    };
    let outpoint = OutPoint {
        txid: funding.compute_txid(),
        vout: 0,
    };
    bdk_wallet.apply_unconfirmed_txs([(std::sync::Arc::new(funding), 1_000)]);
    let mut builder = bdk_wallet.build_tx();
    builder
        .manually_selected_only()
        .add_utxo(outpoint)
        .unwrap()
        .add_recipient(rcv_addr.script_pubkey(), BtcAmount::from_sat(50_000))
        .fee_rate(FeeRate::from_sat_per_vb(2).unwrap());
    let mut psbt = builder.finish().unwrap();

    // the Ledger registers the policy of the descriptor and signs its share
    let (descriptor_file, psbt_file, sigs_file) =
        (ledger_tmp("desc"), ledger_tmp("psbt"), ledger_tmp("sigs"));
    fs::write(&descriptor_file, descriptor).unwrap();
    fs::write(&psbt_file, psbt.to_string()).unwrap();
    let signed_inputs = run_signer(&[
        "ms-sign",
        &descriptor_file.to_string_lossy(),
        &psbt_file.to_string_lossy(),
        &sigs_file.to_string_lossy(),
        &ledger_screens(),
    ]);
    println!("ledger signed {} input(s)", signed_inputs.trim());
    let sigs: Vec<Value> = serde_json::from_str(&fs::read_to_string(&sigs_file).unwrap()).unwrap();
    assert_eq!(sigs.len(), 1);
    let ledger_sig = &sigs[0];
    psbt.inputs[0].tap_script_sigs.insert(
        (
            XOnlyPublicKey::from_str(ledger_sig["pubkey"].as_str().unwrap()).unwrap(),
            TapLeafHash::from_str(ledger_sig["leaf"].as_str().unwrap()).unwrap(),
        ),
        TapSignature::from_slice(&hex::decode(ledger_sig["sig"].as_str().unwrap()).unwrap())
            .unwrap(),
    );
    for file in [descriptor_file, psbt_file, sigs_file] {
        let _ = fs::remove_file(file);
    }

    // a software cosigner signs the other share
    create_test_data_dir();
    let cosigner_wallet = Wallet::new(
        get_test_wallet_data(&get_test_data_dir_string()),
        SinglesigKeys::from_keys(&k1, None),
    )
    .unwrap();
    let sign_options = SignOptions {
        trust_witness_utxo: true,
        ..Default::default()
    };
    psbt = Psbt::from_str(
        &cosigner_wallet
            .sign_psbt(psbt.to_string(), Some(sign_options.clone()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(psbt.inputs[0].tap_script_sigs.len(), 2);

    // the finalizer checks the signatures: 3 key slots (one empty), the script and the control block
    assert!(bdk_wallet.finalize_psbt(&mut psbt, sign_options).unwrap());
    let tx = psbt.extract_tx().unwrap();
    assert_eq!(tx.input[0].witness.len(), 5);
}

#[cfg(feature = "electrum")]
#[test]
#[ignore = "needs a Ledger app on Speculos, see tests/ledger/README.md"]
#[parallel]
#[serial(ledger)]
fn ledger_speculos_multisig_vanilla() {
    ledger_multisig_spend(false);
}

#[cfg(feature = "electrum")]
#[test]
#[ignore = "needs a Ledger app on Speculos, see tests/ledger/README.md"]
#[parallel]
#[serial(ledger)]
fn ledger_speculos_multisig_colored() {
    ledger_multisig_spend(true);
}

// The stock app doesn't export the xPub of the default colored account of a multisig wallet (coin
// type 827167'), not even with the user confirming on the device: a Ledger cosigner needs the
// keychain layout override of the cosigner, putting the colored side on the standard account.
#[cfg(feature = "electrum")]
#[test]
#[ignore = "needs a Ledger app on Speculos, see tests/ledger/README.md"]
#[parallel]
#[serial(ledger)]
fn ledger_speculos_multisig_colored_account_refused() {
    let export = |path: &str| -> Value {
        serde_json::from_str(&run_signer(&["xpub", path, &ledger_screens()])).unwrap()
    };
    // the standard account is exported
    assert!(export("m/86'/1'/0'")["xpub"].is_string());
    // the colored account of a multisig wallet is refused (status 0x6a82)
    let colored = export("m/86'/827167'/0'");
    println!("colored account export: {colored}");
    assert_eq!(colored["xpub"], Value::Null);
    assert!(colored["error"].as_str().unwrap().contains("0x6a82"));
}
