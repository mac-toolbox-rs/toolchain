//! The 68k loader: what the system runs once at startup. It moves the agent into the system heap,
//! prepares the PowerPC copy on a Power Macintosh, installs the driver `.RDbg` and says hello to
//! the host.

use crate::global::Global;
use crate::serial;
use crate::toolbox::{self as tb, Handle};

unsafe extern "C" {
    /// The start of the image (start-coderes.S).
    static __start: u8;
    /// The driver's header (driver.S): its first word, the flags, and the rest after it.
    static agent_driver: u16;
    /// The PowerPC agent_control's routine descriptor, or 0: driver.S calls it when it is set.
    static mut agent_native: u32;
    /// The Code Fragment Manager's GetMemFragment (driver.S).
    fn get_mem_fragment(
        addr: *const u8,
        length: i32,
        name: *const u8,
        flags: i32,
        connection: *mut u32,
        main_addr: *mut u32,
        error_name: *mut u8,
    ) -> i16;
}

/// This copy is the one in the system heap.
static INSTALLED: Global<bool> = Global::new(false);

/// A routine descriptor (Mixed Mode Manager): called as a 68k C function, it has the Mixed Mode
/// Manager call the PowerPC agent_control.
#[repr(C)]
struct RoutineDescriptor {
    trap: u16, // _MixedModeMagic
    version: u8,
    flags: u8,
    reserved1: u32,
    reserved2: u8,
    selector_info: u8,
    count: u16, // routines, less one
    proc_info: u32,
    reserved3: u8,
    isa: u8,
    routine_flags: u16,
    proc: Global<u32>, // the function's transition vector
    reserved4: u32,
    selector: u32,
}

static NATIVE_CALL: RoutineDescriptor = RoutineDescriptor {
    trap: 0xAAFE,
    version: 7,
    flags: 0,
    reserved1: 0,
    reserved2: 0,
    selector_info: 0,
    count: 0,
    proc_info: 0xF1, // C, on the stack: a long result, one long parameter
    reserved3: 0,
    isa: 1,                // PowerPC
    routine_flags: 0x0004, // run it as native code
    proc: Global::new(0),
    reserved4: 0,
    selector: 0,
};

/// Whether the PowerPC agent runs the calls (for 'H').
fn native() -> bool {
    // SAFETY: agent_native is a long word of driver.S, read by value.
    unsafe { agent_native != 0 }
}

/// On a Power Macintosh: prepares the PowerPC copy of the agent.
fn load_native() {
    const NAME: &[u8; 16] = b"\x0fRust Host Agent";
    // The Code Fragment Manager's trap is past the trap table of a Macintosh Plus or SE (ROM85),
    // where asking for it would mean another trap.
    // SAFETY: ROM85 is a word of low memory on every Mac.
    if unsafe { tb::low::<u16>(tb::ROM85) } & 0x4000 != 0 {
        return;
    }
    if tb::get_tool_trap_address(0xAA5A) == tb::get_tool_trap_address(0xA89F) {
        return;
    }
    // A 68k Mac can have a Code Fragment Manager too (CFM-68K).
    // SAFETY: Gestalt is there where the Code Fragment Manager is (System 7 and later).
    if unsafe { tb::gestalt(u32::from_be_bytes(*b"sysa")) } != Some(2) {
        return; // 2: PowerPC
    }
    let h: Handle = tb::get1_resource(u32::from_be_bytes(*b"PPCA"), 128);
    if h.is_null() {
        return;
    }
    // SAFETY: h is the resource's handle.
    let size = unsafe { tb::get_handle_size(h) };
    let copy = tb::new_ptr_sys(size);
    if copy.is_null() {
        return;
    }
    // SAFETY: the handle's block holds `size` bytes, and so does the new one; the resource is
    // not used after it is released.
    unsafe {
        tb::block_move(*h, copy, size);
        tb::release_resource(h);
    }
    let mut error_name = core::mem::MaybeUninit::<[u8; 256]>::uninit();
    let mut connection = 0;
    let mut entry = 0;
    // SAFETY: TheZone and SysZone are zone pointers of low memory; the fragment's data goes to
    // the system heap too, and TheZone is put back below.
    let saved_zone: u32 = unsafe {
        let zone = tb::low(tb::THE_ZONE);
        tb::set_low(tb::THE_ZONE, tb::low::<u32>(tb::SYS_ZONE));
        zone
    };
    // SAFETY: the fragment is the `size` bytes at `copy`, which stay; flags 5: a copy of its own
    // (kPrivateCFragCopy); the other arguments are where the answers go.
    let err = unsafe {
        get_mem_fragment(
            copy,
            size,
            NAME.as_ptr(),
            5,
            &mut connection,
            &mut entry,
            error_name.as_mut_ptr().cast(),
        )
    };
    if err == 0 && entry != 0 {
        NATIVE_CALL.proc.set(entry);
        // SAFETY: driver.S reads agent_native only in a call, which cannot come before the
        // driver is installed (below).
        unsafe { agent_native = &raw const NATIVE_CALL as usize as u32 };
    } else {
        // SAFETY: the block is not used (a 68k Mac with CFM-68K, most likely).
        unsafe { tb::dispose_ptr(copy) };
    }
    // SAFETY: as above.
    unsafe { tb::set_low(tb::THE_ZONE, saved_zone) };
}

/// Puts the driver in a free place of the unit table.
fn install_driver() -> bool {
    // SAFETY: UTableBase and UnitNtryCnt are low-memory globals: the unit table, a block of
    // UnitNtryCnt handles (null where free).
    let (table, count) =
        unsafe { (tb::low::<*const Handle>(tb::UTABLE_BASE), tb::low::<i16>(tb::UNIT_NTRY_CNT)) };
    let mut unit = count - 1;
    // SAFETY: the units counted are in the table.
    while unit >= 12 && unsafe { !(*table.add(unit as usize)).is_null() } {
        unit -= 1;
    }
    if unit < 12 {
        return false;
    }
    let driver = (&raw const agent_driver).cast::<u8>();
    // SAFETY: the driver's header is in this block, which stays in the system heap.
    if unsafe { tb::drvr_install(driver, !unit) } != 0 {
        return false;
    }
    // SAFETY: the unit table may have moved; the unit's entry is a handle to the device control
    // entry that _DrvrInstall made.
    unsafe {
        let table = tb::low::<*const Handle>(tb::UTABLE_BASE);
        let entry = *table.add(unit as usize);
        if entry.is_null() {
            return false;
        }
        let dce = *entry;
        *(dce as *mut *const u8) = driver; // dCtlDriver: a pointer (not dRAMBased)
        *(dce.add(4) as *mut u16) = agent_driver; // dCtlFlags
    }
    true
}

/// The system calls this once at startup, in the resource (start-coderes.S jumps here). It copies
/// the image to a block in the system heap that stays, and calls the copy (whose start code
/// relocates it), which installs the driver.
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    if !INSTALLED.get() {
        let h = tb::get1_resource(u32::from_be_bytes(*b"INIT"), 128);
        if h.is_null() {
            return 0;
        }
        // SAFETY: h is this resource's handle.
        let size = unsafe { tb::get_handle_size(h) };
        let copy = tb::new_ptr_sys(size);
        if copy.is_null() {
            return 0;
        }
        INSTALLED.set(true);
        // SAFETY: the image is the resource, `size` bytes from __start; the copy is as big.
        unsafe { tb::block_move(&raw const __start, copy, size) };
        INSTALLED.set(false);
        // SAFETY: the copy is the image, whose first byte is start-coderes.S's __start.
        let start: extern "C" fn() -> i32 = unsafe { core::mem::transmute(copy) };
        start();
        return 0;
    }
    serial::init();
    load_native();
    if install_driver() {
        serial::send(b'H', &[crate::VERSION, if native() { 2 } else { 1 }], &[]);
    }
    0
}
