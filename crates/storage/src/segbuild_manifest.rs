//! Which segments a segbuild set contains, and what kind each one is.
//!
//! `MANIFEST` is the authoritative list, and its own header says why a
//! directory listing is not: retired and abandoned directories sit alongside
//! live ones, and some of their ranges overlap real segments. A reader that
//! opens one of those for a covered block misses every node.
//!
//! Every reader nonetheless scanned the directory, because nothing in the
//! tree read `MANIFEST` at all (#432). This is the one place that does.
//!
//! # Drift is reported, never resolved
//!
//! On this node the file listed 113 segments covering #1..#9,475,793 while
//! the directory held 117 covering #1..#9,491,161: the continuous builder
//! creates a segment and appends to `BOUNDARIES` and `BUILT` without
//! rewriting `MANIFEST`. So switching a reader from the directory to the file
//! would have *lost* four live segments.
//!
//! Neither source is therefore trusted over the other in silence. The
//! manifest is authoritative for what to open, and anything on disk that it
//! does not mention comes back in [`SegmentSet::undeclared`] for the caller
//! to log. A reader that takes the manifest's word and says nothing is how a
//! set drifts for days without anyone noticing.
//!
//! # Kind
//!
//! A segment is no longer necessarily the original read-and-write capture:
//!
//! * [`SegmentKind::ReadWrite`] -- every node the build read or wrote;
//! * [`SegmentKind::ReadOnly`] -- the written nodes dropped as derivable, so
//!   only a replayer that retains its own writes can use it
//!   (`docs/segment-derivability.md`);
//! * [`SegmentKind::ReadOnlyWithLlw`] -- reads, plus a list of written nodes
//!   with the block after which a replay may evict them.
//!
//! These are not interchangeable, and a replayer that keeps no written nodes
//! fails on a `ReadOnly` segment with a missing node -- which, without this
//! column, it can only report as damage. A set is mixed in practice: a
//! reduced set still carries its pre-Unitrie ranges unreduced, because their
//! headers hold Orchid roots and they cannot be replayed to be reduced. So
//! the kind is per segment, and an absent column means `ReadWrite`, which is
//! what every set written before this contains.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// What a segment carries, which decides which replayers can use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    /// Every node the build read or wrote. Usable by any replayer.
    ReadWrite,
    /// Reads only. Needs a replayer that retains the nodes it writes.
    ReadOnly,
    /// Reads, with a companion list of written nodes and their expiry.
    ReadOnlyWithLlw,
}

impl SegmentKind {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "RW" => Some(Self::ReadWrite),
            "R" => Some(Self::ReadOnly),
            k if k == "R+LLW" || k == "LLW" || k.starts_with("R+LLW:") => {
                Some(Self::ReadOnlyWithLlw)
            }
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadWrite => "RW",
            Self::ReadOnly => "R",
            Self::ReadOnlyWithLlw => "R+LLW",
        }
    }

    /// Whether a replayer that discards its writes can use this segment.
    ///
    /// `replay_ram` and `reexec_all` both have `fn put(..) {}`: written nodes
    /// live only in the materialized tree, and when that sheds one the read
    /// falls through to the store. A `ReadWrite` segment covers for it. A
    /// reduced one does not, and the failure is a missing node partway
    /// through a long range -- measured on `097-9230009-9420000`.
    pub fn serves_discarded_writes(&self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// The `N` a `R+LLW:<n>` segment was listed with, if it says.
///
/// Per segment, not per set, so each range can be re-optimised without
/// rebuilding the others -- the best value differs by range, and the measured
/// spread is wide: a listing at N=500 ran from 0% to 67.7% of wall time
/// blocked on the fallback depending on how busy the range was.
fn parse_llw_n(field: &str) -> Option<u32> {
    field.trim().to_ascii_uppercase().strip_prefix("R+LLW:")?.parse().ok()
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub index: u32,
    pub start: u64,
    pub end: u64,
    /// Bytes the range wrote, as recorded. Zero when scanned rather than read.
    pub bytes: u64,
    pub sealed: bool,
    pub kind: SegmentKind,
    /// Blocks of its own writes a replay must hold for this segment's LLW
    /// listing to be complete. `None` when the kind carries no `:n`.
    pub llw_n: Option<u32>,
    pub dir: PathBuf,
}

impl Segment {
    pub fn name(&self) -> String {
        format!("{:03}-{}-{}", self.index, self.start, self.end)
    }
}

/// Where the list came from, which the caller should say out loud.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Manifest,
    /// No `MANIFEST`: the directory was scanned, retired directories and all.
    Scan,
}

#[derive(Debug)]
pub struct SegmentSet {
    pub segments: Vec<Segment>,
    pub source: Source,
    /// Segment directories on disk that `MANIFEST` does not list.
    ///
    /// Not an error: a retired directory belongs here, and so does a segment
    /// the builder has not recorded yet. The caller cannot tell those apart
    /// either, which is exactly why this is reported rather than guessed at.
    pub undeclared: Vec<String>,
}

impl SegmentSet {
    /// A one-line summary for a log, including the drift if there is any.
    pub fn summary(&self) -> String {
        let covered = match (self.segments.first(), self.segments.last()) {
            (Some(f), Some(l)) => format!("#{}..#{}", f.start, l.end),
            _ => "empty".to_string(),
        };
        let mut s = format!(
            "{} segment(s) {covered}, from {}",
            self.segments.len(),
            match self.source {
                Source::Manifest => "MANIFEST",
                Source::Scan => "a directory scan (no MANIFEST)",
            }
        );
        if !self.undeclared.is_empty() {
            s.push_str(&format!(
                "; {} directory(ies) on disk are not in MANIFEST and were NOT opened: {}",
                self.undeclared.len(),
                self.undeclared.join(" ")
            ));
        }
        s
    }
}

/// `NNN-start-end` -> its parts.
fn parse_dir_name(name: &str) -> Option<(u32, u64, u64)> {
    let p: Vec<&str> = name.split('-').collect();
    if p.len() != 3 {
        return None;
    }
    Some((p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?))
}

fn scan_dirs(set_dir: &Path) -> Result<Vec<(u32, u64, u64, String)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(set_dir)
        .with_context(|| format!("reading the segment set at {}", set_dir.display()))?
    {
        let Ok(e) = e else { continue };
        if !e.path().is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if let Some((i, s, t)) = parse_dir_name(&name) {
            out.push((i, s, t, name));
        }
    }
    out.sort_by_key(|(_, s, _, _)| *s);
    Ok(out)
}

/// Parse one `MANIFEST` body line: `index start end bytes sealed [kind]`.
#[allow(clippy::type_complexity)]
fn parse_manifest_line(
    line: &str,
) -> Option<(u32, u64, u64, u64, bool, SegmentKind, Option<u32>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 5 {
        return None;
    }
    Some((
        f[0].parse().ok()?,
        f[1].parse().ok()?,
        f[2].parse().ok()?,
        f[3].parse().ok()?,
        f[4].eq_ignore_ascii_case("yes") || f[4].eq_ignore_ascii_case("true"),
        // Absent means the set predates the column, and every such set is
        // a read-and-write capture.
        f.get(5).and_then(|k| SegmentKind::parse(k)).unwrap_or(SegmentKind::ReadWrite),
        f.get(5).and_then(|k| parse_llw_n(k)),
    ))
}

/// The segments of a set: `MANIFEST` when it exists, a directory scan when it
/// does not, and the difference reported either way.
pub fn read(set_dir: &Path) -> Result<SegmentSet> {
    let on_disk = scan_dirs(set_dir)?;
    let manifest = set_dir.join("MANIFEST");

    let text = match std::fs::read_to_string(&manifest) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let segments = on_disk
                .into_iter()
                .map(|(index, start, end, name)| Segment {
                    index,
                    start,
                    end,
                    bytes: 0,
                    sealed: true,
                    kind: SegmentKind::ReadWrite,
                    llw_n: None,
                    dir: set_dir.join(name),
                })
                .collect();
            return Ok(SegmentSet { segments, source: Source::Scan, undeclared: Vec::new() });
        }
        Err(e) => {
            return Err(e)
                .with_context(|| format!("reading {}", manifest.display()));
        }
    };

    let mut segments = Vec::new();
    for line in text.lines() {
        let Some((index, start, end, bytes, sealed, kind, llw_n)) = parse_manifest_line(line)
        else {
            continue;
        };
        segments.push(Segment {
            index,
            start,
            end,
            bytes,
            sealed,
            kind,
            llw_n,
            dir: set_dir.join(format!("{index:03}-{start}-{end}")),
        });
    }
    segments.sort_by_key(|s| s.start);

    let declared: std::collections::HashSet<(u32, u64, u64)> =
        segments.iter().map(|s| (s.index, s.start, s.end)).collect();
    let undeclared: Vec<String> = on_disk
        .iter()
        .filter(|(i, s, t, _)| !declared.contains(&(*i, *s, *t)))
        .map(|(_, _, _, n)| n.clone())
        .collect();

    Ok(SegmentSet { segments, source: Source::Manifest, undeclared })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn set_with(dirs: &[&str], manifest: Option<&str>) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for n in dirs {
            std::fs::create_dir_all(d.path().join(n)).unwrap();
        }
        if let Some(m) = manifest {
            let mut f = std::fs::File::create(d.path().join("MANIFEST")).unwrap();
            f.write_all(m.as_bytes()).unwrap();
        }
        d
    }

    #[test]
    fn no_manifest_falls_back_to_scanning() {
        let d = set_with(&["001-10-20", "002-21-30"], None);
        let s = read(d.path()).unwrap();
        assert_eq!(s.source, Source::Scan);
        assert_eq!(s.segments.len(), 2);
        assert!(s.undeclared.is_empty(), "nothing to be undeclared against");
        assert_eq!(s.segments[0].kind, SegmentKind::ReadWrite);
    }

    /// **A segment on disk that MANIFEST omits must be reported.**
    ///
    /// This is the live bug (#432): the builder sealed four segments and
    /// never rewrote the file, so a reader that simply believed it would have
    /// skipped 15,368 blocks without a word. The manifest still decides what
    /// is opened -- a retired directory looks identical from here -- but the
    /// difference has to reach the operator.
    #[test]
    fn a_segment_missing_from_the_manifest_is_reported() {
        let d = set_with(
            &["001-10-20", "002-21-30", "003-31-40"],
            Some("# index start end bytes sealed\n001 10 20 100 yes\n002 21 30 200 yes\n"),
        );
        let s = read(d.path()).unwrap();
        assert_eq!(s.source, Source::Manifest);
        assert_eq!(s.segments.len(), 2, "the manifest decides what is opened");
        assert_eq!(s.undeclared, vec!["003-31-40".to_string()]);
        assert!(
            s.summary().contains("003-31-40"),
            "the drift must be in the line an operator reads: {}",
            s.summary()
        );
    }

    #[test]
    fn the_kind_column_is_optional_and_defaults_to_read_write() {
        let d = set_with(
            &["001-10-20", "002-21-30", "003-31-40"],
            Some("001 10 20 100 yes\n002 21 30 200 yes R\n003 31 40 300 yes R+LLW\n"),
        );
        let s = read(d.path()).unwrap();
        assert_eq!(s.segments[0].kind, SegmentKind::ReadWrite, "absent means RW");
        assert_eq!(s.segments[1].kind, SegmentKind::ReadOnly);
        assert_eq!(s.segments[2].kind, SegmentKind::ReadOnlyWithLlw);
    }

    /// Only a read-and-write segment serves a replayer that discards writes.
    #[test]
    fn a_reduced_segment_cannot_serve_a_replayer_that_discards_writes() {
        assert!(SegmentKind::ReadWrite.serves_discarded_writes());
        assert!(
            !SegmentKind::ReadOnly.serves_discarded_writes(),
            "replay_ram and reexec_all both have `fn put(..) {{}}`, so a reads-only \
             segment fails partway through a long range with a missing node"
        );
        assert!(!SegmentKind::ReadOnlyWithLlw.serves_discarded_writes());
    }

    /// `R+LLW:500` must survive the round trip, because a consumer running a
    /// different N than the listing was built with silently misses nodes.
    #[test]
    fn the_llw_window_size_is_carried_per_segment() {
        let d = set_with(
            &["001-10-20", "002-21-30", "003-31-40"],
            Some("001 10 20 100 yes R+LLW:500\n002 21 30 200 yes R+LLW:200\n003 31 40 300 yes R\n"),
        );
        let s = read(d.path()).unwrap();
        assert_eq!(s.segments[0].kind, SegmentKind::ReadOnlyWithLlw);
        assert_eq!(s.segments[0].llw_n, Some(500));
        assert_eq!(s.segments[1].llw_n, Some(200), "each segment carries its own");
        assert_eq!(s.segments[2].llw_n, None, "a plain R segment has no listing");
    }

    #[test]
    fn comments_and_malformed_lines_are_skipped() {
        let d = set_with(
            &["001-10-20"],
            Some("# a comment\n\n   \nnot a segment line\n001 10 20 100 yes\n"),
        );
        let s = read(d.path()).unwrap();
        assert_eq!(s.segments.len(), 1);
    }

    #[test]
    fn segments_come_back_in_block_order() {
        let d = set_with(
            &["002-21-30", "001-10-20"],
            Some("002 21 30 200 yes\n001 10 20 100 yes\n"),
        );
        let s = read(d.path()).unwrap();
        assert_eq!(s.segments[0].start, 10);
        assert_eq!(s.segments[1].start, 21);
    }
}
