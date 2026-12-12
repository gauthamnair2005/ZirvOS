//! Pure-Rust RFC 8446 **TLS 1.3** Client + RFC 7748 **X25519** + RFC 5869 **HKDF-SHA256**.
//!
//! Zero external crates (`#![no_std]`), reusing ZirvFS's verified RFC 8439 ChaCha20-Poly1305 AEAD
//! and FIPS 180-4 SHA-256 / HMAC-SHA256 primitives. Enables real HTTPS (`TLS_CHACHA20_POLY1305_SHA256`)
//! connections to GitHub API, GitHub Releases OTA/App Store, and modern TLS 1.3 web servers.

use alloc::vec::Vec;
use crate::zirvfs::checksum::{sha256, Sha256};
use crate::zirvfs::crypto::{aead_open, aead_seal, hmac_sha256, zeroize};

// =============================================================================
// 1. RFC 7748 Constant-Time Curve25519 / X25519 (16 x 16-bit signed limbs)
// =============================================================================

type Gf = [i64; 16];

const GF_ZERO: Gf = [0; 16];
const GF_ONE: Gf = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const GF_121665: Gf = [0xDB41, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn car25519(o: &mut Gf) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        let next = (i + 1) & 15;
        o[next] += (c - 1) * if i == 15 { 38 } else { 1 };
        o[i] -= c << 16;
    }
}

fn sel25519(p: &mut Gf, q: &mut Gf, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

fn unpack25519(n: &[u8; 32]) -> Gf {
    let mut o = GF_ZERO;
    for i in 0..16 {
        o[i] = (n[2 * i] as i64) + ((n[2 * i + 1] as i64) << 8);
    }
    o[15] &= 0x7FFF;
    o
}

fn pack25519(n: &Gf) -> [u8; 32] {
    let mut t = *n;
    let mut m = GF_ZERO;
    car25519(&mut t);
    car25519(&mut t);
    car25519(&mut t);
    for _ in 0..2 {
        m[0] = t[0] - 0xFFED;
        for i in 1..15 {
            m[i] = t[i] - 0xFFFF - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xFFFF;
        }
        m[15] = t[15] - 0x7FFF - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xFFFF;
        sel25519(&mut t, &mut m, 1 - b);
    }
    let mut out = [0u8; 32];
    for i in 0..16 {
        out[2 * i] = (t[i] & 0xFF) as u8;
        out[2 * i + 1] = ((t[i] >> 8) & 0xFF) as u8;
    }
    out
}

fn gf_add(a: &Gf, b: &Gf) -> Gf {
    let mut o = GF_ZERO;
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}

fn gf_sub(a: &Gf, b: &Gf) -> Gf {
    let mut o = GF_ZERO;
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}

fn gf_mul(a: &Gf, b: &Gf) -> Gf {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = GF_ZERO;
    o.copy_from_slice(&t[..16]);
    car25519(&mut o);
    car25519(&mut o);
    o
}

#[inline]
fn gf_sq(a: &Gf) -> Gf {
    gf_mul(a, a)
}

fn gf_inv(i: &Gf) -> Gf {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = gf_sq(&c);
        if a != 2 && a != 4 {
            c = gf_mul(&c, i);
        }
    }
    c
}

/// RFC 7748 X25519 scalar multiplication: `shared = scalar * u_coord`.
pub fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    let mut z = *scalar;
    z[31] = (z[31] & 127) | 64;
    z[0] &= 248;

    let x = unpack25519(u_coord);
    let mut a = GF_ONE;
    let mut b = x;
    let mut c = GF_ZERO;
    let mut d = GF_ONE;

    for i in (0..=254).rev() {
        let r = ((z[i >> 3] >> (i & 7)) & 1) as i64;
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
        let e = gf_add(&a, &c);
        a = gf_sub(&a, &c);
        c = gf_add(&b, &d);
        b = gf_sub(&b, &d);
        d = gf_sq(&e);
        let f = gf_sq(&a);
        a = gf_mul(&c, &a);
        c = gf_mul(&b, &e);
        let e2 = gf_add(&a, &c);
        a = gf_sub(&a, &c);
        b = gf_sq(&a);
        c = gf_sub(&d, &f);
        a = gf_mul(&c, &GF_121665);
        a = gf_add(&a, &d);
        c = gf_mul(&c, &a);
        a = gf_mul(&d, &f);
        d = gf_mul(&b, &x);
        b = gf_sq(&e2);
        sel25519(&mut a, &mut b, r);
        sel25519(&mut c, &mut d, r);
    }

    let c_inv = gf_inv(&c);
    let res = gf_mul(&a, &c_inv);
    pack25519(&res)
}

pub fn x25519_public(secret: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(secret, &base)
}

// =============================================================================
// 2. RFC 5869 HKDF-SHA256 & RFC 8446 TLS 1.3 Key Schedule
// =============================================================================

#[inline]
pub fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    hmac_sha256(salt, ikm)
}

pub fn hkdf_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    let mut prev = [0u8; 32];
    let mut prev_len = 0usize;
    let mut pos = 0usize;
    let mut ctr = 1u8;
    while pos < out.len() {
        let mut msg = Vec::with_capacity(prev_len + info.len() + 1);
        msg.extend_from_slice(&prev[..prev_len]);
        msg.extend_from_slice(info);
        msg.push(ctr);
        prev = hmac_sha256(prk, &msg);
        prev_len = 32;
        let take = (out.len() - pos).min(32);
        out[pos..pos + take].copy_from_slice(&prev[..take]);
        pos += take;
        ctr = ctr.wrapping_add(1);
    }
}

pub fn hkdf_expand_label(secret: &[u8; 32], label: &[u8], context: &[u8], out: &mut [u8]) {
    let mut hkdf_label = Vec::with_capacity(2 + 1 + 6 + label.len() + 1 + context.len());
    let out_len = out.len() as u16;
    hkdf_label.extend_from_slice(&out_len.to_be_bytes());
    hkdf_label.push((6 + label.len()) as u8);
    hkdf_label.extend_from_slice(b"tls13 ");
    hkdf_label.extend_from_slice(label);
    hkdf_label.push(context.len() as u8);
    hkdf_label.extend_from_slice(context);
    hkdf_expand(secret, &hkdf_label, out);
}

fn derive_secret(secret: &[u8; 32], label: &[u8], transcript_hash: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf_expand_label(secret, label, transcript_hash, &mut out);
    out
}

fn make_nonce(iv: &[u8; 12], seq: u64) -> [u8; 12] {
    let mut n = *iv;
    let sb = seq.to_be_bytes();
    for i in 0..8 {
        n[4 + i] ^= sb[i];
    }
    n
}

// =============================================================================
// 3. RFC 8446 TLS 1.3 State Machine (`TLS_CHACHA20_POLY1305_SHA256`)
// =============================================================================

pub struct Tls13Client {
    priv_key: [u8; 32],
    pub_key: [u8; 32],
    client_random: [u8; 32],
    transcript: Sha256,
    hs_secret: [u8; 32],
    c_hs_secret: [u8; 32],
    s_hs_secret: [u8; 32],
    c_key: [u8; 32],
    c_iv: [u8; 12],
    c_seq: u64,
    s_key: [u8; 32],
    s_iv: [u8; 12],
    s_seq: u64,
    app_ready: bool,
}

impl Tls13Client {
    pub fn new(entropy64: &[u8; 64]) -> Self {
        let mut priv_key = [0u8; 32];
        let mut client_random = [0u8; 32];
        priv_key.copy_from_slice(&entropy64[0..32]);
        client_random.copy_from_slice(&entropy64[32..64]);
        let pub_key = x25519_public(&priv_key);
        Self {
            priv_key,
            pub_key,
            client_random,
            transcript: Sha256::new(),
            hs_secret: [0; 32],
            c_hs_secret: [0; 32],
            s_hs_secret: [0; 32],
            c_key: [0; 32],
            c_iv: [0; 12],
            c_seq: 0,
            s_key: [0; 32],
            s_iv: [0; 12],
            s_seq: 0,
            app_ready: false,
        }
    }

    /// Build a complete RFC 8446 TLS 1.3 ClientHello wrapped in a TLS 1.0 record header.
    pub fn build_client_hello(&mut self, hostname: &str) -> Vec<u8> {
        let mut exts = Vec::with_capacity(160);

        // 1. server_name (SNI, ext 0x0000)
        if !hostname.is_empty() {
            let hb = hostname.as_bytes();
            let list_len = (3 + hb.len()) as u16;
            let ext_len = list_len + 2;
            exts.extend_from_slice(&0x0000u16.to_be_bytes());
            exts.extend_from_slice(&ext_len.to_be_bytes());
            exts.extend_from_slice(&list_len.to_be_bytes());
            exts.push(0x00); // host_name
            exts.extend_from_slice(&(hb.len() as u16).to_be_bytes());
            exts.extend_from_slice(hb);
        }

        // 2. supported_versions (ext 0x002B): TLS 1.3 (0x0304)
        exts.extend_from_slice(&[0x00, 0x2B, 0x00, 0x03, 0x02, 0x03, 0x04]);

        // 3. supported_groups (ext 0x000A): x25519 (0x001D)
        exts.extend_from_slice(&[0x00, 0x0A, 0x00, 0x04, 0x00, 0x02, 0x00, 0x1D]);

        // 4. signature_algorithms (ext 0x000D): ecdsa_secp256r1_sha256, rsa_pss_rsae_sha256, ed25519, rsa_pkcs1_sha256
        exts.extend_from_slice(&[
            0x00, 0x0D, 0x00, 0x0A, 0x00, 0x08, 0x04, 0x03, 0x08, 0x04, 0x08, 0x07, 0x04, 0x01,
        ]);

        // 5. key_share (ext 0x0033): X25519 (0x001D, 32 bytes)
        exts.extend_from_slice(&[0x00, 0x33, 0x00, 0x26, 0x00, 0x24, 0x00, 0x1D, 0x00, 0x20]);
        exts.extend_from_slice(&self.pub_key);

        // 6. ALPN (ext 0x0010): http/1.1
        exts.extend_from_slice(&[
            0x00, 0x10, 0x00, 0x0B, 0x00, 0x09, 0x08, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1',
        ]);

        // Build Handshake body
        let mut hs = Vec::with_capacity(256);
        hs.push(0x01); // HandshakeType::ClientHello
        hs.extend_from_slice(&[0, 0, 0]); // Length placeholder
        hs.extend_from_slice(&[0x03, 0x03]); // legacy_version = TLS 1.2
        hs.extend_from_slice(&self.client_random);
        hs.push(32); // legacy_session_id len (32 random bytes for middlebox compat)
        hs.extend_from_slice(&self.client_random);
        // Cipher suites: TLS_CHACHA20_POLY1305_SHA256 (0x1303)
        hs.extend_from_slice(&[0x00, 0x02, 0x13, 0x03]);
        // legacy_compression_methods = [0x00]
        hs.extend_from_slice(&[0x01, 0x00]);
        hs.extend_from_slice(&(exts.len() as u16).to_be_bytes());
        hs.extend_from_slice(&exts);

        let hs_body_len = hs.len() - 4;
        hs[1] = ((hs_body_len >> 16) & 0xFF) as u8;
        hs[2] = ((hs_body_len >> 8) & 0xFF) as u8;
        hs[3] = (hs_body_len & 0xFF) as u8;

        self.transcript.update(&hs);

        // Wrap in TLS Plaintext Record (ContentType=22 Handshake, legacy_record_version=0x0301)
        let mut rec = Vec::with_capacity(5 + hs.len());
        rec.push(22);
        rec.extend_from_slice(&[0x03, 0x01]);
        rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        rec.extend_from_slice(&hs);
        rec
    }

    /// Process plaintext `ServerHello` handshake message (including its 4-byte HS header).
    pub fn process_server_hello(&mut self, hs_msg: &[u8]) -> bool {
        if hs_msg.len() < 42 || hs_msg[0] != 0x02 {
            return false;
        }
        // Parse ServerHello fields: [0..4]=hdr, [4..6]=ver, [6..38]=random, [38]=sid_len
        let sid_len = hs_msg[38] as usize;
        let mut pos = 39 + sid_len;
        if pos + 5 > hs_msg.len() {
            return false;
        }
        let cipher = u16::from_be_bytes([hs_msg[pos], hs_msg[pos + 1]]);
        if cipher != 0x1303 {
            return false; // Require TLS_CHACHA20_POLY1305_SHA256
        }
        pos += 3; // cipher(2) + comp(1)
        let exts_len = u16::from_be_bytes([hs_msg[pos], hs_msg[pos + 1]]) as usize;
        pos += 2;
        let exts_end = (pos + exts_len).min(hs_msg.len());

        let mut server_pub: Option<[u8; 32]> = None;
        while pos + 4 <= exts_end {
            let etype = u16::from_be_bytes([hs_msg[pos], hs_msg[pos + 1]]);
            let elen = u16::from_be_bytes([hs_msg[pos + 2], hs_msg[pos + 3]]) as usize;
            pos += 4;
            if pos + elen > exts_end {
                break;
            }
            if etype == 0x0033 && elen >= 36 {
                let grp = u16::from_be_bytes([hs_msg[pos], hs_msg[pos + 1]]);
                let klen = u16::from_be_bytes([hs_msg[pos + 2], hs_msg[pos + 3]]) as usize;
                if grp == 0x001D && klen == 32 && pos + 4 + 32 <= exts_end {
                    let mut pk = [0u8; 32];
                    pk.copy_from_slice(&hs_msg[pos + 4..pos + 36]);
                    server_pub = Some(pk);
                }
            }
            pos += elen;
        }

        let Some(spub) = server_pub else {
            return false;
        };

        self.transcript.update(hs_msg);
        let th_sh = self.transcript.clone_finalize();

        // Derive RFC 8446 Early -> Handshake Secrets
        let zeros = [0u8; 32];
        let early_secret = hkdf_extract(&zeros, &zeros);
        let empty_hash = sha256(&[]);
        let derived = derive_secret(&early_secret, b"derived", &empty_hash);
        let mut shared = x25519(&self.priv_key, &spub);
        if shared == [0u8; 32] {
            return false;
        }
        self.hs_secret = hkdf_extract(&derived, &shared);
        zeroize(&mut shared);

        self.c_hs_secret = derive_secret(&self.hs_secret, b"c hs traffic", &th_sh);
        self.s_hs_secret = derive_secret(&self.hs_secret, b"s hs traffic", &th_sh);

        hkdf_expand_label(&self.c_hs_secret, b"key", &[], &mut self.c_key);
        hkdf_expand_label(&self.c_hs_secret, b"iv", &[], &mut self.c_iv);
        hkdf_expand_label(&self.s_hs_secret, b"key", &[], &mut self.s_key);
        hkdf_expand_label(&self.s_hs_secret, b"iv", &[], &mut self.s_iv);
        self.c_seq = 0;
        self.s_seq = 0;
        true
    }

    /// Decrypt one TLS 1.3 ciphertext record (`record_hdr` = 5 bytes, `body` = ciphertext + 16B tag).
    /// Returns `(inner_content_type, plaintext)` on authenticated tag match.
    pub fn decrypt_record(&mut self, record_hdr: &[u8; 5], body: &[u8]) -> Option<(u8, Vec<u8>)> {
        if body.len() < 17 {
            return None;
        }
        let ct_len = body.len() - 16;
        let mut pt = body[..ct_len].to_vec();
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&body[ct_len..]);
        let nonce = make_nonce(&self.s_iv, self.s_seq);
        if !aead_open(&self.s_key, &nonce, record_hdr, &mut pt, &tag) {
            return None;
        }
        self.s_seq += 1;

        // Strip trailing zero padding to recover real InnerPlaintext ContentType
        while pt.last() == Some(&0) {
            pt.pop();
        }
        let ctype = pt.pop()?;
        Some((ctype, pt))
    }

    /// Encrypt one TLS 1.3 record using the current client write traffic key.
    pub fn encrypt_record(&mut self, inner_ctype: u8, payload: &[u8]) -> Vec<u8> {
        let mut pt = Vec::with_capacity(payload.len() + 1);
        pt.extend_from_slice(payload);
        pt.push(inner_ctype);
        let rec_len = (pt.len() + 16) as u16;
        let hdr = [23u8, 0x03, 0x03, (rec_len >> 8) as u8, (rec_len & 0xFF) as u8];
        let nonce = make_nonce(&self.c_iv, self.c_seq);
        let tag = aead_seal(&self.c_key, &nonce, &hdr, &mut pt);
        self.c_seq += 1;

        let mut out = Vec::with_capacity(5 + pt.len() + 16);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&pt);
        out.extend_from_slice(&tag);
        out
    }

    /// Update transcript with decrypted server handshake message; once `Finished (0x14)` arrives,
    /// verifies server Finished MAC, switches to application traffic keys, and returns client `Finished` record!
    pub fn feed_handshake_msg(&mut self, msg: &[u8]) -> Option<Vec<u8>> {
        if msg.len() < 4 {
            return None;
        }
        let htype = msg[0];
        if htype != 0x14 {
            self.transcript.update(msg);
            return None;
        }

        // Verify Server Finished (type 0x14, 32-byte verify_data)
        if msg.len() != 36 {
            return None;
        }
        let th_before_sf = self.transcript.clone_finalize();
        let mut fin_key = [0u8; 32];
        hkdf_expand_label(&self.s_hs_secret, b"finished", &[], &mut fin_key);
        let expected_sf = hmac_sha256(&fin_key, &th_before_sf);
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= expected_sf[i] ^ msg[4 + i];
        }
        if diff != 0 {
            return None;
        }

        self.transcript.update(msg);
        let th_sf = self.transcript.clone_finalize();

        // Build Client Finished encrypted with client HANDSHAKE traffic keys
        let mut c_fin_key = [0u8; 32];
        hkdf_expand_label(&self.c_hs_secret, b"finished", &[], &mut c_fin_key);
        let c_verify = hmac_sha256(&c_fin_key, &th_sf);
        let mut c_fin = [0u8; 36];
        c_fin[0] = 0x14;
        c_fin[3] = 32;
        c_fin[4..36].copy_from_slice(&c_verify);
        let client_fin_rec = self.encrypt_record(22, &c_fin);

        // Derive Application Traffic Keys (RFC 8446 §7.1)
        let empty_hash = sha256(&[]);
        let derived2 = derive_secret(&self.hs_secret, b"derived", &empty_hash);
        let zeros = [0u8; 32];
        let master_secret = hkdf_extract(&derived2, &zeros);
        let c_app_secret = derive_secret(&master_secret, b"c ap traffic", &th_sf);
        let s_app_secret = derive_secret(&master_secret, b"s ap traffic", &th_sf);

        hkdf_expand_label(&c_app_secret, b"key", &[], &mut self.c_key);
        hkdf_expand_label(&c_app_secret, b"iv", &[], &mut self.c_iv);
        hkdf_expand_label(&s_app_secret, b"key", &[], &mut self.s_key);
        hkdf_expand_label(&s_app_secret, b"iv", &[], &mut self.s_iv);
        self.c_seq = 0;
        self.s_seq = 0;
        self.app_ready = true;

        Some(client_fin_rec)
    }

    pub fn is_app_ready(&self) -> bool {
        self.app_ready
    }
}

/// Self-test X25519 against RFC 7748 §6.1 official test vector.
pub fn selftest_x25519() -> bool {
    let alice_priv: [u8; 32] = [
        0x77, 0x07, 0x6d, 0x0a, 0x73, 0x18, 0xa5, 0x7d, 0x3c, 0x16, 0xc1, 0x72, 0x51, 0xb2, 0x66,
        0x45, 0xdf, 0x4c, 0x2f, 0x87, 0xeb, 0xc0, 0x99, 0x2a, 0xb1, 0x77, 0xfb, 0xa5, 0x1d, 0xb9,
        0x2c, 0x2a,
    ];
    let expected_pub: [u8; 32] = [
        0x85, 0x20, 0xf0, 0x09, 0x89, 0x30, 0xa7, 0x54, 0x74, 0x8b, 0x7d, 0xdc, 0xb4, 0x3e, 0xf7,
        0x5a, 0x0d, 0xbf, 0x3a, 0x0d, 0x26, 0x38, 0x1a, 0xf4, 0xeb, 0xa4, 0xa9, 0x8e, 0xaa, 0x9b,
        0x4e, 0x6a,
    ];
    x25519_public(&alice_priv) == expected_pub
}
