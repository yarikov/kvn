use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;

use crate::{Archive, Cores, SingBox, is_stable};

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

impl Release {
    fn checksum(&self, version: &Version, archive: &Archive) -> Result<String> {
        let name = archive.filename(version);
        let mut matches = self.assets.iter().filter(|asset| asset.name == name);
        let asset = matches.next().with_context(|| format!("missing {name}"))?;
        ensure!(matches.next().is_none(), "duplicate {name}");
        let digest = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .with_context(|| format!("missing SHA-256 for {name}"))?;
        Ok(digest.to_owned())
    }
}

pub struct Update {
    pub current: Version,
    pub manifest: String,
    pub core: SingBox,
}

pub fn update_sing_box(manifest: &str, json: &str) -> Result<Option<Update>> {
    let release: Release = serde_json::from_str(json).context("read sing-box release")?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let tag = release
        .tag_name
        .strip_prefix('v')
        .context("expected a v-prefixed sing-box tag")?;
    let version = Version::parse(tag)?;
    let mut cores = Cores::parse(manifest)?;
    let core = &mut cores.sing_box;
    if !is_stable(&version) || version <= core.version {
        return Ok(None);
    }

    core.x86_64.sha256 = release.checksum(&version, &core.x86_64)?;
    core.aarch64.sha256 = release.checksum(&version, &core.aarch64)?;
    let current = std::mem::replace(&mut core.version, version);
    core.validate()?;
    Ok(Some(Update {
        current,
        manifest: toml::to_string(&cores)?,
        core: cores.sing_box,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn manifest(version: &str, amd64: &str, arm64: &str) -> String {
        format!(
            r#"[sing-box]
version = "{version}"

[sing-box.x86_64]
archive = "linux-amd64"
sha256 = "{amd64}"

[sing-box.aarch64]
archive = "linux-arm64"
sha256 = "{arm64}"

[other]
version = "1.2.9"
"#
        )
    }

    fn apply_release(candidate: Value) -> Result<Option<Update>> {
        let old = "0".repeat(64);
        update_sing_box(&manifest("1.2.9", &old, &old), &candidate.to_string())
    }

    fn release() -> Value {
        json!({
            "tag_name": "v1.2.10",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "sing-box-1.2.10-linux-arm64.tar.gz", "digest": format!("sha256:{}", "a".repeat(64))},
                {"name": "sing-box-1.2.10-linux-amd64v3.tar.gz"},
                {"name": "sing-box-1.2.10-linux-amd64.tar.gz", "digest": format!("sha256:{}", "b".repeat(64))}
            ]
        })
    }

    #[test]
    fn updates_both_exact_archives_and_preserves_other_cores() {
        let update = apply_release(release()).unwrap().unwrap();
        assert_eq!(update.current, Version::new(1, 2, 9));
        let expected = manifest("1.2.10", &"b".repeat(64), &"a".repeat(64));
        assert_eq!(update.manifest, expected);
        assert_eq!(
            update.core.shell_metadata(),
            SingBox::parse(&expected).unwrap().shell_metadata()
        );
    }

    #[test]
    fn skips_old_equal_and_unstable_releases() {
        for tag in ["v1.2.8", "v1.2.9", "v1.3.0-rc.1", "v2.0.0+build"] {
            let mut candidate = release();
            candidate["tag_name"] = json!(tag);
            assert!(apply_release(candidate).unwrap().is_none(), "{tag}");
        }
        for flag in ["draft", "prerelease"] {
            let mut candidate = release();
            candidate[flag] = json!(true);
            assert!(apply_release(candidate).unwrap().is_none(), "{flag}");
        }
    }

    #[test]
    fn rejects_missing_or_ambiguous_archives_and_invalid_digests() {
        let mut missing = release();
        missing["assets"].as_array_mut().unwrap().pop();
        let mut duplicate = release();
        duplicate["assets"][1] = duplicate["assets"][0].clone();
        for candidate in [missing, duplicate] {
            assert!(apply_release(candidate).is_err());
        }
        for digest in [Value::Null, json!("sha512:abcd"), json!("sha256:abcd")] {
            let mut candidate = release();
            candidate["assets"][0]["digest"] = digest;
            assert!(apply_release(candidate).is_err());
        }
    }
}
