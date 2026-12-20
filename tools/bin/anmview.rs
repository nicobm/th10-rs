//! Inspect a TH10 `.anm` file: entries, sprites, scripts and disassembly.

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!("Usage: anmview <file.anm> [--disasm]");
        return Ok(());
    }
    let raw = std::fs::read(&args[0])?;
    let disasm = args.iter().any(|a| a == "--disasm");
    let anm = th10::formats::anm::AnmFile::parse(raw)?;
    for (i, chunk) in anm.chunks.iter().enumerate() {
        println!(
            "entry {i}: {}x{} format={} name={:?} sprites={} scripts={} embedded={}",
            chunk.width,
            chunk.height,
            chunk.format,
            chunk.name,
            chunk.sprites.len(),
            chunk.scripts.len(),
            chunk.has_texture
        );
        for (si, s) in chunk.sprites.iter().enumerate() {
            println!(
                "  sprite {si}: id={} x={:.2} y={:.2} w={:.2} h={:.2}",
                s.id, s.x, s.y, s.w, s.h
            );
        }
        for (ci, script) in chunk.scripts.iter().enumerate() {
            println!("  script {ci}: id={} bytes={}", script.id, script.data.len());
            if disasm {
                for line in th10::formats::anm::disasm(&script.data) {
                    println!("    {line}");
                }
            }
        }
    }
    Ok(())
}
