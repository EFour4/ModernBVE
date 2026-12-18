//! Last-chance reporting runs on a reserved thread, independent of the failed renderer.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::Win32::{System::Diagnostics::Debug::*, UI::WindowsAndMessaging::*};
static CODE: AtomicU32 = AtomicU32::new(0);
static REPORTED: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes the exception pointers and owns the record for this callback.
    let Some(record) = (unsafe { info.as_ref().and_then(|p| p.ExceptionRecord.as_ref()) }) else {
        return 0;
    };
    if CODE
        .compare_exchange(
            0,
            record.ExceptionCode.0 as u32,
            Ordering::Release,
            Ordering::Relaxed,
        )
        .is_ok()
    {
        // Do not allocate, unwind or acquire application locks on the faulting stack.
        for _ in 0..12000 {
            if REPORTED.load(Ordering::Acquire) {
                break;
            }
            // SAFETY: Sleep takes only a bounded millisecond interval.
            unsafe { windows::Win32::System::Threading::Sleep(10) };
        }
    }
    0 // EXCEPTION_CONTINUE_SEARCH, retain Windows error reporting.
}
pub fn install(report: fn(u32)) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("native-fault".into())
        .spawn(move || {
            loop {
                let code = CODE.load(Ordering::Acquire);
                if code != 0 {
                    report(code);
                    REPORTED.store(true, Ordering::Release);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        })?;
    // SAFETY: process-lifetime system-ABI callback, no borrowed context.
    unsafe {
        SetUnhandledExceptionFilter(Some(filter));
    }
    Ok(())
}
pub fn dialog(text: &str) -> bool {
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    // SAFETY: synchronous, unowned dialog with two live nul-terminated strings.
    unsafe {
        MessageBoxW(
            None,
            windows::core::PCWSTR(wide.as_ptr()),
            windows::core::w!("ModernBVE"),
            MB_ICONERROR | MB_YESNO | MB_DEFBUTTON2,
        ) == IDYES
    }
}
