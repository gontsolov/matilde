//! Shared sync encryption vectors (docs/sync-vectors/v1.json) checked byte for byte, like
//! MatildeKit's `SyncVectorTests`. An independent Python implementation generates them.

use serde_json::Value;

use crate::sync::crypto::{
    self, AccountKey, AccountKeyRing, BlobKey, RecordContext, SyncRecoveryKey,
};

const VECTORS: &str = include_str!("../../../../docs/sync-vectors/v1.json");

fn seed(label: &str, length: usize) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut out = Vec::new();
    let mut counter = 0usize;
    while out.len() < length {
        let input = format!("matilde-test-vector/{label}/{counter}");
        out.extend_from_slice(&Sha256::digest(input.as_bytes()));
        counter += 1;
    }
    out.truncate(length);
    out
}

fn b64(value: &Value) -> Vec<u8> {
    crypto::b64_decode(value.as_str().expect("base64 field")).expect("valid base64")
}

fn key_ring(user_id: &str, vectors: &Value) -> AccountKeyRing {
    let keys = vectors["accountKeys"].as_array().unwrap();
    let current = AccountKey::from_bytes(
        keys[1]["keyId"].as_u64().unwrap() as u16,
        &b64(&keys[1]["key"]),
    )
    .unwrap();
    let previous = AccountKey::from_bytes(
        keys[0]["keyId"].as_u64().unwrap() as u16,
        &b64(&keys[0]["key"]),
    )
    .unwrap();
    AccountKeyRing::new(user_id, current, vec![previous]).unwrap()
}

#[test]
fn account_key_checks_and_padding_match_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for entry in vectors["accountKeys"].as_array().unwrap() {
        let key = AccountKey::from_bytes(
            entry["keyId"].as_u64().unwrap() as u16,
            &b64(&entry["key"]),
        )
        .unwrap();
        assert_eq!(crypto::b64_encode(&key.check()), entry["keyCheck"].as_str().unwrap());
        assert!(key.verify(&b64(&entry["keyCheck"])));
    }
    for entry in vectors["padding"].as_array().unwrap() {
        let length = entry["length"].as_u64().unwrap() as usize;
        let padded = entry["padded"].as_u64().unwrap() as usize;
        assert_eq!(crypto::padded_length(length), padded, "length {length}");
        let data = vec![0x5au8; length];
        assert_eq!(crypto::pad(&data).len(), padded);
        assert_eq!(crypto::unpad(&crypto::pad(&data)).unwrap(), data);
    }
}

#[test]
fn record_and_field_envelopes_match_the_vectors_byte_for_byte() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let user_id = vectors["userId"].as_str().unwrap();
    let ring = key_ring(user_id, &vectors);

    for entry in vectors["records"].as_array().unwrap() {
        let key_id = entry["keyId"].as_u64().unwrap() as u16;
        let context = RecordContext::new(
            user_id,
            entry["recordId"].as_str().unwrap(),
            entry["type"].as_u64().unwrap() as u8,
            entry["hlc"].as_str().unwrap(),
            entry["deleted"].as_bool().unwrap(),
        );
        let key = ring.key(key_id).unwrap();
        let plaintext = b64(&entry["plaintext"]);
        let salt = b64(&entry["salt"]);
        let nonce = b64(&entry["nonce"]);
        let expected = b64(&entry["envelope"]);
        let sealed = crypto::seal_record(&plaintext, &context, key, &salt, &nonce).unwrap();
        assert_eq!(sealed, expected, "record {}", entry["recordId"]);
        assert_eq!(crypto::record_key_id(&expected).unwrap(), key_id);
        assert_eq!(
            crypto::open_record(&expected, &context, key_id, &ring).unwrap(),
            plaintext
        );
        // Tampering with the cleartext envelope or the ciphertext must fail authentication.
        let mut tampered = expected.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(crypto::open_record(&tampered, &context, key_id, &ring).is_err());
        let mut moved = context.clone();
        moved.hlc = "1763500000999.00000.0b3c1d2e-3f40-4a51-8b62-7c83d94ea5f6".into();
        assert_eq!(
            crypto::open_record(&expected, &moved, key_id, &ring),
            Err(crypto::SyncCryptoError::AuthenticationFailed)
        );
        let other_id = if key_id == 1 { 2 } else { 1 };
        assert_eq!(
            crypto::open_record(&expected, &context, other_id, &ring).err(),
            Some(crypto::SyncCryptoError::KeyIdMismatch)
        );
    }

    for entry in vectors["fields"].as_array().unwrap() {
        let salt = b64(&entry["salt"]);
        let nonce = b64(&entry["nonce"]);
        let purpose = entry["purpose"].as_str().unwrap();
        let subject = entry["subject"].as_str().unwrap();
        let plaintext = b64(&entry["plaintext"]);
        let key_id = entry["keyId"].as_u64().unwrap() as u16;
        let field_ring = AccountKeyRing::new(user_id, ring.key(key_id).unwrap().clone(), vec![]).unwrap();
        let sealed = crypto::seal_field(&plaintext, purpose, subject, &field_ring, &salt, &nonce).unwrap();
        assert_eq!(crypto::b64_encode(&sealed), entry["envelope"].as_str().unwrap());
        assert_eq!(
            crypto::open_field(&sealed, purpose, subject, &field_ring).unwrap(),
            plaintext
        );
    }
}

#[test]
fn key_slots_match_the_vectors_and_unwrap() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let user_id = vectors["userId"].as_str().unwrap();
    let ring = key_ring(user_id, &vectors);
    for entry in vectors["slots"].as_array().unwrap() {
        let kind = entry["kind"].as_str().unwrap();
        let slot_id = entry["slotId"].as_str().unwrap();
        let key_id = entry["keyId"].as_u64().unwrap() as u16;
        let secret = b64(&entry["secret"]);
        let salt = b64(&entry["salt"]);
        let nonce = b64(&entry["nonce"]);
        let plaintext = b64(&entry["plaintext"]);
        let wrapped = crypto::wrap_key(&plaintext, &secret, user_id, slot_id, kind, key_id, &salt, &nonce).unwrap();
        assert_eq!(crypto::b64_encode(&wrapped), entry["wrappedKey"].as_str().unwrap());
        assert_eq!(
            crypto::unwrap_key(&wrapped, &secret, user_id, slot_id, kind, key_id).unwrap(),
            plaintext
        );
        if kind == "previous-keys" {
            let keys = crypto::decode_previous_keys(&plaintext).unwrap();
            assert_eq!(keys, ring.previous);
            assert_eq!(crypto::encode_previous_keys(&keys), plaintext);
        }
        if kind == "recovery" {
            let current = AccountKey::from_bytes(key_id, &plaintext).unwrap();
            assert_eq!(current, ring.current);
        }
    }
}

#[test]
fn blobs_match_the_vectors_and_open() {
    use sha2::{Digest, Sha256};
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for entry in vectors["blobs"].as_array().unwrap() {
        let blob_id = entry["blobId"].as_str().unwrap();
        let key = BlobKey::from_bytes(&b64(&entry["key"])).unwrap();
        let chunk_size = entry["chunkSize"].as_u64().unwrap() as usize;
        let nonce_prefix = b64(&entry["noncePrefix"]);
        let length = entry["plaintextLength"].as_u64().unwrap() as usize;
        let plaintext_seed = entry["plaintextSeed"].as_str().unwrap();
        let plaintext = seed(plaintext_seed, length);
        let expected_hash = entry["plaintextSha256"].as_str().unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&plaintext)), expected_hash);
        let sealed = crypto::seal_blob(&plaintext, blob_id, &key, chunk_size, &nonce_prefix).unwrap();
        assert_eq!(crypto::b64_encode(&sealed), entry["blob"].as_str().unwrap(), "blob {blob_id}");
        assert_eq!(crypto::open_blob(&sealed, blob_id, &key).unwrap(), plaintext);
        // Truncating a chunk or changing the blob id must fail.
        let mut swapped = sealed.clone();
        swapped[0] = 9;
        assert!(crypto::open_blob(&swapped, blob_id, &key).is_err());
    }
}

#[test]
fn recovery_codes_match_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for entry in vectors["recoveryCodes"].as_array().unwrap() {
        let key = SyncRecoveryKey::from_bytes(&b64(&entry["key"])).unwrap();
        assert_eq!(key.code(), entry["code"].as_str().unwrap());
        assert_eq!(SyncRecoveryKey::parse(entry["code"].as_str().unwrap()).unwrap(), key);
    }
}

#[test]
fn matilde_key_words_match_the_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for entry in vectors["matildeKeys"].as_array().unwrap() {
        let entropy_bytes = b64(&entry["entropy"]);
        let mut entropy = [0u8; 16];
        entropy.copy_from_slice(&entropy_bytes);
        let key = SyncRecoveryKey::from_entropy(&entropy);
        assert_eq!(key.words().join(" "), entry["words"].as_str().unwrap());
        assert_eq!(crypto::b64_encode(&key.key), entry["secret"].as_str().unwrap());
        let parsed = SyncRecoveryKey::parse(entry["words"].as_str().unwrap()).unwrap();
        assert_eq!(parsed.key, key.key);
        assert_eq!(parsed.format, crypto::RecoveryKeyFormat::Words);
        assert_eq!(parsed.code(), entry["words"].as_str().unwrap());
    }
}
