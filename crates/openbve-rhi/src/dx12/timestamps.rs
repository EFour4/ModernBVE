//! Recycle timestamp heaps only after the direct-queue fence retires.
//! Keep allocation ownership outside Native to avoid a device reference cycle.
use super::*;
use crate::profile::{Pass, Times};
use std::collections::VecDeque;
const COUNT: u32 = 256;
pub(super) struct Queries {
    heap: ID3D12QueryHeap,
    output: resources::Allocation,
    events: RefCell<Vec<Option<Pass>>>,
    frame: Cell<u64>,
}
#[derive(Default)]
pub(super) struct Clock {
    active: Option<Rc<Queries>>,
    pending: VecDeque<(u64, Rc<Queries>)>,
    spare: Vec<Rc<Queries>>,
}
impl Clock {
    /// Drain resolved samples after the loader's last transfer retires.
    pub(super) fn outstanding(&self) -> usize {
        self.pending.len() + usize::from(self.active.is_some())
    }
    pub fn next(&mut self, owner: &Rc<Native>, frame: u64) -> Result<Option<(u64, Times)>> {
        if let Some(active) = self.active.take() {
            self.pending.push_back((owner.serial.get(), active));
        }
        // SAFETY: the device owns both the timeline fence and timestamp domain.
        let (done, hz) = unsafe {
            (
                owner.fence.GetCompletedValue(),
                owner.queue.GetTimestampFrequency()?,
            )
        };
        if done == u64::MAX || hz == 0 {
            return Err(RhiError::Driver("DX12 timestamp clock unavailable"));
        }
        let sample = if self.pending.front().is_some_and(|(f, _)| *f <= done) {
            let (_, slot) = self
                .pending
                .pop_front()
                .ok_or(RhiError::Driver("timestamp queue"))?;
            let result = (slot.frame.get(), slot.read(hz)?);
            self.spare.push(slot);
            Some(result)
        } else {
            None
        };
        if self.pending.len() < 6 {
            let slot = match self.spare.pop() {
                Some(s) => s,
                None => Rc::new(Queries::new(owner)?),
            };
            slot.frame.set(frame);
            slot.events.borrow_mut().clear();
            *owner.timestamps.borrow_mut() = Rc::downgrade(&slot);
            self.active = Some(slot);
        } else {
            *owner.timestamps.borrow_mut() = Default::default();
        }
        Ok(sample)
    }
}
impl Queries {
    fn new(owner: &Rc<Native>) -> Result<Self> {
        let mut heap = None;
        // SAFETY: COUNT is the same capacity reserved in the readback buffer.
        unsafe {
            owner.device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: COUNT,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
        }
        Ok(Self {
            heap: output(heap)?,
            output: owner.bytes(
                u64::from(COUNT) * 8,
                gpu_allocator::MemoryLocation::GpuToCpu,
                D3D12_RESOURCE_STATE_COPY_DEST,
                false,
            )?,
            events: Default::default(),
            frame: Cell::new(0),
        })
    }
    pub fn mark(&self, list: &ID3D12GraphicsCommandList, pass: Option<Pass>) -> u32 {
        let mut events = self.events.borrow_mut();
        let idx = events.len() as u32;
        if idx < COUNT {
            // SAFETY: each index is issued once on this direct list prior to resolve.
            unsafe {
                list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, idx);
            }
            events.push(pass);
        }
        idx
    }
    pub fn resolve(&self, list: &ID3D12GraphicsCommandList, start: u32) {
        self.mark(list, None);
        let count = self.events.borrow().len() as u32 - start;
        if count > 0 {
            // SAFETY: all timestamps in this list were ended. The aligned range fits.
            unsafe {
                list.ResolveQueryData(
                    &self.heap,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    start,
                    count,
                    &*self.output,
                    u64::from(start) * 8,
                );
            }
        }
    }
    fn read(&self, hz: u64) -> Result<Times> {
        let mut times = Times::default();
        let events = self.events.borrow();
        if events.is_empty() {
            return Ok(times);
        }
        let mut ptr = std::ptr::null_mut();
        // SAFETY: fence retired. Only examine resolved entries inside this mapping.
        unsafe {
            self.output.Map(0, None, Some(&mut ptr))?;
            if ptr.is_null() {
                return Err(RhiError::Driver("timestamp map"));
            }
            let stamps = std::slice::from_raw_parts(ptr.cast::<u64>(), events.len());
            for (pass, pair) in events.iter().zip(stamps.windows(2)) {
                if let Some(pass) = pass {
                    times[*pass as usize] +=
                        pair[1].saturating_sub(pair[0]) as f64 * 1000. / hz as f64;
                }
            }
            self.output.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        Ok(times)
    }
}
