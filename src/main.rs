//! SURVIVE // SHIFT ZERO: native wgpu factory survival with a captured web HUD.

// The browser build is the library alone; see `survive::web_app`.
#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    native::main()
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use anyhow::{bail, Context, Result};
    use std::path::{Path, PathBuf};
    use survive::app;

    const USAGE: &str = "usage: survive [--capture-test <out_dir> | --record-demo <out_dir>]";

    pub fn main() -> Result<()> {
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

        let args: Vec<String> = std::env::args().skip(1).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            [] => app::run(&resolve_assets_dir()?),
            ["--capture-test", out_dir] => app::capture_test(&resolve_assets_dir()?, Path::new(out_dir)),
            ["--record-demo", out_dir] => app::record_demo(&resolve_assets_dir()?, Path::new(out_dir)),
            ["--help" | "-h"] => {
                println!("{USAGE}");
                Ok(())
            }
            _ => bail!("{USAGE}"),
        }
    }

    /// Assets live beside the working directory, beside the executable, or in the source tree.
    fn resolve_assets_dir() -> Result<PathBuf> {
        let beside_exe = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("assets")));
        [
            Some(PathBuf::from("./assets")),
            beside_exe,
            Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")),
        ]
        .into_iter()
        .flatten()
        .find(|dir| dir.join("manifest.json").is_file())
        .context("could not find the assets directory (looked for assets/manifest.json)")
    }
}
