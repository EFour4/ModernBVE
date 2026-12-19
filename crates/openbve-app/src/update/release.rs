//! Only use assets published for the fixed ModernBVE repository. The
//! releases/latest endpoint skips prereleases, including the public betas.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/EFour4/ModernBVE/releases?per_page=100";
const DOWNLOAD: &str = "https://github.com/EFour4/ModernBVE/releases/download";
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Version([u32; 4], Channel);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Channel {
    Beta(u32, u32),
    Stable,
}

pub fn current_tag() -> String {
    let pkg = env!("CARGO_PKG_VERSION").replace("-rs.", ".");
    match pkg.split_once(".beta.") {
        Some((core, beta)) => format!("v{core}rs-beta.{beta}"),
        None => format!("v{pkg}rs"),
    }
}

fn number(s: &str) -> Option<u32> {
    let n = s.parse::<u32>().ok()?;
    (n.to_string() == s).then_some(n)
}

fn version(tag: &str) -> Option<Version> {
    let (core, suffix) = tag.strip_prefix('v')?.split_once("rs")?;
    let mut parts = core.split('.');
    let core = [
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
    ];
    if parts.next().is_some() {
        return None;
    }
    let channel = if suffix.is_empty() {
        Channel::Stable
    } else {
        let text = suffix.strip_prefix("-beta.")?;
        match text.split_once(".hotfix.") {
            Some((b, h)) => Channel::Beta(number(b)?, number(h)?),
            None => Channel::Beta(number(text)?, 0),
        }
    };
    Some(Version(core, channel))
}

#[derive(Debug)]
pub struct Release {
    pub tag: String,
    pub folder: String,
    archive: Asset,
    checksum: Asset,
}

#[derive(Debug)]
struct Asset {
    name: String,
    size: u64,
    digest: String,
}

impl Asset {
    fn find(row: &Value, name: String, limit: u64) -> Result<Self> {
        let asset = row["assets"]
            .as_array()
            .context("Missing assets")?
            .iter()
            .find(|v| v["name"] == name && v["state"] == "uploaded")
            .context("Missing release file")?;
        let size = asset["size"].as_u64().context("Missing file size")?;
        ensure!((1..=limit).contains(&size), "Unexpected download size");
        let digest = asset["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("Missing SHA-256 digest")?;
        Ok(Self {
            name,
            size,
            digest: digest.to_ascii_lowercase(),
        })
    }

    fn verify(&self, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() as u64 == self.size
                && Sha256::digest(data)
                    .iter()
                    .zip(self.digest.as_bytes().as_chunks::<2>().0)
                    .all(|(byte, pair)| std::str::from_utf8(pair)
                        .ok()
                        .and_then(|s| u8::from_str_radix(s, 16).ok())
                        == Some(*byte)),
            "Release file verification failed"
        );
        Ok(())
    }

    fn fetch(&self, tag: &str) -> Result<Vec<u8>> {
        let data = get(&format!("{DOWNLOAD}/{tag}/{}", self.name), self.size)?;
        self.verify(&data)?;
        Ok(data)
    }
}

fn select(rows: &[Value], installed: &str) -> Result<Option<Release>> {
    let current = version(installed).context("Unsupported installed version")?;
    let (v, tag, row) = rows
        .iter()
        .filter(|row| row["draft"] == false)
        .filter_map(|row| {
            let tag = row["tag_name"].as_str()?;
            Some((version(tag)?, tag, row))
        })
        .max_by_key(|entry| entry.0)
        .context("No recognized ModernBVE release")?;
    if v <= current {
        return Ok(None);
    }
    let folder = format!(
        "ModernBVE-{}-win64",
        tag.replace("-beta.", "-beta")
            .replace(".hotfix.", "-hotfix")
    );
    let archive = Asset::find(row, format!("{folder}.zip"), MAX_ARCHIVE)?;
    let checksum = Asset::find(row, format!("{folder}.zip.sha256"), 1024)?;
    Ok(Some(Release {
        tag: tag.to_owned(),
        folder,
        archive,
        checksum,
    }))
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>> {
    // Use the operating system's TLS provider and trust store.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let client: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(4)
        .timeout_global(Some(Duration::from_secs(if limit > 8 * 1024 * 1024 {
            120
        } else {
            20
        })))
        .user_agent(concat!("ModernBVE/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = client.get(url).call()?;
    ensure!(response.status().as_u16() == 200, "Unexpected response");
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

pub fn check(installed: &str) -> Result<Option<Release>> {
    let data = get(API, 8 * 1024 * 1024)?;
    let rows: Vec<Value> = serde_json::from_slice(&data)?;
    select(&rows, installed)
}

impl Release {
    fn check_sidecar(&self, text: &str) -> Result<()> {
        let mut words = text.split_whitespace();
        ensure!(
            words.next() == Some(&self.archive.digest)
                && words.next() == Some(&self.archive.name)
                && words.next().is_none(),
            "Invalid release checksum"
        );
        Ok(())
    }

    pub fn download(&self) -> Result<Vec<u8>> {
        let checksum = self.checksum.fetch(&self.tag)?;
        self.check_sidecar(std::str::from_utf8(&checksum)?)?;
        self.archive.fetch(&self.tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(n: &str) -> Value {
        let folder = format!("ModernBVE-v1.14.1.4rs-beta{n}-win64");
        let files = ["zip", "zip.sha256"].map(|ext| {
            json!({
                "name":format!("{folder}.{ext}"),"size":3,"state":"uploaded",
                "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            })
        });
        json!({"tag_name":format!("v1.14.1.4rs-beta.{}",n.replace("-hotfix",".hotfix.")),"draft":false,"prerelease":true,"assets":files})
    }

    #[test]
    fn numeric_release_order_and_no_downgrades() -> Result<()> {
        let mut draft = row("11");
        draft["draft"] = json!(true);
        let rows = [row("4-hotfix10"), row("10"), draft, row("9"), row("4")];
        let old = "v1.14.1.4rs-beta.4";
        assert_eq!(
            select(&rows, old)?.context("release")?.tag,
            "v1.14.1.4rs-beta.10"
        );
        let hf = select(&rows[..1], "v1.14.1.4rs-beta.4.hotfix.2")?.context("hotfix")?;
        assert!(hf.folder.ends_with("beta4-hotfix10-win64"));
        assert!(select(&rows, &hf.tag)?.is_some());
        for tag in ["v1.14.1.4rs-beta.10", "v1.14.1.4rs", "v1.14.1.5rs-beta.1"] {
            assert!(select(&rows, tag)?.is_none());
        }
        assert!(version(&current_tag()).is_some());
        assert!(version("v1.14.1.4rs-beta.5/../other").is_none());
        assert!(version("v1.14.1.4rs-beta.5.hotfix.0/abc").is_none());
        Ok(())
    }

    #[test]
    fn both_checksums_and_the_package_name_are_required() -> Result<()> {
        let old = "v1.14.1.4rs-beta.4";
        let item = select(&[row("4-hotfix1")], old)?.context("release")?;
        item.archive.verify(b"abc")?;
        assert!(item.archive.verify(b"abd").is_err());
        item.check_sidecar(&format!(
            "{}  {}\r\n",
            item.archive.digest, item.archive.name
        ))?;
        assert!(
            item.check_sidecar(&format!("{}  other.zip", item.archive.digest))
                .is_err()
        );
        let mut bad = row("5");
        bad["assets"][0]["digest"] = Value::Null;
        assert!(select(&[bad], old).is_err());
        let mut missing = row("5");
        missing["assets"][1]["state"] = json!("open");
        assert!(select(&[missing], old).is_err());
        Ok(())
    }
}
