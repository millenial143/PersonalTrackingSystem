//! Optional ASR and internal processor configuration. Removed adapters require migration.
use crate::{Models, now};
use reqwest::Url;
use serde_json::{Value, json};
use std::{env, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

struct Configuration {
    models: Option<Models>,
    warnings: Vec<Value>,
}

fn warning(stage: &str, code: &str) -> Value {
    json!({
        "timestamp": now(), "level": "warning", "event": "processing_stage_disabled",
        "stage": stage, "code": code,
        "message": match stage {
            "asr" => "Speech transcription is unavailable; synchronization and MP3 uploads continue. Recordings wait for Whisper configuration.",
            "llm" => "Voice task creation and diary Markdown publishing wait for LLM configuration; saved transcripts are retained. Synchronization continues.",
            _ => "Optional processing is disabled by invalid shared settings; synchronization and MP3 uploads continue.",
        },
    })
}

fn endpoint(
    url: String,
    key: String,
    allow_http: bool,
) -> std::result::Result<(String, String), &'static str> {
    if url.is_empty() {
        return Err("NOT_CONFIGURED");
    }
    let parsed = Url::parse(&url).map_err(|_| "INVALID_URL")?;
    let loopback = matches!(
        parsed.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    );
    if url.chars().any(|c| c.is_whitespace() || c.is_control())
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (parsed.scheme() != "https" && !(parsed.scheme() == "http" && (loopback || allow_http)))
    {
        return Err("INVALID_URL");
    }
    if key.is_empty()
        || key.len() > 4096
        || key.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("INVALID_KEY");
    }
    Ok((url, key))
}

fn read_ca(value: &str) -> std::result::Result<Option<Vec<u8>>, ()> {
    if value.is_empty() {
        return Ok(None);
    }
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(());
    }
    let mut bytes = vec![];
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| ())?;
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return Err(());
    }
    file.take(65537).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.is_empty() || bytes.len() > 65536 {
        return Err(());
    }
    let certs = reqwest::Certificate::from_pem_bundle(&bytes).map_err(|_| ())?;
    if certs.is_empty() {
        return Err(());
    }
    let mut builder = reqwest::Client::builder().no_proxy();
    for cert in certs {
        builder = builder.add_root_certificate(cert);
    }
    // Validate certificate contents now; never silently ignore a broken trust file.
    builder.build().map_err(|_| ())?;
    Ok(Some(bytes))
}

fn configuration(read: impl Fn(&str) -> Option<String>) -> crate::Result<Configuration> {
    let optional = |name: &str| {
        read(name).or_else(|| {
            name.strip_prefix("PTS_")
                .and_then(|suffix| read(&format!("LTT_{suffix}")))
        })
    };
    let get = |name: &str| optional(name).unwrap_or_default().trim().to_owned();
    // Never reinterpret an old remote business-API URL as an internal processor.
    let protocol = get("PTS_LLM_PROTOCOL");
    if (!protocol.is_empty() && protocol != "processor")
        || !get("PTS_LLM_URL").is_empty()
        || !get("PTS_LLM_KEY").is_empty()
        || !get("PTS_LLM_CA_FILE").is_empty()
    {
        return Err(crate::Error::new(
            crate::StatusCode::UNPROCESSABLE_ENTITY,
            "PROCESSING_MIGRATION_REQUIRED",
            "Direct LLM adapters were removed. Regenerate sync-server configuration with configure.py: use --llm-url for the gateway; sync must use PTS_PROCESSOR_URL/PTS_PROCESSOR_KEY. Move the gateway URL/key/CA to processor.env and remove old PTS/LTT_LLM_URL, KEY, CA_FILE and legacy protocol settings. Keep the existing Compose project and data volume.",
        ));
    }
    let mut warnings = Vec::new();
    let allow_http = match get("PTS_PROCESSING_ALLOW_HTTP").as_str() {
        "" | "false" => false,
        "true" => true,
        _ => {
            return Ok(Configuration {
                models: None,
                warnings: vec![warning("processing", "INVALID_HTTP_SETTING")],
            });
        }
    };
    let (asr_url, asr_key, asr_ca_pem) =
        match endpoint(get("PTS_ASR_URL"), get("PTS_ASR_KEY"), allow_http) {
            Ok((url, key)) => {
                let ca =
                    optional("PTS_ASR_CA_FILE").unwrap_or_else(|| get("PTS_PROCESSING_CA_FILE"));
                match read_ca(ca.trim()) {
                    Ok(ca) => (url, key, ca),
                    Err(()) => {
                        warnings.push(warning("asr", "INVALID_CA"));
                        (String::new(), String::new(), None)
                    }
                }
            }
            Err(code) => {
                warnings.push(warning("asr", code));
                (String::new(), String::new(), None)
            }
        };
    // Only the exact private Compose endpoint gets an HTTP exception. Gateway
    // credentials and trust belong to Python and never enter Rust's HTTP client.
    let url = get("PTS_PROCESSOR_URL");
    let (mut processor_url, mut processor_key) = match endpoint(
        url.clone(),
        get("PTS_PROCESSOR_KEY"),
        url == "http://processor:8000",
    ) {
        Ok(pair) => pair,
        Err(code) => {
            warnings.push(warning("llm", code));
            (String::new(), String::new())
        }
    };
    let timeout = get("PTS_LLM_TIMEOUT_SECONDS");
    let timeout = if timeout.is_empty() {
        Some(1800)
    } else {
        timeout.parse::<u64>().ok().filter(|v| *v > 30)
    };
    let gpu_mode = get("PTS_GPU_MODE");
    if timeout.is_none() || !matches!(gpu_mode.as_str(), "" | "dedicated" | "shared") {
        warnings.push(warning("llm", "INVALID_PROCESSOR_SETTINGS"));
        processor_url.clear();
        processor_key.clear();
    }
    let models = if asr_url.is_empty() && processor_url.is_empty() {
        None
    } else {
        Some(Models {
            processor_timeout_seconds: timeout.unwrap_or(1800),
            shared_gpu: gpu_mode == "shared",
            asr_url,
            asr_key,
            processor_url,
            processor_key,
            asr_ca_pem,
        })
    };
    if models.as_ref().is_some_and(|m| m.processor_enabled()) {
        warnings.push(json!({"timestamp":now(),"level":"warning","event":"processing_mode_disabled","stage":"llm","mode":"diary","code":"MODE_NOT_SUPPORTED","message":"Structured diary processing is not enabled; transcripts are retained without attempts."}));
    }
    Ok(Configuration { models, warnings })
}

pub fn from_environment() -> crate::Result<Option<Models>> {
    let config = configuration(|name| env::var(name).ok())?;
    for warning in config.warnings {
        eprintln!("{warning}");
    }
    Ok(config.models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    fn config(values: &[(&str, &str)]) -> Configuration {
        let map: HashMap<_, _> = values.iter().copied().collect();
        configuration(|name| map.get(name).map(|value| (*value).to_owned())).unwrap()
    }
    #[test]
    fn removed_adapters_require_explicit_migration_without_disclosing_secrets() {
        for (name, value) in [
            ("PTS_LLM_PROTOCOL", "legacy_v1"),
            ("PTS_LLM_PROTOCOL", "v2"),
            ("PTS_LLM_URL", "https://secret.example"),
            ("LTT_LLM_KEY", "secret-token"),
            ("PTS_LLM_CA_FILE", "/secret/ca.pem"),
        ] {
            let error = configuration(|n| (n == name).then(|| value.to_owned()))
                .err()
                .unwrap();
            assert_eq!(error.code, "PROCESSING_MIGRATION_REQUIRED");
            assert!(!error.message.contains(value));
        }
        // Explicit empty canonical values continue overriding old aliases.
        assert!(
            config(&[("LTT_LLM_URL", "https://old.example"), ("PTS_LLM_URL", "")])
                .models
                .is_none()
        );
    }
    #[test]
    fn processor_endpoint_is_independent_and_http_exception_is_scoped() {
        let base = [
            ("PTS_PROCESSOR_URL", "http://processor:8000"),
            ("PTS_PROCESSOR_KEY", "internal-key"),
            ("PTS_LLM_PROTOCOL", "processor"),
            ("PTS_PROCESSING_CA_FILE", "/missing/old-ca"),
        ];
        let models = config(&base).models.unwrap();
        assert_eq!(models.processor_url, "http://processor:8000");
        assert_eq!(models.processor_key, "internal-key");
        for url in [
            "http://processor:8001",
            "http://processor:8000/other",
            "http://remote.example:8000",
        ] {
            let mut values = base.to_vec();
            values[0].1 = url;
            values.push(("PTS_PROCESSING_ALLOW_HTTP", "true"));
            assert!(config(&values).models.is_none());
        }
        assert!(config(&base[..1]).models.is_none());
    }
    #[test]
    fn stages_are_independent_and_invalid_optional_settings_do_not_stop_sync() {
        assert!(config(&[]).models.is_none());
        let base = [
            ("PTS_ASR_URL", "https://asr.example"),
            ("PTS_ASR_KEY", "asr-key"),
            ("PTS_PROCESSOR_URL", "http://processor:8000"),
            ("PTS_PROCESSOR_KEY", "internal-key"),
        ];
        let models = config(&base).models.unwrap();
        assert!(models.asr_enabled());
        assert!(models.processor_enabled());
        let mut partial = base.to_vec();
        partial[0].1 = "http://invalid.example";
        let configured = config(&partial);
        let models = configured.models.unwrap();
        assert!(!models.asr_enabled());
        assert!(models.processor_enabled());
        assert_eq!(configured.warnings[0]["code"], "INVALID_URL");
        assert!(
            !configured.warnings[0]
                .to_string()
                .contains("invalid.example")
        );
        for (name, value) in [
            ("PTS_LLM_TIMEOUT_SECONDS", "30"),
            ("PTS_LLM_TIMEOUT_SECONDS", "0"),
            ("PTS_GPU_MODE", "invalid"),
        ] {
            let mut values = base.to_vec();
            values.push((name, value));
            let models = config(&values).models.unwrap();
            assert!(models.asr_enabled());
            assert!(!models.processor_enabled());
        }
        assert!(
            config(&[("PTS_PROCESSING_ALLOW_HTTP", "maybe")])
                .models
                .is_none()
        );
    }
    // Synthetic public roots only; their one-time private keys were discarded.
    const TEST_CA: &str = r#"-----BEGIN CERTIFICATE-----
MIIBmzCCAUKgAwIBAgIUJ07WTKqxLT9ZXGQ5eqwhVvPqGD0wCgYIKoZIzj0EAwIw
KzEpMCcGA1UEAwwgUFRTIHN5bnRoZXRpYyBwcm9jZXNzaW5nIHRlc3QgQ0EwIBcN
MjYxMjExMTUwNDU5WhgPMjEyNjExMTcxNTA0NTlaMCsxKTAnBgNVBAMMIFBUUyBz
eW50aGV0aWMgcHJvY2Vzc2luZyB0ZXN0IENBMFkwEwYHKoZIzj0CAQYIKoZIzj0D
AQcDQgAE0bQyJEHP9TOjS+ESO9B/zdCqF+ZGMG8yhOvoROmOmo8FB3CCt04uguY5
fg3U3SkaqLuAZJ1aFKG8YGs1OTPpB6NCMEAwHQYDVR0OBBYEFDC4Txco0YMi8rBf
vOkRZZKfWJQqMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgEGMAoGCCqG
SM49BAMCA0cAMEQCIESrEAgp88/+1RjhrwS23Q/UXPmCzyJgUfPxJZ24kW/4AiBp
cnAOiEpRir+zuuGrVLaWtxUHvaFZeexfBZCOZl5NXw==
-----END CERTIFICATE-----
"#;
    const TEST_CA_2: &str = r#"-----BEGIN CERTIFICATE-----
MIIBnzCCAUagAwIBAgIUVw8NJ74BtPmwkzCAptigQQ3CCLkwCgYIKoZIzj0EAwIw
LTErMCkGA1UEAwwiUFRTIHN5bnRoZXRpYyBwcm9jZXNzaW5nIHRlc3QgQ0EgMjAg
Fw0yNjEyMTExNTA1MjBaGA8yMTI2MTExNzE1MDUyMFowLTErMCkGA1UEAwwiUFRT
IHN5bnRoZXRpYyBwcm9jZXNzaW5nIHRlc3QgQ0EgMjBZMBMGByqGSM49AgEGCCqG
SM49AwEHA0IABM+n5MXgDb4wIzcQz1AxcVlogYtZanLqoawf1uSNcH0LtR8xM/ev
TYIpjmyXXPJjJltJXFUHfqbHRxDCHQKhDgyjQjBAMB0GA1UdDgQWBBSsQDxulC7i
QkN/H/RbvX3uy7np+jAPBgNVHRMBAf8EBTADAQH/MA4GA1UdDwEB/wQEAwIBBjAK
BggqhkjOPQQDAgNHADBEAiA1WnZEGFy2XAwx+rWK55BUx/KaEcnUsh8PRpztwHBj
WwIgBg55VpPX4fXcz22s9kGZOWdpNucmfdKgmM+dMT5uV6Q=
-----END CERTIFICATE-----
"#;

    #[test]
    fn asr_trust_and_aliases_preserve_explicit_empty_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ca.pem");
        for contents in [TEST_CA.to_owned(), format!("{TEST_CA}{TEST_CA_2}")] {
            std::fs::write(&path, &contents).unwrap();
            let mut values = vec![
                ("LTT_ASR_URL", "https://asr.example"),
                ("LTT_ASR_KEY", "old-key"),
                ("PTS_PROCESSING_CA_FILE", path.to_str().unwrap()),
            ];
            assert_eq!(
                config(&values).models.unwrap().asr_ca_pem.as_deref(),
                Some(contents.as_bytes())
            );
            values.push(("PTS_ASR_CA_FILE", ""));
            assert!(config(&values).models.unwrap().asr_ca_pem.is_none());
            values.push(("PTS_ASR_KEY", "new-key"));
            assert_eq!(config(&values).models.unwrap().asr_key, "new-key");
            values.push(("PTS_ASR_URL", ""));
            assert!(config(&values).models.is_none());
        }
        for contents in ["", "not a certificate"] {
            std::fs::write(&path, contents).unwrap();
            assert!(read_ca(path.to_str().unwrap()).is_err());
        }
        assert!(read_ca("relative.pem").is_err());
    }
}
