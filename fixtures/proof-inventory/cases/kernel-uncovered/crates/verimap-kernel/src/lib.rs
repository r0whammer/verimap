//! Fixture kernel for scripts/proof_inventory_test.py (not compiled).

pub enum Error {
    Range,
    Exhausted,
}

#[derive(Clone, Copy)]
pub struct Gauge {
    v: u16,
}

impl Gauge {
    pub fn new(v: u16) -> Result<Gauge, Error> {
        if v <= 100 { Ok(Gauge { v }) } else { Err(Error::Range) }
    }

    pub fn value(self) -> u16 {
        self.v
    }

    fn private_helper(self) -> u16 {
        self.v
    }
}

impl Default for Gauge {
    // A trait method is not an inherent public function.
    fn default() -> Gauge {
        Gauge { v: 0 }
    }
}

pub fn step(last: u64) -> Result<u64, Error> {
    if last < u64::MAX { Ok(last + 1) } else { Err(Error::Exhausted) }
}

pub fn apply(state: u64, next: u64) -> u64 {
    if next > state { next } else { state }
}

pub fn reset(state: u64) -> u64 {
    state
}

#[cfg(test)]
mod tests {
    pub fn not_counted() {}
}
