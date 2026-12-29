//! Filename hints and explicit per-file platform metadata.
use crate::store::{BAD, Result};
use serde::{Deserialize, Serialize};

const OPERATING_SYSTEMS: &[&str] = &[
    "windows",
    "linux",
    "macos",
    "android",
    "ios",
    "freebsd",
    "openbsd",
    "netbsd",
    "dragonfly",
    "solaris",
    "illumos",
    "aix",
    "haiku",
];
const ARCHITECTURES: &[&str] = &[
    "x86_64",
    "aarch64",
    "x86",
    "arm",
    "riscv64",
    "riscv32",
    "loongarch64",
    "powerpc",
    "powerpc64",
    "s390x",
    "mips",
    "mips64",
    "wasm32",
    "wasm64",
    "sparc64",
];

/// Explicit input must use a canonical, lowercase OS name.
pub fn valid_os(value: &str) -> bool {
    OPERATING_SYSTEMS.contains(&value)
}

/// Explicit input must use a canonical, lowercase architecture name.
pub fn valid_arch(value: &str) -> bool {
    ARCHITECTURES.contains(&value)
}

fn os_hint(token: &str) -> Option<&str> {
    match token {
        "win" | "win32" | "win64" => Some("windows"),
        "darwin" | "osx" => Some("macos"),
        _ if valid_os(token) => Some(token),
        _ => None,
    }
}

fn arch_hint(token: &str) -> Option<&str> {
    match token {
        "amd64" | "x64" => Some("x86_64"),
        "i386" | "i486" | "i586" | "i686" => Some("x86"),
        "arm64" => Some("aarch64"),
        "armv6" | "armv7" | "armv7l" | "armhf" | "armel" => Some("arm"),
        "ppc" => Some("powerpc"),
        "ppc64" | "ppc64le" | "powerpc64le" => Some("powerpc64"),
        "riscv64gc" => Some("riscv64"),
        "mipsel" => Some("mips"),
        "mips64el" => Some("mips64"),
        _ if valid_arch(token) => Some(token),
        _ => None,
    }
}

fn unique<'a>(mut hints: impl Iterator<Item = &'a str>) -> Option<String> {
    let first = hints.next()?;
    hints.all(|hint| hint == first).then(|| first.to_owned())
}

/// Infer each dimension independently, ignoring directories and ambiguous hints.
pub fn infer(path: &str) -> (Option<String>, Option<String>) {
    // Keep both spellings of x86_64 together before splitting on punctuation.
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace("x86_64", "amd64")
        .replace("x86-64", "amd64");
    let tokens = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty());
    (
        unique(tokens.clone().filter_map(os_hint)),
        unique(tokens.filter_map(arch_hint)),
    )
}

/// An absent field requests inference. A present field holds a string or an explicit null.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(from = "Option<String>")]
pub struct PlatformField(Option<Option<String>>);

impl From<Option<String>> for PlatformField {
    fn from(value: Option<String>) -> Self {
        Self(Some(value))
    }
}

impl PlatformField {
    /// Use with serde's skip_serializing_if to preserve manifests with omitted fields.
    pub fn is_omitted(&self) -> bool {
        self.0.is_none()
    }

    fn resolve(&self, inferred: Option<String>, valid: fn(&str) -> bool) -> Result<Option<String>> {
        match &self.0 {
            None => Ok(inferred),
            Some(None) => Ok(None),
            Some(Some(value)) if valid(value) => Ok(Some(value.clone())),
            _ => Err(BAD),
        }
    }
}

/// Strict API input, with the same field semantics as a release batch item.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlatformInput {
    #[serde(skip_serializing_if = "PlatformField::is_omitted")]
    pub os: PlatformField,
    #[serde(skip_serializing_if = "PlatformField::is_omitted")]
    pub arch: PlatformField,
}

impl PlatformInput {
    /// Validate overrides and fill omitted fields from the filename.
    pub fn resolve(&self, path: &str) -> Result<(Option<String>, Option<String>)> {
        Self::resolve_fields(path, &self.os, &self.arch)
    }

    /// Resolve fields borrowed from an item without flattening its serde representation.
    pub fn resolve_fields(
        path: &str,
        os: &PlatformField,
        arch: &PlatformField,
    ) -> Result<(Option<String>, Option<String>)> {
        let (os_hint, arch_hint) = infer(path);
        Ok((
            os.resolve(os_hint, valid_os)?,
            arch.resolve(arch_hint, valid_arch)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(path: &str, os: Option<&str>, arch: Option<&str>) {
        let (actual_os, actual_arch) = infer(path);
        assert_eq!(
            (actual_os.as_deref(), actual_arch.as_deref()),
            (os, arch),
            "{path}"
        );
    }

    #[test]
    fn canonical_names_are_recognized_case_insensitively_in_filenames() {
        for os in OPERATING_SYSTEMS {
            check(
                &format!("tool.{}.tar.gz", os.to_ascii_uppercase()),
                Some(os),
                None,
            );
        }
        for arch in ARCHITECTURES {
            check(
                &format!("tool_{}.zip", arch.to_ascii_uppercase()),
                None,
                Some(arch),
            );
        }
    }

    #[test]
    fn matches_only_complete_tokens_in_the_last_path_component() {
        for path in [
            "",
            "linux/x86_64/",
            "windows/amd64/tool",
            r"macos\arm\tool",
            "darwinning-armchair-iosapp-x64bit-linux2",
            "x86_64extra",
            "中文linux.exe",
            "tool.dmg",
            "tool.apk",
        ] {
            check(path, None, None);
        }
        check(
            "linux/arm/tool-WINDOWS+x86-64.zip",
            Some("windows"),
            Some("x86_64"),
        );
        check(
            "下载/应用 (ANDROID) [armv7].apk",
            Some("android"),
            Some("arm"),
        );
        check(
            "dn7-distribution-v0.1.3-linux-x86_64",
            Some("linux"),
            Some("x86_64"),
        );
    }

    #[test]
    fn aliases_merge_and_conflicts_clear_only_the_ambiguous_dimension() {
        check(
            "win.win32.win64.windows-amd64-X64-x86_64",
            Some("windows"),
            Some("x86_64"),
        );
        check(
            "darwin.OSX.macOS-arm64.aarch64",
            Some("macos"),
            Some("aarch64"),
        );
        check("win32-i386-i686-x86", Some("windows"), Some("x86"));
        check("linux-win-linux-armv7-arm", None, Some("arm"));
        check("linux-x86_64-x86-x64", Some("linux"), None);
        check("freebsd-netbsd-arm64-arm", None, None);
    }

    #[test]
    fn omitted_null_and_override_are_independent_and_round_trip() {
        let path = "tool-linux-amd64";
        for (raw, os, arch) in [
            (json!({}), Some("linux"), Some("x86_64")),
            (json!({"os": null}), None, Some("x86_64")),
            (json!({"arch": null}), Some("linux"), None),
            (json!({"os": null, "arch": null}), None, None),
            (
                json!({"os": "ios", "arch": "aarch64"}),
                Some("ios"),
                Some("aarch64"),
            ),
            (json!({"os": "haiku", "arch": null}), Some("haiku"), None),
        ] {
            let input: PlatformInput = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(serde_json::to_value(&input).unwrap(), raw);
            let (actual_os, actual_arch) = input.resolve(path).unwrap();
            assert_eq!(
                (actual_os.as_deref(), actual_arch.as_deref()),
                (os, arch),
                "{raw}"
            );
        }
    }

    #[test]
    fn explicit_values_must_be_canonical_even_if_filename_is_valid() {
        for raw in [
            json!({"os": "win"}),
            json!({"os": "Linux"}),
            json!({"os": "linux "}),
            json!({"os": "arm"}),
            json!({"arch": ""}),
            json!({"arch": "amd64"}),
            json!({"arch": "x86-64"}),
            json!({"arch": "ARM64"}),
            json!({"arch": "linux"}),
        ] {
            let input: PlatformInput = serde_json::from_value(raw).unwrap();
            let error = input.resolve("tool-linux-amd64").unwrap_err();
            assert_eq!(error.0, BAD.0);
        }
    }

    #[test]
    fn rejects_unknown_duplicate_and_mistyped_fields() {
        for raw in [
            r#"{"cpu":"x86"}"#,
            r#"{"os":null,"os":"linux"}"#,
            r#"{"os":false}"#,
            r#"{"arch":64}"#,
            r#"{"arch":[]}"#,
        ] {
            assert!(serde_json::from_str::<PlatformInput>(raw).is_err(), "{raw}");
        }
    }
}
