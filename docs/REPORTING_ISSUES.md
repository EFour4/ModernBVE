# Reporting ModernBVE problems

1. Note the time, build from `ModernBVE.exe --version`, backend, driver, resolution, lighting preset and recent changes. Copy the complete MBVE code and the native code, including hexadecimal digits.
2. Keep the matching UTC `logs/crash-YYYYMMDD-HHMMSS.log` beside the executable. For a nonfatal problem, copy `logs/latest.log` **before restarting**. Take F9 and F10 screenshots if possible.
3. Record exact steps, route and train versions, station, direction, distance and camera. Try the same content in official OpenBVE 1.14.1.4. Report the result or say untested. If safe, compare with `--no-plugins`.
4. Review everything before sharing. The crash writer masks your profile directory and account name, but logs can still identify other folders, add-ons or system details. Remove private information. Never upload an endpoint token, plugin DLLs, UserData or route/train archives.
5. Open [ModernBVE’s issue chooser](https://github.com/EFour4/ModernBVE/issues/new/choose), choose Crash report or Bug report and attach the reviewed evidence. The Windows dialog can open the folder and chooser. It does not send any files. Please keep ModernBVE reports in this repository.

## Code guide

| Code | Meaning |
| --- | --- |
| MBVE-RHI-1001 | GPU hung, for example HRESULT 0x887A0006 |
| MBVE-RHI-1002 | Device removed or reset |
| MBVE-RHI-1003 | Vulkan device lost |
| MBVE-RHI-1004 | Graphics memory or residency limit |
| MBVE-RHI-1005 | Shader or pipeline creation |
| MBVE-RHI-1006 | Presentation or swapchain |
| MBVE-RHI-1007 | Ray tracing or acceleration structures |
| MBVE-RHI-1008 | Other graphics device failure |
| MBVE-FMT-2001 | Content or encoding failure |
| MBVE-SIM-3001 | Simulation failure |
| MBVE-ATS-4001 | Plugin or worker failure, including Win32 1114 |
| MBVE-AUD-5001 | Audio endpoint failure |
| MBVE-SYS-9001 | Rust panic |
| MBVE-SYS-9002 | Other fatal startup or runtime error |
| MBVE-SYS-9999 | Unhandled Windows exception, for example 0xC0000005 |

A pass breadcrumb indicates the last CPU recording stage. GPU execution may lag behind it. Native exception handling is best effort. Its reporting thread has a separate stack. A killed process or a failing disk can leave no report.
