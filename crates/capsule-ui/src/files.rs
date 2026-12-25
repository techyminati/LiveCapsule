// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What a file is called on the island, and whether a click may open it.

use std::path::{Path, PathBuf};

/// Opens in an app that only shows it. Anything else, programs and scripts
/// above all, is shown in its folder instead: one stray click on the island must
/// not run something that was just downloaded.
const DOCUMENTS: &[&str] = &[
    "aac", "avi", "bmp", "csv", "docx", "epub", "flac", "gif", "heic", "jpeg", "jpg", "m4a", "m4v",
    "md", "mkv", "mov", "mp3", "mp4", "odp", "ods", "odt", "ogg", "opus", "pdf", "png", "pptx",
    "rtf", "tif", "tiff", "txt", "wav", "webm", "webp", "xlsx",
];

pub fn is_document(path: &Path) -> bool {
    extension(path).is_some_and(|e| DOCUMENTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn extension(path: &Path) -> Option<&str> {
    path.extension()?.to_str()
}

/// How a stack on the shelf looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub name: String,
    /// Such as "PDF". Empty when the name does not tell.
    pub kind: String,
    pub count: usize,
    pub folder: bool,
}

impl Tile {
    pub fn new(files: &[PathBuf]) -> Self {
        let first = files.first().map(PathBuf::as_path).unwrap_or(Path::new(""));
        let folder = first.is_dir();
        let kind = extension(first)
            .filter(|e| !folder && e.len() <= 4 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map_or_else(String::new, str::to_ascii_uppercase);
        // The page already says what kind it is, and a name has little room.
        let whole = kind.is_empty();
        let name = match files.len() {
            1 if whole => first.file_name(),
            1 => first.file_stem(),
            _ => None,
        };
        let name = name.map_or_else(
            || format!("{} files", files.len()),
            |n| n.to_string_lossy().into_owned(),
        );
        Self {
            name,
            kind,
            count: files.len(),
            folder,
        }
    }
}

/// A size as browsers write it.
pub fn size(bytes: u64) -> String {
    let (kb, mb, gb) = (1e3, 1e6, 1e9);
    match bytes as f64 {
        b if b < 999.5 * kb => format!("{:.0} KB", (b / kb).ceil()),
        b if b < 9.95 * mb => format!("{:.1} MB", b / mb),
        b if b < 999.5 * mb => format!("{:.0} MB", b / mb),
        b => format!("{:.1} GB", b / gb),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_open_with_a_click() {
        for name in ["a.pdf", "b.JPG", "talk.final.pptx"] {
            assert!(is_document(Path::new(name)), "{name}");
        }
        for name in [
            "setup.exe",
            "a.pdf.exe",
            "x.msi",
            "x.dmg",
            "x.sh",
            "x.html",
            "x.svg",
            "x.docm",
            "x.lnk",
            "x.desktop",
            "x.zip",
            "pdf",
            ".pdf",
            "",
        ] {
            assert!(!is_document(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn tiles_and_sizes() {
        let tile = |names: &[&str]| {
            let files: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
            Tile::new(&files)
        };
        assert_eq!(tile(&["/a/Report.pdf"]).name, "Report");
        assert_eq!(tile(&["/a/Report.pdf"]).kind, "PDF");
        assert_eq!(tile(&["/a/Makefile"]).kind, "");
        assert_eq!(tile(&["/a/x.photoslibrary"]).name, "x.photoslibrary");
        assert_eq!(tile(&["/a/x.photoslibrary"]).kind, "");
        assert_eq!(tile(&["/a/1.png", "/a/2.png"]).name, "2 files");
        assert_eq!(size(0), "0 KB");
        assert_eq!(size(1), "1 KB");
        assert_eq!(size(4_240_000), "4.2 MB");
        assert_eq!(size(45_400_000), "45 MB");
        assert_eq!(size(999_800_000), "1.0 GB");
        assert_eq!(size(1_250_000_000), "1.2 GB");
    }
}
