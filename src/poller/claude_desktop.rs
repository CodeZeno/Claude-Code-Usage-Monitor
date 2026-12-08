//! Reads the OAuth token that the Claude desktop app keeps for its bundled
//! Claude Code build.
//!
//! Machines that only ever ran Claude Code through the desktop app have no
//! `~/.claude/.credentials.json`, because that file is written by the
//! standalone CLI login flow. The desktop app is an Electron application and
//! stores its token cache with Chromium's OSCrypt scheme instead: an
//! AES-256-GCM key sits DPAPI-wrapped in `Local State`, and each encrypted
//! value is `"v10" || nonce || ciphertext || tag`.
//!
//! Everything here is read-only, runs as the signed-in user, and degrades to
//! `None` whenever the layout is not what we expect.
#![allow(unsafe_code, reason = "calls Win32 APIs through the windows crate")]

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use crate::diagnose;

/// Newest layout first. The desktop app migrated its cache to
/// `oauth:tokenCacheV2` and leaves the older `oauth:tokenCache` key in place,
/// so both are tried and the first that yields a usable token wins.
const TOKEN_CACHE_KEYS: &[&str] = &["oauth:tokenCacheV2", "oauth:tokenCache"];
const VENDOR_PREFIX: &str = "anthropicpbc.";
const DPAPI_KEY_PREFIX: &[u8] = b"DPAPI";
const OS_CRYPT_PREFIX: &[u8] = b"v10";
const GCM_NONCE_LEN: usize = 12;
const GCM_TAG_LEN: usize = 16;
/// Desktop entries are keyed `"<install>:<user>:<base url>:<scopes>"`; the
/// usage endpoint needs both inference and profile scopes.
const INFERENCE_SCOPE: &str = "user:inference";
const PROFILE_SCOPE: &str = "user:profile";
const BCRYPT_INIT_AUTH_MODE_INFO_VERSION: u32 = 1;

pub(super) struct DesktopToken {
    pub(super) access_token: String,
    pub(super) expires_at: Option<i64>,
}

pub(super) fn config_paths() -> Vec<PathBuf> {
    data_directories()
        .into_iter()
        .map(|path| path.join("config.json"))
        .collect()
}

pub(super) fn data_directories() -> Vec<PathBuf> {
    data_directories_in(
        crate::known_folders::roaming_app_data_dir().as_deref(),
        crate::known_folders::local_app_data_dir().as_deref(),
    )
}

/// Prefer the migrated desktop data over legacy caches left behind by updates.
/// Keep ordinary and MSIX paths for older installs, with deterministic discovery.
/// Missing config files remain watchable candidates.
fn data_directories_in(roaming: Option<&Path>, local: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = local
        .map(|path| publisher_directories_in(&path.join("Claude-Data"), "claude_"))
        .unwrap_or_default();
    paths.extend(roaming.map(|path| path.join("Claude")));
    if let Some(local) = local {
        paths.extend(
            publisher_directories_in(&local.join("Packages"), "Claude_")
                .into_iter()
                .map(|path| path.join("LocalCache").join("Roaming").join("Claude")),
        );
    }
    paths
}

fn publisher_directories_in(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                // Newer builds name the folder `anthropicpbc.claude_<publisher>`.
                let name = name
                    .get(..VENDOR_PREFIX.len())
                    .filter(|head| head.eq_ignore_ascii_case(VENDOR_PREFIX))
                    .map_or(name, |_| &name[VENDOR_PREFIX.len()..]);
                name.strip_prefix(prefix).is_some_and(|publisher| {
                    publisher.len() == 13
                        && publisher
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                })
            })
        })
        .map(|entry| entry.path())
        .collect();
    let preferred = format!("{prefix}pzs8sxrjxfjjc");
    paths.sort_by_key(|path| {
        (
            path.file_name()
                .is_none_or(|name| name != preferred.as_str()),
            path.clone(),
        )
    });
    paths
}

fn local_state_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("Local State")
}

pub(super) fn read_token(config_path: &Path) -> Option<DesktopToken> {
    let config = match std::fs::read_to_string(config_path) {
        Ok(config) => config,
        Err(error) => {
            if diagnose::is_enabled() {
                diagnose::log_error(
                    &format!(
                        "unable to read Claude desktop config at {}",
                        config_path.display()
                    ),
                    error,
                );
            }
            return None;
        }
    };

    let caches = token_cache_values(&config);
    if caches.is_empty() {
        diagnose::log("Claude desktop config held no OAuth token cache");
        return None;
    }
    let key = os_crypt_key(&local_state_path(config_path))?;

    for (name, cache) in &caches {
        let Some(plaintext) = decrypt_os_crypt_value(cache, &key) else {
            diagnose::log(format!("unable to decrypt Claude desktop {name}"));
            continue;
        };
        let Ok(plaintext) = String::from_utf8(plaintext) else {
            diagnose::log(format!("Claude desktop {name} was not valid UTF-8"));
            continue;
        };
        if let Some(token) = select_token(&plaintext) {
            return Some(token);
        }
        diagnose::log(format!(
            "Claude desktop {name} held no usable inference token"
        ));
    }

    None
}

/// Signature over the encrypted cache rather than the file's mtime: the
/// desktop app rewrites `config.json` for unrelated state such as window
/// placement, and that must not read as a credential change.
pub(super) fn watch_signature(config_path: &Path) -> String {
    let key = format!("desktop:{}", config_path.display());
    let caches = std::fs::read_to_string(config_path)
        .ok()
        .map(|config| token_cache_values(&config))
        .unwrap_or_default();
    if caches.is_empty() {
        return format!("{key}|missing");
    }

    let mut signature = format!("{key}|present");
    for (name, cache) in caches {
        signature.push_str(&format!("|{name}:{}", fnv1a(cache.as_bytes())));
    }
    signature
}

/// Every token cache the config carries, newest layout first.
fn token_cache_values(config: &str) -> Vec<(&'static str, String)> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(config) else {
        return Vec::new();
    };
    TOKEN_CACHE_KEYS
        .iter()
        .filter_map(|key| {
            let value = json.get(*key)?.as_str()?;
            (!value.is_empty()).then(|| (*key, value.to_string()))
        })
        .collect()
}

/// Prefer both scopes required for usage, then inference-only, then unknown
/// layouts for compatibility. Expiry breaks ties within each scope group.
fn select_token(plaintext: &str) -> Option<DesktopToken> {
    let json: serde_json::Value = serde_json::from_str(plaintext).ok()?;
    let entries = json.as_object()?;

    let mut best: Option<((bool, bool, i64), DesktopToken)> = None;
    for (key, entry) in entries {
        let Some(access_token) = entry.get("token").and_then(|value| value.as_str()) else {
            continue;
        };
        if access_token.trim().is_empty() {
            continue;
        }
        let expires_at = entry.get("expiresAt").and_then(|value| value.as_i64());
        let scopes = entry_scopes(key);
        let inference = scopes.contains(&INFERENCE_SCOPE);
        let rank = (
            inference && scopes.contains(&PROFILE_SCOPE),
            inference,
            expires_at.unwrap_or(i64::MIN),
        );
        if best
            .as_ref()
            .is_some_and(|(best_rank, _)| *best_rank >= rank)
        {
            continue;
        }
        best = Some((
            rank,
            DesktopToken {
                access_token: access_token.to_string(),
                expires_at,
            },
        ));
    }

    best.map(|(_, token)| token)
}

fn entry_scopes(key: &str) -> Vec<&str> {
    let mut words = key.split_whitespace();
    let first = words.next().unwrap_or_default();
    // The first scope follows the ids and base URL and contains one colon.
    let first_scope = first
        .rmatch_indices(':')
        .nth(1)
        .map(|(index, _)| &first[index + 1..]);
    first_scope.into_iter().chain(words).collect()
}

/// Also used for Cursor, which wraps its auth tokens with the same Electron
/// `safeStorage` scheme.
pub(super) fn os_crypt_key(local_state_path: &Path) -> Option<Vec<u8>> {
    let local_state = std::fs::read_to_string(local_state_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&local_state).ok()?;
    let encoded = json.get("os_crypt")?.get("encrypted_key")?.as_str()?;
    let wrapped = base64_decode(encoded)?;
    let wrapped = wrapped.strip_prefix(DPAPI_KEY_PREFIX)?;
    dpapi_unprotect(wrapped)
}

pub(super) fn decrypt_os_crypt_value(value: &str, key: &[u8]) -> Option<Vec<u8>> {
    let blob = base64_decode(value)?;
    let body = blob.strip_prefix(OS_CRYPT_PREFIX)?;
    if body.len() < GCM_NONCE_LEN + GCM_TAG_LEN {
        return None;
    }
    let (nonce, rest) = body.split_at(GCM_NONCE_LEN);
    let (ciphertext, tag) = rest.split_at(rest.len() - GCM_TAG_LEN);
    aes_gcm_decrypt(key, nonce, ciphertext, tag)
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let input = input.trim_end_matches('=');
    if input.len() % 4 == 1 {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    let padding_mask = (1u32 << bits).saturating_sub(1);
    (buffer & padding_mask == 0).then_some(output)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[repr(C)]
struct CryptIntegerBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[repr(C)]
struct AuthenticatedCipherModeInfo {
    cb_size: u32,
    dw_info_version: u32,
    pb_nonce: *mut u8,
    cb_nonce: u32,
    pb_auth_data: *mut u8,
    cb_auth_data: u32,
    pb_tag: *mut u8,
    cb_tag: u32,
    pb_mac_context: *mut u8,
    cb_mac_context: u32,
    cb_aad: u32,
    cb_data: u64,
    dw_flags: u32,
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptUnprotectData(
        data_in: *const CryptIntegerBlob,
        data_description: *mut *mut u16,
        optional_entropy: *const CryptIntegerBlob,
        reserved: *mut c_void,
        prompt_struct: *mut c_void,
        flags: u32,
        data_out: *mut CryptIntegerBlob,
    ) -> i32;
}

extern "system" {
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptOpenAlgorithmProvider(
        algorithm: *mut *mut c_void,
        id: *const u16,
        implementation: *const u16,
        flags: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(algorithm: *mut c_void, flags: u32) -> i32;
    fn BCryptGetProperty(
        object: *mut c_void,
        property: *const u16,
        output: *mut u8,
        output_len: u32,
        result: *mut u32,
        flags: u32,
    ) -> i32;
    fn BCryptSetProperty(
        object: *mut c_void,
        property: *const u16,
        input: *const u8,
        input_len: u32,
        flags: u32,
    ) -> i32;
    fn BCryptGenerateSymmetricKey(
        algorithm: *mut c_void,
        key: *mut *mut c_void,
        key_object: *mut u8,
        key_object_len: u32,
        secret: *const u8,
        secret_len: u32,
        flags: u32,
    ) -> i32;
    fn BCryptDestroyKey(key: *mut c_void) -> i32;
    fn BCryptDecrypt(
        key: *mut c_void,
        input: *const u8,
        input_len: u32,
        padding_info: *const c_void,
        iv: *mut u8,
        iv_len: u32,
        output: *mut u8,
        output_len: u32,
        result: *mut u32,
        flags: u32,
    ) -> i32;
}

fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    let input = CryptIntegerBlob {
        cb_data: u32::try_from(data.len()).ok()?,
        pb_data: data.as_ptr() as *mut u8,
    };
    let mut output = CryptIntegerBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };

    // SAFETY: `input` borrows `data`, which outlives the call and is only read; `output` is a
    // live local that receives a LocalAlloc buffer. The other optional arguments may be null.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            &mut output,
        )
    };

    if ok == 0 || output.pb_data.is_null() {
        diagnose::log("unable to unwrap the Claude desktop OSCrypt key with DPAPI");
        return None;
    }

    // SAFETY: CryptUnprotectData succeeded, so `output` describes one LocalAlloc buffer of
    // `cb_data` bytes; it is copied before being freed exactly once with LocalFree.
    Some(unsafe {
        let key = std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec();
        LocalFree(output.pb_data as *mut c_void);
        key
    })
}

fn aes_gcm_decrypt(key: &[u8], nonce: &[u8], ciphertext: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    let algorithm_id = wide("AES");
    let mut algorithm: *mut c_void = std::ptr::null_mut();
    // SAFETY: `algorithm` is a live local out-pointer and `algorithm_id` is NUL-terminated and
    // outlives the call; a null implementation selects the default provider.
    if unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, algorithm_id.as_ptr(), std::ptr::null(), 0)
    } != 0
    {
        diagnose::log("unable to open the AES provider for the Claude desktop token cache");
        return None;
    }

    let plaintext = with_gcm_key(algorithm, key, |key_handle| {
        decrypt_with_key(key_handle, nonce, ciphertext, tag)
    });

    // SAFETY: `algorithm` was opened above, every key derived from it was destroyed inside
    // `with_gcm_key`, and it is closed exactly once here.
    unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
    plaintext
}

fn with_gcm_key(
    algorithm: *mut c_void,
    key: &[u8],
    decrypt: impl FnOnce(*mut c_void) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let chaining_property = wide("ChainingMode");
    let chaining_gcm = wide("ChainingModeGCM");
    // SAFETY: `algorithm` is an open provider handle from the caller. Both wide strings are
    // NUL-terminated locals, and the input length is the byte size of `chaining_gcm`.
    if unsafe {
        BCryptSetProperty(
            algorithm,
            chaining_property.as_ptr(),
            chaining_gcm.as_ptr() as *const u8,
            u32::try_from(std::mem::size_of_val(chaining_gcm.as_slice())).ok()?,
            0,
        )
    } != 0
    {
        diagnose::log("unable to select GCM chaining for the Claude desktop token cache");
        return None;
    }

    let object_length_property = wide("ObjectLength");
    let mut object_length = 0u32;
    let mut written = 0u32;
    // SAFETY: `algorithm` is open; the output pointer and length describe the local `u32`
    // `object_length`, and `written` is a live local.
    if unsafe {
        BCryptGetProperty(
            algorithm,
            object_length_property.as_ptr(),
            &mut object_length as *mut u32 as *mut u8,
            u32::try_from(std::mem::size_of::<u32>()).ok()?,
            &mut written,
            0,
        )
    } != 0
    {
        return None;
    }

    // The key object buffer must outlive the key handle it backs.
    let mut key_object = vec![0u8; object_length as usize];
    let mut key_handle: *mut c_void = std::ptr::null_mut();
    // SAFETY: `algorithm` is open; `key_object` has exactly `object_length` bytes and is kept
    // alive until after BCryptDestroyKey; `key` and `key_handle` are live for the call.
    if unsafe {
        BCryptGenerateSymmetricKey(
            algorithm,
            &mut key_handle,
            key_object.as_mut_ptr(),
            object_length,
            key.as_ptr(),
            u32::try_from(key.len()).ok()?,
            0,
        )
    } != 0
    {
        diagnose::log("unable to import the Claude desktop OSCrypt key");
        return None;
    }

    let plaintext = decrypt(key_handle);
    // SAFETY: `key_handle` was created above, is no longer used by `decrypt`, and is
    // destroyed exactly once, before its backing `key_object` is dropped.
    unsafe { BCryptDestroyKey(key_handle) };
    drop(key_object);
    plaintext
}

fn decrypt_with_key(
    key_handle: *mut c_void,
    nonce: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Option<Vec<u8>> {
    let mut nonce = nonce.to_vec();
    let mut tag = tag.to_vec();
    let mode_info = AuthenticatedCipherModeInfo {
        cb_size: u32::try_from(std::mem::size_of::<AuthenticatedCipherModeInfo>()).ok()?,
        dw_info_version: BCRYPT_INIT_AUTH_MODE_INFO_VERSION,
        pb_nonce: nonce.as_mut_ptr(),
        cb_nonce: u32::try_from(nonce.len()).ok()?,
        pb_auth_data: std::ptr::null_mut(),
        cb_auth_data: 0,
        pb_tag: tag.as_mut_ptr(),
        cb_tag: u32::try_from(tag.len()).ok()?,
        pb_mac_context: std::ptr::null_mut(),
        cb_mac_context: 0,
        cb_aad: 0,
        cb_data: 0,
        dw_flags: 0,
    };

    let mut plaintext = vec![0u8; ciphertext.len()];
    let mut written = 0u32;
    // SAFETY: `key_handle` is a live AES-GCM key. Input and output pointers and lengths come
    // from live slices of equal size; `mode_info` has `cb_size` set and points at the
    // local `nonce` and `tag` buffers, which outlive the call. GCM takes no IV here.
    let status = unsafe {
        BCryptDecrypt(
            key_handle,
            ciphertext.as_ptr(),
            u32::try_from(ciphertext.len()).ok()?,
            &mode_info as *const AuthenticatedCipherModeInfo as *const c_void,
            std::ptr::null_mut(),
            0,
            plaintext.as_mut_ptr(),
            u32::try_from(plaintext.len()).ok()?,
            &mut written,
            0,
        )
    };

    if status != 0 {
        diagnose::log("Claude desktop token cache failed AES-GCM authentication");
        return None;
    }

    plaintext.truncate(written as usize);
    Some(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_regular_and_store_installs_in_stable_order() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let roaming = root.join("Roaming");
        let local = root.join("Local");
        let packages = local.join("Packages");
        for name in [
            "Claude_aaaaaaaaaaaaa",
            "Claude_pzs8sxrjxfjjc",
            "Claude_short",
            "Other_pzs8sxrjxfjjc",
        ] {
            std::fs::create_dir_all(packages.join(name)).unwrap();
        }
        // A file with a plausible package name is not an installation.
        std::fs::write(packages.join("Claude_bbbbbbbbbbbbb"), "").unwrap();
        assert_eq!(
            data_directories_in(Some(&roaming), Some(&local)),
            vec![
                roaming.join("Claude"),
                packages.join("Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude"),
                packages.join("Claude_aaaaaaaaaaaaa/LocalCache/Roaming/Claude"),
            ]
        );
        assert_eq!(
            data_directories_in(Some(&roaming), Some(&root.join("absent"))),
            vec![roaming.join("Claude")]
        );
        assert!(data_directories_in(None, None).is_empty());
    }

    #[test]
    fn discovers_migrated_data_before_legacy_installs() {
        let temporary = tempfile::tempdir().unwrap();
        let roaming = temporary.path().join("Roaming");
        let local = temporary.path().join("Local");
        let migrated = local.join("Claude-Data");
        for name in [
            "claude_zzzzzzzzzzzzz",
            "claude_aaaaaaaaaaaaa",
            "claude_pzs8sxrjxfjjc",
            "claude_short",
            "claude_aaaaaaaaaaaaaa",
            "claude_aaaaaaaaaaaaA",
            "claude_aaaaaaaaaaaa-",
            "claude_aaaaaaaaaaaaé",
            "Claude_ccccccccccccc",
            "other_pzs8sxrjxfjjc",
        ] {
            std::fs::create_dir_all(migrated.join(name)).unwrap();
        }
        std::fs::write(migrated.join("claude_bbbbbbbbbbbbb"), "").unwrap();
        let expected = vec![
            migrated.join("claude_pzs8sxrjxfjjc"),
            migrated.join("claude_aaaaaaaaaaaaa"),
            migrated.join("claude_zzzzzzzzzzzzz"),
        ];
        // Migrated-only installs do not require an old package directory or config.
        assert_eq!(data_directories_in(None, Some(&local)), expected);
        let legacy_store = local.join("Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude");
        std::fs::create_dir_all(&legacy_store).unwrap();
        let expected: Vec<_> = expected
            .into_iter()
            .chain([roaming.join("Claude"), legacy_store])
            .collect();
        assert_eq!(data_directories_in(Some(&roaming), Some(&local)), expected);
        // Local State must be read alongside each discovered config.
        let config = expected[0].join("config.json");
        assert_eq!(local_state_path(&config), expected[0].join("Local State"));
    }

    #[test]
    fn discovers_vendor_prefixed_data_folders() {
        let temporary = tempfile::tempdir().unwrap();
        let local = temporary.path().join("Local");
        let migrated = local.join("Claude-Data");
        for name in [
            "anthropicpbc.claude_fnn82j28hfe8t",
            "AnthropicPBC.claude_aaaaaaaaaaaaa",
            "claude_pzs8sxrjxfjjc",
            "anthropicpbc.claude_short",
            "anthropicpbc.other_fnn82j28hfe8t",
            "vendor.claude_fnn82j28hfe8t",
        ] {
            std::fs::create_dir_all(migrated.join(name)).unwrap();
        }
        let packages = local.join("Packages");
        std::fs::create_dir_all(packages.join("AnthropicPBC.Claude_fnn82j28hfe8t")).unwrap();
        let store = |name: &str| packages.join(name).join("LocalCache/Roaming/Claude");
        assert_eq!(
            data_directories_in(None, Some(&local)),
            vec![
                migrated.join("claude_pzs8sxrjxfjjc"),
                migrated.join("AnthropicPBC.claude_aaaaaaaaaaaaa"),
                migrated.join("anthropicpbc.claude_fnn82j28hfe8t"),
                store("AnthropicPBC.Claude_fnn82j28hfe8t"),
            ]
        );
    }

    #[test]
    fn usage_scopes_outrank_a_newer_inference_only_token() {
        let token = select_token(r#"{
            "install:user:https://api.anthropic.com:user:inference": {"token":"inference-only","expiresAt":9000000000000},
            "install:user:https://api.anthropic.com:user:profile user:inference": {"token":"usage","expiresAt":8000000000000},
            "install:user:https://api.anthropic.com:user:inference user:profile": {"token":"older-usage","expiresAt":7000000000000}
        }"#).unwrap();
        assert_eq!(token.access_token, "usage");
    }

    #[test]
    fn scope_matching_uses_whole_scopes_and_keeps_unknown_layout_fallback() {
        let token = select_token(r#"{
            "install:user:inference:https://api.anthropic.com:user:profile": {"token":"misleading-id","expiresAt":9000000000000},
            "install:user:https://api.anthropic.com:user:inference_extra user:profile": {"token":"scope-prefix","expiresAt":9000000000000},
            "install:user:https://api.anthropic.com:user:inference": {"token":"inference","expiresAt":8000000000000}
        }"#).unwrap();
        assert_eq!(token.access_token, "inference");
        assert_eq!(
            select_token(r#"{"future-layout":{"token":"fallback"}}"#)
                .unwrap()
                .access_token,
            "fallback"
        );
    }

    #[test]
    fn selects_the_freshest_inference_scoped_token() {
        let plaintext = r#"{
            "install:user:https://api.anthropic.com:user:profile": {
                "token": "profile-only",
                "expiresAt": 9000000000000
            },
            "install:user:https://api.anthropic.com:user:inference user:profile": {
                "token": "current",
                "expiresAt": 1818644595762
            },
            "install:old:https://api.anthropic.com:user:inference": {
                "token": "stale",
                "expiresAt": 1518644595762
            }
        }"#;

        let token = select_token(plaintext).expect("an inference token should be selected");
        assert_eq!(token.access_token, "current");
        assert_eq!(token.expires_at, Some(1818644595762));
    }

    #[test]
    fn ignores_entries_without_a_usable_token() {
        assert!(select_token(r#"{"install:user:scope": {"expiresAt": 1}}"#).is_none());
        assert!(select_token(r#"{"install:user:scope": {"token": ""}}"#).is_none());
        assert!(select_token("not json").is_none());
    }

    #[test]
    fn reads_the_token_cache_out_of_a_desktop_config() {
        let config = r#"{"locale": "en-US", "oauth:tokenCache": "djEwYWJj"}"#;
        assert_eq!(
            token_cache_values(config),
            vec![("oauth:tokenCache", "djEwYWJj".to_string())]
        );
        assert!(token_cache_values(r#"{"locale": "en-US"}"#).is_empty());
        assert!(token_cache_values("not json").is_empty());
    }

    #[test]
    fn prefers_the_v2_cache_but_keeps_the_legacy_one_as_a_fallback() {
        let config = r#"{"oauth:tokenCache": "djEwb2xk", "oauth:tokenCacheV2": "djEwbmV3"}"#;
        assert_eq!(
            token_cache_values(config),
            vec![
                ("oauth:tokenCacheV2", "djEwbmV3".to_string()),
                ("oauth:tokenCache", "djEwb2xk".to_string()),
            ]
        );
    }

    #[test]
    fn ignores_emptied_token_caches() {
        // The desktop app leaves the key in place with an empty value after a
        // migration; that must not mask a populated cache under the other key.
        let config = r#"{"oauth:tokenCacheV2": "", "oauth:tokenCache": "djEwb2xk"}"#;
        assert_eq!(
            token_cache_values(config),
            vec![("oauth:tokenCache", "djEwb2xk".to_string())]
        );
    }

    #[test]
    fn rejects_blobs_that_are_not_os_crypt_v10() {
        // Valid base64, but the version prefix is not "v10".
        assert!(decrypt_os_crypt_value("bm90LXYxMC1kYXRh", &[0u8; 32]).is_none());
        // Right prefix, too short to hold a nonce and a tag.
        assert!(decrypt_os_crypt_value("djEwc2hvcnQ", &[0u8; 32]).is_none());
        assert!(decrypt_os_crypt_value("!!!", &[0u8; 32]).is_none());
    }

    #[test]
    fn decodes_standard_base64_with_and_without_padding() {
        assert_eq!(base64_decode("djEw").unwrap(), b"v10");
        assert_eq!(base64_decode("YWJjZA==").unwrap(), b"abcd");
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("a-b_").is_none());
    }

    /// Ignored by default: this one proves the real DPAPI + AES-GCM path
    /// against whatever the Claude desktop app has on the current machine.
    /// Run it with `cargo test -- --ignored` while signed in to the app.
    #[test]
    #[ignore = "requires a signed-in Claude desktop app on this machine"]
    fn reads_a_token_from_the_installed_desktop_app() {
        let token = config_paths()
            .iter()
            .find_map(|path| read_token(path))
            .expect("the desktop app should expose a token");
        assert!(token.access_token.starts_with("sk-ant-"));
        assert!(token.expires_at.unwrap_or_default() > 0);
    }

    #[test]
    fn watch_signature_reports_missing_config() {
        let signature = watch_signature(Path::new("C:/nonexistent/Claude/config.json"));
        assert!(signature.ends_with("|missing"), "{signature}");
    }
}
