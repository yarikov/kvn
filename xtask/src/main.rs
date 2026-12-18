use std::{env, fs, io, path::Path};

use anyhow::{Context, Result, bail};
use kvn_cores::{METADATA_PATH, SingBox, update_sing_box};

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let path = root.join("cores.toml");
    let manifest = fs::read_to_string(&path).context("read cores.toml")?;
    let mut args = env::args().skip(1);
    let core = match (args.next().as_deref(), args.next()) {
        (Some("sync-cores"), None) => SingBox::parse(&manifest)?,
        (Some("update-sing-box"), None) => {
            let release = io::read_to_string(io::stdin())?;
            let Some(update) = update_sing_box(&manifest, &release)? else {
                return Ok(());
            };
            fs::write(path, update.manifest).context("write cores.toml")?;
            println!("current={}", update.current);
            println!("latest={}", update.core.version);
            update.core
        }
        _ => bail!("usage: cargo xtask sync-cores | update-sing-box < release.json"),
    };
    fs::write(root.join(METADATA_PATH), core.shell_metadata()).context("write sing-box metadata")
}
