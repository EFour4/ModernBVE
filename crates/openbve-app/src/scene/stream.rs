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
}

struct Prepared {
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
}

pub struct Streaming<D: AccelerationDevice> {
    request: Option<Request>,
    loader: Option<Receiver<Result<Prepared>>>,
    staging: Option<(Prepared, PageUpload<D>)>,
    queued: Option<Queued<D>>,
    retired: Option<RoutePage<'static, D>>,
    old_materials: Option<TextureUpload<D>>,
    progress: Arc<AtomicU8>,
}
impl<D: AccelerationDevice> Default for Streaming<D> {
    fn default() -> Self {
        Self {
            request: None,
            loader: None,
            staging: None,
            queued: None,
            retired: None,
            old_materials: None,
            progress: Arc::default(),
        }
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
    let mut atlas = MeshAtlas::default();
    let mut assets = Assets::default();
    update(2)?;
    if let Some(path) = &sources.route {
        assets.load_route(&mut atlas, &route, path, request.center)?;
    }
    update(25)?;
    if request.exterior {
        if let Some(consist) = &sources.consist {
            assets.load_cars(&mut atlas, consist);
        }
    } else if let Some(path) = &sources.train {
        assets.load_cab(&mut atlas, path, sources.live_panel)?;
    }
    assets.load_timetables(&route, sources.train.as_deref())?;
    let pinned = assets.pinned_images();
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
            &models.marker,
            &models.signal,
        ] {
            keys.push(BlasKey::new(mesh, None));
        }
    }
    update(35)?;
    let images = assets.take_images();
    let count = images.len();
    let textures = PreparedTextures::new(images, sources.budget, &pinned)?;
    update(50)?;
    textures.compile_for::<D>()?;
    update(55)?;
    eprintln!(
        "Scene at {:.1} m, {count} images ({} MiB resident, {} pinned), {} triangles",
        request.center,
        textures.bytes() >> 20,
        pinned.len(),
        atlas.indices().len() / 3
    );
    Ok(Prepared {
        atlas,
        textures,
        assets: assets.playback(),
        models,
        keys,
    })
}

impl<D: AccelerationDevice + DesktopDevice> Graphics<'_, D> {
    pub fn loading_progress(&self) -> u8 {
        self.streaming.progress.load(Ordering::Relaxed).min(100)
    }
    pub fn preload(&mut self, train: &Train) -> Result<bool> {
        if self.resident.is_none() {
            self.advance_stream(train, false, false)?;
        }
        Ok(self.resident.is_some())
    }
    pub(super) fn stream_frame(&mut self, train: &Train, exterior: bool) -> Result<()> {
        // Headless and direct test renders have no window preload events.
        let blocking = self.resident.is_none();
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
        let result = self.advance_stream(train, exterior, blocking);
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
    fn advance_stream(&mut self, train: &Train, exterior: bool, blocking: bool) -> Result<()> {
        let z = train.position();
        let stream = &mut self.streaming;
        if stream.old_materials.take().is_none()
            && let Some(page) = stream.retired.as_mut()
            && page.retire(32)
        {
            stream.retired = None;
        }
        let request = if let Some(request) = stream.request {
            request
        } else {
            let mut center = z;
            if let Some(active) = &self.resident {
                let switched = self.sources.train.is_some() && active.exterior != exterior;
                if !switched && !sky_changed(&self.route, active.center, z) {
                    if self.sources.route.is_none() {
                        return Ok(());
                    }
                    let Some(next) = prefetch(active.center, z, train.speed()) else {
                        return Ok(());
                    };
                    center = next;
                }
            }
            let request = Request { center, exterior };
            if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
                eprintln!("request center={center:.1} at {z:.1} m");
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let progress = Arc::<AtomicU8>::default();
            stream.progress = progress.clone();
            let sources = self.sources.clone();
            let spec = train.specification().clone();
            let route = self.route.clone();
            let inline = self.renderer.path() == LightingPath::Inline;
            std::thread::Builder::new()
                .name("route-page".into())
                .spawn(move || {
                    let result = prepare::<D>(sources, route, spec, request, &progress, inline);
                    let _ = tx.try_send(result);
                })
                .context("starting route page worker")?;
            stream.request = Some(request);
            stream.loader = Some(rx);
            request
        };
        let budget = if blocking {
            u64::MAX
        } else if self.resident.is_none() {
            64 << 20
        } else {
            16 << 20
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
            let atlas = std::mem::take(&mut work.atlas);
            stream.staging = Some((work, PageUpload::new(atlas)));
        }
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
                    exterior: request.exterior,
                    page,
                    assets: work.assets,
                    models: work.models,
                },
                total_bytes: work.textures.bytes(),
                textures: work.textures.begin_upload(),
                total_keys: work.keys.len(),
                keys: work.keys,
            });
            if !blocking {
                return Ok(());
            }
        }
        let queued = stream.queued.as_mut().context("missing page upload")?;
        // Bound peak staging even for a multi-GiB headless first page.
        let texture_budget = if queued.textures.transferring_on_worker() {
            32 << 20
        } else {
            budget.min(32 << 20)
        };
        while !queued.textures.advance(self.device, texture_budget)? {
            if blocking {
                std::thread::sleep(std::time::Duration::from_micros(200));
                continue;
            }
            let remaining = queued.textures.remaining_bytes();
            stream.progress.store(
                80 - (25 * remaining / queued.total_bytes.max(1)) as u8,
                Ordering::Relaxed,
            );
            return Ok(());
        }
        // Do not record BLAS builds while the loader is submitting texture
        // copies. DX12 GPU validation serializes those queues under load.
        let limit = if self.resident.is_none() { 128 } else { 32 };
        if !blocking && !self.device.uploads_ready()? {
            return Ok(());
        }
        loop {
            if !queued.page.page.builds_ready(self.device)? {
                if !blocking {
                    return Ok(());
                }
                std::thread::yield_now();
                continue;
            }
            if queued.keys.is_empty() {
                break;
            }
            queued
                .textures
                .prewarm(self.device, &mut queued.page.page, &mut queued.keys, limit)?;
            stream.progress.store(
                99 - (19 * queued.keys.len() / queued.total_keys.max(1)) as u8,
                Ordering::Relaxed,
            );
            if !blocking {
                return Ok(());
            }
        }
        // During prefetch, continue drawing the previous complete page until
        // the train enters the overlap. Discard a stale result after a turn.
        if let Some(active) = &self.resident {
            let stale = self.sources.train.is_some() && request.exterior != exterior;
            let reverse = (request.center - z).abs() > PAGE_MARGIN * 1.1
                && (request.center - z) * train.speed() < 0.
                && (active.center - z).abs() < (request.center - z).abs();
            if stale || reverse {
                stream.request = None;
                stream.queued = None;
                return Ok(());
            }
            if request.exterior == active.exterior
                && !sky_changed(&self.route, active.center, z)
                && ((request.center - z).abs() >= (active.center - z).abs()
                    || sky_changed(&self.route, request.center, z))
            {
                return Ok(());
            }
        }
        let queued = stream.queued.take().context("prepared page")?;
        if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
            eprintln!("activate center={:.1} at {z:.1} m", request.center);
        }
        stream.old_materials = Some(self.renderer.swap_textures(queued.textures)?);
        if let Some(previous) = self.resident.replace(queued.page) {
            stream.retired = Some(previous.page);
            let _ = std::thread::Builder::new()
                .name("release-page".into())
                .spawn(move || drop((previous.assets, previous.models)));
        }
        stream.request = None;
        stream.progress.store(100, Ordering::Relaxed);
        Ok(())
    }
}

fn prefetch(center: f64, z: f64, speed: f64) -> Option<f64> {
    let delta = z - center;
    if delta.abs() > 2. * PAGE_MARGIN {
        return Some(z);
    }
    // Start a new page immediately on entering the overlap, including
    // when the active center is still ahead. Keep a full margin of
    // lookahead if a slow decode already consumed part of the overlap.
    if speed.abs() >= 1. {
        let direction = speed.signum();
        let ahead = (delta * direction).clamp(0., PAGE_MARGIN);
        return Some(center + direction * (PAGE_MARGIN + ahead));
    }
    if delta.abs() > PAGE_MARGIN {
        return Some(z);
    }
    if delta.abs() < 0.5 {
        return Some(
            center
                + if speed < 0. {
                    -PAGE_MARGIN
                } else {
                    PAGE_MARGIN
                },
        );
    }
    if delta * speed <= 0. {
        return None;
    }
    Some(center + delta.signum() * PAGE_MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefetch_tracks_direction_and_handles_teleports() {
        assert_eq!(prefetch(1000., 1000., 0.), Some(1250.));
        assert_eq!(prefetch(1000., 1100., 15.), Some(1350.));
        assert_eq!(prefetch(1000., 1100., -15.), Some(750.));
        assert_eq!(prefetch(1000., 900., -15.), Some(650.));
        assert_eq!(prefetch(1000., 1200., 0.), None);
        assert_eq!(prefetch(1000., 4800., 0.), Some(4800.));
        assert_eq!(prefetch(1000., 4800., 15.), Some(4800.));
        assert_eq!(prefetch(1250., 1125., 18.), Some(1500.));
    }
}
