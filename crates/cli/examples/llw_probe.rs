//! Is this node hash in an LLW listing, and until which block?
//!
//! The listing is the only thing standing between a replay and a missing
//! node once the window has passed, so "is it listed" is the first question
//! to ask about any node a reduced replay could not serve.
//!
//! Usage: llw_probe <llw-set> <segment-name> <0xhash>...

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(a.len() >= 4, "usage: llw_probe <llw-set> <segment-name> <0xhash>...");
    let dir = std::path::Path::new(&a[1]).join(&a[2]).join("llw");
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(false);
    let db = rocksdb::DB::open_for_read_only(&opts, &dir, false)
        .map_err(|e| anyhow::anyhow!("opening {}: {e}", dir.display()))?;
    let mut total = 0u64;
    let mut ro = rocksdb::ReadOptions::default();
    ro.fill_cache(false);
    for _ in db.iterator_opt(rocksdb::IteratorMode::Start, ro) {
        total += 1;
    }
    println!("listing {} holds {total} entries", dir.display());
    for h in &a[3..] {
        let raw = hex::decode(h.trim_start_matches("0x"))?;
        match db.get(&raw)? {
            Some(v) if v.len() == 4 => {
                let e = u32::from_be_bytes([v[0], v[1], v[2], v[3]]);
                println!("  {h}  LISTED, keep until #{e}");
            }
            Some(v) => println!("  {h}  LISTED, malformed value of {} byte(s)", v.len()),
            None => println!("  {h}  NOT LISTED"),
        }
    }
    Ok(())
}
