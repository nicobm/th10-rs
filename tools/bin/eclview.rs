//! Inspect a TH10 SCPT `.ecl` script: header, subroutine table and
//! instructions.

use th10::formats::ecl::{EclFile, Instruction};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!("Usage: eclview <file.ecl> [subroutine]");
        return Ok(());
    }
    let raw = std::fs::read(&args[0])?;
    let file = EclFile::parse(raw)?;
    println!(
        "SCPT version=1 subroutines={} includeLength={} package anim={} ecl={}",
        file.subroutine_count,
        file.include_length,
        file.package.animations.len(),
        file.package.ecl_files.len()
    );
    for (i, (name, instr)) in file.entries.iter().enumerate() {
        let name = th10::formats::sjis::decode(name);
        println!("  sub {i}: {name} @ {instr:#x}");
        if args.get(1).is_none_or(|filter| filter == &name) {
            let mut off = *instr;
            for _ in 0..100000 {
                let Some(ins) = Instruction::read(&file.raw, off) else {
                    break;
                };
                let args: Vec<String> = (0..usize::from(ins.operand_count).min(4))
                    .map(|k| {
                        let raw = Instruction::operand_dword(&file.raw, off, k).unwrap_or(0);
                        if ins.is_indirect(k) {
                            format!("${}", raw as i32)
                        } else {
                            format!("{raw:#x}")
                        }
                    })
                    .collect();
                println!(
                    "    @{off:<6x} t={:<4} op={:<4} sz={:<4} [{}]",
                    ins.time,
                    ins.opcode,
                    ins.size,
                    args.join(", ")
                );
                if ins.opcode == 1 || ins.size < 0x10 {
                    break;
                }
                off = ins.next_offset();
                if off >= file.raw.len() {
                    break;
                }
            }
        }
    }
    Ok(())
}
