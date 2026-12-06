//! Bundling entry point. Wraps `nih_plug_xtask` and, on macOS, rewrites the bundle identifier and
//! version that `nih_plug_xtask` hard-codes in `Info.plist` (`com.nih-plug.<package>` and `1.0.0`;
//! `bundler.toml` has no fields for them).

fn main() -> nih_plug_xtask::Result<()> {
    let is_bundle = std::env::args()
        .nth(1)
        .is_some_and(|command| command == "bundle" || command == "bundle-universal");

    nih_plug_xtask::main()?;

    #[cfg(target_os = "macos")]
    if is_bundle {
        macos::patch_bundles()?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_bundle;

    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use nih_plug_xtask::Result;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Reverse-DNS prefix of the bundle identifiers (same base as the plugin's CLAP id).
    const BUNDLE_ID: &str = "io.github.andrealb92.open-guitar-sounds";

    /// Version of the workspace (`version.workspace = true` in this crate).
    const VERSION: &str = env!("CARGO_PKG_VERSION");

    /// Patches every `*.clap` and `*.vst3` bundle in `<target dir>/bundled`, then re-signs it.
    pub fn patch_bundles() -> Result<()> {
        // `nih_plug_xtask::main` has already changed into the workspace root.
        let target_dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("target"));
        for entry in std::fs::read_dir(target_dir.join("bundled"))? {
            let path = entry?.path();
            // CLAP and VST3 bundles get distinct identifiers (`.clap` / `.vst3` suffix), so macOS
            // never sees two different bundles with the same `CFBundleIdentifier`.
            let suffix = match path.extension().and_then(|ext| ext.to_str()) {
                Some("clap") => "clap",
                Some("vst3") => "vst3",
                _ => continue,
            };
            patch_bundle(&path, &format!("{BUNDLE_ID}.{suffix}"))?;
        }
        Ok(())
    }

    fn patch_bundle(bundle: &Path, identifier: &str) -> Result<()> {
        let plist_path = bundle.join("Contents").join("Info.plist");
        let plist = std::fs::read_to_string(&plist_path)?;
        let plist = set_plist_string(&plist, "CFBundleIdentifier", identifier)?;
        let plist = set_plist_string(&plist, "CFBundleShortVersionString", VERSION)?;
        let plist = set_plist_string(&plist, "CFBundleVersion", VERSION)?;
        std::fs::write(&plist_path, plist)?;

        // Editing `Info.plist` invalidates the ad-hoc signature applied by the bundler, so sign
        // again. `--force` replaces the old signature.
        let status = Command::new("codesign")
            .args(["--force", "--deep", "-s", "-"])
            .arg(bundle)
            .status()?;
        if !status.success() {
            return Err(
                std::io::Error::other(format!("codesign failed for {}", bundle.display())).into(),
            );
        }
        Ok(())
    }

    /// Replaces the `<string>` that follows `<key>{key}</key>` in a plist written by
    /// `nih_plug_xtask`, whose layout is fixed.
    fn set_plist_string(plist: &str, key: &str, value: &str) -> Result<String> {
        let marker = format!("<key>{key}</key>");
        let key_end = plist
            .find(&marker)
            .map(|index| index + marker.len())
            .ok_or_else(|| std::io::Error::other(format!("{key} not found in Info.plist")))?;
        let open = "<string>";
        let value_start = plist[key_end..]
            .find(open)
            .map(|index| key_end + index + open.len())
            .ok_or_else(|| std::io::Error::other(format!("{key} has no string value")))?;
        let value_end = plist[value_start..]
            .find("</string>")
            .map(|index| value_start + index)
            .ok_or_else(|| std::io::Error::other(format!("{key} value is not terminated")))?;
        Ok(format!(
            "{}{}{}",
            &plist[..value_start],
            value,
            &plist[value_end..]
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::set_plist_string;

        #[test]
        fn replaces_only_the_requested_key() {
            let plist = "<key>A</key>\n<string>old</string>\n<key>B</key>\n<string>keep</string>";
            let out = set_plist_string(plist, "A", "new").unwrap();
            assert_eq!(
                out,
                "<key>A</key>\n<string>new</string>\n<key>B</key>\n<string>keep</string>"
            );
        }

        #[test]
        fn missing_key_is_an_error() {
            assert!(set_plist_string("<key>A</key><string>x</string>", "B", "y").is_err());
        }
    }
}
