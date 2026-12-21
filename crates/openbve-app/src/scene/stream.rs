//! One page in flight. File access, decoding, meshlets, mips, shader
//! translation and bytecode compilation live on the loader thread. Only
//! the owning render thread touches driver handles or swaps active pages.
use super::*;
use crate::assets::{Assets, PAGE_MARGIN, Playback, sky_changed};
use openbve_render::{
    PreparedTextures, TextureUpload,
    lighting::{BlasKey, LightingPath, PageUpload},
};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

#[derive(Clone, Copy)]
struct Request {
    center: f64,
    exterior: bool,
    separate: bool,
    foreground: bool,
}

/// Placements extend one viewing distance beyond the normal page margin.
/// Spend that overlap on late uploads, never on unbounded fast-forward.
pub struct PageCoverage {
    pub(super) center: f64,
    pub(super) viewing: f64,
}

impl PageCoverage {
    pub fn outside(&self, z: f64) -> bool {
        (self.center - z).abs() > self.hold_distance()
    }
    pub fn leaving(&self, position: f64, speed: f64) -> bool {
        self.outside(position) && (position - self.center) * speed > 0.
    }
    // Rapid POI jumps or returning to the cab can leave both pages far
    // ahead of the camera. Waiting for their overlap would block forever.
    fn misses_both(&self, incoming: f64, camera: f64) -> bool {
        (self.center - camera).abs() >= self.hold_distance()
            && (incoming - camera).abs() >= self.hold_distance()
    }

    fn hold_distance(&self) -> f64 {
        crate::assets::page_reserve(self.viewing)
    }

    pub fn time_factor(&self, position: f64, speed: f64, requested: f64) -> f64 {
        let distance = position - self.center;
        let margin = stride_margin(self.viewing);
        let hold = self.hold_distance();
        // Keep full acceleration across the first half of the reserve zone so
        // 5x travel does not blink or slam to 1x right at the midpoint swap.
        let throttle = margin + 0.5 * (hold - margin);
        if requested <= 1. || distance * speed <= 0. || distance.abs() < throttle {
            return requested;
        }
        if distance.abs() >= hold {
            return 0.;
        }
        1.
    }

    /// Pages carry a single background. When the next Track.Back is just
    /// beyond the normal target, prefetch across it instead of discarding a
    /// freshly built page and rebuilding the same corridor at the boundary.
    /// Keep some overlap in reserve, including for a short viewing distance.
    fn sky_target(&self, route: &Route, position: f64, next: f64) -> f64 {
        if next == position || (position - self.center).abs() >= self.hold_distance() {
            return position;
        }
        let margin = stride_margin(self.viewing);
        let radius = (2. * margin).min(self.hold_distance() - margin * 0.25);
        let sign = (next - self.center).signum();
        let end = self.center + sign * radius;
        if (end - position) * sign <= 0. {
            return position;
        }
        let events = &route.events;
        let first = events.partition_point(|e| e.position.0 <= position.min(end));
        let last = events.partition_point(|e| e.position.0 <= position.max(end));
        let crossing = |e: &openbve_formats::route::PlacedEvent| {
            if !matches!(e.kind, openbve_formats::route::Event::Background(_)) {
                return None;
            }
            // The reference selects the new background at the event itself.
            let z = if sign > 0. {
                e.position.0
            } else {
                e.position.0.next_down()
            };
            sky_changed(route, position, z).then_some(z)
        };
        let mut nearby = events[first..last].iter();
        let boundary = if sign > 0. {
            nearby.find_map(crossing)
        } else {
            nearby.rev().find_map(crossing)
        };
        match boundary {
            Some(z) if sky_changed(route, z, next) => z,
            None if sky_changed(route, position, next) => end,
            _ => next,
        }
    }
}

struct Prepared {
    single_view: Option<bool>,
    atlas: MeshAtlas,
    textures: PreparedTextures,
    assets: Playback,
    models: Models,
    keys: Vec<BlasKey>,
}
struct Queued<D: AccelerationDevice> {
    page: Resident<D>,
    textures: TextureUpload<D>,
    keys: Vec<BlasKey>,
    total_keys: usize,
    total_bytes: u64,
    idle_since: Option<std::time::Instant>,
}

/// The same per-frame quota cannot keep up at both 60 and 15 FPS. Track
/// actual metres per redraw, including accelerated driving, rather than
/// assuming a particular simulation tick or display refresh rate.
#[derive(Default)]
struct PagePace {
    last: Option<f64>,
    metres: f64,
    build_ms: f64,
    last_anchor: Option<(f64, std::time::Instant)>,
    anchor_speed: f64,
}

impl PagePace {
    // A DX12 batch is one upload and one asynchronous submission. Large
    // commuter pages can need 19k builds. At 20 frames/s, 32 per frame
    // would take 30 seconds, even before allowing for texture transfers.
    const MAX_BATCH: usize = 256;
    const UPLOAD_BYTES: u64 = 8 << 20;
    const MAX_UPLOAD_BYTES: u64 = 64 << 20;

    fn dx12_batch(keys: usize, frames_left: usize) -> usize {
        // Keep one in four frames available for delayed fence completion.
        let available = frames_left - frames_left / 4;
        keys.div_ceil(available.max(1)).clamp(64, Self::MAX_BATCH)
    }

    fn upload_bytes(remaining: u64, frames_left: usize) -> u64 {
        // Keep one in four frames for headroom and ramp uploads from 8 MiB up
        // to 64 MiB/frame when 5x travel or a late page narrows the overlap.
        let available = (frames_left - frames_left / 4).max(1) as u64;
        remaining
            .div_ceil(available)
            .clamp(Self::UPLOAD_BYTES, Self::MAX_UPLOAD_BYTES)
    }

    // Use the latest retired streaming batch. Keep headroom for driver
    // variance below 1.5 ms, independent of visible TLAS construction.
    fn build_limit(&self) -> usize {
        if self.build_ms > 1.25 {
            32
        } else if self.build_ms > 0.8 {
            64
        } else {
            128
        }
    }

    fn observe(&mut self, position: f64) {
        if let Some(ms) = openbve_rhi::profile::last_gpu_ms(openbve_rhi::profile::Pass::Build) {
            self.build_ms = ms.max(self.build_ms * 0.85);
        }
        if let Some(previous) = self.last.replace(position) {
            self.metres += ((position - previous).abs() - self.metres) * 0.125;
        }
    }

    fn observe_anchor(&mut self, track_anchor: Option<f64>) -> f64 {
        let Some(z) = track_anchor else {
            self.last_anchor = None;
            self.anchor_speed = 0.;
            return 0.;
        };
        let now = std::time::Instant::now();
        if let Some((prev_z, prev_t)) = self.last_anchor.replace((z, now)) {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt > 0.001 && dt < 0.5 {
                let dz = z - prev_z;
                if dz.abs() < 1e-4 {
                    self.anchor_speed *= (1. - 6. * dt).max(0.);
                    if self.anchor_speed.abs() < 0.5 {
                        self.anchor_speed = 0.;
                    }
                } else {
                    let instant = (dz / dt).clamp(-60., 60.);
                    if self.anchor_speed * instant < 0. {
                        self.anchor_speed = instant;
                    } else {
                        self.anchor_speed += (instant - self.anchor_speed) * 0.35;
                    }
                }
            } else if dt >= 0.5 {
                self.anchor_speed = 0.;
            }
        }
        self.anchor_speed
    }

    fn frames_left(&self, from: f64, to: f64, position: f64) -> usize {
        // Aim to be ready at the midpoint of the overlap, keeping the
        // remaining margin in reserve for occasional slow frames.
        let distance = ((to - from) * 0.5 + (from - position)) * (to - from).signum();
        if distance <= 0. {
            1
        } else if self.metres > 0. {
            ((distance / self.metres) as usize).max(1)
        } else {
            usize::MAX
        }
    }
}

pub struct Streaming<D: AccelerationDevice> {
    cache: crate::assets::PageCache,
    request: Option<Request>,
    loader: Option<Receiver<Result<Prepared>>>,
    staging: Option<(Prepared, PageUpload<D>)>,
    queued: Option<Queued<D>>,
    retired: Option<RoutePage<'static, D>>,
    old_materials: Option<TextureUpload<D>>,
    retiring: Option<Retiring>,
    progress: Arc<AtomicU8>,
    pace: PagePace,
}

/// Peak residency at a page swap, compared once the old page is released.
struct Retiring {
    center: f64,
    started: std::time::Instant,
    blas: usize,
    peak: Option<openbve_rhi::MemoryReport>,
}

fn release_summary(
    retiring: &Retiring,
    after: Option<openbve_rhi::MemoryReport>,
) -> (crate::debug::Level, String) {
    let elapsed = retiring.started.elapsed().as_secs_f64() * 1000.;
    let Some((peak, after)) = retiring.peak.zip(after) else {
        return (
            crate::debug::Level::Info,
            format!(
                "retired page {:.1} m released {} BLAS in {elapsed:.0} ms",
                retiring.center, retiring.blas
            ),
        );
    };
    let freed = peak.tracked_device.saturating_sub(after.tracked_device);
    // Material arrays return through their loader thread, slightly later.
    let level = if after.over_budget() {
        crate::debug::Level::Warn
    } else {
        crate::debug::Level::Info
    };
    (
        level,
        format!(
            "retired page {:.1} m released {} BLAS in {elapsed:.0} ms, tracked device {} -> {} MiB (freed {} MiB, allocations {} -> {}), {}",
            retiring.center,
            retiring.blas,
            peak.tracked_device >> 20,
            after.tracked_device >> 20,
            freed >> 20,
            peak.allocations,
            after.allocations,
            after.summary()
        ),
    )
}
impl<D: AccelerationDevice> Default for Streaming<D> {
    fn default() -> Self {
        Self {
            cache: Default::default(),
            request: None,
            loader: None,
            staging: None,
            queued: None,
            retired: None,
            old_materials: None,
            retiring: None,
            progress: Arc::default(),
            pace: PagePace::default(),
        }
    }
}
impl<D: AccelerationDevice> Streaming<D> {
    /// Cancel any in-flight prefetch and discard staged/retiring GPU work
    /// while preserving the session's decoded CPU source cache (`PageCache`).
    pub(super) fn reposition(&mut self) {
        self.progress.store(u8::MAX, Ordering::Release);
        self.request = None;
        self.loader = None;
        self.staging = None;
        self.queued = None;
        self.retired = None;
        self.old_materials = None;
        self.retiring = None;
        self.progress = Arc::default();
        self.pace = PagePace::default();
    }

    /// Cancel an obsolete background prefetch while keeping the active
    /// resident page and the session source cache intact.
    pub(super) fn cancel_in_flight(&mut self) {
        self.progress.store(u8::MAX, Ordering::Release);
        self.request = None;
        self.loader = None;
        self.staging = None;
        self.queued = None;
        self.progress = Arc::default();
        self.pace = PagePace::default();
    }
}

impl<D: AccelerationDevice> Drop for Streaming<D> {
    fn drop(&mut self) {
        // Never join a disk worker on the GUI thread. The worker notices
        // cancellation at the next phase boundary and drops its own data.
        self.progress.store(u8::MAX, Ordering::Release);
    }
}

fn prepare<D: AccelerationDevice>(
    sources: Sources,
    cache: crate::assets::PageCache,
    route: Arc<Route>,
    train: TrainDat,
    request: Request,
    progress: &AtomicU8,
    inline: bool,
) -> Result<Prepared> {
    let update = |n| -> Result<()> {
        anyhow::ensure!(
            progress.fetch_max(n, Ordering::Acquire) != u8::MAX,
            "page load cancelled"
        );
        Ok(())
    };
    let mut assets = Assets::with_viewing(sources.viewing);
    assets.set_legacy_lighting(sources.legacy_lighting);
    assets.set_foreground(request.foreground);
    assets.reuse_sources(cache.clone(), sources.page_target);
    update(2)?;
    // Train.OpenBve/Plugin.cs creates both car sections on load. Changing
    // F1/F2 must not replace an in-flight route page or display a box car
    // while the same route is decoded and uploaded for a second time.
    let single_view = request.separate.then_some(request.exterior);
    let mut atlas = assets.begin_page(
        sources
            .consist
            .as_ref()
            .filter(|_| single_view != Some(false)),
    );
    update(9)?;
    if let Some(path) = &sources.route {
        assets.load_route(&mut atlas, &route, path, request.center)?;
    }
    update(25)?;
    if single_view != Some(true)
        && let Some(path) = &sources.train
    {
        let interior = sources
            .consist
            .as_ref()
            .and_then(|c| c.driver_view.animated.as_deref());
        assets.load_cab(&mut atlas, interior.unwrap_or(path), sources.live_panel)?;
        if let Some(consist) = &sources.consist {
            assets.load_interiors(&mut atlas, consist, sources.live_panel)?;
        }
    }
    assets.load_timetables(&route, sources.train.as_deref())?;
    let pinned = assets.pinned_images(request.center);
    let focus = assets.train_images(&route, request.center);
    let detail = assets.detail_images(&route, request.center);
    let models = Models::build(&mut atlas, &train)?;
    let mut keys = Vec::new();
    if inline {
        keys = assets.prewarm_keys();
        for mesh in [
            &models.bed,
            &models.rail,
            &models.ground,
            &models.platform,
            &models.body,
            &models.underframe,
            &models.marker,
            &models.signal,
        ] {
            keys.push(BlasKey::new(mesh, None));
        }
    }
    update(35)?;
    let started = std::time::Instant::now();
    let stats_before = openbve_formats::derived_cache::global_stats();
    let mut images = assets.take_images();
    let mut image_keys = assets.take_image_keys();
    let mut fixed = pinned
        .iter()
        .chain(&focus)
        .chain(&detail)
        .map(|id| id.0)
        .collect::<std::collections::HashSet<_>>();
    let mut compressed = std::collections::HashSet::new();
    if sources.bc7 {
        for (i, image) in images.iter_mut().enumerate() {
            if !fixed.contains(&i) {
                openbve_render::texture::preview_bc7(image)?;
                if let Some(slot) = image_keys.get_mut(i) {
                    *slot = Some(openbve_render::TextureCacheKey::from_image(image, true));
                }
                compressed.insert(i);
            }
        }
    }
    let _ = assets.finish_sources();
    let count = images.len();
    let derived_store = openbve_formats::derived_cache::global();
    let textures = match PreparedTextures::prioritized_with_plan(
        images,
        openbve_render::TexturePreparePlan {
            target: sources.page_target,
            budget: sources.budget,
            pinned: &pinned,
            focus: &focus,
            detail: &detail,
            foreground: request.foreground,
            cache_keys: Some(&image_keys),
            store: derived_store.as_deref(),
        },
    ) {
        Err(
            error @ (openbve_render::RenderError::MaterialBudget { .. }
            | openbve_render::RenderError::Invalid("texture array dimensions")),
        ) if !request.separate && sources.consist.is_some() => {
            // A large add-on may exceed the layer count or require more
            // than the adapter budget for a joint page. Keep the budget
            // and pinned instrument resolution, retry only the active view.
            eprintln!("Loading train views separately: {error}");
            drop((atlas, assets, keys));
            return prepare::<D>(
                sources,
                cache,
                route,
                train,
                Request {
                    separate: true,
                    ..request
                },
                progress,
                inline,
            );
        }
        result => result?,
    };
    if let Some(store) = &derived_store {
        let _ = store.flush_index();
    }

    update(50)?;
    let stats_after = openbve_formats::derived_cache::global_stats();
    let mip_hits = stats_after.mip_hits.saturating_sub(stats_before.mip_hits);
    let mip_misses = stats_after
        .mip_misses
        .saturating_sub(stats_before.mip_misses);
    let residency = textures.residency();
    fixed.retain(|&id| {
        residency
            .get(id)
            .is_some_and(|r| r.native[0] <= r.extent[0] && r.native[1] <= r.extent[1])
    });
    crate::debug::info(
        "texture",
        format!(
            "page {:.1} m, {count} RGBA8 images, {} MiB, {} pinned, {} reduced, BC7 roundtrip={}, mip preparation {:.2} ms (derived mip cache hits={mip_hits} misses={mip_misses})",
            request.center,
            textures.bytes() >> 20,
            fixed.len(),
            residency
                .iter()
                .filter(|l| l.native[0] > l.extent[0] || l.native[1] > l.extent[1])
                .count(),
            sources.bc7,
            started.elapsed().as_secs_f64() * 1000.
        ),
    );
    let started = std::time::Instant::now();
    textures.compile_for::<D>()?;
    crate::debug::info(
        "rhi",
        format!(
            "material shader {:.2} ms",
            started.elapsed().as_secs_f64() * 1000.
        ),
    );
    update(55)?;
    eprintln!(
        "Scene at {:.1} m, {count} images ({} MiB resident, {} pinned), {} triangles",
        request.center,
        textures.bytes() >> 20,
        pinned.len(),
        atlas.indices().len() / 3
    );
    let mut assets = assets.playback();
    assets.residency = residency;
    assets.pinned = fixed;
    assets.bc7_roundtrip = compressed;
    for (i, layer) in assets.residency.iter().enumerate() {
        crate::debug::log(
            crate::debug::Level::Debug,
            "texture",
            format!("{:?} {layer:?}", assets.paths.get(&i)),
        );
    }
    Ok(Prepared {
        single_view,
        atlas,
        textures,
        assets,
        models,
        keys,
    })
}

impl<D: AccelerationDevice + DesktopDevice> Graphics<'_, D> {
    pub(super) fn page_covers(&self, page: &Resident<D>, z: f64, exterior: bool) -> bool {
        page.single_view.is_none_or(|view| view == exterior)
            && !PageCoverage {
                center: page.center,
                viewing: self.sources.viewing.metres(),
            }
            .outside(z)
            && !sky_changed(&self.route, page.center, z)
    }

    pub(super) fn can_park_page(&self, page: &Resident<D>) -> bool {
        standby_allowed(
            page.single_view.is_none(),
            self.sources.page_target,
            self.sources.budget,
            self.device.memory_report().is_some_and(|m| m.over_budget()),
        )
    }

    pub(super) fn drop_standby(&mut self, reason: &str) {
        let Some(standby) = self.standby.take() else {
            return;
        };
        let blas = standby.page.page.resident_blas();
        let center = standby.page.center;
        drop(standby.materials);
        drop(standby.page.page);
        let _ = std::thread::Builder::new()
            .name("release-standby".into())
            .spawn(move || drop((standby.page.assets, standby.page.models)));
        crate::debug::info(
            "rhi",
            format!(
                "released standby page {center:.1} m ({reason}, {blas} BLAS), {}",
                self.device
                    .memory_report()
                    .map_or_else(|| "unreported".into(), |m| m.summary())
            ),
        );
    }

    pub(super) fn try_swap_standby(&mut self, z: f64, exterior: bool, reset_jump: bool) -> bool {
        if !self
            .standby
            .as_ref()
            .is_some_and(|standby| self.page_covers(&standby.page, z, exterior))
        {
            return false;
        }
        let Some(mut standby) = self.standby.take() else {
            return false;
        };
        let target_center = standby.page.center;
        self.last_camera = None;
        self.previous.clear();
        if reset_jump {
            self.overlay.reposition();
        }
        self.streaming.cancel_in_flight();
        if let Some(mut old) = self.resident.take() {
            let old_center = old.center;
            let keep_old = self.can_park_page(&old);
            if reset_jump {
                standby.page.assets.reset_for_jump();
            } else {
                standby.page.assets.continue_cab(&mut old.assets);
            }
            if keep_old {
                self.renderer.swap_parked_materials(&mut standby.materials);
                let restored = standby.page;
                standby.page = old;
                self.resident = Some(restored);
                self.standby = Some(standby);
            } else {
                self.renderer.install_parked_materials(standby.materials);
                self.resident = Some(standby.page);
                drop(old.page);
                let _ = std::thread::Builder::new()
                    .name("release-page".into())
                    .spawn(move || drop((old.assets, old.models)));
            }
            crate::debug::info(
                "rhi",
                format!(
                    "instant standby swap {old_center:.1} -> {target_center:.1} m (kept_previous={keep_old})"
                ),
            );
        } else {
            if reset_jump {
                standby.page.assets.reset_for_jump();
            }
            self.renderer.install_parked_materials(standby.materials);
            self.resident = Some(standby.page);
            crate::debug::info(
                "rhi",
                format!("instant standby restore {target_center:.1} m"),
            );
        }
        true
    }

    pub(super) fn park_and_reposition(&mut self, reset_overlay: bool) {
        let can_park = self
            .resident
            .as_ref()
            .is_some_and(|active| self.can_park_page(active));
        if !can_park {
            self.reposition();
            return;
        }
        self.drop_standby("replaced by newer standby");
        self.streaming.reposition();
        self.last_camera = None;
        self.previous.clear();
        if reset_overlay {
            self.overlay.reposition();
        }
        if let Some(page) = self.resident.take() {
            let center = page.center;
            let materials = self.renderer.park_page_materials();
            self.standby = Some(Standby { page, materials });
            crate::debug::info(
                "rhi",
                format!(
                    "parked standby page {center:.1} m, {}",
                    self.device
                        .memory_report()
                        .map_or_else(|| "unreported".into(), |m| m.summary())
                ),
            );
        }
    }

    pub fn loading_progress(&self) -> u8 {
        self.streaming.progress.load(Ordering::Relaxed).min(100)
    }
    pub fn preload(&mut self, train: &Train, exterior: bool, anchor: Option<f64>) -> Result<bool> {
        let target = anchor.unwrap_or_else(|| train.position());
        if self.resident.is_none() && self.try_swap_standby(target, exterior, false) {
            return Ok(self.device.uploads_ready()?);
        }
        if self
            .streaming
            .request
            .is_some_and(|q| q.center != target || q.exterior != exterior)
        {
            if self.resident.is_none() {
                self.streaming.reposition();
            } else {
                self.reposition();
            }
        }
        if self.resident.is_none() {
            self.advance_stream(train, exterior, false, anchor, 1.)?;
        }
        Ok(self.resident.is_some() && self.device.uploads_ready()?)
    }
    pub(super) fn incoming_covers(&self, z: f64, exterior: bool) -> bool {
        let Some(request) = self.streaming.request else {
            return false;
        };
        let incoming = PageCoverage {
            center: request.center,
            viewing: self.sources.viewing.metres(),
        };
        !incoming.outside(z)
            && (!request.separate || request.exterior == exterior)
            && !sky_changed(&self.route, request.center, z)
    }
    pub(super) fn stream_frame(
        &mut self,
        train: &Train,
        exterior: bool,
        track_anchor: Option<f64>,
        interactive: bool,
        speed_factor: f64,
    ) -> Result<()> {
        let z = track_anchor.unwrap_or_else(|| train.position());
        // Headless and direct test renders have no window preload events.
        // Interactive frames must never discard a covering in-flight page or
        // block the window thread in rx.recv() when a page arrives late.
        let outside = self.coverage().is_some_and(|p| p.outside(z));
        if outside && !self.incoming_covers(z, exterior) {
            if !interactive {
                if !self.try_swap_standby(z, exterior, false) {
                    self.park_and_reposition(false);
                }
            } else if self.streaming.request.is_some() {
                // Drop only an obsolete request for a different corridor; keep
                // the active resident page and session source cache until
                // needs_loading() enters the loading gate on the next redraw.
                self.streaming.cancel_in_flight();
            }
        }
        let blocking = self.resident.is_none() || (!interactive && outside);
        let before = std::time::Instant::now();
        let stage = if self
            .streaming
            .queued
            .as_ref()
            .is_some_and(|p| p.textures.remaining_bytes() != 0)
        {
            "upload"
        } else if self.streaming.queued.is_some() {
            "blas/swap"
        } else if self.streaming.staging.is_some() {
            "mesh"
        } else if self.streaming.retired.is_some() || self.streaming.old_materials.is_some() {
            "retire"
        } else {
            "prepare"
        };
        let result = self.advance_stream(train, exterior, blocking, track_anchor, speed_factor);
        if !blocking
            && before.elapsed().as_millis() >= 4
            && std::env::var_os("OPENBVE_PAGE_PROFILE").is_some()
        {
            eprintln!(
                "page {stage} {:.3} ms",
                before.elapsed().as_secs_f64() * 1000.
            );
        }
        result
    }
    fn advance_stream(
        &mut self,
        train: &Train,
        exterior: bool,
        blocking: bool,
        track_anchor: Option<f64>,
        speed_factor: f64,
    ) -> Result<()> {
        let z = track_anchor.unwrap_or_else(|| train.position());
        if self.standby.is_some() && self.device.memory_report().is_some_and(|m| m.over_budget()) {
            self.drop_standby("vram pressure");
        }
        let stream = &mut self.streaming;
        let anchor_speed = stream.pace.observe_anchor(track_anchor);
        let speed = if track_anchor.is_some() {
            anchor_speed
        } else {
            train.speed() * speed_factor.max(1.)
        };
        stream.pace.observe(z);
        let old_materials = stream.old_materials.take();
        if let Some(page) = stream.retired.as_mut() {
            let pressured = self.device.memory_report().is_some_and(|m| m.over_budget());
            if let Some(limit) = retire_limit(old_materials.is_some(), pressured)
                && page.retire(limit)
            {
                stream.retired = None;
                if let Some(retiring) = stream.retiring.take() {
                    let (level, message) = release_summary(&retiring, self.device.memory_report());
                    crate::debug::log(level, "rhi", message);
                }
            }
        }
        drop(old_materials);
        let request = if let Some(request) = stream.request {
            request
        } else {
            let mut center = z;
            if let Some(active) = &self.resident {
                let switched = active.single_view.is_some_and(|view| view != exterior);
                if !switched && !sky_changed(&self.route, active.center, z) {
                    if self.sources.route.is_none() {
                        return Ok(());
                    }
                    let margin = stride_margin(self.sources.viewing.metres());
                    if track_anchor.is_some()
                        && ((speed.abs() < 1. && (active.center - z).abs() < margin)
                            || (speed.abs() >= 1. && (active.center - z).abs() < margin * 0.35))
                    {
                        return Ok(());
                    }
                    let Some(next) = prefetch(active.center, z, speed, margin) else {
                        return Ok(());
                    };
                    center = PageCoverage {
                        center: active.center,
                        viewing: self.sources.viewing.metres(),
                    }
                    .sky_target(&self.route, z, next);
                }
            }
            let foreground = self.resident.is_none();
            let request = Request {
                center,
                exterior,
                separate: self
                    .resident
                    .as_ref()
                    .is_some_and(|active| active.single_view.is_some()),
                foreground,
            };
            if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
                eprintln!("request center={center:.1} at {z:.1} m");
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let progress = Arc::<AtomicU8>::default();
            stream.progress = progress.clone();
            let sources = self.sources.clone();
            let cache = stream.cache.clone();
            let spec = train.specification().clone();
            let route = self.route.clone();
            let inline = self.renderer.path() == LightingPath::Inline;
            std::thread::Builder::new()
                .name("route-page".into())
                .spawn(move || {
                    if !foreground {
                        openbve_rhi::hardware::background();
                    }
                    let result =
                        prepare::<D>(sources, cache, route, spec, request, &progress, inline);
                    let _ = tx.try_send(result);
                })
                .context("starting route page worker")?;
            stream.request = Some(request);
            stream.loader = Some(rx);
            request
        };
        let loading_gate = !blocking && self.resident.is_none();
        // Keep the OS event loop pumping at ~40 Hz during foreground loading
        // gates while saturating PCIe texture uploads and BLAS builds.
        let slice_deadline =
            loading_gate.then(|| std::time::Instant::now() + std::time::Duration::from_millis(25));
        // During the loading gate only staging chunks are bounded, not bytes per driving frame.
        let frames_left = self.resident.as_ref().map_or(1, |resident| {
            stream.pace.frames_left(resident.center, request.center, z)
        });
        let budget = if blocking || loading_gate {
            u64::MAX
        } else {
            PagePace::upload_bytes(PagePace::MAX_UPLOAD_BYTES, frames_left)
        };
        if let Some(rx) = &stream.loader {
            let mut work = if blocking {
                rx.recv().context("route loader disconnected")??
            } else {
                match rx.try_recv() {
                    Ok(result) => result?,
                    Err(TryRecvError::Empty) => return Ok(()),
                    Err(TryRecvError::Disconnected) => anyhow::bail!("route loader disconnected"),
                }
            };
            stream.loader = None;
            if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
                eprintln!("prepared center={:.1} at {z:.1} m", request.center);
            }
            // Never hold three GPU pages at once: drop standby before starting
            // GPU uploads when an active resident page already occupies a slot,
            // or whenever VRAM is already over budget.
            if self.standby.is_some()
                && (self.resident.is_some()
                    || self.device.memory_report().is_some_and(|m| m.over_budget()))
            {
                let reason = if self.resident.is_some() {
                    "new prefetch upload"
                } else {
                    "vram pressure before upload"
                };
                self.drop_standby(reason);
            }
            let stream = &mut self.streaming;
            let atlas = std::mem::take(&mut work.atlas);
            stream.staging = Some((work, PageUpload::new(atlas)));
        }
        let stream = &mut self.streaming;
        if !blocking && !self.device.uploads_ready()? {
            return Ok(());
        }
        if let Some((_, upload)) = stream.staging.as_mut() {
            let Some(page) = upload.advance(self.device, budget)? else {
                return Ok(());
            };
            let (work, _) = stream.staging.take().context("missing mesh transfer")?;
            stream.queued = Some(Queued {
                page: Resident {
                    center: request.center,
                    single_view: work.single_view,
                    page,
                    assets: work.assets,
                    models: work.models,
                },
                total_bytes: work.textures.bytes(),
                textures: work.textures.begin_upload(),
                total_keys: work.keys.len(),
                keys: work.keys,
                idle_since: None,
            });
            if !blocking && !loading_gate {
                return Ok(());
            }
        }
        loop {
            let mut drop_standby_for_pressure = false;
            let done = {
                let queued = self
                    .streaming
                    .queued
                    .as_mut()
                    .context("missing page upload")?;
                // Keep staging chunks <= 64 MiB so DX12's 3-slot staging pool reuses
                // upload buffers across the 25 ms foreground loading burst.
                let texture_budget = if blocking || loading_gate {
                    PagePace::MAX_UPLOAD_BYTES
                } else {
                    PagePace::upload_bytes(queued.textures.remaining_bytes(), frames_left)
                };
                if queued.textures.advance(self.device, texture_budget)? {
                    true
                } else {
                    if self.standby.is_some()
                        && self.device.memory_report().is_some_and(|m| m.over_budget())
                    {
                        drop_standby_for_pressure = true;
                    } else if !blocking {
                        let remaining = queued.textures.remaining_bytes();
                        self.streaming.progress.store(
                            80 - (25 * remaining / queued.total_bytes.max(1)) as u8,
                            Ordering::Relaxed,
                        );
                    }
                    false
                }
            };
            if done {
                break;
            }
            if drop_standby_for_pressure {
                self.drop_standby("vram pressure during upload");
                if blocking {
                    continue;
                }
                return Ok(());
            }
            if blocking || slice_deadline.is_some_and(|end| std::time::Instant::now() < end) {
                std::thread::sleep(std::time::Duration::from_micros(200));
                continue;
            }
            return Ok(());
        }
        let stream = &mut self.streaming;
        let queued = stream.queued.as_mut().context("missing page upload")?;
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Build);
        // Do not record BLAS builds while the loader is submitting texture
        // copies. DX12 GPU validation serializes those queues under load.
        let vulkan =
            self.device.capabilities().feature_level == openbve_rhi::FeatureLevel::Vulkan13;
        let limit = if self.resident.is_none() {
            if vulkan { 64 } else { PagePace::MAX_BATCH }
        } else if vulkan {
            // Vulkan submits individual builds. Keep those submissions bounded.
            32
        } else {
            let needed = PagePace::dx12_batch(queued.keys.len(), frames_left);
            // Respect the per-frame GPU build budget during calm 1x travel,
            // but let urgent 5x or approaching-midpoint pages ramp up to MAX_BATCH
            // instead of stalling at 32 BLAS/frame for 20+ seconds.
            if frames_left <= 120 {
                needed
            } else {
                needed.min(stream.pace.build_limit())
            }
        };
        let prewarm_cpu_us = if blocking || loading_gate {
            12_000
        } else {
            1_000
        };
        if !blocking && !self.device.uploads_ready()? {
            return Ok(());
        }
        loop {
            if !queued.page.page.builds_ready(self.device)? {
                if blocking {
                    std::thread::yield_now();
                    continue;
                }
                if slice_deadline.is_some_and(|end| std::time::Instant::now() < end) {
                    std::thread::sleep(std::time::Duration::from_micros(200));
                    continue;
                }
                return Ok(());
            }
            if queued.keys.is_empty() {
                break;
            }
            queued.textures.prewarm_budgeted(
                self.device,
                &mut queued.page.page,
                &mut queued.keys,
                limit,
                prewarm_cpu_us,
            )?;
            stream.progress.store(
                99 - (19 * queued.keys.len() / queued.total_keys.max(1)) as u8,
                Ordering::Relaxed,
            );
            if !blocking {
                if slice_deadline.is_some_and(|end| std::time::Instant::now() < end) {
                    continue;
                }
                return Ok(());
            }
        }
        // During prefetch, continue drawing the previous complete page until
        // the train enters the overlap. Discard a stale result after a turn.
        if let Some(active) = &self.resident {
            let stale = queued.page.single_view.is_some_and(|view| view != exterior);
            let reverse = (request.center - z).abs()
                > stride_margin(self.sources.viewing.metres()) * 1.1
                && ((request.center - z) * speed < 0.
                    || (track_anchor.is_some() && speed.abs() < 1.))
                && (active.center - z).abs() < (request.center - z).abs();
            // A pending page can target a different sky after we pass a
            // short background section. Do not hold that page forever.
            let changed = sky_changed(&self.route, active.center, z);
            let incoming_differs = sky_changed(&self.route, request.center, z);
            let coverage = PageCoverage {
                center: active.center,
                viewing: self.sources.viewing.metres(),
            };
            // The page can be ready before the upcoming sky starts. Keep
            // it until the crossing, even after passing the nominal margin.
            let missed_sky = incoming_differs
                && (changed || (active.center - z).abs() >= coverage.hold_distance());
            if stale || reverse || missed_sky || coverage.misses_both(request.center, z) {
                stream.request = None;
                stream.queued = None;
                return Ok(());
            }
            if active.single_view.is_none_or(|view| view == exterior)
                && !changed
                && ((request.center - z).abs() >= (active.center - z).abs() || incoming_differs)
            {
                if speed.abs() < 0.1 && track_anchor.is_none() {
                    let idle = queued
                        .idle_since
                        .get_or_insert_with(std::time::Instant::now)
                        .elapsed()
                        .as_secs_f64();
                    let pressured = self.device.memory_report().is_some_and(|m| m.over_budget());
                    if should_drop_idle_queue(
                        idle,
                        (active.center - z).abs(),
                        stride_margin(self.sources.viewing.metres()),
                        pressured,
                    ) {
                        if let Some(dropped) = stream.queued.take() {
                            let peak = self.device.memory_report();
                            let blas = dropped.page.page.resident_blas();
                            crate::debug::info(
                                "rhi",
                                format!(
                                    "released idle prefetched page {:.1} m while stationary ({idle:.1} s, {blas} BLAS), {}",
                                    dropped.page.center,
                                    peak.map_or_else(|| "unreported".into(), |m| m.summary())
                                ),
                            );
                            if stream.retired.is_none() {
                                stream.retiring = Some(Retiring {
                                    center: dropped.page.center,
                                    started: std::time::Instant::now(),
                                    blas,
                                    peak,
                                });
                                stream.retired = Some(dropped.page.page);
                            }
                            drop(dropped.textures);
                            let _ = std::thread::Builder::new()
                                .name("release-page".into())
                                .spawn(move || drop((dropped.page.assets, dropped.page.models)));
                        }
                        stream.request = None;
                    }
                } else {
                    queued.idle_since = None;
                }
                return Ok(());
            }
        }
        let mut queued = stream.queued.take().context("prepared page")?;
        if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
            eprintln!("activate center={:.1} at {z:.1} m", request.center);
        }
        let old_materials = self.renderer.swap_textures(queued.textures)?;
        if let Some(previous) = &mut self.resident {
            queued.page.assets.continue_cab(&mut previous.assets);
        }
        if let Some(previous) = self.resident.replace(queued.page) {
            let train_z = train.position();
            let viewing = self.sources.viewing.metres();
            let previous_covers_train = previous.single_view.is_none()
                && !PageCoverage {
                    center: previous.center,
                    viewing,
                }
                .outside(train_z)
                && !sky_changed(&self.route, previous.center, train_z);
            let next_covers_train = !PageCoverage {
                center: request.center,
                viewing,
            }
            .outside(train_z)
                && !sky_changed(&self.route, request.center, train_z);
            let park_train_page = track_anchor.is_some()
                && previous_covers_train
                && !next_covers_train
                && self.standby.is_none()
                && standby_allowed(
                    previous.single_view.is_none(),
                    self.sources.page_target,
                    self.sources.budget,
                    self.device.memory_report().is_some_and(|m| m.over_budget()),
                );
            if park_train_page {
                match old_materials.into_parked() {
                    Ok(materials) => {
                        let center = previous.center;
                        self.standby = Some(Standby {
                            page: previous,
                            materials,
                        });
                        crate::debug::info(
                            "rhi",
                            format!(
                                "parked train page {center:.1} m during F3/F4 flight to {:.1} m",
                                request.center
                            ),
                        );
                    }
                    Err(_) => {
                        let _ = std::thread::Builder::new()
                            .name("release-page".into())
                            .spawn(move || drop((previous.assets, previous.models)));
                    }
                }
            } else {
                stream.old_materials = Some(old_materials);
                let peak = self.device.memory_report();
                crate::debug::info(
                    "rhi",
                    format!(
                        "page swap {:.1} -> {:.1} m, retiring {} BLAS, peak {}",
                        previous.center,
                        request.center,
                        previous.page.resident_blas(),
                        peak.map_or_else(|| "unreported".into(), |m| m.summary())
                    ),
                );
                stream.retiring = Some(Retiring {
                    center: previous.center,
                    started: std::time::Instant::now(),
                    blas: previous.page.resident_blas(),
                    peak,
                });
                stream.retired = Some(previous.page);
                let _ = std::thread::Builder::new()
                    .name("release-page".into())
                    .spawn(move || drop((previous.assets, previous.models)));
            }
        } else {
            stream.old_materials = Some(old_materials);
        }
        stream.request = None;
        stream.progress.store(100, Ordering::Relaxed);
        self.device.flush_pipeline_cache();
        Ok(())
    }
}

fn stride_margin(viewing: f64) -> f64 {
    PAGE_MARGIN.max(viewing * 0.375)
}

/// Permit parking a standby GPU page only when the active page fits in the
/// paired-page interactive budget (half the texture ceiling) and VRAM is not
/// oversubscribed.
fn standby_allowed(joint_view: bool, page_target: u64, budget: u64, over_budget: bool) -> bool {
    joint_view && page_target < budget && !over_budget
}

/// Bounded retirement spreads BLAS frees over redraws to avoid hitches.
/// Once the adapter is oversubscribed every redraw is slow, so release the
/// whole retired page at once instead of over hundreds of slow frames.
fn retire_limit(releasing_materials: bool, pressured: bool) -> Option<usize> {
    if pressured {
        Some(usize::MAX)
    } else if releasing_materials {
        None
    } else {
        Some(PagePace::MAX_BATCH)
    }
}

/// Drop a ready prefetched page that cannot activate while the train is
/// parked well inside the active page, freeing multi-GiB overlap VRAM.
fn should_drop_idle_queue(
    idle_seconds: f64,
    offset_from_active: f64,
    margin: f64,
    pressured: bool,
) -> bool {
    if offset_from_active > margin * 0.75 {
        return false;
    }
    pressured || idle_seconds >= 10.
}

fn prefetch(center: f64, z: f64, speed: f64, margin: f64) -> Option<f64> {
    let delta = z - center;
    if delta.abs() > 2. * margin {
        return Some(z);
    }
    // Both pages cover a full viewing distance for margin metres
    // either side of their centers. Keep half a margin of shared coverage
    // during steady travel, reducing repeated page builds by one third.
    if speed.abs() >= 1. {
        let direction = speed.signum();
        // Add up to seven seconds of high-speed travel without opening
        // a coverage gap between the two complete pages.
        let lead = (0.5 * margin + (speed.abs() - 20.).max(0.) * 7.).min(margin);
        let ahead = (delta * direction).clamp(lead, margin);
        return Some(center + direction * (margin + ahead));
    }
    if delta.abs() > margin {
        return Some(z);
    }
    // Avoid allocating another complete train/route page before departure.
    // Tiny signed brake drift must not start a multi-GiB reverse prefetch.
    if delta.abs() < 0.5 && speed.abs() < 0.1 {
        return None;
    }
    if delta.abs() < 0.5 {
        return Some(center + if speed < 0. { -margin } else { margin });
    }
    if delta * speed <= 0. {
        return None;
    }
    Some(center + delta.signum() * margin)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_next_background_before_old_coverage_expires() -> Result<()> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sky.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Texture.Background(13) day.png\nTexture.Background(14) night.png\nWith Track\n0,.Back 13\n2725,.Back 14\n4000,.Pitch 0",
            1,
        )?;
        // On the approach to Siu Hong, the usual 375 m stride ends just
        // before the background changes. Select the new sky ahead of time.
        let page = PageCoverage {
            center: 2301.6,
            viewing: 600.,
        };
        let incoming = page.sky_target(&route, 2200., 2676.6);
        assert!(sky_changed(&route, page.center, incoming));
        assert!(incoming < page.center + page.hold_distance());
        let reverse = PageCoverage {
            center: 3150.,
            viewing: 600.,
        };
        let incoming = reverse.sky_target(&route, 3200., 2775.);
        assert!(sky_changed(&route, reverse.center, incoming));
        assert!(incoming > reverse.center - reverse.hold_distance());
        let short = PageCoverage {
            center: 2350.,
            viewing: 200.,
        };
        let incoming = short.sky_target(&route, 2300., 2725.);
        assert!(!sky_changed(&route, short.center, incoming));
        assert!(incoming < short.center + short.hold_distance());
        Ok(())
    }
    #[test]
    fn oversubscribed_adapter_releases_the_retired_page_at_once() {
        assert_eq!(retire_limit(true, false), None);
        assert_eq!(retire_limit(false, false), Some(PagePace::MAX_BATCH));
        assert_eq!(retire_limit(true, true), Some(usize::MAX));
        assert_eq!(retire_limit(false, true), Some(usize::MAX));
    }
    #[test]
    fn stationary_idle_prefetch_releases_only_when_well_inside_active_page() {
        assert!(!should_drop_idle_queue(5., 100., 750., false));
        assert!(should_drop_idle_queue(10., 100., 750., false));
        assert!(should_drop_idle_queue(0., 100., 750., true));
        assert!(!should_drop_idle_queue(60., 600., 750., true));
    }
    #[test]
    fn dense_rt_page_scales_builds_to_the_remaining_redraws() {
        let keys = 19358;
        assert_eq!(PagePace::dx12_batch(keys, usize::MAX), 64);
        assert_eq!(PagePace::dx12_batch(keys, 1), 256);
        // 20 Hz, 100 remaining frames: the late page must finish within 5s.
        let mut remaining = keys;
        for frames in (1..=100).rev() {
            let count = PagePace::dx12_batch(remaining, frames);
            remaining = remaining.saturating_sub(count);
        }
        assert_eq!(remaining, 0);
    }
    #[test]
    fn accelerated_play_cannot_outrun_the_loaded_track() {
        for sign in [-1., 1.] {
            let mut page = PageCoverage {
                center: 1000.,
                viewing: 600.,
            };
            let speed = sign * 20.;
            let mut position = page.center;
            for _ in 0..180 {
                position += speed * 0.25 * page.time_factor(position, speed, 5.);
            }
            assert_eq!(position, 1000. + sign * 550.);
            assert_eq!(page.time_factor(position, -speed, 5.), 5.);
            assert_eq!(page.time_factor(position, speed, 1.), 1.);
            page.center += sign * 500.;
            assert_eq!(page.time_factor(position, speed, 5.), 5.);
        }
    }
    #[test]
    fn pacing_responds_to_train_travel_and_keeps_forward_and_reverse_overlap() {
        for sign in [-1., 1.] {
            let mut pace = PagePace::default();
            let center = 1000.;
            let next = prefetch(center, center, sign * 20., PAGE_MARGIN).unwrap_or_default();
            assert_eq!((next - center) * sign, 1.5 * PAGE_MARGIN);
            let switch = (center + next) * 0.5;
            assert!((switch - center).abs() < PAGE_MARGIN);
            assert!((switch - next).abs() < PAGE_MARGIN);
            pace.observe(center);
            assert_eq!(pace.frames_left(center, next, center), usize::MAX);
            for i in 1..=100 {
                pace.observe(center + sign * f64::from(i));
            }
            assert_eq!(pace.frames_left(center, next, center + sign * 100.), 87);
            assert_eq!(pace.frames_left(center, next, switch + sign), 1);
        }
    }
    #[test]
    fn returning_from_a_distant_camera_drops_obsolete_stream_requests() {
        let page = PageCoverage {
            center: 9000.,
            viewing: 600.,
        };
        assert!(page.misses_both(12_000., 1_000.));
        assert!(!page.misses_both(1_000., 1_000.));
        assert!(!page.misses_both(12_000., 9_000.));
    }

    #[test]
    fn prefetch_tracks_direction_and_handles_teleports() {
        assert_eq!(prefetch(1000., 1000., 0., PAGE_MARGIN), None);
        assert_eq!(prefetch(1000., 1000., -0.001, PAGE_MARGIN), None);
        assert_eq!(prefetch(1000., 1000., 0.5, PAGE_MARGIN), Some(1250.));
        assert_eq!(prefetch(1000., 1000., 35., PAGE_MARGIN), Some(1480.));
        assert_eq!(prefetch(1000., 1000., -50., PAGE_MARGIN), Some(500.));
        assert_eq!(prefetch(1000., 1100., 15., PAGE_MARGIN), Some(1375.));
        assert_eq!(prefetch(1000., 1100., -15., PAGE_MARGIN), Some(625.));
        assert_eq!(prefetch(1000., 900., -15., PAGE_MARGIN), Some(625.));
        assert_eq!(prefetch(1000., 1200., 0., PAGE_MARGIN), None);
        assert_eq!(prefetch(1000., 4800., 0., PAGE_MARGIN), Some(4800.));
        assert_eq!(prefetch(1000., 4800., 15., PAGE_MARGIN), Some(4800.));
        assert_eq!(prefetch(1250., 1125., 18., PAGE_MARGIN), Some(1625.));
    }

    #[test]
    fn upload_pacing_ramps_for_fast_travel_and_late_pages() {
        let page_bytes = 2048u64 << 20;
        // Calm 1x travel keeps the 8 MiB/frame baseline.
        assert_eq!(
            PagePace::upload_bytes(page_bytes, 600),
            PagePace::UPLOAD_BYTES
        );
        // 5x travel narrows frames_left and ramps upload bandwidth cleanly.
        assert!(PagePace::upload_bytes(page_bytes, 100) > PagePace::UPLOAD_BYTES);
        assert!(PagePace::upload_bytes(page_bytes, 100) < PagePace::MAX_UPLOAD_BYTES);
        // Late or waiting pages cap at 64 MiB/frame.
        assert_eq!(
            PagePace::upload_bytes(page_bytes, 1),
            PagePace::MAX_UPLOAD_BYTES
        );
        let page = PageCoverage {
            center: 1000.,
            viewing: 400.,
        };
        assert!(!page.leaving(1450., 20.));
        assert!(page.leaving(1451., 20.));
        assert!(!page.leaving(1451., -20.));
        // 5x stays full speed across the stride_margin swap boundary and only
        // steps down in the final half of the reserve zone before hold_distance.
        assert_eq!(page.time_factor(1250., 20., 5.), 5.);
        assert_eq!(page.time_factor(1349., 20., 5.), 5.);
        assert_eq!(page.time_factor(1350., 20., 5.), 1.);
        assert_eq!(page.time_factor(1450., 20., 5.), 0.);
    }

    #[test]
    fn track_camera_flight_velocity_tracks_direction_and_decays_at_rest() {
        let mut pace = PagePace::default();
        assert_eq!(pace.observe_anchor(Some(1000.)), 0.);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let forward = pace.observe_anchor(Some(1001.));
        assert!(
            forward > 1.,
            "expected positive flight velocity, got {forward}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        let reverse = pace.observe_anchor(Some(1000.));
        assert!(
            reverse < -1.,
            "expected negative flight velocity, got {reverse}"
        );
        assert_eq!(pace.observe_anchor(None), 0.);
    }

    #[test]
    fn standby_page_parking_respects_paired_budget_and_vram_pressure() {
        let budget = 8u64 << 30;
        assert!(standby_allowed(true, budget / 2, budget, false));
        assert!(!standby_allowed(false, budget / 2, budget, false));
        assert!(!standby_allowed(true, budget, budget, false));
        assert!(!standby_allowed(true, budget / 2, budget, true));
    }
}
