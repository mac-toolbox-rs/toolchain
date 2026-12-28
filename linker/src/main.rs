//! rustc's linker for the classic Mac OS targets, as a toolchain bundles it.
//!
//! rustc calls this as it would call `ld`, under the name its target gives:
//!
//! ```text
//! pef-ld    powerpc-apple-macos9   XCOFF objects to a PEF application
//! code-ld   m68k-apple-macos       ELF objects to a CODE resource
//! ```
//!
//! (`mac-link ppc|68k <ld arguments>` does the same under any name.) It links with lld's
//! classic Mac OS linkers (`mac-link/lld` beside this program, as `-flavor pef` or
//! `-flavor maccode`), and does what those leave to a toolchain:
//!
//! * it picks the start code and, for a program that uses std, the C library, from
//!   `<sysroot>/lib/rustlib/<target>/lib/self-contained`;
//! * it gives the linker archives that hold objects only (an rlib also holds metadata);
//! * it adds the resources that the `mac-toolbox-rsrc` macros defined, which are records in
//!   the section `.mac_rsrc` of the objects;
//! * it writes `<output>` (a Mac file with both forks on macOS, the data fork alone
//!   elsewhere) and `<output>.bin` (MacBinary), without cargo's hash in the name;
//! * it has the linker write the debug file beside the `.bin` file: `<output>.xcoff` for
//!   PowerPC, `<output>.elf` for 68k. That file holds the program's sections, its symbols
//!   and the objects' debug information (DWARF), in the format of the objects, for a
//!   debugger on this computer (gdb). The program itself holds none of that, and is the
//!   same with and without the file.
//!
//! Options, each given to rustc as `-C link-arg=...`:
//!
//! ```text
//! --mac-name=NAME      the application's name (default: the output's name)
//! --mac-creator=CCCC   its creator code (default ????)
//! --mac-type=TTTT      its file type (default APPL)
//! --mac-size=KB        its memory partition in KiB, the SIZE resource's preferred size
//!                      (default: the linker's, 1024 on 68k and 2048 on PowerPC)
//! --mac-min-size=KB    the SIZE resource's minimum size (default: --mac-size)
//! --mac-high-level-events=0  the program takes no Apple events: the Finder sends it no "open
//!                      documents" and "quit". The linkers' SIZE resource says that it does;
//!                      1 says so in a SIZE resource of the program's own too
//! --mac-stack=BYTES    the main thread's stack (programs that use std; on PowerPC any
//!                      program, through the cfrg). Default 64 KiB, less when the partition
//!                      is small; at least 16384. A K or M suffix counts KiB or MiB.
//! --mac-stack-paint    fill the stacks with a pattern at their start, so that the C
//!                      library's __mac_stack_peak measures them
//! ```
//!
//! The C library's memory plan (its macmem.h; programs that use std only):
//!
//! ```text
//! --mac-pool=KB          the pool that malloc (Rust's allocator) serves every thread from
//! --mac-pool-min=KB      the least pool the program runs with
//! --mac-toolbox=KB       the application heap kept for the Toolbox
//! --mac-threads=N        threads made at start-up
//! --mac-thread-stack=KB  their stacks
//! --mac-proxies=N        Thread Manager proxies made at start-up (PowerPC MP only)
//! --mac-overflow-max=KB  the most temporary memory taken past the pool
//! --mac-mem-flags=LIST   comma-separated: pool-fixed, no-overflow, strict-threads,
//!                        no-alert, report
//! ```
//!
//! Sizes are KiB, or MiB with an M suffix. Any of them, or a declaration in the program
//! (`mac_memory!` of mac-toolbox-base), declares the program's memory: the linker resolves
//! the plan, writes it into the program's `__mac_memory_config` and computes the SIZE
//! resource from it (unless --mac-size is given). They go to the linker as --pool,
//! --pool-min, --toolbox, --threads, --thread-stack, --proxies, --overflow-max and
//! --mem-flags (KiB and counts), the options of lld's pef and maccode flavours and of the
//! SDK's peflink.py and codelink.py. A SIZE resource that the program defines itself
//! replaces the linker's; for a program that uses std its sizes go to the linker too
//! (--program-size PREF,MIN in KiB), so that the plan records them.
//!
//! The environment sets the same for every program of a build: MAC_SIZE, MAC_MIN_SIZE,
//! MAC_STACK and MAC_STACK_PAINT=1, and MAC_POOL, MAC_POOL_MIN, MAC_TOOLBOX, MAC_THREADS,
//! MAC_THREAD_STACK, MAC_PROXIES, MAC_OVERFLOW_MAX and MAC_MEM_FLAGS. An option on the link
//! line wins; MAC_STACK, MAC_STACK_PAINT and the memory plan's variables are left out, with a
//! warning, for programs they cannot apply to. Other variables:
//!
//! ```text
//! MAC_LIBC_CONSOLE=file  leave the console window (libmacconsole.a) out of a std program:
//!                        its output goes to a file instead
//! MAC_CLIB=DIR           another C library (DIR/ppc, DIR/m68k) in place of the toolchain's
//! MAC_CLIB_ANY=1         link with a C library that lacks what std needs
//! MAC_UNWIND=DIR         another libunwind.a (DIR/ppc, DIR/m68k), for panic=unwind
//! MAC_PEF_LD, MAC_CODE_LD   another linker in place of mac-link/lld: lld, or the SDK's
//!                        peflink.py and codelink.py (a name that ends in .py, run with
//!                        python3 as mac_link.py runs them: no --verbose, no --imports, no
//!                        debug file)
//! MAC_DEBUG_FILE=0       do not write the debug file (see below)
//! MAC_LINK_VERBOSE=1     print rustc's arguments and the linker's command line
//! MAC_LINK_SUMMARY=1     print what was linked
//! SOURCE_DATE_EPOCH      the dates in the .bin file (default: now)
//! ```
//!
//! When two crates define the same resource type and ID, the one earlier on the link line
//! wins (the program's own come first), with a warning if the data differs.
//!
//! This is a port of `tools/mac_link.py` of mac-toolbox-rs. The Python script also links
//! from a source tree of the SDK and for A/UX; this program does neither. Given the same
//! input, the two write the same files.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Res<T> = Result<T, String>;

#[derive(Clone, Copy, PartialEq)]
enum Cpu {
    Ppc,
    M68k,
}

impl Cpu {
    fn triple(self) -> &'static str {
        match self {
            Cpu::Ppc => "powerpc-apple-macos9",
            Cpu::M68k => "m68k-apple-macos",
        }
    }
    fn clib_folder(self) -> &'static str {
        match self {
            Cpu::Ppc => "ppc",
            Cpu::M68k => "m68k",
        }
    }
}

/// One resource: type, ID, attributes, name, data.
#[derive(Clone, PartialEq)]
struct Resource {
    rtype: [u8; 4],
    id: i16,
    attrs: u8,
    name: Vec<u8>,
    data: Vec<u8>,
}

fn warn(text: &str) {
    eprintln!("mac-link: warning: {text}");
}

fn env_set(name: &str) -> bool {
    env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn file_name(path: &str) -> &str {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path)
}

fn read(path: &Path) -> Res<Vec<u8>> {
    fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// Big-endian fields, None when they are outside the file.

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn slice(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

/// The bytes from `at` up to the next zero byte.
fn c_string(b: &[u8], at: usize) -> Option<&[u8]> {
    let rest = b.get(at..)?;
    Some(&rest[..rest.iter().position(|&c| c == 0)?])
}

/// True for an object that holds std: it names something in `std::rt`, in rustc's v0 or
/// legacy mangling. (std's start function alone would not do: it can be inlined away.)
fn has_std(object: &[u8]) -> bool {
    contains(object, b"_3std2rt") || contains(object, b"ZN3std2rt")
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// `name` without cargo's hash at its end (`-0123456789abcdef`).
fn without_hash(name: &str) -> &str {
    match name.len().checked_sub(17) {
        Some(cut) if name.is_char_boundary(cut) && name.as_bytes()[cut] == b'-'
            && is_hex(&name[cut + 1..]) => &name[..cut],
        _ => name,
    }
}

/// True for rustc's list of symbols to keep: `<name>.rustc_link_symbols[.<session>].rcgu.o`.
fn is_link_symbols_object(arg: &str) -> bool {
    let Some(rest) = arg.strip_suffix(".rcgu.o") else { return false };
    if rest.ends_with(".rustc_link_symbols") {
        return true;
    }
    match rest.rsplit_once('.') {
        Some((before, session)) => {
            before.ends_with(".rustc_link_symbols") && !session.is_empty() && !session.contains('/')
        }
        None => false,
    }
}

fn is_std_rlib(path: &str) -> bool {
    file_name(path)
        .strip_prefix("libstd-")
        .and_then(|r| r.strip_suffix(".rlib"))
        .is_some_and(is_hex)
}

// ---------------------------------------------------------------- archives

/// The members of an ar archive (GNU, BSD, or AIX's big format, which is what an rlib of
/// XCOFF objects is).
fn archive_members<'a>(path: &str, blob: &'a [u8]) -> Res<Vec<&'a [u8]>> {
    let bad = || format!("{path}: not an ar archive this linker can read");
    if blob.starts_with(b"<bigaf>\n") {
        let num = |at: usize, len: usize| -> Option<usize> {
            let text = std::str::from_utf8(slice(blob, at, len)?).ok()?;
            let text = text.trim_matches(|c| c == ' ' || c == '\0');
            if text.is_empty() { Some(0) } else { text.parse().ok() }
        };
        let mut out = Vec::new();
        let mut pos = num(68, 20).ok_or_else(bad)?;
        let memtab = num(8, 20).ok_or_else(bad)?;
        let mut seen = Vec::new();
        while pos != 0 && pos != memtab && !seen.contains(&pos) {
            seen.push(pos);
            let size = num(pos, 20).ok_or_else(bad)?;
            let next = num(pos + 20, 20).ok_or_else(bad)?;
            let namlen = num(pos + 108, 4).ok_or_else(bad)?;
            let data = pos + 112 + namlen + (namlen & 1) + 2;
            out.push(slice(blob, data, size).ok_or_else(bad)?);
            pos = next;
        }
        return Ok(out);
    }
    if !blob.starts_with(b"!<arch>\n") {
        return Err(bad());
    }
    let mut out = Vec::new();
    let mut pos = 8;
    while pos + 60 <= blob.len() {
        let hdr = &blob[pos..pos + 60];
        if &hdr[58..60] != b"`\n" {
            return Err(bad());
        }
        let trim = |b: &'a [u8]| -> &'a str { std::str::from_utf8(b).unwrap_or("").trim() };
        let name = trim(&hdr[..16]);
        let size_text = trim(&hdr[48..58]);
        let size: usize = if size_text.is_empty() { 0 } else { size_text.parse().map_err(|_| bad())? };
        let mut body = slice(blob, pos + 60, size).ok_or_else(bad)?;
        pos += 60 + size + (size & 1);
        if matches!(name, "/" | "/SYM64/" | "__.SYMDEF" | "__.SYMDEF SORTED" | "//") {
            continue; // symbol tables and the long names
        }
        if let Some(n) = name.strip_prefix("#1/") {
            // BSD: the name comes before the data
            let n: usize = n.parse().map_err(|_| bad())?;
            let whole = body;
            body = whole.get(n..).ok_or_else(bad)?;
            let real = &whole[..n];
            if real.starts_with(b"__.SYMDEF") {
                continue;
            }
        }
        out.push(body);
    }
    Ok(out)
}

/// An ar archive of the members, named m0.o, m1.o, ...
fn write_archive(members: &[&[u8]]) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for (i, body) in members.iter().enumerate() {
        let name = format!("m{i}.o/");
        out.extend_from_slice(
            format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 0, 0, 0, "644", body.len()).as_bytes(),
        );
        out.extend_from_slice(body);
        if body.len() & 1 == 1 {
            out.push(b'\n');
        }
    }
    out
}

fn is_object(blob: &[u8], cpu: Cpu) -> bool {
    match cpu {
        Cpu::Ppc => blob.starts_with(b"\x01\xdf"), // 32-bit XCOFF
        Cpu::M68k => blob.starts_with(b"\x7fELF"),
    }
}

// ---------------------------------------------------------------- resources in objects

const RSRC_SECTION: &[u8] = b".mac_rsrc";
const RSRC_MAGIC: &[u8] = b"MacRsrc\x02";

/// The contents of the sections called `.mac_rsrc` in a 32-bit big-endian ELF object (there
/// is one for each static that is placed in the section).
fn elf_sections(blob: &[u8]) -> Option<Vec<&[u8]>> {
    let shoff = u32_at(blob, 0x20)? as usize;
    let shentsize = u16_at(blob, 0x2E)? as usize;
    let shnum = u16_at(blob, 0x30)? as usize;
    let shstrndx = u16_at(blob, 0x32)? as usize;
    let mut out = Vec::new();
    if shnum == 0 || shstrndx >= shnum {
        return Some(out);
    }
    let stroff = u32_at(blob, shoff + shstrndx * shentsize + 16)? as usize;
    for i in 0..shnum {
        let at = shoff + i * shentsize;
        let name = u32_at(blob, at)? as usize;
        let stype = u32_at(blob, at + 4)?;
        let offset = u32_at(blob, at + 16)? as usize;
        let size = u32_at(blob, at + 20)? as usize;
        if c_string(blob, stroff + name)? == RSRC_SECTION && stype != 8 {
            out.push(slice(blob, offset, size)?);
        }
    }
    Some(out)
}

/// The contents of the csects called `.mac_rsrc` in a 32-bit XCOFF object: where LLVM puts a
/// static with a section name.
fn xcoff_csects(blob: &[u8]) -> Option<Vec<&[u8]>> {
    let nscns = u16_at(blob, 2)? as usize;
    let symptr = u32_at(blob, 8)? as usize;
    let nsyms = u32_at(blob, 12)? as usize;
    let opthdr = u16_at(blob, 16)? as usize;
    let strtab = symptr + nsyms * 18;
    let mut out = Vec::new();
    let mut i = 0;
    while i < nsyms {
        let at = symptr + i * 18;
        let raw = slice(blob, at, 8)?;
        let value = u32_at(blob, at + 8)? as usize;
        let scnum = u16_at(blob, at + 12)? as i16;
        let sclass = *blob.get(at + 16)?;
        let numaux = *blob.get(at + 17)? as usize;
        let name = if raw[..4] == [0; 4] {
            c_string(blob, strtab + u32_at(raw, 4)? as usize)?
        } else {
            let end = raw.iter().rposition(|&c| c != 0).map_or(0, |p| p + 1);
            &raw[..end]
        };
        // C_EXT, C_HIDEXT or C_WEAKEXT with a csect entry that defines it
        if matches!(sclass, 2 | 107 | 111) && numaux > 0 && scnum > 0 && scnum as usize <= nscns
            && name == RSRC_SECTION
        {
            let aux = at + numaux * 18;
            let length = u32_at(blob, aux)? as usize;
            if blob.get(aux + 10)? & 7 == 1 {
                // XTY_SD
                let section = 20 + opthdr + (scnum as usize - 1) * 40;
                let vaddr = u32_at(blob, section + 12)? as usize;
                let scnptr = u32_at(blob, section + 20)? as usize;
                out.push(slice(blob, (scnptr + value).checked_sub(vaddr)?, length)?);
            }
        }
        i += 1 + numaux;
    }
    Some(out)
}

/// The resource records in one object file.
fn embedded_resources(blob: &[u8], cpu: Cpu, origin: &str, found: &mut Vec<Resource>) {
    let chunks = match cpu {
        Cpu::Ppc => xcoff_csects(blob),
        Cpu::M68k => elf_sections(blob),
    };
    let Some(chunks) = chunks else {
        warn(&format!("cannot read {origin} for resources"));
        return;
    };
    for chunk in chunks {
        let mut pos = 0;
        while pos < chunk.len() {
            if chunk[pos] == 0 {
                pos += 1; // padding between records
                continue;
            }
            if !chunk[pos..].starts_with(RSRC_MAGIC) || pos + 20 > chunk.len() {
                warn(&format!("{origin}: .mac_rsrc holds something that is not a resource record"));
                break;
            }
            let namelen = chunk[pos + 15] as usize;
            let length = u32_at(chunk, pos + 16).unwrap_or(0) as usize;
            let body = pos + 20 + namelen;
            if body + length > chunk.len() {
                warn(&format!("{origin}: a resource record is cut short"));
                break;
            }
            found.push(Resource {
                rtype: chunk[pos + 8..pos + 12].try_into().unwrap(),
                id: u16_at(chunk, pos + 12).unwrap_or(0) as i16,
                attrs: chunk[pos + 14],
                name: chunk[pos + 20..body].to_vec(),
                data: chunk[body..body + length].to_vec(),
            });
            pos = body + length;
        }
    }
}

// ---------------------------------------------------------------- resource forks, MacBinary

/// Every resource in a resource fork.
fn read_fork(rsrc: &[u8]) -> Option<Vec<Resource>> {
    let mut out = Vec::new();
    if rsrc.len() < 16 {
        return Some(out);
    }
    let data_off = u32_at(rsrc, 0)? as usize;
    let map_off = u32_at(rsrc, 4)? as usize;
    let tlist = map_off + u16_at(rsrc, map_off + 24)? as usize;
    let names = map_off + u16_at(rsrc, map_off + 26)? as usize;
    let types = u16_at(rsrc, tlist)?.wrapping_add(1) as usize;
    for i in 0..types {
        let entry = tlist + 2 + 8 * i;
        let rtype: [u8; 4] = slice(rsrc, entry, 4)?.try_into().ok()?;
        let count = u16_at(rsrc, entry + 4)? as usize;
        let refs = tlist + u16_at(rsrc, entry + 6)? as usize;
        for j in 0..=count {
            let at = refs + 12 * j;
            let id = u16_at(rsrc, at)? as i16;
            let name_off = u16_at(rsrc, at + 2)? as i16;
            let place = u32_at(rsrc, at + 4)?;
            let name = if name_off == -1 {
                Vec::new()
            } else {
                let n = names + name_off as usize;
                slice(rsrc, n + 1, *rsrc.get(n)? as usize)?.to_vec()
            };
            let off = data_off + (place & 0xFF_FFFF) as usize;
            let size = u32_at(rsrc, off)? as usize;
            out.push(Resource {
                rtype,
                id,
                attrs: (place >> 24) as u8,
                name,
                data: slice(rsrc, off + 4, size)?.to_vec(),
            });
        }
    }
    Some(out)
}

/// A resource fork that holds the resources. The layout is Inside Macintosh's (More
/// Macintosh Toolbox, 1-121): a 256-byte header, the data of each resource after its length,
/// then the map, which is a copy of the header, the list of types, a reference list for each
/// type, and the names.
fn write_fork(resources: &[Resource]) -> Res<Vec<u8>> {
    let mut data = Vec::new();
    let mut names = Vec::new();
    // (type, [(id, name offset, attributes, data offset)]), types in the order they appear
    let mut by_type: Vec<([u8; 4], Vec<(i16, i16, u8, u32)>)> = Vec::new();
    for r in resources {
        let mut name_off = -1i16;
        if !r.name.is_empty() {
            if names.len() >= 1 << 15 {
                return Err("the resources do not fit in a resource fork".into());
            }
            name_off = names.len() as i16;
            names.push(r.name.len() as u8);
            names.extend_from_slice(&r.name);
        }
        let entry = (r.id, name_off, r.attrs, data.len() as u32);
        match by_type.iter_mut().find(|(t, _)| *t == r.rtype) {
            Some((_, list)) => list.push(entry),
            None => by_type.push((r.rtype, vec![entry])),
        }
        data.extend_from_slice(&(r.data.len() as u32).to_be_bytes());
        data.extend_from_slice(&r.data);
        if data.len() >= 1 << 24 {
            return Err("the resources do not fit in a resource fork".into());
        }
    }
    if names.len() >= 1 << 15 {
        return Err("the resources do not fit in a resource fork".into());
    }
    let mut tlist = ((by_type.len() as u16).wrapping_sub(1)).to_be_bytes().to_vec();
    let mut refs = Vec::new();
    let first_ref = 2 + 8 * by_type.len(); // from the start of the type list
    for (rtype, entries) in &by_type {
        tlist.extend_from_slice(rtype);
        tlist.extend_from_slice(&(entries.len() as u16 - 1).to_be_bytes());
        tlist.extend_from_slice(&((first_ref + refs.len()) as u16).to_be_bytes());
        for &(id, name_off, attrs, off) in entries {
            refs.extend_from_slice(&id.to_be_bytes());
            refs.extend_from_slice(&name_off.to_be_bytes());
            refs.extend_from_slice(&((attrs as u32) << 24 | off).to_be_bytes());
            refs.extend_from_slice(&[0; 4]);
        }
    }
    let map_len = 28 + tlist.len() + refs.len() + names.len();
    let mut header = Vec::new();
    for v in [256u32, 256 + data.len() as u32, data.len() as u32, map_len as u32] {
        header.extend_from_slice(&v.to_be_bytes());
    }
    let mut out = header.clone();
    out.resize(256, 0);
    out.extend_from_slice(&data);
    out.extend_from_slice(&header);
    out.extend_from_slice(&[0; 6]); // next map (4), file reference (2)
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&28u16.to_be_bytes());
    out.extend_from_slice(&((28 + tlist.len() + refs.len()) as u16).to_be_bytes());
    out.extend_from_slice(&tlist);
    out.extend_from_slice(&refs);
    out.extend_from_slice(&names);
    Ok(out)
}

struct MacFile {
    name: Vec<u8>,
    ftype: [u8; 4],
    creator: [u8; 4],
    data: Vec<u8>,
    rsrc: Vec<u8>,
}

fn pad128(len: usize) -> usize {
    len.div_ceil(128) * 128
}

fn read_macbinary(blob: &[u8]) -> Option<MacFile> {
    let n = *blob.get(1)? as usize;
    let dl = u32_at(blob, 83)? as usize;
    let rl = u32_at(blob, 87)? as usize;
    Some(MacFile {
        name: slice(blob, 2, n)?.to_vec(),
        ftype: slice(blob, 65, 4)?.try_into().ok()?,
        creator: slice(blob, 69, 4)?.try_into().ok()?,
        data: slice(blob, 128, dl)?.to_vec(),
        rsrc: slice(blob, 128 + pad128(dl), rl)?.to_vec(),
    })
}

fn crc16_xmodem(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in bytes {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// A MacBinary II file. The dates are the time now, or SOURCE_DATE_EPOCH (seconds since
/// 1970) when it is set, so that two builds of the same input can be the same.
fn macbinary(file: &MacFile) -> Vec<u8> {
    let mut h = vec![0u8; 128];
    let name = &file.name[..file.name.len().min(63)];
    h[1] = name.len() as u8;
    h[2..2 + name.len()].copy_from_slice(name);
    h[65..69].copy_from_slice(&file.ftype);
    h[69..73].copy_from_slice(&file.creator);
    let unix = env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    });
    let now = (unix + 2_082_844_800) as u32; // since 1904
    h[83..87].copy_from_slice(&(file.data.len() as u32).to_be_bytes());
    h[87..91].copy_from_slice(&(file.rsrc.len() as u32).to_be_bytes());
    h[91..95].copy_from_slice(&now.to_be_bytes());
    h[95..99].copy_from_slice(&now.to_be_bytes());
    h[122] = 129;
    h[123] = 129;
    let crc = crc16_xmodem(&h[..124]);
    h[124..126].copy_from_slice(&crc.to_be_bytes());
    for fork in [&file.data, &file.rsrc] {
        h.extend_from_slice(fork);
        h.resize(pad128(h.len()), 0);
    }
    h
}

/// Give `path` its resource fork and its type and creator, as macOS keeps them.
#[cfg(target_os = "macos")]
fn write_mac_metadata(path: &str, file: &MacFile) -> Result<(), String> {
    use std::ffi::{c_char, c_int, c_void, CString};
    extern "C" {
        fn setxattr(
            path: *const c_char,
            name: *const c_char,
            value: *const c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> c_int;
    }
    fs::write(format!("{path}/..namedfork/rsrc"), &file.rsrc).map_err(|e| e.to_string())?;
    let mut info = [0u8; 32];
    info[..4].copy_from_slice(&file.ftype);
    info[4..8].copy_from_slice(&file.creator);
    let cpath = CString::new(path).map_err(|e| e.to_string())?;
    // SAFETY: both strings end in a zero byte and `info` is 32 bytes long.
    let r = unsafe {
        setxattr(cpath.as_ptr(), c"com.apple.FinderInfo".as_ptr(), info.as_ptr().cast(), info.len(), 0, 0)
    };
    if r != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

/// Other systems have no resource forks: the file is the data fork, and the .bin file is the
/// whole program.
#[cfg(not(target_os = "macos"))]
fn write_mac_metadata(_path: &str, _file: &MacFile) -> Result<(), String> {
    Ok(())
}

// ---------------------------------------------------------------- the link

/// Stops when the C library lacks a change std needs: the Gestalt guards (without them a
/// program that sleeps, yields or waits on a lock stops with system error 12 on a System
/// before 6.0.4) or the 1024 pthread keys (without them a program aborts after about 56
/// thread_local! statics).
fn check_clib(libdir: &Path) -> Res<()> {
    let guards = contains(&read(&libdir.join("libmacos.a"))?, b"__mac_fcb_info");
    let keys = ["include/pthread.h", "../include/pthread.h", "../../include/pthread.h"]
        .iter()
        .map(|h| libdir.join(h))
        .find(|h| h.exists())
        .and_then(|h| fs::read_to_string(h).ok())
        .and_then(|text| {
            let rest = &text[text.find("#define PTHREAD_KEYS_MAX ")? + 25..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        });
    let mut lacking = Vec::new();
    if !guards {
        lacking.push("the old-systems guards");
    }
    if keys.is_none_or(|k| k < 1024) {
        lacking.push("the thread changes (1024 pthread keys)");
    }
    if lacking.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the C library in {} lacks {}: this toolchain's C library is older than its standard \
         library; set MAC_CLIB to one that has them, or set MAC_CLIB_ANY=1",
        libdir.display(),
        lacking.join(" and ")
    ))
}

/// The linker's options for the partition and the stack, from the --mac-size,
/// --mac-min-size, --mac-stack and --mac-stack-paint options (or their environment
/// variables), checked for form; the linker checks that they fit together.
fn memory_options(opts: &HashMap<String, String>) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for key in ["size", "min-size"] {
        if let Some(value) = opts.get(key) {
            let v = value.trim();
            match v.parse::<u64>() {
                Ok(n) if n > 0 && v.bytes().all(|c| c.is_ascii_digit()) => {
                    out.push(format!("--{key}"));
                    out.push(n.to_string());
                }
                _ => return Err(format!("--mac-{key}={value}: give a whole number of KiB")),
            }
        }
    }
    if let Some(value) = opts.get("stack") {
        let v = value.trim().to_ascii_uppercase();
        let (digits, scale) = match v.as_bytes().last() {
            Some(b'K') => (&v[..v.len() - 1], 1024u64),
            Some(b'M') => (&v[..v.len() - 1], 1024 * 1024),
            _ => (&v[..], 1),
        };
        let n = digits.parse::<u64>().ok().filter(|_| digits.bytes().all(|c| c.is_ascii_digit()));
        let Some(bytes) = n.and_then(|n| n.checked_mul(scale)) else {
            return Err(format!("--mac-stack={value}: give bytes, or KiB with K, or MiB with M"));
        };
        out.push("--stack".into());
        out.push(bytes.to_string());
    }
    if opts.get("stack-paint").is_some_and(|v| v != "0" && !v.is_empty()) {
        out.push("--stack-paint".into());
    }
    out.extend(memory_plan_options(opts)?);
    Ok(out)
}

/// The unit of a memory-plan option's value.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Kib,
    Count,
    List,
}

/// The C library's memory plan: --mac-KEY (and the variable) for the linker's --KEY.
const MEM_PLAN: &[(&str, &str, Unit)] = &[
    ("pool", "MAC_POOL", Unit::Kib),
    ("pool-min", "MAC_POOL_MIN", Unit::Kib),
    ("toolbox", "MAC_TOOLBOX", Unit::Kib),
    ("threads", "MAC_THREADS", Unit::Count),
    ("thread-stack", "MAC_THREAD_STACK", Unit::Kib),
    ("proxies", "MAC_PROXIES", Unit::Count),
    ("overflow-max", "MAC_OVERFLOW_MAX", Unit::Kib),
    ("mem-flags", "MAC_MEM_FLAGS", Unit::List),
];

/// Sets or clears isHighLevelEventAware in the program's SIZE resource.
fn set_high_level_events(resources: &mut [Resource], takes: bool) {
    if let Some(size) = resources.iter_mut().find(|r| &r.rtype == b"SIZE" && r.id == -1 && r.data.len() >= 2) {
        size.data[1] = size.data[1] & !0x40 | (takes as u8) << 6;
    }
}

/// A --mac-KEY=VALUE option (or --mac-stack-paint) as its key and value. Any other
/// argument that starts with --mac- is an error: `-C link-arg=--mac-pool -C link-arg=300`
/// would otherwise leave the program without its option, silently.
fn mac_option(arg: &str) -> Res<Option<(String, String)>> {
    let Some(rest) = arg.strip_prefix("--mac-") else {
        return Ok(None);
    };
    if let Some((k, v)) = rest.split_once('=') {
        return Ok(Some((k.to_string(), v.to_string())));
    }
    if rest == "stack-paint" {
        return Ok(Some(("stack-paint".into(), "1".into())));
    }
    Err(format!("{arg}: give the value after '=' ({arg}=VALUE)"))
}

fn is_mem_key(key: &str) -> bool {
    MEM_PLAN.iter().any(|(k, _, _)| *k == key)
}

/// The linker's memory-plan options (--pool 768, ...), from the --mac-pool and other
/// options, checked for form: sizes in KiB (an M suffix counts MiB), counts, and the flags
/// as a list without spaces. The linker checks the values and the flags' names.
fn memory_plan_options(opts: &HashMap<String, String>) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for &(key, _, unit) in MEM_PLAN {
        let Some(given) = opts.get(key) else { continue };
        if unit == Unit::List {
            let names: Vec<&str> = given.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
            if !names.is_empty() {
                out.push(format!("--{key}"));
                out.push(names.join(","));
            }
            continue;
        }
        let v = given.trim().to_ascii_uppercase();
        let (digits, scale) = match v.as_bytes().last() {
            Some(b'K') if unit == Unit::Kib => (&v[..v.len() - 1], 1u64),
            Some(b'M') if unit == Unit::Kib => (&v[..v.len() - 1], 1024),
            _ => (&v[..], 1),
        };
        let n = digits.parse::<u64>().ok().filter(|_| !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()));
        let Some(n) = n.and_then(|n| n.checked_mul(scale)) else {
            let unit_text = if unit == Unit::Kib { " of KiB (or MiB with M)" } else { "" };
            return Err(format!("--mac-{key}={given}: give a whole number{unit_text}"));
        };
        out.push(format!("--{key}"));
        out.push(n.to_string());
    }
    Ok(out)
}

/// The sizes of the SIZE resource that the program defines itself (ID -1, else 0; the first
/// on the link line), as the linker's --program-size takes them: "PREFERRED,MINIMUM" in KiB.
fn program_size(found: &[Resource]) -> Option<String> {
    [-1i16, 0].iter().find_map(|&want| {
        found.iter().find(|r| &r.rtype == b"SIZE" && r.id == want && r.data.len() >= 10).map(|r| {
            let pref = u32::from_be_bytes([r.data[2], r.data[3], r.data[4], r.data[5]]);
            let least = u32::from_be_bytes([r.data[6], r.data[7], r.data[8], r.data[9]]);
            format!("{},{}", pref / 1024, least / 1024)
        })
    })
}

/// Where the program ends up: cargo links in `deps/`, or in
/// `<profile>/build/<package>/<hash>/out` (its newer layout), and copies the program to the
/// folder above; an example in the older layout is linked where it stays.
fn final_folder(folder: &Path) -> PathBuf {
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    if name(folder) == "deps" {
        return folder.parent().unwrap_or(folder).to_path_buf();
    }
    if name(folder) == "out" {
        let hash = folder.parent();
        let package = hash.and_then(Path::parent);
        let build = package.and_then(Path::parent);
        if let (Some(hash), Some(build)) = (hash, build) {
            let h = name(hash);
            if h.len() == 16 && is_hex(&h) && name(build) == "build" {
                if let Some(profile) = build.parent() {
                    if !profile.as_os_str().is_empty() {
                        return profile.to_path_buf();
                    }
                }
            }
        }
    }
    folder.to_path_buf()
}

/// A folder of our own for the link's temporary files, removed when this is dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Res<TempDir> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for attempt in 0..100u32 {
            let dir = env::temp_dir().join(format!("mac-link-{}-{stamp:08x}-{attempt}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(TempDir(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot make {}: {e}", dir.display())),
            }
        }
        Err("cannot make a temporary folder".into())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn type_text(t: &[u8; 4]) -> String {
    t.iter().map(|&c| if c.is_ascii_graphic() || c == b' ' { c as char } else { '?' }).collect()
}

fn run() -> Res<i32> {
    let mut argv: Vec<String> = env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let called_as = argv.first().map(|a| file_name(a).to_string()).unwrap_or_default();
    let cpu = match argv.get(1).map(String::as_str) {
        Some("ppc") => {
            argv.remove(1);
            Cpu::Ppc
        }
        Some("68k") => {
            argv.remove(1);
            Cpu::M68k
        }
        _ if called_as.starts_with("pef-ld") => Cpu::Ppc,
        _ if called_as.starts_with("code-ld") => Cpu::M68k,
        _ => return Err("usage: mac-link ppc|68k <ld arguments> (or call it as pef-ld or code-ld)".into()),
    };
    // rustc gives a long command line in a file.
    let mut args = Vec::new();
    for a in &argv[1..] {
        match a.strip_prefix('@') {
            Some(file) => args.extend(response_file(&read(Path::new(file))?)),
            None => args.push(a.clone()),
        }
    }
    let verbose = env_set("MAC_LINK_VERBOSE");
    if verbose {
        eprintln!("mac-link: rustc gave: {}", args.join(" "));
    }
    if args.iter().any(|a| a == "--version" || a == "-v" || a == "-V") && !args.iter().any(|a| a == "-o") {
        println!("mac-link {} ({})", env!("CARGO_PKG_VERSION"), cpu.triple());
        return Ok(0);
    }
    let here = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or("cannot tell where this program is")?;
    let bundle = here.join("mac-link");

    let mut output = None;
    let mut inputs: Vec<String> = Vec::new();
    let mut opts: HashMap<String, String> = HashMap::new();
    let mut search: Vec<String> = Vec::new();
    let mut wants_unwind = false; // rustc asked for -lunwind (panic=unwind)
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-lunwind" || (a == "-l" && args.get(i + 1).is_some_and(|n| n == "unwind")) {
            wants_unwind = true;
            i += if a == "-l" { 2 } else { 1 };
            continue;
        }
        if a == "-o" {
            output = args.get(i + 1).cloned();
            i += 1;
        } else if let Some((k, v)) = mac_option(a)? {
            opts.insert(k, v);
        } else if a == "-L" && i + 1 < args.len() {
            search.push(args[i + 1].clone());
            i += 1;
        } else if let Some(dir) = a.strip_prefix("-L") {
            search.push(dir.to_string());
        } else if matches!(a, "-l" | "-e" | "-m" | "-z" | "--entry") {
            i += 1; // an option and its value
        } else if cpu == Cpu::Ppc && is_link_symbols_object(a) {
            // rustc's list of symbols to keep, as undefined symbols. In XCOFF they come out
            // as definitions, which collide with the real ones; the linker keeps what the
            // entry point reaches and needs no list.
        } else if !a.starts_with('-') && (a.ends_with(".o") || a.ends_with(".a") || a.ends_with(".rlib")) {
            inputs.push(a.to_string());
        }
        // Everything else is for a Unix ld (-Bstatic, --gc-sections, ...): these linkers
        // always link statically and always drop unused sections.
        i += 1;
    }
    let output = output.ok_or("no -o")?;
    if inputs.is_empty() {
        return Err("no input files".into());
    }
    let mut unknown: Vec<&String> = opts
        .keys()
        .filter(|k| !matches!(k.as_str(), "name" | "creator" | "type" | "size" | "min-size" | "high-level-events" | "stack" | "stack-paint"))
        .filter(|k| !is_mem_key(k))
        .collect();
    unknown.sort();
    if let Some(k) = unknown.first() {
        return Err(format!("unknown option --mac-{k}"));
    }

    // The target's support files: <the target's library folder of the sysroot>/
    // self-contained. rustc names that folder with -L when the target links self-contained
    // (and on PowerPC, as for AIX), and it is where the sysroot's rlibs (libcore-*.rlib,
    // always linked) are; last, the sysroot this program is in.
    let mut candidates: Vec<PathBuf> = search
        .iter()
        .map(|d| if file_name(d) == "self-contained" { PathBuf::from(d) } else { Path::new(d).join("self-contained") })
        .collect();
    for p in inputs.iter().filter(|p| p.ends_with(".rlib")) {
        candidates.push(Path::new(p).parent().unwrap_or(Path::new("")).join("self-contained"));
    }
    if let Some(rustlib) = here.parent().and_then(Path::parent) {
        candidates.push(rustlib.join(cpu.triple()).join("lib").join("self-contained"));
    }
    let support = candidates.into_iter().find(|c| c.join("libmacos.a").is_file());
    let clib_env = env::var("MAC_CLIB").ok().filter(|v| !v.is_empty());

    // A program that uses std runs over the C library, which owns start-up. With fat LTO
    // (the 68k default) std is inside the program's one object and no libstd rlib is passed:
    // the names of std's run-time module show it there. This decides the stack options below
    // too.
    let mut uses_libc = false;
    for p in &inputs {
        if is_std_rlib(p) || (p.ends_with(".o") && has_std(&read(Path::new(p))?)) {
            uses_libc = true;
            break;
        }
    }
    // The memory plan is the C library's: a program without it has none.
    if let Some(&(key, _, _)) = MEM_PLAN.iter().find(|(k, _, _)| opts.contains_key(*k)) {
        if !uses_libc {
            return Err(format!(
                "--mac-{key} and the other memory-plan options are for programs that use std (over \
                 the C library), and {} does not",
                file_name(&output)
            ));
        }
    }
    let basic = [("size", "MAC_SIZE"), ("min-size", "MAC_MIN_SIZE"), ("stack", "MAC_STACK"), ("stack-paint", "MAC_STACK_PAINT")];
    for (key, var) in basic.into_iter().chain(MEM_PLAN.iter().map(|&(k, v, _)| (k, v))) {
        let Some(value) = env::var(var).ok().filter(|v| !v.is_empty()) else { continue };
        if opts.contains_key(key) {
            continue;
        }
        // From the environment, a stack or memory-plan option that cannot apply to this
        // program is left out with a warning, so that the variables can be set for a build of
        // mixed programs: a 68k program without the C library has no start-up to make the
        // stack (on PowerPC the cfrg makes it, but the paint and the plan are the C
        // library's).
        if (matches!(key, "stack" | "stack-paint") || is_mem_key(key)) && !uses_libc && (cpu == Cpu::M68k || key != "stack") {
            warn(&format!("{var} left out for {}: the program does not use the C library", file_name(&output)));
            continue;
        }
        opts.insert(key.to_string(), value);
    }
    let memory = memory_options(&opts)?;

    let clib_dir = match (&clib_env, &support) {
        (Some(clib), _) => Some(Path::new(clib).join(cpu.clib_folder())),
        (None, Some(support)) => Some(support.clone()),
        (None, None) => None,
    };
    let no_support = || {
        format!(
            "this toolchain has no support files for {} (lib/rustlib/{}/lib/self-contained): \
             add the target with rustup, or set MAC_CLIB",
            cpu.triple(),
            cpu.triple()
        )
    };
    let mut libs: Vec<PathBuf> = Vec::new();
    if uses_libc {
        let libdir = clib_dir.clone().ok_or_else(no_support)?;
        let mut names = vec!["libmacos.a", "libc.a", "libmacrt.a"];
        if env::var("MAC_LIBC_CONSOLE").ok().as_deref() != Some("file") {
            names.insert(0, "libmacconsole.a");
        }
        libs = names.iter().map(|n| libdir.join(n)).collect();
        if let Some(missing) = libs.iter().find(|p| !p.exists()) {
            return Err(format!("no {}", missing.display()));
        }
        if !env_set("MAC_CLIB_ANY") {
            check_clib(&libdir)?;
        }
    }
    if wants_unwind {
        // LLVM's libunwind, before the C library it calls.
        let unwind = match env::var("MAC_UNWIND").ok().filter(|v| !v.is_empty()) {
            Some(dir) => Path::new(&dir).join(cpu.clib_folder()).join("libunwind.a"),
            None => clib_dir.clone().ok_or_else(no_support)?.join("libunwind.a"),
        };
        if !unwind.exists() {
            return Err(format!("no {}: the program unwinds on panic and needs it (set MAC_UNWIND)", unwind.display()));
        }
        libs.insert(0, unwind);
    }

    let tmp = TempDir::new()?;
    let mut files: Vec<PathBuf> = Vec::new();
    if cpu == Cpu::M68k {
        // The start code has to be the first bytes of the program. start-libc.o calls the
        // C library's __crt_main, start.o calls main.
        let start = support
            .as_ref()
            .map(|s| s.join(if uses_libc { "start-libc.o" } else { "start.o" }))
            .filter(|p| p.is_file())
            .ok_or_else(no_support)?;
        files.push(start);
    }
    let mut found = Vec::new(); // resources, in the link line's order
    for (n, p) in inputs.iter().enumerate() {
        let blob = read(Path::new(p))?;
        if p.ends_with(".o") {
            files.push(PathBuf::from(p));
            if is_object(&blob, cpu) {
                embedded_resources(&blob, cpu, file_name(p), &mut found);
            }
            continue;
        }
        // An archive without the members that are not objects: an rlib also holds the
        // crate's metadata, which the linkers cannot read.
        let members: Vec<&[u8]> = archive_members(p, &blob)?.into_iter().filter(|m| is_object(m, cpu)).collect();
        if members.is_empty() {
            continue;
        }
        for m in &members {
            embedded_resources(m, cpu, file_name(p), &mut found);
        }
        let stem = Path::new(p).file_stem().and_then(|s| s.to_str()).unwrap_or("lib");
        let copy = tmp.0.join(format!("{n}-{stem}.a"));
        fs::write(&copy, write_archive(&members)).map_err(|e| format!("cannot write {}: {e}", copy.display()))?;
        files.push(copy);
    }
    // The C library after everything rustc gives, in the SDK's order.
    files.extend(libs);

    // cargo links to name-<hash> and then links that to name.
    let plain = without_hash(&output).to_string();
    let base = file_name(&plain).to_string();
    let name = opts.get("name").filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| base.clone());
    let linked = tmp.0.join("linked.bin");
    let own_lld = bundle.join(if cfg!(windows) { "lld.exe" } else { "lld" });
    let other_ld = env::var_os(match cpu {
        Cpu::Ppc => "MAC_PEF_LD",
        Cpu::M68k => "MAC_CODE_LD",
    })
    .filter(|v| !v.is_empty());
    // The SDK's Python linkers, run as mac_link.py runs them (they take neither --verbose nor
    // --debug-file, and peflink.py has its imports.json beside it).
    let python_ld = other_ld.as_ref().is_some_and(|ld| Path::new(ld).extension().is_some_and(|e| e == "py"));
    let mut cmd = match (&other_ld, cpu) {
        (Some(ld), _) if python_ld => {
            let mut c = Command::new("python3");
            c.arg("-I").arg(ld);
            c
        }
        (Some(ld), _) => Command::new(ld),
        (None, Cpu::Ppc) => {
            let mut c = Command::new(&own_lld);
            c.args(["-flavor", "pef"]);
            c
        }
        (None, Cpu::M68k) => {
            let mut c = Command::new(&own_lld);
            c.args(["-flavor", "maccode"]);
            c
        }
    };
    if !python_ld {
        cmd.arg("--verbose");
        if cpu == Cpu::Ppc {
            cmd.arg("--imports").arg(bundle.join("imports.json"));
        }
    }
    let folder = final_folder(Path::new(&plain).parent().unwrap_or(Path::new("")));
    if !python_ld && env::var("MAC_DEBUG_FILE").ok().as_deref() != Some("0") {
        // The symbols and the debug information, for a debugger on this computer: nothing of
        // them goes into the program.
        let suffix = match cpu {
            Cpu::Ppc => "xcoff",
            Cpu::M68k => "elf",
        };
        cmd.arg("--debug-file").arg(folder.join(format!("{base}.{suffix}")));
    }
    cmd.arg("-o").arg(&linked).arg("--name").arg(&name);
    cmd.arg("--creator").arg(opts.get("creator").map_or("????", String::as_str));
    cmd.arg("--type").arg(opts.get("type").map_or("APPL", String::as_str));
    cmd.args(&memory);
    // A SIZE resource that the program defines itself replaces the linker's (below); the
    // memory plan records its sizes.
    if let Some(sizes) = program_size(&found).filter(|_| uses_libc) {
        cmd.arg("--program-size").arg(sizes);
    }
    if uses_libc && cpu == Cpu::Ppc {
        cmd.args(["--entry", "__crt_main"]);
    }
    cmd.args(&files);
    if verbose {
        let line: Vec<String> = std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        eprintln!("mac-link: {}", line.join(" "));
    }
    let done = cmd
        .output()
        .map_err(|e| format!("cannot run {}: {e}", cmd.get_program().to_string_lossy()))?;
    let stdout = String::from_utf8_lossy(&done.stdout);
    let stderr = String::from_utf8_lossy(&done.stderr);
    if !done.status.success() {
        eprint!("{stdout}{stderr}");
        return Ok(done.status.code().filter(|&c| c != 0).unwrap_or(1));
    }
    eprint!("{stderr}");
    let summary = stdout.trim().replace(&*linked.to_string_lossy(), &base);
    let mut file = read_macbinary(&read(&linked)?).ok_or("the linker's output is not a MacBinary file")?;
    drop(tmp);

    // Add the program's resources. The linker's own (cfrg, CODE, SIZE) stay, except for a
    // SIZE resource that the program defines itself.
    let mut own: Vec<Resource> = Vec::new();
    for r in found {
        if &r.rtype == b"cfrg" || &r.rtype == b"CODE" {
            warn(&format!("the program defines a {} resource, which the linker makes; left out", type_text(&r.rtype)));
        } else if let Some(first) = own.iter().find(|o| o.rtype == r.rtype && o.id == r.id) {
            if *first != r {
                warn(&format!("two definitions of {} {}; the first on the link line is used", type_text(&r.rtype), r.id));
            }
        } else {
            own.push(r);
        }
    }
    let mut resources = read_fork(&file.rsrc).ok_or("the linker's output has a damaged resource fork")?;
    if own.iter().any(|r| &r.rtype == b"SIZE") {
        resources.retain(|r| !(&r.rtype == b"SIZE" && r.id == -1));
    }
    let added = own.len();
    for r in own {
        match resources.iter_mut().find(|o| o.rtype == r.rtype && o.id == r.id) {
            Some(slot) => *slot = r,
            None => resources.push(r),
        }
    }
    match opts.get("high-level-events").map(String::as_str) {
        None => {}
        Some("0") => set_high_level_events(&mut resources, false),
        Some("1") => set_high_level_events(&mut resources, true),
        Some(other) => return Err(format!("--mac-high-level-events={other}: 0 or 1").into()),
    }
    file.rsrc = write_fork(&resources)?;

    let bin = folder.join(format!("{base}.bin"));
    fs::write(&bin, macbinary(&file)).map_err(|e| format!("cannot write {}: {e}", bin.display()))?;
    // The same as a Mac file: both forks, and the type and creator.
    let _ = fs::remove_file(&output);
    fs::write(&output, &file.data).map_err(|e| format!("cannot write {output}: {e}"))?;
    if let Err(e) = write_mac_metadata(&output, &file) {
        warn(&format!("{output} has no resource fork ({e}); use the .bin file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&output, fs::Permissions::from_mode(0o755));
    }
    if verbose || env_set("MAC_LINK_SUMMARY") {
        eprintln!("mac-link: {summary}; {added} resources from the program");
    }
    Ok(0)
}

/// The arguments in a response file, as rustc writes one for a GNU-style linker: separated
/// by white space, with quotes and backslashes for the rest.
fn response_file(blob: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(blob);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut open = false;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', _) => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    open = true;
                }
            }
            (q, Some(open_q)) if q == open_q => quote = None,
            (c, Some(_)) => cur.push(c),
            ('"' | '\'', None) => {
                quote = Some(c);
                open = true;
            }
            (c, None) if c.is_whitespace() => {
                if open {
                    out.push(std::mem::take(&mut cur));
                    open = false;
                }
            }
            (c, None) => {
                cur.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(cur);
    }
    out
}

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(text) => {
            eprintln!("mac-link: error: {text}");
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(t: &[u8; 4], id: i16, name: &[u8], data: &[u8]) -> Resource {
        Resource { rtype: *t, id, attrs: 0x20, name: name.to_vec(), data: data.to_vec() }
    }

    #[test]
    fn fork_round_trip() {
        let all = vec![
            res(b"CODE", 0, b"", &[1, 2, 3]),
            res(b"STR ", -5, b"hello", b"\x02hi"),
            res(b"CODE", 1, b"main", &[9; 300]),
        ];
        let back = read_fork(&write_fork(&all).unwrap()).unwrap();
        // grouped by type, in the order the types first appear
        assert!(back == vec![all[0].clone(), all[2].clone(), all[1].clone()]);
    }

    #[test]
    fn macbinary_round_trip() {
        let file = MacFile { name: b"App".to_vec(), ftype: *b"APPL", creator: *b"????", data: vec![7; 200], rsrc: vec![8; 129] };
        let blob = macbinary(&file);
        assert_eq!(blob.len(), 128 + 256 + 256);
        let back = read_macbinary(&blob).unwrap();
        assert!(back.name == file.name && back.data == file.data && back.rsrc == file.rsrc);
        assert_eq!(crc16_xmodem(b"123456789"), 0x31C3);
    }

    #[test]
    fn names() {
        assert_eq!(without_hash("hello-0123456789abcdef"), "hello");
        assert_eq!(without_hash("hello-0123456789abcdeg"), "hello-0123456789abcdeg");
        assert_eq!(without_hash("hello"), "hello");
        assert!(is_link_symbols_object("a/b/hello.rustc_link_symbols.rcgu.o"));
        assert!(is_link_symbols_object("hello.rustc_link_symbols.3x9s.rcgu.o"));
        assert!(!is_link_symbols_object("hello.hello.abc.rcgu.o"));
        assert!(is_std_rlib("/x/libstd-0a1b.rlib"));
        assert!(!is_std_rlib("/x/libstd_detect-0a1b.rlib"));
        assert_eq!(final_folder(Path::new("t/release/deps")), Path::new("t/release"));
        assert_eq!(final_folder(Path::new("t/release/build/hello/0123456789abcdef/out")), Path::new("t/release"));
        assert_eq!(final_folder(Path::new("t/release/examples")), Path::new("t/release/examples"));
    }

    #[test]
    fn archives() {
        let a: &[u8] = b"\x7fELFaaa";
        let b: &[u8] = b"\x7fELFbbbb";
        let blob = write_archive(&[a, b]);
        assert_eq!(archive_members("x.a", &blob).unwrap(), vec![a, b]);
    }

    #[test]
    fn memory_plan() {
        let opts = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        let got = memory_options(&opts(&[
            ("mem-flags", " report , no-alert,"),
            ("threads", "8"),
            ("pool", "2M"),
            ("size", "4096"),
            ("overflow-max", "512k"),
            ("pool-min", "256"),
        ]))
        .unwrap();
        let want = [
            "--size", "4096", "--pool", "2048", "--pool-min", "256", "--threads", "8", "--overflow-max", "512",
            "--mem-flags", "report,no-alert",
        ];
        assert_eq!(got, want);
        assert!(memory_options(&opts(&[("threads", "8K")])).is_err());
        assert!(memory_options(&opts(&[("pool", "M")])).is_err());
        assert!(memory_options(&opts(&[("toolbox", "-5")])).is_err());
        assert!(memory_options(&opts(&[("mem-flags", " , ")])).unwrap().is_empty());
        let size = |id: i16, pref: u32, least: u32| {
            let mut d = vec![0x58, 0x80];
            d.extend(pref.to_be_bytes());
            d.extend(least.to_be_bytes());
            res(b"SIZE", id, b"", &d)
        };
        assert_eq!(program_size(&[res(b"STR ", -1, b"", b"x")]), None);
        assert_eq!(program_size(&[size(0, 1 << 20, 1 << 19), size(-1, 3 << 20, 2 << 20)]).as_deref(), Some("3072,2048"));
        assert_eq!(program_size(&[size(0, 1 << 20, 1500 * 1024)]).as_deref(), Some("1024,1500"));
        let mut sizes = [size(0, 1, 1), size(-1, 1, 1)];
        set_high_level_events(&mut sizes, true);
        assert_eq!((&sizes[0].data[..2], &sizes[1].data[..2]), (&[0x58, 0x80][..], &[0x58, 0xC0][..]));
        set_high_level_events(&mut sizes, false);
        assert_eq!(&sizes[1].data[..2], &[0x58, 0x80][..]);
    }

    #[test]
    fn mac_options() {
        let kv = |k: &str, v: &str| Some((k.to_string(), v.to_string()));
        assert_eq!(mac_option("--mac-pool=300").unwrap(), kv("pool", "300"));
        assert_eq!(mac_option("--mac-mem-flags=").unwrap(), kv("mem-flags", ""));
        assert_eq!(mac_option("--mac-stack-paint").unwrap(), kv("stack-paint", "1"));
        assert_eq!(mac_option("--gc-sections").unwrap(), None);
        assert_eq!(mac_option("300").unwrap(), None);
        assert!(mac_option("--mac-pool").is_err());
        assert!(mac_option("--mac-size").is_err());
    }

    #[test]
    fn response_files() {
        assert_eq!(response_file(b"-o \"a b\" c\\ d\n'e f'\n"), vec!["-o", "a b", "c d", "e f"]);
    }
}
