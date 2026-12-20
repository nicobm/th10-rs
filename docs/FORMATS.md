# TH10 v1.00a on-disk formats

All parsers work on byte slices with typed errors in `src/formats/`; no parser
performs I/O or `unsafe`.

## `th10.dat` (THA1 archive)

Source: `PbgArchive.cpp`, `FileSystem.cpp`, `Decompress.cpp`, `Lzss.cpp`.

- 0x10-byte header encrypted with `(key 0x1b, step 0x37, block 0x10, limit 0x10)`;
  magic little-endian `0x31414854` (`THA1`).
- Header biases: decompressed file table `-123_456_789`, compressed table
  `-987_654_321`, entry count `-135_792_468`.
- File table sits at `archive_size - compressed_table_size`; decrypted with
  `(0x3e, 0x9b, 0x80, len)` and LZSS-expanded.
- Each entry: NUL-terminated filename padded to 4 bytes, `dataOffset` u32,
  `decompressedSize` u32, opaque metadata u32. An implicit sentinel entry has
  `dataOffset = tableOffset`; compressed size is the difference of consecutive
  offsets.
- Entry decryption profile is `g_PbgDecryptProfiles[sum(filename bytes) % 8]`:

| index | key | step | block | limit |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 0x1b | 0x37 | 0x40 | 0x2800 |
| 1 | 0x51 | 0xe9 | 0x40 | 0x3000 |
| 2 | 0xc1 | 0x51 | 0x80 | 0x3200 |
| 3 | 0x03 | 0x19 | 0x400 | 0x7800 |
| 4 | 0xab | 0xcd | 0x200 | 0x2800 |
| 5 | 0x12 | 0x34 | 0x80 | 0x3200 |
| 6 | 0x35 | 0x97 | 0x80 | 0x2800 |
| 7 | 0x99 | 0x37 | 0x400 | 0x2000 |

- Decrypt/Encrypt algorithm (`FileSystem::Decrypt/Encrypt`): leave the odd byte
  and the `< block/4` remainder tail untouched; within each block the plain bytes
  occupy odd positions from the end then even positions from the end, while the
  cipher stream is written linearly. The key advances by `step` per byte across
  blocks up to `limit` bytes.
- LZSS: 13-bit dictionary offset, 4-bit stored length (`+3` bytes), 0x2000 ring
  starting at cursor 1, offset 0 end marker. Compressor is the matching two-way
  tree (`Lzss.cpp`) and is used by `scoreth10.dat` and replay saving.

## `th10.cfg`

Raw 0x34-byte `GameConfigurationView`: version `0x100003`, 9 signed short key
bindings, stick thresholds `600/600`, colour/option bytes, BGM/SFX volumes
default `100/80`, options word default `0x100`. Validation rejects any byte out
of range or wrong size/version (falls back to defaults). Written back on exit.

## `scoreth10.dat`

Source: `GameStatistics.cpp`, `GameStatisticsLoad.cpp`,
`GameStatisticsRecordDefaults.cpp`.

- 0x18 header: magic `0x30314854` (`TH10`), file size, version u16 = 3, unknown
  u16, unknown `0x100`, compressed size, uncompressed size.
- Payload at +0x18 is decrypted with `(0xac, 0x35, 0x10)` then LZSS-expanded.
- Seven `CR` records (`0x437c` bytes): `magic=0x5243`, checksum at +4 over bytes
  +8..+0x437c, size at +8 = `0x437c`, index at +0xC; rank scores 5×10 × 0x18 at
  +0x10; session starts / frames at +0x4c0/+0x4c4; spell history 110 × 0x90 at
  +0x59c (defaults index/difficulty from `g_GameStatisticsRankKind[110]`).
- One `ST` tail (`0x448` bytes): magic `0x5453`, checksum over the 0x440 payload,
  serialized size `0x448`, initial text `"        "`, 512 RNG u16 words.

## `.rpy` replay (wire v5)

Source: `ReplayManager.cpp`.

- 0x24 header: magic `0x72303174` (`t10r`), version u16 = 5, `userDataOffset`,
  `gameVersion = 0x100`, compressed/decompressed payload sizes.
- Compressed payload encryption: save encrypts `(0x3d, 0x7a, 0x80)` then
  `(0xaa, 0xe1, 0x400)`; load decrypts in the reverse order. LZSS payload:
  0x64 `ReplayDataHeader`, then per stage 0x1c4 `ReplayStageDataHeader`, 6-byte
  input records and FPS bytes (`payloadSize - recordCount*6`).
- Optional trailing `USER` blocks follow `userDataOffset`.

## ANM v4

Source: `AnmManager.cpp`, `AnmManager.hpp`.

- Chained 0x40-byte entry headers; version must be 4. Sprite offset table at
  +0x40, script `{i32 id, u32 offset}` table after it.
- Embedded textures use the `THTX` block at `+0x30`: magic, u16, format (1
  A8R8G8B8, 2 A1R5G5B5, 3 R5G6B5, 4 R8G8B8, 5 A4R4G4B4), u16 width/height, then
  pixels at +0x10. External image names start with `@` for blank render targets.
- Instructions: `i16 opcode`, `u16 size`, `i16 time`, `u16 variableMask`, args at
  +8 (32-bit words). `size` is the byte stride; jump offsets are relative to the
  script start.

## SCPT/ECL v1

Source: `EclVm.cpp`, `Enemy.cpp`.

- 0x24 header: magic `SCPT`, version 1, u16 includeLength, u32 includeOffset,
  u16 subroutineCount; offset table follows the include payload; names are
  NUL-terminated strings after the table.
- Include package: `ANIM` (u32 magic + count + names) then 4-byte aligned `ECLI`
  (u32 magic + count + filenames).
- Subroutine entry has 0x10-byte prefix; first instruction at `offset + 0x10`.
  Instruction header: `time i32`, `opcode i16`, `size u16`, `operandFlags u16`,
  `difficultyMask u8`, `operandCount u8`, 4 opaque bytes, operands at +0x10.
- Subroutine database merges files in sorted `strcmp` order (`FindSubroutine`).

## `.std` stages, `.sht`, `thbgm.fmt`

- `.std`: 0x90 header (`objectCount`, `objectVmCount`, `instancesOffset`,
  `scriptOffset`, `anmPath[128]`), object offset table, objects with chained
  primitives terminated by negative type, instances terminated by negative
  object index, stage script instructions (`time`, `opcode`, `byteSize`, args).
- `.sht`: 0x20 header (`entryCount` at +2, speed fields at +0x10), entry table at
  +0x110 (8-byte entries with descriptor offset), 0x34 descriptors terminated by
  negative `fireInterval`.
- `thbgm.fmt`: 0x34-byte records; name[16], startOffset, preloadAllocSize,
  introLength, totalLength, WAVEFORMATEX at +0x20. `thbgm.dat` is raw PCM at
  those offsets.
