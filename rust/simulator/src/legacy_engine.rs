//! Device-data compatibility for the simulator image verified by `platform::Engine`.
use crate::{platform::Engine, Backend, Result};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_TIMEOUT},
    System::{
        Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory},
        Memory::{
            VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, PAGE_GUARD,
            PAGE_READWRITE, PAGE_WRITECOPY,
        },
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_OPERATION, PROCESS_VM_READ,
            PROCESS_VM_WRITE,
        },
    },
};

// Register table used by this exact FX Simulator2 engine. It is not part of the MCP API.
const TABLE_POINTER: usize = 0x51dfac;
const ENGINE_IMAGE_BASE: usize = 0x0040_0000;
// 1.620 FXSimRun2: ordinary D ends at 0x5e80. A 192-word gap precedes
// the special D bank, verified against a BMOV mirror inside the virtual CPU.
const SPECIAL_D: usize = 0x6000;
const TABLE_END: usize = SPECIAL_D + 512 * 2;

#[derive(Debug, PartialEq, Eq)]
enum Slot {
    Bit { offset: usize, mask: u16 },
    Word(usize),
    Counter32(usize),
}

fn slot(device: &str) -> Result<Slot> {
    let split = device
        .find(|c: char| c.is_ascii_digit())
        .ok_or("无效的本地 FX 模拟器软元件")?;
    let (family, digits) = device.split_at(split);
    let radix = if matches!(family, "X" | "Y") { 8 } else { 10 };
    let index =
        usize::from_str_radix(digits, radix).map_err(|_| "无效的本地 FX 模拟器软元件编号")?;
    let bit = |base, bit: usize| Slot::Bit {
        offset: base + bit / 16 * 2,
        mask: 1 << (bit % 16),
    };
    match family {
        "X" if index < 256 => Ok(bit(0, index)),
        "Y" if index < 256 => Ok(bit(0x20, index)),
        "M" if index < 7680 => Ok(bit(0x60, index)),
        "M" if (8000..8512).contains(&index) => Ok(bit(0x7e0, index - 8000)),
        "S" if index < 4096 => Ok(bit(0x860, index)),
        "T" | "TS" if index < 512 => Ok(bit(0xa80, index)),
        "TN" if index < 512 => Ok(Slot::Word(0xb40 + 2 * index)),
        "C" | "CS" if index < 256 => Ok(bit(0x1600, index)),
        "CN" if index < 200 => Ok(Slot::Word(0x1640 + 2 * index)),
        "CN" if index < 256 => Ok(Slot::Counter32(0x17d0 + 4 * (index - 200))),
        "D" if index < 8000 => Ok(Slot::Word(0x2000 + 2 * index)),
        "D" if index < 8512 => Ok(Slot::Word(SPECIAL_D + 2 * (index - 8000))),
        _ => Err("超出已核验版本的虚拟软元件范围".into()),
    }
}

pub(crate) struct Legacy {
    engine: Engine,
    process: OwnedHandle,
    base: usize,
    allocation: usize,
    writable: bool,
}

impl Legacy {
    pub(crate) fn connect(engine: Engine, writable: bool) -> Result<Self> {
        if engine.mx {
            return Err("MX 会话禁止使用内置设备表".into());
        }
        engine.check()?;
        let read_rights = PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_VM_READ;
        let rights = if writable {
            read_rights | PROCESS_VM_WRITE | PROCESS_VM_OPERATION
        } else {
            read_rights
        };
        let handle = unsafe { OpenProcess(rights, 0, engine.pid) };
        if handle.is_null() {
            return Err(format!(
                "打开虚拟 CPU 设备数据失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        // OpenProcess returned a valid handle owned by this worker.
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) } == 0
            || Path::new(&OsString::from_wide(&path[..len as usize])) != engine.path
        {
            return Err("本地 FX 虚拟 CPU 进程身份已变化".into());
        }
        engine.check()?;
        let mut connection = Self {
            engine,
            process,
            base: 0,
            allocation: 0,
            writable,
        };
        let pointer_page = connection.query_page(TABLE_POINTER)?;
        if pointer_page.Type != MEM_IMAGE
            || pointer_page.AllocationBase as usize != ENGINE_IMAGE_BASE
        {
            return Err("本地 FX 模拟器映像基址与已核验版本不符".into());
        }
        let base = connection.current_base()?;
        if !(0x10000..=0x80000000 - TABLE_END).contains(&base) {
            return Err("本地 FX 模拟器软元件数据尚未就绪".into());
        }
        connection.allocation = connection.data_allocation(base, TABLE_END)?;
        connection.base = base;
        Ok(connection)
    }

    pub(crate) fn engine(&self) -> &Engine {
        &self.engine
    }

    fn handle(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    fn query_page(&self, address: usize) -> Result<MEMORY_BASIC_INFORMATION> {
        let mut page = unsafe { std::mem::zeroed() };
        let filled = unsafe {
            VirtualQueryEx(
                self.handle(),
                address as *const _,
                &mut page,
                std::mem::size_of_val(&page),
            )
        };
        if filled == 0 {
            return Err("无法核对本地 FX 模拟器的数据页".into());
        }
        Ok(page)
    }

    fn data_allocation(&self, address: usize, size: usize) -> Result<usize> {
        let limit = address.checked_add(size).ok_or("虚拟软元件地址溢出")?;
        let mut current = address;
        let mut allocation = None;
        while current < limit {
            let page = self.query_page(current)?;
            let start = page.BaseAddress as usize;
            let owner = page.AllocationBase as usize;
            let end = start
                .checked_add(page.RegionSize)
                .ok_or("虚拟数据页范围无效")?;
            if start > current
                || current >= end
                || owner == 0
                || page.State != MEM_COMMIT
                || page.Protect & PAGE_GUARD != 0
                || !matches!(page.Protect & 0xff, PAGE_READWRITE | PAGE_WRITECOPY)
                || allocation.is_some_and(|previous| previous != owner)
            {
                return Err("虚拟软元件表不在同一组可写且不可执行的数据页".into());
            }
            allocation = Some(owner);
            current = end;
        }
        allocation.ok_or_else(|| "虚拟软元件表没有可验证的数据页".into())
    }

    fn copy_region<const N: usize>(&self, address: usize) -> Result<[u8; N]> {
        let mut bytes = [0u8; N];
        let mut read = 0;
        let ok = unsafe {
            ReadProcessMemory(
                self.handle(),
                address as *const _,
                bytes.as_mut_ptr().cast(),
                N,
                &mut read,
            )
        };
        if ok == 0 || read != N {
            return Err("本地 FX 模拟器软元件读取失败".into());
        }
        Ok(bytes)
    }

    fn current_base(&self) -> Result<usize> {
        if unsafe { WaitForSingleObject(self.handle(), 0) } != WAIT_TIMEOUT {
            return Err("已绑定的本地 FX 虚拟 CPU 已结束".into());
        }
        Ok(u32::from_le_bytes(self.copy_region(TABLE_POINTER)?) as usize)
    }

    fn checked_base(&self) -> Result<usize> {
        if self.current_base()? != self.base {
            return Err("本地 FX 模拟器软元件数据区已变化".into());
        }
        Ok(self.base)
    }
}

impl Backend for Legacy {
    fn pid(&self) -> u32 {
        self.engine.pid
    }

    fn ensure_instance(&self) -> Result<()> {
        self.engine.check()?;
        self.checked_base().map(|_| ())
    }

    fn read(&mut self, device: &str) -> Result<i32> {
        let base = self.checked_base()?;
        match slot(device)? {
            Slot::Bit { offset, mask } => {
                let word = u16::from_le_bytes(self.copy_region(base + offset)?);
                Ok(i32::from(word & mask != 0))
            }
            Slot::Word(offset) => Ok(i32::from(u16::from_le_bytes(
                self.copy_region(base + offset)?,
            ))),
            Slot::Counter32(offset) => Ok(i32::from_le_bytes(self.copy_region(base + offset)?)),
        }
    }

    fn read_pair(&mut self, low: &str, high: &str) -> Result<i32> {
        // Avoid separate system reads when the two halves are changing.
        match (slot(low)?, slot(high)?) {
            (Slot::Word(lo), Slot::Word(hi))
                if low.starts_with('D') && high.starts_with('D') && hi == lo + 2 =>
            {
                let base = self.checked_base()?;
                Ok(i32::from_le_bytes(self.copy_region(base + lo)?))
            }
            _ => Err("双字读取需要同一区域连续两个 D 寄存器".into()),
        }
    }
    fn input(&mut self, device: &str, value: i32) -> Result<()> {
        if !self.writable || !device.starts_with('X') || !matches!(value, 0 | 1) {
            return Err("只允许向已授权的本地虚拟 X 输入写入 0 或 1".into());
        }
        let Slot::Bit { offset, mask } = slot(device)? else {
            return Err("该虚拟输入地址无效".into());
        };
        self.ensure_instance()?;
        let address = self.checked_base()? + offset;
        let old_word = u16::from_le_bytes(self.copy_region(address)?);
        let new_word = if value == 1 {
            old_word | mask
        } else {
            old_word & !mask
        };
        if old_word != new_word {
            let bytes = new_word.to_le_bytes();
            let mut written = 0;
            self.checked_base()?;
            if self.data_allocation(address, bytes.len())? != self.allocation {
                return Err("虚拟输入数据页的归属已变化".into());
            }
            let ok = unsafe {
                WriteProcessMemory(
                    self.handle(),
                    address as *const _,
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    &mut written,
                )
            };
            if ok == 0 || written != bytes.len() {
                return Err("本地 FX 模拟器写入虚拟输入失败".into());
            }
        }
        self.ensure_instance()?;
        if self.read(device)? != value {
            return Err("本地 FX 模拟器虚拟输入读回不一致".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_fx_address_boundaries() {
        assert_eq!(
            slot("X377").unwrap(),
            Slot::Bit {
                offset: 30,
                mask: 1 << 15
            }
        );
        assert_eq!(
            slot("M8000").unwrap(),
            Slot::Bit {
                offset: 0x7e0,
                mask: 1
            }
        );
        assert_eq!(slot("CN255").unwrap(), Slot::Counter32(0x17d0 + 55 * 4));
        assert_eq!(slot("D7999").unwrap(), Slot::Word(0x5e7e));
        assert_eq!(slot("D8000").unwrap(), Slot::Word(SPECIAL_D));
        assert_eq!(slot("D8340").unwrap(), Slot::Word(SPECIAL_D + 680));
        assert_eq!(slot("D8511").unwrap(), Slot::Word(TABLE_END - 2));
        for invalid in [
            "X400", "X8", "M7680", "M8512", "D8512", "CN256", "0x51dfac", "X0.0",
        ] {
            assert!(slot(invalid).is_err(), "{invalid}");
        }
    }
}
