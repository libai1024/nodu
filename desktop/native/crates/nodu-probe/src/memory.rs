// SPDX-License-Identifier: MIT
//! Target address ranges supplied by the caller (chip RAM, Flash, extra readable areas).

/// A half-open target address range `[start, start + size)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Region {
    pub start: u32,
    pub size: u32,
}

impl Region {
    pub const fn new(start: u32, size: u32) -> Self {
        Self { start, size }
    }

    pub fn end(&self) -> u64 {
        u64::from(self.start) + u64::from(self.size)
    }

    pub fn contains(&self, address: u64) -> bool {
        address >= u64::from(self.start) && address < self.end()
    }
}

/// True when `[address, address + len)` is covered by `regions` (adjacent regions join).
pub fn covers(regions: &[Region], address: u64, len: u64) -> bool {
    let Some(end) = address.checked_add(len) else {
        return false;
    };
    if len == 0 {
        return regions
            .iter()
            .any(|r| r.contains(address) || r.end() == address);
    }
    let mut cursor = address;
    while cursor < end {
        match regions
            .iter()
            .filter(|r| r.contains(cursor))
            .map(Region::end)
            .max()
        {
            Some(next) => cursor = next,
            None => return false,
        }
    }
    true
}

/// Which target memory the session may read and write.
///
/// Writes are limited to `ram`. Reads are limited to `ram`, `flash` and
/// `readable`; peripheral registers stay unreadable unless the caller adds
/// them, because reading some (for example a UART data register) has side effects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryMap {
    pub ram: Vec<Region>,
    pub flash: Vec<Region>,
    pub readable: Vec<Region>,
}

impl MemoryMap {
    pub fn new(ram: Region, flash: Region) -> Self {
        Self {
            ram: vec![ram],
            flash: vec![flash],
            readable: Vec::new(),
        }
    }

    /// STM32 layout: Flash at `0x0800_0000`, SRAM at `0x2000_0000`.
    pub fn stm32(flash_bytes: u32, ram_bytes: u32) -> Self {
        Self::new(
            Region::new(0x2000_0000, ram_bytes),
            Region::new(0x0800_0000, flash_bytes),
        )
    }

    #[must_use]
    pub fn with_readable(mut self, region: Region) -> Self {
        self.readable.push(region);
        self
    }

    pub fn in_ram(&self, address: u64, len: u64) -> bool {
        covers(&self.ram, address, len)
    }

    pub fn in_flash(&self, address: u64, len: u64) -> bool {
        covers(&self.flash, address, len)
    }

    pub fn can_read(&self, address: u64, len: u64) -> bool {
        let all: Vec<Region> = self
            .ram
            .iter()
            .chain(&self.flash)
            .chain(&self.readable)
            .copied()
            .collect();
        covers(&all, address, len)
    }
}
