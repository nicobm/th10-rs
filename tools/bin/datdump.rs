//! List or extract entries from a TH10 `th10.dat` (THA1) archive.

use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!(
            "Usage:\n  datdump <th10.dat>                 List entries\n  datdump <th10.dat> cat <name>      Decompress one entry to stdout\n  datdump <th10.dat> extract <name> <out>"
        );
        return Ok(());
    }
    let data = std::fs::read(&args[0])?;
    let archive = th10::formats::archive::Archive::parse(data)?;
    match args.get(1).map(String::as_str) {
        None | Some("list") => {
            for e in archive.entries() {
                println!(
                    "{:>10}  {:#010x}  {}",
                    e.decompressed_size, e.data_offset, e.name
                );
            }
        }
        Some("cat") => {
            let name = args.get(2).ok_or_else(|| anyhow::anyhow!("missing entry name"))?;
            let bytes = archive.read(name)?;
            use std::io::Write;
            std::io::stdout().write_all(&bytes)?;
        }
        Some("extract") => {
            let name = args.get(2).ok_or_else(|| anyhow::anyhow!("missing entry name"))?;
            let out = args.get(3).ok_or_else(|| anyhow::anyhow!("missing output path"))?;
            let bytes = archive.read(name)?;
            if let Some(parent) = Path::new(out).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(out, bytes)?;
            println!("wrote {out}");
        }
        Some(other) => anyhow::bail!("unknown command {other}"),
    }
    Ok(())
}
