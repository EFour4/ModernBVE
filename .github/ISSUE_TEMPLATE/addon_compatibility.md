---
name: Add-on compatibility
about: Report a route, train or ATS plugin difference
title: "[Compatibility] "
labels: bug
---

## What happened?

Describe the expected and actual behavior. Include reproducible steps, the launch command or settings, station, direction and track position in metres.

Which feature or file fails? Include any parser line number, beacon, signal aspect or cab indication involved.

## Environment

- ModernBVE version (`ModernBVE.exe --version`)
- Windows version and build, or macOS/Linux version and CPU architecture
- For experimental ports, include MoltenVK version or Wayland/X11 session
- CPU, memory, GPU, VRAM and driver version
- Backend (Vulkan, DX12 or DX11) and `--rt` (auto, on or off)
- Resolution, system DPI and UI scale

## Content and comparison

- Route and train names, versions and public links
- Plugin name, version and type (Win32 x86, .NET or none)
- Result with `--no-plugins`, if applicable
- Result at the same location in official OpenBVE 1.14.1.4, or untested

## Evidence

Attach F9 load messages, F10 diagnostic screenshots and relevant logs. Remove personal paths and credentials. Please do not attach proprietary plugins, private add-ons or entire UserData folders.
