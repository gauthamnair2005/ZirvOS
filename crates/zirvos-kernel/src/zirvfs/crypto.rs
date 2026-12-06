//! Pure-Rust Cryptographic Primitives for **ZirvFS v2.0** & **Zirvium Security**
//! (`#![no_std]`, zero external crates).
//!
//! Implements:
//! - **RFC 8439 ChaCha20** stream cipher (256-bit key, 96-bit nonce, 32-bit block counter)
//! - **RFC 8439 Poly1305** one-time 128-bit authenticator (constant-time 5×26-bit limb arithmetic)
//! - **RFC 8439 ChaCha20-Poly1305 AEAD** (`aead_seal`, `aead_open`) with constant-time tag check
//! - **RFC 2104 HMAC-SHA256** & **RFC 8018 PBKDF2-HMAC-SHA256** volume key derivation
//! - Volatile key zeroization (`zeroize`) and boot-time RFC 8439 test vector self-test.

use super::checksum::{sha256, Sha256};

/// Constant-time 16-byte tag comparison to prevent timing side-channels.
#[inline]
pub fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Volatile zeroization of sensitive key material in memory.
#[inline]
pub fn zeroize(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe {
            core::ptr::write_volatile(b as *mut u8, 0);
        }
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

#[inline(always)]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(16);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(12);

    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(8);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(7);
}

/// Compute a single 64-byte RFC 8439 ChaCha20 keystream block.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut init = [0u32; 16];
    init[0] = 0x6170_7865;
    init[1] = 0x3320_646e;
    init[2] = 0x7962_2d32;
    init[3] = 0x6b20_6574;
    for i in 0..8 {
        init[4 + i] = u32::from_le_bytes([
            key[i * 4],
            key[i * 4 + 1],
            key[i * 4 + 2],
            key[i * 4 + 3],
        ]);
    }
    init[12] = counter;
    init[13] = u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]);
    init[14] = u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]);
    init[15] = u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]);

    let mut working = init;
    for _ in 0..10 {
        quarter_round(&mut working, 0, 4, 8, 12);
        quarter_round(&mut working, 1, 5, 9, 13);
        quarter_round(&mut working, 2, 6, 10, 14);
        quarter_round(&mut working, 3, 7, 11, 15);
        quarter_round(&mut working, 0, 5, 10, 15);
        quarter_round(&mut working, 1, 6, 11, 12);
        quarter_round(&mut working, 2, 7, 8, 13);
        quarter_round(&mut working, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for i in 0..16 {
        let w = working[i].wrapping_add(init[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// XOR `data` in place with the ChaCha20 keystream starting at `initial_counter`.
pub fn chacha20_xor(key: &[u8; 32], initial_counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut counter = initial_counter;
    let mut off = 0usize;
    while off < data.len() {
        let ks = chacha20_block(key, counter, nonce);
        counter = counter.wrapping_add(1);
        let take = (data.len() - off).min(64);
        for i in 0..take {
            data[off + i] ^= ks[i];
        }
        off += take;
    }
}

/// Streaming RFC 8439 Poly1305 authenticator using constant-time 5×26-bit limbs.
struct Poly1305 {
    r: [u32; 5],
    s: [u32; 4],
    h: [u32; 5],
    buf: [u8; 16],
    buf_len: usize,
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let t0 = u32::from_le_bytes([key[0], key[1], key[2], key[3]]);
        let t1 = u32::from_le_bytes([key[4], key[5], key[6], key[7]]);
        let t2 = u32::from_le_bytes([key[8], key[9], key[10], key[11]]);
        let t3 = u32::from_le_bytes([key[12], key[13], key[14], key[15]]);

        let r0 = t0 & 0x03FF_FFFF;
        let r1 = ((t0 >> 26) | (t1 << 6)) & 0x03FF_FF03;
        let r2 = ((t1 >> 20) | (t2 << 12)) & 0x03FF_C0FF;
        let r3 = ((t2 >> 14) | (t3 << 18)) & 0x03F0_3FFF;
        let r4 = (t3 >> 8) & 0x000F_FFFF;

        let s = [
            u32::from_le_bytes([key[16], key[17], key[18], key[19]]),
            u32::from_le_bytes([key[20], key[21], key[22], key[23]]),
            u32::from_le_bytes([key[24], key[25], key[26], key[27]]),
            u32::from_le_bytes([key[28], key[29], key[30], key[31]]),
        ];

        Self {
            r: [r0, r1, r2, r3, r4],
            s,
            h: [0; 5],
            buf: [0; 16],
            buf_len: 0,
        }
    }

    fn block(&mut self, msg: &[u8; 16], hibit: u32) {
        let t0 = u32::from_le_bytes([msg[0], msg[1], msg[2], msg[3]]);
        let t1 = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]);
        let t2 = u32::from_le_bytes([msg[8], msg[9], msg[10], msg[11]]);
        let t3 = u32::from_le_bytes([msg[12], msg[13], msg[14], msg[15]]);

        let mut h0 = self.h[0] + (t0 & 0x03FF_FFFF);
        let mut h1 = self.h[1] + (((t0 >> 26) | (t1 << 6)) & 0x03FF_FFFF);
        let mut h2 = self.h[2] + (((t1 >> 20) | (t2 << 12)) & 0x03FF_FFFF);
        let mut h3 = self.h[3] + (((t2 >> 14) | (t3 << 18)) & 0x03FF_FFFF);
        let mut h4 = self.h[4] + ((t3 >> 8) | hibit);

        let r0 = self.r[0] as u64;
        let r1 = self.r[1] as u64;
        let r2 = self.r[2] as u64;
        let r3 = self.r[3] as u64;
        let r4 = self.r[4] as u64;

        let s1 = r1 * 5;
        let s2 = r2 * 5;
        let s3 = r3 * 5;
        let s4 = r4 * 5;

        let d0 = (h0 as u64) * r0
            + (h1 as u64) * s4
            + (h2 as u64) * s3
            + (h3 as u64) * s2
            + (h4 as u64) * s1;
        let mut d1 = (h0 as u64) * r1
            + (h1 as u64) * r0
            + (h2 as u64) * s4
            + (h3 as u64) * s3
            + (h4 as u64) * s2;
        let mut d2 = (h0 as u64) * r2
            + (h1 as u64) * r1
            + (h2 as u64) * r0
            + (h3 as u64) * s4
            + (h4 as u64) * s3;
        let mut d3 = (h0 as u64) * r3
            + (h1 as u64) * r2
            + (h2 as u64) * r1
            + (h3 as u64) * r0
            + (h4 as u64) * s4;
        let mut d4 = (h0 as u64) * r4
            + (h1 as u64) * r3
            + (h2 as u64) * r2
            + (h3 as u64) * r1
            + (h4 as u64) * r0;

        let mut c: u64 = d0 >> 26;
        h0 = (d0 as u32) & 0x03FF_FFFF;
        d1 += c;
        c = d1 >> 26;
        h1 = (d1 as u32) & 0x03FF_FFFF;
        d2 += c;
        c = d2 >> 26;
        h2 = (d2 as u32) & 0x03FF_FFFF;
        d3 += c;
        c = d3 >> 26;
        h3 = (d3 as u32) & 0x03FF_FFFF;
        d4 += c;
        c = d4 >> 26;
        h4 = (d4 as u32) & 0x03FF_FFFF;
        h0 += (c as u32) * 5;
        let c0 = h0 >> 26;
        h0 &= 0x03FF_FFFF;
        h1 += c0;

        self.h = [h0, h1, h2, h3, h4];
    }

    fn update(&mut self, mut data: &[u8]) {
        if self.buf_len > 0 {
            let take = (16 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 16 {
                let blk = self.buf;
                self.block(&blk, 1 << 24);
                self.buf_len = 0;
            }
        }
        while data.len() >= 16 {
            let mut blk = [0u8; 16];
            blk.copy_from_slice(&data[..16]);
            self.block(&blk, 1 << 24);
            data = &data[16..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn pad16(&mut self, len: usize) {
        let rem = len & 15;
        if rem != 0 {
            let zeros = [0u8; 16];
            self.update(&zeros[..16 - rem]);
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        if self.buf_len > 0 {
            let mut blk = [0u8; 16];
            blk[..self.buf_len].copy_from_slice(&self.buf[..self.buf_len]);
            blk[self.buf_len] = 1;
            self.block(&blk, 0);
        }

        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;
        let mut c = h1 >> 26;
        h1 &= 0x03FF_FFFF;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x03FF_FFFF;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x03FF_FFFF;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x03FF_FFFF;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03FF_FFFF;
        h1 += c;

        // Compute h - p = h + 5 - 2^130
        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x03FF_FFFF;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x03FF_FFFF;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x03FF_FFFF;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x03FF_FFFF;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

        // Select h if h < p, else g (constant-time mask)
        let mut mask = (g4 >> 31).wrapping_sub(1);
        g0 &= mask;
        g1 &= mask;
        g2 &= mask;
        g3 &= mask;
        let g4_m = g4 & mask;
        mask = !mask;
        h0 = (h0 & mask) | g0;
        h1 = (h1 & mask) | g1;
        h2 = (h2 & mask) | g2;
        h3 = (h3 & mask) | g3;
        h4 = (h4 & mask) | g4_m;

        // Reassemble 128-bit integer and add s mod 2^128
        let f0 = ((h0) | (h1 << 26)) as u64 + (self.s[0] as u64);
        let mut carry = f0 >> 32;
        let f1 = (((h1 >> 6) | (h2 << 20)) as u64) + (self.s[1] as u64) + carry;
        carry = f1 >> 32;
        let f2 = (((h2 >> 12) | (h3 << 14)) as u64) + (self.s[2] as u64) + carry;
        carry = f2 >> 32;
        let f3 = (((h3 >> 18) | (h4 << 8)) as u64) + (self.s[3] as u64) + carry;

        let mut tag = [0u8; 16];
        tag[0..4].copy_from_slice(&(f0 as u32).to_le_bytes());
        tag[4..8].copy_from_slice(&(f1 as u32).to_le_bytes());
        tag[8..12].copy_from_slice(&(f2 as u32).to_le_bytes());
        tag[12..16].copy_from_slice(&(f3 as u32).to_le_bytes());
        tag
    }
}

fn poly1305_aead_tag(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let otk_block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_block[..32]);

    let mut poly = Poly1305::new(&otk);
    poly.update(aad);
    poly.pad16(aad.len());
    poly.update(ciphertext);
    poly.pad16(ciphertext.len());
    poly.update(&(aad.len() as u64).to_le_bytes());
    poly.update(&(ciphertext.len() as u64).to_le_bytes());
    let tag = poly.finalize();
    zeroize(&mut otk);
    tag
}

/// Encrypt `data` in place with RFC 8439 ChaCha20-Poly1305 and return the 16-byte AEAD tag.
pub fn aead_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
    chacha20_xor(key, 1, nonce, data);
    poly1305_aead_tag(key, nonce, aad, data)
}

/// Authenticate & decrypt `data` in place with RFC 8439 ChaCha20-Poly1305.
/// Returns `false` (leaving `data` untouched!) if the tag fails verification.
pub fn aead_open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    data: &mut [u8],
    expected_tag: &[u8; 16],
) -> bool {
    let computed = poly1305_aead_tag(key, nonce, aad, data);
    if !ct_eq_16(&computed, expected_tag) {
        return false;
    }
    chacha20_xor(key, 1, nonce, data);
    true
}

/// Build a unique 96-bit AEAD nonce from `(nonce_txg, block_id)`.
#[inline]
pub fn block_nonce(nonce_txg: u64, block_id: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0..8].copy_from_slice(&nonce_txg.to_le_bytes());
    n[8..12].copy_from_slice(&(block_id as u32).to_le_bytes());
    n
}

/// RFC 2104 HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        let h = sha256(key);
        k_pad[..32].copy_from_slice(&h);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5Cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_pad[i];
        opad[i] ^= k_pad[i];
    }

    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(&inner_hash);
    let out = outer.finalize();
    zeroize(&mut k_pad);
    out
}

/// RFC 8018 PBKDF2-HMAC-SHA256 deriving a 256-bit ZirvFS master volume key.
pub fn pbkdf2_hmac_sha256(passphrase: &[u8], salt: &[u8; 16], iterations: u32) -> [u8; 32] {
    let iters = iterations.max(1);
    let mut salt_blk = [0u8; 20];
    salt_blk[..16].copy_from_slice(salt);
    salt_blk[16..20].copy_from_slice(&1u32.to_be_bytes());

    let mut u = hmac_sha256(passphrase, &salt_blk);
    let mut dk = u;
    for _ in 1..iters {
        u = hmac_sha256(passphrase, &u);
        for i in 0..32 {
            dk[i] ^= u[i];
        }
    }
    zeroize(&mut u);
    dk
}

/// Compute the 16-byte key verification tag stored in a ZirvFS v2.0 Uberblock.
pub fn compute_key_check_tag(key: &[u8; 32], volume_label: &[u8; 24]) -> [u8; 16] {
    let nonce = [0x5A, 0x49, 0x52, 0x56, 0, 0, 0, 0, 0, 0, 0, 1];
    let mut sentinel = *b"ZIRVFS2-KEY-OK!\0";
    aead_seal(key, &nonce, volume_label, &mut sentinel)
}

/// Verify a candidate 256-bit key against the Uberblock's stored key verification tag.
pub fn verify_key_check_tag(key: &[u8; 32], volume_label: &[u8; 24], expected: &[u8; 16]) -> bool {
    let got = compute_key_check_tag(key, volume_label);
    ct_eq_16(&got, expected)
}

/// Boot-time RFC 8439 Section 2.8.2 ChaCha20-Poly1305 & HMAC-SHA256 cryptographic self-test.
pub fn selftest_crypto() -> bool {
    let key: [u8; 32] = [
        0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
        0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e, 0x8f,
        0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
        0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f,
    ];
    let nonce: [u8; 12] = [
        0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
    ];
    let aad: [u8; 12] = [
        0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    ];
    let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let expected_ct_prefix: [u8; 8] = [0xd3, 0x1a, 0x8d, 0x34, 0x64, 0x8e, 0x60, 0xdb];
    let expected_tag: [u8; 16] = [
        0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a,
        0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60, 0x06, 0x91,
    ];

    let mut buf = *plaintext;
    let tag = aead_seal(&key, &nonce, &aad, &mut buf);
    if !ct_eq_16(&tag, &expected_tag) {
        return false;
    }
    if buf[..8] != expected_ct_prefix {
        return false;
    }
    // Tampered tag must fail and leave ciphertext untouched
    let mut bad_tag = tag;
    bad_tag[0] ^= 0x01;
    if aead_open(&key, &nonce, &aad, &mut buf, &bad_tag) {
        return false;
    }
    // Valid tag must recover exact plaintext
    if !aead_open(&key, &nonce, &aad, &mut buf, &tag) {
        return false;
    }
    if &buf != plaintext {
        return false;
    }

    // RFC 4231 HMAC-SHA256 Test Case 2 (key = "Jefe", data = "what do ya want for nothing?")
    let hmac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
    let expected_hmac_prefix: [u8; 8] = [0x5b, 0xdc, 0xc1, 0x46, 0xbf, 0x60, 0x75, 0x4e];
    hmac[..8] == expected_hmac_prefix
}
