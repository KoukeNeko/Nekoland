//! What a program at rest hands back to the system: the heap's free pages, and the pages of
//! its own and its libraries' code, which come back from their files the moment they run.

/// Hands back the heap's free pages, and the code and constants read in from the program and
/// its libraries. What ran once at the start stays out (a graphics driver's compiler alone is
/// more than all the rest); what runs is mapped again from the file's cache as it is reached.
pub fn hand_back() {
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    // SAFETY: malloc_trim touches no allocation; the callback reads only what the loader
    // hands it, while it is called.
    unsafe {
        libc::malloc_trim(0);
        libc::dl_iterate_phdr(Some(drop_what_is_only_read), std::ptr::null_mut());
    }
}

/// The whole pages within `length` bytes from `start`: one shared with a neighbour is left.
#[cfg(any(test, all(target_env = "gnu", target_pointer_width = "64")))]
fn whole_pages(start: usize, length: usize, page: usize) -> (usize, usize) {
    (start.next_multiple_of(page), (start + length) / page * page)
}

/// Whether an object's dynamic section says its code is written to as it is loaded: such
/// code holds what its file does not, and is left alone.
#[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
unsafe fn code_is_relocated(mut entry: *const [u64; 2]) -> bool {
    const DT_TEXTREL: u64 = 22;
    const DT_FLAGS: u64 = 30;
    const DF_TEXTREL: u64 = 4;
    loop {
        match *entry {
            [0, _] => return false,
            [DT_TEXTREL, _] => return true,
            [DT_FLAGS, flags] if flags & DF_TEXTREL != 0 => return true,
            _ => entry = entry.add(1),
        }
    }
}

#[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
unsafe extern "C" fn drop_what_is_only_read(info: *mut libc::dl_phdr_info, _size: libc::size_t, _data: *mut libc::c_void) -> libc::c_int {
    let info = &*info;
    // The kernel's own page of code is no file's.
    if info.dlpi_phdr.is_null() || info.dlpi_addr == libc::getauxval(libc::AT_SYSINFO_EHDR) {
        return 0;
    }
    let base = info.dlpi_addr as usize;
    let headers = std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize);
    let dynamic = headers.iter().find(|header| header.p_type == libc::PT_DYNAMIC);
    if dynamic.is_some_and(|dynamic| code_is_relocated((base + dynamic.p_vaddr as usize) as *const [u64; 2])) {
        return 0;
    }
    let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
    for header in headers.iter().filter(|header| header.p_type == libc::PT_LOAD && header.p_flags & libc::PF_W == 0) {
        let (start, end) = whole_pages(base + header.p_vaddr as usize, header.p_filesz as usize, page);
        if start < end {
            // SAFETY: a part of an object that is never written holds only what its file
            // does, read again when touched; and only the loader, under whose lock this
            // runs, takes the mapping away.
            libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_DONTNEED);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_pages_are_handed_back() {
        assert_eq!(whole_pages(0x1000, 0x3000, 0x1000), (0x1000, 0x4000));
        assert_eq!(whole_pages(0x1234, 0x3000, 0x1000), (0x2000, 0x4000));
        let (start, end) = whole_pages(0x1234, 0x500, 0x1000);
        assert!(start >= end);
    }

    #[test]
    fn code_handed_back_still_runs() {
        let before: Vec<String> = (0..64).map(|number| format!("{number:x}")).collect();
        hand_back();
        let after: Vec<String> = (0..64).map(|number| format!("{number:x}")).collect();
        assert_eq!(before, after);
    }
}
