# Changelog

## ModernBVE v1.14.1.4rs beta 1

First public beta. Git tag `v1.14.1.4rs-beta.1`, Cargo version `1.14.1-rs.4.beta.1`.

### Added

- Updated orange ModernBVE icon and README artwork.
- Experimental macOS Apple Silicon and Linux x86_64 builds using Vulkan and SDL2. Gameplay on these platforms remains untested. ATS plugins require Windows.

- Classic route and train browser, localized menus, controls, review, route illustrations and HUD.
- Native Vulkan 1.3, DX12 and DX11 rendering with optional hardware ray queries and raster lighting.
- Streaming scenery, animated cabs, weather, 120 Hz train simulation and an out-of-process x86 ATS worker.
- Portable UI resources, executable-relative plugin and DXC discovery, and headless PNG captures.

### Fixed during testing

- Corrected overlapping cab digits, perceived speed, high-DPI rendering and station notifications.
- Matched the reference handling of stray periods and numeric station annotations without changing beacon placement.
- Corrected duplicate plugin initialization for the tested SP1900 manifest in the private session copy.

### Known limits

Some settings, specialist controls, plugin combinations and content formats remain incomplete. See [release notes](RELEASE_NOTES.md).
