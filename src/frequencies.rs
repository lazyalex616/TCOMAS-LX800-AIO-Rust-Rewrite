//! Read-only Windows power-state and firmware measurements. No vendor DLLs,
//! WMI calls, persistent firmware records or external helper processes.
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::System::{
    Power::{CallNtPowerInformation, ProcessorInformation, PROCESSOR_POWER_INFORMATION},
    SystemInformation::{GetSystemFirmwareTable, RSMB},
    Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS},
};

/// Rounded mean of Windows' CurrentMhz across active logical processors.
/// This is a power-state value. CPPC/turbo frequencies may vary independently.
pub fn cpu_mhz() -> Option<u32> {
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    if !(1..=4096).contains(&count) {
        return None;
    }
    let mut readings = vec![PROCESSOR_POWER_INFORMATION::default(); count as usize];
    let bytes = count.checked_mul(size_of::<PROCESSOR_POWER_INFORMATION>() as u32)?;
    // SAFETY: this read-only class has no input and returns one fixed record
    // per logical processor. A topology change or short buffer fails closed.
    let status = unsafe {
        CallNtPowerInformation(
            ProcessorInformation,
            null(),
            0,
            readings.as_mut_ptr().cast(),
            bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let mut sum = 0u64;
    for cpu in &readings {
        if !(1..=30_000).contains(&cpu.CurrentMhz) {
            return None;
        }
        sum += u64::from(cpu.CurrentMhz);
    }
    let n = u64::from(count);
    Some(((sum + n / 2) / n) as u32)
}

/// Configured physical memory transfer rate in MT/s. Firmware data is static
/// for this boot, so keep just the scalar result, never the raw SMBIOS table.
pub fn ram_rate() -> Option<u32> {
    static VALUE: OnceLock<Option<u32>> = OnceLock::new();
    *VALUE.get_or_init(read_memory_rate)
}
fn read_memory_rate() -> Option<u32> {
    let bytes = unsafe { GetSystemFirmwareTable(RSMB, 0, null_mut(), 0) };
    if !(8..=16 * 1024 * 1024).contains(&bytes) {
        return None;
    }
    let mut raw = vec![0; bytes as usize];
    if unsafe { GetSystemFirmwareTable(RSMB, 0, raw.as_mut_ptr(), bytes) } != bytes {
        return None;
    }
    // RawSMBIOSData begins with four version fields and a length.
    let length = dword(&raw, 4)? as usize;
    parse_memory(raw.get(8..)?.get(..length)?)
}

fn word(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}
fn dword(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn records(mut data: &[u8], mut visit: impl FnMut(&[u8]) -> Option<()>) -> Option<()> {
    while !data.is_empty() {
        let length = usize::from(*data.get(1)?);
        if length < 4 {
            return None;
        }
        let fields = data.get(..length)?;
        let tail = data.get(length..)?;
        // Skip the optional strings without extracting any identifiers.
        let terminator = tail.windows(2).position(|p| p == [0, 0])?;
        data = tail.get(terminator + 2..)?;
        if fields[0] == 127 {
            break;
        }
        visit(fields)?;
    }
    Some(())
}

fn parse_memory(table: &[u8]) -> Option<u32> {
    // Type 16 Use=03 is a system memory array. Ignore display memory, caches,
    // and any other arrays. Do not assume Type 16 precedes its Type 17 devices.
    let mut arrays = Vec::new();
    records(table, |item| {
        if item[0] == 16 && *item.get(5)? == 3 {
            arrays.push(word(item, 2)?);
        }
        Some(())
    })?;
    let mut rate = None;
    records(table, |item| {
        if item[0] != 17 || !arrays.contains(&word(item, 4)?) {
            return Some(());
        }
        match word(item, 0x0c)? {
            0 => return Some(()), // empty DIMM slot
            0xffff => return None,
            0x7fff if dword(item, 0x1c)? & 0x7fff_ffff == 0 => return None,
            _ => {}
        }
        // DMTF DSP0134, Type 17: 20h is Configured Memory Speed.
        // Only FFFFh delegates to Extended Configured Memory Speed (58h).
        // 15h/54h hold maximum capability and must not be substituted.
        let speed = match word(item, 0x20)? {
            0 => return None,
            0xffff => {
                let extended = dword(item, 0x58)?;
                if !(0xffff..=0x7fff_ffff).contains(&extended) {
                    return None;
                }
                extended
            }
            n => u32::from(n),
        };
        if rate.is_some_and(|old| old != speed) {
            return None;
        }
        rate = Some(speed);
        Some(())
    })?;
    rate
}

#[cfg(test)]
mod tests {
    use super::*;
    fn array() -> Vec<u8> {
        vec![16, 6, 7, 0, 3, 3, 0, 0]
    }
    fn dimm(rate: u16, extended: u32) -> Vec<u8> {
        let mut r = vec![0; 0x5c + 2];
        r[..6].copy_from_slice(&[17, 0x5c, 42, 0, 7, 0]);
        r[0x0c..0x0e].copy_from_slice(&16384u16.to_le_bytes());
        r[0x15..0x17].copy_from_slice(&5600u16.to_le_bytes());
        r[0x20..0x22].copy_from_slice(&rate.to_le_bytes());
        r[0x58..0x5c].copy_from_slice(&extended.to_le_bytes());
        r
    }
    #[test]
    fn configured_including_extended() {
        assert_eq!(parse_memory(&[array(), dimm(6000, 0)].concat()), Some(6000));
        assert_eq!(
            parse_memory(&[dimm(0xffff, 80000), array()].concat()),
            Some(80000)
        );
        assert_eq!(parse_memory(&[array(), dimm(0xffff, 0)].concat()), None);
        assert_eq!(
            parse_memory(&[array(), dimm(0xffff, 0x8000_0001)].concat()),
            None
        );
        assert_eq!(parse_memory(&[array(), dimm(0, 0)].concat()), None);
    }
    #[test]
    fn ignores_empty_and_non_system_slots() {
        let mut empty = dimm(0, 0);
        empty[0x0c..0x0e].fill(0);
        let mut video = dimm(9000, 0);
        video[4] = 8;
        assert_eq!(
            parse_memory(&[array(), empty, video, dimm(6000, 0)].concat()),
            Some(6000)
        );
        assert_eq!(
            parse_memory(&[array(), dimm(6000, 0), dimm(4800, 0)].concat()),
            None
        );
    }
    #[test]
    fn malformed_and_truncated() {
        let all = [array(), dimm(6000, 0)].concat();
        for end in 0..all.len() {
            assert_eq!(parse_memory(&all[..end]), None);
        }
        assert_eq!(parse_memory(&[17, 0, 0, 0]), None);
        assert_eq!(parse_memory(&[17, 255, 1, 2, 3]), None);
    }
    #[test]
    fn live_queries() {
        eprintln!("CPU MHz {:?}, RAM MT/s {:?}", cpu_mhz(), ram_rate());
    }
}
