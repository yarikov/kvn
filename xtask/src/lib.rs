use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};

mod update;

pub use update::{Update, update_sing_box};

pub const METADATA_PATH: &str = "contrib/sing-box-meta.sh";

fn is_stable(version: &Version) -> bool {
    version.pre.is_empty() && version.build.is_empty()
}

#[derive(Deserialize, Serialize)]
struct Cores {
    #[serde(rename = "sing-box")]
    sing_box: SingBox,
    #[serde(flatten)]
    other: toml::Table,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SingBox {
    pub version: Version,
    x86_64: Archive,
    aarch64: Archive,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    archive: String,
    sha256: String,
}

impl Archive {
    fn filename(&self, version: &Version) -> String {
        format!("sing-box-{version}-{}.tar.gz", self.archive)
    }

    fn validate(&self, arch: &str) -> Result<()> {
        ensure!(
            self.archive.strip_prefix("linux-").is_some_and(|suffix| {
                !suffix.is_empty()
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            }),
            "invalid sing-box archive for {arch}"
        );
        ensure!(
            self.sha256.len() == 64
                && self
                    .sha256
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid sing-box SHA-256 for {arch}"
        );
        Ok(())
    }
}

impl Cores {
    fn parse(manifest: &str) -> Result<Self> {
        let cores: Self = toml::from_str(manifest).context("parse cores.toml")?;
        cores.sing_box.validate()?;
        Ok(cores)
    }
}

impl SingBox {
    pub fn parse(manifest: &str) -> Result<Self> {
        Ok(Cores::parse(manifest)?.sing_box)
    }

    fn validate(&self) -> Result<()> {
        let version = &self.version;
        ensure!(
            is_stable(version),
            "cores.toml requires a stable sing-box version, found {version}"
        );
        self.x86_64.validate("x86_64")?;
        self.aarch64.validate("aarch64")
    }

    pub fn shell_metadata(&self) -> String {
        let version = &self.version;
        let mut metadata = format!("_sing_box_version={version}\n");
        for (arch, asset) in [("x86_64", &self.x86_64), ("aarch64", &self.aarch64)] {
            let filename = asset.filename(version);
            let sha256 = &asset.sha256;
            metadata.push_str(&format!(
                "_{arch}_archive={filename}\n_{arch}_sha256={sha256}\n"
            ));
        }
        metadata
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str, archive: &str, sha256: &str) -> String {
        format!(
            r#"[sing-box]
version = "{version}"
[sing-box.x86_64]
archive = "{archive}"
sha256 = "{}"
[sing-box.aarch64]
archive = "linux-arm64"
sha256 = "{sha256}""#,
            "a".repeat(64)
        )
    }

    #[test]
    fn renders_both_architectures_in_a_fixed_order() {
        let arm = "b".repeat(64);
        let core = SingBox::parse(&manifest("1.2.3", "linux-amd64", &arm)).unwrap();
        assert_eq!(
            core.shell_metadata(),
            format!(
                "_sing_box_version=1.2.3\n\
                 _x86_64_archive=sing-box-1.2.3-linux-amd64.tar.gz\n\
                 _x86_64_sha256={}\n\
                 _aarch64_archive=sing-box-1.2.3-linux-arm64.tar.gz\n\
                 _aarch64_sha256={arm}\n",
                "a".repeat(64)
            )
        );
    }

    #[test]
    fn rejects_prereleases_and_build_metadata() {
        for version in ["1.2.3-beta.1", "1.2.3+custom"] {
            assert!(SingBox::parse(&manifest(version, "linux-amd64", &"b".repeat(64))).is_err());
        }
    }

    #[test]
    fn rejects_shell_expressions_and_malformed_checksums() {
        for archive in ["linux-$(id)", "linux-../other", "linux-"] {
            assert!(SingBox::parse(&manifest("1.2.3", archive, &"b".repeat(64))).is_err());
        }
        for sha256 in ["b".repeat(63), "g".repeat(64)] {
            assert!(SingBox::parse(&manifest("1.2.3", "linux-amd64", &sha256)).is_err());
        }
    }
}
