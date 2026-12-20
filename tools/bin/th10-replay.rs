//! Inspect a TH10 replay (`.rpy`, wire version 5).

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        println!("Usage: th10-replay <file.rpy>");
        return Ok(());
    }
    let raw = std::fs::read(&args[0])?;
    let replay = th10::formats::replay::Replay::parse(&raw)?;
    println!(
        "name={:?} version={} gameVersion={:#x} compressed={} decompressed={}",
        replay.data.name_string(),
        replay.header.version,
        replay.header.game_version,
        replay.header.compressed_payload_size,
        replay.header.decompressed_payload_size
    );
    println!(
        "score={} character={} shot={} difficulty={} stageCount={} completion={}",
        replay.data.score,
        replay.data.character,
        replay.data.shot_type,
        replay.data.difficulty,
        replay.data.stage_count,
        replay.data.completion_state
    );
    for stage in &replay.stages {
        println!(
            "stage {}: seed={:#06x} records={} fps={} payload={} score={} power={}",
            stage.header.stage_index,
            stage.header.seed,
            stage.records.len(),
            stage.fps.len(),
            stage.header.payload_size,
            stage.header.score,
            stage.header.power
        );
    }
    for (i, block) in replay.user_blocks.iter().enumerate() {
        println!("user block {i}: {} bytes", block.len());
    }
    Ok(())
}
