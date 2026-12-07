mod protocol;
mod transaction;

use std::{error::Error, io};

use dogeos_evm2::{
    DogeOSBlockEnv, DogeOSBlockExt, DogeOSEvm, DogeOSFactory, DogeOSSpecId,
    evm2::{
        bytecode::Bytecode,
        evm::{AccountInfo, EmptyDB, InMemoryDB},
    },
    l1block::{L1_GAS_PRICE_ORACLE_ADDRESS, L1BlockInfo, L1FeeError},
    primitives::{Address, B256, Bytes, U256, hex},
};
use protocol::{Request, VERSION};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    let response = execute(request)?;
    serde_json::to_writer(io::stdout().lock(), &response)?;
    Ok(())
}

fn execute(request: Request) -> Result<Value> {
    let (version, fork) = match &request {
        Request::Transaction { version, fork, .. }
        | Request::Sequence { version, fork, .. }
        | Request::L1Fee { version, fork, .. } => (*version, fork.as_str()),
    };
    if version != VERSION {
        return Err(format!("unsupported protocol version {version}").into());
    }
    let spec = match fork {
        "shanghai" => DogeOSSpecId::SHANGHAI,
        "Shanghai" => return Err("unknown fork Shanghai".into()),
        _ => fork.parse().map_err(|_| format!("unknown fork {fork}"))?,
    };

    let result = match request {
        Request::Transaction { input, .. } => {
            let mut evm = build_evm(spec, input.chain_id, input.block, input.pre_state)?;
            transaction::transact(&mut evm, input.tx)?
        }
        Request::Sequence { input, .. } => {
            if input.transactions.len() < 2 {
                return Err("a sequence needs at least two transactions".into());
            }
            let mut evm = build_evm(spec, input.chain_id, input.block, input.pre_state)?;
            let steps = input
                .transactions
                .into_iter()
                .map(|tx| transaction::transact(&mut evm, tx))
                .collect::<Result<Vec<_>>>()?;
            json!({"steps": steps})
        }
        Request::L1Fee { input, .. } => fee(spec, input)?,
    };
    Ok(json!({"version": VERSION, "result": result}))
}

fn build_evm(
    spec: DogeOSSpecId,
    chain_id: u64,
    block: protocol::Block,
    pre_state: protocol::World,
) -> Result<DogeOSEvm<'static>> {
    let prevrandao = block.prevrandao.as_deref().map(hash).transpose()?;
    let block = DogeOSBlockEnv {
        number: U256::from(block.number),
        timestamp: U256::from(block.timestamp),
        gas_limit: U256::from(block.gas_limit),
        basefee: U256::from(block.base_fee),
        beneficiary: address(&block.beneficiary)?,
        difficulty: word(&block.difficulty)?,
        prevrandao: prevrandao.map_or(U256::ZERO, hash_to_word),
        ext: DogeOSBlockExt {
            prevrandao_present: prevrandao.is_some(),
        },
        ..DogeOSBlockEnv::default()
    };
    let mut evm = DogeOSFactory::new(chain_id).create(spec, block, EmptyDB::default());
    // Seed the accepted overlay so snapshots include untouched accounts and slots.
    let db = evm.overlay_db_mut();
    for (addr, account) in pre_state {
        let addr = address(&addr)?;
        let raw = bytes(&account.code)?;
        let code = if raw.len() == 23 && raw.starts_with(&[0xef, 0x01, 0x00]) {
            Bytecode::new_raw_checked(raw)?
        } else {
            Bytecode::new_legacy(raw)
        };
        let mut info = AccountInfo::default().with_balance(word(&account.balance)?);
        info.nonce = account.nonce;
        info.code_hash = code.hash_slow();
        info.code = Some(code);
        db.insert_account_info(&addr, info);
        for (slot, value) in account.storage {
            db.insert_account_storage(&addr, &hash_to_word(hash(&slot)?), &slot_value(&value)?);
        }
    }
    Ok(evm)
}

fn world(evm: &DogeOSEvm<'_>) -> Result<protocol::World> {
    let cache = &evm.overlay_db().cache;
    let mut world = protocol::World::new();
    for (addr, info) in &cache.accounts {
        let Some(info) = info else { continue };
        let code = cache
            .contracts
            .get(&info.code_hash)
            .ok_or_else(|| format!("missing cached code for {addr} ({})", info.code_hash))?;
        let storage = cache
            .storage
            .get(addr)
            .into_iter()
            .flat_map(|account| &account.slots)
            .filter(|(_, value)| !value.is_zero())
            .map(|(slot, value)| (format!("0x{slot:064x}"), value.to_string()))
            .collect();
        world.insert(
            hex::encode_prefixed(addr),
            protocol::Account {
                balance: info.balance.to_string(),
                nonce: info.nonce,
                code: hex::encode_prefixed(code.original_byte_slice()),
                storage,
            },
        );
    }
    Ok(world)
}

fn fee(spec: DogeOSSpecId, input: protocol::Fee) -> Result<Value> {
    let mut db = InMemoryDB::default();
    for (slot, value) in input.oracle_storage {
        db.insert_account_storage(
            &L1_GAS_PRICE_ORACLE_ADDRESS,
            &hash_to_word(hash(&slot)?),
            &slot_value(&value)?,
        );
    }
    let oracle = L1BlockInfo::try_fetch(&mut db, spec)?;
    let outcome = oracle.try_calculate_tx_l1_cost(
        &bytes(&input.rlp)?,
        spec,
        input.compression_ratio.as_deref().map(word).transpose()?,
        input.compressed_size,
    );
    Ok(match outcome {
        Ok(value) => {
            json!({"status":"success", "fee":value.to_string(), "reason":null, "error_data":null})
        }
        Err(error) => {
            let (reason, data) = match error {
                L1FeeError::MissingOracleValue => ("missing_oracle_value", json!({})),
                L1FeeError::MissingCompressionRatio => ("missing_compression_ratio", json!({})),
                L1FeeError::InvalidCompressionRatio(ratio) => (
                    "invalid_compression_ratio",
                    json!({"ratio":ratio.to_string()}),
                ),
                L1FeeError::MissingCompressedSize => ("missing_compressed_size", json!({})),
                L1FeeError::InvalidCompressedSize {
                    compressed_size,
                    tx_size,
                } => (
                    "invalid_compressed_size",
                    json!({"compressed_size":compressed_size, "tx_size":tx_size}),
                ),
            };
            json!({"status":"error", "fee":null, "reason":reason, "error_data":data})
        }
    })
}

fn slot_value(text: &str) -> Result<U256> {
    let value = word(text)?;
    if value.is_zero() {
        return Err("zero storage slots must be omitted".into());
    }
    Ok(value)
}

fn word(text: &str) -> Result<U256> {
    if text.is_empty()
        || (text.starts_with('0') && text != "0")
        || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("invalid decimal word {text:?}").into());
    }
    Ok(U256::from_str_radix(text, 10)?)
}

fn address(text: &str) -> Result<Address> {
    Ok(Address::try_from(bytes(text)?.as_ref())?)
}

fn hash(text: &str) -> Result<B256> {
    Ok(B256::try_from(bytes(text)?.as_ref())?)
}

fn hash_to_word(hash: B256) -> U256 {
    U256::from_be_bytes(hash.0)
}

fn bytes(text: &str) -> Result<Bytes> {
    let digits = text.strip_prefix("0x").ok_or("missing 0x prefix")?;
    if !digits
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("invalid lowercase hexadecimal {text:?}").into());
    }
    Ok(hex::decode(digits)?.into())
}
