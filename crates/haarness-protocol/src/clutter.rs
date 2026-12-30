use std::ffi::OsStr;

/// Whether a file or folder of this name is one macOS leaves beside others:
/// the AppleDouble `._name` twin of a file on a volume (or in an archive)
/// without extended attributes, Finder's `.DS_Store`, and the `__MACOSX`
/// folder of an unpacked Finder zip. A twin has the extension of its file,
/// so what looks for `*.md` finds it and reads binary for a definition.
#[must_use]
pub fn macos_clutter(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b"._") || name == ".DS_Store" || name == "__MACOSX"
}

#[cfg(test)]
mod tests {
    use super::macos_clutter;

    #[test]
    fn only_what_macos_leaves_behind_is_clutter() {
        for name in ["._SKILL.md", "._", ".DS_Store", "__MACOSX"] {
            assert!(macos_clutter(name.as_ref()), "{name}");
        }
        for name in [
            "SKILL.md",
            ".hidden.md",
            "_draft.md",
            "__macosx.md",
            ".claude",
        ] {
            assert!(!macos_clutter(name.as_ref()), "{name}");
        }
    }
}
