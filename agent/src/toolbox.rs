//! The few Toolbox and Operating System traps that the 68k loader uses, and the low-memory
//! globals it reads. Each is the trap as Inside Macintosh gives it: registers for the Operating
//! System's, the stack for the Toolbox's (Pascal). The traps may change d0-d2 and a0-a1.

use core::arch::asm;

pub type Handle = *mut *mut u8;

/// Low-memory globals.
pub const THE_ZONE: usize = 0x118;
pub const SYS_ZONE: usize = 0x2A6;
pub const UTABLE_BASE: usize = 0x11C;
pub const UNIT_NTRY_CNT: usize = 0x1D2;
pub const ROM85: usize = 0x28E;
pub const CPU_FLAG: usize = 0x12F;

/// Reads a low-memory global.
///
/// # Safety
/// `addr` is a global of type T that this Mac has.
#[inline(always)]
pub unsafe fn low<T: Copy>(addr: usize) -> T {
    // SAFETY: the caller names a global that is there.
    unsafe { core::ptr::read_volatile(addr as *const T) }
}

/// Writes a low-memory global.
///
/// # Safety
/// As for [`low`], and the value must be one the system accepts there.
#[inline(always)]
pub unsafe fn set_low<T: Copy>(addr: usize, value: T) {
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(addr as *mut T, value) }
}

/// _Get1Resource (Toolbox, 0xA81F): a resource of the current resource file, or null.
pub fn get1_resource(kind: u32, id: i16) -> Handle {
    let h: u32;
    // SAFETY: the trap takes the result space and two arguments on the stack and leaves the
    // result; the Resource Manager is there whenever an INIT runs.
    unsafe {
        asm!(
            "clr.l -(%sp)",
            "move.l {t}, -(%sp)",
            "move.w {i}, -(%sp)",
            ".short 0xA81F",
            "move.l (%sp)+, %d0",
            t = in(reg_data) kind,
            i = in(reg_data) id,
            lateout("d0") h,
            lateout("d1") _, lateout("d2") _, lateout("a0") _, lateout("a1") _,
        );
    }
    h as usize as Handle
}

/// _ReleaseResource (Toolbox, 0xA9A3).
///
/// # Safety
/// `h` is a resource handle, not used after this.
pub unsafe fn release_resource(h: Handle) {
    // SAFETY: one argument on the stack, which the trap takes off; the caller's handle.
    unsafe {
        asm!(
            "move.l {h}, -(%sp)",
            ".short 0xA9A3",
            h = in(reg_data) h as usize as u32,
            lateout("d0") _, lateout("d1") _, lateout("d2") _, lateout("a0") _, lateout("a1") _,
        );
    }
}

/// _GetHandleSize (OS, 0xA025): the block's size (an error is negative).
///
/// # Safety
/// `h` is a handle.
pub unsafe fn get_handle_size(h: Handle) -> i32 {
    let size: i32;
    // SAFETY: the handle in a0, the size in d0.
    unsafe {
        asm!(
            ".short 0xA025",
            inout("a0") h as usize as u32 => _,
            lateout("d0") size,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    size
}

/// _NewPtrSys (OS, 0xA51E): a nonrelocatable block in the system heap, or null.
pub fn new_ptr_sys(size: i32) -> *mut u8 {
    let p: u32;
    // SAFETY: the size in d0, the block in a0; the Memory Manager is always there.
    unsafe {
        asm!(
            ".short 0xA51E",
            inout("d0") size as u32 => _,
            lateout("a0") p,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    p as usize as *mut u8
}

/// _DisposePtr (OS, 0xA01F).
///
/// # Safety
/// `p` came from [`new_ptr_sys`] and is not used after this.
pub unsafe fn dispose_ptr(p: *mut u8) {
    // SAFETY: the block in a0.
    unsafe {
        asm!(
            ".short 0xA01F",
            inout("a0") p as usize as u32 => _,
            lateout("d0") _, lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
}

/// _BlockMove (OS, 0xA02E).
///
/// # Safety
/// `n` bytes at `src` are readable and at `dst` writable.
pub unsafe fn block_move(src: *const u8, dst: *mut u8, n: i32) {
    // SAFETY: source in a0, destination in a1, count in d0.
    unsafe {
        asm!(
            ".short 0xA02E",
            inout("a0") src as usize as u32 => _,
            inout("a1") dst as usize as u32 => _,
            inout("d0") n as u32 => _,
            lateout("d1") _, lateout("d2") _,
        );
    }
}

/// _GetToolTrapAddress (0xA746): where a Toolbox trap's code is.
pub fn get_tool_trap_address(trap: u16) -> u32 {
    let addr: u32;
    // SAFETY: the trap number in d0, the address in a0; it is in every ROM.
    unsafe {
        asm!(
            ".short 0xA746",
            inout("d0") trap as u32 => _,
            lateout("a0") addr,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    addr
}

/// _GetOSTrapAddress (0xA346): where an Operating System trap's code is.
pub fn get_os_trap_address(trap: u16) -> u32 {
    let addr: u32;
    // SAFETY: the trap number in d0, the address in a0; it is in every ROM since the Plus's.
    unsafe {
        asm!(
            ".short 0xA346",
            inout("d0") trap as u32 => _,
            lateout("a0") addr,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    addr
}

/// Makes the processor's instruction cache see code that was just written (a breakpoint): a
/// 68020 or 68030 would run what its instruction cache holds, and a 68040 too what its data
/// cache has not yet written back. _FlushCodeCache (0xA0BD, System 7) where it is implemented,
/// else _HWPriv's FlushInstructionCache (0xA198, selector 1); on a Power Macintosh's emulator
/// either also drops the code it has translated. Nothing on a 68000 or 68010, which have no
/// cache, or on a 64K ROM.
pub fn flush_code_cache() {
    // SAFETY: ROM85 is a word of low memory on every Mac; CPUFlag a byte of it from the 128K
    // ROM on (and ROM85's high bit says 64K ROM).
    if unsafe { low::<i16>(ROM85) } < 0 || unsafe { low::<u8>(CPU_FLAG) } < 2 {
        return;
    }
    let unimplemented = get_tool_trap_address(0xA89F);
    if get_os_trap_address(0xA0BD) != unimplemented {
        // SAFETY: _FlushCodeCache is implemented (above); it takes nothing.
        unsafe {
            asm!(
                ".short 0xA0BD",
                lateout("d0") _, lateout("d1") _, lateout("d2") _, lateout("a0") _, lateout("a1") _,
            );
        }
    } else if get_os_trap_address(0xA198) != unimplemented {
        // SAFETY: _HWPriv is implemented (above); selector 1 in d0, the result in d0.
        unsafe {
            asm!(
                ".short 0xA198",
                inout("d0") 1u32 => _,
                lateout("d1") _, lateout("d2") _, lateout("a0") _, lateout("a1") _,
            );
        }
    }
}

/// _Gestalt (OS, 0xA1AD): the answer for a selector, or None.
///
/// # Safety
/// Gestalt must be there (System 6.0.4 and later): before, the trap is another one or none.
pub unsafe fn gestalt(selector: u32) -> Option<u32> {
    let err: u32;
    let response: u32;
    // SAFETY: the caller made sure that the trap is Gestalt; the selector in d0, the error in d0
    // and the answer in a0.
    unsafe {
        asm!(
            ".short 0xA1AD",
            inout("d0") selector => err,
            lateout("a0") response,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    if err as u16 == 0 { Some(response) } else { None }
}

/// _DrvrInstall (OS, 0xA03D): makes the device control entry for a unit number (given as its
/// reference number, `!unit`). Gives the error.
///
/// # Safety
/// `driver` is a driver's header that stays where it is.
pub unsafe fn drvr_install(driver: *const u8, ref_num: i16) -> i16 {
    let err: u32;
    // SAFETY: the driver in a0 and the reference number in d0; the error in d0.
    unsafe {
        asm!(
            ".short 0xA03D",
            inout("a0") driver as usize as u32 => _,
            inout("d0") ref_num as i32 as u32 => err,
            lateout("d1") _, lateout("d2") _, lateout("a1") _,
        );
    }
    err as i16
}
