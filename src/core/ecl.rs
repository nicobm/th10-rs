//! TH10 ECL virtual machine (`EclVm.cpp` 0x44DF70-0x4506D0).
//!
//! Implements the version-1 SCPT script database (`formats::ecl`) and the
//! bytecode interpreter: the tagged 0x1000-byte value stack, frames, calls,
//! jumps, math/comparison/bitwise operations, trigonometry and FORMAT
//! evaluation. Game-specific opcodes are routed to an [`EclHost`].

use crate::core::fmath;
use crate::formats::ecl::{EclDatabase, Instruction};
use crate::formats::reader::u32_at;

pub const STACK_SIZE: usize = 0x1000;
pub const STACK_FRAME_WORD: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodePtr {
    pub file: usize,
    pub off: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VmFlags {
    pub thread_flag0: bool,
    pub raw: u32,
}

#[derive(Clone, Debug)]
pub struct CallFrame {
    pub return_to: CodePtr,
    pub return_time: f32,
}

#[derive(Clone, Debug)]
pub struct EclVmContext {
    pub current_time: f32,
    pub instruction: Option<CodePtr>,
    pub stack_data: [u8; STACK_SIZE],
    pub stack_top: i32,
    pub frame_base: i32,
    pub thread_id: i32,
    pub thread_control: i32,
    pub difficulty_mask: u8,
    pub flags: u32,
    pub call_stack: Vec<CallFrame>,
}

impl Default for EclVmContext {
    fn default() -> Self {
        Self::new()
    }
}

impl EclVmContext {
    pub fn new() -> Self {
        Self {
            current_time: 0.0,
            instruction: None,
            stack_data: [0; STACK_SIZE],
            stack_top: 0,
            frame_base: 0,
            thread_id: 0,
            thread_control: 0,
            difficulty_mask: 0,
            flags: 0,
            call_stack: Vec::new(),
        }
    }

    fn read_word(&self, off: usize) -> i32 {
        self.stack_data
            .get(off..off + 4)
            .and_then(|s| s.try_into().ok())
            .map_or(0, i32::from_le_bytes)
    }

    fn write_word(&mut self, off: usize, value: i32) {
        if let Some(slot) = self.stack_data.get_mut(off..off + 4) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    }

    /// `EclVmStackView::Push`.
    pub fn stack_push(&mut self, ty: u8, size: usize, bytes: &[u8]) -> i32 {
        let next_top = self.stack_top.wrapping_add(size as i32);
        if next_top >= STACK_SIZE as i32 || next_top < 0 {
            return -1;
        }
        if ty != 0 {
            let top = self.stack_top as usize;
            if top >= STACK_SIZE {
                return -1;
            }
            self.stack_data[top] = ty;
            self.stack_top = self.stack_top.wrapping_add(4);
        }
        let top = self.stack_top as usize;
        if top + size > STACK_SIZE {
            return -1;
        }
        self.stack_data[top..top + size].copy_from_slice(bytes);
        self.stack_top = self.stack_top.wrapping_add(size as i32);
        0
    }

    pub fn push_int(&mut self, value: i32) -> i32 {
        self.stack_push(b'i', 4, &value.to_le_bytes())
    }

    pub fn push_float(&mut self, value: f32) -> i32 {
        self.stack_push(b'f', 4, &value.to_bits().to_le_bytes())
    }

    /// `EclVmStackView::Pop` for a typed scalar.
    pub fn pop_raw(&mut self, ty: u8, size: usize) -> Option<Vec<u8>> {
        if self.stack_top - (size as i32) < 0 {
            return None;
        }
        self.stack_top -= size as i32;
        let top = self.stack_top as usize;
        let value = self.stack_data.get(top..top + size)?.to_vec();
        if ty != 0 {
            self.stack_top -= 4;
            if self.stack_top < 0 {
                return Some(value);
            }
            let tag_off = self.stack_top as usize;
            let stored = *self.stack_data.get(tag_off)?;
            let mut out = value;
            if stored != b'f' {
                if stored == b'i' && ty == b'f' {
                    let bits = i32::from_le_bytes(out[..4].try_into().ok()?);
                    out = (bits as f32).to_bits().to_le_bytes().to_vec();
                }
            } else if ty == b'i' {
                let bits = f32::from_bits(u32::from_le_bytes(out[..4].try_into().ok()?));
                out = (bits as i32).to_le_bytes().to_vec();
            }
            return Some(out);
        }
        Some(value)
    }

    pub fn pop_word(&mut self) -> Option<i32> {
        if self.stack_top - 4 < 0 {
            return None;
        }
        self.stack_top -= 4;
        let off = self.stack_top as usize;
        Some(self.read_word(off))
    }

    pub fn pop_int(&mut self) -> Option<i32> {
        let bytes = self.pop_raw(b'i', 4)?;
        Some(i32::from_le_bytes(bytes[..4].try_into().ok()?))
    }

    pub fn pop_float(&mut self) -> Option<f32> {
        let bytes = self.pop_raw(b'f', 4)?;
        Some(f32::from_bits(u32::from_le_bytes(bytes[..4].try_into().ok()?)))
    }

    /// `EclVmStackView::EnterFrame`.
    pub fn enter_frame(&mut self, local_bytes: i32) -> i32 {
        let previous_top = self.stack_top;
        let local_top = previous_top.wrapping_add(local_bytes);
        if local_top >= STACK_SIZE as i32 {
            return -1;
        }
        self.stack_top = local_top;
        if self
            .stack_top
            .wrapping_add(STACK_FRAME_WORD as i32)
            < STACK_SIZE as i32
            && self.stack_top >= 0
        {
            let off = self.stack_top as usize;
            let base = self.frame_base;
            self.write_word(off, base);
            self.stack_top = self.stack_top.wrapping_add(STACK_FRAME_WORD as i32);
        }
        self.frame_base = previous_top;
        0
    }

    /// `EclVmStackView::LeaveFrame`.
    pub fn leave_frame(&mut self) {
        let previous_frame = self.frame_base;
        if self.stack_top - STACK_FRAME_WORD as i32 >= 0 {
            self.stack_top -= STACK_FRAME_WORD as i32;
            let off = self.stack_top as usize;
            self.frame_base = self.read_word(off);
        }
        self.stack_top = previous_frame;
    }

    fn instruction_for(&self, db: &EclDatabase, ptr: CodePtr) -> Option<Instruction> {
        Instruction::read(db.file_data(ptr.file)?, ptr.off).map(|i| i.in_file(ptr.file))
    }

    fn operand_dword(&self, db: &EclDatabase, ins: Instruction, index: usize) -> u32 {
        db.file_data(ins.file)
            .and_then(|d| u32_at(d, ins.off + 0x10 + index * 4))
            .unwrap_or(0)
    }

    fn is_indirect(ins: Instruction, index: usize) -> bool {
        ins.is_indirect(index)
    }

    fn read_stack_scalar(&self, value: i32) -> i32 {
        let off = self
            .frame_base
            .wrapping_add(value) as usize;
        self.read_word(off)
    }

    fn read_stack_float(&self, value: i32) -> f32 {
        let off = self.frame_base.wrapping_add(value) as usize;
        f32::from_bits(self.read_word(off) as u32)
    }

    /// `EclVmContext::ReadIntValue` (0x450970).
    pub fn read_int_value(
        &mut self,
        host: &mut dyn EclHost,
        _db: &EclDatabase,
        ins: Instruction,
        flag_index: usize,
        value: i32,
    ) -> i32 {
        if Self::is_indirect(ins, flag_index) {
            if value >= 0 {
                return self.read_stack_scalar(value);
            }
            if value == -1 {
                if self.stack_top - 4 >= 0 {
                    self.stack_top -= 4;
                    let raw = self.read_word(self.stack_top as usize);
                    self.stack_top -= 4;
                    let tag = self
                        .stack_data
                        .get(self.stack_top.max(0) as usize)
                        .copied()
                        .unwrap_or(0);
                    if tag == b'f' {
                        return f32::from_bits(raw as u32) as i32;
                    }
                    return raw;
                }
                return -1;
            }
            return host.read_ecl_int(value);
        }
        value
    }

    /// `EclVmContext::ReadInt`.
    pub fn read_int(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> i32 {
        let raw = self.operand_dword(db, ins, index) as i32;
        if Self::is_indirect(ins, index) {
            if raw >= 0 {
                return self.read_stack_scalar(raw);
            }
            if raw == -1 {
                return self.pop_int().unwrap_or(-1);
            }
            return host.read_ecl_int(raw);
        }
        raw
    }

    /// `EclVmContext::ReadFloatValue`.
    pub fn read_float_value(
        &mut self,
        host: &mut dyn EclHost,
        ins: Instruction,
        flag_index: usize,
        value: f32,
    ) -> f32 {
        if Self::is_indirect(ins, flag_index) {
            if value >= 0.0 {
                return self.read_stack_float(value as i32);
            }
            if value == -1.0 {
                return self.pop_float().unwrap_or(value);
            }
            return host.read_ecl_float(value as i32);
        }
        value
    }

    /// `EclVmContext::ReadFloat`.
    pub fn read_float(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> f32 {
        let raw = self.operand_dword(db, ins, index);
        let value = f32::from_bits(raw);
        if Self::is_indirect(ins, index) {
            if value >= 0.0 {
                return self.read_stack_float(value as i32);
            }
            if value == -1.0 {
                return self.pop_float().unwrap_or(value);
            }
            return host.read_ecl_float(value as i32);
        }
        value
    }

    pub fn resolve_int(
        &mut self,
        _host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> Option<StackSlot> {
        if !Self::is_indirect(ins, index) {
            return None;
        }
        let value = self.operand_dword(db, ins, index) as i32;
        if value >= 0 {
            let off = self.frame_base.wrapping_add(value);
            if off >= 0 && (off as usize) + 4 <= STACK_SIZE {
                return Some(StackSlot::Stack(off as usize));
            }
            return None;
        }
        Some(StackSlot::Host(value))
    }

    pub fn resolve_float(
        &mut self,
        _host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
    ) -> Option<StackSlot> {
        if !Self::is_indirect(ins, index) {
            return None;
        }
        let value = f32::from_bits(self.operand_dword(db, ins, index));
        if value >= 0.0 {
            let off = self.frame_base.wrapping_add(value as i32);
            if off >= 0 && (off as usize) + 4 <= STACK_SIZE {
                return Some(StackSlot::Stack(off as usize));
            }
            return None;
        }
        Some(StackSlot::Host(value as i32))
    }

    pub fn write_int_dest(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
        value: i32,
    ) {
        if let Some(slot) = self.resolve_int(host, db, ins, index) {
            match slot {
                StackSlot::Stack(off) => self.write_word(off, value),
                StackSlot::Host(id) => {
                    if let Some(p) = host.resolve_ecl_int(id) {
                        *p = value;
                    }
                }
            }
        }
    }

    pub fn write_float_dest(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        ins: Instruction,
        index: usize,
        value: f32,
    ) {
        if let Some(slot) = self.resolve_float(host, db, ins, index) {
            match slot {
                StackSlot::Stack(off) => self.write_word(off, value.to_bits() as i32),
                StackSlot::Host(id) => {
                    if let Some(p) = host.resolve_ecl_float(id) {
                        *p = value;
                    }
                }
            }
        }
    }

    /// `EclVmContext::StartSubroutine`. `self` is the destination context; in
    /// the CALL opcode the caller and destination are the same context.
    pub fn start_subroutine(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        first_argument: u32,
    ) -> i32 {
        let Some(call_ptr) = self.instruction else {
            return -1;
        };
        let Some(call) = self.instruction_for(db, call_ptr) else {
            return -1;
        };
        let Some(file_data) = db.file_data(call.file) else {
            return -1;
        };
        let inline_bytes = u32_at(file_data, call.off + 0x10).unwrap_or(0) as i32;
        let mut metadata_offset = inline_bytes + (first_argument as i32) * 4 + 4;
        let previous_top = self.stack_top;
        let mut argument_offset = previous_top.wrapping_add(8);
        if previous_top == 0 {
            let zero = 0i32;
            self.stack_push(0, 4, &zero.to_le_bytes());
            argument_offset = 12;
        }
        let operand_count = call.operand_count as u32;
        let call_off = call.off;
        let mut argument_index = first_argument + 1;
        while argument_index < operand_count {
            let metadata = (call_off + 0x10).wrapping_add(metadata_offset as usize);
            let source_type = *file_data.get(metadata).unwrap_or(&0);
            let destination_type = *file_data.get(metadata + 1).unwrap_or(&0);
            let operand_word = u32_at(file_data, metadata.wrapping_add(4)).unwrap_or(0);
            if source_type == b'f' || source_type == b'g' {
                let resolved = self.read_float_value(
                    host,
                    call,
                    argument_index as usize,
                    f32::from_bits(operand_word),
                );
                let arg_off = argument_offset as usize;
                if let Some(slot) = self.stack_data.get_mut(arg_off..arg_off + 4) {
                    if destination_type == b'f' {
                        slot.copy_from_slice(&resolved.to_bits().to_le_bytes());
                    } else {
                        slot.copy_from_slice(&(resolved as i32).to_le_bytes());
                    }
                }
            } else {
                let resolved = self.read_int_value(
                    host,
                    db,
                    call,
                    argument_index as usize,
                    operand_word as i32,
                );
                let arg_off = argument_offset as usize;
                if let Some(slot) = self.stack_data.get_mut(arg_off..arg_off + 4) {
                    if destination_type == b'f' {
                        slot.copy_from_slice(&(resolved as f32).to_bits().to_le_bytes());
                    } else {
                        slot.copy_from_slice(&resolved.to_le_bytes());
                    }
                }
            }
            argument_index += 1;
            metadata_offset = metadata_offset.wrapping_add(8);
            argument_offset = argument_offset.wrapping_add(4);
        }

        let caller_time = self.current_time;
        self.call_stack.push(CallFrame {
            return_to: call_ptr,
            return_time: caller_time,
        });
        let zero = 0i32;
        if previous_top != 0 {
            let preserved = self.pop_word().unwrap_or(0);
            self.stack_top = previous_top;
            let off = previous_top.wrapping_sub(4);
            if off >= 0 {
                self.write_word(off as usize, preserved);
            }
            self.stack_push(0, 4, &caller_time.to_bits().to_le_bytes());
            self.stack_push(0, 4, &zero.to_le_bytes());
        } else {
            self.stack_top = 4;
            self.stack_push(0, 4, &zero.to_le_bytes());
            self.stack_push(0, 4, &zero.to_le_bytes());
        }
        let name_at = call.off + 0x14;
        let Some(name_slice) = file_data.get(name_at..) else {
            self.instruction = None;
            return -1;
        };
        let name_len = name_slice
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_slice.len());
        let name = &name_slice[..name_len];
        match db.find_subroutine(name) {
            Some((file, off)) => {
                self.instruction = Some(CodePtr { file, off });
                self.current_time = 0.0;
                0
            }
            None => {
                self.instruction = None;
                -1
            }
        }
    }

    /// `StartSubroutine` applied to a separate child context, used by
    /// `EclVmHost::SpawnThread` (0x44E650). Argument operands are read from
    /// `caller` (including stack-relative and host selectors) and written to
    /// `destination`'s tagged stack.
    pub fn start_subroutine_from(
        caller: &mut EclVmContext,
        destination: &mut EclVmContext,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        first_argument: u32,
    ) -> i32 {
        let Some(call_ptr) = caller.instruction else {
            return -1;
        };
        let Some(call) = caller.instruction_for(db, call_ptr) else {
            return -1;
        };
        let Some(file_data) = db.file_data(call.file) else {
            return -1;
        };
        let inline_bytes = u32_at(file_data, call.off + 0x10).unwrap_or(0) as i32;
        let mut metadata_offset = inline_bytes + (first_argument as i32) * 4 + 4;
        let previous_top = destination.stack_top;
        let mut argument_offset = previous_top.wrapping_add(8);
        if previous_top == 0 {
            let zero = 0i32;
            destination.stack_push(0, 4, &zero.to_le_bytes());
            argument_offset = 12;
        }
        let operand_count = call.operand_count as u32;
        let call_off = call.off;
        let mut argument_index = first_argument + 1;
        while argument_index < operand_count {
            let metadata = (call_off + 0x10).wrapping_add(metadata_offset as usize);
            let source_type = *file_data.get(metadata).unwrap_or(&0);
            let destination_type = *file_data.get(metadata + 1).unwrap_or(&0);
            let operand_word = u32_at(file_data, metadata.wrapping_add(4)).unwrap_or(0);
            if source_type == b'f' || source_type == b'g' {
                let resolved = caller.read_float_value(
                    host,
                    call,
                    argument_index as usize,
                    f32::from_bits(operand_word),
                );
                let arg_off = argument_offset as usize;
                if let Some(slot) = destination.stack_data.get_mut(arg_off..arg_off + 4) {
                    if destination_type == b'f' {
                        slot.copy_from_slice(&resolved.to_bits().to_le_bytes());
                    } else {
                        slot.copy_from_slice(&(resolved as i32).to_le_bytes());
                    }
                }
            } else {
                let resolved = caller.read_int_value(
                    host,
                    db,
                    call,
                    argument_index as usize,
                    operand_word as i32,
                );
                let arg_off = argument_offset as usize;
                if let Some(slot) = destination.stack_data.get_mut(arg_off..arg_off + 4) {
                    if destination_type == b'f' {
                        slot.copy_from_slice(&(resolved as f32).to_bits().to_le_bytes());
                    } else {
                        slot.copy_from_slice(&resolved.to_le_bytes());
                    }
                }
            }
            argument_index += 1;
            metadata_offset = metadata_offset.wrapping_add(8);
            argument_offset = argument_offset.wrapping_add(4);
        }

        let zero = 0i32;
        if previous_top != 0 {
            let preserved = destination.pop_word().unwrap_or(0);
            destination.stack_top = previous_top;
            let off = previous_top.wrapping_sub(4);
            if off >= 0 {
                destination.write_word(off as usize, preserved);
            }
            destination.stack_push(0, 4, &caller.current_time.to_bits().to_le_bytes());
            destination.stack_push(0, 4, &zero.to_le_bytes());
        } else {
            destination.stack_top = 4;
            destination.stack_push(0, 4, &zero.to_le_bytes());
            destination.stack_push(0, 4, &zero.to_le_bytes());
        }
        let name_at = call.off + 0x14;
        let Some(name_slice) = file_data.get(name_at..) else {
            destination.instruction = None;
            return -1;
        };
        let name_len = name_slice
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_slice.len());
        let name = &name_slice[..name_len];
        match db.find_subroutine(name) {
            Some((file, off)) => {
                destination.instruction = Some(CodePtr { file, off });
                destination.current_time = 0.0;
                0
            }
            None => {
                destination.instruction = None;
                -1
            }
        }
    }

    /// `EclVmContext::Run`.
    pub fn run(
        &mut self,
        host: &mut dyn EclHost,
        db: &EclDatabase,
        time_delta: f32,
    ) -> i32 {
        let Some(mut ptr) = self.instruction else {
            return -1;
        };
        loop {
            let Some(ins) = self.instruction_for(db, ptr) else {
                self.instruction = None;
                return -1;
            };
            if (ins.time as f32) > self.current_time {
                break;
            }
            let mut advance = true;
            let mut jump_ptr: Option<CodePtr> = None;
            if (self.difficulty_mask & ins.difficulty_mask) != 0 {
                match ins.opcode {
                    0x00 => {}
                    0x01 => {
                        self.instruction = None;
                        return -1;
                    }
                    0x0a => {
                        self.leave_frame();
                        if self.stack_top == 0 {
                            self.instruction = None;
                            return -1;
                        }
                        let _ret_placeholder = self.pop_word();
                        let _time = self.pop_word();
                        let frame = self.call_stack.pop();
                        match frame {
                            Some(frame) => {
                                ptr = frame.return_to;
                                self.current_time = frame.return_time;
                                self.instruction = Some(ptr);
                                // Advance past the restored CALL instruction below.
                                if let Some(call) = self.instruction_for(db, ptr) {
                                    ptr = CodePtr {
                                        file: ptr.file,
                                        off: ptr.off.wrapping_add(usize::from(call.size)),
                                    };
                                    self.instruction = Some(ptr);
                                    advance = false;
                                    // In the original the bottom of the loop adds
                                    // `call->size` right after restoring the pointer.
                                    jump_ptr = Some(ptr);
                                } else {
                                    self.instruction = None;
                                    return -1;
                                }
                            }
                            None => {
                                self.instruction = None;
                                return -1;
                            }
                        }
                    }
                    0x2b => {
                        let destination = self.resolve_int(host, db, ins, 0);
                        let value = self.pop_int().unwrap_or(0);
                        if let Some(slot) = destination {
                            match slot {
                                StackSlot::Stack(off) => self.write_word(off, value),
                                StackSlot::Host(id) => {
                                    if let Some(p) = host.resolve_ecl_int(id) {
                                        *p = value;
                                    }
                                }
                            }
                        }
                    }
                    0x2d => {
                        let destination = self.resolve_float(host, db, ins, 0);
                        let value = self.pop_float().unwrap_or(0.0);
                        if let Some(slot) = destination {
                            match slot {
                                StackSlot::Stack(off) => {
                                    self.write_word(off, value.to_bits() as i32)
                                }
                                StackSlot::Host(id) => {
                                    if let Some(p) = host.resolve_ecl_float(id) {
                                        *p = value;
                                    }
                                }
                            }
                        }
                    }
                    0x0b => {
                        if self.start_subroutine(host, db, 0) != 0 {
                            return -1;
                        }
                        // `continue` in the original: no advance.
                        let Some(new_ptr) = self.instruction else {
                            return -1;
                        };
                        ptr = new_ptr;
                        continue;
                    }
                    0x0c => {
                        let delta = self.operand_dword(db, ins, 0) as i32;
                        let target_time = self.operand_dword(db, ins, 1) as i32;
                        self.current_time = target_time as f32;
                        jump_ptr = Some(CodePtr {
                            file: ins.file,
                            off: ins.off.wrapping_add_signed(delta as isize),
                        });
                        advance = false;
                    }
                    0x0d => {
                        let cond = self.pop_int().unwrap_or(0);
                        if cond == 0 {
                            let delta = self.operand_dword(db, ins, 0) as i32;
                            let target_time = self.operand_dword(db, ins, 1) as i32;
                            self.current_time = target_time as f32;
                            jump_ptr = Some(CodePtr {
                                file: ins.file,
                                off: ins.off.wrapping_add_signed(delta as isize),
                            });
                            advance = false;
                        }
                    }
                    0x0e => {
                        let cond = self.pop_int().unwrap_or(0);
                        if cond != 0 {
                            let delta = self.operand_dword(db, ins, 0) as i32;
                            let target_time = self.operand_dword(db, ins, 1) as i32;
                            self.current_time = target_time as f32;
                            jump_ptr = Some(CodePtr {
                                file: ins.file,
                                off: ins.off.wrapping_add_signed(delta as isize),
                            });
                            advance = false;
                        }
                    }
                    0x0f => host.spawn_thread(self, db, -1, 0),
                    0x10 => {
                        let inline = self.operand_dword(db, ins, 0) as u32;
                        let word_index = ((inline + 4) >> 2) as usize;
                        let value = self
                            .operand_dword(db, ins, word_index)
                            as i32;
                        let id = self.read_int_value(host, db, ins, 1, value);
                        host.spawn_thread(self, db, id, 1);
                    }
                    0x11 => {
                        let id = self.read_int(host, db, ins, 0);
                        host.stop_thread(id);
                    }
                    0x12 => {
                        let id = self.read_int(host, db, ins, 0);
                        host.set_thread_flag(id, true);
                    }
                    0x13 => {
                        let id = self.read_int(host, db, ins, 0);
                        host.set_thread_flag(id, false);
                    }
                    0x14 => {
                        let id = self.read_int(host, db, ins, 0);
                        let value = self.read_int(host, db, ins, 1);
                        host.set_thread_control(id, value);
                    }
                    0x15 => host.stop_all_threads(),
                    0x28 => {
                        let bytes = self.read_int(host, db, ins, 0);
                        self.enter_frame(bytes);
                    }
                    0x29 => self.leave_frame(),
                    0x2a => {
                        let value = self.read_int(host, db, ins, 0);
                        self.push_int(value);
                    }
                    0x2c => {
                        let value = self.read_float(host, db, ins, 0);
                        self.push_float(value);
                    }
                    0x32 => bin_int(self, |a, b| a.wrapping_add(b)),
                    0x34 => bin_int(self, |a, b| a.wrapping_sub(b)),
                    0x36 => bin_int(self, |a, b| a.wrapping_mul(b)),
                    0x38 => bin_int(self, |a, b| a.wrapping_div(b)),
                    0x3a => bin_int(self, |a, b| a.wrapping_rem(b)),
                    0x33 => bin_float(self, |a, b| a + b),
                    0x35 => bin_float(self, |a, b| a - b),
                    0x37 => bin_float(self, |a, b| a * b),
                    0x39 => bin_float(self, |a, b| a / b),
                    0x3b => cmp_int(self, |a, b| a == b),
                    0x3d => cmp_int(self, |a, b| a != b),
                    0x3f => cmp_int(self, |a, b| a < b),
                    0x41 => cmp_int(self, |a, b| a <= b),
                    0x43 => cmp_int(self, |a, b| a > b),
                    0x45 => cmp_int(self, |a, b| a >= b),
                    0x47 => {
                        let v = self.pop_int().unwrap_or(0);
                        self.push_int(i32::from(v == 0));
                    }
                    0x3c => cmp_float(self, |a, b| a == b),
                    0x3e => cmp_float(self, |a, b| a != b),
                    0x40 => cmp_float(self, |a, b| a < b),
                    0x42 => cmp_float(self, |a, b| a <= b),
                    0x44 => cmp_float(self, |a, b| a > b),
                    0x46 => cmp_float(self, |a, b| a >= b),
                    0x48 => {
                        let v = self.pop_float().unwrap_or(0.0);
                        self.push_int(i32::from(v == 0.0));
                    }
                    0x49 => {
                        let b = self.pop_int().unwrap_or(0);
                        let a = self.pop_int().unwrap_or(0);
                        self.push_int(i32::from(a != 0 || b != 0));
                    }
                    0x4a => {
                        let b = self.pop_int().unwrap_or(0);
                        let a = self.pop_int().unwrap_or(0);
                        self.push_int(i32::from(a != 0 && b != 0));
                    }
                    0x4b => {
                        let b = self.pop_int().unwrap_or(0);
                        let a = self.pop_int().unwrap_or(0);
                        self.push_int(a ^ b);
                    }
                    0x4c => {
                        let b = self.pop_int().unwrap_or(0);
                        let a = self.pop_int().unwrap_or(0);
                        self.push_int(a | b);
                    }
                    0x4d => {
                        let b = self.pop_int().unwrap_or(0);
                        let a = self.pop_int().unwrap_or(0);
                        self.push_int(a & b);
                    }
                    0x4e => {
                        let original = self.read_int(host, db, ins, 0);
                        self.write_int_dest(host, db, ins, 0, original.wrapping_sub(1));
                        self.push_int(original);
                    }
                    0x4f => {
                        let a = self.pop_float().unwrap_or(0.0);
                        self.push_float(fmath::sin_f(a));
                    }
                    0x50 => {
                        let a = self.pop_float().unwrap_or(0.0);
                        self.push_float(fmath::cos_f(a));
                    }
                    0x51 => {
                        let angle = wrap_angle(self.read_float(host, db, ins, 2));
                        let magnitude = self.read_float(host, db, ins, 3);
                        let x = fmath::cos_f(angle) * magnitude;
                        let y = fmath::sin_f(angle) * magnitude;
                        self.write_float_dest(host, db, ins, 0, x);
                        self.write_float_dest(host, db, ins, 1, y);
                    }
                    0x52 => {
                        let value = self.read_float(host, db, ins, 0);
                        let wrapped = wrap_angle(value);
                        self.write_float_dest(host, db, ins, 0, wrapped);
                    }
                    0x53 => {
                        let v = self.read_int(host, db, ins, 0);
                        self.current_time -= v as f32;
                    }
                    0x54 => {
                        let v = self.pop_int().unwrap_or(0);
                        self.push_int(v.wrapping_neg());
                    }
                    0x55 => {
                        let bits = self.pop_raw(b'f', 4);
                        if let Some(bytes) = bits {
                            let mut word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                            word = word.wrapping_neg();
                            self.push_float(f32::from_bits(word));
                        }
                    }
                    0x56 => {
                        let x = self.read_float(host, db, ins, 1);
                        let y = self.read_float(host, db, ins, 2);
                        self.write_float_dest(host, db, ins, 0, y * y + x * x);
                    }
                    0x57 => {
                        let x = self.read_float(host, db, ins, 2) - self.read_float(host, db, ins, 0);
                        let y = self.read_float(host, db, ins, 3) - self.read_float(host, db, ins, 1);
                        let angle = fmath::atan2_f(y, x);
                        self.write_float_dest(host, db, ins, 0, angle);
                    }
                    0x1e => {
                        self.evaluate_format(host, db, ins);
                    }
                    _ => {
                        if host.dispatch_ecl(self, db, ins) == -1 {
                            return 0;
                        }
                    }
                }
            }
            if let Some(target) = jump_ptr {
                ptr = target;
                self.instruction = Some(ptr);
                continue;
            }
            if advance {
                let next_off = ins.off.wrapping_add(usize::from(ins.size));
                ptr = CodePtr {
                    file: ins.file,
                    off: next_off,
                };
                self.instruction = Some(ptr);
            } else if self.instruction.is_none() {
                return -1;
            } else if let Some(p) = self.instruction {
                ptr = p;
            }
        }
        self.current_time += time_delta;
        0
    }

    fn evaluate_format(&mut self, host: &mut dyn EclHost, db: &EclDatabase, ins: Instruction) {
        let Some(data) = db.file_data(ins.file) else {
            return;
        };
        let inline_bytes = u32_at(data, ins.off + 0x10).unwrap_or(0) as usize;
        let text_start = ins.off + 0x14;
        let text = data
            .get(text_start..text_start.saturating_add(inline_bytes))
            .unwrap_or(&[]);
        let arg_base = text_start.saturating_add(inline_bytes);
        let mut arg_index = 0usize;
        let mut cursor = text;
        loop {
            let Some(pos) = cursor.iter().position(|&b| b == b'%') else {
                break;
            };
            match cursor.get(pos + 1).copied() {
                Some(b'd') => {
                    let off = arg_base + arg_index * 8;
                    let value = u32_at(data, off + 4).unwrap_or(0) as i32;
                    let _ = self.read_int_value(host, db, ins, arg_index + 1, value);
                    arg_index += 1;
                }
                Some(b'f') => {
                    let off = arg_base + arg_index * 8;
                    let value = f32::from_bits(u32_at(data, off + 4).unwrap_or(0));
                    let _ = self.read_float_value(host, ins, arg_index + 1, value);
                    arg_index += 1;
                }
                _ => {}
            }
            cursor = cursor.get(pos + 2..).unwrap_or(&[]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackSlot {
    Stack(usize),
    Host(i32),
}

fn bin_int(ctx: &mut EclVmContext, f: impl FnOnce(i32, i32) -> i32) {
    let right = ctx.pop_int().unwrap_or(0);
    let left = ctx.pop_int().unwrap_or(0);
    ctx.push_int(f(left, right));
}

fn bin_float(ctx: &mut EclVmContext, f: impl FnOnce(f32, f32) -> f32) {
    let right = ctx.pop_float().unwrap_or(0.0);
    let left = ctx.pop_float().unwrap_or(0.0);
    ctx.push_float(f(left, right));
}

fn cmp_int(ctx: &mut EclVmContext, f: impl FnOnce(i32, i32) -> bool) {
    let right = ctx.pop_int().unwrap_or(0);
    let left = ctx.pop_int().unwrap_or(0);
    ctx.push_int(i32::from(f(left, right)));
}

fn cmp_float(ctx: &mut EclVmContext, f: impl FnOnce(f32, f32) -> bool) {
    let right = ctx.pop_float().unwrap_or(0.0);
    let left = ctx.pop_float().unwrap_or(0.0);
    ctx.push_int(i32::from(f(left, right)));
}

pub fn wrap_angle(angle: f32) -> f32 {
    fmath::add_normalize_angle(angle, 0.0)
}

/// Host services for enemy/world-specific ECL opcodes and variable slots.
pub trait EclHost {
    fn read_ecl_int(&mut self, id: i32) -> i32 {
        id
    }
    fn resolve_ecl_int(&mut self, _id: i32) -> Option<&mut i32> {
        None
    }
    fn read_ecl_float(&mut self, id: i32) -> f32 {
        id as f32
    }
    fn resolve_ecl_float(&mut self, _id: i32) -> Option<&mut f32> {
        None
    }
    fn dispatch_ecl(
        &mut self,
        _vm: &mut EclVmContext,
        _db: &EclDatabase,
        _ins: Instruction,
    ) -> i32 {
        0
    }
    fn spawn_thread(
        &mut self,
        _vm: &mut EclVmContext,
        _db: &EclDatabase,
        _thread_id: i32,
        _first_argument: u32,
    ) {
    }
    fn stop_thread(&mut self, _id: i32) {}
    fn set_thread_flag(&mut self, _id: i32, _on: bool) {}
    fn set_thread_control(&mut self, _id: i32, _value: i32) {}
    fn stop_all_threads(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::ecl::{EclFile, EclDatabase};

    fn scpt_with_main(code: &[u8]) -> EclDatabase {
        // Header 0x24 + 4 offset + "main\0" = 0x2d, align subroutine prefix to 0x30.
        let sub_off = 0x30u32;
        let mut raw = vec![0u8; sub_off as usize + 0x10 + code.len()];
        raw[0..4].copy_from_slice(&0x5450_4353u32.to_le_bytes());
        raw[4..6].copy_from_slice(&1u16.to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
        raw[0x24..0x28].copy_from_slice(&sub_off.to_le_bytes());
        raw[0x28..0x2d].copy_from_slice(b"main\0");
        raw[sub_off as usize + 0x10..].copy_from_slice(code);
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        let mut db = EclDatabase::new();
        db.add_file(file).expect("unexpected unwrap");
        db
    }

    fn emit(code: &mut Vec<u8>, time: i32, opcode: i16, operands: &[u32], mask: u16) {
        let size = 0x10 + operands.len() * 4;
        let off = code.len();
        code.resize(off + size, 0);
        code[off..off + 4].copy_from_slice(&time.to_le_bytes());
        code[off + 4..off + 6].copy_from_slice(&opcode.to_le_bytes());
        code[off + 6..off + 8].copy_from_slice(&(size as u16).to_le_bytes());
        code[off + 8..off + 10].copy_from_slice(&mask.to_le_bytes());
        code[off + 0x0a] = 0xff;
        code[off + 0x0b] = operands.len() as u8;
        for (i, &op) in operands.iter().enumerate() {
            code[off + 0x10 + i * 4..off + 0x14 + i * 4].copy_from_slice(&op.to_le_bytes());
        }
    }

    struct DummyHost {
        ints: [i32; 4],
        floats: [f32; 4],
    }

    impl Default for DummyHost {
        fn default() -> Self {
            Self {
                ints: [0; 4],
                floats: [0.0; 4],
            }
        }
    }

    impl EclHost for DummyHost {
        fn read_ecl_int(&mut self, id: i32) -> i32 {
            let idx = (-id - 1) as usize;
            self.ints.get(idx).copied().unwrap_or(0)
        }
        fn resolve_ecl_int(&mut self, id: i32) -> Option<&mut i32> {
            let idx = (-id - 1) as usize;
            self.ints.get_mut(idx)
        }
        fn read_ecl_float(&mut self, id: i32) -> f32 {
            let idx = (-id - 1) as usize;
            self.floats.get(idx).copied().unwrap_or(0.0)
        }
        fn resolve_ecl_float(&mut self, id: i32) -> Option<&mut f32> {
            let idx = (-id - 1) as usize;
            self.floats.get_mut(idx)
        }
    }

    #[test]
    fn arithmetic_and_terminate() {
        let mut code = Vec::new();
        emit(&mut code, 0, 0x2a, &[2], 0); // PUSH_INT 2
        emit(&mut code, 0, 0x2a, &[3], 0); // PUSH_INT 3
        emit(&mut code, 0, 0x32, &[], 0); // ADD_INT -> 5
        emit(&mut code, 0, 0x2a, &[4], 0); // PUSH_INT 4
        emit(&mut code, 0, 0x36, &[], 0); // MUL_INT -> 20
        emit(&mut code, 0, 0x2b, &[(-1i32) as u32], 1); // STORE_INT host -1
        emit(&mut code, 0, 0x01, &[], 0); // TERMINATE
        let db = scpt_with_main(&code);
        let mut vm = EclVmContext::new();
        vm.difficulty_mask = 0xff;
        let (file, off) = db.find_subroutine(b"main").expect("unexpected unwrap");
        vm.instruction = Some(CodePtr { file, off });
        let mut host = DummyHost::default();
        assert_eq!(vm.run(&mut host, &db, 1.0), -1);
        assert_eq!(host.ints[0], 20);
    }

    #[test]
    fn host_variables_store_and_read() {
        let mut code = Vec::new();
        emit(&mut code, 0, 0x2c, &[3.5f32.to_bits()], 0); // PUSH_FLOAT 3.5
        emit(&mut code, 0, 0x2d, &[(-2.0f32).to_bits()], 1); // STORE_FLOAT host id -2
        emit(&mut code, 0, 0x2c, &[(-2.0f32).to_bits()], 1); // PUSH_FLOAT host id -2
        emit(&mut code, 0, 0x2c, &[2.0f32.to_bits()], 0);
        emit(&mut code, 0, 0x39, &[], 0); // DIV_FLOAT -> 1.75
        emit(&mut code, 0, 0x2d, &[(-3.0f32).to_bits()], 1); // STORE_FLOAT host id -3
        emit(&mut code, 0, 0x01, &[], 0);
        let db = scpt_with_main(&code);
        let mut vm = EclVmContext::new();
        vm.difficulty_mask = 0xff;
        let (file, off) = db.find_subroutine(b"main").expect("unexpected unwrap");
        vm.instruction = Some(CodePtr { file, off });
        let mut host = DummyHost::default();
        assert_eq!(vm.run(&mut host, &db, 1.0), -1);
        assert_eq!(host.floats[1], 3.5);
        assert_eq!(host.floats[2], 1.75);
    }

    #[test]
    fn call_and_return_continue_after_call() {
        // main: ENTER_FRAME 0; PUSH_INT 5; CALL sub; PUSH_INT 7; ADD_INT; STORE_INT host0; TERM
        let mut code = Vec::new();
        emit(&mut code, 0, 0x28, &[0], 0); // ENTER_FRAME 0
        emit(&mut code, 0, 0x2a, &[5], 0);
        let call_off = code.len();
        let call_operands = vec![4u32, u32::from_le_bytes(*b"sub\0")];
        emit(&mut code, 0, 0x0b, &call_operands, 0);
        // operandCount is 1: one inline name operand, no argument descriptors.
        code[call_off + 0x0b] = 1;
        emit(&mut code, 0, 0x2a, &[7], 0);
        emit(&mut code, 0, 0x32, &[], 0);
        emit(&mut code, 0, 0x2b, &[(-1i32) as u32], 1);
        emit(&mut code, 0, 0x01, &[], 0);
        let code_base = 0x40usize;
        let sub_prefix_off = code_base + 0x10 + code.len();
        let mut raw = vec![0u8; sub_prefix_off + 0x10 + 0x80];
        raw[0..4].copy_from_slice(&0x5450_4353u32.to_le_bytes());
        raw[4..6].copy_from_slice(&1u16.to_le_bytes());
        raw[0x10..0x12].copy_from_slice(&2u16.to_le_bytes());
        raw[0x24..0x28].copy_from_slice(&(code_base as u32).to_le_bytes());
        raw[0x28..0x2c].copy_from_slice(&(sub_prefix_off as u32).to_le_bytes());
        raw[0x2c..0x31].copy_from_slice(b"main\0");
        raw[0x31..0x35].copy_from_slice(b"sub\0");
        let code_start = code_base + 0x10;
        raw[code_start..code_start + code.len()].copy_from_slice(&code);
        let mut sub_code = Vec::new();
        emit(&mut sub_code, 0, 0x28, &[0], 0); // ENTER_FRAME 0
        emit(&mut sub_code, 0, 0x2a, &[10], 0);
        emit(&mut sub_code, 0, 0x2b, &[(-2i32) as u32], 1); // STORE_INT host -2
        emit(&mut sub_code, 0, 0x0a, &[], 0); // RETURN
        let sub_instr = sub_prefix_off + 0x10;
        raw[sub_instr..sub_instr + sub_code.len()].copy_from_slice(&sub_code);
        let file = EclFile::parse(raw).expect("unexpected unwrap");
        let mut db = EclDatabase::new();
        db.add_file(file).expect("unexpected unwrap");
        let mut vm = EclVmContext::new();
        vm.difficulty_mask = 0xff;
        let (fi, fo) = db.find_subroutine(b"main").expect("unexpected unwrap");
        vm.instruction = Some(CodePtr { file: fi, off: fo });
        let mut host = DummyHost::default();
        assert_eq!(vm.run(&mut host, &db, 1.0), -1);
        assert_eq!(host.ints[0], 12);
        assert_eq!(host.ints[1], 10);
        let _ = call_off;
    }
}
