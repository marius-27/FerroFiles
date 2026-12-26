//! Recognising archive formats by content, never by file name.

use super::ArchiveProblem;

/// Bytes needed from the start of a file: tar has its mark at 257.
pub(super) const HEAD: usize = 262;

const KNOWN: &[(&[u8], &str)] = &[
    (b"7z\xbc\xaf\x27\x1c", "7z"),
    (b"Rar!\x1a\x07", "RAR"),
    (b"\x1f\x8b", "gzip"),
    (b"BZh", "bzip2"),
    (b"\xfd7zXZ\0", "xz"),
    (b"\x28\xb5\x2f\xfd", "Zstandard"),
];

/// Checks that `head`, the first bytes of a file, starts a ZIP archive.
pub(super) fn check(head: &[u8]) -> Result<(), ArchiveProblem> {
    // A first entry, or the end record of an empty archive.
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return Ok(());
    }
    if head.starts_with(b"PK\x07\x08") {
        return Err(ArchiveProblem::Format("split ZIP"));
    }
    if head.get(257..HEAD) == Some(b"ustar") {
        return Err(ArchiveProblem::Format("tar"));
    }
    let known = KNOWN.iter().find(|(mark, _)| head.starts_with(mark));
    Err(known.map_or(ArchiveProblem::NotAnArchive, |(_, name)| {
        ArchiveProblem::Format(name)
    }))
}
