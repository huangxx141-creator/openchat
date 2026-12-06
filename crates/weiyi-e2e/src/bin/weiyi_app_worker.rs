//! Desktop test process. Only anonymous stdin/stdout pipes carry fixture data.
use std::{
    ffi::{CStr, CString},
    io::{self, BufRead, Write},
};
use weiyi_ffi::{
    weiyi_core_dispatch_json, weiyi_core_free_string, weiyi_core_init, weiyi_core_shutdown,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = io::stdin().lock().lines();
    let mut output = io::stdout().lock();
    let cfg = CString::new(input.next().ok_or("missing init")??)?;
    let handle = weiyi_core_init(cfg.as_ptr(), std::ptr::null_mut());
    if handle.is_null() {
        return Err("test core init failed".into());
    }
    writeln!(output, "ready")?;
    output.flush()?;
    for line in input {
        let request = CString::new(line?)?;
        let result = weiyi_core_dispatch_json(handle, request.as_ptr());
        if result.is_null() {
            return Err("empty FFI response".into());
        }
        let wrote = output.write_all(unsafe { CStr::from_ptr(result) }.to_bytes());
        weiyi_core_free_string(result);
        wrote?;
        writeln!(output)?;
        output.flush()?;
    }
    weiyi_core_shutdown(handle);
    Ok(())
}
