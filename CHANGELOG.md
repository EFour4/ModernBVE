# Changelog

## ModernBVE v1.14.1.4rs beta 2

Git tag `v1.14.1.4rs-beta.2`, Cargo version `1.14.1-rs.4.beta.2`.

### Added

- Experimental multi-bounce diffuse path tracing on Vulkan and DX12.
- Optional DX12 DLSS 4, DLAA, NVIDIA Ray Reconstruction, FSR 3 and frame generation. The Windows ZIP includes an installer for the vendor runtimes.
- F10 graphics mode reporting, frame timing logs and adjustable scenery streaming rates.

### Fixed

- Route and train address editing, drive navigation, folder history, logo corners and scaled menu hit testing.
- Missing track announcements, stale announcement state after jumps and needle resets at scenery boundaries.
- Late background changes, excessive ray tracing preparation work and loss of ambient lighting inside path-traced tunnels.

See the [release notes](RELEASE_NOTES.md) for screenshots, measurements and limitations.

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
