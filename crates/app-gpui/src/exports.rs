//! GPUI-only test switch. Shared/Slint argument parsing is unchanged.
use std::{ffi::OsString, path::PathBuf};
use ytm_app_runtime::profile::Options;

pub fn parse(
    args: impl IntoIterator<Item = OsString>,
) -> anyhow::Result<(
    Options,
    Option<ytm_app_runtime::export_directory::ExportDirectory>,
)> {
    let mut remaining = Vec::new();
    let mut directory = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--export-dir" {
            anyhow::ensure!(
                directory.is_none(),
                "--export-dir may be supplied only once"
            );
            directory =
                Some(PathBuf::from(args.next().ok_or_else(|| {
                    anyhow::anyhow!("--export-dir requires a directory")
                })?));
        } else {
            remaining.push(arg);
        }
    }
    anyhow::ensure!(
        directory.is_none() || remaining.iter().any(|arg| arg == "--profile"),
        "--export-dir requires --profile"
    );
    let options = Options::parse(remaining)?;
    let directory = directory
        .map(|path| {
            ytm_app_runtime::profile::validate_export_directory(
                &path,
                options.profile.as_deref().expect("profile required above"),
            )
        })
        .transpose()?;
    Ok((options, directory))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_switch_is_explicit_and_requires_profile() {
        assert!(parse(["--export-dir", "C:\\unused"].map(OsString::from)).is_err());
        assert!(parse(["--export-dir"].map(OsString::from)).is_err());
        let root = tempfile::tempdir().unwrap();
        let export = root.path().join("data/exports");
        std::fs::create_dir_all(&export).unwrap();
        let args = vec![OsString::from("--profile"), root.path().into()];
        assert!(parse(args.clone()).unwrap().1.is_none());
        let mut explicit = args.clone();
        explicit.extend([OsString::from("--export-dir"), export.clone().into()]);
        assert_eq!(
            parse(explicit).unwrap().1.map(|d| d.path().to_owned()),
            Some(export.canonicalize().unwrap())
        );
        let mut outside = args;
        outside.extend([OsString::from("--export-dir"), root.path().into()]);
        assert!(parse(outside).is_err());
        assert!(
            Options::parse([OsString::from("--export-dir"), export.into()])
                .unwrap()
                .sign_in()
                .is_err()
        );
    }
}
