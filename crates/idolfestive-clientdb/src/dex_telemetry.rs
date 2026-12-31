use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;

const DEX_MAGIC_PREFIX: &[u8; 4] = b"dex\n";
const DEX_NO_INDEX: u32 = 0xFFFF_FFFF;

const MAP_TYPE_STRING_DATA_ITEM: u16 = 0x2002;
const MAP_TYPE_ANNOTATION_ITEM: u16 = 0x2004;
const MAP_TYPE_ENCODED_ARRAY_ITEM: u16 = 0x2005;
const MAP_TYPE_DEBUG_INFO_ITEM: u16 = 0x2003;

/// Known third-party Firebase, Crashlytics, Analytics, SmartBeat, and Adjust URLs inside SIFAS `classes.dex`.
/// Compact `/t/*` suffixes keep the repacked DEX `string_data_item` (`0x2002`) section strictly within its
/// original byte budget so no other DEX section offsets move.
const TELEMETRY_URL_RULES: &[(&str, &str, &str)] = &[
    // (exact original DEX string, category, unique compact local path suffix under {server_base})
    ("https://%s/%s/%s", "Firebase Installations (FIS)", "/t/f/%2$s/%3$s"),
    (
        "https://firebase-settings.crashlytics.com/spi/v2/platforms/android/gmp/%s/settings",
        "Firebase Crashlytics",
        "/t/c/s/%s",
    ),
    (
        "https://reports.crashlytics.com/spi/v1/platforms/android/apps/%s/reports",
        "Firebase Crashlytics",
        "/t/c/r/%s",
    ),
    (
        "https://reports.crashlytics.com/sdk-api/v1/platforms/android/apps/%s/minidumps",
        "Firebase Crashlytics",
        "/t/c/m/%s",
    ),
    (
        "https://update.crashlytics.com/spi/v1/platforms/android/apps",
        "Firebase Crashlytics",
        "/t/c/a",
    ),
    (
        "https://update.crashlytics.com/spi/v1/platforms/android/apps/%s",
        "Firebase Crashlytics",
        "/t/c/a/%s",
    ),
    ("https://app-measurement.com/a", "Firebase Analytics", "/t/m"),
    ("https://api.smbeat.jp/api/errors", "SmartBeat Crash SDK", "/t/b/e"),
    (
        "https://minidumps.smbeat.jp/api/errors/multi",
        "SmartBeat Crash SDK",
        "/t/b/m",
    ),
    (
        "https://abort-count.smbeat.jp/api/abort",
        "SmartBeat Crash SDK",
        "/t/b/a",
    ),
    ("https://control.smbeat.jp/api/remote", "SmartBeat Crash SDK", "/t/b/r"),
    ("https://images.smbeat.jp/api/upload", "SmartBeat Crash SDK", "/t/b/u"),
    ("https://app.adjust.com", "Adjust Attribution", "/t/s/0"),
    ("https://app.adjust.net.in", "Adjust Attribution", "/t/s/1"),
    ("https://app.adjust.world", "Adjust Attribution", "/t/s/2"),
    ("https://app.eu.adjust.com", "Adjust Attribution", "/t/s/3"),
    ("https://app.tr.adjust.com", "Adjust Attribution", "/t/s/4"),
    ("https://app.us.adjust.com", "Adjust Attribution", "/t/s/5"),
    ("https://gdpr.adjust.com", "Adjust Attribution", "/t/s/6"),
    ("https://gdpr.adjust.net.in", "Adjust Attribution", "/t/s/7"),
    ("https://gdpr.adjust.world", "Adjust Attribution", "/t/s/8"),
    ("https://gdpr.eu.adjust.com", "Adjust Attribution", "/t/s/9"),
    ("https://gdpr.tr.adjust.com", "Adjust Attribution", "/t/s/a"),
    ("https://gdpr.us.adjust.com", "Adjust Attribution", "/t/s/b"),
    ("https://subscription.adjust.com", "Adjust Attribution", "/t/s/c"),
    ("https://subscription.eu.adjust.com", "Adjust Attribution", "/t/s/d"),
    ("https://subscription.tr.adjust.com", "Adjust Attribution", "/t/s/e"),
    ("https://subscription.us.adjust.com", "Adjust Attribution", "/t/s/f"),
];

pub const STOCK_KLAB_FIREBASE_PROJECT_ID: &str = "love-live-all-stars-58280504";
pub const STOCK_KLAB_FIREBASE_SENDER_ID: &str = "414130109673";
pub const STOCK_KLAB_FIREBASE_APP_ID: &str = "1:414130109673:android:50c3e2b0cd3f426e770478";
pub const KLAB_UNITY_BRIDGE_DESCRIPTOR: &str = "Lcom/klab/jackpot/billing/UnityBridge;";
pub const KLAB_UNITY_BRIDGE_RENAMED_DESCRIPTOR: &str = "Lcom/klab/jackpot/billing/UnityBridgz;";
pub const PRIVATE_EXCHANGE_DIALOG_DESCRIPTOR: &str =
    "Lcom/idolfestive/billing/PrivateExchangeDialog;";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryEndpointFinding {
    pub category: String,
    pub status: String,
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApkSecurityAudit {
    pub overall_posture: String,
    pub cleartext_traffic_enabled: bool,
    pub stock_klab_firebase_ids_intact: bool,
    pub redirected_telemetry_count: usize,
    pub third_party_telemetry_count: usize,
    pub findings: Vec<TelemetryEndpointFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DexTelemetryPatchSummary {
    pub redirected_urls: usize,
    pub remapped_string_indices: usize,
    pub target_base_url: String,
}

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn write_u16_le(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32_le(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn read_uleb128(buf: &[u8], mut pos: usize) -> Result<(u32, usize)> {
    let mut result = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let byte = *buf.get(pos).context("truncated uleb128 in DEX")?;
        pos += 1;
        result |= u32::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift += 7;
    }
    bail!("invalid uleb128 in DEX");
}

fn read_sleb128(buf: &[u8], mut pos: usize) -> Result<(i32, usize)> {
    let mut result = 0i32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let byte = *buf.get(pos).context("truncated sleb128 in DEX")?;
        pos += 1;
        result |= i32::from(byte & 0x7F) << shift;
        shift += 7;
        if (byte & 0x80) == 0 {
            if shift < 32 && (byte & 0x40) != 0 {
                result |= !0i32 << shift;
            }
            return Ok((result, pos));
        }
    }
    bail!("invalid sleb128 in DEX");
}

fn write_uleb128_vec(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn write_uleb128_fixed_width(buf: &mut [u8], start: usize, end: usize, mut val: u32) -> Result<()> {
    let width = end - start;
    let mut tmp = Vec::with_capacity(5);
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        tmp.push(byte);
        if val == 0 {
            break;
        }
    }
    if tmp.len() != width {
        bail!(
            "DEX uleb128 width mismatch during string_idx remap (expected {}, got {})",
            width,
            tmp.len()
        );
    }
    buf[start..end].copy_from_slice(&tmp);
    Ok(())
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn read_dex_string_bytes(dex: &[u8], data_off: usize) -> Result<Vec<u8>> {
    let (_utf16_len, start) = read_uleb128(dex, data_off)?;
    let nul_rel = dex[start..]
        .iter()
        .position(|&b| b == 0)
        .context("unterminated DEX string_data_item")?;
    Ok(dex[start..start + nul_rel].to_vec())
}

/// Inspects `classes*.dex`, `AndroidManifest.xml`, and `resources.arsc` bytes to audit
/// third-party Firebase/Crashlytics/SmartBeat/Adjust endpoints vs local server redirection.
pub fn audit_apk_telemetry(
    dex_blobs: &[&[u8]],
    manifest_bytes: Option<&[u8]>,
    resources_arsc: Option<&[u8]>,
) -> ApkSecurityAudit {
    let cleartext_utf16: Vec<u8> = "usesCleartextTraffic"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let cleartext_traffic_enabled = manifest_bytes
        .is_some_and(|mf| mf.windows(cleartext_utf16.len()).any(|w| w == cleartext_utf16));

    let stock_klab_firebase_ids_intact = resources_arsc.is_some_and(|arsc| {
        let has_proj = arsc
            .windows(STOCK_KLAB_FIREBASE_PROJECT_ID.len())
            .any(|w| w == STOCK_KLAB_FIREBASE_PROJECT_ID.as_bytes());
        let has_sender = arsc
            .windows(STOCK_KLAB_FIREBASE_SENDER_ID.len())
            .any(|w| w == STOCK_KLAB_FIREBASE_SENDER_ID.as_bytes());
        let has_app = arsc
            .windows(STOCK_KLAB_FIREBASE_APP_ID.len())
            .any(|w| w == STOCK_KLAB_FIREBASE_APP_ID.as_bytes());
        has_proj && has_sender && has_app
    });

    let mut findings = Vec::new();
    let mut redirected_telemetry_count = 0usize;
    let mut third_party_telemetry_count = 0usize;

    for dex in dex_blobs {
        if dex.len() < 112 || &dex[0..4] != DEX_MAGIC_PREFIX {
            continue;
        }
        let str_cnt = read_u32_le(dex, 56) as usize;
        let str_off = read_u32_le(dex, 60) as usize;
        if str_off + str_cnt * 4 > dex.len() {
            continue;
        }
        for i in 0..str_cnt {
            let data_off = read_u32_le(dex, str_off + i * 4) as usize;
            let Ok(raw) = read_dex_string_bytes(dex, data_off) else {
                continue;
            };
            let Ok(s) = std::str::from_utf8(&raw) else {
                continue;
            };
            if let Some((_, cat, _)) = TELEMETRY_URL_RULES.iter().find(|(orig, _, _)| *orig == s) {
                third_party_telemetry_count += 1;
                findings.push(TelemetryEndpointFinding {
                    category: (*cat).to_string(),
                    status: "third-party".to_string(),
                    endpoint: s.to_string(),
                });
            } else if s.contains("/t/f/")
                || s.contains("/t/c/")
                || s.ends_with("/t/m")
                || s.contains("/t/b/")
                || s.contains("/t/s/")
                || s.contains("/telemetry/fis/")
                || s.contains("/telemetry/crash/")
                || s.contains("/telemetry/meas")
                || s.contains("/telemetry/smbeat/")
                || s.contains("/telemetry/sink/")
            {
                let cat = if s.contains("/t/f/") || s.contains("/telemetry/fis/") {
                    "Firebase Installations (FIS)"
                } else if s.contains("/t/c/") || s.contains("/telemetry/crash/") {
                    "Firebase Crashlytics"
                } else if s.ends_with("/t/m") || s.contains("/telemetry/meas") {
                    "Firebase Analytics"
                } else if s.contains("/t/b/") || s.contains("/telemetry/smbeat/") {
                    "SmartBeat Crash SDK"
                } else {
                    "Adjust Attribution"
                };
                redirected_telemetry_count += 1;
                findings.push(TelemetryEndpointFinding {
                    category: cat.to_string(),
                    status: "redirected-local".to_string(),
                    endpoint: s.to_string(),
                });
            }
        }
    }

    let overall_posture = if !stock_klab_firebase_ids_intact && resources_arsc.is_some() {
        "WARNING: Non-stock third-party Firebase resource IDs detected".to_string()
    } else if third_party_telemetry_count == 0 && redirected_telemetry_count > 0 {
        "Offline Hardened (all DEX telemetry redirected to local server)".to_string()
    } else if redirected_telemetry_count > 0 {
        format!(
            "Partially Redirected ({} local, {} third-party remaining)",
            redirected_telemetry_count, third_party_telemetry_count
        )
    } else {
        "Stock KLab Telemetry (unredirected third-party endpoints present)".to_string()
    };

    ApkSecurityAudit {
        overall_posture,
        cleartext_traffic_enabled,
        stock_klab_firebase_ids_intact,
        redirected_telemetry_count,
        third_party_telemetry_count,
        findings,
    }
}

fn decode_mutf8_utf16(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let a = bytes[i];
        if (a & 0x80) == 0 {
            out.push(u16::from(a));
            i += 1;
        } else if (a & 0xE0) == 0xC0 && i + 1 < bytes.len() {
            let b = bytes[i + 1];
            let unit = (u16::from(a & 0x1F) << 6) | u16::from(b & 0x3F);
            out.push(unit);
            i += 2;
        } else if (a & 0xF0) == 0xE0 && i + 2 < bytes.len() {
            let b = bytes[i + 1];
            let c = bytes[i + 2];
            let unit = (u16::from(a & 0x0F) << 12)
                | (u16::from(b & 0x3F) << 6)
                | u16::from(c & 0x3F);
            out.push(unit);
            i += 3;
        } else {
            out.push(u16::from(a));
            i += 1;
        }
    }
    out
}

/// Rewrites all Firebase/Crashlytics/Analytics/SmartBeat/Adjust URLs in a DEX 035 file to
/// point at `server_base_url` while maintaining strict UTF-16 `string_ids` sort order and
/// remapping every `string_idx` reference across DEX tables, annotations, debug info, and bytecode.
pub fn patch_dex_telemetry(
    original: &[u8],
    server_base_url: &str,
) -> Result<(Vec<u8>, DexTelemetryPatchSummary)> {
    let base = server_base_url.trim().trim_end_matches('/');
    if !base.starts_with("http://") && !base.starts_with("https://") {
        bail!(
            "telemetry redirect base URL must start with http:// or https:// (got '{}')",
            base
        );
    }
    if original.len() < 112 || &original[0..4] != DEX_MAGIC_PREFIX {
        bail!("invalid DEX file header");
    }

    let str_cnt = read_u32_le(original, 56) as usize;
    let str_off = read_u32_le(original, 60) as usize;
    let type_cnt = read_u32_le(original, 64) as usize;
    let type_off = read_u32_le(original, 68) as usize;
    let proto_cnt = read_u32_le(original, 72) as usize;
    let proto_off = read_u32_le(original, 76) as usize;
    let field_cnt = read_u32_le(original, 80) as usize;
    let field_off = read_u32_le(original, 84) as usize;
    let method_cnt = read_u32_le(original, 88) as usize;
    let method_off = read_u32_le(original, 92) as usize;
    let class_cnt = read_u32_le(original, 96) as usize;
    let class_off = read_u32_le(original, 100) as usize;
    let map_off = read_u32_le(original, 52) as usize;

    // Locate the contiguous TYPE_STRING_DATA_ITEM (0x2002) region and the next section offset in map_list.
    let map_cnt = read_u32_le(original, map_off) as usize;
    let mut map_sections: Vec<(u16, u32, usize)> = Vec::with_capacity(map_cnt);
    for m in 0..map_cnt {
        let item_off = map_off + 4 + m * 12;
        map_sections.push((
            read_u16_le(original, item_off),
            read_u32_le(original, item_off + 4),
            read_u32_le(original, item_off + 8) as usize,
        ));
    }
    let str_data_off = map_sections
        .iter()
        .find(|(t, _, _)| *t == MAP_TYPE_STRING_DATA_ITEM)
        .map(|(_, _, off)| *off)
        .context("DEX map_list missing TYPE_STRING_DATA_ITEM (0x2002)")?;
    let str_data_end = map_sections
        .iter()
        .filter(|(_, _, off)| *off > str_data_off)
        .map(|(_, _, off)| *off)
        .min()
        .unwrap_or(original.len());
    let str_data_capacity = str_data_end - str_data_off;

    let mut rule_map: HashMap<&str, String> = HashMap::with_capacity(TELEMETRY_URL_RULES.len());
    for &(orig, _, suffix) in TELEMETRY_URL_RULES {
        rule_map.insert(orig, format!("{}{}", base, suffix));
    }

    // Collect every original string_data_item in physical offset order so we repack 0x2002 contiguously in place.
    let mut orig_items: Vec<(usize, usize, Vec<u8>)> = Vec::with_capacity(str_cnt);
    let mut redirected_urls = 0usize;
    let mut touched_indices: Vec<usize> = Vec::new();
    let mut pad_slot: Option<usize> = None;

    for i in 0..str_cnt {
        let orig_data_off = read_u32_le(original, str_off + i * 4) as usize;
        let bytes = read_dex_string_bytes(original, orig_data_off)?;
        if let Ok(s) = std::str::from_utf8(&bytes)
            && let Some(replacement) = rule_map.get(s)
        {
            if s == "https://subscription.us.adjust.com" {
                pad_slot = Some(i);
            }
            orig_items.push((i, orig_data_off, replacement.as_bytes().to_vec()));
            touched_indices.push(i);
            redirected_urls += 1;
        } else {
            orig_items.push((i, orig_data_off, bytes));
        }
    }

    if redirected_urls == 0 {
        return Ok((
            original.to_vec(),
            DexTelemetryPatchSummary {
                redirected_urls: 0,
                remapped_string_indices: 0,
                target_base_url: base.to_string(),
            },
        ));
    }

    let encoded_item_len = |bytes: &[u8]| -> usize {
        let utf16_len = decode_mutf8_utf16(bytes).len() as u32;
        let mut uleb = Vec::with_capacity(5);
        write_uleb128_vec(&mut uleb, utf16_len);
        uleb.len() + bytes.len() + 1
    };

    // Preserve exact physical order of string_data_item records inside 0x2002.
    let mut physical_order: Vec<usize> = (0..str_cnt).collect();
    physical_order.sort_by_key(|&i| orig_items[i].1);

    let total_needed: usize = physical_order
        .iter()
        .map(|&i| encoded_item_len(&orig_items[i].2))
        .sum();
    if total_needed > str_data_capacity {
        bail!(
            "target server URL '{}' is too long to fit inside DEX string_data_item budget ({} > {} bytes); use a shorter host (<= 32 chars)",
            base,
            total_needed,
            str_data_capacity
        );
    }

    // Pad the final Adjust sink URL with a harmless `?p=aaa...` query so the repacked 0x2002 section
    // fills the exact original span (leaving <= 3 bytes of 4-byte alignment zero-padding before 0x1001).
    let slack = str_data_capacity - total_needed;
    if slack > 3
        && let Some(slot) = pad_slot
    {
        let target_slack = slack - 3;
        let mut padded = orig_items[slot].2.clone();
        let before_len = encoded_item_len(&padded);
        if target_slack >= 3 {
            padded.extend_from_slice(b"?p=");
            while encoded_item_len(&padded) - before_len < target_slack {
                padded.push(b'a');
            }
            if encoded_item_len(&padded) - before_len > slack {
                padded.pop();
            }
            orig_items[slot].2 = padded;
        }
    }

    let mut out = original.to_vec();
    let mut new_offsets = vec![0u32; str_cnt];
    let mut write_pos = str_data_off;
    for &idx in &physical_order {
        let bytes = &orig_items[idx].2;
        let utf16_len = decode_mutf8_utf16(bytes).len() as u32;
        new_offsets[idx] = write_pos as u32;
        let mut header = Vec::with_capacity(5);
        write_uleb128_vec(&mut header, utf16_len);
        out[write_pos..write_pos + header.len()].copy_from_slice(&header);
        write_pos += header.len();
        out[write_pos..write_pos + bytes.len()].copy_from_slice(bytes);
        write_pos += bytes.len();
        out[write_pos] = 0;
        write_pos += 1;
    }
    if write_pos > str_data_end {
        bail!("DEX 0x2002 string_data_item repack overflowed section boundary");
    }
    for b in &mut out[write_pos..str_data_end] {
        *b = 0;
    }

    let mut entries: Vec<(usize, u32, Vec<u8>)> = orig_items
        .into_iter()
        .map(|(idx, _, bytes)| (idx, new_offsets[idx], bytes))
        .collect();

    // Re-sort strictly by DEX UTF-16 code-unit order across the minimal span containing all modified entries.
    let mut win_lo = *touched_indices.iter().min().unwrap();
    let mut win_hi = *touched_indices.iter().max().unwrap();
    for &idx in &touched_indices {
        let target_u16 = decode_mutf8_utf16(&entries[idx].2);
        while win_lo > 0 && decode_mutf8_utf16(&entries[win_lo - 1].2) > target_u16 {
            win_lo -= 1;
        }
        while win_hi + 1 < str_cnt && decode_mutf8_utf16(&entries[win_hi + 1].2) < target_u16 {
            win_hi += 1;
        }
    }
    entries[win_lo..=win_hi].sort_by(|a, b| decode_mutf8_utf16(&a.2).cmp(&decode_mutf8_utf16(&b.2)));

    let mut old_to_new = vec![0u32; str_cnt];
    let mut remapped_string_indices = 0usize;
    for (new_idx, (old_idx, new_data_off, bytes)) in entries.iter().enumerate() {
        if new_idx >= win_lo
            && new_idx <= win_hi
            && new_idx > 0
            && decode_mutf8_utf16(&entries[new_idx - 1].2) >= decode_mutf8_utf16(bytes)
        {
            bail!(
                "duplicate or unsorted DEX string produced at index {} ('{}')",
                new_idx,
                String::from_utf8_lossy(bytes)
            );
        }
        old_to_new[*old_idx] = new_idx as u32;
        if *old_idx != new_idx {
            remapped_string_indices += 1;
            // Safety invariant: every shifted index must stay within the 3-byte uleb128 / 2-byte u16 range.
            if *old_idx < 16_384 || *old_idx >= 65_536 || new_idx < 16_384 || new_idx >= 65_536 {
                bail!(
                    "DEX string index shift {} -> {} crossed fixed-width uleb128/u16 boundary",
                    old_idx,
                    new_idx
                );
            }
        }
        write_u32_le(&mut out, str_off + new_idx * 4, *new_data_off);
    }

    // 1. Remap type_ids, proto_ids, field_ids, method_ids, class_defs.
    for i in 0..type_cnt {
        let p = type_off + i * 4;
        let idx = read_u32_le(&out, p) as usize;
        write_u32_le(&mut out, p, old_to_new[idx]);
    }
    for i in 0..proto_cnt {
        let p = proto_off + i * 12;
        let idx = read_u32_le(&out, p) as usize;
        write_u32_le(&mut out, p, old_to_new[idx]);
    }
    for i in 0..field_cnt {
        let p = field_off + i * 8 + 4;
        let idx = read_u32_le(&out, p) as usize;
        write_u32_le(&mut out, p, old_to_new[idx]);
    }
    for i in 0..method_cnt {
        let p = method_off + i * 8 + 4;
        let idx = read_u32_le(&out, p) as usize;
        write_u32_le(&mut out, p, old_to_new[idx]);
    }
    for i in 0..class_cnt {
        let p = class_off + i * 32 + 16;
        let idx = read_u32_le(&out, p);
        if idx != DEX_NO_INDEX {
            write_u32_le(&mut out, p, old_to_new[idx as usize]);
        }
    }

    // 2. Remap map_list sections: encoded_array_item, annotation_item, debug_info_item.
    let map_cnt = read_u32_le(original, map_off) as usize;
    for m in 0..map_cnt {
        let item_off = map_off + 4 + m * 12;
        let sec_type = read_u16_le(original, item_off);
        let sec_size = read_u32_le(original, item_off + 4) as usize;
        let sec_off = read_u32_le(original, item_off + 8) as usize;
        match sec_type {
            MAP_TYPE_ENCODED_ARRAY_ITEM => {
                let mut pos = sec_off;
                for _ in 0..sec_size {
                    pos = remap_encoded_array(&mut out, pos, &old_to_new)?;
                }
            }
            MAP_TYPE_ANNOTATION_ITEM => {
                let mut pos = sec_off;
                for _ in 0..sec_size {
                    pos += 1; // visibility u8
                    pos = remap_encoded_annotation(&mut out, pos, &old_to_new)?;
                }
            }
            MAP_TYPE_DEBUG_INFO_ITEM => {
                let mut pos = sec_off;
                for _ in 0..sec_size {
                    pos = remap_debug_info_item(&mut out, pos, &old_to_new)?;
                }
            }
            _ => {}
        }
    }

    // 3. Remap const-string (0x1a) and const-string/jumbo (0x1b) across all method code_items.
    for i in 0..class_cnt {
        let class_data_off = read_u32_le(original, class_off + i * 32 + 24) as usize;
        if class_data_off == 0 {
            continue;
        }
        let mut pos = class_data_off;
        let (static_fields, next) = read_uleb128(original, pos)?;
        pos = next;
        let (instance_fields, next) = read_uleb128(original, pos)?;
        pos = next;
        let (direct_methods, next) = read_uleb128(original, pos)?;
        pos = next;
        let (virtual_methods, next) = read_uleb128(original, pos)?;
        pos = next;

        for _ in 0..(static_fields + instance_fields) {
            let (_, n1) = read_uleb128(original, pos)?;
            let (_, n2) = read_uleb128(original, n1)?;
            pos = n2;
        }
        for _ in 0..(direct_methods + virtual_methods) {
            let (_, n1) = read_uleb128(original, pos)?;
            let (_, n2) = read_uleb128(original, n1)?;
            let (code_off, n3) = read_uleb128(original, n2)?;
            pos = n3;
            if code_off != 0 {
                remap_code_item(&mut out, code_off as usize, &old_to_new)?;
            }
        }
    }

    // 4. Update DEX header SHA-1 signature and Adler-32 checksum (file_size and data_size are unchanged).
    let sha1_digest = Sha1::digest(&out[32..]);
    out[12..32].copy_from_slice(&sha1_digest);
    let checksum = adler32(&out[12..]);
    write_u32_le(&mut out, 8, checksum);

    Ok((
        out,
        DexTelemetryPatchSummary {
            redirected_urls,
            remapped_string_indices,
            target_base_url: base.to_string(),
        },
    ))
}

fn remap_encoded_array(buf: &mut [u8], mut pos: usize, old_to_new: &[u32]) -> Result<usize> {
    let (count, next) = read_uleb128(buf, pos)?;
    pos = next;
    for _ in 0..count {
        pos = remap_encoded_value(buf, pos, old_to_new)?;
    }
    Ok(pos)
}

fn remap_encoded_annotation(buf: &mut [u8], mut pos: usize, old_to_new: &[u32]) -> Result<usize> {
    let (_type_idx, next) = read_uleb128(buf, pos)?;
    pos = next;
    let (size, next) = read_uleb128(buf, pos)?;
    pos = next;
    for _ in 0..size {
        let name_start = pos;
        let (name_idx, name_end) = read_uleb128(buf, pos)?;
        let mapped = old_to_new[name_idx as usize];
        if mapped != name_idx {
            write_uleb128_fixed_width(buf, name_start, name_end, mapped)?;
        }
        pos = remap_encoded_value(buf, name_end, old_to_new)?;
    }
    Ok(pos)
}

fn remap_encoded_value(buf: &mut [u8], pos: usize, old_to_new: &[u32]) -> Result<usize> {
    let header = *buf.get(pos).context("truncated encoded_value")?;
    let val_type = header & 0x1F;
    let val_arg = (header >> 5) as usize;
    let body = pos + 1;
    match val_type {
        // VALUE_NULL (0x1e) and VALUE_BOOLEAN (0x1f) carry zero payload bytes.
        0x1E | 0x1F => Ok(body),
        // VALUE_ARRAY (0x1c)
        0x1C => remap_encoded_array(buf, body, old_to_new),
        // VALUE_ANNOTATION (0x1d)
        0x1D => remap_encoded_annotation(buf, body, old_to_new),
        // VALUE_STRING (0x17): unsigned little-endian index stored in (val_arg + 1) bytes.
        0x17 => {
            let width = val_arg + 1;
            let mut idx = 0u32;
            for b in 0..width {
                idx |= u32::from(buf[body + b]) << (b * 8);
            }
            let mapped = old_to_new[idx as usize];
            if mapped != idx {
                let le = mapped.to_le_bytes();
                for b in width..4 {
                    if le[b] != 0 {
                        bail!("VALUE_STRING width overflow for {} -> {}", idx, mapped);
                    }
                }
                buf[body..body + width].copy_from_slice(&le[..width]);
            }
            Ok(body + width)
        }
        // All other scalar/reference types occupy (val_arg + 1) payload bytes.
        _ => Ok(body + val_arg + 1),
    }
}

fn remap_uleb128p1_string(buf: &mut [u8], pos: usize, old_to_new: &[u32]) -> Result<usize> {
    let (raw, end) = read_uleb128(buf, pos)?;
    if raw > 0 {
        let idx = raw - 1;
        let mapped = old_to_new[idx as usize];
        if mapped != idx {
            write_uleb128_fixed_width(buf, pos, end, mapped + 1)?;
        }
    }
    Ok(end)
}

fn remap_debug_info_item(buf: &mut [u8], mut pos: usize, old_to_new: &[u32]) -> Result<usize> {
    let (_line_start, next) = read_uleb128(buf, pos)?;
    pos = next;
    let (param_count, next) = read_uleb128(buf, pos)?;
    pos = next;
    for _ in 0..param_count {
        pos = remap_uleb128p1_string(buf, pos, old_to_new)?;
    }
    loop {
        let op = *buf.get(pos).context("truncated debug_info_item")?;
        pos += 1;
        match op {
            0x00 => break, // DBG_END_SEQUENCE
            0x01 | 0x05 | 0x06 => {
                let (_, n) = read_uleb128(buf, pos)?;
                pos = n;
            }
            0x02 => {
                let (_, n) = read_sleb128(buf, pos)?;
                pos = n;
            }
            0x03 => {
                // DBG_START_LOCAL: reg, name_idx, type_idx
                let (_, n1) = read_uleb128(buf, pos)?;
                let n2 = remap_uleb128p1_string(buf, n1, old_to_new)?;
                let (_, n3) = read_uleb128(buf, n2)?;
                pos = n3;
            }
            0x04 => {
                // DBG_START_LOCAL_EXTENDED: reg, name_idx, type_idx, sig_idx
                let (_, n1) = read_uleb128(buf, pos)?;
                let n2 = remap_uleb128p1_string(buf, n1, old_to_new)?;
                let (_, n3) = read_uleb128(buf, n2)?;
                let n4 = remap_uleb128p1_string(buf, n3, old_to_new)?;
                pos = n4;
            }
            0x07 | 0x08 => {}
            0x09 => {
                // DBG_SET_FILE: name_idx
                pos = remap_uleb128p1_string(buf, pos, old_to_new)?;
            }
            _ => {}
        }
    }
    Ok(pos)
}

/// Dalvik DEX 035 instruction length in 16-bit code units (handles pseudo-instruction payloads).
fn dalvik_insn_units(buf: &[u8], byte_off: usize) -> usize {
    let unit0 = read_u16_le(buf, byte_off);
    match unit0 {
        // packed-switch-payload: 4 + size * 2 code units
        0x0100 => {
            let size = read_u16_le(buf, byte_off + 2) as usize;
            4 + size * 2
        }
        // sparse-switch-payload: 2 + size * 4 code units
        0x0200 => {
            let size = read_u16_le(buf, byte_off + 2) as usize;
            2 + size * 4
        }
        // fill-array-data-payload: 4 + (width * size + 1) / 2 code units
        0x0300 => {
            let elem_width = read_u16_le(buf, byte_off + 2) as usize;
            let size = read_u32_le(buf, byte_off + 4) as usize;
            4 + (elem_width * size).div_ceil(2)
        }
        _ => {
            let op = (unit0 & 0xFF) as u8;
            match op {
                0x00 | 0x01 | 0x04 | 0x07 | 0x0A..=0x12 | 0x1D | 0x1E | 0x21 | 0x27 | 0x28
                | 0x3E..=0x43 | 0x73 | 0x79 | 0x7A | 0x7B..=0x8F | 0xB0..=0xCF | 0xE3..=0xFF => 1,
                0x02 | 0x05 | 0x08 | 0x13 | 0x15 | 0x16 | 0x19 | 0x1A | 0x1C | 0x1F | 0x20
                | 0x22 | 0x23 | 0x29 | 0x2D..=0x3D | 0x44..=0x6D | 0x90..=0xAF | 0xD0..=0xE2 => 2,
                0x03 | 0x06 | 0x09 | 0x14 | 0x17 | 0x1B | 0x24..=0x26 | 0x2A..=0x2C
                | 0x6E..=0x72 | 0x74..=0x78 => 3,
                0x18 => 5,
            }
        }
    }
}

fn remap_code_item(buf: &mut [u8], code_off: usize, old_to_new: &[u32]) -> Result<()> {
    let insns_size = read_u32_le(buf, code_off + 12) as usize;
    let insns_start = code_off + 16;
    let mut u = 0usize;
    while u < insns_size {
        let byte_off = insns_start + u * 2;
        let unit0 = read_u16_le(buf, byte_off);
        let op = (unit0 & 0xFF) as u8;
        if op == 0x1A && u + 1 < insns_size {
            let old_idx = read_u16_le(buf, byte_off + 2) as usize;
            let mapped = old_to_new[old_idx];
            if mapped != old_idx as u32 {
                write_u16_le(buf, byte_off + 2, mapped as u16);
            }
        } else if op == 0x1B && u + 2 < insns_size {
            let old_idx = read_u32_le(buf, byte_off + 2) as usize;
            let mapped = old_to_new[old_idx];
            if mapped != old_idx as u32 {
                write_u32_le(buf, byte_off + 2, mapped);
            }
        }
        u += dalvik_insn_units(buf, byte_off);
    }
    Ok(())
}

fn dex_contains_string(dex: &[u8], needle: &str) -> bool {
    if dex.len() < 112 || &dex[0..4] != DEX_MAGIC_PREFIX {
        return false;
    }
    let str_cnt = read_u32_le(dex, 56) as usize;
    let str_off = read_u32_le(dex, 60) as usize;
    if str_off + str_cnt * 4 > dex.len() {
        return false;
    }
    let needle_bytes = needle.as_bytes();
    for i in 0..str_cnt {
        let data_off = read_u32_le(dex, str_off + i * 4) as usize;
        if let Ok(raw) = read_dex_string_bytes(dex, data_off)
            && raw == needle_bytes
        {
            return true;
        }
    }
    false
}

/// Returns true if any DEX blob contains the clean-room IdolFestive Private Exchange dialog class.
pub fn dex_has_private_billing_overlay(dex_slices: &[&[u8]]) -> bool {
    dex_slices
        .iter()
        .any(|dex| dex_contains_string(dex, PRIVATE_EXCHANGE_DIALOG_DESCRIPTOR))
}

/// Renames stock `Lcom/klab/jackpot/billing/UnityBridge;` in place to
/// `Lcom/klab/jackpot/billing/UnityBridgz;` so Android ART loads our clean-room
/// `com.klab.jackpot.billing.UnityBridge` from `classes2.dex` instead.
///
/// Modifies a single ASCII byte inside `string_data_item` after verifying that adjacent
/// `string_ids` entries preserve strict UTF-16 code-unit sort order (keeping every
/// `string_idx`, `type_idx`, `field_idx`, and `method_idx` unchanged).
pub fn rename_dex_unity_bridge_class(original: &[u8]) -> Result<(Vec<u8>, bool)> {
    if original.len() < 112 || &original[0..4] != DEX_MAGIC_PREFIX {
        bail!("invalid DEX file header");
    }
    if dex_contains_string(original, PRIVATE_EXCHANGE_DIALOG_DESCRIPTOR) {
        return Ok((original.to_vec(), false));
    }

    let str_cnt = read_u32_le(original, 56) as usize;
    let str_off = read_u32_le(original, 60) as usize;
    let type_cnt = read_u32_le(original, 64) as usize;
    let type_off = read_u32_le(original, 68) as usize;
    let class_cnt = read_u32_le(original, 96) as usize;
    let class_off = read_u32_le(original, 100) as usize;
    if str_off + str_cnt * 4 > original.len()
        || type_off + type_cnt * 4 > original.len()
        || class_off + class_cnt * 32 > original.len()
    {
        bail!("DEX header table bounds exceed file size");
    }

    let mut found_str_idx: Option<(usize, usize)> = None;
    for i in 0..str_cnt {
        let data_off = read_u32_le(original, str_off + i * 4) as usize;
        let raw = read_dex_string_bytes(original, data_off)?;
        if raw == KLAB_UNITY_BRIDGE_DESCRIPTOR.as_bytes() {
            found_str_idx = Some((i, data_off));
            break;
        }
    }
    let Some((str_idx, data_off)) = found_str_idx else {
        return Ok((original.to_vec(), false));
    };

    let defines_class = (0..class_cnt).any(|c| {
        let class_type_idx = read_u32_le(original, class_off + c * 32) as usize;
        if class_type_idx >= type_cnt {
            return false;
        }
        let desc_str_idx = read_u32_le(original, type_off + class_type_idx * 4) as usize;
        desc_str_idx == str_idx
    });
    if !defines_class {
        return Ok((original.to_vec(), false));
    }

    let renamed_bytes = KLAB_UNITY_BRIDGE_RENAMED_DESCRIPTOR.as_bytes();
    if renamed_bytes.len() != KLAB_UNITY_BRIDGE_DESCRIPTOR.len() {
        bail!("internal error: renamed UnityBridge descriptor length mismatch");
    }

    let renamed_u16 = decode_mutf8_utf16(renamed_bytes);
    if str_idx > 0 {
        let prev_off = read_u32_le(original, str_off + (str_idx - 1) * 4) as usize;
        let prev_bytes = read_dex_string_bytes(original, prev_off)?;
        if decode_mutf8_utf16(&prev_bytes) >= renamed_u16 {
            bail!(
                "cannot rename UnityBridge in place: preceding DEX string '{}' would violate sort order",
                String::from_utf8_lossy(&prev_bytes)
            );
        }
    }
    if str_idx + 1 < str_cnt {
        let next_off = read_u32_le(original, str_off + (str_idx + 1) * 4) as usize;
        let next_bytes = read_dex_string_bytes(original, next_off)?;
        if renamed_u16 >= decode_mutf8_utf16(&next_bytes) {
            bail!(
                "cannot rename UnityBridge in place: following DEX string '{}' would violate sort order",
                String::from_utf8_lossy(&next_bytes)
            );
        }
    }

    let (_utf16_len, text_start) = read_uleb128(original, data_off)?;
    let text_end = text_start + renamed_bytes.len();
    if text_end >= original.len() || original[text_end] != 0 {
        bail!("unexpected UnityBridge string_data_item layout in DEX");
    }

    let mut out = original.to_vec();
    out[text_start..text_end].copy_from_slice(renamed_bytes);

    let sha1_digest = Sha1::digest(&out[32..]);
    out[12..32].copy_from_slice(&sha1_digest);
    let checksum = adler32(&out[12..]);
    write_u32_le(&mut out, 8, checksum);

    Ok((out, true))
}
