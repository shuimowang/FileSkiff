//! Fixed size, local-only messages. No paths, filenames or unredacted record IDs.
pub const PIPE: &str = r"\\.\pipe\FileSkiff.Index.Planner.v1";
pub const SLOTS: usize = 1 << 20;
// FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE.
pub const CLIENT_ACCESS: u32 = 0x0010_0083;
pub const MAGIC: [u8; 4] = *b"FSI1";
pub const HEADER: usize = 20;

pub fn slot(id: u64) -> usize {
    (id.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 44) as usize
}

#[cfg(test)]
mod tests {
    #[test]
    fn slot_range() {
        for key in [0, 15, 20, u64::MAX] {
            assert!(super::slot(key) < super::SLOTS);
        }
    }
}
