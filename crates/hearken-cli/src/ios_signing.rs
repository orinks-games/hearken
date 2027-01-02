//! App Store Connect, for `hearken release --ios`: the provisioning
//! profile a signed build embeds, the next build number, and the upload.
//!
//! Everything goes through an App Store Connect API key, read from the
//! environment: `ASC_KEY_ID`, `ASC_ISSUER_ID`, and the key itself as
//! `ASC_KEY_PATH` (the downloaded `AuthKey_<id>.p8`), `ASC_KEY_P8` (its
//! text) or `ASC_KEY_P8_BASE64`. Nothing here makes or revokes a
//! certificate: the signing identity is one the developer already has.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const API: &str = "https://api.appstoreconnect.apple.com";
const CERTIFICATE_TYPES: &[&str] = &["DISTRIBUTION", "IOS_DISTRIBUTION"];
const PROFILE_TYPE: &str = "IOS_APP_STORE";
/// Seconds a token lasts; Apple allows twenty minutes.
const TOKEN_LIFETIME: u64 = 15 * 60;

const ACCESS_HELP: &str = "Check that ASC_KEY_ID and ASC_ISSUER_ID belong to the key in \
     ASC_KEY_P8, that the key has not been revoked, and that it has the App Manager role.";

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// Standard or URL-safe base64, padding and line breaks ignored.
fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut have) = (0u32, 0u8);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    Some(out)
}

/// An ASN.1 DER ECDSA signature as the fixed-width r||s a JWT carries.
fn der_to_raw_signature(der: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let bad = || "openssl returned a signature in an unexpected format.".to_string();
    if der.len() < 8 || der[0] != 0x30 {
        return Err(bad());
    }
    let mut pos = if der[1] & 0x80 != 0 {
        2 + usize::from(der[1] & 0x7f)
    } else {
        2
    };
    let mut raw = Vec::with_capacity(size * 2);
    for _ in 0..2 {
        if der.get(pos) != Some(&0x02) {
            return Err(bad());
        }
        let length = usize::from(*der.get(pos + 1).ok_or_else(bad)?);
        let value = der.get(pos + 2..pos + 2 + length).ok_or_else(bad)?;
        let first = value.iter().position(|&b| b != 0).unwrap_or(value.len());
        let trimmed = &value[first..];
        if trimmed.len() > size {
            return Err(bad());
        }
        raw.extend(std::iter::repeat_n(0u8, size - trimmed.len()));
        raw.extend_from_slice(trimmed);
        pos += 2 + length;
    }
    Ok(raw)
}

fn sign_es256(input: &[u8], key: &Path) -> Result<Vec<u8>, String> {
    let refused = || {
        "openssl could not sign with the App Store Connect key. Check that ASC_KEY_P8 holds the \
         text of the downloaded AuthKey .p8 file."
            .to_string()
    };
    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-sign"])
        .arg(key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| refused())?;
    child
        .stdin
        .take()
        .ok_or_else(refused)?
        .write_all(input)
        .map_err(|_| refused())?;
    let out = child.wait_with_output().map_err(|_| refused())?;
    if !out.status.success() {
        return Err(refused());
    }
    der_to_raw_signature(&out.stdout, 32)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn make_token(key_id: &str, issuer: &str, key: &Path) -> Result<String, String> {
    let issued = now();
    let header = json!({"alg": "ES256", "kid": key_id, "typ": "JWT"});
    let payload = json!({
        "iss": issuer,
        "iat": issued,
        "exp": issued + TOKEN_LIFETIME,
        "aud": "appstoreconnect-v1",
    });
    let input = format!(
        "{}.{}",
        b64url(header.to_string().as_bytes()),
        b64url(payload.to_string().as_bytes())
    );
    let signature = sign_es256(input.as_bytes(), key)?;
    Ok(format!("{input}.{}", b64url(&signature)))
}

/// The key's PEM text with its line breaks put back: a secret store may
/// have turned them into spaces.
fn repair_pem(text: &str) -> String {
    let body: String = text
        .replace("-----BEGIN PRIVATE KEY-----", "")
        .replace("-----END PRIVATE KEY-----", "")
        .split_whitespace()
        .collect();
    let mut out = String::from("-----BEGIN PRIVATE KEY-----\n");
    for line in body.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str("-----END PRIVATE KEY-----\n");
    out
}

/// A folder only this user can read, removed when dropped, holding the
/// key as `AuthKey_<id>.p8`.
struct KeyDir {
    dir: tempfile::TempDir,
    key: PathBuf,
}

impl KeyDir {
    fn from_env(key_id: &str) -> Result<KeyDir, String> {
        let text = if let Some(path) = env_trimmed("ASC_KEY_PATH") {
            std::fs::read_to_string(&path).map_err(|e| format!("Could not read {path}: {e}"))?
        } else if let Some(text) = env_trimmed("ASC_KEY_P8") {
            text
        } else if let Some(encoded) = env_trimmed("ASC_KEY_P8_BASE64") {
            b64_decode(&encoded)
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .ok_or("ASC_KEY_P8_BASE64 is not base64 text.")?
        } else {
            return Err(
                "ASC_KEY_ID is set, but the key is not: set ASC_KEY_P8 to the text of the \
                 AuthKey .p8 file, or ASC_KEY_PATH to the file."
                    .into(),
            );
        };
        Self::stage(key_id, &text, &std::env::temp_dir())
    }

    fn stage(key_id: &str, text: &str, parent: &Path) -> Result<Self, String> {
        if key_id.is_empty() || !key_id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("Invalid ASC_KEY_ID.".into());
        }
        // Two live API clients may start in the same second. Each owns
        // a fresh private directory, including on a partial write failure.
        let mut folder = tempfile::Builder::new();
        folder.prefix("hearken-asc-");
        let mut file = std::fs::OpenOptions::new();
        file.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            folder.permissions(std::fs::Permissions::from_mode(0o700));
            file.mode(0o600);
        }
        let dir = folder.tempdir_in(parent).map_err(|e| e.to_string())?;
        let key = dir.path().join(format!("AuthKey_{key_id}.p8"));
        std::io::Write::write_all(
            &mut file.open(&key).map_err(|e| e.to_string())?,
            repair_pem(text).as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        Ok(KeyDir { dir, key })
    }
}

fn credentials() -> Result<Option<(String, String, KeyDir)>, String> {
    let Some(key_id) = env_trimmed("ASC_KEY_ID") else {
        return Ok(None);
    };
    let issuer = env_trimmed("ASC_ISSUER_ID")
        .ok_or("ASC_KEY_ID is set, but ASC_ISSUER_ID is not: set both.")?;
    let keys = KeyDir::from_env(&key_id)?;
    Ok(Some((key_id, issuer, keys)))
}

/// `application/x-www-form-urlencoded`.
fn urlencode(pairs: &[(&str, &str)]) -> String {
    let enc = |s: &str| {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                    out.push(b as char)
                }
                b' ' => out.push('+'),
                other => out.push_str(&format!("%{other:02X}")),
            }
        }
        out
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The titles and details of an API error, never the request.
fn error_text(body: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return String::new();
    };
    parsed["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .map(|e| {
            format!(
                "{}: {}",
                e["title"].as_str().unwrap_or_default(),
                e["detail"].as_str().unwrap_or_default()
            )
            .trim_matches(|c| c == ':' || c == ' ')
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn data(reply: &Value) -> &[Value] {
    reply["data"].as_array().map_or(&[], Vec::as_slice)
}

fn id_of(value: &Value) -> Result<String, String> {
    value["id"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| "App Store Connect sent a record with no id.".to_string())
}

fn normalize_serial(serial: &str) -> String {
    let trimmed = serial.trim().to_uppercase();
    let trimmed = trimmed.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.to_string()
    }
}

fn version_key(text: &str) -> Option<Vec<u64>> {
    text.split('.').map(|p| p.trim().parse().ok()).collect()
}

/// The next build number after every `(short version, build number)`
/// uploaded so far. Refuses a version lower than one already uploaded.
fn next_build(builds: &[(String, String)], version: &str) -> Result<u64, String> {
    let wanted = version_key(version);
    let mut highest = 0;
    for (short, number) in builds {
        if let (Some(wanted), Some(seen)) = (&wanted, version_key(short)) {
            if seen > *wanted {
                return Err(format!(
                    "TestFlight already has version {short}, which is higher than this build's \
                     {version}. Apple refuses an upload to a closed version: raise the version \
                     in Cargo.toml first."
                ));
            }
        }
        // A dotted build such as 5.2 is passed by the next whole number, 6.
        if let Some(Some(&lead)) = version_key(number).as_ref().map(|parts| parts.first()) {
            highest = highest.max(lead);
        }
    }
    Ok(highest + 1)
}

pub struct Api {
    key_id: String,
    issuer: String,
    keys: KeyDir,
}

impl Api {
    /// The API, when the environment holds a key. `None` with no
    /// `ASC_KEY_ID`: the caller then needs its profile and build number
    /// given.
    pub fn from_env() -> Result<Option<Api>, String> {
        let Some((key_id, issuer, keys)) = credentials()? else {
            return Ok(None);
        };
        // Verify the key signs cleanly up front before any build starts.
        let _ = make_token(&key_id, &issuer, &keys.key)?;
        Ok(Some(Api {
            key_id,
            issuer,
            keys,
        }))
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let token = make_token(&self.key_id, &self.issuer, &self.keys.key)?;
        let request = ureq::request(method, &format!("{API}{path}"))
            .set("Authorization", &format!("Bearer {token}"));
        let response = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None => request.call(),
        };
        let short = path.split('?').next().unwrap_or(path);
        match response {
            Ok(response) => {
                let text = response.into_string().unwrap_or_default();
                if text.is_empty() {
                    return Ok(json!({}));
                }
                serde_json::from_str(&text)
                    .map_err(|_| "App Store Connect sent a reply that is not JSON.".to_string())
            }
            Err(ureq::Error::Status(code, response)) => {
                let detail = error_text(&response.into_string().unwrap_or_default());
                let help = if matches!(code, 401 | 403) {
                    format!(" {ACCESS_HELP}")
                } else {
                    String::new()
                };
                Err(format!(
                    "App Store Connect: {method} {short} failed with HTTP {code}. {detail}{help}"
                ))
            }
            Err(_) => Err("Could not reach the App Store Connect API. Run it again.".into()),
        }
    }

    /// The team's distribution certificate with this serial number.
    fn certificate(&self, serial: &str) -> Result<String, String> {
        let query = urlencode(&[("filter[serialNumber]", serial), ("limit", "200")]);
        let reply = self.call("GET", &format!("/v1/certificates?{query}"), None)?;
        for cert in data(&reply) {
            let attributes = &cert["attributes"];
            if normalize_serial(attributes["serialNumber"].as_str().unwrap_or_default()) != serial {
                continue;
            }
            let kind = attributes["certificateType"].as_str().unwrap_or_default();
            if !CERTIFICATE_TYPES.contains(&kind) {
                return Err(format!(
                    "The signing identity is a {kind} certificate, not a distribution one. \
                     TestFlight needs an Apple Distribution certificate."
                ));
            }
            return id_of(cert);
        }
        Err(format!(
            "The signing identity's certificate (serial {serial}) is not on the team this App \
             Store Connect key belongs to: it was revoked, has expired, or is another team's."
        ))
    }

    fn bundle(&self, identifier: &str) -> Result<String, String> {
        let query = urlencode(&[("filter[identifier]", identifier), ("limit", "200")]);
        let reply = self.call("GET", &format!("/v1/bundleIds?{query}"), None)?;
        data(&reply)
            .iter()
            .find(|item| item["attributes"]["identifier"] == identifier)
            .map(id_of)
            .unwrap_or_else(|| {
                Err(format!(
                    "The bundle ID {identifier} is not registered on the team. Register it at \
                     developer.apple.com, Certificates, Identifiers & Profiles, Identifiers, and \
                     make the app's record in App Store Connect."
                ))
            })
    }

    /// Writes the App Store profile for this app and signing identity to
    /// `out`: the active one that names the identity's certificate, or a
    /// new one when there is none.
    pub fn app_store_profile(
        &self,
        bundle_id: &str,
        identity: &str,
        keychain: Option<&str>,
        out: &Path,
    ) -> Result<(), String> {
        let serial = identity_serial(identity, keychain)?;
        let certificate = self.certificate(&serial)?;
        let bundle = self.bundle(bundle_id)?;
        let query = urlencode(&[
            ("filter[profileType]", PROFILE_TYPE),
            ("filter[profileState]", "ACTIVE"),
            ("include", "bundleId,certificates"),
            ("limit", "200"),
            ("limit[certificates]", "50"),
        ]);
        let reply = self.call("GET", &format!("/v1/profiles?{query}"), None)?;
        let content = |profile: &Value| {
            profile["attributes"]["profileContent"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(String::from)
        };
        let expires = |profile: &Value| {
            profile["attributes"]["expirationDate"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        let found = data(&reply)
            .iter()
            .filter(|profile| {
                profile["relationships"]["bundleId"]["data"]["id"] == bundle.as_str()
                    && profile["relationships"]["certificates"]["data"]
                        .as_array()
                        .is_some_and(|certs| certs.iter().any(|c| c["id"] == certificate.as_str()))
                    && content(profile).is_some()
            })
            .max_by_key(|profile| expires(profile))
            .and_then(content);
        let content = match found {
            Some(content) => content,
            None => {
                let body = json!({"data": {
                    "type": "profiles",
                    "attributes": {
                        "name": format!("{bundle_id} App Store (hearken)"),
                        "profileType": PROFILE_TYPE,
                    },
                    "relationships": {
                        "bundleId": {"data": {"type": "bundleIds", "id": bundle}},
                        "certificates": {"data": [{"type": "certificates", "id": certificate}]},
                    },
                }});
                let made = self.call("POST", "/v1/profiles", Some(&body))?;
                content(&made["data"]).ok_or("App Store Connect made a profile with no content.")?
            }
        };
        let bytes = b64_decode(&content).ok_or("The profile's content is not base64.")?;
        std::fs::write(out, bytes).map_err(|e| format!("Could not write {}: {e}", out.display()))
    }

    /// The App Store Connect record ID for `bundle_id`.
    pub fn app_id(&self, bundle_id: &str) -> Result<String, String> {
        let query = urlencode(&[("filter[bundleId]", bundle_id), ("limit", "10")]);
        let apps = self.call("GET", &format!("/v1/apps?{query}"), None)?;
        data(&apps)
            .iter()
            .find(|app| app["attributes"]["bundleId"] == bundle_id)
            .map(id_of)
            .unwrap_or_else(|| {
                Err(format!(
                    "App Store Connect has no app with the bundle ID {bundle_id}. Make its record \
                     at appstoreconnect.apple.com, Apps, New App."
                ))
            })
    }

    /// One more than the highest build number uploaded for the app.
    pub fn next_build_number(&self, bundle_id: &str, version: &str) -> Result<String, String> {
        let app = self.app_id(bundle_id)?;
        let query = urlencode(&[
            ("filter[app]", &app),
            ("include", "preReleaseVersion"),
            ("fields[builds]", "version,preReleaseVersion"),
            ("fields[preReleaseVersions]", "version"),
            ("sort", "-uploadedDate"),
            ("limit", "200"),
        ]);
        let reply = self.call("GET", &format!("/v1/builds?{query}"), None)?;
        let included = reply["included"].as_array().map_or(&[][..], Vec::as_slice);
        let builds: Vec<(String, String)> = data(&reply)
            .iter()
            .map(|build| {
                let related = &build["relationships"]["preReleaseVersion"]["data"]["id"];
                let short = included
                    .iter()
                    .find(|i| i["type"] == "preReleaseVersions" && &i["id"] == related)
                    .and_then(|i| i["attributes"]["version"].as_str())
                    .unwrap_or_default();
                let number = build["attributes"]["version"].as_str().unwrap_or_default();
                (short.to_string(), number.to_string())
            })
            .collect();
        next_build(&builds, version).map(|n| n.to_string())
    }

    /// Polls App Store Connect until `build_number` appears and finishes
    /// processing (`VALID`), returning the build's API ID.
    pub fn wait_for_build(
        &self,
        app_id: &str,
        short_version: Option<&str>,
        build_number: &str,
        timeout: std::time::Duration,
    ) -> Result<String, String> {
        let deadline = std::time::Instant::now() + timeout;
        let path = build_lookup_path(app_id, short_version, build_number);
        let mut last_state = "not listed yet".to_string();
        loop {
            let reply = self.call("GET", &path, None)?;
            if let Some(build) = data(&reply).first() {
                let id = id_of(build)?;
                let state = build["attributes"]["processingState"]
                    .as_str()
                    .unwrap_or("PROCESSING");
                match state {
                    "VALID" => return Ok(id),
                    "FAILED" | "INVALID" => {
                        return Err(format!(
                            "App Store Connect rejected build {build_number} ({state}). Check the \
                             processing email from Apple."
                        ));
                    }
                    other => {
                        if other != last_state {
                            println!("Build {build_number} is {other} in App Store Connect...");
                            last_state = other.to_string();
                        }
                    }
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "Build {build_number} did not finish processing within {} minutes (last \
                     state: {last_state}). Re-run `hearken ios-distribute --build={build_number}` \
                     once Apple finishes processing it.",
                    timeout.as_secs() / 60
                ));
            }
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    }

    /// Creates or updates the build's TestFlight "What to Test" localization.
    pub fn set_what_to_test(&self, build_id: &str, note: &str, locale: &str) -> Result<(), String> {
        let reply = self.call(
            "GET",
            &format!("/v1/builds/{build_id}/betaBuildLocalizations?limit=50"),
            None,
        )?;
        if let Some(loc_id) = crate::testflight::find_localization_id(&reply, locale) {
            let body = crate::testflight::build_localization_patch_body(&loc_id, note);
            self.call(
                "PATCH",
                &format!("/v1/betaBuildLocalizations/{loc_id}"),
                Some(&body),
            )?;
        } else {
            let body = crate::testflight::build_localization_create_body(build_id, locale, note);
            self.call("POST", "/v1/betaBuildLocalizations", Some(&body))?;
        }
        Ok(())
    }

    /// Lists all TestFlight beta groups for `app_id`.
    pub fn list_beta_groups(&self, app_id: &str) -> Result<Value, String> {
        self.call(
            "GET",
            &format!("/v1/apps/{app_id}/betaGroups?limit=200"),
            None,
        )
    }

    /// Attaches `build_id` to a TestFlight beta group.
    pub fn add_build_to_beta_group(&self, group_id: &str, build_id: &str) -> Result<(), String> {
        let body = crate::testflight::beta_group_builds_body(build_id);
        self.call(
            "POST",
            &format!("/v1/betaGroups/{group_id}/relationships/builds"),
            Some(&body),
        )?;
        Ok(())
    }

    /// True if `build_id` already has a Beta App Review submission.
    pub fn beta_review_submitted(&self, build_id: &str) -> Result<bool, String> {
        let path = format!("/v1/builds/{build_id}/betaAppReviewSubmission");
        match self.call("GET", &path, None) {
            Ok(reply) => Ok(!reply["data"].is_null()),
            Err(err) if err.contains("HTTP 404") => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Submits `build_id` for Beta App Review (required for external groups).
    pub fn submit_beta_review(&self, build_id: &str) -> Result<(), String> {
        let body = crate::testflight::beta_review_submission_body(build_id);
        self.call("POST", "/v1/betaAppReviewSubmissions", Some(&body))?;
        Ok(())
    }
}

fn build_lookup_path(app_id: &str, short_version: Option<&str>, build_number: &str) -> String {
    let mut params = vec![
        ("filter[app]", app_id),
        ("filter[version]", build_number),
        ("fields[builds]", "version,processingState"),
        ("sort", "-uploadedDate"),
        ("limit", "5"),
    ];
    if let Some(version) = short_version {
        params.push(("filter[preReleaseVersion.version]", version));
    }
    format!("/v1/builds?{}", urlencode(&params))
}

/// The serial number of the certificate behind a signing identity (its
/// name or SHA-1), as uppercase hex without leading zeros.
fn identity_serial(identity: &str, keychain: Option<&str>) -> Result<String, String> {
    let sha1 = identity.len() == 40 && identity.bytes().all(|b| b.is_ascii_hexdigit());
    let mut find = Command::new("security");
    find.args(["find-certificate", "-a", "-Z", "-p"]);
    if !sha1 {
        find.args(["-c", identity]);
    }
    if let Some(keychain) = keychain {
        find.arg(keychain);
    }
    let listed = crate::ios::capture(&mut find)?;
    // With -Z each certificate follows its "SHA-1 hash:" line.
    let mut pem = String::new();
    let mut keep = !sha1;
    for line in listed.lines() {
        if let Some(hash) = line.strip_prefix("SHA-1 hash:") {
            if !pem.is_empty() {
                break;
            }
            keep = !sha1 || hash.trim().eq_ignore_ascii_case(identity);
        } else if keep && (line.starts_with("-----") || !line.contains(':')) {
            pem.push_str(line);
            pem.push('\n');
        }
    }
    if pem.is_empty() {
        return Err(format!(
            "No certificate for the signing identity {identity:?} is in the keychain."
        ));
    }
    let mut child = Command::new("openssl")
        .args(["x509", "-noout", "-serial"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run openssl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(pem.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .split_once('=')
        .map(|(_, serial)| normalize_serial(serial))
        .ok_or_else(|| "openssl could not read the signing identity's certificate.".to_string())
}

/// Sends the `.ipa` to App Store Connect with Xcode's `altool`.
pub fn upload(ipa: &Path, existing: Option<&Api>) -> Result<(), String> {
    // Reuse the key already staged and verified for distribution.
    let owned;
    let api = match existing {
        Some(api) => api,
        None => {
            owned = Api::from_env()?.ok_or("--upload needs an App Store Connect API key.")?;
            &owned
        }
    };
    println!("Uploading {}...", ipa.display());
    let status = Command::new("xcrun")
        .args(["altool", "--upload-app", "--type", "ios", "--file"])
        .arg(ipa)
        .args(["--apiKey", &api.key_id, "--apiIssuer", &api.issuer])
        // Where altool looks for AuthKey_<id>.p8.
        .env("API_PRIVATE_KEYS_DIR", api.keys.dir.path())
        .status()
        .map_err(|e| format!("Could not run xcrun altool: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "The upload failed ({status}); altool's lines above say why. {ACCESS_HELP}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_distribution_setups_keep_private_keys_separate() {
        let root = tempfile::tempdir().unwrap();
        let stage = || KeyDir::stage("ABC123", "first", root.path()).unwrap();
        let first = stage();
        let contents = std::fs::read(&first.key).unwrap();
        let second = KeyDir::stage("ABC123", "second", root.path()).unwrap();
        assert_ne!(first.key, second.key);
        assert_eq!(std::fs::read(&first.key).unwrap(), contents);
        assert_ne!(std::fs::read(&second.key).unwrap(), contents);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for (path, mode) in [(first.dir.path(), 0o700), (&first.key, 0o600)] {
                assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, mode);
            }
        }
        drop(second);
        assert!(first.key.exists());
        drop(first);
        drop(stage());
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn unsafe_ids_and_existing_files_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("AuthKey_ABC123.p8");
        std::fs::write(&other, "unrelated").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, root.path().join("hearken-asc-existing")).unwrap();
        for id in ["", "../../ABC123", "a/b", r"a\b"] {
            assert!(KeyDir::stage(id, "secret", root.path()).is_err());
        }
        assert!(KeyDir::stage("ABC123", "secret", &other).is_err());
        drop(KeyDir::stage("ABC123", "secret", root.path()).unwrap());
        assert_eq!(std::fs::read_to_string(other).unwrap(), "unrelated");
    }

    #[test]
    fn der_signatures_become_fixed_width() {
        // r = 1 (one byte), s = 0x00ff.. padded with a sign byte.
        let mut der = vec![0x30, 0x00, 0x02, 0x01, 0x01, 0x02, 0x21, 0x00];
        der.extend([0xff; 32]);
        der[1] = (der.len() - 2) as u8;
        let raw = der_to_raw_signature(&der, 32).unwrap();
        assert_eq!(raw.len(), 64);
        assert_eq!(raw[31], 1);
        assert!(raw[..31].iter().all(|b| *b == 0));
        assert!(raw[32..].iter().all(|b| *b == 0xff));
        assert!(der_to_raw_signature(&[0x31, 0x00], 32).is_err());
    }

    #[test]
    fn base64_goes_both_ways() {
        for text in ["", "a", "ab", "abc", "{\"alg\":\"ES256\"}", "\u{fb}\u{ff}?"] {
            let encoded = b64url(text.as_bytes());
            assert!(!encoded.contains(['+', '/', '=']));
            assert_eq!(b64_decode(&encoded).unwrap(), text.as_bytes());
        }
        assert_eq!(b64_decode("aGVs\nbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("a*b"), None);
    }

    #[test]
    fn a_key_with_spaces_for_line_breaks_is_repaired() {
        let body = "A".repeat(100);
        let flat = format!(
            "-----BEGIN PRIVATE KEY----- {} {} -----END PRIVATE KEY-----",
            &body[..64],
            &body[64..]
        );
        let pem = repair_pem(&flat);
        let lines: Vec<&str> = pem.lines().collect();
        assert_eq!(lines[0], "-----BEGIN PRIVATE KEY-----");
        assert_eq!(lines[1].len(), 64);
        assert_eq!(lines[2].len(), 36);
        assert_eq!(lines[3], "-----END PRIVATE KEY-----");
        assert_eq!(repair_pem(&pem), pem);
    }

    #[test]
    fn build_numbers_rise_past_every_upload() {
        let builds = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(v, n)| (v.to_string(), n.to_string()))
                .collect()
        };
        assert_eq!(next_build(&[], "1.0.0"), Ok(1));
        assert_eq!(
            next_build(
                &builds(&[("1.0.0", "7"), ("0.9.0", "12"), ("1.0.0", "2026.1")]),
                "1.0.0"
            ),
            Ok(2027)
        );
        assert!(next_build(&builds(&[("1.1.0", "3")]), "1.0.9").is_err());
        assert_eq!(
            next_build(&builds(&[("1.0.0", "4"), ("1.0.0", "5.2")]), "1.0.0"),
            Ok(6)
        );
    }

    #[test]
    fn queries_are_encoded() {
        assert_eq!(
            urlencode(&[("filter[app]", "a b"), ("sort", "-uploadedDate")]),
            "filter%5Bapp%5D=a+b&sort=-uploadedDate"
        );
        assert_eq!(normalize_serial("00ab12"), "AB12");
    }

    #[test]
    fn api_errors_keep_titles_and_details_only() {
        let body = r#"{"errors":[{"status":"403","title":"Forbidden","detail":"No access."}]}"#;
        assert_eq!(error_text(body), "Forbidden: No access.");
        assert_eq!(error_text("not json"), "");
    }
}
