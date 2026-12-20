//! TH10 chain scheduler (`Chain.cpp` 0x438880-0x438E7F).
//!
//! The original stores intrusive lists of `ChainElem` with a `void* arg` and
//! raw function pointer. The safe port keeps the exact priority ordering and
//! return-value protocol, while identifying elements by stable [`ChainId`]
//! and letting the caller dispatch each id to its own owned system.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChainId(pub u64);

pub const FLAG_HEAP: u32 = 1;
pub const FLAG_ENABLED: u32 = 2;
pub const FLAG_BIT0: u32 = 4;
pub const FLAG_BIT1: u32 = 8;

/// Return values understood by `MainRunCalcChain` / `MainRunDrawChain`.
pub const RESULT_UNREGISTER: i32 = 0;
pub const RESULT_CONTINUE: i32 = 1;
pub const RESULT_EXECUTE_AGAIN: i32 = 2;
pub const RESULT_STOP_ONE: i32 = 3;
pub const RESULT_STOP_ZERO: i32 = 4;
pub const RESULT_STOP_MINUS_ONE: i32 = 5;
pub const RESULT_RESTART: i32 = 6;
pub const RESULT_DELETE: i32 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainElem {
    pub id: ChainId,
    pub prio: i32,
    pub flags: u32,
    pub owner: u64,
}

impl ChainElem {
    pub fn enabled(&self) -> bool {
        self.flags & FLAG_ENABLED != 0
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_ENABLED;
        } else {
            self.flags &= !FLAG_ENABLED;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Chain {
    next_id: u64,
    calc: Vec<ChainElem>,
    draw: Vec<ChainElem>,
}

impl Chain {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn alloc(&mut self, owner: u64) -> ChainElem {
        self.next_id += 1;
        ChainElem {
            id: ChainId(self.next_id),
            prio: 0,
            flags: FLAG_HEAP,
            owner,
        }
    }

    /// Inserts before the first element with `prio >= new_prio`, matching the
    /// original `while (cur->next && cur->next->prio < prio)` walk.
    fn insert(list: &mut Vec<ChainElem>, elem: ChainElem) {
        let pos = list
            .iter()
            .position(|e| e.prio >= elem.prio)
            .unwrap_or(list.len());
        list.insert(pos, elem);
    }

    pub fn add_to_calc(&mut self, elem: ChainElem, prio: i32) {
        let mut elem = elem;
        elem.prio = prio;
        Self::insert(&mut self.calc, elem);
    }

    pub fn add_to_draw(&mut self, elem: ChainElem, prio: i32) {
        let mut elem = elem;
        elem.prio = prio;
        Self::insert(&mut self.draw, elem);
    }

    pub fn register_calc(&mut self, owner: u64, prio: i32) -> ChainElem {
        let mut elem = self.alloc(owner);
        elem.flags |= FLAG_ENABLED;
        self.add_to_calc(elem.clone(), prio);
        elem
    }

    pub fn register_draw(&mut self, owner: u64, prio: i32) -> ChainElem {
        let mut elem = self.alloc(owner);
        elem.flags |= FLAG_ENABLED;
        self.add_to_draw(elem.clone(), prio);
        elem
    }

    pub fn unregister(&mut self, id: ChainId) -> bool {
        if let Some(pos) = self.calc.iter().position(|e| e.id == id) {
            self.calc.remove(pos);
            return true;
        }
        if let Some(pos) = self.draw.iter().position(|e| e.id == id) {
            self.draw.remove(pos);
            return true;
        }
        false
    }

    pub fn calc_list(&self) -> &[ChainElem] {
        &self.calc
    }

    pub fn draw_list(&self) -> &[ChainElem] {
        &self.draw
    }

    pub fn calc_list_mut(&mut self) -> &mut Vec<ChainElem> {
        &mut self.calc
    }

    pub fn draw_list_mut(&mut self) -> &mut Vec<ChainElem> {
        &mut self.draw
    }

    pub fn clear(&mut self) {
        self.calc.clear();
        self.draw.clear();
    }

    /// Runs the calculation chain, calling `callback(elem)` for each enabled
    /// element. The return value follows the original dispatcher:
    /// 0 removes, 2 reruns, 3/4/5 stop, 6 restarts, 7 deletes (without
    /// enabling removal).
    pub fn run_calc<F>(&mut self, mut callback: F) -> i32
    where
        F: FnMut(&ChainElem) -> i32,
    {
        self.run(true, &mut callback)
    }

    pub fn run_draw<F>(&mut self, mut callback: F) -> i32
    where
        F: FnMut(&ChainElem) -> i32,
    {
        self.run(false, &mut callback)
    }

    fn run<F>(&mut self, calc: bool, callback: &mut F) -> i32
    where
        F: FnMut(&ChainElem) -> i32,
    {
        let mut updated = 0;
        let mut index = 0usize;
        loop {
            let list_len = if calc {
                self.calc.len()
            } else {
                self.draw.len()
            };
            if index >= list_len {
                break;
            }
            let elem = if calc {
                self.calc[index].clone()
            } else {
                self.draw[index].clone()
            };
            if !elem.enabled() {
                updated += 1;
                index += 1;
                continue;
            }
            let mut result = callback(&elem);
            if result == RESULT_EXECUTE_AGAIN {
                result = callback(&elem);
            }
            match result {
                RESULT_UNREGISTER => {
                    self.unregister(elem.id);
                    updated += 1;
                    // The element was removed, so the same index is now next.
                    continue;
                }
                RESULT_STOP_ONE => return 1,
                RESULT_STOP_ZERO => return 0,
                RESULT_STOP_MINUS_ONE => return -1,
                RESULT_RESTART if calc => {
                    updated = 0;
                    index = 0;
                    continue;
                }
                RESULT_DELETE => {
                    if calc {
                        updated += 1;
                        index += 1;
                        continue;
                    }
                }
                _ => {}
            }
            updated += 1;
            index += 1;
        }
        updated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_ordering_and_removal() {
        let mut chain = Chain::new();
        let a = chain.register_calc(1, 10);
        let b = chain.register_calc(2, 5);
        let c = chain.register_calc(3, 10);
        let order: Vec<u64> = chain.calc_list().iter().map(|e| e.owner).collect();
        assert_eq!(order, vec![2, 3, 1]);
        let mut seen = Vec::new();
        chain.run_calc(|e| {
            seen.push(e.owner);
            if e.owner == 1 {
                RESULT_UNREGISTER
            } else {
                RESULT_CONTINUE
            }
        });
        assert_eq!(seen, vec![2, 3, 1]);
        assert!(!chain.unregister(a.id));
        assert!(chain.unregister(b.id));
        assert!(chain.unregister(c.id));
    }

    #[test]
    fn disabled_elements_are_skipped() {
        let mut chain = Chain::new();
        let a = chain.register_calc(1, 0);
        let mut b = chain.register_calc(2, 1);
        b.set_enabled(false);
        let mut seen = 0;
        chain.run_calc(|e| {
            if e.owner == 1 {
                seen += 1;
            }
            RESULT_CONTINUE
        });
        assert_eq!(seen, 1);
        assert!(chain.unregister(a.id));
    }
}
