use std::{env, fs, path::Path};

use anyhow::{Context, Result, ensure};
use kvn_cores::{METADATA_PATH, SingBox};

fn main() -> Result<()> {
    ensure!(
        env::args().skip(1).eq(["sync-cores"]),
        "usage: cargo xtask sync-cores"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let manifest = fs::read_to_string(root.join("cores.toml")).context("read cores.toml")?;
    let metadata = SingBox::parse(&manifest)?.shell_metadata();
    fs::write(root.join(METADATA_PATH), metadata).context("write sing-box metadata")
}
